//! Command-line options used to check the interface without a person at the
//! screen: open a given state, wait until it is drawn, save a PNG and quit.

use crate::app::App;
use crate::{AppUi, Screen};
use anyhow::{Context, Result, anyhow, bail};
use e_reader_core::settings::{Direction, Language, PageTransition, ReadingMode, ThemeSetting};
use e_reader_core::testkit;
use e_reader_core::view::turn::TurnDir;
use e_reader_core::worker::{DocState, Job, Progress, WorkerEvent};
use slint::ComponentHandle;
use std::cell::Cell;
use std::collections::VecDeque;
use std::ffi::OsString;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

const SNAPSHOT_TIMEOUT: Duration = Duration::from_secs(5);
/// Writing the demonstration documents takes longer, mostly in debug builds.
const SEED_TIMEOUT: Duration = Duration::from_secs(90);

#[derive(Debug, Default)]
pub struct Options {
    pub snapshot: Option<PathBuf>,
    pub window_size: Option<(u32, u32)>,
    pub screen: Option<Screen>,
    pub theme: Option<ThemeSetting>,
    pub lang: Option<Language>,
    /// Page to show, from 1.
    pub page: Option<usize>,
    pub mode: Option<ReadingMode>,
    pub zoom: Option<f64>,
    /// Page turn frozen at a progress, for checking its drawing.
    pub turn: Option<(PageTransition, f64)>,
    pub direction: Option<Direction>,
    /// Measures the frame ticker instead of taking a snapshot.
    pub tick_test: bool,
    /// Scrolls or turns pages for this many seconds and reports frame times.
    pub scroll_test: Option<f64>,
    /// Shows the reader overlay.
    pub overlay: bool,
    /// Opens a panel of the reader.
    pub panel: Option<crate::Panel>,
    /// Runs a search in the reader.
    pub search: Option<String>,
    /// Generates the demonstration documents in the data folder and adds them.
    pub seed_demo: bool,
    /// Adds a folder to the library, as the file browser would.
    pub add_folder: Option<PathBuf>,
    /// Keys pressed before the snapshot, one after the other: characters,
    /// `escape`, `return`, `left` or `right`, with an optional `ctrl+` prefix.
    pub keys: VecDeque<String>,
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
            if arg_str == "--overlay" {
                options.overlay = true;
                continue;
            }
            if arg_str == "--seed-demo" {
                options.seed_demo = true;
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
                "--page" => options.page = Some(value.parse()?),
                "--scroll-test" => options.scroll_test = Some(value.parse()?),
                "--add-folder" => options.add_folder = Some(PathBuf::from(value)),
                "--search" => options.search = Some(value),
                "--key" => options.keys = value.split(' ').map(str::to_lowercase).collect(),
                "--panel" => {
                    options.panel = Some(match value.as_str() {
                        "toc" => crate::Panel::Contents,
                        "search" => crate::Panel::Search,
                        "quick" => crate::Panel::Quick,
                        "goto" => crate::Panel::GoTo,
                        _ => bail!("unknown panel `{value}`"),
                    })
                }
                "--zoom" => options.zoom = Some(value.parse()?),
                "--mode" => {
                    options.mode = Some(match value.as_str() {
                        "paged" => ReadingMode::Paged,
                        "scroll" => ReadingMode::Scroll,
                        _ => bail!("unknown mode `{value}`"),
                    })
                }
                "--direction" => {
                    options.direction = Some(match value.as_str() {
                        "ltr" => Direction::Ltr,
                        "rtl" => Direction::Rtl,
                        _ => bail!("unknown direction `{value}`"),
                    })
                }
                "--turn" => {
                    let (kind, amount) = value
                        .split_once(':')
                        .ok_or_else(|| anyhow!("--turn takes curl:<fold> or slide:<p>"))?;
                    let kind = match kind {
                        "curl" => PageTransition::Curl,
                        "slide" => PageTransition::Slide,
                        _ => bail!("unknown transition `{kind}`"),
                    };
                    options.turn = Some((kind, amount.parse()?));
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
        if let Some(mode) = options.mode {
            s.default_mode_documents = mode;
            s.default_mode_images = match mode {
                ReadingMode::Paged => e_reader_core::settings::ImageModeSetting::Paged,
                ReadingMode::Scroll => e_reader_core::settings::ImageModeSetting::Scroll,
            };
        }
        if let Some(direction) = options.direction {
            s.reading_direction = direction;
        }
        if let Some((transition, _)) = options.turn {
            s.page_transition = transition;
        }
    });
    if let Some(screen) = options.screen {
        window.global::<AppUi>().set_screen(screen);
    }
    if options.seed_demo {
        app.submit_job(Box::new(SeedDemo {
            dir: app.data_dir().join("demo"),
        }));
    }
    if let Some(folder) = &options.add_folder {
        app.add_folder(folder.clone());
    }
    if options.tick_test {
        tick_test(app);
    } else if let Some(seconds) = options.scroll_test {
        scroll_test(app, Duration::from_secs_f64(seconds));
    } else if let Some(path) = &options.snapshot {
        let setup = ReaderSetup {
            page: options.page,
            zoom: options.zoom,
            turn: options.turn.map(|t| t.1),
            overlay: options.overlay,
            panel: options.panel,
            search: options.search.clone(),
            keys: options.keys.clone(),
        };
        let timeout = if options.seed_demo {
            SEED_TIMEOUT
        } else {
            SNAPSHOT_TIMEOUT
        };
        snapshot_when_ready(app, path.clone(), setup, timeout);
    }
    Ok(())
}

