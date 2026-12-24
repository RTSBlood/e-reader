//! Background jobs about books: probing a file for the library, and
//! loading covers for the library grid.

use super::{DocState, Job, Progress, WorkerEvent};
use crate::document::{
    self, Bitmap, DocError, ErrorCode, Format, OpenContext, format_from_path, sniff_format,
};
use crate::fingerprint;
use crate::library::Probe;
use std::path::{Path, PathBuf};
use std::time::Instant;

/// Size of the box covers are fitted into.
pub const COVER_WIDTH: u32 = 300;
pub const COVER_HEIGHT: u32 = 450;
const COVER_QUALITY: u8 = 80;

/// Finds the identity, metadata and page count of a book, and writes its
/// cover into `covers/<id>.jpg` if it is not there yet.
pub struct ProbeBook {
    pub path: PathBuf,
    pub covers: PathBuf,
}

impl Job for ProbeBook {
    fn run(&mut self, state: &mut DocState, _: Instant, emit: &dyn Fn(WorkerEvent)) -> Progress {
        let result = probe(&self.path, &self.covers, &mut state.ctx).map_err(|err| {
            log::debug!("cannot probe {}: {err}", self.path.display());
            err.code()
        });
        emit(WorkerEvent::BookProbed {
            path: self.path.clone(),
            result,
        });
        Progress::Done
    }

    fn failed(&self, emit: &dyn Fn(WorkerEvent)) {
        emit(WorkerEvent::BookProbed {
            path: self.path.clone(),
            result: Err(ErrorCode::Corrupt),
        });
    }
}

/// Identity of a book: of the file, or of the image list of a folder.
pub fn book_id(path: &Path) -> Result<String, DocError> {
    if path.is_dir() {
        let mut entries = Vec::new();
        for file in document::images::list_images(path)? {
            let size = std::fs::metadata(&file)?.len();
            let name = file
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            entries.push((name, size));
        }
        Ok(fingerprint::folder_id(&entries))
    } else {
        Ok(fingerprint::file_id(path)?)
    }
}

fn probe(path: &Path, covers: &Path, ctx: &mut OpenContext) -> Result<Probe, DocError> {
    let format = format_from_path(path)
        .or_else(|| sniff_format(path))
        .ok_or(DocError::Unsupported)?;
    let id = book_id(path)?;
    let fallback_title = path
        .file_stem()
        .or_else(|| path.file_name())
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let title_of = |title: Option<String>| {
        title
            .filter(|t| !t.trim().is_empty())
            .unwrap_or(fallback_title.clone())
    };
    ctx.probing = true;
    let opened = document::open(path, ctx, None);
    ctx.probing = false;
    let mut doc = match opened {
        Ok(doc) => doc,
        // A protected book is still listed; it asks for its password when opened.
        Err(DocError::PasswordRequired) => {
            return Ok(Probe {
                id,
                path: path.to_path_buf(),
                format,
                title: fallback_title,
                author: None,
                page_count: 0,
            });
        }
        Err(err) => return Err(err),
    };
    let cover = covers.join(format!("{id}.jpg"));
    if !cover.exists() {
        match doc.cover(COVER_WIDTH, COVER_HEIGHT) {
            // A book without its cover is still a book (full disk, for example).
            Ok(bitmap) => {
                if let Err(err) = write_cover(&cover, &bitmap) {
                    log::warn!("cannot save a cover: {err}");
                }
            }
            Err(err) => log::debug!("no cover: {err}"),
        }
    }
    let info = doc.info().clone();
    let format = if info.format == Format::ImageFolder {
        Format::ImageFolder
    } else {
        format
    };
    Ok(Probe {
        id,
        path: path.to_path_buf(),
        format,
        title: title_of(info.title),
        author: info.author,
        page_count: doc.page_count() as u32,
    })
}

fn write_cover(path: &Path, bitmap: &Bitmap) -> Result<(), DocError> {
    let rgb: Vec<u8> = bitmap
        .pixels
        .as_chunks::<4>()
        .0
        .iter()
        .flat_map(|p| [p[0], p[1], p[2]])
        .collect();
    let mut jpeg = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, COVER_QUALITY)
        .encode(
            &rgb,
            bitmap.width,
            bitmap.height,
            image::ExtendedColorType::Rgb8,
        )
        .map_err(DocError::corrupt)?;
    crate::storage::write_atomic(path, &jpeg)?;
    Ok(())
}

/// Decodes a saved cover for the library grid.
pub struct LoadCover {
    pub id: String,
    pub path: PathBuf,
}

impl Job for LoadCover {
    fn run(&mut self, _: &mut DocState, _: Instant, emit: &dyn Fn(WorkerEvent)) -> Progress {
        let bitmap = image::open(&self.path).ok().map(|img| {
            let rgba = img.into_rgba8();
            Bitmap {
                width: rgba.width(),
                height: rgba.height(),
                pixels: rgba.into_raw(),
            }
        });
        emit(WorkerEvent::CoverReady {
            id: std::mem::take(&mut self.id),
            bitmap,
        });
        Progress::Done
    }
}
