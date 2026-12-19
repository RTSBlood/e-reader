//! Chapter (X)HTML to a linear list of styled blocks.
//!
//! Publisher stylesheets are ignored on purpose: the reader applies its own
//! typography, so only structure, inline formatting and a few inline `style`
//! hints survive. The tree is walked iteratively because hostile documents
//! can nest elements deeply enough to overflow a recursive walk.

mod markup;
mod writer;

use std::collections::HashMap;
use std::ops::Deref;

use scraper::node::Element;
use scraper::{ElementRef, Html, Node};

use crate::document::epub::package::resolve;
use writer::{Template, Writer};

/// `ego_tree::NodeRef<Node>`, named through `ElementRef`'s `Deref` so that
/// ego-tree does not have to be a direct dependency.
type NodeRef<'a> = <ElementRef<'a> as Deref>::Target;

const BULLET: &str = "•";

/// Inline text styles, as bit flags.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Style(u8);

impl Style {
    pub const BOLD: Style = Style(1);
    pub const ITALIC: Style = Style(1 << 1);
    pub const UNDERLINE: Style = Style(1 << 2);
    pub const STRIKE: Style = Style(1 << 3);
    pub const CODE: Style = Style(1 << 4);
    pub const SUPER: Style = Style(1 << 5);
    pub const SUB: Style = Style(1 << 6);

    /// True if every flag of `other` is set.
    pub const fn contains(self, other: Style) -> bool {
        self.0 & other.0 == other.0
    }

    /// These flags plus those of `other`.
    pub const fn with(self, other: Style) -> Style {
        Style(self.0 | other.0)
    }

    /// These flags minus those of `other`.
    pub const fn without(self, other: Style) -> Style {
        Style(self.0 & !other.0)
    }

    /// True for plain text.
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }
}

/// Horizontal alignment of a block.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Align {
    #[default]
    Start,
    Center,
    End,
}

/// A run of text sharing one style.
#[derive(Debug, Clone, PartialEq)]
pub struct Span {
    pub text: String,
    pub style: Style,
}

/// What a block is.
#[derive(Debug, Clone, PartialEq)]
pub enum BlockKind {
    Paragraph,
    /// Heading level, 1 to 6.
    Heading(u8),
    /// `marker` is "•", "1."… or empty for a continuation of the same item;
    /// `depth` counts enclosing lists from 0.
    ListItem {
        marker: String,
        depth: u8,
    },
    /// `depth` counts enclosing blockquotes from 1.
    Quote {
        depth: u8,
    },
    /// Whitespace kept as in the source.
    Preformatted,
    /// Zip path of the image.
    Image {
        path: String,
    },
    Rule,
}

/// One block of the chapter.
#[derive(Debug, Clone, PartialEq)]
pub struct Block {
    pub kind: BlockKind,
    /// Empty for `Image` and `Rule`.
    pub spans: Vec<Span>,
    pub align: Align,
    /// Offset, in chars, where the block's text starts in [`Chapter::text`].
    pub start: usize,
}

/// A chapter as a linear list of blocks.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Chapter {
    pub blocks: Vec<Block>,
    /// Element id -> offset, in chars, of its content in `text`.
    pub anchors: HashMap<String, usize>,
    /// Plain text: each block's text (concatenated spans; empty for `Image`
    /// and `Rule`) followed by '\n'.
    pub text: String,
}

/// Converts the (X)HTML of a chapter stored at zip path `chapter_path`
/// (used to resolve image sources) into blocks. Never fails: malformed
/// markup yields whatever the HTML5 parser recovers.
pub fn parse_chapter(html: &str, chapter_path: &str) -> Chapter {
    let document = parse_document(html);
    let mut builder = Builder::new(chapter_path);
    builder.walk(*document.root_element());
    builder.out.finish()
}

/// Parses an XHTML document with the HTML5 parser.
///
/// XML self-closing tags of non-void elements (`<a id="p7"/>`,
/// `<script src="x.js"/>`, `<title/>`) are first expanded to start and end
/// tags: an HTML parser would read them as start tags, and a raw-text element
/// such as `<script/>` would then swallow the rest of the document.
pub(crate) fn parse_document(source: &str) -> Html {
    Html::parse_document(&markup::expand_self_closing(source))
}

/// `href` (SVG 2) or `xlink:href` of an SVG `<image>`.
pub(crate) fn svg_image_href(element: &Element) -> Option<&str> {
    // The parser maps `xlink:href` to `href` in the XLink namespace;
    // `attrs` yields local names.
    element
        .attrs()
        .find(|(name, _)| matches!(*name, "href" | "xlink:href"))
        .map(|(_, value)| value)
}

