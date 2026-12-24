//! Reading the EPUB container: metadata, reading order (spine), table of
//! contents and cover image, as declared by the package document (OPF).

mod toc;

use std::collections::{HashMap, HashSet};
use std::io::{Read, Seek};

use roxmltree::{Document, Node, ParsingOptions};
use zip::ZipArchive;

use crate::document::epub::EpubError;
use crate::document::epub::html::{parse_document, svg_image_href};

/// Largest decompressed entry [`read_text`] accepts.
const MAX_ENTRY_SIZE: u64 = 32 * 1024 * 1024;
/// Caps the memory roxmltree may spend on one document.
const XML_NODES_LIMIT: u32 = 4_000_000;

const CONTAINER_PATH: &str = "META-INF/container.xml";
const ENCRYPTION_PATH: &str = "META-INF/encryption.xml";
const OPF_MEDIA_TYPE: &str = "application/oebps-package+xml";
/// Font obfuscation is not DRM: the IDPF and Adobe algorithms only mangle
/// embedded fonts, the text stays readable.
const FONT_OBFUSCATION: [&str; 2] = [
    "http://www.idpf.org/2008/embedding",
    "http://ns.adobe.com/pdf/enc#RC",
];
const FONT_EXTENSIONS: [&str; 4] = ["ttf", "otf", "woff", "woff2"];

/// One entry of the table of contents.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TocEntry {
    /// Label, whitespace collapsed.
    pub title: String,
    /// Nesting depth, 0 for top-level entries.
    pub level: u32,
    /// Zip path of the target document.
    pub path: String,
    /// Target element id within the document, percent-decoded.
    pub fragment: Option<String>,
}

/// What the reader needs from the package document.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Package {
    /// First non-empty `dc:title`, whitespace collapsed.
    pub title: Option<String>,
    /// First non-empty `dc:creator`, whitespace collapsed.
    pub author: Option<String>,
    /// First non-empty `dc:language`, whitespace collapsed.
    pub language: Option<String>,
    /// Zip paths of the chapters, in reading order (spine), only (X)HTML items.
    pub spine: Vec<String>,
    /// Table of contents, flattened in document order.
    pub toc: Vec<TocEntry>,
    /// Zip path of the cover image.
    pub cover: Option<String>,
}

/// A manifest item whose href resolved to a zip path.
struct Item {
    path: String,
    /// Lowercase, without parameters.
    media_type: String,
    properties: String,
}

#[derive(Default)]
struct Manifest {
    items: Vec<Item>,
    by_id: HashMap<String, usize>,
}

impl Manifest {
    fn parse(manifest: Option<Node<'_, '_>>, opf_path: &str) -> Self {
        let mut parsed = Manifest::default();
        let Some(manifest) = manifest else {
            return parsed;
        };
        for item in manifest.descendants().filter(|n| is_element(n, "item")) {
            let (Some(id), Some(href)) = (item.attribute("id"), item.attribute("href")) else {
                continue;
            };
            let Some(path) = resolve(opf_path, href) else {
                continue;
            };
            let id = id.trim();
            if parsed.by_id.contains_key(id) {
                continue;
            }
            let media_type = item.attribute("media-type").unwrap_or_default();
            let media_type = media_type.split(';').next().unwrap_or_default();
            parsed.by_id.insert(id.to_owned(), parsed.items.len());
            parsed.items.push(Item {
                path,
                media_type: media_type.trim().to_ascii_lowercase(),
                properties: item.attribute("properties").unwrap_or_default().to_owned(),
            });
        }
        parsed
    }

    fn get(&self, id: &str) -> Option<&Item> {
        self.by_id.get(id.trim()).and_then(|&i| self.items.get(i))
    }

    fn with_property(&self, property: &str) -> Option<&Item> {
        self.items
            .iter()
            .find(|item| has_token(&item.properties, property))
    }
}

