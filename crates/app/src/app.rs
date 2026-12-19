//! Global state, Slint callback wiring and navigation between screens.

use crate::platform::{self, Dirs};
use crate::reader::{PageTone, Reaction, Reader, nav_key};
use crate::{
    AppUi, AppWindow, LibraryUi, Notice, ReaderUi, Screen, SettingsUi, Theme, ThemeChoice,
    ThemeKind,
};
use anyhow::Result;
use e_reader_core::document::OpenContext;
use e_reader_core::settings::{Language, Settings, ThemeSetting};
use e_reader_core::view::tiles::TileKey;
use e_reader_core::worker::{Worker, WorkerEvent};
use slint::{ComponentHandle, Rgba8Pixel, SharedPixelBuffer};
use std::cell::{Cell, RefCell};
use std::ffi::OsString;
use std::path::PathBuf;
use std::rc::{Rc, Weak};
use std::time::{Duration, Instant};

const NOTICE_DURATION: Duration = Duration::from_millis(2200);

/// What the command line asks for.
pub struct Launch {
    pub open: Option<PathBuf>,
    #[cfg(feature = "devtools")]
    pub dev: crate::devtools::Options,
}

impl Launch {
    pub fn from_args(args: impl Iterator<Item = OsString>) -> Result<Self> {
        #[cfg(feature = "devtools")]
        {
            let (dev, open) = crate::devtools::Options::parse(args)?;
            Ok(Launch { open, dev })
        }
        #[cfg(not(feature = "devtools"))]
        {
            let mut args = args;
            Ok(Launch {
                open: args.next().map(PathBuf::from),
            })
        }
    }
}

/// An animation step run on every frame; returns whether it needs more frames.
type FrameHook = Box<dyn FnMut(Instant) -> bool>;

/// Events of the document thread, converted for the interface thread.
enum UiEvent {
    Core(WorkerEvent),
    Tile(TileKey, SharedPixelBuffer<Rgba8Pixel>),
}

thread_local! {
    /// The application, for events coming from other threads.
    static APP: RefCell<Weak<App>> = const { RefCell::new(Weak::new()) };
}

pub struct App {
    window: slint::Weak<AppWindow>,
    settings: RefCell<Settings>,
    frame_hooks: RefCell<Vec<FrameHook>>,
    worker: Worker,
    reader: RefCell<Reader>,
    reader_animating: Cell<bool>,
    reader_timer: slint::Timer,
    notice_timer: slint::Timer,
}

pub fn run(launch: Launch) -> Result<()> {
    let window = AppWindow::new()?;
    let dirs = platform::dirs();
    let app = App::new(&window, Settings::default(), &dirs)?;
    #[cfg(feature = "devtools")]
    crate::devtools::install(&app, &launch.dev)?;
    if let Some(path) = launch.open {
        app.open_book(path);
    }
    window.run()?;
    // The callbacks only hold weak references: keep the state alive until here.
    drop(app);
    Ok(())
}

fn dispatch(event: UiEvent) {
    if let Some(app) = APP.with(|app| app.borrow().upgrade()) {
        app.on_worker_event(event);
    }
}

impl App {
    pub fn new(window: &AppWindow, settings: Settings, dirs: &Dirs) -> Result<Rc<App>> {
        let ctx = OpenContext::new(platform::pdfium_candidates(), dirs.cache.clone());
        let worker = Worker::spawn(
            ctx,
            Box::new(|event| {
                let event = match event {
                    WorkerEvent::TileReady { key, bitmap } => {
                        let mut buffer =
                            SharedPixelBuffer::<Rgba8Pixel>::new(bitmap.width, bitmap.height);
                        buffer.make_mut_bytes().copy_from_slice(&bitmap.pixels);
                        UiEvent::Tile(key, buffer)
                    }
                    other => UiEvent::Core(other),
                };
                // Fails only once the event loop is gone, when nobody needs the event.
                let _ = slint::invoke_from_event_loop(move || dispatch(event));
            }),
        )?;
        let app = Rc::new(App {
            window: window.as_weak(),
            settings: RefCell::new(settings),
            frame_hooks: RefCell::new(Vec::new()),
            worker,
            reader: RefCell::new(Reader::new(window)),
            reader_animating: Cell::new(false),
            reader_timer: slint::Timer::default(),
            notice_timer: slint::Timer::default(),
        });
        APP.with(|slot| *slot.borrow_mut() = Rc::downgrade(&app));
        app.wire(window);
        app.apply_settings();
        Ok(app)
    }

    pub fn window(&self) -> Option<AppWindow> {
        self.window.upgrade()
    }

