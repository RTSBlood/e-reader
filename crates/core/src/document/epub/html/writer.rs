//! Accumulates the chapter: blocks, their plain text and anchor offsets.
//!
//! Inline text goes to an open block. Whitespace, line breaks and cell
//! separators are deferred until more text arrives: that is what trims
//! block edges and collapses whitespace runs across element boundaries.

use std::collections::HashMap;

use super::{Align, Block, BlockKind, Chapter, Span, Style};

const CELL_SEPARATOR: &str = " · ";

/// What inline content becomes when it is turned into a block.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Template {
    Paragraph,
    Heading(u8),
    /// List nesting depth.
    ListItem(u8),
    /// Blockquote nesting depth.
    Quote(u8),
    Pre,
}

/// Separator owed before the next text of the open block.
#[derive(Debug, Clone, Copy)]
enum Pending {
    None,
    Space(Style),
    Breaks(usize, Style),
    CellSeparator,
}

/// The block receiving inline text.
#[derive(Debug)]
struct OpenBlock {
    template: Template,
    align: Align,
    spans: Vec<Span>,
    chars: usize,
    pending: Pending,
}

impl OpenBlock {
    /// Appends to the last span when the style is the same.
    fn push(&mut self, text: &str, style: Style) {
        self.chars += text.chars().count();
        match self.spans.last_mut() {
            Some(last) if last.style == style => last.text.push_str(text),
            _ => self.spans.push(Span {
                text: text.to_owned(),
                style,
            }),
        }
    }
}

#[derive(Debug, Default)]
pub(super) struct Writer {
    blocks: Vec<Block>,
    text: String,
    /// Length of `text` in chars.
    chars: usize,
    anchors: HashMap<String, usize>,
    /// Ids waiting for the next content to learn their offset.
    pending_anchors: Vec<String>,
    /// Ids resolved inside the open block, moved if the block is dropped.
    anchors_in_open: Vec<String>,
    open: Option<OpenBlock>,
    /// Marker of the innermost list item, until a block has used it.
    pub(super) marker: Option<String>,
}

impl Writer {
    pub(super) fn finish(mut self) -> Chapter {
        self.flush();
        let end = self.chars;
        for id in self.pending_anchors.drain(..) {
            self.anchors.insert(id, end);
        }
        Chapter {
            blocks: self.blocks,
            anchors: self.anchors,
            text: self.text,
        }
    }

    /// Appends text that is not collapsible whitespace to the open block,
    /// opening one shaped by `template` and `align` if needed. Pending
    /// anchors get the offset of its first char.
    pub(super) fn text(&mut self, text: &str, style: Style, template: Template, align: Align) {
        if text.is_empty() {
            return;
        }
        let open = self.open.get_or_insert_with(|| OpenBlock {
            template,
            align,
            spans: Vec::new(),
            chars: 0,
            pending: Pending::None,
        });
        match std::mem::replace(&mut open.pending, Pending::None) {
            Pending::None => {}
            Pending::Space(style) => open.push(" ", style),
            Pending::Breaks(count, style) => open.push(&"\n".repeat(count), style),
            Pending::CellSeparator => open.push(CELL_SEPARATOR, Style::default()),
        }
        let position = self.chars + open.chars;
        for id in self.pending_anchors.drain(..) {
            self.anchors.insert(id.clone(), position);
            self.anchors_in_open.push(id);
        }
        open.push(text, style);
    }

    /// Collapsible whitespace: dropped at the start of a block, otherwise
    /// one space if more text follows in the block.
    pub(super) fn space(&mut self, style: Style) {
        if let Some(open) = &mut self.open
            && matches!(open.pending, Pending::None)
        {
            open.pending = Pending::Space(style);
        }
    }

    /// A `<br>`: a newline if more text follows in the block. Whitespace
    /// around it is dropped.
    pub(super) fn line_break(&mut self, style: Style) {
        if let Some(open) = &mut self.open {
            open.pending = match open.pending {
                Pending::Breaks(count, style) => Pending::Breaks(count.saturating_add(1), style),
                Pending::CellSeparator => Pending::CellSeparator,
                Pending::None | Pending::Space(_) => Pending::Breaks(1, style),
            };
        }
    }

    /// Start of a table cell: " · " if this cell and an earlier one of the
    /// row both have text.
    pub(super) fn cell_separator(&mut self) {
        if let Some(open) = &mut self.open {
            open.pending = Pending::CellSeparator;
        }
    }

    /// Commits the open block, dropping it if it holds only whitespace.
    pub(super) fn flush(&mut self) {
        let Some(open) = self.open.take() else {
            return;
        };
        let resolved = std::mem::take(&mut self.anchors_in_open);
        let text: String = open.spans.iter().map(|span| span.text.as_str()).collect();
        if text.chars().all(char::is_whitespace) {
            // Ids that pointed into the dropped block move to where the
            // next block will start.
            for id in resolved {
                self.anchors.insert(id, self.chars);
            }
            return;
        }
        let kind = match open.template {
            Template::Paragraph => BlockKind::Paragraph,
            Template::Heading(level) => BlockKind::Heading(level),
            Template::ListItem(depth) => BlockKind::ListItem {
                marker: self.marker.take().unwrap_or_default(),
                depth,
            },
            Template::Quote(depth) => BlockKind::Quote { depth },
            Template::Pre => BlockKind::Preformatted,
        };
        self.blocks.push(Block {
            kind,
            spans: open.spans,
            align: open.align,
            start: self.chars,
        });
        self.text.push_str(&text);
        self.text.push('\n');
        self.chars += open.chars + 1;
    }

    /// Adds an `Image` or `Rule` block after committing the open block.
    pub(super) fn textless_block(&mut self, kind: BlockKind, align: Align) {
        self.flush();
        for id in self.pending_anchors.drain(..) {
            self.anchors.insert(id, self.chars);
        }
        self.blocks.push(Block {
            kind,
            spans: Vec::new(),
            align,
            start: self.chars,
        });
        self.text.push('\n');
        self.chars += 1;
    }

    /// Records an element id; its offset is that of the next content.
    pub(super) fn record_anchor(&mut self, id: &str) {
        if id.is_empty() || self.anchors.contains_key(id) {
            return;
        }
        // Placeholder until the offset is known, so that a duplicate id
        // met meanwhile is ignored as well.
        self.anchors.insert(id.to_owned(), usize::MAX);
        self.pending_anchors.push(id.to_owned());
    }
}
