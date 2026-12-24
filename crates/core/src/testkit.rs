//! Synthetic documents for tests and demonstrations. Nothing here comes
//! from a real book: every page is drawn by code.

use crate::document::{DocError, PdfEngine};
use image::{Rgb, RgbImage};
use std::io::Write;
use std::path::{Path, PathBuf};

/// 5 × 7 glyphs of the digits, one row per byte, most significant bit left.
const DIGITS: [[u8; 7]; 10] = [
    [0x0E, 0x11, 0x13, 0x15, 0x19, 0x11, 0x0E],
    [0x04, 0x0C, 0x04, 0x04, 0x04, 0x04, 0x0E],
    [0x0E, 0x11, 0x01, 0x02, 0x04, 0x08, 0x1F],
    [0x1F, 0x02, 0x04, 0x02, 0x01, 0x11, 0x0E],
    [0x02, 0x06, 0x0A, 0x12, 0x1F, 0x02, 0x02],
    [0x1F, 0x10, 0x1E, 0x01, 0x01, 0x11, 0x0E],
    [0x06, 0x08, 0x10, 0x1E, 0x11, 0x11, 0x0E],
    [0x1F, 0x01, 0x02, 0x04, 0x08, 0x08, 0x08],
    [0x0E, 0x11, 0x11, 0x0E, 0x11, 0x11, 0x0E],
    [0x0E, 0x11, 0x11, 0x0F, 0x01, 0x02, 0x0C],
];

/// Draws `number` with the bitmap font, each font pixel a `scale`-sized square.
pub fn draw_number(img: &mut RgbImage, number: u32, x: u32, y: u32, scale: u32, color: Rgb<u8>) {
    for (n, ch) in number.to_string().bytes().enumerate() {
        let glyph = DIGITS[usize::from(ch - b'0')];
        let left = x + n as u32 * 6 * scale;
        for (row, bits) in glyph.iter().enumerate() {
            for col in 0..5u32 {
                if bits & (0x10 >> col) != 0 {
                    fill_rect(
                        img,
                        left + col * scale,
                        y + row as u32 * scale,
                        scale,
                        scale,
                        color,
                    );
                }
            }
        }
    }
}

fn fill_rect(img: &mut RgbImage, x: u32, y: u32, w: u32, h: u32, color: Rgb<u8>) {
    for py in y..(y + h).min(img.height()) {
        for px in x..(x + w).min(img.width()) {
            img.put_pixel(px, py, color);
        }
    }
}

fn fill_circle(img: &mut RgbImage, cx: i64, cy: i64, r: i64, color: Rgb<u8>) {
    for py in (cy - r).max(0)..(cy + r).min(i64::from(img.height())) {
        for px in (cx - r).max(0)..(cx + r).min(i64::from(img.width())) {
            if (px - cx).pow(2) + (py - cy).pow(2) <= r * r {
                img.put_pixel(px as u32, py as u32, color);
            }
        }
    }
}

fn hue(index: u32) -> [f32; 3] {
    let palette = [
        [180.0, 83.0, 42.0],
        [42.0, 110.0, 180.0],
        [60.0, 150.0, 90.0],
        [150.0, 70.0, 160.0],
    ];
    palette[(index % 4) as usize]
}