/// Inherited state for the content of an element.
#[derive(Debug, Clone, Copy)]
struct Ctx {
    style: Style,
    align: Align,
    template: Template,
    list_depth: u8,
    quote_depth: u8,
    pre: bool,
    /// Inside a table cell: the whole row is one paragraph.
    in_cell: bool,
    /// Inside an SVG: only `<image>` matters.
    in_svg: bool,
}

const BASE_CTX: Ctx = Ctx {
    style: Style(0),
    align: Align::Start,
    template: Template::Paragraph,
    list_depth: 0,
    quote_depth: 0,
    pre: false,
    in_cell: false,
    in_svg: false,
};

/// What to undo when an element closes.
#[derive(Debug, Default)]
struct Close {
    flush: bool,
    space: bool,
    pop_list: bool,
    restore_marker: Option<Option<String>>,
}

#[derive(Debug)]
struct Frame {
    ctx: Ctx,
    close: Close,
}

#[derive(Debug)]
struct ListState {
    ordered: bool,
    next: i64,
    step: i64,
}

/// Walks the document tree, keeping the inherited context of open elements
/// on an explicit stack.
struct Builder<'p> {
    chapter_path: &'p str,
    out: Writer,
    frames: Vec<Frame>,
    lists: Vec<ListState>,
    /// A `pre` was entered and none of its text has been seen yet.
    pre_fresh: bool,
}

impl<'p> Builder<'p> {
    fn new(chapter_path: &'p str) -> Self {
        Builder {
            chapter_path,
            out: Writer::default(),
            frames: Vec::new(),
            lists: Vec::new(),
            pre_fresh: false,
        }
    }

    /// Depth-first walk without recursion: `enter` on the way down, `leave`
    /// on the way up for elements that were entered.
    fn walk(&mut self, root: NodeRef<'_>) {
        let mut node = root;
        loop {
            if self.enter(node) {
                if let Some(child) = node.first_child() {
                    node = child;
                    continue;
                }
                self.leave();
            }
            loop {
                if node == root {
                    return;
                }
                if let Some(next) = node.next_sibling() {
                    node = next;
                    break;
                }
                let Some(parent) = node.parent() else {
                    return;
                };
                node = parent;
                self.leave();
            }
        }
    }

    fn ctx(&self) -> Ctx {
        self.frames.last().map_or(BASE_CTX, |frame| frame.ctx)
    }

    /// Returns true if the node's children must be visited (and `leave`
    /// called afterwards).
    fn enter(&mut self, node: NodeRef<'_>) -> bool {
        match node.value() {
            Node::Text(text) => {
                self.text_node(node, text);
                false
            }
            Node::Element(element) => self.enter_element(node, element),
            _ => false,
        }
    }

    fn enter_element(&mut self, node: NodeRef<'_>, element: &Element) -> bool {
        let name = element.name();
        if markup::is_skipped(name, element) {
            return false;
        }
        if let Some(id) = element.id() {
            self.out.record_anchor(id);
        }
        let mut ctx = self.ctx();
        ctx.style = markup::inline_style(name, element, ctx.style);
        if ctx.in_svg {
            if name == "image"
                && let Some(path) = svg_image_href(element).and_then(|href| self.resolve(href))
            {
                self.out
                    .textless_block(BlockKind::Image { path }, ctx.align);
            }
            return self.push(ctx, Close::default());
        }
        match name {
            "svg" => {
                ctx.in_svg = true;
                self.push(ctx, Close::default())
            }
            "img" => {
                if let Some(path) = element.attr("src").and_then(|src| self.resolve(src)) {
                    self.out
                        .textless_block(BlockKind::Image { path }, ctx.align);
                }
                false
            }
            "br" => {
                if ctx.pre && !ctx.in_cell {
                    self.emit("\n", &ctx);
                } else {
                    self.out.line_break(ctx.style);
                }
                false
            }
            "hr" => {
                if ctx.in_cell {
                    self.out.space(ctx.style);
                } else {
                    self.out.textless_block(BlockKind::Rule, ctx.align);
                }
                false
            }
            _ if markup::is_block(name) => self.enter_block(node, element, ctx),
            _ => self.push(ctx, Close::default()),
        }
    }

