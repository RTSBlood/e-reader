//! Library and file browser: adding books, scanning folders, probing files,
//! covers, the book menu and missing files.

use super::{App, background};
use crate::platform;
use crate::reader::BookState;
use crate::{AppWindow, BrowserUi, LibraryUi, Screen};
use e_reader_core::document::ErrorCode;
use e_reader_core::library::{self, Probe};
use e_reader_core::scan::{self, Found, ScanRules};
use e_reader_core::settings::LibrarySort;
use e_reader_core::worker::Priority;
use e_reader_core::worker::books::{LoadCover, ProbeBook};
use slint::ComponentHandle;
use std::path::PathBuf;
use std::rc::Rc;

fn scan_rules() -> ScanRules {
    ScanRules {
        skip_android_dir: cfg!(target_os = "android"),
    }
}

/// Every book found in `folders`, for a scan running off the interface thread.
fn scan_folders(folders: Vec<PathBuf>) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for folder in folders {
        scan::scan(&folder, &scan_rules(), &mut |book| {
            found.push(match book {
                Found::File(path, _) | Found::ImageFolder(path) => path,
            })
        });
    }
    found
}

impl App {
    pub(super) fn wire_library(self: &Rc<Self>, window: &AppWindow) {
        let ui = window.global::<LibraryUi>();
        let weak = Rc::downgrade(self);
        ui.on_viewport(move |w, h, offset| {
            if let Some(app) = weak.upgrade() {
                app.library_view.borrow_mut().set_viewport(w, h, offset);
                app.refresh_library();
            }
        });
        let weak = Rc::downgrade(self);
        ui.on_open(move |id| {
            if let Some(app) = weak.upgrade() {
                app.open_book_id(&id);
            }
        });
        let weak = Rc::downgrade(self);
        ui.on_resume(move || {
            if let Some(app) = weak.upgrade() {
                let last = app.library.borrow().last_opened().map(|b| b.id.clone());
                if let Some(id) = last {
                    app.open_book_id(&id);
                }
            }
        });
        let weak = Rc::downgrade(self);
        ui.on_filter_changed(move |text| {
            if let Some(app) = weak.upgrade() {
                app.library_view.borrow_mut().set_filter(&text);
                app.refresh_library();
            }
        });
        let weak = Rc::downgrade(self);
        ui.on_sort_changed(move |index| {
            if let Some(app) = weak.upgrade() {
                app.update_settings(|s| {
                    s.library_sort = match index {
                        1 => LibrarySort::Title,
                        2 => LibrarySort::Added,
                        _ => LibrarySort::Recent,
                    }
                });
                app.refresh_library();
            }
        });
        let weak = Rc::downgrade(self);
        ui.on_add_books(move || {
            if let Some(app) = weak.upgrade() {
                app.open_browser();
            }
        });
        let weak = Rc::downgrade(self);
        ui.on_open_settings(move || {
            if let Some(app) = weak.upgrade() {
                app.navigate(Screen::Settings);
            }
        });
        let weak = Rc::downgrade(self);
        ui.on_menu(move |id| {
            if let Some(app) = weak.upgrade() {
                app.open_book_menu(&id);
            }
        });
        let weak = Rc::downgrade(self);
        ui.on_menu_info(move || {
            if let Some(app) = weak.upgrade() {
                let id = app.library_view.borrow().menu_book.clone();
                if let Some(book) = id.and_then(|id| app.library.borrow().get(&id).cloned()) {
                    app.library_view.borrow().show_info(&book);
                }
            }
        });
        let weak = Rc::downgrade(self);
        ui.on_menu_unread(move || {
            if let Some(app) = weak.upgrade() {
                app.change_menu_book(|library, id| library.mark_unread(id));
            }
        });
        let weak = Rc::downgrade(self);
        ui.on_menu_remove(move || {
            if let Some(app) = weak.upgrade() {
                let mut removed = None;
                app.change_menu_book(|library, id| removed = library.remove(id));
                if let Some(book) = removed {
                    // Nothing else leads to a received copy any more.
                    app.remove_import(&book.path);
                }
            }
        });
        let weak = Rc::downgrade(self);
        ui.on_close_menu(move || {
            if let Some(app) = weak.upgrade() {
                app.library_view.borrow_mut().close_menu();
            }
        });
    }

    fn open_book_menu(self: &Rc<Self>, id: &str) {
        let Some(book) = self.library.borrow().get(id).cloned() else {
            return;
        };
        self.library_view.borrow_mut().open_menu(&book);
        let path = book.path.clone();
        background(
            move || std::fs::metadata(&path).map_or(0, |m| m.len()),
            |app, size| app.library_view.borrow().set_info_size(size),
        );
    }

