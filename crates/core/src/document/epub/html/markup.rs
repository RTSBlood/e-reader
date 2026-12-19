//! Element classification, inline `style` hints and XHTML pre-processing.

use std::borrow::Cow;

use scraper::node::Element;

use super::{Align, Style};

/// Elements whose content is never shown. MathML annotations hold the
/// formula's source (TeX…), which would garble the text.
const SKIPPED: [&str; 6] = [
    "head",
    "script",
    "style",
    "template",
    "annotation",
    "annotation-xml",
];

/// HTML elements that never have content, hence cannot self-close in XML.
const VOID: [&str; 18] = [
    "area", "base", "basefont", "bgsound", "br", "col", "embed", "frame", "hr", "img", "input",
    "keygen", "link", "meta", "param", "source", "track", "wbr",
];

/// True if the element and its content are not rendered.
pub(super) fn is_skipped(name: &str, element: &Element) -> bool {
    SKIPPED.contains(&name)
        || element.attr("hidden").is_some()
        || element.attr("style").is_some_and(|style| {
            declarations(style).any(|(property, value)| property == "display" && value == "none")
        })
}

/// Elements that start a new block (table cells are handled by the caller).
pub(super) fn is_block(name: &str) -> bool {
    matches!(
        name,
        "address"
            | "article"
            | "aside"
            | "blockquote"
            | "body"
            | "caption"
            | "center"
            | "dd"
            | "details"
            | "dialog"
            | "dir"
            | "div"
            | "dl"
            | "dt"
            | "fieldset"
            | "figcaption"
            | "figure"
            | "footer"
            | "form"
            | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "header"
            | "hgroup"
            | "html"
            | "legend"
            | "li"
            | "listing"
            | "main"
            | "menu"
            | "nav"
            | "ol"
            | "p"
            | "pre"
            | "search"
            | "section"
            | "summary"
            | "table"
            | "tbody"
            | "td"
            | "tfoot"
            | "th"
            | "thead"
            | "tr"
            | "ul"
    )
}

/// `style` inherited from the parent, updated for this element's tag and
/// inline `font-weight`, `font-style` and `text-decoration`.
pub(super) fn inline_style(name: &str, element: &Element, inherited: Style) -> Style {
    let mut style = inherited.with(match name {
        "b" | "strong" => Style::BOLD,
        "i" | "em" | "cite" | "dfn" | "var" => Style::ITALIC,
        "u" | "ins" => Style::UNDERLINE,
        "s" | "strike" | "del" => Style::STRIKE,
        "code" | "kbd" | "samp" | "tt" => Style::CODE,
        "sup" => Style::SUPER,
        "sub" => Style::SUB,
        _ => Style::default(),
    });
    let Some(css) = element.attr("style") else {
        return style;
    };
    for (property, value) in declarations(css) {
        match property.as_str() {
            "font-weight" => {
                let bold = match value.as_str() {
                    "bold" | "bolder" => Some(true),
                    "normal" | "lighter" => Some(false),
                    number => number.parse::<u16>().ok().map(|weight| weight >= 600),
                };
                style = match bold {
                    Some(true) => style.with(Style::BOLD),
                    Some(false) => style.without(Style::BOLD),
                    None => style,
                };
            }
            "font-style" => match value.as_str() {
                "italic" | "oblique" => style = style.with(Style::ITALIC),
                "normal" => style = style.without(Style::ITALIC),
                _ => {}
            },
            "text-decoration" | "text-decoration-line" => {
                if value.contains("underline") {
                    style = style.with(Style::UNDERLINE);
                }
                if value.contains("line-through") {
                    style = style.with(Style::STRIKE);
                }
            }
            _ => {}
        }
    }
    style
}

/// Alignment set on a block element by `<center>`, its `align` attribute or
/// an inline `text-align`; None to inherit.
pub(super) fn block_align(name: &str, element: &Element) -> Option<Align> {
    let mut align = (name == "center").then_some(Align::Center);
    // On a table, `align` positions the table box, not its text.
    if name != "table"
        && let Some(value) = element.attr("align")
    {
        align = parse_align(value).or(align);
    }
    if let Some(css) = element.attr("style") {
        for (property, value) in declarations(css) {
            if property == "text-align" {
                align = parse_align(&value).or(align);
            }
        }
    }
    align
}

fn parse_align(value: &str) -> Option<Align> {
    match value.trim().to_ascii_lowercase().as_str() {
        "center" => Some(Align::Center),
        "right" | "end" => Some(Align::End),
        "left" | "start" | "justify" => Some(Align::Start),
        _ => None,
    }
}

/// `property: value` pairs of an inline style, lowercased, without
/// `!important`.
fn declarations(css: &str) -> impl Iterator<Item = (String, String)> + '_ {
    css.split(';').filter_map(|declaration| {
        let (property, value) = declaration.split_once(':')?;
        let value = value.trim().to_ascii_lowercase();
        let value = match value.strip_suffix("!important") {
            Some(stripped) => stripped.trim_end().to_owned(),
            None => value,
        };
        Some((property.trim().to_ascii_lowercase(), value))
    })
}

/// Rewrites `<name .../>` as `<name ...></name>` for non-void elements.
pub(super) fn expand_self_closing(source: &str) -> Cow<'_, str> {
    let bytes = source.as_bytes();
    let mut expanded: Option<String> = None;
    let mut copied = 0;
    let mut i = 0;
    while let Some(offset) = bytes
        .get(i..)
        .and_then(|rest| rest.iter().position(|&b| b == b'<'))
    {
        let name_start = i + offset + 1;
        let name_len = bytes
            .get(name_start..)
            .unwrap_or_default()
            .iter()
            .take_while(|&&b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b':' | b'_' | b'.'))
            .count();
        let name_end = name_start + name_len;
        if !bytes.get(name_start).is_some_and(u8::is_ascii_alphabetic) {
            i = name_start;
            continue;
        }
        let Some(tag_end) = find_tag_end(bytes, name_end) else {
            break;
        };
        let name = source.get(name_start..name_end).unwrap_or_default();
        let self_closing = tag_end > name_end && bytes.get(tag_end - 1) == Some(&b'/');
        if self_closing && !VOID.iter().any(|void| void.eq_ignore_ascii_case(name)) {
            let out = expanded.get_or_insert_with(|| String::with_capacity(source.len() + 256));
            out.push_str(source.get(copied..tag_end - 1).unwrap_or_default());
            out.push_str("></");
            out.push_str(name);
            out.push('>');
            copied = tag_end + 1;
        }
        i = tag_end + 1;
    }
    match expanded {
        Some(mut out) => {
            out.push_str(source.get(copied..).unwrap_or_default());
            Cow::Owned(out)
        }
        None => Cow::Borrowed(source),
    }
}

/// Index of the `>` closing a tag, skipping quoted attribute values.
fn find_tag_end(bytes: &[u8], from: usize) -> Option<usize> {
    let mut quote = None;
    for (index, &byte) in bytes.iter().enumerate().skip(from) {
        match quote {
            Some(open) if byte == open => quote = None,
            Some(_) => {}
            None if matches!(byte, b'"' | b'\'') => quote = Some(byte),
            None if byte == b'>' => return Some(index),
            None => {}
        }
    }
    None
}
