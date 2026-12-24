//! The reader seen from the application: opening books, input, frames,
//! and saving the reading position.

use super::App;
use crate::reader::{BookState, PageTone, Reaction, nav_key};
use crate::{AppWindow, Notice, Panel, ReaderUi, Screen, Theme, ThemeKind};
use e_reader_core::document::ErrorCode;
use e_reader_core::library;
use e_reader_core::view::Anchor;
use e_reader_core::worker::{Priority, WorkerEvent};
use slint::ComponentHandle;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

/// Where a book is: position, progress from 0 to 1, number of pages.
pub(super) type Position = (Anchor, f32, u32);

/// Stable time before a resized reflowable book is laid out again.
const LAYOUT_DELAY: Duration = Duration::from_millis(150);

impl App {
    pub(super) fn wire_reader(self: &Rc<Self>, window: &AppWindow) {
        let ui = window.global::<ReaderUi>();
        let weak = Rc::downgrade(self);
        ui.on_resized(move |w, h| {
            if let Some(app) = weak.upgrade() {
                let scale = app.window().map_or(1.0, |w| w.window().scale_factor());
                app.reader.borrow_mut().resized(w, h, scale);
                app.after_reader_input(Reaction::default());
                // A reflowable book is laid out again once the size is stable.
                let weak = Rc::downgrade(&app);
                app.layout_timer
                    .start(slint::TimerMode::SingleShot, LAYOUT_DELAY, move || {
                        if let Some(app) = weak.upgrade() {
                            app.request_layout();
                        }
                    });
            }
        });
        let weak = Rc::downgrade(self);
        ui.on_pointer(move |phase, x, y| {
            if let Some(app) = weak.upgrade() {
                let reaction = app.reader.borrow_mut().pointer(phase, x, y);
                app.after_reader_input(reaction);
            }
        });
        let weak = Rc::downgrade(self);
        ui.on_secondary_click(move || {
            if let Some(app) = weak.upgrade() {
                app.reader.borrow_mut().toggle_overlay();
            }
        });
        let weak = Rc::downgrade(self);
        ui.on_wheel(move |_, dy, ctrl, x, y| {
            if let Some(app) = weak.upgrade() {
                let reaction = app.reader.borrow_mut().wheel(dy, ctrl, x, y);
                app.after_reader_input(reaction);
            }
        });
        let weak = Rc::downgrade(self);
        ui.on_pinch(move |phase, scale, x, y| {
            if let Some(app) = weak.upgrade() {
                let reaction = app.reader.borrow_mut().pinch(phase, scale, x, y);
                app.after_reader_input(reaction);
            }
        });
        let weak = Rc::downgrade(self);
        ui.on_key(move |text, ctrl, shift| {
            weak.upgrade()
                .is_some_and(|app| app.reader_key(&text, ctrl, shift))
        });
        let weak = Rc::downgrade(self);
        ui.on_back(move || {
            if let Some(app) = weak.upgrade() {
                app.close_book();
            }
        });
        let weak = Rc::downgrade(self);
        ui.on_toggle_mode(move || {
            if let Some(app) = weak.upgrade() {
                app.toggle_mode();
            }
        });
        let weak = Rc::downgrade(self);
        ui.on_seek(move |page| {
            if let Some(app) = weak.upgrade() {
                app.reader.borrow_mut().seek(page.max(1) as usize - 1);
                app.after_reader_input(Reaction::default());
            }
        });
    }

    pub(super) fn tone(&self) -> PageTone {
        match self.window().map(|w| w.global::<Theme>().get_kind()) {
            Some(ThemeKind::Sepia) => PageTone::Sepia,
            Some(ThemeKind::Dark) => PageTone::Dark,
            _ => PageTone::Light,
        }
    }

    pub(super) fn reader_settings_changed(&self) {
        let settings = self.settings();
        let tone = self.tone();
        self.reader.borrow_mut().apply_settings(&settings, tone);
        self.reader.borrow_mut().request_tiles(&self.worker);
        self.request_layout();
    }

    /// Asks for a new layout of a reflowable book when the area or the settings changed.
    pub(super) fn request_layout(&self) {
        let settings = self.settings();
        let wanted = self.reader.borrow().wanted_layout(&settings);
        if let Some(params) = wanted {
            let epoch = self.worker.relayout(params.clone());
            self.reader.borrow_mut().layout_requested(epoch, params);
        }
    }

