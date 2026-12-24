//! Settings and About screens, and the panels of the reader: contents,
//! bookmarks, search, quick settings, "go to page" and password.

use super::{App, background};
use crate::platform;
use crate::settings_ui;
use crate::{
    AboutUi, AppWindow, BookmarkRow, OutlineRow, Panel, PanelsUi, ReaderUi, Screen, SearchRow,
    SettingsUi,
};
use e_reader_core::document::{ErrorCode, OutlineItem, SearchHit};
use e_reader_core::library::{self, Bookmark};
use e_reader_core::settings::{Direction, Fit};
use e_reader_core::view::Anchor;
use e_reader_core::worker::Priority;
use e_reader_core::worker::reading::{Highlights, LoadOutline, Search};
use slint::{ComponentHandle, ModelRc, VecModel};
use std::rc::Rc;

/// The search of the reader.
#[derive(Default)]
pub struct SearchState {
    pub id: u64,
    pub query: String,
    pub hits: Vec<SearchHit>,
    /// The results on screen. Rows are only added: replacing them would lose
    /// a tap on one of them while the search goes on.
    rows: Rc<VecModel<SearchRow>>,
}

/// Order of two positions in the book.
fn by_position(a: &Anchor, b: &Anchor) -> std::cmp::Ordering {
    let place = |anchor: &Anchor| match *anchor {
        Anchor::Fixed { page, frac } => (page, f64::from(frac)),
        Anchor::Reflow { section, offset } => (section, f64::from(offset)),
    };
    let ((a, within_a), (b, within_b)) = (place(a), place(b));
    a.cmp(&b).then(within_a.total_cmp(&within_b))
}

impl App {
    pub(super) fn wire_settings(self: &Rc<Self>, window: &AppWindow) {
        let ui = window.global::<SettingsUi>();
        let weak = Rc::downgrade(self);
        ui.on_set_choice(move |key, index| {
            if let Some(app) = weak.upgrade() {
                app.update_settings(|s| settings_ui::set_choice(s, key, index));
            }
        });
        let weak = Rc::downgrade(self);
        ui.on_set_number(move |key, value| {
            if let Some(app) = weak.upgrade() {
                app.update_settings(|s| settings_ui::set_number(s, key, value));
            }
        });
        let weak = Rc::downgrade(self);
        ui.on_set_switch(move |key, on| {
            if let Some(app) = weak.upgrade() {
                app.update_settings(|s| settings_ui::set_switch(s, key, on));
            }
        });
        let weak = Rc::downgrade(self);
        ui.on_remove_folder(move |index| {
            if let Some(app) = weak.upgrade() {
                app.update_settings(|s| {
                    if (index as usize) < s.library_folders.len() {
                        s.library_folders.remove(index as usize);
                    }
                });
            }
        });
        let weak = Rc::downgrade(self);
        ui.on_rescan(move || {
            if let Some(app) = weak.upgrade() {
                app.start_background_checks();
            }
        });
        let weak = Rc::downgrade(self);
        ui.on_clear_covers(move || {
            if let Some(app) = weak.upgrade() {
                app.clear_covers();
            }
        });
        let weak = Rc::downgrade(self);
        ui.on_open_about(move || {
            if let Some(app) = weak.upgrade() {
                app.navigate(Screen::About);
            }
        });
        let weak = Rc::downgrade(self);
        ui.on_close(move || {
            if let Some(app) = weak.upgrade() {
                app.navigate(Screen::Library);
            }
        });

        let about = window.global::<AboutUi>();
        about.set_version(env!("CARGO_PKG_VERSION").into());
        about.set_repository(env!("CARGO_PKG_REPOSITORY").into());
        about.on_open_repository(|| platform::open_url(env!("CARGO_PKG_REPOSITORY")));
        about.on_open_licenses(|| {
            background(platform::licenses_file, |_, file| match file {
                Some(file) => platform::open_url(&file.to_string_lossy()),
                None => platform::open_url(concat!(env!("CARGO_PKG_REPOSITORY"), "/releases")),
            })
        });
        let weak = Rc::downgrade(self);
        about.on_close(move || {
            if let Some(app) = weak.upgrade() {
                app.navigate(Screen::Settings);
            }
        });
    }