/// A comic page: gradient background, panels with shapes, page number.
pub fn comic_page(index: u32, width: u32, height: u32) -> RgbImage {
    let base = hue(index);
    let mut img = RgbImage::from_fn(width, height, |x, y| {
        let t = y as f32 / height as f32;
        let s = x as f32 / width as f32;
        Rgb([
            (base[0] * (1.0 - t) + 240.0 * t * s).min(255.0) as u8,
            (base[1] * (1.0 - t) + 230.0 * t).min(255.0) as u8,
            (base[2] * (1.0 - t * 0.5) + 60.0 * s).min(255.0) as u8,
        ])
    });
    let margin = width / 20;
    let panel_h = (height - 4 * margin) / 3;
    for panel in 0..3u32 {
        let top = margin + panel * (panel_h + margin);
        let (x0, w) = (margin, width - 2 * margin);
        fill_rect(
            &mut img,
            x0 - 4,
            top - 4,
            w + 8,
            panel_h + 8,
            Rgb([20, 20, 20]),
        );
        fill_rect(&mut img, x0, top, w, panel_h, Rgb([250, 248, 240]));
        let r = i64::from(panel_h / 4 + (index * 7 + panel * 13) % (panel_h / 6).max(1));
        let cx = i64::from(x0 + w / 4 + (index * 31 + panel * 57) % (w / 2));
        fill_circle(
            &mut img,
            cx,
            i64::from(top + panel_h / 2),
            r,
            Rgb([base[0] as u8, 120, base[2] as u8]),
        );
        fill_rect(
            &mut img,
            x0 + w * 2 / 3,
            top + panel_h / 5,
            w / 5,
            panel_h * 3 / 5,
            Rgb([40, 40, 60]),
        );
    }
    // Page number in the corner of the last panel.
    let scale = width / 60;
    let last_bottom = margin + 3 * panel_h + 2 * margin;
    draw_number(
        &mut img,
        index + 1,
        margin + scale,
        last_bottom - 8 * scale,
        scale,
        Rgb([30, 30, 30]),
    );
    img
}

/// A tall strip for vertical reading.
pub fn webtoon_page(index: u32, width: u32, height: u32) -> RgbImage {
    let base = hue(index);
    let mut img = RgbImage::from_fn(width, height, |x, y| {
        let t = (y as f32 / height as f32 * 6.0).sin() * 0.5 + 0.5;
        Rgb([
            (base[0] * t + 230.0 * (1.0 - t)) as u8,
            (base[1] * t + 225.0 * (1.0 - t)) as u8,
            (base[2] * t + 215.0 * (1.0 - t) + x as f32 / width as f32 * 20.0).min(255.0) as u8,
        ])
    });
    let scale = width / 40;
    for block in 0..height / 1500 {
        let top = block * 1500 + 200;
        fill_rect(
            &mut img,
            width / 10,
            top,
            width * 8 / 10,
            900,
            Rgb([250, 250, 250]),
        );
        fill_circle(
            &mut img,
            i64::from(width / 2),
            i64::from(top + 520),
            300,
            Rgb([base[0] as u8, 90, 90]),
        );
        draw_number(
            &mut img,
            index * 10 + block + 1,
            width / 10 + 20,
            top + 20,
            scale,
            Rgb([30, 30, 30]),
        );
    }
    img
}

fn jpeg(img: &RgbImage) -> std::io::Result<Vec<u8>> {
    let mut out = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 85)
        .encode_image(img)
        .map_err(std::io::Error::other)?;
    Ok(out)
}

/// Writes a CBZ of `pages` comic pages. With `extras`, also adds entries that
/// must be ignored (hidden files, macOS metadata, an XML file).
pub fn write_cbz(path: &Path, pages: u32, extras: bool) -> std::io::Result<()> {
    let mut zip = zip::ZipWriter::new(std::fs::File::create(path)?);
    let options =
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    // Written out of order: the reader must sort them naturally.
    let mut order: Vec<u32> = (0..pages).collect();
    order.reverse();
    for index in order {
        let folder = if index < pages / 2 {
            "part 1"
        } else {
            "part 2"
        };
        zip.start_file(format!("{folder}/page{}.jpg", index + 1), options)
            .map_err(std::io::Error::other)?;
        zip.write_all(&jpeg(&comic_page(index, 1000, 1500))?)?;
    }
    if extras {
        for name in [
            "__MACOSX/part 1/._page1.jpg",
            "part 1/.thumb.jpg",
            "ComicInfo.xml",
        ] {
            zip.start_file(name, options)
                .map_err(std::io::Error::other)?;
            zip.write_all(b"not a page")?;
        }
    }
    zip.finish().map_err(std::io::Error::other)?;
    Ok(())
}

