//! Comic book archives in RAR format. At the first opening the images are
//! extracted into the cache (`extract/<book id>/`), under names this code
//! makes up (`00001.jpg`, …): no path from the archive is ever used to
//! write. The book is then read as a folder of images.

use super::archive::is_page_name;
use super::images::{FolderSource, ImageBook, list_images};
use super::{DocError, Format, OpenContext};
use crate::natural_sort;
use std::path::{Path, PathBuf};

/// Largest decompressed image accepted.
const MAX_ENTRY: u64 = 256 * 1024 * 1024;
/// Extracted books kept in the cache.
const KEEP_EXTRACTED: usize = 3;
/// Written last: a folder without it is an interrupted extraction.
const COMPLETE: &str = ".complete";

fn rar_error(err: rars::Error) -> DocError {
    use rars::error::ErrorKind;
    log::debug!("RAR error: {err}");
    match err.kind() {
        // Encrypted archives (and features left out of the build) are not supported.
        ErrorKind::UnsupportedFeature | ErrorKind::PasswordRequired | ErrorKind::BadPassword => {
            DocError::Unsupported
        }
        ErrorKind::ResourceLimit => DocError::TooLarge,
        _ => DocError::corrupt(err),
    }
}

/// Extension of an image name, lowercase, among the known ones.
fn extension(name: &str) -> String {
    name.rsplit_once('.')
        .map(|(_, ext)| ext.to_ascii_lowercase())
        .unwrap_or_else(|| "jpg".into())
}

/// Extracts the pages of `archive` into `dir`; `progress` gets fractions from 0 to 1.
fn extract(archive: &Path, dir: &Path, progress: &mut dyn FnMut(f32)) -> Result<(), DocError> {
    let rar = rars::ArchiveReader::read_path(archive).map_err(rar_error)?;
    let mut pages = Vec::new();
    for (index, member) in rar.members().enumerate() {
        let meta = &member.meta;
        let name = String::from_utf8_lossy(&meta.name).replace('\\', "/");
        if meta.is_directory || !is_page_name(&name) {
            continue;
        }
        if meta.is_encrypted {
            // Password-protected archives are not supported.
            return Err(DocError::Unsupported);
        }
        if meta.unpacked_size > MAX_ENTRY {
            return Err(DocError::TooLarge);
        }
        pages.push((name, index));
    }
    if pages.is_empty() {
        return Err(DocError::corrupt("no image"));
    }
    pages.sort_by(|a, b| natural_sort::compare(&a.0, &b.0));
    if dir.exists() {
        std::fs::remove_dir_all(dir)?;
    }
    std::fs::create_dir_all(dir)?;
    let options = rars::ArchiveReadOptions::new().with_max_member_output_bytes(MAX_ENTRY);
    let count = pages.len();
    for (n, (name, index)) in pages.into_iter().enumerate() {
        let data = rar
            .read_member_at_with_options(index, options)
            .map_err(rar_error)?
            .ok_or_else(|| DocError::corrupt("missing page"))?;
        std::fs::write(dir.join(format!("{:05}.{}", n + 1, extension(&name))), data)?;
        progress((n + 1) as f32 / count as f32);
    }
    std::fs::write(dir.join(COMPLETE), b"")?;
    Ok(())
}

/// Removes the extracted books beyond the most recently opened ones.
fn clean_extracted(root: &Path, keep: &Path) {
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    let mut dirs: Vec<(std::time::SystemTime, PathBuf)> = entries
        .flatten()
        .filter(|e| e.path() != keep && e.file_type().is_ok_and(|t| t.is_dir()))
        .map(|e| {
            let used = std::fs::metadata(e.path().join(COMPLETE)).and_then(|m| m.modified());
            (used.unwrap_or(std::time::UNIX_EPOCH), e.path())
        })
        .collect();
    dirs.sort_by_key(|d| std::cmp::Reverse(d.0));
    for (_, dir) in dirs.into_iter().skip(KEEP_EXTRACTED - 1) {
        if let Err(err) = std::fs::remove_dir_all(&dir) {
            log::warn!("cannot remove an extracted book: {err}");
        }
    }
}