/// Reader state to reach before the snapshot, once the document is open.
#[derive(Clone)]
struct ReaderSetup {
    page: Option<usize>,
    zoom: Option<f64>,
    turn: Option<f64>,
    overlay: bool,
    panel: Option<crate::Panel>,
    search: Option<String>,
    keys: VecDeque<String>,
}

/// Applies `setup` once the reader shows the document; returns whether done.
fn apply_setup(app: &Rc<App>, setup: &ReaderSetup) -> bool {
    let mut reader = app.reader().borrow_mut();
    if !reader.is_open() {
        return true;
    }
    let Some(view) = reader.view_for_checks() else {
        return false;
    };
    if let Some(page) = setup.page {
        view.goto(page.saturating_sub(1));
    }
    if let Some(zoom) = setup.zoom {
        view.set_zoom(zoom);
    }
    if let Some(progress) = setup.turn {
        view.preview_turn(TurnDir::Forward, progress);
    }
    if setup.overlay {
        reader.toggle_overlay();
    }
    drop(reader);
    app.after_reader_input(crate::reader::Reaction::default());
    if let Some(panel) = setup.panel {
        app.open_panel(panel);
    }
    if let Some(query) = &setup.search {
        app.open_panel(crate::Panel::Search);
        app.run_search(query.clone());
    }
    true
}

/// Writes the demonstration documents on the document thread, which owns
/// the PDF engine.
struct SeedDemo {
    dir: PathBuf,
}

/// The books written by [`SeedDemo`].
pub struct SeededDemo(pub Vec<PathBuf>);

impl Job for SeedDemo {
    fn run(&mut self, state: &mut DocState, _: Instant, emit: &dyn Fn(WorkerEvent)) -> Progress {
        let names = [
            "Demo document.pdf",
            "Demo comic.cbz",
            "Demo webtoon",
            "Demo book.epub",
        ];
        let books = if self.dir.join(names[3]).is_file() {
            Ok(names.map(|n| self.dir.join(n)).to_vec())
        } else {
            state
                .ctx
                .pdf_engine()
                .and_then(|engine| testkit::write_demo(engine, &self.dir))
        };
        match books {
            Ok(books) => emit(WorkerEvent::JobDone {
                epoch: state.epoch,
                result: Box::new(SeededDemo(books)),
            }),
            Err(err) => eprintln!("cannot write the demonstration documents: {err}"),
        }
        Progress::Done
    }
}

/// Adds the seeded books to the library.
pub fn job_done(app: &Rc<App>, result: Box<dyn std::any::Any + Send>) {
    if let Ok(seeded) = result.downcast::<SeededDemo>() {
        for book in seeded.0 {
            app.add_path(book);
        }
    }
}

/// Counts frame callbacks for 2 s of animation, then for 2 s of rest.
/// Starts one second after launch, once the window is fully shown.
fn tick_test(app: &Rc<App>) {
    let weak = Rc::downgrade(app);
    slint::Timer::single_shot(Duration::from_secs(1), move || {
        if let Some(app) = weak.upgrade() {
            measure_ticks(&app);
        }
    });
}