    fn change_menu_book(self: &Rc<Self>, change: impl FnOnce(&mut library::Library, &str)) {
        let id = self.library_view.borrow_mut().menu_book.clone();
        self.library_view.borrow_mut().close_menu();
        if let Some(id) = id {
            change(&mut self.library.borrow_mut(), &id);
            self.schedule_library_save();
            self.refresh_library();
        }
    }

    /// Redraws the library and asks for the covers that became visible.
    /// Does nothing while another screen is shown: coming back redraws it.
    pub(super) fn refresh_library(&self) {
        if self.screen() != Some(Screen::Library) {
            return;
        }
        let sort = self.settings.borrow().library_sort;
        let wanted = self
            .library_view
            .borrow_mut()
            .refresh(&self.library.borrow(), sort);
        for (id, path) in wanted {
            self.worker
                .submit(Priority::Background, Box::new(LoadCover { id, path }));
        }
    }

    pub(super) fn cover_ready(&self, id: String, image: Option<slint::Image>) {
        let regenerate = image.is_none() && self.library_view.borrow_mut().should_regenerate(&id);
        self.library_view
            .borrow_mut()
            .cover_ready(id.clone(), image);
        if regenerate {
            // The cover file is gone (cache cleared): probing writes it again.
            let path = self
                .library
                .borrow()
                .get(&id)
                .filter(|b| !b.missing)
                .map(|b| b.path.clone());
            if let Some(path) = path {
                self.probe(path, Priority::Background);
            }
        }
        self.refresh_library();
    }

    /// Asks the document thread to probe a file for the library.
    pub(super) fn probe(&self, path: PathBuf, priority: Priority) {
        let covers = self.dirs.covers();
        self.worker
            .submit(priority, Box::new(ProbeBook { path, covers }));
    }

    pub(super) fn book_probed(self: &Rc<Self>, path: PathBuf, result: Result<Probe, ErrorCode>) {
        let probe = match result {
            Ok(probe) => probe,
            Err(error) => {
                log::info!("a file could not be added: {error:?}");
                return;
            }
        };
        let id = probe.id.clone();
        let opened = self.pending_open.borrow().as_ref() == Some(&path);
        let closed = self
            .late_position
            .borrow_mut()
            .take_if(|late| late.0 == path)
            .map(|late| late.1);
        if !opened && closed.is_none() && self.library.borrow().is_removed(&id) {
            // Found again by a scan, but the user took it out of the library.
            return;
        }
        let known = self.library.borrow().get(&id).map(BookState::of);
        let mut changed = self.library.borrow_mut().add(probe, library::now());
        if opened {
            // The file opened from outside the library now has its identity.
            *self.pending_open.borrow_mut() = None;
            *self.reading.borrow_mut() = Some(id.clone());
            if let Some(state) = known {
                // Moved or copied since it was read: it goes on where it was.
                self.adopt_book(state);
            } else if let Some(state) = self.reader.borrow().book()
                && let Some(book) = self.library.borrow_mut().get_mut(&id)
            {
                (book.mode, book.direction, book.fit) = (state.mode, state.direction, state.fit);
            }
            self.track_position();
            self.show_bookmarks();
        }
        if (opened || closed.is_some())
            && let Some(book) = self.library.borrow_mut().get_mut(&id)
        {
            book.last_opened_at = Some(library::now());
            if let Some((anchor, progress, pages)) = closed
                && book.position.is_none()
            {
                (book.position, book.progress, book.page_count) = (Some(anchor), progress, pages);
            }
            changed = true;
        }
        self.library_view.borrow_mut().forget_cover(&id);
        if changed {
            self.schedule_library_save();
        }
        self.refresh_library();
    }

    /// At startup: marks missing books and scans the watched folders again.
    pub(super) fn start_background_checks(&self) {
        let books: Vec<(String, PathBuf)> = self
            .library
            .borrow()
            .books
            .iter()
            .map(|b| (b.id.clone(), b.path.clone()))
            .collect();
        background(
            move || {
                books
                    .into_iter()
                    .map(|(id, path)| (id, !path.exists()))
                    .collect::<Vec<_>>()
            },
            |app, states| {
                let mut changed = false;
                for (id, missing) in states {
                    if let Some(book) = app.library.borrow_mut().get_mut(&id)
                        && book.missing != missing
                    {
                        book.missing = missing;
                        changed = true;
                    }
                }
                if changed {
                    app.schedule_library_save();
                    app.refresh_library();
                }
            },
        );
        let folders = self.settings.borrow().library_folders.clone();
        self.scan_and_add(folders);
    }

