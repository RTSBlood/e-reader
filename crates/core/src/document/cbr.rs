//! Comic book archives in RAR format. At the first opening the images are
//! extracted into the cache (`extract/<book id>/`), under names this code
//! makes up (`00001.jpg`, …): no path from the archive is ever used to
//! write. The book is then read as a folder of images.

use super::archive::is_page_name;
use super::images::{FolderSource, ImageBook, PageSource, list_images};
use super::{DocError, Document, Format, OpenContext};
use crate::natural_sort;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// Largest decompressed image accepted.
const MAX_ENTRY: u64 = 256 * 1024 * 1024;
/// Largest extracted book: a small archive can decompress to a full disk.
const MAX_BOOK: u64 = 4 * 1024 * 1024 * 1024;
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

/// Opens an archive and lists its pages in reading order, as (name, index
/// of the member).
fn list_pages(archive: &Path) -> Result<(rars::Archive, Vec<(String, usize)>), DocError> {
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
    Ok((rar, pages))
}

fn read_options() -> rars::ArchiveReadOptions<'static> {
    rars::ArchiveReadOptions::new().with_max_member_output_bytes(MAX_ENTRY)
}

/// Extracts the pages of `archive` into `dir`, or leaves nothing there.
fn extract(archive: &Path, dir: &Path, ctx: &mut OpenContext) -> Result<(), DocError> {
    let (rar, pages) = list_pages(archive)?;
    if dir.exists() {
        std::fs::remove_dir_all(dir)?;
    }
    std::fs::create_dir_all(dir)?;
    let result = extract_pages(&rar, pages, dir, ctx);
    if result.is_err() {
        let _ = std::fs::remove_dir_all(dir);
    }
    result
}