pub fn open_cbr(path: &Path, ctx: &mut OpenContext) -> Result<ImageBook<FolderSource>, DocError> {
    let id = crate::fingerprint::file_id(path)?;
    let root = ctx.cache_dir.join("extract");
    let dir = root.join(&id);
    let complete = dir.join(COMPLETE);
    if complete.is_file() {
        // Marks the book as recently used.
        std::fs::write(&complete, b"")?;
    } else {
        let mut report = |fraction: f32| ctx.report_progress(fraction);
        extract(path, &dir, &mut report)?;
    }
    clean_extracted(&root, &dir);
    let title = path.file_stem().map(|s| s.to_string_lossy().into_owned());
    ImageBook::new(FolderSource::new(list_images(&dir)?), Format::Cbr, title)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rar_with(files: &[(&str, Vec<u8>)]) -> Vec<u8> {
        let mut builder = rars::builder::Builder::new(rars::ArchiveVersion::Rar50);
        for (name, data) in files {
            builder
                .add_bytes(name.as_bytes().to_vec(), data.clone(), None, None)
                .unwrap();
        }
        builder.to_bytes().unwrap()
    }

    fn png(shade: u8) -> Vec<u8> {
        let mut out = Vec::new();
        image::RgbImage::from_pixel(4, 6, image::Rgb([shade, 0, 0]))
            .write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
            .unwrap();
        out
    }

    #[test]
    fn extracts_pages_under_generated_names() {
        let dir = tempfile::tempdir().unwrap();
        let archive = dir.path().join("book.cbr");
        std::fs::write(
            &archive,
            rar_with(&[
                ("p10.png", png(10)),
                ("p2.png", png(2)),
                ("a/odd:name*.png", png(99)),
                ("__MACOSX/._p2.png", b"junk".to_vec()),
                ("notes.txt", b"text".to_vec()),
            ]),
        )
        .unwrap();
        let mut ctx = OpenContext::new(Vec::new(), dir.path().join("cache"));
        let book = open_cbr(&archive, &mut ctx).unwrap();
        assert_eq!(super::super::Document::page_count(&book), 3);
        let extracted = dir.path().join("cache").join("extract");
        let book_dir = std::fs::read_dir(&extracted)
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        let mut names: Vec<String> = std::fs::read_dir(&book_dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        assert_eq!(
            names,
            vec![".complete", "00001.png", "00002.png", "00003.png"]
        );
        // A name unusable as a path was written under a generated name.
        let shade = |n: &str| {
            image::open(book_dir.join(n))
                .unwrap()
                .into_rgb8()
                .get_pixel(0, 0)[0]
        };
        assert_eq!(
            (shade("00001.png"), shade("00002.png"), shade("00003.png")),
            (99, 2, 10)
        );
    }

    #[test]
    fn keeps_the_three_most_recent_books() {
        let dir = tempfile::tempdir().unwrap();
        let mut ctx = OpenContext::new(Vec::new(), dir.path().join("cache"));
        for n in 0..5u8 {
            let archive = dir.path().join(format!("b{n}.cbr"));
            std::fs::write(
                &archive,
                rar_with(&[("1.png", png(n)), ("2.png", png(n + 1))]),
            )
            .unwrap();
            open_cbr(&archive, &mut ctx).unwrap();
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let kept = std::fs::read_dir(dir.path().join("cache").join("extract"))
            .unwrap()
            .count();
        assert_eq!(kept, KEEP_EXTRACTED);
    }

    #[test]
    fn refuses_broken_archives() {
        let dir = tempfile::tempdir().unwrap();
        let mut ctx = OpenContext::new(Vec::new(), dir.path().join("cache"));
        let truncated = dir.path().join("t.cbr");
        let bytes = rar_with(&[("1.png", png(1)), ("2.png", png(2))]);
        std::fs::write(&truncated, &bytes[..bytes.len() / 3]).unwrap();
        assert!(open_cbr(&truncated, &mut ctx).is_err());
        let junk = dir.path().join("j.cbr");
        std::fs::write(&junk, b"Rar!\x1a\x07\x01\x00garbage").unwrap();
        assert!(open_cbr(&junk, &mut ctx).is_err());
    }
}
