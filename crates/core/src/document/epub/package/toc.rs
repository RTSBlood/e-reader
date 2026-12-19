//! Table of contents: EPUB 3 navigation document, or EPUB 2 NCX.

use std::io::{Read, Seek};

use roxmltree::Node;
use scraper::ElementRef;
use zip::ZipArchive;

use super::{
    Manifest, TocEntry, child_element, collapse_whitespace, find_element, has_token, is_element,
    node_text, parse_xml, percent_decode, read_text, resolve,
};
use crate::document::epub::html::parse_document;

/// Entries nested deeper are ignored; bounds the recursion on hostile
/// documents.
const MAX_TOC_DEPTH: u32 = 32;
const NCX_MEDIA_TYPE: &str = "application/x-dtbncx+xml";

/// Table of contents from the EPUB 3 navigation document.
pub(super) fn from_nav<R: Read + Seek>(
    zip: &mut ZipArchive<R>,
    manifest: &Manifest,
) -> Vec<TocEntry> {
    let Some(item) = manifest.with_property("nav") else {
        return Vec::new();
    };
    let Ok(html) = read_text(zip, &item.path) else {
        return Vec::new();
    };
    let doc = parse_document(&html);
    let navs: Vec<ElementRef<'_>> = doc
        .root_element()
        .descendent_elements()
        .filter(|e| e.value().name() == "nav")
        .collect();
    let nav = navs
        .iter()
        .find(|nav| {
            nav.value()
                .attr("epub:type")
                .is_some_and(|types| has_token(types, "toc"))
        })
        .or(navs.first());
    let list = nav.and_then(|nav| nav.descendent_elements().find(|e| e.value().name() == "ol"));
    let mut toc = Vec::new();
    if let Some(list) = list {
        walk_nav_list(list, 0, &item.path, &mut toc);
    }
    toc
}

fn walk_nav_list(list: ElementRef<'_>, level: u32, base: &str, toc: &mut Vec<TocEntry>) {
    if level > MAX_TOC_DEPTH {
        return;
    }
    for li in list.child_elements().filter(|e| e.value().name() == "li") {
        // A `span` label is a heading without target: skipped, but its
        // children keep their structural depth.
        if let Some(label) = nav_label(li)
            && label.value().name() == "a"
            && let Some(href) = label.value().attr("href")
            && let Some(path) = resolve(base, href)
        {
            let mut title = collapse_whitespace(&label.text().collect::<String>());
            if title.is_empty() {
                title = collapse_whitespace(label.value().attr("title").unwrap_or_default());
            }
            toc.push(TocEntry {
                title,
                level,
                path,
                fragment: fragment(href),
            });
        }
        for sublist in li.child_elements().filter(is_list) {
            walk_nav_list(sublist, level + 1, base, toc);
        }
    }
}

/// The `a` or `span` labelling a nav `li`, outside its nested lists.
fn nav_label(li: ElementRef<'_>) -> Option<ElementRef<'_>> {
    let is_label = |e: &ElementRef<'_>| matches!(e.value().name(), "a" | "span");
    li.child_elements()
        .filter(|child| !is_list(child))
        .find_map(|child| child.descendent_elements().find(is_label))
}

fn is_list(element: &ElementRef<'_>) -> bool {
    matches!(element.value().name(), "ol" | "ul")
}

/// Table of contents from the EPUB 2 NCX.
pub(super) fn from_ncx<R: Read + Seek>(
    zip: &mut ZipArchive<R>,
    spine: Option<Node<'_, '_>>,
    manifest: &Manifest,
) -> Vec<TocEntry> {
    let item = spine
        .and_then(|s| s.attribute("toc"))
        .and_then(|id| manifest.get(id))
        .or_else(|| {
            manifest
                .items
                .iter()
                .find(|i| i.media_type == NCX_MEDIA_TYPE)
        });
    let Some(item) = item else {
        return Vec::new();
    };
    let Ok(text) = read_text(zip, &item.path) else {
        return Vec::new();
    };
    let Ok(doc) = parse_xml(&text, "NCX") else {
        return Vec::new();
    };
    let mut toc = Vec::new();
    if let Some(nav_map) = find_element(doc.root(), "navMap") {
        walk_nav_points(nav_map, 0, &item.path, &mut toc);
    }
    toc
}

fn walk_nav_points(parent: Node<'_, '_>, level: u32, base: &str, toc: &mut Vec<TocEntry>) {
    if level > MAX_TOC_DEPTH {
        return;
    }
    for point in parent.children().filter(|n| is_element(n, "navPoint")) {
        let src = child_element(point, "content").and_then(|c| c.attribute("src"));
        if let Some(src) = src
            && let Some(path) = resolve(base, src)
        {
            let title = child_element(point, "navLabel")
                .and_then(|label| child_element(label, "text"))
                .map(|text| collapse_whitespace(&node_text(text)))
                .unwrap_or_default();
            toc.push(TocEntry {
                title,
                level,
                path,
                fragment: fragment(src),
            });
        }
        walk_nav_points(point, level + 1, base, toc);
    }
}

/// Percent-decoded fragment of an href, if not empty.
fn fragment(href: &str) -> Option<String> {
    let (_, raw) = href.trim().split_once('#')?;
    let decoded = percent_decode(raw).unwrap_or_else(|| raw.to_owned());
    (!decoded.is_empty()).then_some(decoded)
}