/// Writes the pages in one pass over the archive: a solid one decodes every
/// member before the wanted one at each random access. A damaged page becomes
/// an empty file, which shows as an unreadable page.
fn extract_pages(
    rar: &rars::Archive,
    pages: Vec<(String, usize)>,
    dir: &Path,
    ctx: &mut OpenContext,
) -> Result<(), DocError> {
    let count = pages.len();
    let mut files: HashMap<usize, PathBuf> = pages
        .into_iter()
        .enumerate()
        .map(|(n, (name, index))| {
            (
                index,
                dir.join(format!("{:05}.{}", n + 1, extension(&name))),
            )
        })
        .collect();
    let mut indices: Vec<usize> = files.keys().copied().collect();
    indices.sort_unstable();
    let mut written = 0u64;
    let mut damaged = None;
    for item in rar
        .read_members_iter(&indices, read_options())
        .map_err(rar_error)?
    {
        if ctx.is_cancelled() {
            return Err(DocError::Cancelled);
        }
        match item {
            Ok((index, data)) => {
                let Some(file) = files.remove(&index) else {
                    continue;
                };
                written += data.len() as u64;
                if written > MAX_BOOK {
                    return Err(DocError::TooLarge);
                }
                std::fs::write(file, data)?;
                ctx.report_progress((count - files.len()) as f32 / count as f32);
            }
            // The storage failed, not the page: the archive may be fine next time.
            Err(err) if err.kind() == rars::error::ErrorKind::Io => {
                return Err(DocError::Io(std::io::Error::other(err)));
            }
            Err(err) => {
                damaged.get_or_insert(rar_error(err));
            }
        }
    }
    if files.len() == count {
        return Err(damaged.unwrap_or_else(|| DocError::corrupt("no image")));
    }
    for file in files.into_values() {
        std::fs::write(file, b"")?;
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

fn title(path: &Path) -> Option<String> {
    path.file_stem().map(|s| s.to_string_lossy().into_owned())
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
        extract(path, &dir, ctx)?;
    }
    clean_extracted(&root, &dir);
    ImageBook::new(
        FolderSource::new(list_images(&dir)?),
        Format::Cbr,
        title(path),
    )
}

/// Opens an archive for its page count and cover only. Nothing is extracted,
/// so that adding books never removes the pages of the one being read.
pub fn open_to_probe(path: &Path, ctx: &OpenContext) -> Result<Box<dyn Document>, DocError> {
    let id = crate::fingerprint::file_id(path)?;
    let dir = ctx.cache_dir.join("extract").join(id);
    if dir.join(COMPLETE).is_file() {
        let source = FolderSource::new(list_images(&dir)?);
        return Ok(Box::new(ImageBook::new(source, Format::Cbr, title(path))?));
    }
    let (archive, pages) = list_pages(path)?;
    let source = RarSource {
        archive,
        pages: pages.into_iter().map(|(_, index)| index).collect(),
        last: None,
    };
    Ok(Box::new(ImageBook::new(source, Format::Cbr, title(path))?))
}

/// The pages of an archive, decoded in memory one at a time.
struct RarSource {
    archive: rars::Archive,
    pages: Vec<usize>,
    /// The page read last: its size is read, then its pixels.
    last: Option<(usize, Vec<u8>)>,
}

impl PageSource for RarSource {
    fn len(&self) -> usize {
        self.pages.len()
    }

    fn read(&mut self, index: usize) -> Result<Vec<u8>, DocError> {
        if let Some((page, data)) = &self.last
            && *page == index
        {
            return Ok(data.clone());
        }
        let member = *self
            .pages
            .get(index)
            .ok_or_else(|| DocError::corrupt("page index"))?;
        let data = self
            .archive
            .read_member_at_with_options(member, read_options())
            .map_err(rar_error)?
            .ok_or_else(|| DocError::corrupt("missing page"))?;
        self.last = Some((index, data.clone()));
        Ok(data)
    }

    fn read_head(&mut self, index: usize, max: usize) -> Result<Vec<u8>, DocError> {
        let mut data = self.read(index)?;
        data.truncate(max);
        Ok(data)
    }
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
    fn probing_extracts_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let mut ctx = OpenContext::new(Vec::new(), dir.path().join("cache"));
        let write = |n: u8| {
            let archive = dir.path().join(format!("b{n}.cbr"));
            let pages: Vec<_> = (0..6).map(|p| (format!("{p}.png"), png(n + p))).collect();
            let pages: Vec<_> = pages.iter().map(|(n, d)| (n.as_str(), d.clone())).collect();
            std::fs::write(&archive, rar_with(&pages)).unwrap();
            archive
        };
        let mut reading = open_cbr(&write(0), &mut ctx).unwrap();
        ctx.probing = true;
        for n in 1..5u8 {
            let mut probed = super::super::open(&write(n), &mut ctx, None).unwrap();
            assert_eq!(probed.page_count(), 6);
            assert_eq!(probed.cover(4, 6).unwrap().pixels[0], n);
        }
        let extract = dir.path().join("cache").join("extract");
        assert_eq!(std::fs::read_dir(extract).unwrap().count(), 1);
        // Every page of the open book is still there.
        for page in 0..6 {
            assert!(reading.thumbnail(page, 4, 6).is_ok(), "page {page}");
        }
    }

    #[test]
    fn a_damaged_page_does_not_refuse_the_book() {
        let dir = tempfile::tempdir().unwrap();
        let mut ctx = OpenContext::new(Vec::new(), dir.path().join("cache"));
        let archive = dir.path().join("b.cbr");
        // Stored members: the bytes of the second image can be found and changed.
        let marker = b"an image that is stored as it is".to_vec();
        let mut bytes = rar_with(&[
            ("1.png", png(1)),
            ("2.png", marker.clone()),
            ("3.png", png(3)),
        ]);
        if let Some(at) = bytes.windows(marker.len()).position(|w| w == marker) {
            bytes[at] ^= 0xff;
        }
        std::fs::write(&archive, bytes).unwrap();
        let mut book = open_cbr(&archive, &mut ctx).unwrap();
        assert_eq!(book.page_count(), 3);
        assert!(book.thumbnail(0, 4, 6).is_ok());
        assert!(book.thumbnail(1, 4, 6).is_err());
        assert!(book.thumbnail(2, 4, 6).is_ok());
    }

    #[test]
    fn a_cancelled_extraction_leaves_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let mut ctx = OpenContext::new(Vec::new(), dir.path().join("cache"));
        ctx.cancelled = Some(Box::new(|| true));
        let archive = dir.path().join("b.cbr");
        std::fs::write(&archive, rar_with(&[("1.png", png(1))])).unwrap();
        assert!(matches!(
            open_cbr(&archive, &mut ctx),
            Err(DocError::Cancelled)
        ));
        let extract = dir.path().join("cache").join("extract");
        assert_eq!(std::fs::read_dir(extract).unwrap().count(), 0);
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
