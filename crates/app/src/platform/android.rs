//! Android.

use super::Dirs;
use std::path::PathBuf;
use std::sync::OnceLock;

static DIRS: OnceLock<Dirs> = OnceLock::new();

/// Records the internal folder of the application, given by the activity.
pub fn set_internal_dir(internal: PathBuf) {
    let _ = DIRS.set(Dirs {
        config: internal.clone(),
        data: internal.clone(),
        cache: internal.join("cache"),
    });
}

pub fn dirs() -> Dirs {
    DIRS.get()
        .cloned()
        .unwrap_or_else(|| Dirs::under(std::env::temp_dir().join("e-reader")))
}

/// The library is packaged with the application and found by name.
pub fn pdfium_candidates() -> Vec<PathBuf> {
    vec![PathBuf::from("libpdfium.so")]
}