    fn enter_block(&mut self, node: NodeRef<'_>, element: &Element, mut ctx: Ctx) -> bool {
        let name = element.name();
        if ctx.in_cell {
            // A row is linearised into one paragraph: blocks nested in a
            // cell only separate words, cells of nested tables get the
            // separator too.
            self.out.space(ctx.style);
            if matches!(name, "td" | "th") {
                self.out.cell_separator();
            }
            let close = Close {
                space: true,
                ..Close::default()
            };
            return self.push(ctx, close);
        }
        if matches!(name, "td" | "th") {
            self.out.cell_separator();
            ctx.in_cell = true;
            return self.push(ctx, Close::default());
        }
        self.out.flush();
        if let Some(align) = markup::block_align(name, element) {
            ctx.align = align;
        }
        let mut close = Close {
            flush: true,
            ..Close::default()
        };
        match name {
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                let level = name.as_bytes().get(1).map_or(1, |digit| digit - b'0');
                ctx.template = Template::Heading(level);
            }
            "blockquote" => {
                ctx.quote_depth = ctx.quote_depth.saturating_add(1);
                ctx.template = Template::Quote(ctx.quote_depth);
            }
            "ul" | "ol" | "menu" | "dir" => {
                ctx.list_depth = ctx.list_depth.saturating_add(1);
                self.lists.push(new_list(name == "ol", node, element));
                close.pop_list = true;
            }
            "li" => {
                // The marker goes to the first block of the item; it is
                // restored on close in case a nested item had taken over
                // before the item had text of its own.
                let marker = self.next_marker(element);
                close.restore_marker = Some(self.out.marker.replace(marker));
                ctx.template = Template::ListItem(ctx.list_depth.saturating_sub(1));
            }
            "pre" | "listing" => {
                ctx.pre = true;
                ctx.template = Template::Pre;
                self.pre_fresh = true;
            }
            _ => {}
        }
        self.push(ctx, close)
    }

    fn push(&mut self, ctx: Ctx, close: Close) -> bool {
        self.frames.push(Frame { ctx, close });
        true
    }

    fn leave(&mut self) {
        let Some(Frame { close, .. }) = self.frames.pop() else {
            return;
        };
        if close.space {
            self.out.space(self.ctx().style);
        }
        if close.flush {
            self.out.flush();
        }
        if close.pop_list {
            self.lists.pop();
        }
        if let Some(marker) = close.restore_marker {
            self.out.marker = marker;
        }
    }

    fn text_node(&mut self, node: NodeRef<'_>, text: &str) {
        let ctx = self.ctx();
        if ctx.in_svg {
            return;
        }
        if ctx.pre && !ctx.in_cell {
            let mut text = text;
            if std::mem::take(&mut self.pre_fresh) && !parser_dropped_newline(node) {
                text = text.strip_prefix('\n').unwrap_or(text);
            }
            self.emit(text, &ctx);
            return;
        }
        let mut rest = text;
        while !rest.is_empty() {
            let trimmed = rest.trim_start_matches(is_html_space);
            if trimmed.len() < rest.len() {
                self.out.space(ctx.style);
                rest = trimmed;
                continue;
            }
            let end = rest.find(is_html_space).unwrap_or(rest.len());
            let (word, tail) = rest.split_at(end);
            self.emit(word, &ctx);
            rest = tail;
        }
    }

    fn emit(&mut self, text: &str, ctx: &Ctx) {
        if !text.is_empty() {
            self.pre_fresh = false;
            self.out.text(text, ctx.style, ctx.template, ctx.align);
        }
    }

    fn next_marker(&mut self, element: &Element) -> String {
        match self.lists.last_mut() {
            Some(list) if list.ordered => {
                let number = element
                    .attr("value")
                    .and_then(parse_int)
                    .unwrap_or(list.next);
                list.next = number.saturating_add(list.step);
                format!("{number}.")
            }
            _ => BULLET.to_owned(),
        }
    }

    fn resolve(&self, src: &str) -> Option<String> {
        let src = src.trim();
        if src.is_empty() {
            return None;
        }
        resolve(self.chapter_path, src)
    }
}

fn new_list(ordered: bool, node: NodeRef<'_>, element: &Element) -> ListState {
    let reversed = ordered && element.attr("reversed").is_some();
    let next = element
        .attr("start")
        .and_then(parse_int)
        .unwrap_or_else(|| {
            if reversed {
                let items = node
                    .children()
                    .filter(|child| child.value().as_element().is_some_and(|e| e.name() == "li"))
                    .count();
                i64::try_from(items).unwrap_or(i64::MAX)
            } else {
                1
            }
        });
    ListState {
        ordered,
        next,
        step: if reversed { -1 } else { 1 },
    }
}

/// The HTML parser already drops a newline right after `<pre>`; that can
/// only have happened to a text node that is the first child of the `pre`.
fn parser_dropped_newline(node: NodeRef<'_>) -> bool {
    node.prev_sibling().is_none()
        && node
            .parent()
            .and_then(|parent| parent.value().as_element().map(|e| e.name()))
            .is_some_and(|name| matches!(name, "pre" | "listing"))
}

fn is_html_space(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\r' | '\x0C')
}

fn parse_int(value: &str) -> Option<i64> {
    value.trim().parse().ok()
}

#[cfg(test)]
mod tests;