    /// Deletes the saved covers off the interface thread; they are made again when shown.
    fn clear_covers(self: &Rc<Self>) {
        let dir = self.dirs.covers();
        background(
            move || {
                let _ = std::fs::remove_dir_all(&dir);
            },
            |app, ()| {
                app.library_view.borrow_mut().forget_all_covers();
                app.refresh_library();
            },
        );
    }

    pub(super) fn wire_panels(self: &Rc<Self>, window: &AppWindow) {
        let reader = window.global::<ReaderUi>();
        let weak = Rc::downgrade(self);
        reader.on_open_panel(move |panel| {
            if let Some(app) = weak.upgrade() {
                app.open_panel(panel);
            }
        });
        let weak = Rc::downgrade(self);
        reader.on_toggle_bookmark(move || {
            if let Some(app) = weak.upgrade() {
                app.toggle_bookmark();
            }
        });

        let ui = window.global::<PanelsUi>();
        let weak = Rc::downgrade(self);
        ui.on_close(move || {
            if let Some(app) = weak.upgrade() {
                app.close_panel();
            }
        });
        let weak = Rc::downgrade(self);
        ui.on_set_contents_tab(move |tab| {
            if let Some(app) = weak.upgrade()
                && let Some(window) = app.window()
            {
                window.global::<PanelsUi>().set_contents_tab(tab);
            }
        });
        let weak = Rc::downgrade(self);
        ui.on_open_outline(move |index| {
            if let Some(app) = weak.upgrade() {
                let target = app
                    .outline
                    .borrow()
                    .get(index as usize)
                    .map(|item| item.target);
                if let Some(anchor) = target {
                    app.jump(anchor, false);
                }
            }
        });
        let weak = Rc::downgrade(self);
        ui.on_open_bookmark(move |index| {
            if let Some(app) = weak.upgrade() {
                let anchor = app.bookmarks().get(index as usize).map(|b| b.anchor);
                if let Some(anchor) = anchor {
                    app.jump(anchor, false);
                }
            }
        });
        let weak = Rc::downgrade(self);
        ui.on_remove_bookmark(move |index| {
            if let Some(app) = weak.upgrade() {
                app.edit_bookmarks(|marks| {
                    if (index as usize) < marks.len() {
                        marks.remove(index as usize);
                    }
                });
            }
        });
        let weak = Rc::downgrade(self);
        ui.on_search(move |text| {
            if let Some(app) = weak.upgrade() {
                app.search(text.to_string());
            }
        });
        let weak = Rc::downgrade(self);
        ui.on_open_result(move |index| {
            if let Some(app) = weak.upgrade() {
                let target = app
                    .search
                    .borrow()
                    .hits
                    .get(index as usize)
                    .map(|hit| hit.target);
                if let Some(anchor) = target {
                    app.reader.borrow_mut().go_to(anchor, true);
                    app.close_panel_keeping_highlights();
                    app.after_reader_input(Default::default());
                }
            }
        });
        let weak = Rc::downgrade(self);
        ui.on_go_to(move |page| {
            if let Some(app) = weak.upgrade() {
                let page = page.max(1) as u32 - 1;
                app.jump(Anchor::Fixed { page, frac: 0.0 }, false);
            }
        });
        let weak = Rc::downgrade(self);
        ui.on_password(move |text| {
            if let Some(app) = weak.upgrade() {
                app.set_panel(Panel::None);
                app.reader
                    .borrow_mut()
                    .reopen_with_password(&app.worker, text.to_string());
            }
        });
        let weak = Rc::downgrade(self);
        ui.on_cancel_password(move || {
            if let Some(app) = weak.upgrade() {
                app.set_panel(Panel::None);
                app.close_book();
            }
        });
        let weak = Rc::downgrade(self);
        ui.on_set_theme(move |index| {
            if let Some(app) = weak.upgrade() {
                app.update_settings(|s| s.theme = settings_ui::theme_of(index));
                app.show_quick_settings();
            }
        });
        let weak = Rc::downgrade(self);
        ui.on_set_dimmer(move |value| {
            if let Some(app) = weak.upgrade() {
                app.update_settings(|s| s.dimmer = value);
                if let Some(window) = app.window() {
                    window.global::<PanelsUi>().set_dimmer(value);
                }
            }
        });
        let weak = Rc::downgrade(self);
        ui.on_set_transition(move |index| {
            if let Some(app) = weak.upgrade() {
                app.update_settings(|s| s.page_transition = settings_ui::transition_of(index));
                app.show_quick_settings();
            }
        });
        let weak = Rc::downgrade(self);
        ui.on_set_direction(move |index| {
            if let Some(app) = weak.upgrade() {
                let direction = if index == 1 {
                    Direction::Rtl
                } else {
                    Direction::Ltr
                };
                app.set_book_layout(Some(direction), None);
            }
        });
        let weak = Rc::downgrade(self);
        ui.on_set_fit(move |index| {
            if let Some(app) = weak.upgrade() {
                let fit = if index == 1 { Fit::Width } else { Fit::Page };
                app.set_book_layout(None, Some(fit));
            }
        });
    }

