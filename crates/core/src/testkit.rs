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
    ];
    write_pdf(engine, &books[0], 300)?;
    write_cbz(&books[1], 24, false)?;
    write_webtoon(&books[2], 12, 800, 6000)?;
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