    /// Opens a book of the library.
    pub(super) fn open_book_id(self: &Rc<Self>, id: &str) {
        let Some(book) = self.library.borrow().get(id).cloned() else {
            return;
        };
        self.reset_panels();
        let state = BookState::of(&book);
        *self.reading.borrow_mut() = Some(book.id.clone());
        *self.pending_open.borrow_mut() = None;
        self.reader
            .borrow_mut()
            .open(&self.worker, book.path.clone(), state);
        self.navigate(Screen::Reader);
        if book.last_opened_at.is_none() {
            self.show_notice(Notice::MenuHint);
        }
        if let Some(book) = self.library.borrow_mut().get_mut(id) {
            book.last_opened_at = Some(library::now());
        }
        self.schedule_library_save();
    }

    /// Opens a file or an image folder, adding it to the library.
    pub fn open_path(self: &Rc<Self>, path: PathBuf) {
        let known = self
            .library
            .borrow()
            .books
            .iter()
            .find(|b| b.path == path)
            .map(|b| b.id.clone());
        if let Some(id) = known {
            self.open_book_id(&id);
            return;
        }
        self.reset_panels();
        self.probe(path.clone(), Priority::Background);
        *self.reading.borrow_mut() = None;
        *self.pending_open.borrow_mut() = Some(path.clone());
        self.reader
            .borrow_mut()
            .open(&self.worker, path, BookState::default());
        self.navigate(Screen::Reader);
        self.show_notice(Notice::MenuHint);
    }

    pub(super) fn close_book(self: &Rc<Self>) {
        self.track_position();
        self.save_library_now();
        let unknown = self.pending_open.borrow_mut().take();
        *self.late_position.borrow_mut() = unknown.zip(self.reader.borrow().position());
        self.reset_panels();
        self.reader.borrow_mut().close(&self.worker);
        *self.reading.borrow_mut() = None;
        if let Some(window) = self.window() {
            window.window().set_fullscreen(false);
        }
        self.navigate(Screen::Library);
    }

    /// Gives the open document the choices and the position of its book,
    /// known only now.
    pub(super) fn adopt_book(self: &Rc<Self>, state: BookState) {
        let settings = self.settings();
        let tone = self.tone();
        self.reader.borrow_mut().adopt(state, &settings, tone);
        self.reader.borrow_mut().request_tiles(&self.worker);
        self.request_layout();
    }

    /// Copies the reading position of the open book into the library;
    /// returns whether it changed.
    pub(super) fn track_position(&self) -> bool {
        let Some(id) = self.reading.borrow().clone() else {
            return false;
        };
        let Some((anchor, progress, pages)) = self.reader.borrow().position() else {
            return false;
        };
        let mut library = self.library.borrow_mut();
        let Some(book) = library.get_mut(&id) else {
            return false;
        };
        let changed = book.position != Some(anchor);
        book.position = Some(anchor);
        book.progress = progress;
        book.page_count = pages;
        changed
    }

    fn toggle_mode(self: &Rc<Self>) {
        let settings = self.settings();
        let tone = self.tone();
        let mode = self.reader.borrow_mut().toggle_mode(&settings, tone);
        self.request_layout();
        // The mode chosen here belongs to this book.
        if mode.is_some()
            && let Some(id) = self.reading.borrow().clone()
            && let Some(book) = self.library.borrow_mut().get_mut(&id)
        {
            book.mode = mode;
            self.schedule_library_save();
        }
        self.after_reader_input(Reaction::default());
    }

    /// Keys of the reader; returns whether the key was used.
    fn reader_key(self: &Rc<Self>, text: &str, ctrl: bool, shift: bool) -> bool {
        use slint::platform::Key;
        let is = |key: Key| text == slint::SharedString::from(key).as_str();
        if is(Key::Return) {
            self.reader.borrow_mut().toggle_overlay();
            return true;
        }
        if is(Key::F11) {
            if let Some(window) = self.window() {
                let full = window.window().is_fullscreen();
                window.window().set_fullscreen(!full);
            }
            return true;
        }
        if !ctrl && text.eq_ignore_ascii_case("m") {
            self.toggle_mode();
            return true;
        }
        if !ctrl && text.eq_ignore_ascii_case("t") {
            self.open_panel(Panel::Contents);
            return true;
        }
        if ctrl && text.eq_ignore_ascii_case("f") {
            self.open_panel(Panel::Search);
            return true;
        }
        if ctrl && text.eq_ignore_ascii_case("b") {
            self.toggle_bookmark_key();
            return true;
        }
        let Some(key) = nav_key(text, ctrl, shift) else {
            return false;
        };
        let reaction = self.reader.borrow_mut().key(key);
        self.after_reader_input(reaction);
        true
    }