    fn set_panel(&self, panel: Panel) {
        if let Some(window) = self.window() {
            window.global::<PanelsUi>().set_panel(panel);
        }
    }

    /// The open panel of the reader, if any.
    pub(super) fn panel(&self) -> Panel {
        self.window()
            .map_or(Panel::None, |w| w.global::<PanelsUi>().get_panel())
    }

    pub fn open_panel(self: &Rc<Self>, panel: Panel) {
        let Some(window) = self.window() else { return };
        let ui = window.global::<PanelsUi>();
        match panel {
            Panel::Contents => {
                self.show_bookmarks();
                self.load_outline();
            }
            Panel::Quick => self.show_quick_settings(),
            Panel::GoTo => ui.set_page_count(window.global::<ReaderUi>().get_page_count()),
            _ => {}
        }
        ui.set_panel(panel);
    }

    /// Closes the open panel; closing the search also clears its highlights,
    /// and without its password the document cannot be read.
    pub(super) fn close_panel(self: &Rc<Self>) {
        let panel = self.panel();
        self.set_panel(Panel::None);
        match panel {
            Panel::Search => self.start_search(String::new()),
            Panel::Password => self.close_book(),
            _ => {}
        }
    }

    /// Forgets what the panels show about the document: it is replaced or closed.
    pub(super) fn reset_panels(&self) {
        self.set_panel(Panel::None);
        self.start_search(String::new());
        self.outline.borrow_mut().clear();
        self.show_outline();
        if let Some(window) = self.window() {
            window.global::<ReaderUi>().set_bookmarked(false);
            window
                .global::<PanelsUi>()
                .set_bookmarks(ModelRc::new(VecModel::<BookmarkRow>::default()));
        }
    }

    /// Replaces the current search, its results and its highlights. An empty
    /// query only ends it. Results still on their way have an older number.
    fn start_search(&self, query: String) {
        self.worker.cancel_interactive();
        self.reader.borrow_mut().clear_highlights();
        let id = self.search.borrow().id + 1;
        let state = SearchState {
            id,
            query,
            ..Default::default()
        };
        if let Some(window) = self.window() {
            let searched = !state.query.trim().is_empty();
            let ui = window.global::<PanelsUi>();
            ui.set_search_text(state.query.as_str().into());
            ui.set_results(state.rows.clone().into());
            ui.set_result_count(0);
            ui.set_searching(searched);
            ui.set_searched(searched);
        }
        *self.search.borrow_mut() = state;
    }

    fn close_panel_keeping_highlights(&self) {
        self.set_panel(Panel::None);
    }