/// Reads the container and package document of an EPUB.
///
/// Fails with [`EpubError::Drm`] when non-font resources are encrypted, and
/// with [`EpubError::Corrupt`] when the container, the package document or
/// the spine is missing. A broken table of contents or cover is not an error.
pub fn read_package<R: Read + Seek>(zip: &mut ZipArchive<R>) -> Result<Package, EpubError> {
    let container = read_text(zip, CONTAINER_PATH)?;
    check_encryption(zip)?;
    let opf_path = package_path(&container)?;
    let opf_text = read_text(zip, &opf_path)?;
    let opf = parse_xml(&opf_text, "package document")?;
    let metadata = find_element(opf.root(), "metadata");
    let manifest = Manifest::parse(find_element(opf.root(), "manifest"), &opf_path);
    let spine_element = find_element(opf.root(), "spine");
    let spine = read_spine(spine_element, &manifest);
    if spine.is_empty() {
        return Err(EpubError::Corrupt("empty spine".into()));
    }
    let cover = find_cover(zip, metadata, &manifest, &spine);
    let mut toc = toc::from_nav(zip, &manifest);
    if toc.is_empty() {
        toc = toc::from_ncx(zip, spine_element, &manifest);
    }
    Ok(Package {
        title: metadata.and_then(|m| dc_value(m, "title")),
        author: metadata.and_then(|m| dc_value(m, "creator")),
        language: metadata.and_then(|m| dc_value(m, "language")),
        spine,
        toc,
        cover,
    })
}

/// Resolves `href` relative to the folder of the zip path `base`:
/// percent-decodes it (%20 etc.), drops any `#fragment` (and `?query`),
/// handles `./` and `../`; returns None for absolute URLs (with a scheme)
/// or paths escaping the archive root.
///
/// An href that is only a fragment (`#note`) refers to `base` itself; a
/// path starting with `/` is taken from the archive root.
pub fn resolve(base: &str, href: &str) -> Option<String> {
    let href = href.trim_matches(|c: char| c.is_ascii_whitespace());
    if has_scheme(href) || href.starts_with("//") {
        return None;
    }
    let path = href.split(['#', '?']).next().unwrap_or_default();
    let decoded = percent_decode(path)?;
    let mut segments: Vec<&str> = Vec::new();
    if decoded.is_empty() {
        for segment in base.split('/') {
            push_segment(&mut segments, segment)?;
        }
    } else {
        if !decoded.starts_with('/') {
            let folder = base.rsplit_once('/').map_or("", |(folder, _)| folder);
            for segment in folder.split('/') {
                push_segment(&mut segments, segment)?;
            }
        }
        for segment in decoded.split('/') {
            push_segment(&mut segments, segment)?;
        }
    }
    (!segments.is_empty()).then(|| segments.join("/"))
}

/// Reads one entry as UTF-8 text (lossy), refusing entries over 32 MiB
/// decompressed (EpubError::Corrupt) — protects against hostile archives.
///
/// A byte-order mark is removed; UTF-16 text (with BOM) is transcoded.
/// Falls back to a case-insensitive name match, as some books get the case
/// of their hrefs wrong.
pub fn read_text<R: Read + Seek>(zip: &mut ZipArchive<R>, path: &str) -> Result<String, EpubError> {
    let index =
        find_entry(zip, path).ok_or_else(|| EpubError::Corrupt(format!("missing {path}")))?;
    let unreadable = || EpubError::Corrupt(format!("cannot read {path}"));
    let too_large = || EpubError::Corrupt(format!("{path} is too large"));
    let file = zip.by_index(index).map_err(|_| unreadable())?;
    // The declared size is only a hint from a possibly hostile header; the
    // `take` below is what actually bounds memory.
    if file.size() > MAX_ENTRY_SIZE {
        return Err(too_large());
    }
    let mut bytes = Vec::new();
    file.take(MAX_ENTRY_SIZE + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| unreadable())?;
    if bytes.len() as u64 > MAX_ENTRY_SIZE {
        return Err(too_large());
    }
    Ok(decode_text(&bytes))
}

pub(super) fn find_entry<R: Read + Seek>(zip: &ZipArchive<R>, path: &str) -> Option<usize> {
    zip.index_for_name(path).or_else(|| {
        (0..zip.len()).find(|&i| {
            zip.name_for_index(i)
                .is_some_and(|name| name.is_ok_and(|name| name.eq_ignore_ascii_case(path)))
        })
    })
}

fn decode_text(bytes: &[u8]) -> String {
    if let Some(rest) = bytes.strip_prefix(b"\xEF\xBB\xBF") {
        String::from_utf8_lossy(rest).into_owned()
    } else if let Some(rest) = bytes.strip_prefix(b"\xFF\xFE") {
        decode_utf16(rest, u16::from_le_bytes)
    } else if let Some(rest) = bytes.strip_prefix(b"\xFE\xFF") {
        decode_utf16(rest, u16::from_be_bytes)
    } else {
        String::from_utf8_lossy(bytes).into_owned()
    }
}

