use std::io::{Cursor, Write};

use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

use super::*;

type Archive = ZipArchive<Cursor<Vec<u8>>>;

const CONTAINER: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container">
  <rootfiles>
    <rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/>
  </rootfiles>
</container>"#;

fn archive(files: &[(&str, &str)]) -> Archive {
    archive_bytes(
        files
            .iter()
            .map(|&(name, text)| (name, text.as_bytes().to_vec())),
    )
}

fn archive_bytes<'a>(files: impl IntoIterator<Item = (&'a str, Vec<u8>)>) -> Archive {
    let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
    for (name, bytes) in files {
        writer.start_file(name, options).unwrap();
        writer.write_all(&bytes).unwrap();
    }
    let bytes = writer.finish().unwrap().into_inner();
    ZipArchive::new(Cursor::new(bytes)).unwrap()
}

fn opf(metadata: &str, manifest: &str, spine: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="id">
  <metadata xmlns:dc="http://purl.org/dc/elements/1.1/">{metadata}</metadata>
  <manifest>{manifest}</manifest>
  {spine}
</package>"#
    )
}

fn chapter(body: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<html xmlns="http://www.w3.org/1999/xhtml" xmlns:epub="http://www.idpf.org/2007/ops">
<head><title>t</title></head><body>{body}</body></html>"#
    )
}

/// A minimal book with one chapter, plus extra manifest items and files.
fn book(metadata: &str, manifest: &str, extra: &[(&str, &str)]) -> Archive {
    let manifest = format!(
        r#"<item id="c1" href="Text/c1.xhtml" media-type="application/xhtml+xml"/>{manifest}"#
    );
    let package = opf(
        metadata,
        &manifest,
        r#"<spine><itemref idref="c1"/></spine>"#,
    );
    let c1 = chapter("<p>Hello</p>");
    let mut files = vec![
        ("META-INF/container.xml", CONTAINER),
        ("OEBPS/content.opf", package.as_str()),
        ("OEBPS/Text/c1.xhtml", c1.as_str()),
    ];
    files.extend_from_slice(extra);
    archive(&files)
}

fn corrupt(result: Result<Package, EpubError>) -> String {
    match result {
        Err(EpubError::Corrupt(message)) => message,
        other => panic!("expected Corrupt, got {other:?}"),
    }
}

#[test]
fn reads_metadata_and_spine_order() {
    let metadata = r#"
        <dc:title>  The   Long
            Title </dc:title>
        <dc:title>Subtitle</dc:title>
        <dc:creator> Jane Doe </dc:creator>
        <dc:creator>Second Author</dc:creator>
        <dc:language>
           fr-CA
        </dc:language>"#;
    let manifest = r#"
        <item id="c1" href="Text/one.xhtml" media-type="application/xhtml+xml"/>
        <item id="c2" href="Text/two.html" media-type="text/html"/>
        <item id="css" href="Styles/style.css" media-type="text/css"/>
        <item id="pic" href="Images/a.png" media-type="image/png"/>"#;
    let spine = r#"<spine>
        <itemref idref="c2"/><itemref idref="css"/><itemref idref="c1"/>
        <itemref idref="pic"/><itemref idref="missing"/><itemref idref="c2"/>
    </spine>"#;
    let package = opf(metadata, manifest, spine);
    let mut zip = archive(&[
        ("META-INF/container.xml", CONTAINER),
        ("OEBPS/content.opf", &package),
    ]);
    let package = read_package(&mut zip).unwrap();
    assert_eq!(package.title.as_deref(), Some("The Long Title"));
    assert_eq!(package.author.as_deref(), Some("Jane Doe"));
    assert_eq!(package.language.as_deref(), Some("fr-CA"));
    assert_eq!(
        package.spine,
        ["OEBPS/Text/two.html", "OEBPS/Text/one.xhtml"]
    );
    assert!(package.toc.is_empty());
    assert_eq!(package.cover, None);
}

#[test]
fn empty_metadata_is_none() {
    let metadata = "<dc:title/><dc:language>   </dc:language>";
    let package = read_package(&mut book(metadata, "", &[])).unwrap();
    assert_eq!(package.title, None);
    assert_eq!(package.author, None);
    assert_eq!(package.language, None);
}