    fn jump(self: &Rc<Self>, anchor: Anchor, hit: bool) {
        self.reader.borrow_mut().go_to(anchor, hit);
        self.set_panel(Panel::None);
        self.after_reader_input(Default::default());
    }

    pub(super) fn outline_ready(&self, epoch: u64, items: Vec<OutlineItem>) {
        if self.reader.borrow().epoch() != Some(epoch) {
            return;
        }
        *self.outline.borrow_mut() = items;
        self.show_outline();
    }

    /// Shows the contents, with the page numbers of the current layout.
    pub(super) fn show_outline(&self) {
        let reader = self.reader.borrow();
        let rows: Vec<OutlineRow> = self
            .outline
            .borrow()
            .iter()
            .map(|item| OutlineRow {
                title: item.title.clone().into(),
                level: item.level as i32,
                page: reader.page_number(item.target),
            })
            .collect();
        drop(reader);
        if let Some(window) = self.window() {
            window
                .global::<PanelsUi>()
                .set_outline(ModelRc::new(VecModel::from(rows)));
        }
    }

    /// Starts a search, for the command-line checks.
    #[cfg(feature = "devtools")]
    pub fn run_search(self: &Rc<Self>, query: String) {
        self.search(query);
    }

    fn search(self: &Rc<Self>, query: String) {
        let Some(epoch) = self.reader.borrow().epoch() else {
            return;
        };
        self.start_search(query.clone());
        if !query.trim().is_empty() {
            let id = self.search.borrow().id;
            self.worker.submit(
                Priority::Interactive,
                Box::new(Search {
                    epoch,
                    id,
                    query,
                    next: 0,
                    found: 0,
                }),
            );
        }
    }

    /// A new layout ended the work asked for by the panels, and changed the
    /// numbers of the pages: asks again.
    pub(super) fn resume_panel_work(self: &Rc<Self>) {
        let query = self.search.borrow().query.clone();
        if !query.trim().is_empty() {
            self.search(query);
        }
        if self.panel() == Panel::Contents {
            self.load_outline();
        }
    }

    fn load_outline(&self) {
        if let Some(epoch) = self.reader.borrow().epoch() {
            self.worker
                .submit(Priority::Interactive, Box::new(LoadOutline { epoch }));
        }
    }

    pub(super) fn search_progress(
        self: &Rc<Self>,
        epoch: u64,
        id: u64,
        hits: Vec<SearchHit>,
        done: bool,
    ) {
        if self.reader.borrow().epoch() != Some(epoch) || self.search.borrow().id != id {
            return;
        }
        let mut state = self.search.borrow_mut();
        for hit in &hits {
            state.rows.push(SearchRow {
                page: hit.page as i32 + 1,
                before: hit.before.trim_start().into(),
                matched: hit.matched.clone().into(),
                after: hit.after.trim_end().into(),
            });
        }
        state.hits.extend(hits);
        let count = state.hits.len() as i32;
        drop(state);
        if let Some(window) = self.window() {
            let ui = window.global::<PanelsUi>();
            ui.set_result_count(count);
            ui.set_searching(!done);
        }
        self.request_highlights();
    }

    /// Asks for the matches on the pages on screen that do not have them yet.
    pub(super) fn request_highlights(&self) {
        let query = self.search.borrow().query.clone();
        let Some(epoch) = self.reader.borrow().epoch() else {
            return;
        };
        if query.trim().is_empty() {
            return;
        }
        let reader = self.reader.borrow();
        let pages: Vec<usize> = reader
            .visible_pages()
            .into_iter()
            .filter(|p| !reader.has_highlights(*p))
            .collect();
        drop(reader);
        if !pages.is_empty() {
            self.worker.submit(
                Priority::Interactive,
                Box::new(Highlights {
                    epoch,
                    pages,
                    query,
                }),
            );
        }
    }

