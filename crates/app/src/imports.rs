//! Files received from other applications ("Open with"), copied into the
//! `imports/` folder of the application under their original name.

use std::io::Read;
use std::path::{Path, PathBuf};

/// Longest file name kept, in characters, extension included.
const MAX_NAME: usize = 120;

/// Copies `source` into `dir` under `display_name` (the name the sending
/// application gave), made safe, or a generated name. A file already there
/// with that name and the same content is reused, so a book opened twice is
/// stored once; another content gets a numbered name.
pub fn store(
    mut source: impl Read,
    display_name: Option<&str>,
    mime: &str,
    dir: &Path,
) -> std::io::Result<PathBuf> {
    std::fs::create_dir_all(dir)?;
    let partial = dir.join(".receiving");
    {
        let mut out = std::fs::File::create(&partial)?;
        std::io::copy(&mut source, &mut out)?;
    }
    let name = file_name(display_name, mime);
    let (stem, extension) = match name.rfind('.') {
        Some(dot) if dot > 0 => name.split_at(dot),
        _ => (name.as_str(), ""),
    };
    for n in 1..1000 {
        let candidate = if n == 1 {
            dir.join(&name)
        } else {
            dir.join(format!("{stem} ({n}){extension}"))
        };
        if !candidate.exists() {
            std::fs::rename(&partial, &candidate)?;
            return Ok(candidate);
        }
        if same_content(&partial, &candidate)? {
            std::fs::remove_file(&partial)?;
            return Ok(candidate);
        }
    }
    std::fs::remove_file(&partial)?;
    Err(std::io::Error::other(
        "too many received files with this name",
    ))
}

/// A safe file name: the last component of `display_name` without
/// characters that storage rejects, shortened, with the extension of `mime`
/// when it has none that e-reader knows.
fn file_name(display_name: Option<&str>, mime: &str) -> String {
    let raw = display_name
        .and_then(|name| name.rsplit(['/', '\\']).next())
        .unwrap_or_default();
    let cleaned: String = raw
        .chars()
        .filter(|c| !c.is_control() && !matches!(c, '<' | '>' | ':' | '"' | '|' | '?' | '*'))
        .collect();
    let cleaned = cleaned.trim().trim_matches('.').trim();
    let mut name = if cleaned.is_empty() {
        "import".to_owned()
    } else {
        cleaned.to_owned()
    };
    let known = ["pdf", "epub", "cbz", "cbr"]
        .iter()
        .any(|ext| name.to_lowercase().ends_with(&format!(".{ext}")));
    if !known && let Some(ext) = mime_extension(mime) {
        name = format!("{name}.{ext}");
    }
    shorten(&name)
}

fn mime_extension(mime: &str) -> Option<&'static str> {
    match mime {
        "application/pdf" => Some("pdf"),
        "application/epub+zip" => Some("epub"),
        "application/vnd.comicbook+zip" | "application/x-cbz" => Some("cbz"),
        "application/vnd.comicbook-rar" | "application/x-cbr" => Some("cbr"),
        // An unknown type is recognized from the content of the file.
        _ => None,
    }
}

/// Cuts the stem so that the name fits [`MAX_NAME`] characters.
fn shorten(name: &str) -> String {
    if name.chars().count() <= MAX_NAME {
        return name.to_owned();
    }
    let (stem, extension) = match name.rfind('.') {
        Some(dot) if name.len() - dot <= 6 => name.split_at(dot),
        _ => (name, ""),
    };
    let keep = MAX_NAME.saturating_sub(extension.chars().count());
    let stem: String = stem.chars().take(keep).collect();
    format!("{}{extension}", stem.trim_end())
}

fn same_content(a: &Path, b: &Path) -> std::io::Result<bool> {
    if std::fs::metadata(a)?.len() != std::fs::metadata(b)?.len() {
        return Ok(false);
    }
    let (mut a, mut b) = (std::fs::File::open(a)?, std::fs::File::open(b)?);
    let (mut buf_a, mut buf_b) = (vec![0u8; 1 << 16], vec![0u8; 1 << 16]);
    loop {
        let n = a.read(&mut buf_a)?;
        if n == 0 {
            return Ok(true);
        }
        b.read_exact(&mut buf_b[..n])?;
        if buf_a[..n] != buf_b[..n] {
            return Ok(false);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_the_original_name_made_safe() {
        assert_eq!(
            file_name(Some("Demo document.pdf"), "application/pdf"),
            "Demo document.pdf"
        );
        assert_eq!(
            file_name(Some("a/b\\c:d?.epub"), "application/epub+zip"),
            "cd.epub"
        );
        assert_eq!(file_name(Some("Comic"), "application/x-cbz"), "Comic.cbz");
        assert_eq!(file_name(Some(" .. "), "application/pdf"), "import.pdf");
        assert_eq!(file_name(None, "application/octet-stream"), "import");
        let long = format!("{}.pdf", "x".repeat(300));
        let short = file_name(Some(&long), "application/pdf");
        assert_eq!(short.chars().count(), MAX_NAME);
        assert!(short.ends_with(".pdf"));
    }

    #[test]
    fn reuses_the_same_content_and_numbers_another() {
        let dir = tempfile::tempdir().unwrap();
        let first = store(&b"one"[..], Some("Book.pdf"), "application/pdf", dir.path()).unwrap();
        let again = store(&b"one"[..], Some("Book.pdf"), "application/pdf", dir.path()).unwrap();
        let other = store(&b"two"[..], Some("Book.pdf"), "application/pdf", dir.path()).unwrap();
        assert_eq!(first, dir.path().join("Book.pdf"));
        assert_eq!(again, first);
        assert_eq!(other, dir.path().join("Book (2).pdf"));
        assert_eq!(std::fs::read(&other).unwrap(), b"two");
        assert!(!dir.path().join(".receiving").exists());
    }
}
