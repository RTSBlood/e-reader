//! Windows and Linux.

use super::Dirs;
use crate::PlaceKind;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// How long a drive may take to tell whether it exists.
const DRIVE_TIMEOUT: Duration = Duration::from_millis(300);

pub fn dirs() -> Dirs {
    if let Some(root) = std::env::var_os("EREADER_DATA_DIR") {
        return Dirs::under(PathBuf::from(root));
    }
    match directories::ProjectDirs::from("", "", "e-reader") {
        Some(project) => Dirs {
            config: project.config_dir().to_path_buf(),
            data: project.data_dir().to_path_buf(),
            cache: project.cache_dir().to_path_buf(),
        },
        None => Dirs::under(std::env::temp_dir().join("e-reader")),
    }
}

pub fn pdfium_candidates() -> Vec<PathBuf> {
    e_reader_core::document::PdfEngine::desktop_candidates()
}

/// Shortcuts of the file browser. Reads the disk: call it off the interface thread.
pub fn places() -> Vec<(PlaceKind, String, PathBuf)> {
    let mut places = Vec::new();
    if let Some(user) = directories::UserDirs::new() {
        places.push((
            PlaceKind::Home,
            String::new(),
            user.home_dir().to_path_buf(),
        ));
        if let Some(dir) = user.document_dir() {
            places.push((PlaceKind::Documents, String::new(), dir.to_path_buf()));
        }
        if let Some(dir) = user.download_dir() {
            places.push((PlaceKind::Downloads, String::new(), dir.to_path_buf()));
        }
    }
    if cfg!(windows) {
        places.extend(
            drives()
                .into_iter()
                .map(|(letter, root)| (PlaceKind::Drive, format!("{letter}:"), root)),
        );
    } else {
        places.push((PlaceKind::Drive, "/".into(), PathBuf::from("/")));
    }
    places
}

/// Drive letters that answer quickly. A disconnected network drive can take
/// seconds to answer: every letter is tried at once and the slow ones skipped.
fn drives() -> Vec<(char, PathBuf)> {
    let (sender, receiver) = std::sync::mpsc::channel();
    for letter in 'A'..='Z' {
        let sender = sender.clone();
        let spawned = std::thread::Builder::new()
            .name("drive".into())
            .spawn(move || {
                let root = PathBuf::from(format!("{letter}:\\"));
                let _ = sender.send((letter, Path::new(&root).exists().then_some(root)));
            });
        if spawned.is_err() {
            break;
        }
    }
    drop(sender);
    let deadline = std::time::Instant::now() + DRIVE_TIMEOUT;
    let mut found = Vec::new();
    while let Ok((letter, root)) =
        receiver.recv_timeout(deadline.saturating_duration_since(std::time::Instant::now()))
    {
        if let Some(root) = root {
            found.push((letter, root));
        }
    }
    found.sort();
    found
}

/// Folder the file browser shows first.
pub fn home_dir() -> PathBuf {
    directories::UserDirs::new()
        .map_or_else(|| PathBuf::from("."), |user| user.home_dir().to_path_buf())
}

/// Opens a web address or a file with the default application of the system.
pub fn open_url(url: &str) {
    let result = if cfg!(windows) {
        std::process::Command::new("rundll32")
            .args(["url.dll,FileProtocolHandler", url])
            .spawn()
    } else {
        std::process::Command::new("xdg-open").arg(url).spawn()
    };
    if let Err(err) = result {
        log::warn!("cannot open a link: {err}");
    }
}

/// The third-party notices shipped next to the executable, if any.
pub fn licenses_file() -> Option<PathBuf> {
    let file = std::env::current_exe()
        .ok()?
        .parent()?
        .join("THIRD-PARTY-NOTICES.html");
    file.is_file().then_some(file)
}

/// Desktop systems need no permission to read files.
pub fn has_storage_access() -> bool {
    true
}

pub fn request_storage_access() {}

/// The screen saver is the system's business on desktop.
pub fn set_keep_screen_on(_on: bool) {}

/// Desktop opens files from the command line instead.
pub fn opened_with(_imports: PathBuf) -> Option<PathBuf> {
    None
}
