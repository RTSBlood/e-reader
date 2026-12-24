//! The library: every book e-reader knows, with its reading state.
//! Stored in `library.json`.

use crate::document::Format;
use crate::natural_sort;
use crate::settings::{Direction, Fit, LibrarySort, ReadingMode};
use crate::view::Anchor;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

pub const LIBRARY_VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Bookmark {
    pub anchor: Anchor,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub created_at: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Book {
    pub id: String,
    #[serde(serialize_with = "crate::storage::path_text")]
    pub path: PathBuf,
    pub format: Format,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub author: Option<String>,
    /// Unix seconds.
    #[serde(default)]
    pub added_at: u64,
    #[serde(default)]
    pub last_opened_at: Option<u64>,
    #[serde(default)]
    pub page_count: u32,
    /// From 0 to 1.
    #[serde(default)]
    pub progress: f32,
    #[serde(default)]
    pub position: Option<Anchor>,
    #[serde(default)]
    pub mode: Option<ReadingMode>,
    #[serde(default)]
    pub direction: Option<Direction>,
    #[serde(default)]
    pub fit: Option<Fit>,
    #[serde(default)]
    pub bookmarks: Vec<Bookmark>,
    #[serde(default)]
    pub missing: bool,
}

/// What probing a file found out.
#[derive(Debug, Clone, PartialEq)]
pub struct Probe {
    pub id: String,
    pub path: PathBuf,
    pub format: Format,
    pub title: String,
    pub author: Option<String>,
    pub page_count: u32,
}

/// A book taken out of the library: the scans of the watched folders must
/// not bring it back.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Removed {
    pub id: String,
    #[serde(serialize_with = "crate::storage::path_text")]
    pub path: PathBuf,
}

/// Most removed books remembered.
const MAX_REMOVED: usize = 2000;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Library {
    pub version: u32,
    #[serde(default)]
    pub books: Vec<Book>,
    #[serde(default)]
    pub removed: Vec<Removed>,
}

impl Default for Library {
    fn default() -> Self {
        Library {
            version: LIBRARY_VERSION,
            books: Vec::new(),
            removed: Vec::new(),
        }
    }
}

impl Library {
    pub fn get(&self, id: &str) -> Option<&Book> {
        self.books.iter().find(|b| b.id == id)
    }

    pub fn get_mut(&mut self, id: &str) -> Option<&mut Book> {
        self.books.iter_mut().find(|b| b.id == id)
    }

    /// Adds a probed book, or updates the known one with the same identity
    /// (a moved file keeps its position and bookmarks). Returns whether the
    /// library changed.
    pub fn add(&mut self, probe: Probe, now: u64) -> bool {
        self.removed.retain(|r| r.id != probe.id);
        if let Some(book) = self.get_mut(&probe.id) {
            let changed =
                book.path != probe.path || book.missing || book.page_count != probe.page_count;
            book.path = probe.path;
            book.missing = false;
            book.page_count = probe.page_count;
            if book.title.is_empty() {
                book.title = probe.title;
            }
            if book.author.is_none() {
                book.author = probe.author;
            }
            return changed;
        }
        self.books.push(Book {
            id: probe.id,
            path: probe.path,
            format: probe.format,
            title: probe.title,
            author: probe.author,
            added_at: now,
            last_opened_at: None,
            page_count: probe.page_count,
            progress: 0.0,
            position: None,
            mode: None,
            direction: None,
            fit: None,
            bookmarks: Vec::new(),
            missing: false,
        });
        true
    }

    /// Takes a book out of the library, and remembers it as removed.
    pub fn remove(&mut self, id: &str) -> Option<Book> {
        let index = self.books.iter().position(|b| b.id == id)?;
        let book = self.books.remove(index);
        self.removed.push(Removed {
            id: book.id.clone(),
            path: book.path.clone(),
        });
        let extra = self.removed.len().saturating_sub(MAX_REMOVED);
        self.removed.drain(..extra);
        Some(book)
    }

