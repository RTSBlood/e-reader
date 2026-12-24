//! Controller of the library screen: the cover grid, virtualized by Rust,
//! covers loaded on demand, the Resume card and the book menu.

use crate::models::sync;
use crate::{AppWindow, BookCard, BookFormat, BookInfo, LibraryUi};
use e_reader_core::cache::{LruCache, budgets};
use e_reader_core::document::Format;
use e_reader_core::library::{Book, Grid, Library};
use e_reader_core::settings::LibrarySort;
use slint::{ComponentHandle, Image, VecModel};
use std::collections::HashSet;
use std::path::PathBuf;
use std::rc::Rc;

/// Rows loaded above and below the visible ones.
const MARGIN_ROWS: usize = 2;
const RESUME_HEIGHT: f32 = 132.0;

pub struct LibraryView {
    ui: slint::Weak<AppWindow>,
    cards: Rc<VecModel<BookCard>>,
    covers_dir: PathBuf,
    /// Ids of the books shown, in order.
    ids: Vec<String>,
    filter: String,
    viewport: (f32, f32, f32),
    /// Decoded covers; `None` once a book is known to have no cover.
    covers: LruCache<String, Option<Image>>,
    requested: HashSet<String>,
    /// Books whose missing cover was already sent for regeneration.
    regenerated: HashSet<String>,
    pub menu_book: Option<String>,
}

pub fn format_of(format: Format) -> BookFormat {
    match format {
        Format::Pdf => BookFormat::Pdf,
        Format::Epub => BookFormat::Epub,
        Format::Cbz => BookFormat::Cbz,
        Format::Cbr => BookFormat::Cbr,
        Format::ImageFolder => BookFormat::Img,
    }
}

impl LibraryView {
    pub fn new(window: &AppWindow, covers_dir: PathBuf) -> Self {
        let cards = Rc::new(VecModel::default());
        window.global::<LibraryUi>().set_cards(cards.clone().into());
        LibraryView {
            ui: window.as_weak(),
            cards,
            covers_dir,
            ids: Vec::new(),
            filter: String::new(),
            viewport: (0.0, 0.0, 0.0),
            covers: LruCache::new(budgets::COVERS),
            requested: HashSet::new(),
            regenerated: HashSet::new(),
            menu_book: None,
        }
    }

    pub fn cover_path(&self, id: &str) -> PathBuf {
        self.covers_dir.join(format!("{id}.jpg"))
    }

    pub fn set_filter(&mut self, filter: &str) {
        filter.clone_into(&mut self.filter);
    }

    pub fn set_viewport(&mut self, width: f32, height: f32, offset: f32) {
        self.viewport = (width, height, offset);
    }

    /// A decoded cover arrived (or failed).
    pub fn cover_ready(&mut self, id: String, image: Option<Image>) {
        self.requested.remove(&id);
        self.covers.insert(id, image, 1);
    }

    /// Whether a missing cover should be made again (once per book).
    pub fn should_regenerate(&mut self, id: &str) -> bool {
        self.regenerated.insert(id.to_string())
    }

    /// Forgets every decoded cover, after the cover files were deleted.
    pub fn forget_all_covers(&mut self) {
        self.covers.clear();
        self.requested.clear();
        self.regenerated.clear();
    }

    /// Forgets the cover of a book, for example after it was probed again.
    pub fn forget_cover(&mut self, id: &str) {
        self.covers.remove(&id.to_string());
    }

