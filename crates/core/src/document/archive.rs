//! Comic book archives. CBZ pages are read from the ZIP in memory, entry by
//! entry, never extracted to disk.

use super::DocError;
use super::images::{ImageBook, PageSource, is_image_name};
use crate::natural_sort;
use std::fs::File;
use std::io::{BufReader, Read};
use std::path::Path;
use zip::ZipArchive;

/// Largest decompressed entry accepted.
const MAX_ENTRY: u64 = 256 * 1024 * 1024;

pub struct CbzSource {
    archive: ZipArchive<BufReader<File>>,
    /// ZIP indices of the pages, in reading order.
    pages: Vec<usize>,
}

/// Whether an entry of the archive can be a page.
pub(crate) fn is_page_name(name: &str) -> bool {
    let hidden = name
        .split(['/', '\\'])
        .any(|part| part.starts_with('.') || part == "__MACOSX");
    !hidden && !name.ends_with('/') && is_image_name(name)
}

fn zip_error(err: zip::result::ZipError) -> DocError {
    match err {
        zip::result::ZipError::Io(err) => DocError::from(err),
        zip::result::ZipError::UnsupportedArchive(_) => DocError::Unsupported,
        other => DocError::corrupt(other),
    }
}

impl CbzSource {
    pub fn open(path: &Path) -> Result<CbzSource, DocError> {
        let mut archive = ZipArchive::new(BufReader::new(File::open(path)?)).map_err(zip_error)?;
        let mut named = Vec::new();
        for index in 0..archive.len() {
            let entry = archive.by_index_raw(index).map_err(zip_error)?;
            let name = entry.name().map_err(zip_error)?.into_owned();
            if entry.is_dir() || !is_page_name(&name) {
                continue;
            }
            if entry.encrypted() {
                // Password-protected archives are not supported.
                return Err(DocError::Unsupported);
            }
            named.push((name, index));
        }
        named.sort_by(|a, b| natural_sort::compare(&a.0, &b.0));
        Ok(CbzSource {
            archive,
            pages: named.into_iter().map(|(_, i)| i).collect(),
        })
    }

    fn read_limited(&mut self, page: usize, max: u64) -> Result<Vec<u8>, DocError> {
        let index = *self
            .pages
            .get(page)
            .ok_or_else(|| DocError::corrupt("page index"))?;
        let entry = self.archive.by_index(index).map_err(zip_error)?;
        if entry.size() > MAX_ENTRY {
            return Err(DocError::TooLarge);
        }
        let limit = max.min(MAX_ENTRY + 1);
        let mut data = Vec::with_capacity(entry.size().min(limit) as usize);
        entry.take(limit).read_to_end(&mut data)?;
        if data.len() as u64 > MAX_ENTRY {
            return Err(DocError::TooLarge);
        }
        Ok(data)
    }
}

impl PageSource for CbzSource {
    fn len(&self) -> usize {
        self.pages.len()
    }

    fn read(&mut self, index: usize) -> Result<Vec<u8>, DocError> {
        self.read_limited(index, u64::MAX)
    }

    fn read_head(&mut self, index: usize, max: usize) -> Result<Vec<u8>, DocError> {
        self.read_limited(index, max as u64)
    }
}

pub fn open_cbz(path: &Path) -> Result<ImageBook<CbzSource>, DocError> {
    let title = path.file_stem().map(|s| s.to_string_lossy().into_owned());
    ImageBook::new(CbzSource::open(path)?, super::Format::Cbz, title)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_names() {
        assert!(is_page_name("001.jpg"));
        assert!(is_page_name("chapter 1/P02.PNG"));
        assert!(!is_page_name("__MACOSX/._001.jpg"));
        assert!(!is_page_name("a/.hidden.jpg"));
        assert!(!is_page_name(".cache/001.jpg"));
        assert!(!is_page_name("ComicInfo.xml"));
        assert!(!is_page_name("dir.jpg/"));
    }
}