    pub fn is_removed(&self, id: &str) -> bool {
        self.removed.iter().any(|r| r.id == id)
    }

    /// Accepts again the books removed from `folder`: the user adds it.
    pub fn forget_removed_in(&mut self, folder: &Path) {
        self.removed.retain(|r| !r.path.starts_with(folder));
    }

    /// Applies to `self` what changed from `before` to `after`. Another
    /// window may have written the file since `before`: its own changes to
    /// other books stay.
    pub fn apply_changes(&mut self, before: &Library, after: &Library) {
        let old: HashMap<&str, &Book> = before.books.iter().map(|b| (b.id.as_str(), b)).collect();
        let kept: HashSet<&str> = after.books.iter().map(|b| b.id.as_str()).collect();
        self.books
            .retain(|b| kept.contains(b.id.as_str()) || !old.contains_key(b.id.as_str()));
        let mut index: HashMap<String, usize> = self
            .books
            .iter()
            .enumerate()
            .map(|(i, b)| (b.id.clone(), i))
            .collect();
        for book in &after.books {
            if old.get(book.id.as_str()) == Some(&book) {
                continue;
            }
            match index.get(&book.id) {
                Some(&i) => self.books[i] = book.clone(),
                None => {
                    index.insert(book.id.clone(), self.books.len());
                    self.books.push(book.clone());
                }
            }
        }
        self.removed
            .retain(|r| after.removed.contains(r) || !before.removed.contains(r));
        for removed in &after.removed {
            if !before.removed.contains(removed) && !self.removed.contains(removed) {
                self.removed.push(removed.clone());
            }
        }
    }

    pub fn mark_unread(&mut self, id: &str) {
        if let Some(book) = self.get_mut(id) {
            book.position = None;
            book.progress = 0.0;
            book.last_opened_at = None;
        }
    }

    /// The most recently opened book still on disk.
    pub fn last_opened(&self) -> Option<&Book> {
        self.books
            .iter()
            .filter(|b| b.last_opened_at.is_some() && !b.missing)
            .max_by_key(|b| b.last_opened_at)
    }

    /// Books matching `filter` (in the title or the author, ignoring case), sorted.
    pub fn view(&self, sort: LibrarySort, filter: &str) -> Vec<&Book> {
        let needle = filter.trim().to_lowercase();
        let mut books: Vec<&Book> = self
            .books
            .iter()
            .filter(|b| {
                needle.is_empty()
                    || b.title.to_lowercase().contains(&needle)
                    || b.author
                        .as_ref()
                        .is_some_and(|a| a.to_lowercase().contains(&needle))
            })
            .collect();
        match sort {
            LibrarySort::Recent => books.sort_by(|a, b| {
                let recent = |book: &Book| book.last_opened_at.unwrap_or(0).max(book.added_at);
                recent(b)
                    .cmp(&recent(a))
                    .then_with(|| natural_sort::compare(&a.title, &b.title))
            }),
            LibrarySort::Title => books.sort_by(|a, b| natural_sort::compare(&a.title, &b.title)),
            LibrarySort::Added => books.sort_by(|a, b| {
                b.added_at
                    .cmp(&a.added_at)
                    .then_with(|| natural_sort::compare(&a.title, &b.title))
            }),
        }
        books
    }
}

/// Geometry of the cover grid, in logical pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Grid {
    pub columns: usize,
    pub card_width: f32,
    pub card_height: f32,
    pub gap: f32,
    pub padding: f32,
    /// Space above the first row (for the Resume card).
    pub top: f32,
}

const CARD_MIN: f32 = 112.0;
const CARD_MAX: f32 = 140.0;
const MIN_COLUMNS: usize = 3;
/// Height of the title (two lines), the progress bar and their spacing.
const CARD_TEXT: f32 = 52.0;