    fn wire(self: &Rc<Self>, window: &AppWindow) {
        let weak = Rc::downgrade(self);
        let with = move |f: fn(&Rc<App>)| {
            let weak = weak.clone();
            move || {
                if let Some(app) = weak.upgrade() {
                    f(&app);
                }
            }
        };
        let ui = window.global::<AppUi>();
        ui.on_frame(with(|app| app.on_frame()));
        ui.on_back(with(|app| app.back()));
        ui.on_theme_changed(with(|app| app.reader_settings_changed()));

        let library = window.global::<LibraryUi>();
        library.on_open_settings(with(|app| app.navigate(Screen::Settings)));
        library.on_add_books(with(|_| {
            log::info!("the file browser is not available yet")
        }));

        let settings = window.global::<SettingsUi>();
        settings.on_close(with(|app| app.navigate(Screen::Library)));
        let weak = Rc::downgrade(self);
        settings.on_set_language(move |index| {
            if let Some(app) = weak.upgrade() {
                app.update_settings(|s| {
                    s.language = match index {
                        1 => Language::En,
                        2 => Language::Fr,
                        _ => Language::System,
                    }
                });
            }
        });
        let weak = Rc::downgrade(self);
        settings.on_set_theme(move |index| {
            if let Some(app) = weak.upgrade() {
                app.update_settings(|s| {
                    s.theme = match index {
                        1 => ThemeSetting::Light,
                        2 => ThemeSetting::Sepia,
                        3 => ThemeSetting::Dark,
                        _ => ThemeSetting::System,
                    }
                });
            }
        });
        self.wire_reader(window);
    }