/// Writes `count` small two-page comics into `dir`, to fill a library.
pub fn write_many(dir: &Path, count: u32) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let options =
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    for book in 0..count {
        let mut zip = zip::ZipWriter::new(std::fs::File::create(
            dir.join(format!("Book {:03}.cbz", book + 1)),
        )?);
        for page in 0..2 {
            zip.start_file(format!("{}.jpg", page + 1), options)
                .map_err(std::io::Error::other)?;
            zip.write_all(&jpeg(&comic_page(book + page, 200, 300))?)?;
        }
        zip.finish().map_err(std::io::Error::other)?;
    }
    Ok(())
}

/// Writes the demonstration documents into `dir`; returns the books written.
pub fn write_demo(engine: PdfEngine, dir: &Path) -> Result<Vec<PathBuf>, DocError> {
    std::fs::create_dir_all(dir)?;
    let books = vec![
        dir.join("Demo document.pdf"),
        dir.join("Demo comic.cbz"),
        dir.join("Demo webtoon"),
        dir.join("Demo book.epub"),
    ];
    write_pdf(engine, &books[0], 300)?;
    write_cbz(&books[1], 24, false)?;
    write_webtoon(&books[2], 12, 800, 6000)?;
    write_epub(&books[3], 12)?;
    Ok(books)
}

/// Writes `count` tall images into `dir`.
pub fn write_webtoon(dir: &Path, count: u32, width: u32, height: u32) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    for index in 0..count {
        std::fs::write(
            dir.join(format!("{:02}.jpg", index + 1)),
            jpeg(&webtoon_page(index, width, height))?,
        )?;
    }
    Ok(())
}

const WORDS: [&str; 16] = [
    "lorem",
    "ipsum",
    "dolor",
    "sit",
    "amet",
    "consectetur",
    "adipiscing",
    "elit",
    "sed",
    "do",
    "eiusmod",
    "tempor",
    "incididunt",
    "ut",
    "labore",
    "magna",
];