fn decode_utf16(bytes: &[u8], unit: fn([u8; 2]) -> u16) -> String {
    let (units, _odd_byte) = bytes.as_chunks::<2>();
    char::decode_utf16(units.iter().map(|&pair| unit(pair)))
        .map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER))
        .collect()
}

fn parse_xml<'a>(text: &'a str, what: &str) -> Result<Document<'a>, EpubError> {
    // DTDs are common in NCX and EPUB 2 files; roxmltree guards against
    // entity expansion attacks and never fetches external entities.
    let options = ParsingOptions {
        allow_dtd: true,
        nodes_limit: XML_NODES_LIMIT,
        ..ParsingOptions::default()
    };
    Document::parse_with_options(text, options)
        .map_err(|_| EpubError::Corrupt(format!("invalid XML in {what}")))
}

/// Path of the package document named by `META-INF/container.xml`.
fn package_path(container: &str) -> Result<String, EpubError> {
    let doc = parse_xml(container, "container.xml")?;
    let rootfiles: Vec<Node<'_, '_>> = doc
        .descendants()
        .filter(|n| is_element(n, "rootfile"))
        .collect();
    let chosen = rootfiles
        .iter()
        .find(|n| {
            n.attribute("media-type")
                .is_some_and(|t| t.trim().eq_ignore_ascii_case(OPF_MEDIA_TYPE))
        })
        .or(rootfiles.first());
    chosen
        .and_then(|n| n.attribute("full-path"))
        .map(|path| path.trim().trim_start_matches('/'))
        .filter(|path| !path.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| EpubError::Corrupt("no package document in container.xml".into()))
}

/// Fails with [`EpubError::Drm`] if `META-INF/encryption.xml` lists an
/// encrypted resource that is not an obfuscated font.
fn check_encryption<R: Read + Seek>(zip: &mut ZipArchive<R>) -> Result<(), EpubError> {
    if find_entry(zip, ENCRYPTION_PATH).is_none() {
        return Ok(());
    }
    let text = read_text(zip, ENCRYPTION_PATH)?;
    let doc = parse_xml(&text, "encryption.xml")?;
    for data in doc.descendants().filter(|n| is_element(n, "EncryptedData")) {
        // Direct children only: a nested KeyInfo/EncryptedKey carries the
        // key's own EncryptionMethod.
        let algorithm = child_element(data, "EncryptionMethod")
            .and_then(|m| m.attribute("Algorithm"))
            .unwrap_or_default()
            .trim();
        let target = child_element(data, "CipherData")
            .and_then(|c| child_element(c, "CipherReference"))
            .and_then(|r| r.attribute("URI"))
            .and_then(|uri| resolve("", uri));
        if !is_font(algorithm, target.as_deref()) {
            return Err(EpubError::Drm);
        }
    }
    Ok(())
}

fn is_font(algorithm: &str, path: Option<&str>) -> bool {
    let extension = path
        .map(|p| p.rsplit('/').next().unwrap_or(p))
        .and_then(|name| name.rsplit_once('.'))
        .map(|(_, extension)| extension);
    FONT_OBFUSCATION.contains(&algorithm)
        || extension.is_some_and(|e| FONT_EXTENSIONS.iter().any(|f| e.eq_ignore_ascii_case(f)))
}

fn read_spine(spine: Option<Node<'_, '_>>, manifest: &Manifest) -> Vec<String> {
    let Some(spine) = spine else {
        return Vec::new();
    };
    // A chapter listed twice would be shown twice and confuse position
    // lookups by path; keep its first occurrence.
    let mut seen = HashSet::new();
    spine
        .children()
        .filter(|n| is_element(n, "itemref"))
        .filter_map(|itemref| itemref.attribute("idref"))
        .filter_map(|id| manifest.get(id))
        .filter(|item| is_html(&item.media_type) && seen.insert(item.path.as_str()))
        .map(|item| item.path.clone())
        .collect()
}

