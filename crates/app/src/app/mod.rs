//! Global state, Slint callback wiring and navigation between screens.

mod books;
mod reading;
mod store;

use crate::browser_ui::Browser;
use crate::library_ui::LibraryView;
use crate::platform::{self, Dirs};
use crate::reader::Reader;
use crate::{AppUi, AppWindow, Notice, Screen, SettingsUi, Theme, ThemeChoice};
use anyhow::Result;
use e_reader_core::document::OpenContext;
use e_reader_core::library::Library;
use e_reader_core::settings::{Language, Settings, ThemeSetting};
use e_reader_core::storage;
use e_reader_core::view::tiles::TileKey;
use e_reader_core::worker::{Worker, WorkerEvent};
use slint::{ComponentHandle, Rgba8Pixel, SharedPixelBuffer};
use std::cell::{Cell, RefCell};
use std::ffi::OsString;
use std::path::PathBuf;
use std::rc::{Rc, Weak};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};
use store::Store;

const NOTICE_DURATION: Duration = Duration::from_millis(2200);
const SETTINGS_SAVE_DELAY: Duration = Duration::from_millis(500);
const LIBRARY_SAVE_DELAY: Duration = Duration::from_secs(1);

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
    Cover(String, Option<SharedPixelBuffer<Rgba8Pixel>>),
}

thread_local! {
    /// The application, for events coming from other threads.
    static APP: RefCell<Weak<App>> = const { RefCell::new(Weak::new()) };
}

pub struct App {
    window: slint::Weak<AppWindow>,
    dirs: Dirs,
    store: RefCell<Store>,
    settings: RefCell<Settings>,
    library: RefCell<Library>,
    frame_hooks: RefCell<Vec<FrameHook>>,
    worker: Worker,
    reader: RefCell<Reader>,
    /// Library id of the book in the reader, once known.
    reading: RefCell<Option<String>>,
    /// A file opened from outside the library, waiting for its identity.
    pending_open: RefCell<Option<PathBuf>>,
    reader_animating: Cell<bool>,
    reader_timer: slint::Timer,
    notice_timer: slint::Timer,
    settings_timer: slint::Timer,
    library_timer: slint::Timer,
    library_view: RefCell<LibraryView>,
    browser: RefCell<Browser>,
}

pub fn run(launch: Launch) -> Result<()> {
    let dirs = platform::dirs();
    // The only reads on this thread: before the interface exists.
    let mut settings: Settings = storage::load_or_default(&dirs.settings_file());
    settings.clamp();
    let library: Library = storage::load_or_default(&dirs.library_file());
    let window = AppWindow::new()?;
    window.window().set_size(slint::LogicalSize::new(
        settings.window_size.width as f32,
        settings.window_size.height as f32,
    ));
    let app = App::new(&window, settings, library, dirs)?;
    #[cfg(feature = "devtools")]
    crate::devtools::install(&app, &launch.dev)?;
    app.start_background_checks();
    #[cfg(feature = "devtools")]
    let browse = launch.dev.screen == Some(Screen::Browser);
    #[cfg(not(feature = "devtools"))]
    let browse = false;
    match launch.open {
        Some(dir) if browse => app.open_browser_at(dir),
        Some(path) => app.open_path(path),
        None => {}
    }
    window.run()?;
    app.shutdown();
    Ok(())
}

/// Background tasks started and not finished yet.
static BACKGROUND_TASKS: AtomicUsize = AtomicUsize::new(0);

/// Runs `work` on a short thread, then `done` with its result on the interface thread.
fn background<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static, done: fn(&Rc<App>, T)) {
    BACKGROUND_TASKS.fetch_add(1, Ordering::SeqCst);
    let spawned = std::thread::Builder::new()
        .name("background".into())
        .spawn(move || {
            let result = work();
            // Fails only once the event loop is gone, when nobody needs the result.
            let _ = slint::invoke_from_event_loop(move || {
                BACKGROUND_TASKS.fetch_sub(1, Ordering::SeqCst);
                if let Some(app) = APP.with(|app| app.borrow().upgrade()) {
                    done(&app, result);
                }
            });
        });
    if let Err(err) = spawned {
        BACKGROUND_TASKS.fetch_sub(1, Ordering::SeqCst);
        log::error!("cannot start a background thread: {err}");
    }
}