    fn wire_reader(self: &Rc<Self>, window: &AppWindow) {
        let ui = window.global::<ReaderUi>();
        let weak = Rc::downgrade(self);
        ui.on_resized(move |w, h| {
            if let Some(app) = weak.upgrade() {
                let scale = app.window().map_or(1.0, |w| w.window().scale_factor());
                app.reader.borrow_mut().resized(w, h, scale);
                app.after_reader_input(Reaction::default());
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

    pub fn settings(&self) -> Settings {
        self.settings.borrow().clone()
    }

    pub fn update_settings(&self, change: impl FnOnce(&mut Settings)) {
        {
            let mut settings = self.settings.borrow_mut();
            change(&mut settings);
            settings.clamp();
        }
        self.apply_settings();
        self.reader_settings_changed();
    }

    fn apply_settings(&self) {
        let Some(window) = self.window() else { return };
        let settings = self.settings.borrow();
        let (theme, theme_index) = match settings.theme {
            ThemeSetting::System => (ThemeChoice::System, 0),
            ThemeSetting::Light => (ThemeChoice::Light, 1),
            ThemeSetting::Sepia => (ThemeChoice::Sepia, 2),
            ThemeSetting::Dark => (ThemeChoice::Dark, 3),
        };
        window.global::<Theme>().set_choice(theme);
        let ui = window.global::<SettingsUi>();
        ui.set_theme(theme_index);
        ui.set_language(match settings.language {
            Language::System => 0,
            Language::En => 1,
            Language::Fr => 2,
        });
        let locale = sys_locale::get_locale();
        let language = settings.language.resolve(locale.as_deref());
        if let Err(err) = slint::select_bundled_translation(language) {
            log::warn!("cannot select the `{language}` translation: {err:?}");
        }
    }

    fn tone(&self) -> PageTone {
        match self.window().map(|w| w.global::<Theme>().get_kind()) {
            Some(ThemeKind::Sepia) => PageTone::Sepia,
            Some(ThemeKind::Dark) => PageTone::Dark,
            _ => PageTone::Light,
        }
    }

    fn reader_settings_changed(&self) {
        let settings = self.settings();
        let tone = self.tone();
        self.reader.borrow_mut().apply_settings(&settings, tone);
        self.reader.borrow_mut().request_tiles(&self.worker);
    }

    pub fn navigate(&self, screen: Screen) {
        if let Some(window) = self.window() {
            window.global::<AppUi>().set_screen(screen);
        }
    }

    pub fn open_book(self: &Rc<Self>, path: PathBuf) {
        self.reader.borrow_mut().open(&self.worker, path);
        self.navigate(Screen::Reader);
    }

    fn close_book(&self) {
        self.reader.borrow_mut().close(&self.worker);
        self.navigate(Screen::Library);
    }

    fn toggle_mode(self: &Rc<Self>) {
        let settings = self.settings();
        let tone = self.tone();
        self.reader.borrow_mut().toggle_mode(&settings, tone);
        self.after_reader_input(Reaction::default());
    }

    fn back(&self) {
        let Some(window) = self.window() else { return };
        match window.global::<AppUi>().get_screen() {
            Screen::Reader => {
                if self.reader.borrow_mut().hide_overlay() {
                    return;
                }
                if window.window().is_fullscreen() {
                    window.window().set_fullscreen(false);
                    return;
                }
                self.close_book();
            }
            Screen::Library => {
                if cfg!(target_os = "android") {
                    // Leaving the library closes the application on Android.
                    let _ = slint::quit_event_loop();
                }
            }
            _ => self.navigate(Screen::Library),
        }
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
        let Some(key) = nav_key(text, ctrl, shift) else {
            return false;
        };
        let reaction = self.reader.borrow_mut().key(key);
        self.after_reader_input(reaction);
        true
    }

    /// Common follow-up of every reader input: notices, frames, tiles, timer.
    pub fn after_reader_input(self: &Rc<Self>, reaction: Reaction) {
        if let Some(notice) = reaction.notice {
            self.show_notice(notice);
        }
        if reaction.animate || self.reader.borrow().needs_frames() {
            self.animate_reader();
        }
        self.reader.borrow_mut().request_tiles(&self.worker);
        self.schedule_reader_poll();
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

    fn animate_reader(self: &Rc<Self>) {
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
            more
        });
    }

    fn on_worker_event(self: &Rc<Self>, event: UiEvent) {
        let settings = self.settings();
        let tone = self.tone();
        match event {
            UiEvent::Tile(key, buffer) => {
                let image = slint::Image::from_rgba8(buffer);
                if self.reader.borrow_mut().tile_ready(key, image) {
                    self.animate_reader();
                }
            }
            UiEvent::Core(WorkerEvent::Opened { epoch, info, sizes }) => {
                self.reader
                    .borrow_mut()
                    .opened(epoch, info, sizes, &settings, tone);
                self.reader.borrow_mut().request_tiles(&self.worker);
            }
            UiEvent::Core(WorkerEvent::OpenFailed { epoch, error }) => {
                self.reader.borrow_mut().open_failed(epoch, error);
            }
            UiEvent::Core(WorkerEvent::PageSizesChanged { epoch, sizes }) => {
                self.reader
                    .borrow_mut()
                    .sizes_changed(epoch, &sizes, &settings, tone);
                self.reader.borrow_mut().request_tiles(&self.worker);
            }
            UiEvent::Core(WorkerEvent::TileFailed { key, error }) => {
                log::debug!("tile of page {} failed: {error:?}", key.page);
            }
            UiEvent::Core(WorkerEvent::TileReady { .. } | WorkerEvent::JobDone { .. }) => {}
        }
    }

    pub fn show_notice(self: &Rc<Self>, notice: Notice) {
        let Some(window) = self.window() else { return };
        let ui = window.global::<AppUi>();
        ui.set_notice(notice);
        ui.set_notice_shown(true);
        let weak = self.window.clone();
        self.notice_timer
            .start(slint::TimerMode::SingleShot, NOTICE_DURATION, move || {
                if let Some(window) = weak.upgrade() {
                    window.global::<AppUi>().set_notice_shown(false);
                }
            });
    }

    /// Runs `hook` on every frame until it returns `false`.
    pub fn animate(&self, hook: impl FnMut(Instant) -> bool + 'static) {
        self.frame_hooks.borrow_mut().push(Box::new(hook));
        self.set_ticking(true);
    }

    fn on_frame(&self) {
        let now = Instant::now();
        // Hooks may register new hooks: run them outside of the borrow.
        let mut hooks = std::mem::take(&mut *self.frame_hooks.borrow_mut());
        hooks.retain_mut(|hook| hook(now));
        let mut current = self.frame_hooks.borrow_mut();
        hooks.append(&mut current);
        *current = hooks;
        let busy = !current.is_empty();
        drop(current);
        self.set_ticking(busy);
    }

    /// Whether nothing moves and the visible pages are fully drawn.
    #[cfg(feature = "devtools")]
    pub fn is_settled(&self) -> bool {
        self.frame_hooks.borrow().is_empty() && self.reader.borrow_mut().is_settled()
    }

    #[cfg(feature = "devtools")]
    pub fn reader(&self) -> &RefCell<Reader> {
        &self.reader
    }

    fn set_ticking(&self, ticking: bool) {
        if let Some(window) = self.window() {
            window.global::<AppUi>().set_ticking(ticking);
        }
    }
}