fn find_cover<R: Read + Seek>(
    zip: &mut ZipArchive<R>,
    metadata: Option<Node<'_, '_>>,
    manifest: &Manifest,
    spine: &[String],
) -> Option<String> {
    if let Some(item) = manifest.with_property("cover-image") {
        return Some(item.path.clone());
    }
    // EPUB 2 `<meta name="cover" content="ID">`. Some books point it at an
    // XHTML cover page, which is not an image: then look inside the chapter.
    let meta_cover = metadata
        .and_then(|m| {
            m.descendants().find(|n| {
                is_element(n, "meta")
                    && n.attribute("name")
                        .is_some_and(|name| name.trim().eq_ignore_ascii_case("cover"))
            })
        })
        .and_then(|meta| meta.attribute("content"))
        .and_then(|id| manifest.get(id))
        .filter(|item| !is_html(&item.media_type));
    if let Some(item) = meta_cover {
        return Some(item.path.clone());
    }
    let first = spine.first()?;
    let html = read_text(zip, first).ok()?;
    first_image(&html, first)
}

/// First `<img src>` or SVG `<image href>` of a chapter, as a zip path.
fn first_image(html: &str, chapter_path: &str) -> Option<String> {
    let doc = parse_document(html);
    doc.root_element().descendent_elements().find_map(|el| {
        let element = el.value();
        let src = match element.name() {
            "img" => element.attr("src"),
            "image" => svg_image_href(element),
            _ => None,
        }?;
        if src.trim().is_empty() {
            return None;
        }
        resolve(chapter_path, src)
    })
}

/// First non-empty Dublin Core element of that local name (case-insensitive,
/// for OEB 1.x style `dc:Title`).
fn dc_value(metadata: Node<'_, '_>, name: &str) -> Option<String> {
    metadata
        .descendants()
        .filter(|n| n.is_element() && n.tag_name().name().eq_ignore_ascii_case(name))
        .map(|n| collapse_whitespace(&node_text(n)))
        .find(|value| !value.is_empty())
}

fn is_html(media_type: &str) -> bool {
    matches!(media_type, "application/xhtml+xml" | "text/html")
}

fn is_element(node: &Node<'_, '_>, local_name: &str) -> bool {
    node.is_element() && node.tag_name().name() == local_name
}

fn find_element<'a, 'i>(root: Node<'a, 'i>, local_name: &str) -> Option<Node<'a, 'i>> {
    root.descendants().find(|n| is_element(n, local_name))
}

fn child_element<'a, 'i>(parent: Node<'a, 'i>, local_name: &str) -> Option<Node<'a, 'i>> {
    parent.children().find(|n| is_element(n, local_name))
}

fn node_text(node: Node<'_, '_>) -> String {
    // `Node::text` of an element is its first text child: keep text nodes
    // only, or that text would be counted twice.
    node.descendants()
        .filter(Node::is_text)
        .filter_map(|n| n.text())
        .collect()
}

fn has_token(list: &str, token: &str) -> bool {
    list.split_ascii_whitespace().any(|t| t == token)
}

fn collapse_whitespace(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// True for `scheme:...` (RFC 3986), which never names a file in the archive.
fn has_scheme(href: &str) -> bool {
    let Some((scheme, _)) = href.split_once(':') else {
        return false;
    };
    let mut chars = scheme.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphabetic())
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
}

fn push_segment<'a>(segments: &mut Vec<&'a str>, segment: &'a str) -> Option<()> {
    match segment {
        "" | "." => {}
        ".." => {
            segments.pop()?;
        }
        _ => segments.push(segment),
    }
    Some(())
}

/// Decodes `%XX` escapes; a `%` not followed by two hex digits is kept.
/// None if the result is not UTF-8.
fn percent_decode(text: &str) -> Option<String> {
    if !text.contains('%') {
        return Some(text.to_owned());
    }
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while let Some(&byte) = bytes.get(i) {
        let escaped = (byte == b'%')
            .then(|| {
                Some((
                    hex_value(*bytes.get(i + 1)?)?,
                    hex_value(*bytes.get(i + 2)?)?,
                ))
            })
            .flatten();
        match escaped {
            Some((high, low)) => {
                out.push(high << 4 | low);
                i += 3;
            }
            None => {
                out.push(byte);
                i += 1;
            }
        }
    }
    String::from_utf8(out).ok()
}

fn hex_value(digit: u8) -> Option<u8> {
    char::from(digit)
        .to_digit(16)
        .and_then(|value| u8::try_from(value).ok())
}

#[cfg(test)]
mod tests;