/// Placeholder text, deterministic for a given seed.
pub fn filler_words(seed: u32, count: usize) -> String {
    let mut state = seed.wrapping_mul(2_654_435_761).wrapping_add(1);
    (0..count)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            WORDS[(state % WORDS.len() as u32) as usize]
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Writes a PDF of `pages` pages of text with page numbers; a few pages are
/// landscape or letter-sized. Page `n` contains the word `marker<n>`.
pub fn write_pdf(engine: PdfEngine, path: &Path, pages: u32) -> Result<(), DocError> {
    use pdfium_render::prelude::*;
    let pdf_err = |e: PdfiumError| DocError::Corrupt(e.to_string());
    let mut document = engine.create_document().map_err(pdf_err)?;
    let font = document.fonts_mut().helvetica();
    let bold = document.fonts_mut().helvetica_bold();
    for index in 0..pages {
        let size = match index % 50 {
            7 => PdfPagePaperSize::a4r(),
            23 => PdfPagePaperSize::from_points(PdfPoints::new(612.0), PdfPoints::new(792.0)),
            _ => PdfPagePaperSize::a4(),
        };
        let mut page = document
            .pages_mut()
            .create_page_at_end(size)
            .map_err(pdf_err)?;
        let height = page.height().value;
        let objects = page.objects_mut();
        objects
            .create_text_object(
                PdfPoints::new(56.0),
                PdfPoints::new(height - 72.0),
                format!("Chapter {}", index / 10 + 1),
                bold,
                PdfPoints::new(20.0),
            )
            .map_err(pdf_err)?;
        let lines = ((height - 200.0) / 20.0).clamp(1.0, 30.0) as u32;
        for line in 0..lines {
            let text = if line == 3 {
                format!(
                    "marker{} {}",
                    index + 1,
                    filler_words(index * 100 + line, 6)
                )
            } else {
                filler_words(index * 100 + line, 10)
            };
            objects
                .create_text_object(
                    PdfPoints::new(56.0),
                    PdfPoints::new(height - 110.0 - line as f32 * 20.0),
                    text,
                    font,
                    PdfPoints::new(11.0),
                )
                .map_err(pdf_err)?;
        }
        objects
            .create_text_object(
                PdfPoints::new(56.0),
                PdfPoints::new(40.0),
                format!("{}", index + 1),
                bold,
                PdfPoints::new(14.0),
            )
            .map_err(pdf_err)?;
        objects
            .create_path_object_rect(
                PdfRect::new_from_values(40.0, 300.0, 80.0, 500.0),
                Some(PdfColor::new(40, 40, 40, 255)),
                Some(PdfPoints::new(2.0)),
                Some(PdfColor::new(180, 83, 42, 255)),
            )
            .map_err(pdf_err)?;
    }
    document.save_to_file(path).map_err(pdf_err)
}

/// Files that are broken on purpose; every reader must refuse them cleanly.
pub fn write_corrupt_files(dir: &Path, valid_cbz: &Path) -> std::io::Result<Vec<PathBuf>> {
    std::fs::create_dir_all(dir)?;
    let mut written = Vec::new();
    let mut put = |name: &str, bytes: &[u8]| -> std::io::Result<()> {
        let path = dir.join(name);
        std::fs::write(&path, bytes)?;
        written.push(path);
        Ok(())
    };
    let cbz = std::fs::read(valid_cbz)?;
    put("truncated.cbz", &cbz[..cbz.len() / 2])?;
    put("not-a-zip.cbz", b"this is plain text, not an archive")?;
    put("bad-header.pdf", b"%PDX-1.7 garbage")?;
    put("truncated.pdf", b"%PDF-1.7\n1 0 obj << /Type /Catalog")?;
    put("empty.cbz", b"")?;
    Ok(written)
}

/// MD5, only for building the encrypted test PDF.
fn md5(input: &[u8]) -> [u8; 16] {
    const S: [u32; 64] = [
        7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 5, 9, 14, 20, 5, 9, 14, 20, 5,
        9, 14, 20, 5, 9, 14, 20, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 6, 10,
        15, 21, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21,
    ];
    let k: Vec<u32> = (0..64)
        .map(|i| ((i as f64 + 1.0).sin().abs() * 4_294_967_296.0) as u32)
        .collect();
    let mut message = input.to_vec();
    message.push(0x80);
    while message.len() % 64 != 56 {
        message.push(0);
    }
    message.extend_from_slice(&((input.len() as u64) * 8).to_le_bytes());
    let mut h = [0x6745_2301u32, 0xefcd_ab89, 0x98ba_dcfe, 0x1032_5476];
    for chunk in message.chunks(64) {
        let m: Vec<u32> = chunk
            .chunks(4)
            .map(|w| u32::from_le_bytes([w[0], w[1], w[2], w[3]]))
            .collect();
        let [mut a, mut b, mut c, mut d] = h;
        for i in 0..64 {
            let (f, g) = match i / 16 {
                0 => ((b & c) | (!b & d), i),
                1 => ((d & b) | (!d & c), (5 * i + 1) % 16),
                2 => (b ^ c ^ d, (3 * i + 5) % 16),
                _ => (c ^ (b | !d), (7 * i) % 16),
            };
            let rotated = a
                .wrapping_add(f)
                .wrapping_add(k[i])
                .wrapping_add(m[g])
                .rotate_left(S[i]);
            (a, d, c, b) = (d, c, b, b.wrapping_add(rotated));
        }
        h = [
            h[0].wrapping_add(a),
            h[1].wrapping_add(b),
            h[2].wrapping_add(c),
            h[3].wrapping_add(d),
        ];
    }
    let mut out = [0u8; 16];
    for (i, word) in h.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&word.to_le_bytes());
    }
    out
}

