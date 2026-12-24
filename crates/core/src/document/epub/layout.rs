//! Typesetting of EPUB chapters with cosmic-text, and pagination.
//!
//! Units are logical pixels. Pagination keeps only a compact map (which
//! lines of which blocks each page shows, and where); rendering shapes the
//! few blocks of a page again.

use super::html::{Align as BlockAlign, Block, BlockKind, Chapter, Style};
use crate::document::LayoutParams;
use crate::settings::EpubFont;
use cosmic_text::{
    Align, Attrs, Buffer, Family, FontSystem, Metrics, Shaping, Style as FontStyle, Weight, Wrap,
};
use serde::{Deserialize, Serialize};

const LITERATA: [&[u8]; 4] = [
    include_bytes!("../../../fonts/Literata-Regular.ttf"),
    include_bytes!("../../../fonts/Literata-Italic.ttf"),
    include_bytes!("../../../fonts/Literata-Bold.ttf"),
    include_bytes!("../../../fonts/Literata-BoldItalic.ttf"),
];

const HEADING_SCALE: [f32; 6] = [1.6, 1.4, 1.2, 1.05, 1.05, 1.05];
const INDENT_EM: f32 = 1.5;
const SMALL_SCALE: f32 = 0.75;

/// The fonts: Literata, embedded, then the fonts of the system as fallback.
/// Loading the system fonts is slow: it happens once, at the first EPUB.
pub fn font_system() -> FontSystem {
    #[cfg(not(target_os = "android"))]
    let mut fonts = FontSystem::new();
    #[cfg(target_os = "android")]
    let mut fonts = android_fonts();
    for data in LITERATA {
        fonts.db_mut().load_font_data(data.to_vec());
    }
    fonts
}

#[cfg(target_os = "android")]
fn android_fonts() -> FontSystem {
    use unicode_script::Script;

    /// Fonts Android ships, by script.
    struct AndroidFallback;

    impl cosmic_text::Fallback for AndroidFallback {
        fn common_fallback(&self) -> &[&'static str] {
            &[
                "Roboto",
                "Noto Sans Symbols",
                "Noto Sans Symbols 2",
                "Noto Color Emoji",
            ]
        }

        fn forbidden_fallback(&self) -> &[&'static str] {
            &[]
        }

        fn script_fallback(&self, script: Script, _locale: &str) -> &[&'static str] {
            match script {
                Script::Han
                | Script::Hiragana
                | Script::Katakana
                | Script::Hangul
                | Script::Bopomofo => &["Noto Sans CJK JP", "Noto Sans CJK SC", "Noto Sans CJK KR"],
                Script::Arabic => &["Noto Naskh Arabic"],
                Script::Hebrew => &["Noto Sans Hebrew"],
                Script::Devanagari => &["Noto Sans Devanagari"],
                Script::Thai => &["Noto Sans Thai"],
                _ => &[],
            }
        }
    }

    let (locale, mut db) = FontSystem::new().into_locale_and_db();
    // `load_system_fonts` finds nothing on Android.
    db.load_fonts_dir("/system/fonts");
    db.set_serif_family("Noto Serif");
    db.set_sans_serif_family("Roboto");
    db.set_monospace_family("Droid Sans Mono");
    FontSystem::new_with_locale_and_db_and_fallback(locale, db, AndroidFallback)
}

/// Where a run of lines of a block sits on a page.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Segment {
    pub block: u32,
    pub first_line: u32,
    pub lines: u32,
    /// Top of the block (not of its first shown line) on the page.
    pub y: f32,
    /// Bottom of the last shown line, from the top of the block.
    pub height: f32,
    /// First character shown (in the chapter).
    pub start: u32,
}

/// One page: its chapter, the character it starts at, what it shows.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PageMap {
    pub section: u32,
    pub start: u32,
    pub height: f32,
    pub segments: Vec<Segment>,
}

/// A block typeset at the width of the page.
pub struct Shaped {
    pub buffer: Option<Buffer>,
    pub indent: f32,
    /// Lines: top, height and first character (in the chapter).
    pub lines: Vec<(f32, f32, usize)>,
    pub height: f32,
    pub space_before: f32,
    pub space_after: f32,
    /// Displayed size of an image block.
    pub image: Option<(f32, f32)>,
    /// Char offset of each text line of the buffer, from the block start.
    pub line_chars: Vec<usize>,
}

