//! Global state, Slint callback wiring and navigation between screens.

use crate::{AppUi, AppWindow, LibraryUi, Screen, SettingsUi, Theme, ThemeChoice};
use anyhow::Result;
use e_reader_core::settings::{Language, Settings, ThemeSetting};
use slint::ComponentHandle;
use std::cell::RefCell;
use std::ffi::OsString;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Instant;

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

pub struct App {
    window: slint::Weak<AppWindow>,
    settings: RefCell<Settings>,
    frame_hooks: RefCell<Vec<FrameHook>>,
}

pub fn run(launch: Launch) -> Result<()> {
    let window = AppWindow::new()?;
    let app = App::new(&window, Settings::default());
    if let Some(path) = &launch.open {
        log::debug!("asked to open {}", path.display());
    }
    #[cfg(feature = "devtools")]
    crate::devtools::install(&app, &launch.dev)?;
    window.run()?;
    // The callbacks only hold weak references: keep the state alive until here.
    drop(app);
    Ok(())
}

impl App {
    pub fn new(window: &AppWindow, settings: Settings) -> Rc<App> {
        let app = Rc::new(App {
            window: window.as_weak(),
            settings: RefCell::new(settings),
            frame_hooks: RefCell::new(Vec::new()),
        });
        app.wire(window);
        app.apply_settings();
        app
    }

    pub fn window(&self) -> Option<AppWindow> {
        self.window.upgrade()
    }

    fn wire(self: &Rc<Self>, window: &AppWindow) {
        let weak = Rc::downgrade(self);
        let with = move |f: fn(&App)| {
            let weak = weak.clone();
            move || {
                if let Some(app) = weak.upgrade() {
                    f(&app);
                }
            }
        };
        let ui = window.global::<AppUi>();
        ui.on_frame(with(App::on_frame));
        ui.on_back(with(App::back));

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
    }

    pub fn update_settings(&self, change: impl FnOnce(&mut Settings)) {
        {
            let mut settings = self.settings.borrow_mut();
            change(&mut settings);
            settings.clamp();
        }
        self.apply_settings();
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

    fn back(&self) {
        let Some(window) = self.window() else { return };
        match window.global::<AppUi>().get_screen() {
            Screen::Library => {
                if cfg!(target_os = "android") {
                    // Leaving the library closes the application on Android.
                    let _ = slint::quit_event_loop();
                }
            }
            _ => self.navigate(Screen::Library),
        }
    }

    /// Runs `hook` on every frame until it returns `false`.
    #[cfg_attr(not(feature = "devtools"), allow(dead_code))]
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

    /// Whether nothing is animating any more, so that a snapshot shows the final state.
    #[cfg(feature = "devtools")]
    pub fn is_settled(&self) -> bool {
        self.frame_hooks.borrow().is_empty()
    }

    fn set_ticking(&self, ticking: bool) {
        if let Some(window) = self.window() {
            window.global::<AppUi>().set_ticking(ticking);
        }
    }
}