/// RC4, only for building the encrypted test PDF.
fn rc4(key: &[u8], data: &[u8]) -> Vec<u8> {
    let mut s: Vec<u8> = (0..=255).collect();
    let mut j = 0u8;
    for i in 0..256 {
        j = j.wrapping_add(s[i]).wrapping_add(key[i % key.len()]);
        s.swap(i, usize::from(j));
    }
    let (mut i, mut j) = (0u8, 0u8);
    data.iter()
        .map(|byte| {
            i = i.wrapping_add(1);
            j = j.wrapping_add(s[usize::from(i)]);
            s.swap(usize::from(i), usize::from(j));
            byte ^ s[usize::from(s[usize::from(i)].wrapping_add(s[usize::from(j)]))]
        })
        .collect()
}

/// Writes a one-page PDF protected by `password` (standard security
/// handler, revision 2). It has no string nor stream to encrypt.
pub fn write_encrypted_pdf(path: &Path, password: &str) -> std::io::Result<()> {
    const PAD: [u8; 32] = [
        0x28, 0xbf, 0x4e, 0x5e, 0x4e, 0x75, 0x8a, 0x41, 0x64, 0x00, 0x4e, 0x56, 0xff, 0xfa, 0x01,
        0x08, 0x2e, 0x2e, 0x00, 0xb6, 0xd0, 0x68, 0x3e, 0x80, 0x2f, 0x0c, 0xa9, 0xfe, 0x64, 0x53,
        0x69, 0x7a,
    ];
    let padded: Vec<u8> = password.bytes().chain(PAD).take(32).collect();
    let owner = rc4(&md5(&padded)[..5], &padded);
    let id = md5(b"e-reader test document");
    let permissions: i32 = -4;
    let mut seed = padded.clone();
    seed.extend_from_slice(&owner);
    seed.extend_from_slice(&permissions.to_le_bytes());
    seed.extend_from_slice(&id);
    let user = rc4(&md5(&seed)[..5], &PAD);
    let hex = |bytes: &[u8]| bytes.iter().map(|b| format!("{b:02X}")).collect::<String>();
    let objects = [
        "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 300] >>".to_string(),
        format!(
            "<< /Filter /Standard /V 1 /R 2 /O <{}> /U <{}> /P {permissions} >>",
            hex(&owner),
            hex(&user)
        ),
    ];
    let mut out = b"%PDF-1.4\n".to_vec();
    let mut offsets = Vec::new();
    for (i, object) in objects.iter().enumerate() {
        offsets.push(out.len());
        out.extend_from_slice(format!("{} 0 obj\n{object}\nendobj\n", i + 1).as_bytes());
    }
    let xref = out.len();
    out.extend_from_slice(
        format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).as_bytes(),
    );
    for offset in offsets {
        out.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R /Encrypt 4 0 R /ID [<{}> <{}>] >>\nstartxref\n{xref}\n%%EOF\n",
            objects.len() + 1,
            hex(&id),
            hex(&id)
        )
        .as_bytes(),
    );
    std::fs::write(path, out)
}

/// Writes a one-page PDF showing `text` at `at`, in the coordinates of the
/// page. `page` completes the page dictionary (boxes, rotation) and `outline`
/// adds objects from number 6, the first being the root of the bookmarks.
pub fn write_text_pdf(
    path: &Path,
    page: &str,
    at: (i32, i32),
    text: &str,
    outline: &[&str],
) -> std::io::Result<()> {
    let content = format!("BT /F1 24 Tf {} {} Td ({text}) Tj ET", at.0, at.1);
    let root = if outline.is_empty() {
        ""
    } else {
        " /Outlines 6 0 R"
    };
    let mut objects = vec![
        format!("<< /Type /Catalog /Pages 2 0 R{root} >>"),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".into(),
        format!(
            "<< /Type /Page /Parent 2 0 R {page} /Resources << /Font << /F1 4 0 R >> >> /Contents 5 0 R >>"
        ),
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".into(),
        format!(
            "<< /Length {} >>\nstream\n{content}\nendstream",
            content.len()
        ),
    ];
    objects.extend(outline.iter().map(|o| o.to_string()));
    let mut out = String::from("%PDF-1.7\n");
    let mut offsets = Vec::new();
    for (index, object) in objects.iter().enumerate() {
        offsets.push(out.len());
        out += &format!("{} 0 obj\n{object}\nendobj\n", index + 1);
    }
    let table = out.len();
    let count = objects.len() + 1;
    out += &format!("xref\n0 {count}\n0000000000 65535 f \n");
    for offset in offsets {
        out += &format!("{offset:010} 00000 n \n");
    }
    out += &format!("trailer\n<< /Size {count} /Root 1 0 R >>\nstartxref\n{table}\n%%EOF");
    std::fs::write(path, out)
}