fn family(font: EpubFont) -> Family<'static> {
    match font {
        EpubFont::Literata => Family::Name("Literata"),
        EpubFont::SystemSerif => Family::Serif,
        EpubFont::SystemSans => Family::SansSerif,
    }
}

fn span_attrs(style: Style, base: Family<'static>, size: f32, line: f32) -> Attrs<'static> {
    let mut attrs = Attrs::new().family(if style.contains(Style::CODE) {
        Family::Monospace
    } else {
        base
    });
    if style.contains(Style::BOLD) {
        attrs = attrs.weight(Weight::BOLD);
    }
    if style.contains(Style::ITALIC) {
        attrs = attrs.style(FontStyle::Italic);
    }
    if style.contains(Style::SUPER) || style.contains(Style::SUB) {
        attrs = attrs.metrics(Metrics::new(size * SMALL_SCALE, line));
    }
    attrs
}

/// Typesets the blocks of a chapter.
pub struct Typesetter<'f> {
    pub fonts: &'f mut FontSystem,
    pub params: &'f LayoutParams,
}

impl Typesetter<'_> {
    fn content_width(&self) -> f32 {
        (self.params.width - 2.0 * self.params.margin).max(40.0)
    }

    pub fn content_height(&self) -> f32 {
        (self.params.height - 2.0 * self.params.margin).max(40.0)
    }

    /// Typesets one block; `image_size` gives the natural size of an image.
    pub fn shape(
        &mut self,
        block: &Block,
        image_size: impl FnOnce(&str) -> Option<(u32, u32)>,
    ) -> Shaped {
        let p = self.params;
        let em = p.font_size;
        let (size, bold, before, after, indent) = match &block.kind {
            BlockKind::Heading(level) => {
                let scale = HEADING_SCALE[usize::from(level.saturating_sub(1)).min(5)];
                (em * scale, true, 1.2 * em, 0.6 * em, 0.0)
            }
            BlockKind::ListItem { depth, .. } => (
                em,
                false,
                0.0,
                0.3 * em,
                f32::from(depth + 1) * INDENT_EM * em,
            ),
            BlockKind::Quote { depth } => {
                (em, false, 0.0, 0.6 * em, f32::from(*depth) * INDENT_EM * em)
            }
            _ => (em, false, 0.0, 0.6 * em, 0.0),
        };
        let width = (self.content_width() - indent).max(40.0);
        match &block.kind {
            BlockKind::Image { path } => {
                let (w, h) =
                    image_size(path).map_or((width, width * 0.6), |(w, h)| (w as f32, h as f32));
                let scale = (width / w).min(self.content_height() / h).min(1.0);
                let (w, h) = ((w * scale).max(1.0), (h * scale).max(1.0));
                return Shaped {
                    buffer: None,
                    indent: (width - w) / 2.0,
                    lines: vec![(0.0, h, block.start)],
                    height: h,
                    space_before: 0.6 * em,
                    space_after: 0.6 * em,
                    image: Some((w, h)),
                    line_chars: Vec::new(),
                };
            }
            BlockKind::Rule => {
                return Shaped {
                    buffer: None,
                    indent: 0.0,
                    lines: vec![(0.0, em, block.start)],
                    height: em,
                    space_before: 0.0,
                    space_after: 0.6 * em,
                    image: None,
                    line_chars: Vec::new(),
                };
            }
            _ => {}
        }
        let line_height = size * p.line_height;
        let mut buffer = Buffer::new(self.fonts, Metrics::new(size, line_height));
        let mut borrowed = buffer.borrow_with(self.fonts);
        // Breaks between words, and inside a word only when it is wider than the page.
        borrowed.set_wrap(Wrap::WordOrGlyph);
        borrowed.set_size(Some(width), None);
        let base = if block.kind == BlockKind::Preformatted {
            Family::Monospace
        } else {
            family(p.font)
        };
        let mut text = String::new();
        let mut spans: Vec<(std::ops::Range<usize>, Style)> = Vec::new();
        if let BlockKind::ListItem { marker, .. } = &block.kind
            && !marker.is_empty()
        {
            text.push_str(marker);
            text.push(' ');
        }
        let marker_chars = text.chars().count();
        for span in &block.spans {
            let start = text.len();
            text.push_str(&span.text);
            let style = if bold {
                span.style.with(Style::BOLD)
            } else {
                span.style
            };
            spans.push((start..text.len(), style));
        }
        let default =
            Attrs::new()
                .family(base)
                .weight(if bold { Weight::BOLD } else { Weight::NORMAL });
        let rich = std::iter::once((
            &text[..spans.first().map_or(text.len(), |s| s.0.start)],
            default.clone(),
        ))
        .chain(spans.iter().map(|(range, style)| {
            (
                &text[range.clone()],
                span_attrs(*style, base, size, line_height),
            )
        }));
        let align = match block.align {
            BlockAlign::Center => Align::Center,
            BlockAlign::End => Align::Right,
            BlockAlign::Start if p.justify && block.kind == BlockKind::Paragraph => {
                Align::Justified
            }
            BlockAlign::Start => Align::Left,
        };
        borrowed.set_rich_text(rich, &default, Shaping::Advanced, Some(align));
        borrowed.shape_until_scroll(false);
        // Char offset of each text line (the buffer splits the text at newlines).
        let mut line_chars = Vec::new();
        let mut offset = 0usize;
        for line in text.split('\n') {
            line_chars.push(offset);
            offset += line.chars().count() + 1;
        }
        let mut lines = Vec::new();
        for run in borrowed.layout_runs() {
            let first_byte = run.glyphs.first().map_or(0, |g| g.start);
            let in_line = run.text.get(..first_byte).map_or(0, |s| s.chars().count());
            let char_in_block = line_chars.get(run.line_i).copied().unwrap_or(0) + in_line;
            let start = block.start + char_in_block.saturating_sub(marker_chars);
            lines.push((run.line_top, run.line_height, start));
        }
        let height = lines.last().map_or(0.0, |l| l.0 + l.1);
        Shaped {
            buffer: Some(buffer),
            indent,
            lines,
            height,
            space_before: before,
            space_after: after,
            image: None,
            line_chars,
        }
    }
}

