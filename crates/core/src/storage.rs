//! Reading and writing the JSON files of e-reader safely.
//!
//! Writes go to a temporary file renamed over the target, so a crash never
//! leaves half a file. A file that cannot be read is renamed with `.bak` and
//! the application starts again from a default state.

use serde::de::DeserializeOwned;
use serde::{Serialize, Serializer};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// A file that cannot be read may only be busy (an antivirus, a backup).
const READ_TRIES: u32 = 5;
const READ_DELAY: Duration = Duration::from_millis(60);

/// A data file read at startup.
#[derive(Debug, Clone, PartialEq)]
pub struct Loaded<T> {
    pub value: T,
    /// Whether the file may be replaced. Not when it holds data that could
    /// be neither read nor kept aside.
    pub writable: bool,
}

/// Loads `path`, or returns the default value when it is missing. An
/// unreadable file is kept aside as `<name>.bak`.
pub fn load_or_default<T: DeserializeOwned + Default>(path: &Path) -> Loaded<T> {
    let problem = match read_patiently(path) {
        Ok(bytes) => match serde_json::from_slice(&bytes) {
            Ok(value) => {
                return Loaded {
                    value,
                    writable: true,
                };
            }
            Err(err) => format!("is damaged: {err}"),
        },
        Err(err) if err.kind() == ErrorKind::NotFound => {
            return Loaded {
                value: T::default(),
                writable: true,
            };
        }
        Err(err) => format!("cannot be read: {err}"),
    };
    log::warn!("a data file {problem}; it is kept aside");
    let kept = std::fs::rename(path, backup_path(path));
    if let Err(err) = &kept {
        log::error!("cannot keep the file aside, nothing will be saved over it: {err}");
    }
    Loaded {
        value: T::default(),
        writable: kept.is_ok(),
    }
}

fn read_patiently(path: &Path) -> std::io::Result<Vec<u8>> {
    let mut tries = 1;
    loop {
        match std::fs::read(path) {
            Err(err) if err.kind() != ErrorKind::NotFound && tries < READ_TRIES => {
                tries += 1;
                std::thread::sleep(READ_DELAY);
            }
            result => return result,
        }
    }
}

fn backup_path(path: &Path) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".bak");
    path.with_file_name(name)
}

/// Pretty JSON of `value`, or nothing to write if it has no JSON form.
pub fn to_json<T: Serialize>(value: &T) -> Option<Vec<u8>> {
    match serde_json::to_vec_pretty(value) {
        Ok(bytes) => Some(bytes),
        Err(err) => {
            log::error!("cannot write a data file: {err}");
            None
        }
    }
}

/// Paths are saved as text. A name that is not Unicode is saved with
/// replacement characters: that book will be found again by a scan, whereas
/// an error here would keep the whole file from being saved.
pub(crate) fn path_text<S: Serializer>(path: &Path, serializer: S) -> Result<S::Ok, S::Error> {
    serializer.serialize_str(&path.to_string_lossy())
}

pub(crate) fn paths_text<'a, S: Serializer>(
    paths: impl IntoIterator<Item = &'a PathBuf>,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    serializer.collect_seq(paths.into_iter().map(|p| p.to_string_lossy()))
}

pub(crate) fn optional_path_text<S: Serializer>(
    path: &Option<PathBuf>,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    path.as_ref()
        .map(|p| p.to_string_lossy())
        .serialize(serializer)
}

/// Replaces `path` with `bytes` atomically.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let dir = path.parent().unwrap_or(Path::new("."));
    std::fs::create_dir_all(dir)?;
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".tmp");
    let temp = dir.join(name);
    {
        let mut file = std::fs::File::create(&temp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
    }
    std::fs::rename(&temp, path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::{Settings, ThemeSetting};

    #[test]
    fn round_trip_and_atomic_replace() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("deep").join("settings.json");
        let settings = Settings {
            theme: ThemeSetting::Sepia,
            ..Settings::default()
        };
        write_atomic(&path, &to_json(&settings).unwrap()).unwrap();
        write_atomic(&path, &to_json(&settings).unwrap()).unwrap();
        assert_eq!(load_or_default::<Settings>(&path).value, settings);
        assert!(!dir.path().join("deep").join("settings.json.tmp").exists());
    }

    #[test]
    fn missing_file_gives_defaults_and_corrupt_file_is_kept_aside() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        assert_eq!(
            load_or_default::<Settings>(&path).value,
            Settings::default()
        );
        std::fs::write(&path, b"{ not json").unwrap();
        assert_eq!(
            load_or_default::<Settings>(&path).value,
            Settings::default()
        );
        assert!(!path.exists());
        assert_eq!(
            std::fs::read(dir.path().join("settings.json.bak")).unwrap(),
            b"{ not json"
        );
    }

    #[test]
    fn a_file_that_can_be_neither_read_nor_moved_is_not_replaced() {
        let dir = tempfile::tempdir().unwrap();
        // A folder in place of the file, and another one in place of its copy.
        let path = dir.path().join("library.json");
        std::fs::create_dir(&path).unwrap();
        std::fs::create_dir_all(dir.path().join("library.json.bak/x")).unwrap();
        let loaded = load_or_default::<Settings>(&path);
        assert_eq!(loaded.value, Settings::default());
        assert!(!loaded.writable);
        assert!(load_or_default::<Settings>(&dir.path().join("none.json")).writable);
    }

    #[test]
    fn a_name_that_is_not_unicode_does_not_empty_the_file() {
        #[cfg(windows)]
        let name = {
            use std::os::windows::ffi::OsStringExt;
            std::ffi::OsString::from_wide(&[0x61, 0xd800, 0x62])
        };
        #[cfg(unix)]
        let name = {
            use std::os::unix::ffi::OsStringExt;
            std::ffi::OsString::from_vec(vec![0x61, 0xff, 0x62])
        };
        let settings = Settings {
            library_folders: vec![PathBuf::from("ok"), PathBuf::from(&name)],
            last_browser_dir: Some(PathBuf::from(name)),
            ..Settings::default()
        };
        let bytes = to_json(&settings).unwrap();
        let back: Settings = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(back.library_folders[0], PathBuf::from("ok"));
        assert_eq!(back.library_folders.len(), 2);
    }
}