    /// Updates the screen; returns the covers to load (id and file).
    pub fn refresh(&mut self, library: &Library, sort: LibrarySort) -> Vec<(String, PathBuf)> {
        let Some(window) = self.ui.upgrade() else {
            return Vec::new();
        };
        let ui = window.global::<LibraryUi>();
        let books = library.view(sort, &self.filter);
        self.ids = books.iter().map(|b| b.id.clone()).collect();
        ui.set_empty(library.books.is_empty());
        ui.set_sort(match sort {
            LibrarySort::Recent => 0,
            LibrarySort::Title => 1,
            LibrarySort::Added => 2,
        });

        let mut wanted = Vec::new();
        let resume = library.last_opened().filter(|_| self.filter.is_empty());
        ui.set_has_resume(resume.is_some());
        if let Some(book) = resume {
            ui.set_resume_title(book.title.clone().into());
            ui.set_resume_format(format_of(book.format));
            ui.set_resume_progress(book.progress);
            let cover = self.cover(&book.id, &mut wanted);
            ui.set_resume_has_cover(cover.is_some());
            ui.set_resume_cover(cover.unwrap_or_default());
        }
        let top = if resume.is_some() { RESUME_HEIGHT } else { 8.0 };
        ui.set_resume_height(RESUME_HEIGHT);

        let (width, height, offset) = self.viewport;
        let grid = Grid::new(width.max(1.0), top);
        ui.set_card_width(grid.card_width);
        ui.set_card_height(grid.card_height);
        ui.set_content_height(grid.content_height(books.len()));
        let visible = grid.visible(offset, height, MARGIN_ROWS, books.len());
        // Every card in range keeps its cover, and the Resume card: a smaller
        // cache would load the same ones again without end.
        self.covers
            .set_budget(budgets::COVERS.max(visible.len() + 1));
        let mut rows = Vec::with_capacity(visible.len());
        for index in visible {
            let book = books[index];
            let (x, y) = grid.position(index);
            let cover = self.cover(&book.id, &mut wanted);
            rows.push(card(book, x, y, cover));
        }
        sync(&self.cards, rows);
        wanted
    }

    /// The cover of `id` if decoded; otherwise asks for it once.
    fn cover(&mut self, id: &str, wanted: &mut Vec<(String, PathBuf)>) -> Option<Image> {
        let key = id.to_string();
        if let Some(cover) = self.covers.get(&key) {
            return cover.clone();
        }
        if self.requested.insert(key.clone()) {
            wanted.push((key, self.cover_path(id)));
        }
        None
    }

    /// Shows the menu of a book.
    pub fn open_menu(&mut self, book: &Book) {
        self.menu_book = Some(book.id.clone());
        self.with_ui(|ui| {
            ui.set_info(info_of(book));
            ui.set_menu_open(true);
        });
    }

    pub fn show_info(&self, book: &Book) {
        self.with_ui(|ui| {
            // The size came while the menu was open.
            let size = ui.get_info().size;
            ui.set_info(BookInfo {
                size,
                ..info_of(book)
            });
            ui.set_menu_open(false);
            ui.set_info_open(true);
        });
    }

    pub fn set_info_size(&self, bytes: u64) {
        self.with_ui(|ui| {
            let mut info = ui.get_info();
            info.size = bytes as f32 / (1024.0 * 1024.0);
            ui.set_info(info);
        });
    }

    /// Closes the menu and the information dialog; returns whether one was open.
    pub fn close_menu(&mut self) -> bool {
        self.menu_book = None;
        let mut was_open = false;
        self.with_ui(|ui| {
            was_open = ui.get_menu_open() || ui.get_info_open();
            ui.set_menu_open(false);
            ui.set_info_open(false);
        });
        was_open
    }

    fn with_ui(&self, f: impl FnOnce(LibraryUi<'_>)) {
        if let Some(window) = self.ui.upgrade() {
            f(window.global::<LibraryUi>());
        }
    }
}

fn card(book: &Book, x: f32, y: f32, cover: Option<Image>) -> BookCard {
    BookCard {
        id: book.id.clone().into(),
        x,
        y,
        title: book.title.clone().into(),
        format: format_of(book.format),
        progress: book.progress,
        has_cover: cover.is_some(),
        cover: cover.unwrap_or_default(),
        missing: book.missing,
    }
}

/// Information about a book; its size is filled in later, off the interface thread.
fn info_of(book: &Book) -> BookInfo {
    BookInfo {
        title: book.title.clone().into(),
        format: format_of(book.format),
        size: 0.0,
        pages: book.page_count as i32,
        location: book.path.to_string_lossy().into_owned().into(),
        missing: book.missing,
    }
}