#[test]
fn container_prefers_the_oebps_rootfile() {
    let container = r#"<container xmlns="urn:oasis:names:tc:opendocument:xmlns:container">
      <rootfiles>
        <rootfile full-path="other.pdf" media-type="application/pdf"/>
        <rootfile full-path="book/package.opf" media-type="application/oebps-package+xml"/>
      </rootfiles></container>"#;
    let package = opf(
        "<dc:title>T</dc:title>",
        r#"<item id="c" href="c.xhtml" media-type="application/xhtml+xml"/>"#,
        r#"<spine><itemref idref="c"/></spine>"#,
    );
    let mut zip = archive(&[
        ("META-INF/container.xml", container),
        ("book/package.opf", &package),
    ]);
    assert_eq!(read_package(&mut zip).unwrap().spine, ["book/c.xhtml"]);
}

#[test]
fn hrefs_are_percent_decoded_and_dot_segments_resolved() {
    let container = CONTAINER.replace("OEBPS/content.opf", "OEBPS/pkg/content.opf");
    let package = opf(
        "",
        r#"<item id="c" href="../Text/Chapter%201%C3%A9.xhtml" media-type="application/xhtml+xml"/>
           <item id="d" href="./sub/../d.xhtml" media-type="application/xhtml+xml"/>
           <item id="out" href="../../../escape.xhtml" media-type="application/xhtml+xml"/>"#,
        r#"<spine><itemref idref="c"/><itemref idref="d"/><itemref idref="out"/></spine>"#,
    );
    let mut zip = archive(&[
        ("META-INF/container.xml", &container),
        ("OEBPS/pkg/content.opf", &package),
    ]);
    let package = read_package(&mut zip).unwrap();
    assert_eq!(
        package.spine,
        ["OEBPS/Text/Chapter 1é.xhtml", "OEBPS/pkg/d.xhtml"]
    );
}

#[test]
fn cover_from_cover_image_property() {
    let manifest = r#"
        <item id="other" href="Images/other.jpg" media-type="image/jpeg"/>
        <item id="cov" href="Images/cover.jpg" media-type="image/jpeg" properties="svg cover-image"/>"#;
    let metadata = r#"<meta name="cover" content="other"/>"#;
    let package = read_package(&mut book(metadata, manifest, &[])).unwrap();
    assert_eq!(package.cover.as_deref(), Some("OEBPS/Images/cover.jpg"));
}

#[test]
fn cover_from_meta_name_cover() {
    let manifest = r#"<item id="cover-img" href="Images/c%20v.png" media-type="image/png"/>"#;
    let metadata = r#"<meta name="cover" content="cover-img"/>"#;
    let package = read_package(&mut book(metadata, manifest, &[])).unwrap();
    assert_eq!(package.cover.as_deref(), Some("OEBPS/Images/c v.png"));
}

