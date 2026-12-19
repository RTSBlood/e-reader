//! Identity of books, stable across moves and renames.

use sha2::{Digest, Sha256};
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

const SAMPLE: u64 = 64 * 1024;

/// First 16 hexadecimal characters of the SHA-256 of
/// (file size, first 64 KiB, last 64 KiB).
pub fn file_id(path: &Path) -> std::io::Result<String> {
    let mut file = std::fs::File::open(path)?;
    let size = file.metadata()?.len();
    let mut hasher = Sha256::new();
    hasher.update(size.to_le_bytes());
    let mut buffer = Vec::with_capacity(SAMPLE as usize);
    (&mut file).take(SAMPLE).read_to_end(&mut buffer)?;
    hasher.update(&buffer);
    if size > SAMPLE {
        buffer.clear();
        file.seek(SeekFrom::Start(size - SAMPLE))?;
        file.take(SAMPLE).read_to_end(&mut buffer)?;
        hasher.update(&buffer);
    }
    Ok(short_hex(&hasher.finalize()))
}

/// SHA-256 of the sorted list of file names and sizes of a folder of images.
pub fn folder_id(entries: &[(String, u64)]) -> String {
    let mut sorted: Vec<&(String, u64)> = entries.iter().collect();
    sorted.sort();
    let mut hasher = Sha256::new();
    for (name, size) in sorted {
        hasher.update(name.as_bytes());
        hasher.update([0]);
        hasher.update(size.to_le_bytes());
    }
    short_hex(&hasher.finalize())
}

fn short_hex(digest: &[u8]) -> String {
    digest.iter().take(8).map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_content_same_id_and_sixteen_hex_chars() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a.bin");
        let b = dir.path().join("b.bin");
        let data: Vec<u8> = (0..300_000u32).map(|i| (i % 251) as u8).collect();
        std::fs::write(&a, &data).unwrap();
        std::fs::write(&b, &data).unwrap();
        let id = file_id(&a).unwrap();
        assert_eq!(id.len(), 16);
        assert!(id.chars().all(|c| c.is_ascii_hexdigit()));
        assert_eq!(id, file_id(&b).unwrap());
    }

    #[test]
    fn different_tail_or_size_changes_id() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a.bin");
        let mut data = vec![7u8; 200_000];
        std::fs::write(&a, &data).unwrap();
        let first = file_id(&a).unwrap();
        *data.last_mut().unwrap() = 8;
        std::fs::write(&a, &data).unwrap();
        assert_ne!(first, file_id(&a).unwrap());
        std::fs::write(&a, &data[..10]).unwrap();
        assert_ne!(first, file_id(&a).unwrap());
    }

    #[test]
    fn folder_id_ignores_listing_order() {
        let x = folder_id(&[("1.jpg".into(), 10), ("2.jpg".into(), 20)]);
        let y = folder_id(&[("2.jpg".into(), 20), ("1.jpg".into(), 10)]);
        assert_eq!(x, y);
        assert_ne!(x, folder_id(&[("1.jpg".into(), 10)]));
    }
}