impl Grid {
    /// Cards 112 to 140 px wide, at least three columns, covers at 2:3.
    pub fn new(width: f32, top: f32) -> Grid {
        let (gap, padding) = (12.0, 16.0);
        let inner = (width - 2.0 * padding).max(1.0);
        let fit = |w: f32| ((inner + gap) / (w + gap)).floor().max(1.0) as usize;
        let mut columns = fit(CARD_MIN).max(MIN_COLUMNS);
        let width_of = |c: usize| (inner - gap * (c as f32 - 1.0)) / c as f32;
        while columns > MIN_COLUMNS && width_of(columns) < CARD_MIN {
            columns -= 1;
        }
        while width_of(columns) > CARD_MAX {
            columns += 1;
        }
        let card_width = width_of(columns).floor();
        Grid {
            columns,
            card_width,
            card_height: (card_width * 1.5).round() + CARD_TEXT,
            gap,
            padding,
            top,
        }
    }

    fn row_height(&self) -> f32 {
        self.card_height + self.gap
    }

    /// Total height for `count` cards.
    pub fn content_height(&self, count: usize) -> f32 {
        let rows = count.div_ceil(self.columns) as f32;
        self.top + rows * self.row_height() + self.padding
    }

    /// Position of card `index`.
    pub fn position(&self, index: usize) -> (f32, f32) {
        let (row, col) = (index / self.columns, index % self.columns);
        (
            self.padding + col as f32 * (self.card_width + self.gap),
            self.top + row as f32 * self.row_height(),
        )
    }

    /// Cards in the rows that intersect `[offset, offset + height)`, plus
    /// `margin` rows on each side.
    pub fn visible(
        &self,
        offset: f32,
        height: f32,
        margin: usize,
        count: usize,
    ) -> std::ops::Range<usize> {
        let row = |y: f32| ((y - self.top) / self.row_height()).floor().max(0.0) as usize;
        let first = row(offset).saturating_sub(margin);
        let last = row(offset + height) + margin;
        (first * self.columns).min(count)..((last + 1) * self.columns).min(count)
    }
}