/// Splits the typeset blocks of a chapter into pages. In scroll mode the
/// chapter is one tall page.
pub fn paginate(
    section: u32,
    chapter: &Chapter,
    shaped: &[Shaped],
    params: &LayoutParams,
) -> Vec<PageMap> {
    let top = params.margin;
    let bottom = (params.height - params.margin).max(top + 40.0);
    let mut pages = Vec::new();
    let mut page = PageMap {
        section,
        start: 0,
        height: params.height,
        segments: Vec::new(),
    };
    let mut y = top;
    let push_line = |page: &mut PageMap, block: usize, line: usize, y: f32| {
        let (line_top, height, start) = shaped[block].lines[line];
        match page.segments.last_mut() {
            Some(segment)
                if segment.block as usize == block
                    && (segment.first_line + segment.lines) as usize == line =>
            {
                segment.lines += 1;
                segment.height = line_top + height;
            }
            _ => page.segments.push(Segment {
                block: block as u32,
                first_line: line as u32,
                lines: 1,
                y: y - line_top,
                height: line_top + height,
                start: start as u32,
            }),
        }
    };
    for (index, shape) in shaped.iter().enumerate() {
        if !page.segments.is_empty() {
            y += shape.space_before;
        }
        if !params.scroll {
            // A heading never ends a page: it moves with the first line after it.
            let keep_with_next = matches!(
                chapter.blocks.get(index).map(|b| &b.kind),
                Some(BlockKind::Heading(_))
            );
            let next_line = if keep_with_next {
                shaped
                    .get(index + 1)
                    .and_then(|s| s.lines.first())
                    .map_or(0.0, |l| l.1)
            } else {
                0.0
            };
            let whole = shape.height
                + if keep_with_next {
                    shape.space_after + next_line
                } else {
                    0.0
                };
            let atomic = shape.image.is_some() || keep_with_next;
            if atomic && !page.segments.is_empty() && y + whole > bottom && whole <= bottom - top {
                pages.push(std::mem::replace(
                    &mut page,
                    PageMap {
                        section,
                        start: 0,
                        height: params.height,
                        segments: Vec::new(),
                    },
                ));
                y = top;
            }
        }
        for (line, &(_, height, _)) in shape.lines.iter().enumerate() {
            if !params.scroll && !page.segments.is_empty() && y + height > bottom {
                pages.push(std::mem::replace(
                    &mut page,
                    PageMap {
                        section,
                        start: 0,
                        height: params.height,
                        segments: Vec::new(),
                    },
                ));
                y = top;
            }
            push_line(&mut page, index, line, y);
            y += height;
        }
        y += shape.space_after;
    }
    if params.scroll {
        page.height = (y + params.margin).max(params.height);
    }
    pages.push(page);
    for page in &mut pages {
        page.start = page.segments.first().map_or(0, |s| s.start);
    }
    pages
}
