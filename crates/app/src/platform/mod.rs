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

use std::path::{Path, PathBuf};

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

    /// Whether `path` is one of these copies, which e-reader may delete: any
    /// other file belongs to the user.
    pub fn is_import(&self, path: &Path) -> bool {
        path.parent() == Some(&self.imports())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_received_copies_may_be_deleted() {
        let dirs = Dirs::under(PathBuf::from("/data/app"));
        assert!(dirs.is_import(&dirs.imports().join("Book.pdf")));
        for path in [
            "/sdcard/Download/Book.pdf",
            "/storage/emulated/0/imports/Book.pdf",
            "/data/app/library.json",
            "/data/app/cache/imports",
            "/data/app/cache/imports/../../library.json",
            "Book.pdf",
        ] {
            assert!(!dirs.is_import(Path::new(path)), "{path}");
        }
    }
}