/// Current time in Unix seconds.
pub fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn probe(id: &str, path: &str, title: &str) -> Probe {
        Probe {
            id: id.into(),
            path: path.into(),
            format: Format::Cbz,
            title: title.into(),
            author: None,
            page_count: 3,
        }
    }

    #[test]
    fn moved_books_keep_their_reading_state() {
        let mut library = Library::default();
        assert!(library.add(probe("a", "/x/a.cbz", "A"), 10));
        library.get_mut("a").unwrap().position = Some(Anchor::Fixed { page: 2, frac: 0.5 });
        library.get_mut("a").unwrap().missing = true;
        assert!(library.add(probe("a", "/y/a.cbz", "Other"), 20));
        let book = library.get("a").unwrap();
        assert_eq!(book.path, PathBuf::from("/y/a.cbz"));
        assert_eq!(book.position, Some(Anchor::Fixed { page: 2, frac: 0.5 }));
        assert_eq!(book.title, "A");
        assert_eq!(book.added_at, 10);
        assert!(!book.missing);
        assert!(!library.add(probe("a", "/y/a.cbz", "A"), 30));
    }

    #[test]
    fn filters_sorts_and_finds_the_last_book() {
        let mut library = Library::default();
        library.add(probe("1", "/1", "Book 10"), 1);
        library.add(probe("2", "/2", "book 9"), 2);
        library.add(
            Probe {
                author: Some("Ann Smith".into()),
                ..probe("3", "/3", "Zeta")
            },
            3,
        );
        library.get_mut("1").unwrap().last_opened_at = Some(50);
        let titles = |sort, filter| {
            library
                .view(sort, filter)
                .iter()
                .map(|b| b.title.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            titles(LibrarySort::Title, ""),
            vec!["book 9", "Book 10", "Zeta"]
        );
        assert_eq!(
            titles(LibrarySort::Recent, ""),
            vec!["Book 10", "Zeta", "book 9"]
        );
        assert_eq!(
            titles(LibrarySort::Added, "BOOK"),
            vec!["book 9", "Book 10"]
        );
        assert_eq!(titles(LibrarySort::Added, "smith"), vec!["Zeta"]);
        assert_eq!(library.last_opened().unwrap().id, "1");
        library.mark_unread("1");
        assert!(library.last_opened().is_none());
        assert_eq!(library.remove("2").unwrap().title, "book 9");
        assert!(library.remove("2").is_none());
    }

    #[test]
    fn removed_books_are_remembered_until_added_again() {
        let mut library = Library::default();
        library.add(probe("a", "/books/a.cbz", "A"), 1);
        library.remove("a");
        assert!(library.is_removed("a") && library.books.is_empty());
        // Opened by the user.
        library.add(probe("a", "/books/a.cbz", "A"), 2);
        assert!(!library.is_removed("a"));
        // Its folder added again.
        library.remove("a");
        library.forget_removed_in(Path::new("/other"));
        assert!(library.is_removed("a"));
        library.forget_removed_in(Path::new("/books"));
        assert!(!library.is_removed("a"));
    }

    #[test]
    fn two_windows_keep_the_changes_of_each_other() {
        let mut start = Library::default();
        for id in ["read-here", "read-there", "removed-here", "removed-there"] {
            start.add(probe(id, id, id), 1);
        }
        let at = |page| Some(Anchor::Fixed { page, frac: 0.0 });
        // The other window wrote the file.
        let mut file = start.clone();
        file.get_mut("read-there").unwrap().position = at(7);
        file.remove("removed-there");
        file.add(probe("new-there", "n", "n"), 2);
        // This one started from the same state.
        let mut here = start.clone();
        here.get_mut("read-here").unwrap().position = at(3);
        here.remove("removed-here");
        here.add(probe("new-here", "h", "h"), 2);

        file.apply_changes(&start, &here);
        let mut ids: Vec<&str> = file.books.iter().map(|b| b.id.as_str()).collect();
        ids.sort_unstable();
        assert_eq!(ids, ["new-here", "new-there", "read-here", "read-there"]);
        assert_eq!(file.get("read-here").unwrap().position, at(3));
        assert_eq!(file.get("read-there").unwrap().position, at(7));
        assert!(file.is_removed("removed-here") && file.is_removed("removed-there"));
        // Alone, the file simply becomes the library.
        let mut alone = start.clone();
        alone.apply_changes(&start, &here);
        assert_eq!(alone, here);
    }

    #[test]
    fn grid_columns_and_visible_rows() {
        let phone = Grid::new(360.0, 0.0);
        assert_eq!(phone.columns, 3);
        let wide = Grid::new(1100.0, 100.0);
        assert!(
            wide.card_width >= 112.0 && wide.card_width <= 140.0,
            "{wide:?}"
        );
        assert_eq!(wide.columns, 8);
        assert_eq!(wide.position(wide.columns + 1).0, wide.position(1).0);
        let range = wide.visible(0.0, 800.0, 2, 1000);
        assert_eq!(range.start, 0);
        assert!(range.end.is_multiple_of(wide.columns));
        let far = wide.visible(10_000.0, 800.0, 2, 1000);
        assert!(far.start > 0 && far.start.is_multiple_of(wide.columns));
        assert_eq!(wide.visible(0.0, 800.0, 2, 5), 0..5);
    }

    #[test]
    fn unknown_and_missing_fields() {
        let json = r#"{"version":1,"future":true,"books":[{"id":"a","path":"/a.pdf","format":"pdf","extra":1}]}"#;
        let library: Library = serde_json::from_str(json).unwrap();
        let book = &library.books[0];
        assert_eq!(book.format, Format::Pdf);
        assert_eq!(book.progress, 0.0);
        assert!(book.bookmarks.is_empty());
        let back: Library =
            serde_json::from_slice(&crate::storage::to_json(&library).unwrap()).unwrap();
        assert_eq!(back, library);
    }
}