    /// Scans `folders` off the interface thread, then probes the new books.
    fn scan_and_add(&self, folders: Vec<PathBuf>) {
        if folders.is_empty() {
            return;
        }
        background(
            move || scan_folders(folders),
            |app, found| {
                let library = app.library.borrow();
                let known: std::collections::HashSet<&PathBuf> = library
                    .books
                    .iter()
                    .filter(|b| !b.missing)
                    .map(|b| &b.path)
                    .chain(library.removed.iter().map(|r| &r.path))
                    .collect();
                for path in found.into_iter().filter(|p| !known.contains(p)) {
                    app.probe(path, Priority::Scan);
                }
            },
        );
    }

    pub(super) fn wire_browser(self: &Rc<Self>, window: &AppWindow) {
        let ui = window.global::<BrowserUi>();
        let weak = Rc::downgrade(self);
        ui.on_width_changed(move |width| {
            if let Some(app) = weak.upgrade() {
                app.browser.borrow_mut().set_width(width);
            }
        });
        let weak = Rc::downgrade(self);
        ui.on_open_place(move |index| {
            if let Some(app) = weak.upgrade() {
                let place = app.browser.borrow().place(index as usize);
                if let Some(dir) = place {
                    app.browse(dir);
                }
            }
        });
        let weak = Rc::downgrade(self);
        ui.on_open_entry(move |index| {
            if let Some(app) = weak.upgrade() {
                let entry = app.browser.borrow().entry(index as usize).cloned();
                match entry {
                    Some(entry) if entry.format.is_none() => app.browse(entry.path),
                    Some(entry) => app.open_path(entry.path),
                    None => {}
                }
            }
        });
        let weak = Rc::downgrade(self);
        ui.on_go_up(move || {
            if let Some(app) = weak.upgrade() {
                let parent = app.browser.borrow().parent();
                if let Some(dir) = parent {
                    app.browse(dir);
                }
            }
        });
        let weak = Rc::downgrade(self);
        ui.on_close(move || {
            if let Some(app) = weak.upgrade() {
                app.navigate(Screen::Library);
            }
        });
        let weak = Rc::downgrade(self);
        ui.on_add_folder(move || {
            if let Some(app) = weak.upgrade() {
                app.add_current_folder();
            }
        });
        let weak = Rc::downgrade(self);
        ui.on_open_folder_as_book(move || {
            if let Some(app) = weak.upgrade() {
                let dir = app.browser.borrow().dir.clone();
                if let Some(dir) = dir {
                    app.open_path(dir);
                }
            }
        });
    }

    fn open_browser(self: &Rc<Self>) {
        let start = self.settings.borrow().last_browser_dir.clone();
        self.open_browser_at(start.unwrap_or_else(platform::home_dir));
    }

    pub fn open_browser_at(self: &Rc<Self>, dir: PathBuf) {
        self.navigate(Screen::Browser);
        background(platform::places, |app, places| {
            app.browser.borrow_mut().set_places(places)
        });
        self.browse(dir);
    }

    /// Shows `dir` in the file browser, listed off the interface thread.
    fn browse(self: &Rc<Self>, dir: PathBuf) {
        let request = self.browser.borrow_mut().begin(dir.clone());
        self.update_settings(|s| s.last_browser_dir = Some(dir.clone()));
        background(
            move || (request, scan::list_dir(&dir)),
            |app, (request, listing)| app.browser.borrow_mut().listed(request, listing),
        );
    }

    /// Adds the folder shown by the browser to the library and watches it.
    fn add_current_folder(self: &Rc<Self>) {
        let Some(dir) = self.browser.borrow().dir.clone() else {
            return;
        };
        self.add_folder(dir);
        self.navigate(Screen::Library);
    }

    /// Watches `dir` and adds the books it holds.
    pub fn add_folder(self: &Rc<Self>, dir: PathBuf) {
        self.update_settings(|s| {
            if !s.library_folders.contains(&dir) {
                s.library_folders.push(dir.clone());
            }
        });
        self.library.borrow_mut().forget_removed_in(&dir);
        self.scan_and_add(vec![dir]);
    }

    /// Adds one book to the library without opening it.
    #[cfg(feature = "devtools")]
    pub fn add_path(&self, path: PathBuf) {
        if !self.library.borrow().books.iter().any(|b| b.path == path) {
            self.probe(path, Priority::Background);
        }
    }
}
