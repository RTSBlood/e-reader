//! Windows and Linux.

use super::Dirs;
use std::path::PathBuf;

pub fn dirs() -> Dirs {
    if let Some(root) = std::env::var_os("EREADER_DATA_DIR") {
        return Dirs::under(PathBuf::from(root));
    }
    match directories::ProjectDirs::from("", "", "e-reader") {
        Some(project) => Dirs {
            cache: project.cache_dir().to_path_buf(),
        },
        None => Dirs::under(std::env::temp_dir().join("e-reader")),
    }
}

pub fn pdfium_candidates() -> Vec<PathBuf> {
    e_reader_core::document::PdfEngine::desktop_candidates()
}