    /// Common follow-up of every reader input: notices, frames, tiles,
    /// timer and the saved position.
    pub fn after_reader_input(self: &Rc<Self>, reaction: Reaction) {
        if let Some(notice) = reaction.notice {
            self.show_notice(notice);
        }
        if reaction.animate || self.reader.borrow().needs_frames() {
            self.animate_reader();
        }
        self.reader.borrow_mut().request_tiles(&self.worker);
        self.schedule_reader_poll();
        self.position_changed();
    }

    /// Follows the reading position: saves it, and shows what depends on it.
    fn position_changed(self: &Rc<Self>) {
        if self.track_position() {
            self.schedule_library_save();
            self.show_bookmarks();
            self.request_highlights();
        }
    }

    fn toggle_bookmark_key(self: &Rc<Self>) {
        if let Some(window) = self.window() {
            window.global::<ReaderUi>().invoke_toggle_bookmark();
        }
    }

    fn schedule_reader_poll(self: &Rc<Self>) {
        let Some(deadline) = self.reader.borrow().deadline() else {
            return;
        };
        let weak = Rc::downgrade(self);
        let delay = deadline.saturating_duration_since(Instant::now());
        self.reader_timer
            .start(slint::TimerMode::SingleShot, delay, move || {
                if let Some(app) = weak.upgrade() {
                    let (reaction, _) = app.reader.borrow_mut().poll();
                    app.after_reader_input(reaction);
                }
            });
    }

    pub(super) fn animate_reader(self: &Rc<Self>) {
        if self.reader_animating.replace(true) {
            return;
        }
        let weak = Rc::downgrade(self);
        self.animate(move |now| {
            let Some(app) = weak.upgrade() else {
                return false;
            };
            let more = app.reader.borrow_mut().frame(now);
            app.reader.borrow_mut().request_tiles(&app.worker);
            app.reader_animating.set(more);
            if !more {
                app.position_changed();
            }
            more
        });
    }

    /// Events of the document thread about the open document.
    pub(super) fn reader_event(self: &Rc<Self>, event: WorkerEvent) {
        let settings = self.settings();
        let tone = self.tone();
        match event {
            WorkerEvent::Opened { epoch, info, sizes } => {
                let can_search = info.caps.search;
                self.reader
                    .borrow_mut()
                    .opened(epoch, info, sizes, &settings, tone);
                self.reader.borrow_mut().request_tiles(&self.worker);
                if let Some(window) = self.window() {
                    window.global::<ReaderUi>().set_can_search(can_search);
                }
                self.request_layout();
                self.show_bookmarks();
            }
            WorkerEvent::LayoutProgress { epoch, done } => {
                self.reader.borrow_mut().layout_progress(epoch, done)
            }
            WorkerEvent::LayoutReady { epoch, sizes, map } => {
                self.reader
                    .borrow_mut()
                    .layout_ready(epoch, sizes, map, &settings, tone);
                self.reader.borrow_mut().request_tiles(&self.worker);
                self.show_bookmarks();
                self.show_outline();
                self.resume_panel_work();
            }
            WorkerEvent::OpenFailed { epoch, error } => {
                if matches!(
                    error,
                    ErrorCode::PasswordRequired | ErrorCode::PasswordIncorrect
                ) && self.reader.borrow().epoch() == Some(epoch)
                {
                    self.ask_password(error);
                } else {
                    self.reader.borrow_mut().open_failed(epoch, error);
                }
            }
            WorkerEvent::PageSizesChanged { epoch, sizes } => {
                self.reader
                    .borrow_mut()
                    .sizes_changed(epoch, &sizes, &settings, tone);
                self.reader.borrow_mut().request_tiles(&self.worker);
            }
            WorkerEvent::OpenProgress { epoch, done } => {
                self.reader.borrow_mut().open_progress(epoch, done)
            }
            WorkerEvent::TileFailed { key, error } => {
                log::debug!("tile of page {} failed: {error:?}", key.page);
                self.reader.borrow_mut().tile_failed(key, error);
                self.reader.borrow_mut().request_tiles(&self.worker);
            }
            _ => {}
        }
    }
}