fn pixels(bitmap: &e_reader_core::document::Bitmap) -> SharedPixelBuffer<Rgba8Pixel> {
    let mut buffer = SharedPixelBuffer::<Rgba8Pixel>::new(bitmap.width, bitmap.height);
    buffer.make_mut_bytes().copy_from_slice(&bitmap.pixels);
    buffer
}

fn dispatch(event: UiEvent) {
    if let Some(app) = APP.with(|app| app.borrow().upgrade()) {
        app.on_worker_event(event);
    }
}

impl App {
    fn new(
        window: &AppWindow,
        settings: Settings,
        library: Library,
        dirs: Dirs,
    ) -> Result<Rc<App>> {
        let ctx = OpenContext::new(platform::pdfium_candidates(), dirs.cache.clone());
        let worker = Worker::spawn(
            ctx,
            Box::new(|event| {
                let event = match event {
                    WorkerEvent::TileReady { key, bitmap } => UiEvent::Tile(key, pixels(&bitmap)),
                    WorkerEvent::CoverReady { id, bitmap } => {
                        UiEvent::Cover(id, bitmap.as_ref().map(pixels))
                    }
                    other => UiEvent::Core(other),
                };
                // Fails only once the event loop is gone, when nobody needs the event.
                let _ = slint::invoke_from_event_loop(move || dispatch(event));
            }),
        )?;
        let app = Rc::new(App {
            window: window.as_weak(),
            store: RefCell::new(Store::spawn()?),
            settings: RefCell::new(settings),
            library: RefCell::new(library),
            frame_hooks: RefCell::new(Vec::new()),
            worker,
            reader: RefCell::new(Reader::new(window)),
            reading: RefCell::new(None),
            pending_open: RefCell::new(None),
            reader_animating: Cell::new(false),
            reader_timer: slint::Timer::default(),
            notice_timer: slint::Timer::default(),
            settings_timer: slint::Timer::default(),
            library_timer: slint::Timer::default(),
            library_view: RefCell::new(LibraryView::new(window, dirs.covers())),
            browser: RefCell::new(Browser::new(window)),
            dirs,
        });
        APP.with(|slot| *slot.borrow_mut() = Rc::downgrade(&app));
        app.wire(window);
        app.apply_settings();
        app.refresh_library();
        Ok(app)
    }

    pub fn window(&self) -> Option<AppWindow> {
        self.window.upgrade()
    }

    fn wire(self: &Rc<Self>, window: &AppWindow) {
        let ui = window.global::<AppUi>();
        let weak = Rc::downgrade(self);
        ui.on_frame(move || {
            if let Some(app) = weak.upgrade() {
                app.on_frame();
            }
        });
        let weak = Rc::downgrade(self);
        ui.on_back(move || {
            if let Some(app) = weak.upgrade() {
                app.back();
            }
        });
        let weak = Rc::downgrade(self);
        ui.on_theme_changed(move || {
            if let Some(app) = weak.upgrade() {
                app.reader_settings_changed();
            }
        });

        let settings = window.global::<SettingsUi>();
        let weak = Rc::downgrade(self);
        settings.on_close(move || {
            if let Some(app) = weak.upgrade() {
                app.navigate(Screen::Library);
            }
        });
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
        self.wire_library(window);
        self.wire_browser(window);
    }

    pub fn settings(&self) -> Settings {
        self.settings.borrow().clone()
    }

    /// Changes the settings, applies them at once and saves them shortly after.
    pub fn update_settings(self: &Rc<Self>, change: impl FnOnce(&mut Settings)) {
        {
            let mut settings = self.settings.borrow_mut();
            change(&mut settings);
            settings.clamp();
        }
        self.apply_settings();
        self.reader_settings_changed();
        self.schedule_settings_save();
    }