#[test]
fn cover_from_first_chapter_image() {
    let first = chapter(
        r#"<div><svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink">
             <image width="600" height="800" xlink:href="../Images/cover.jpeg"/></svg></div>
           <p><img src="../Images/later.png"/></p>"#,
    );
    let second = chapter(r#"<img src="x.png"/>"#);
    let package = opf(
        // A meta cover naming a page rather than an image is not used.
        r#"<meta name="cover" content="c1"/>"#,
        r#"<item id="c1" href="Text/c1.xhtml" media-type="application/xhtml+xml"/>
           <item id="c2" href="Text/c2.xhtml" media-type="application/xhtml+xml"/>"#,
        r#"<spine><itemref idref="c1"/><itemref idref="c2"/></spine>"#,
    );
    let mut zip = archive(&[
        ("META-INF/container.xml", CONTAINER),
        ("OEBPS/content.opf", &package),
        ("OEBPS/Text/c1.xhtml", &first),
        ("OEBPS/Text/c2.xhtml", &second),
    ]);
    let package = read_package(&mut zip).unwrap();
    assert_eq!(package.cover.as_deref(), Some("OEBPS/Images/cover.jpeg"));

    let html_img = chapter(r#"<p>Title</p><p><img alt="" src="../Images/c.gif"/></p>"#);
    assert_eq!(
        first_image(&html_img, "OEBPS/Text/c1.xhtml").as_deref(),
        Some("OEBPS/Images/c.gif")
    );
    assert_eq!(first_image(&chapter("<p>no image</p>"), "c.xhtml"), None);
}

const NAV: &str = r##"<?xml version="1.0" encoding="UTF-8"?>
<html xmlns="http://www.w3.org/1999/xhtml" xmlns:epub="http://www.idpf.org/2007/ops">
<head><title>Contents</title></head>
<body>
  <nav epub:type="landmarks"><ol><li><a href="Text/c1.xhtml">Start</a></li></ol></nav>
  <nav epub:type="toc" id="toc">
    <h1>Contents</h1>
    <ol>
      <li><a href="Text/c1.xhtml">  Part
          One </a>
        <ol>
          <li><a href="Text/c1.xhtml#s%C3%A9c-1">Section <em>1</em></a></li>
          <li><span>Unlinked heading</span>
            <ol><li><a href="Text/c2.xhtml#deep">Deep</a></li></ol>
          </li>
        </ol>
      </li>
      <li><a href="http://example.com/">External</a></li>
      <li><a href="Text/c2.xhtml">Part Two</a></li>
    </ol>
  </nav>
</body></html>"##;

#[test]
fn toc_from_nav_document() {
    let manifest =
        r#"<item id="nav" href="nav.xhtml" media-type="application/xhtml+xml" properties="nav"/>"#;
    let mut zip = book("", manifest, &[("OEBPS/nav.xhtml", NAV)]);
    let toc = read_package(&mut zip).unwrap().toc;
    let entry = |title: &str, level, path: &str, fragment: Option<&str>| TocEntry {
        title: title.into(),
        level,
        path: path.into(),
        fragment: fragment.map(Into::into),
    };
    assert_eq!(
        toc,
        [
            entry("Part One", 0, "OEBPS/Text/c1.xhtml", None),
            entry("Section 1", 1, "OEBPS/Text/c1.xhtml", Some("séc-1")),
            entry("Deep", 2, "OEBPS/Text/c2.xhtml", Some("deep")),
            entry("Part Two", 0, "OEBPS/Text/c2.xhtml", None),
        ]
    );
}

#[test]
fn nav_without_toc_type_uses_first_nav() {
    let nav =
        r#"<html><body><nav><ol><li><a href="c1.xhtml#a">A</a></li></ol></nav></body></html>"#;
    let manifest = r#"<item id="nav" href="Text/nav.xhtml" media-type="application/xhtml+xml" properties="nav"/>"#;
    let mut zip = book("", manifest, &[("OEBPS/Text/nav.xhtml", nav)]);
    let toc = read_package(&mut zip).unwrap().toc;
    assert_eq!(toc.len(), 1);
    assert_eq!(toc[0].path, "OEBPS/Text/c1.xhtml");
    assert_eq!(toc[0].fragment.as_deref(), Some("a"));
}

const NCX: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE ncx PUBLIC "-//NISO//DTD ncx 2005-1//EN" "http://www.daisy.org/z3986/2005/ncx-2005-1.dtd">
<ncx xmlns="http://www.daisy.org/z3986/2005/ncx/" version="2005-1">
  <navMap>
    <navPoint id="p1" playOrder="1">
      <navLabel><text>Chapter
         One</text></navLabel>
      <content src="Text/c1.xhtml"/>
      <navPoint id="p2" playOrder="2">
        <navLabel><text>Scene 1</text></navLabel>
        <content src="Text/c1.xhtml#scene1"/>
      </navPoint>
      <navPoint id="p3"><navLabel><text>No target</text></navLabel></navPoint>
    </navPoint>
    <navPoint id="p4" playOrder="3">
      <navLabel><text>Chapter Two</text></navLabel>
      <content src="Text/c%202.xhtml"/>
    </navPoint>
  </navMap>
</ncx>"#;

fn ncx_book(manifest_extra: &str, extra: &[(&str, &str)]) -> Archive {
    let manifest = format!(
        r#"<item id="c1" href="Text/c1.xhtml" media-type="application/xhtml+xml"/>
           <item id="ncx" href="toc.ncx" media-type="application/x-dtbncx+xml"/>{manifest_extra}"#
    );
    let package = opf(
        "",
        &manifest,
        r#"<spine toc="ncx"><itemref idref="c1"/></spine>"#,
    );
    let mut files = vec![
        ("META-INF/container.xml", CONTAINER),
        ("OEBPS/content.opf", package.as_str()),
        ("OEBPS/toc.ncx", NCX),
    ];
    files.extend_from_slice(extra);
    archive(&files)
}

#[test]
fn toc_from_ncx_when_there_is_no_nav() {
    let toc = read_package(&mut ncx_book("", &[])).unwrap().toc;
    let summary: Vec<_> = toc
        .iter()
        .map(|e| {
            (
                e.title.as_str(),
                e.level,
                e.path.as_str(),
                e.fragment.as_deref(),
            )
        })
        .collect();
    assert_eq!(
        summary,
        [
            ("Chapter One", 0, "OEBPS/Text/c1.xhtml", None),
            ("Scene 1", 1, "OEBPS/Text/c1.xhtml", Some("scene1")),
            ("Chapter Two", 0, "OEBPS/Text/c 2.xhtml", None),
        ]
    );
}

#[test]
fn toc_falls_back_to_ncx_when_nav_is_empty() {
    let nav = r#"<html><body><nav epub:type="toc"><ol></ol></nav></body></html>"#;
    let manifest =
        r#"<item id="nav" href="nav.xhtml" media-type="application/xhtml+xml" properties="nav"/>"#;
    let toc = read_package(&mut ncx_book(manifest, &[("OEBPS/nav.xhtml", nav)]))
        .unwrap()
        .toc;
    assert_eq!(toc.len(), 3);
    assert_eq!(toc[0].title, "Chapter One");
}

fn encryption(entries: &[(&str, &str)]) -> String {
    let data: String = entries
        .iter()
        .map(|(algorithm, uri)| {
            format!(
                r#"<enc:EncryptedData xmlns:enc="http://www.w3.org/2001/04/xmlenc#">
                     <enc:EncryptionMethod Algorithm="{algorithm}"/>
                     <KeyInfo xmlns="http://www.w3.org/2000/09/xmldsig#">
                       <enc:EncryptedKey><enc:EncryptionMethod Algorithm="http://www.idpf.org/2008/embedding"/></enc:EncryptedKey>
                     </KeyInfo>
                     <enc:CipherData><enc:CipherReference URI="{uri}"/></enc:CipherData>
                   </enc:EncryptedData>"#
            )
        })
        .collect();
    format!(
        r#"<encryption xmlns="urn:oasis:names:tc:opendocument:xmlns:container">{data}</encryption>"#
    )
}

#[test]
fn encrypted_text_is_drm() {
    let xml = encryption(&[
        ("http://www.idpf.org/2008/embedding", "OEBPS/Fonts/a.otf"),
        (
            "http://www.w3.org/2001/04/xmlenc#aes128-cbc",
            "OEBPS/Text/c1.xhtml",
        ),
    ]);
    let result = read_package(&mut book("", "", &[("META-INF/encryption.xml", &xml)]));
    assert!(matches!(result, Err(EpubError::Drm)), "{result:?}");
}

#[test]
fn obfuscated_fonts_are_not_drm() {
    let xml = encryption(&[
        ("http://www.idpf.org/2008/embedding", "OEBPS/Fonts/a.bin"),
        ("http://ns.adobe.com/pdf/enc#RC", "OEBPS/Fonts/b"),
        (
            "http://www.w3.org/2001/04/xmlenc#aes128-cbc",
            "OEBPS/Fonts/c.WOFF2",
        ),
        (
            "http://www.w3.org/2001/04/xmlenc#aes128-cbc",
            "OEBPS/Fonts/d%20e.ttf",
        ),
    ]);
    let result = read_package(&mut book("", "", &[("META-INF/encryption.xml", &xml)]));
    assert_eq!(result.unwrap().spine, ["OEBPS/Text/c1.xhtml"]);
}

#[test]
fn missing_container_or_package_is_corrupt() {
    let message = corrupt(read_package(&mut archive(&[(
        "mimetype",
        "application/epub+zip",
    )])));
    assert!(message.contains("container.xml"), "{message}");

    let mut zip = archive(&[("META-INF/container.xml", CONTAINER)]);
    let message = corrupt(read_package(&mut zip));
    assert!(message.contains("OEBPS/content.opf"), "{message}");

    let mut zip = archive(&[
        (
            "META-INF/container.xml",
            "<container><rootfiles/></container>",
        ),
        ("OEBPS/content.opf", "<package/>"),
    ]);
    corrupt(read_package(&mut zip));

    let mut zip = archive(&[
        ("META-INF/container.xml", CONTAINER),
        ("OEBPS/content.opf", "<package><metadata>"),
    ]);
    corrupt(read_package(&mut zip));
}

#[test]
fn empty_spine_is_corrupt() {
    let package = opf(
        "",
        r#"<item id="css" href="s.css" media-type="text/css"/>"#,
        r#"<spine><itemref idref="css"/></spine>"#,
    );
    let mut zip = archive(&[
        ("META-INF/container.xml", CONTAINER),
        ("OEBPS/content.opf", &package),
    ]);
    assert_eq!(corrupt(read_package(&mut zip)), "empty spine");
}

#[test]
fn resolve_edge_cases() {
    let base = "OEBPS/Text/ch1.xhtml";
    assert_eq!(
        resolve(base, "ch2.xhtml").as_deref(),
        Some("OEBPS/Text/ch2.xhtml")
    );
    assert_eq!(
        resolve(base, "../Images/a%20b.png#x").as_deref(),
        Some("OEBPS/Images/a b.png")
    );
    assert_eq!(
        resolve(base, "./a/./b/../c.png").as_deref(),
        Some("OEBPS/Text/a/c.png")
    );
    assert_eq!(
        resolve(base, "%2E%2E/up.png").as_deref(),
        Some("OEBPS/up.png")
    );
    assert_eq!(resolve(base, "/root.png").as_deref(), Some("root.png"));
    assert_eq!(resolve(base, "#note").as_deref(), Some(base));
    assert_eq!(
        resolve(base, "100%.png").as_deref(),
        Some("OEBPS/Text/100%.png")
    );
    assert_eq!(
        resolve(base, "c.xhtml?q=1").as_deref(),
        Some("OEBPS/Text/c.xhtml")
    );
    assert_eq!(resolve("ch.xhtml", "img.png").as_deref(), Some("img.png"));
    assert_eq!(resolve("", "META-INF/../a.otf").as_deref(), Some("a.otf"));
    // Escaping the archive root.
    assert_eq!(resolve(base, "../../../x.png"), None);
    assert_eq!(resolve(base, "%2e%2e/%2e%2e/%2e%2e/x.png"), None);
    assert_eq!(resolve("a.xhtml", ".."), None);
    // Absolute URLs.
    assert_eq!(resolve(base, "http://example.com/a.png"), None);
    assert_eq!(resolve(base, "mailto:someone@example.com"), None);
    assert_eq!(resolve(base, "data:image/png;base64,AAAA"), None);
    assert_eq!(resolve(base, "//example.com/a.png"), None);
    // Not UTF-8 once decoded.
    assert_eq!(resolve(base, "%FF.png"), None);
}

#[test]
fn read_text_strips_bom_and_decodes_utf16() {
    let utf16: Vec<u8> = [0xFF, 0xFE]
        .into_iter()
        .chain("Été".encode_utf16().flat_map(u16::to_le_bytes))
        .collect();
    let mut zip = archive_bytes([
        ("bom.txt", b"\xEF\xBB\xBFhello".to_vec()),
        ("utf16.txt", utf16),
        ("bad.txt", b"a\xFFb".to_vec()),
        ("Mixed/Case.xhtml", b"case".to_vec()),
    ]);
    assert_eq!(read_text(&mut zip, "bom.txt").unwrap(), "hello");
    assert_eq!(read_text(&mut zip, "utf16.txt").unwrap(), "Été");
    assert_eq!(read_text(&mut zip, "bad.txt").unwrap(), "a\u{FFFD}b");
    assert_eq!(read_text(&mut zip, "mixed/case.XHTML").unwrap(), "case");
    assert!(matches!(
        read_text(&mut zip, "nope.txt"),
        Err(EpubError::Corrupt(_))
    ));
}

#[test]
fn read_text_refuses_huge_entries() {
    let size = usize::try_from(MAX_ENTRY_SIZE).unwrap() + 1;
    let mut zip = archive_bytes([("big.txt", vec![b'a'; size])]);
    let error = read_text(&mut zip, "big.txt").unwrap_err();
    assert!(
        matches!(error, EpubError::Corrupt(ref m) if m.contains("too large")),
        "{error}"
    );
}