    /// Shows the password dialog after a refused opening.
    pub(super) fn ask_password(&self, error: ErrorCode) {
        if let Some(window) = self.window() {
            let ui = window.global::<PanelsUi>();
            ui.set_password_wrong(error == ErrorCode::PasswordIncorrect);
            ui.set_panel(Panel::Password);
        }
    }

    fn bookmarks(&self) -> Vec<Bookmark> {
        let id = self.reading.borrow().clone();
        id.and_then(|id| self.library.borrow().get(&id).map(|b| b.bookmarks.clone()))
            .unwrap_or_default()
    }

    fn edit_bookmarks(self: &Rc<Self>, change: impl FnOnce(&mut Vec<Bookmark>)) {
        let Some(id) = self.reading.borrow().clone() else {
            return;
        };
        if let Some(book) = self.library.borrow_mut().get_mut(&id) {
            change(&mut book.bookmarks);
            book.bookmarks
                .sort_by(|a, b| by_position(&a.anchor, &b.anchor));
        }
        self.schedule_library_save();
        self.show_bookmarks();
    }

    fn toggle_bookmark(self: &Rc<Self>) {
        let reader = self.reader.borrow();
        let Some((anchor, _, _)) = reader.position() else {
            return;
        };
        let page = reader.page_number(anchor);
        let numbers: Vec<i32> = self
            .bookmarks()
            .iter()
            .map(|b| reader.page_number(b.anchor))
            .collect();
        drop(reader);
        self.edit_bookmarks(|marks| {
            if numbers.contains(&page) {
                let mut numbers = numbers.iter();
                marks.retain(|_| numbers.next() != Some(&page));
            } else {
                marks.push(Bookmark {
                    anchor,
                    label: String::new(),
                    created_at: library::now(),
                });
            }
        });
    }

    /// Shows the bookmarks of the open book and whether the page has one.
    pub(super) fn show_bookmarks(&self) {
        let marks = self.bookmarks();
        let reader = self.reader.borrow();
        let page = reader
            .position()
            .map(|(anchor, ..)| reader.page_number(anchor));
        let rows: Vec<BookmarkRow> = marks
            .iter()
            .map(|b| BookmarkRow {
                page: reader.page_number(b.anchor),
            })
            .collect();
        drop(reader);
        let Some(window) = self.window() else { return };
        window
            .global::<ReaderUi>()
            .set_bookmarked(page.is_some_and(|p| rows.iter().any(|r| r.page == p)));
        window
            .global::<PanelsUi>()
            .set_bookmarks(ModelRc::new(VecModel::from(rows)));
    }

    fn show_quick_settings(&self) {
        let settings = self.settings();
        let (direction, fit) = self.reader.borrow().book_layout();
        let paged =
            self.reader.borrow().mode() == Some(e_reader_core::settings::ReadingMode::Paged);
        let reflowable = self.reader.borrow().is_reflowable();
        let Some(window) = self.window() else { return };
        let ui = window.global::<PanelsUi>();
        ui.set_theme(window.global::<SettingsUi>().get_theme());
        ui.set_dimmer(settings.dimmer);
        ui.set_transition(settings_ui::transition_index(settings.page_transition));
        ui.set_direction(i32::from(
            direction.unwrap_or(settings.reading_direction) == Direction::Rtl,
        ));
        ui.set_fit(i32::from(fit.unwrap_or(settings.paged_fit) == Fit::Width));
        ui.set_paged(paged);
        ui.set_reflowable(reflowable);
    }

    /// Direction or fit chosen for this book only.
    fn set_book_layout(self: &Rc<Self>, direction: Option<Direction>, fit: Option<Fit>) {
        let settings = self.settings();
        let tone = self.tone();
        self.reader
            .borrow_mut()
            .set_book_layout(direction, fit, &settings, tone);
        if let Some(id) = self.reading.borrow().clone()
            && let Some(book) = self.library.borrow_mut().get_mut(&id)
        {
            book.direction = direction.or(book.direction);
            book.fit = fit.or(book.fit);
        }
        self.schedule_library_save();
        self.show_quick_settings();
        self.after_reader_input(Default::default());
    }
}
