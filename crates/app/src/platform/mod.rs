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
    pub config: PathBuf,
    pub data: PathBuf,
    pub cache: PathBuf,
}

impl Dirs {
    /// All folders under one root: used by tests and checks (`EREADER_DATA_DIR`).
    pub fn under(root: PathBuf) -> Dirs {
        Dirs {
            config: root.clone(),
            data: root.clone(),
            cache: root.join("cache"),
        }
    }

    pub fn settings_file(&self) -> PathBuf {
        self.config.join("settings.json")
    }

    pub fn library_file(&self) -> PathBuf {
        self.data.join("library.json")
    }

    pub fn covers(&self) -> PathBuf {
        self.cache.join("covers")
    }

    /// Copies of the files received from other applications.
    pub fn imports(&self) -> PathBuf {
        self.cache.join("imports")
    }
}