fn measure_ticks(app: &Rc<App>) {
    let frames = Rc::new(Cell::new(0u32));
    let longest = Rc::new(Cell::new(Duration::ZERO));
    let start = Instant::now();
    let counter = frames.clone();
    let gap = longest.clone();
    let mut last = start;
    app.animate(move |now| {
        if counter.get() > 0 {
            gap.set(gap.get().max(now - last));
        }
        counter.set(counter.get() + 1);
        last = now;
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
            "tick-test: {:.1} frames/s while animating (longest gap {} ms), {} frames in 2 s at rest",
            busy.get() as f32 / 2.0,
            longest.get().as_millis(),
            frames.get()
        );
        let _ = slint::quit_event_loop();
    });
}

/// Scrolls continuously (scroll mode) or turns a page every 400 ms (paged
/// mode), then prints the frame intervals seen by the interface thread.
fn scroll_test(app: &Rc<App>, duration: Duration) {
    let weak = Rc::downgrade(app);
    let mut started: Option<Instant> = None;
    let mut last = Instant::now();
    let mut last_turn = Instant::now();
    let mut intervals: Vec<f64> = Vec::new();
    app.animate(move |now| {
        let Some(app) = weak.upgrade() else { return false };
        let mut reader = app.reader().borrow_mut();
        let ready = reader.view_for_checks().is_some();
        if !ready {
            return true;
        }
        let start = *started.get_or_insert(now);
        intervals.push(now.duration_since(last).as_secs_f64() * 1000.0);
        last = now;
        let scroll = reader.view_for_checks().is_some_and(|v| v.config().mode == ReadingMode::Scroll);
        let reaction = if scroll {
            reader.wheel(-40.0, false, 100.0, 100.0)
        } else if now.duration_since(last_turn) > Duration::from_millis(400) {
            last_turn = now;
            reader.key(e_reader_core::view::NavKey::PageDown)
        } else {
            crate::reader::Reaction::default()
        };
        drop(reader);
        app.after_reader_input(reaction);
        if now.duration_since(start) < duration {
            return true;
        }
        intervals.remove(0);
        intervals.sort_by(f64::total_cmp);
        let n = intervals.len().max(1);
        let late = intervals.iter().filter(|&&ms| ms > 25.0).count();
        println!(
            "scroll-test: {n} frames, median {:.1} ms, p99 {:.1} ms, max {:.1} ms, {late} frames over 25 ms",
            intervals[n / 2],
            intervals[(n * 99 / 100).min(n - 1)],
            intervals[n - 1]
        );
        let _ = slint::quit_event_loop();
        false
    });
}

fn snapshot_when_ready(app: &Rc<App>, path: PathBuf, setup: ReaderSetup, timeout: Duration) {
    let start = Instant::now();
    let mut pending_keys = setup.keys.clone();
    let mut pending_setup = Some(setup);
    let mut settled_polls = 0;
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
            if let Some(setup) = &pending_setup {
                if apply_setup(&app, setup) {
                    pending_setup = None;
                } else if start.elapsed() < timeout {
                    return;
                }
            }
            let elapsed = start.elapsed();
            if elapsed >= min_wait
                && app.is_settled()
                && let Some(key) = pending_keys.pop_front()
            {
                press_key(&app, &key);
                settled_polls = 0;
                return;
            }
            // Events may still be on their way: wait for two quiet polls in a row.
            settled_polls = if app.is_settled() {
                settled_polls + 1
            } else {
                0
            };
            if elapsed < min_wait || (settled_polls < 2 && elapsed < timeout) {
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

/// Sends a key press to the window, as the keyboard would.
fn press_key(app: &App, spec: &str) {
    use slint::platform::{Key, WindowEvent};
    let Some(window) = app.window() else { return };
    let window = window.window();
    let (ctrl, key) = match spec.strip_prefix("ctrl+") {
        Some(key) => (true, key),
        None => (false, spec),
    };
    let text: slint::SharedString = match key {
        "escape" => Key::Escape.into(),
        "return" => Key::Return.into(),
        "left" => Key::LeftArrow.into(),
        "right" => Key::RightArrow.into(),
        other => other.into(),
    };
    if ctrl {
        window.dispatch_event(WindowEvent::KeyPressed {
            text: Key::Control.into(),
        });
    }
    window.dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
    window.dispatch_event(WindowEvent::KeyReleased { text });
    if ctrl {
        window.dispatch_event(WindowEvent::KeyReleased {
            text: Key::Control.into(),
        });
    }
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
