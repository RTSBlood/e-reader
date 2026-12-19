//! Platform-specific code: data folders, storage roots, permissions,
//! keeping the screen on, opening URLs and finding PDFium.

#[cfg(target_os = "android")]
pub mod android;
#[cfg(not(target_os = "android"))]
pub mod desktop;

#[cfg(target_os = "android")]
pub use android::*;
#[cfg(not(target_os = "android"))]
pub use desktop::*;

use std::path::PathBuf;

/// Where e-reader keeps its files.
#[derive(Debug, Clone)]
pub struct Dirs {
    pub cache: PathBuf,
}

impl Dirs {
    /// All folders under one root: used by tests and checks (`EREADER_DATA_DIR`).
    pub fn under(root: PathBuf) -> Dirs {
        Dirs {
            cache: root.join("cache"),
        }
    }
}