/// Writes an EPUB 3 of `chapters` chapters of placeholder text with
/// headings, lists, a quotation, an image, a table of contents and a cover.
pub fn write_epub(path: &Path, chapters: u32) -> std::io::Result<()> {
    let mut zip = zip::ZipWriter::new(std::fs::File::create(path)?);
    let stored =
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    let put =
        |zip: &mut zip::ZipWriter<std::fs::File>, name: &str, data: &[u8]| -> std::io::Result<()> {
            zip.start_file(name, stored)
                .map_err(std::io::Error::other)?;
            zip.write_all(data)
        };
    put(&mut zip, "mimetype", b"application/epub+zip")?;
    put(
        &mut zip,
        "META-INF/container.xml",
        br#"<?xml version="1.0"?><container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles><rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/></rootfiles></container>"#,
    )?;
    let mut manifest = String::new();
    let mut spine = String::new();
    let mut toc = String::new();
    for n in 1..=chapters {
        manifest.push_str(&format!(
            r#"<item id="c{n}" href="text/chapter{n}.xhtml" media-type="application/xhtml+xml"/>"#
        ));
        spine.push_str(&format!(r#"<itemref idref="c{n}"/>"#));
        toc.push_str(&format!(
            r#"<li><a href="text/chapter{n}.xhtml">Chapter {n}</a><ol><li><a href="text/chapter{n}.xhtml#s{n}">Section {n}.1</a></li></ol></li>"#
        ));
        put(
            &mut zip,
            &format!("OEBPS/text/chapter{n}.xhtml"),
            chapter_html(n).as_bytes(),
        )?;
    }
    let opf = format!(
        r#"<?xml version="1.0" encoding="utf-8"?><package xmlns="http://www.idpf.org/2007/opf" version="3.0"><metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>Demo book</dc:title><dc:creator>e-reader</dc:creator><dc:language>en</dc:language></metadata><manifest><item id="nav" href="nav.xhtml" media-type="application/xhtml+xml" properties="nav"/><item id="cover" href="images/cover.jpg" media-type="image/jpeg" properties="cover-image"/><item id="figure" href="images/figure.png" media-type="image/png"/>{manifest}</manifest><spine>{spine}</spine></package>"#
    );
    put(&mut zip, "OEBPS/content.opf", opf.as_bytes())?;
    let nav = format!(
        r#"<?xml version="1.0" encoding="utf-8"?><html xmlns="http://www.w3.org/1999/xhtml" xmlns:epub="http://www.idpf.org/2007/ops"><body><nav epub:type="toc"><ol>{toc}</ol></nav></body></html>"#
    );
    put(&mut zip, "OEBPS/nav.xhtml", nav.as_bytes())?;
    put(
        &mut zip,
        "OEBPS/images/cover.jpg",
        &jpeg(&comic_page(0, 600, 900))?,
    )?;
    let mut figure = Vec::new();
    webtoon_page(1, 400, 300)
        .write_to(
            &mut std::io::Cursor::new(&mut figure),
            image::ImageFormat::Png,
        )
        .map_err(std::io::Error::other)?;
    put(&mut zip, "OEBPS/images/figure.png", &figure)?;
    zip.finish().map_err(std::io::Error::other)?;
    Ok(())
}

/// Writes an EPUB whose chapters have the given bodies (XHTML), with `files`
/// next to them in the archive.
pub fn write_epub_of(
    path: &Path,
    chapters: &[&str],
    files: &[(&str, &[u8])],
) -> std::io::Result<()> {
    let mut zip = zip::ZipWriter::new(std::fs::File::create(path)?);
    let options = zip::write::SimpleFileOptions::default();
    let mut put = |name: &str, data: &[u8]| -> std::io::Result<()> {
        zip.start_file(name, options)
            .map_err(std::io::Error::other)?;
        zip.write_all(data)
    };
    put("mimetype", b"application/epub+zip")?;
    put(
        "META-INF/container.xml",
        br#"<?xml version="1.0"?><container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles><rootfile full-path="book.opf" media-type="application/oebps-package+xml"/></rootfiles></container>"#,
    )?;
    let (mut manifest, mut spine) = (String::new(), String::new());
    for (n, body) in chapters.iter().enumerate() {
        manifest +=
            &format!(r#"<item id="c{n}" href="c{n}.xhtml" media-type="application/xhtml+xml"/>"#);
        spine += &format!(r#"<itemref idref="c{n}"/>"#);
        let html = format!(
            r#"<html xmlns="http://www.w3.org/1999/xhtml"><head><title>c</title></head><body>{body}</body></html>"#
        );
        put(&format!("c{n}.xhtml"), html.as_bytes())?;
    }
    let opf = format!(
        r#"<?xml version="1.0"?><package xmlns="http://www.idpf.org/2007/opf" version="3.0"><metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>Test</dc:title></metadata><manifest>{manifest}</manifest><spine>{spine}</spine></package>"#
    );
    put("book.opf", opf.as_bytes())?;
    for (name, data) in files {
        put(name, data)?;
    }
    zip.finish().map_err(std::io::Error::other)?;
    Ok(())
}

fn chapter_html(n: u32) -> String {
    let mut body = format!("<h1>Chapter {n}</h1>");
    for p in 0..14 {
        if p == 4 {
            body.push_str(&format!(r#"<h2 id="s{n}">Section {n}.1</h2>"#));
        }
        if p == 6 {
            body.push_str("<ul><li>First point</li><li>Second <b>bold</b> point</li><li>Third <i>point</i></li></ul>");
        }
        if p == 8 {
            body.push_str(&format!(
                "<blockquote><p>{}</p></blockquote>",
                filler_words(n * 1000 + p, 30)
            ));
        }
        if p == 10 && n % 3 == 2 {
            body.push_str(r#"<p><img src="../images/figure.png" alt=""/></p>"#);
        }
        let words = filler_words(n * 100 + p, 60 + (p as usize % 4) * 25);
        body.push_str(&format!(
            "<p>{}{} <em>emphasis</em> and <strong>strength</strong>.</p>",
            if p == 2 {
                format!("needle{n} ")
            } else {
                String::new()
            },
            words
        ));
    }
    format!(
        r#"<?xml version="1.0" encoding="utf-8"?><html xmlns="http://www.w3.org/1999/xhtml"><head><title>Chapter {n}</title><style>p {{ color: red; }}</style></head><body>{body}</body></html>"#
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn md5_and_rc4_match_known_vectors() {
        let hex = |b: &[u8]| b.iter().map(|x| format!("{x:02x}")).collect::<String>();
        assert_eq!(hex(&md5(b"")), "d41d8cd98f00b204e9800998ecf8427e");
        assert_eq!(
            hex(&md5(b"The quick brown fox jumps over the lazy dog")),
            "9e107d9d372bb6826bd81d3542a419d6"
        );
        assert_eq!(hex(&rc4(b"Key", b"Plaintext")), "bbf316e8d940af0ad3");
    }
}