    fn schedule_settings_save(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        self.settings_timer.start(
            slint::TimerMode::SingleShot,
            SETTINGS_SAVE_DELAY,
            move || {
                if let Some(app) = weak.upgrade() {
                    app.save_settings_now();
                }
            },
        );
    }

    fn save_settings_now(&self) {
        let bytes = storage::to_json(&*self.settings.borrow());
        self.store.borrow().write(self.dirs.settings_file(), bytes);
    }

    fn schedule_library_save(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        self.library_timer.start(
            slint::TimerMode::SingleShot,
            LIBRARY_SAVE_DELAY,
            move || {
                if let Some(app) = weak.upgrade() {
                    app.save_library_now();
                }
            },
        );
    }

    fn save_library_now(&self) {
        self.library_timer.stop();
        let bytes = storage::to_json(&*self.library.borrow());
        self.store.borrow().write(self.dirs.library_file(), bytes);
    }

    /// Saves everything at once and waits for the disk, before quitting.
    fn shutdown(&self) {
        self.track_position();
        if let Some(window) = self.window() {
            let size = window
                .window()
                .size()
                .to_logical(window.window().scale_factor());
            let mut settings = self.settings.borrow_mut();
            settings.window_size.width = size.width.round() as u32;
            settings.window_size.height = size.height.round() as u32;
            settings.clamp();
        }
        self.save_settings_now();
        self.save_library_now();
        self.store.borrow_mut().flush();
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

    pub fn navigate(&self, screen: Screen) {
        if let Some(window) = self.window() {
            window.global::<AppUi>().set_screen(screen);
        }
    }

    /// Back button or Escape: closes the open panel, then the reader
    /// overlay, then goes back to the previous screen.
    fn back(self: &Rc<Self>) {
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
                if self.library_view.borrow_mut().close_menu() {
                    return;
                }
                if cfg!(target_os = "android") {
                    // Leaving the library closes the application on Android.
                    let _ = slint::quit_event_loop();
                }
            }
            _ => self.navigate(Screen::Library),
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

    fn on_worker_event(self: &Rc<Self>, event: UiEvent) {
        match event {
            UiEvent::Tile(key, buffer) => {
                let image = slint::Image::from_rgba8(buffer);
                if self.reader.borrow_mut().tile_ready(key, image) {
                    self.animate_reader();
                }
            }
            UiEvent::Cover(id, buffer) => {
                self.cover_ready(id, buffer.map(slint::Image::from_rgba8))
            }
            UiEvent::Core(WorkerEvent::BookProbed { path, result }) => {
                self.book_probed(path, result)
            }
            #[cfg(feature = "devtools")]
            UiEvent::Core(WorkerEvent::JobDone { result, .. }) => {
                crate::devtools::job_done(self, result)
            }
            UiEvent::Core(event) => self.reader_event(event),
        }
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

    fn set_ticking(&self, ticking: bool) {
        if let Some(window) = self.window() {
            window.global::<AppUi>().set_ticking(ticking);
        }
    }

    /// Whether nothing moves and the visible pages are fully drawn.
    #[cfg(feature = "devtools")]
    pub fn is_settled(&self) -> bool {
        self.frame_hooks.borrow().is_empty()
            && BACKGROUND_TASKS.load(Ordering::SeqCst) == 0
            && self.worker.is_idle()
            && self.reader.borrow_mut().is_settled()
    }

    #[cfg(feature = "devtools")]
    pub fn reader(&self) -> &RefCell<Reader> {
        &self.reader
    }

    #[cfg(feature = "devtools")]
    pub fn submit_job(&self, job: Box<dyn e_reader_core::worker::Job>) {
        self.worker
            .submit(e_reader_core::worker::Priority::Background, job);
    }

    #[cfg(feature = "devtools")]
    pub fn data_dir(&self) -> PathBuf {
        self.dirs.data.clone()
    }
}
