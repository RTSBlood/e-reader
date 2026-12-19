//! Walking folders: finding books, and listing a folder for the file browser.

use crate::document::Format;
use crate::document::images::is_image_name;
use crate::natural_sort;
use std::path::{Path, PathBuf};

/// Deepest folder level explored below the folder added.
pub const MAX_DEPTH: usize = 8;

/// Format of a file by its extension, for the formats e-reader opens.
pub fn book_format(name: &str) -> Option<Format> {
    let (_, ext) = name.rsplit_once('.')?;
    match ext.to_ascii_lowercase().as_str() {
        "pdf" => Some(Format::Pdf),
        "epub" => Some(Format::Epub),
        "cbz" => Some(Format::Cbz),
        "cbr" => Some(Format::Cbr),
        _ => None,
    }
}

/// A book found while walking a folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Found {
    File(PathBuf, Format),
    /// A folder holding at least two images and no book.
    ImageFolder(PathBuf),
}

pub struct ScanRules {
    /// Skip folders named `Android` (application data on Android devices).
    pub skip_android_dir: bool,
}

/// Walks `root` (symbolic links are not followed, hidden folders are
/// skipped) and reports every book found. Unreadable folders are skipped.
pub fn scan(root: &Path, rules: &ScanRules, found: &mut dyn FnMut(Found)) {
    walk(root, 0, rules, found);
}

fn walk(dir: &Path, depth: usize, rules: &ScanRules, found: &mut dyn FnMut(Found)) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let (mut books, mut images, mut subdirs) = (Vec::new(), 0usize, Vec::new());
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if name.starts_with('.') || kind.is_symlink() {
            continue;
        }
        if kind.is_dir() {
            if !(rules.skip_android_dir && name == "Android") {
                subdirs.push((name, entry.path()));
            }
        } else if let Some(format) = book_format(&name) {
            books.push((name, entry.path(), format));
        } else if is_image_name(&name) {
            images += 1;
        }
    }
    books.sort_by(|a, b| natural_sort::compare(&a.0, &b.0));
    if books.is_empty() && images >= 2 {
        found(Found::ImageFolder(dir.to_path_buf()));
    }
    for (_, path, format) in books {
        found(Found::File(path, format));
    }
    if depth < MAX_DEPTH {
        subdirs.sort_by(|a, b| natural_sort::compare(&a.0, &b.0));
        for (_, path) in subdirs {
            walk(&path, depth + 1, rules, found);
        }
    }
}

/// One line of the file browser.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub path: PathBuf,
    /// `None` for a folder.
    pub format: Option<Format>,
    pub size: u64,
}

/// A folder as the file browser shows it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Listing {
    /// Folders first, then books, each in natural order.
    pub entries: Vec<Entry>,
    /// Whether the folder directly holds images.
    pub has_images: bool,
}

pub fn list_dir(dir: &Path) -> std::io::Result<Listing> {
    let mut folders = Vec::new();
    let mut files = Vec::new();
    let mut has_images = false;
    for entry in std::fs::read_dir(dir)?.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        // `metadata` follows links, so a link to a folder lists as a folder.
        let Ok(meta) = entry.metadata() else { continue };
        if meta.is_dir() {
            folders.push(Entry {
                name,
                path: entry.path(),
                format: None,
                size: 0,
            });
        } else if let Some(format) = book_format(&name) {
            files.push(Entry {
                name,
                path: entry.path(),
                format: Some(format),
                size: meta.len(),
            });
        } else if is_image_name(&name) {
            has_images = true;
        }
    }
    folders.sort_by(|a, b| natural_sort::compare(&a.name, &b.name));
    files.sort_by(|a, b| natural_sort::compare(&a.name, &b.name));
    folders.extend(files);
    Ok(Listing {
        entries: folders,
        has_images,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn touch(path: &Path) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, b"x").unwrap();
    }

    #[test]
    fn scan_follows_the_rules() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        touch(&root.join("a.PDF"));
        touch(&root.join("notes.txt"));
        touch(&root.join("sub/b.epub"));
        touch(&root.join("sub/c.cbz"));
        touch(&root.join(".hidden/d.pdf"));
        touch(&root.join("Android/e.pdf"));
        touch(&root.join("strip/1.jpg"));
        touch(&root.join("strip/2.png"));
        touch(&root.join("single/1.jpg"));
        touch(&root.join("mixed/1.jpg"));
        touch(&root.join("mixed/2.jpg"));
        touch(&root.join("mixed/m.cbr"));
        let mut deep = root.to_path_buf();
        for level in 0..=MAX_DEPTH {
            deep = deep.join(format!("l{level}"));
        }
        touch(&deep.join("too-deep.pdf"));

        let mut found = Vec::new();
        scan(
            root,
            &ScanRules {
                skip_android_dir: true,
            },
            &mut |f| found.push(f),
        );
        let rel = |f: &Found| match f {
            Found::File(p, _) | Found::ImageFolder(p) => p
                .strip_prefix(root)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/"),
        };
        let names: Vec<String> = found.iter().map(rel).collect();
        assert_eq!(
            names,
            vec!["a.PDF", "mixed/m.cbr", "strip", "sub/b.epub", "sub/c.cbz"]
        );
        assert!(matches!(found[2], Found::ImageFolder(_)));

        let mut with_android = Vec::new();
        scan(
            root,
            &ScanRules {
                skip_android_dir: false,
            },
            &mut |f| with_android.push(f),
        );
        assert_eq!(with_android.len(), 6);
    }

    #[test]
    fn listing_puts_folders_first_and_hides_the_rest() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        touch(&root.join("b10.cbz"));
        touch(&root.join("b9.pdf"));
        touch(&root.join("x.txt"));
        touch(&root.join("cover.jpg"));
        touch(&root.join(".secret.pdf"));
        std::fs::create_dir(root.join("Zed")).unwrap();
        std::fs::create_dir(root.join("alpha")).unwrap();
        std::fs::create_dir(root.join(".git")).unwrap();
        let listing = list_dir(root).unwrap();
        let names: Vec<&str> = listing.entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, vec!["alpha", "Zed", "b9.pdf", "b10.cbz"]);
        assert!(listing.has_images);
        assert_eq!(listing.entries[2].format, Some(Format::Pdf));
        assert_eq!(listing.entries[2].size, 1);
    }
}
