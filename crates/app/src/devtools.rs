//! Command-line options used to check the interface without a person at the
//! screen: open a given state, wait until it is drawn, save a PNG and quit.

use crate::app::App;
use crate::{AppUi, Screen};
use anyhow::{Context, Result, anyhow, bail};
use e_reader_core::settings::{Language, ThemeSetting};
use slint::ComponentHandle;
use std::cell::Cell;
use std::ffi::OsString;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

const SNAPSHOT_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug, Default)]
pub struct Options {
    pub snapshot: Option<PathBuf>,
    pub window_size: Option<(u32, u32)>,
    pub screen: Option<Screen>,
    pub theme: Option<ThemeSetting>,
    pub lang: Option<Language>,
    /// Measures the frame ticker instead of taking a snapshot.
    pub tick_test: bool,
}

impl Options {
    /// Splits the arguments into options and the optional document to open.
    pub fn parse(args: impl Iterator<Item = OsString>) -> Result<(Options, Option<PathBuf>)> {
        let mut options = Options::default();
        let mut open = None;
        let mut args = args.peekable();
        while let Some(arg) = args.next() {
            let arg_str = arg.to_string_lossy().into_owned();
            if !arg_str.starts_with("--") {
                open = Some(PathBuf::from(arg));
                continue;
            }
            if arg_str == "--tick-test" {
                options.tick_test = true;
                continue;
            }
            let value = args
                .next()
                .map(|v| v.to_string_lossy().into_owned())
                .ok_or_else(|| anyhow!("`{arg_str}` needs a value"))?;
            match arg_str.as_str() {
                "--snapshot" => options.snapshot = Some(PathBuf::from(value)),
                "--open" => open = Some(PathBuf::from(value)),
                "--window-size" => options.window_size = Some(parse_size(&value)?),
                "--screen" => {
                    options.screen = Some(match value.as_str() {
                        "library" => Screen::Library,
                        "browser" => Screen::Browser,
                        "reader" => Screen::Reader,
                        "settings" => Screen::Settings,
                        "about" => Screen::About,
                        _ => bail!("unknown screen `{value}`"),
                    })
                }
                "--theme" => {
                    options.theme = Some(match value.as_str() {
                        "light" => ThemeSetting::Light,
                        "sepia" => ThemeSetting::Sepia,
                        "dark" => ThemeSetting::Dark,
                        _ => bail!("unknown theme `{value}`"),
                    })
                }
                "--lang" => {
                    options.lang = Some(match value.as_str() {
                        "en" => Language::En,
                        "fr" => Language::Fr,
                        _ => bail!("unknown language `{value}`"),
                    })
                }
                _ => bail!("unknown option `{arg_str}`"),
            }
        }
        Ok((options, open))
    }
}

fn parse_size(value: &str) -> Result<(u32, u32)> {
    let (w, h) = value
        .split_once('x')
        .ok_or_else(|| anyhow!("window size must look like 800x600"))?;
    Ok((w.parse()?, h.parse()?))
}

/// Applies the options to the freshly created application.
pub fn install(app: &Rc<App>, options: &Options) -> Result<()> {
    let window = app.window().context("window is gone")?;
    if let Some((width, height)) = options.window_size {
        window
            .window()
            .set_size(slint::LogicalSize::new(width as f32, height as f32));
    }
    app.update_settings(|s| {
        if let Some(theme) = options.theme {
            s.theme = theme;
        }
        if let Some(lang) = options.lang {
            s.language = lang;
        }
    });
    if let Some(screen) = options.screen {
        window.global::<AppUi>().set_screen(screen);
    }
    if options.tick_test {
        tick_test(app);
    } else if let Some(path) = &options.snapshot {
        snapshot_when_ready(app, path.clone());
    }
    Ok(())
}

/// Counts frame callbacks for 2 s of animation, then for 2 s of rest.
fn tick_test(app: &Rc<App>) {
    let frames = Rc::new(Cell::new(0u32));
    let start = Instant::now();
    let counter = frames.clone();
    app.animate(move |now| {
        counter.set(counter.get() + 1);
        now - start < Duration::from_secs(2)
    });
    let busy = Rc::new(Cell::new(0u32));
    let rest_start = Duration::from_millis(2100);
    let mark = busy.clone();
    let counter = frames.clone();
    slint::Timer::single_shot(rest_start, move || {
        mark.set(counter.get());
        counter.set(0);
    });
    slint::Timer::single_shot(rest_start + Duration::from_secs(2), move || {
        println!(
            "tick-test: {:.1} frames/s while animating, {} frames in 2 s at rest",
            busy.get() as f32 / 2.0,
            frames.get()
        );
        let _ = slint::quit_event_loop();
    });
}

fn snapshot_when_ready(app: &Rc<App>, path: PathBuf) {
    let start = Instant::now();
    let weak = Rc::downgrade(app);
    let timer = Rc::new(slint::Timer::default());
    let keep = timer.clone();
    // A few frames are needed before the window has its final size and content.
    let min_wait = Duration::from_millis(400);
    timer.start(
        slint::TimerMode::Repeated,
        Duration::from_millis(50),
        move || {
            let Some(app) = weak.upgrade() else { return };
            let elapsed = start.elapsed();
            if elapsed < min_wait || (!app.is_settled() && elapsed < SNAPSHOT_TIMEOUT) {
                return;
            }
            keep.stop();
            if let Err(err) = save_snapshot(&app, &path) {
                eprintln!("snapshot failed: {err:#}");
            }
            let _ = slint::quit_event_loop();
        },
    );
}

fn save_snapshot(app: &App, path: &std::path::Path) -> Result<()> {
    let window = app.window().context("window is gone")?;
    let buffer = window.window().take_snapshot()?;
    let image =
        image::RgbaImage::from_raw(buffer.width(), buffer.height(), buffer.as_bytes().to_vec())
            .context("snapshot has an unexpected size")?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    image.save_with_format(path, image::ImageFormat::Png)?;
    println!(
        "snapshot: {} ({}x{})",
        path.display(),
        buffer.width(),
        buffer.height()
    );
    Ok(())
}
