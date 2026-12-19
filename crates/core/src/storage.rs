//! Reading and writing the JSON files of e-reader safely.
//!
//! Writes go to a temporary file renamed over the target, so a crash never
//! leaves half a file. A file that cannot be read is renamed with `.bak` and
//! the application starts again from a default state.

use serde::Serialize;
use serde::de::DeserializeOwned;
use std::io::Write;
use std::path::{Path, PathBuf};

/// Loads `path`, or returns the default value when it is missing. An
/// unreadable file is kept aside as `<name>.bak`.
pub fn load_or_default<T: DeserializeOwned + Default>(path: &Path) -> T {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return T::default(),
        Err(err) => {
            log::warn!("cannot read a data file: {err}");
            return T::default();
        }
    };
    match serde_json::from_slice(&bytes) {
        Ok(value) => value,
        Err(err) => {
            log::warn!("a data file is damaged and is kept aside: {err}");
            if let Err(err) = std::fs::rename(path, backup_path(path)) {
                log::warn!("cannot keep the damaged file aside: {err}");
            }
            T::default()
        }
    }
}

fn backup_path(path: &Path) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".bak");
    path.with_file_name(name)
}

/// Pretty JSON of `value`.
pub fn to_json<T: Serialize>(value: &T) -> Vec<u8> {
    // Serializing these plain data types cannot fail.
    serde_json::to_vec_pretty(value).unwrap_or_default()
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
        write_atomic(&path, &to_json(&settings)).unwrap();
        write_atomic(&path, &to_json(&settings)).unwrap();
        assert_eq!(load_or_default::<Settings>(&path), settings);
        assert!(!dir.path().join("deep").join("settings.json.tmp").exists());
    }

    #[test]
    fn missing_file_gives_defaults_and_corrupt_file_is_kept_aside() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        assert_eq!(load_or_default::<Settings>(&path), Settings::default());
        std::fs::write(&path, b"{ not json").unwrap();
        assert_eq!(load_or_default::<Settings>(&path), Settings::default());
        assert!(!path.exists());
        assert_eq!(
            std::fs::read(dir.path().join("settings.json.bak")).unwrap(),
            b"{ not json"
        );
    }
}
