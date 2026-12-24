//! Controller of the reader: links Slint input, the reader view of the core,
//! the document thread and the tile cache.

mod reflow;
mod ui;

pub use ui::nav_key;

use crate::models::sync;
use crate::{
    FailedPageData, HighlightData, PageRectData, PointerPhase, ReaderStatus, ReaderUi, TileData,
    TurnKind,
};
use e_reader_core::cache::{LruCache, budgets};
use e_reader_core::document::LayoutParams;
use e_reader_core::document::{DocInfo, ErrorCode};
use e_reader_core::geometry::{PageSize, RectF, RectNorm};
use e_reader_core::library::Book;
use e_reader_core::settings::{Direction, Fit, ReadingMode, Settings};
use e_reader_core::view::tiles::TileKey;
use e_reader_core::view::{Anchor, NavKey, ReaderView, ReflowMap, Signal};
use e_reader_core::worker::Worker;
use slint::{Image, VecModel};
use std::collections::HashMap;
use std::collections::VecDeque;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Instant;
pub(crate) use ui::view_config;
use ui::{default_mode, page_data, set_turn, tile_data, ui_error};

/// New tiles shown per frame, to spread the cost of texture uploads.
const TILES_PER_FRAME: usize = 2;
/// Slint reports one wheel notch as this many logical pixels.
const SLINT_NOTCH: f32 = 60.0;

/// What the reader needs to know about the theme.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PageTone {
    Light,
    Sepia,
    Dark,
}

/// What the library remembers of a book for the reader.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct BookState {
    pub position: Option<Anchor>,
    pub mode: Option<ReadingMode>,
    pub direction: Option<Direction>,
    pub fit: Option<Fit>,
}

impl BookState {
    pub fn of(book: &Book) -> BookState {
        BookState {
            position: book.position,
            mode: book.mode,
            direction: book.direction,
            fit: book.fit,
        }
    }

    /// The settings with the choices made for this book.
    fn apply(&self, settings: &Settings) -> Settings {
        let mut settings = settings.clone();
        if let Some(direction) = self.direction {
            settings.reading_direction = direction;
        }
        if let Some(fit) = self.fit {
            settings.paged_fit = fit;
        }
        settings
    }
}

struct Session {
    path: PathBuf,
    book: BookState,
    /// Reflowable documents: the layout asked for, and where its pages start.
    layout: Option<LayoutParams>,
    reflow: Option<ReflowMap>,
    /// The exact position (chapter and character) last asked for, and the
    /// place in the view it became. Until the reader moves, a new layout
    /// starts from it: page starts alone would slip back at every rotation.
    placed: Option<(Anchor, Anchor)>,
    epoch: u64,
    info: Option<DocInfo>,
    view: Option<ReaderView>,
    /// The mode was guessed from the page sizes and may be revised once.
    mode_guessed: bool,
    arrived: VecDeque<(TileKey, Image)>,
    requested: (Vec<TileKey>, Vec<TileKey>),
    /// Pages that cannot be drawn at a size, as (page, width, height).
    failed: HashMap<(u32, u32, u32), ErrorCode>,
}

pub struct Reader {
    ui: slint::Weak<crate::AppWindow>,
    session: Option<Session>,
    tiles: LruCache<TileKey, Image>,
    /// Size of the reading area in logical pixels, and the scale factor.
    area: (f32, f32),
    scale: f32,
    overlay: bool,
    models: Models,
    /// Search matches by page, and the hit opened last (page, fraction).
    highlights: HashMap<usize, Vec<RectNorm>>,
    current_hit: Option<(usize, f32)>,
}

struct Models {
    pages: Rc<VecModel<PageRectData>>,
    tiles: Rc<VecModel<TileData>>,
    old_tiles: Rc<VecModel<TileData>>,
    under_pages: Rc<VecModel<PageRectData>>,
    under_tiles: Rc<VecModel<TileData>>,
    highlights: Rc<VecModel<HighlightData>>,
    failed: Rc<VecModel<FailedPageData>>,
}

/// What the application must do after an input.
#[derive(Debug, Default)]
pub struct Reaction {
    pub notice: Option<crate::Notice>,
    pub animate: bool,
}

impl Reader {
    pub fn new(window: &crate::AppWindow) -> Reader {
        use slint::ComponentHandle;
        let models = Models {
            pages: Rc::new(VecModel::default()),
            tiles: Rc::new(VecModel::default()),
            old_tiles: Rc::new(VecModel::default()),
            under_pages: Rc::new(VecModel::default()),
            under_tiles: Rc::new(VecModel::default()),
            highlights: Rc::new(VecModel::default()),
            failed: Rc::new(VecModel::default()),
        };
        let ui = window.global::<ReaderUi>();
        ui.set_pages(models.pages.clone().into());
        ui.set_tiles(models.tiles.clone().into());
        ui.set_old_tiles(models.old_tiles.clone().into());
        ui.set_under_pages(models.under_pages.clone().into());
        ui.set_under_tiles(models.under_tiles.clone().into());
        ui.set_highlights(models.highlights.clone().into());
        ui.set_failed_pages(models.failed.clone().into());
        Reader {
            ui: window.as_weak(),
            session: None,
            tiles: LruCache::new(budgets::TILES),
            area: (0.0, 0.0),
            scale: window.window().scale_factor(),
            overlay: false,
            models,
            highlights: HashMap::new(),
            current_hit: None,
        }
    }

    fn with_ui(&self, f: impl FnOnce(ReaderUi<'_>)) {
        use slint::ComponentHandle;
        if let Some(window) = self.ui.upgrade() {
            f(window.global::<ReaderUi>());
        }
    }

    #[cfg(feature = "devtools")]
    pub fn is_open(&self) -> bool {
        self.session.is_some()
    }

    pub fn open(&mut self, worker: &Worker, path: PathBuf, book: BookState) {
        self.close(worker);
        let epoch = worker.open(path.clone(), None);
        let title = path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        self.session = Some(Session {
            path,
            book,
            layout: None,
            reflow: None,
            placed: None,
            epoch,
            info: None,
            view: None,
            mode_guessed: false,
            arrived: VecDeque::new(),
            requested: (Vec::new(), Vec::new()),
            failed: HashMap::new(),
        });
        self.overlay = false;
        self.with_ui(|ui| {
            ui.set_status(ReaderStatus::Loading);
            ui.set_open_progress(0.0);
            ui.set_layout_progress(0.0);
            ui.set_title(title.into());
            ui.set_page(0);
            ui.set_page_count(0);
            ui.set_overlay(false);
        });
        self.clear_models();
    }

    /// Closes the document and empties the caches.
    pub fn close(&mut self, worker: &Worker) {
        if self.session.take().is_some() {
            worker.close();
        }
        self.tiles.clear();
        self.highlights.clear();
        self.current_hit = None;
        self.clear_models();
    }

    fn clear_models(&self) {
        self.models.pages.set_vec(Vec::new());
        self.models.tiles.set_vec(Vec::new());
        self.models.old_tiles.set_vec(Vec::new());
        self.models.under_pages.set_vec(Vec::new());
        self.models.under_tiles.set_vec(Vec::new());
        self.models.highlights.set_vec(Vec::new());
        self.models.failed.set_vec(Vec::new());
        self.with_ui(|ui| ui.set_turn(TurnKind::None));
    }

    fn viewport(&self) -> (u32, u32) {
        let s = f64::from(self.scale);
        (
            (f64::from(self.area.0) * s).round().max(1.0) as u32,
            (f64::from(self.area.1) * s).round().max(1.0) as u32,
        )
    }

    /// Opens the same document again with a password; it is never stored.
    pub fn reopen_with_password(&mut self, worker: &Worker, password: String) {
        let Some(session) = self.session.as_mut() else {
            return;
        };
        session.epoch = worker.open(session.path.clone(), Some(password));
        session.view = None;
        session.info = None;
        session.arrived.clear();
        self.with_ui(|ui| {
            ui.set_status(ReaderStatus::Loading);
            ui.set_open_progress(0.0);
            ui.set_layout_progress(0.0);
        });
    }

    pub fn epoch(&self) -> Option<u64> {
        self.session.as_ref().map(|s| s.epoch)
    }

    /// Pages on screen, for the highlights to find.
    pub fn visible_pages(&self) -> Vec<usize> {
        self.view().map_or_else(Vec::new, |view| {
            view.display(Instant::now())
                .main
                .iter()
                .map(|p| p.placed.page)
                .collect()
        })
    }

    pub fn set_highlights(&mut self, epoch: u64, page: usize, rects: Vec<RectNorm>) {
        if self.epoch() == Some(epoch) {
            self.highlights.insert(page, rects);
            self.refresh(Instant::now());
        }
    }

    pub fn clear_highlights(&mut self) {
        self.highlights.clear();
        self.current_hit = None;
        self.refresh(Instant::now());
    }

    pub fn has_highlights(&self, page: usize) -> bool {
        self.highlights.contains_key(&page)
    }

    /// Jumps to `anchor` and marks the match there as the current one.
    pub fn go_to(&mut self, anchor: Anchor, hit: bool) {
        let wanted = anchor;
        let anchor = self.to_fixed(anchor);
        if hit && let Anchor::Fixed { page, frac } = anchor {
            self.current_hit = Some((page as usize, frac));
        }
        if let Some(view) = self.view_mut() {
            match anchor {
                _ if hit => view.show_line(anchor),
                Anchor::Fixed { page, .. } if view.config().mode == ReadingMode::Paged => {
                    view.goto(page as usize)
                }
                _ => view.restore(anchor),
            }
        }
        self.remember_place(wanted);
        self.refresh(Instant::now());
    }

    /// The choices made for the open book.
    pub fn book(&self) -> Option<&BookState> {
        self.session.as_ref().map(|s| &s.book)
    }

    /// Takes the choices and the position of a book whose identity became
    /// known after its opening. A reader who already moved stays there.
    pub fn adopt(&mut self, book: BookState, settings: &Settings, tone: PageTone) {
        let Some(session) = self.session.as_mut() else {
            return;
        };
        if session.book == book {
            return;
        }
        let position = book.position;
        session.book = book;
        let (Some(view), Some(info)) = (session.view.as_mut(), session.info.as_ref()) else {
            // Still opening: the book is applied then.
            return;
        };
        let start = Anchor::Fixed { page: 0, frac: 0.0 };
        let moved = view.anchor() != start;
        if !info.caps.reflowable {
            let mode = session.book.mode.unwrap_or(view.config().mode);
            session.mode_guessed &= session.book.mode.is_none();
            let settings = session.book.apply(settings);
            view.set_config(view_config(info, mode, &settings, tone));
        }
        if let Some(position) = position
            && !moved
        {
            let place = self.to_fixed(position);
            if let Some(view) = self.view_mut() {
                view.restore(place);
            }
            self.remember_place(position);
        }
        self.refresh(Instant::now());
    }

    /// Reading direction and fit chosen for this book in the quick settings.
    pub fn set_book_layout(
        &mut self,
        direction: Option<Direction>,
        fit: Option<Fit>,
        settings: &Settings,
        tone: PageTone,
    ) {
        if let Some(session) = self.session.as_mut() {
            if direction.is_some() {
                session.book.direction = direction;
            }
            if fit.is_some() {
                session.book.fit = fit;
            }
        }
        self.apply_settings(settings, tone);
    }

    pub fn book_layout(&self) -> (Option<Direction>, Option<Fit>) {
        self.session
            .as_ref()
            .map_or((None, None), |s| (s.book.direction, s.book.fit))
    }

    pub fn opened(
        &mut self,
        epoch: u64,
        info: DocInfo,
        sizes: Vec<PageSize>,
        settings: &Settings,
        tone: PageTone,
    ) {
        let viewport = self.viewport();
        let scale = f64::from(self.scale);
        let Some(session) = self.session.as_mut().filter(|s| s.epoch == epoch) else {
            return;
        };
        let settings = session.book.apply(settings);
        let reflowable = info.caps.reflowable;
        if !reflowable {
            let (mode, guessed) = match session.book.mode {
                Some(mode) => (mode, false),
                None => default_mode(&info, &sizes, &settings),
            };
            let cfg = view_config(&info, mode, &settings, tone);
            let mut view = ReaderView::new(cfg, sizes, viewport, scale, epoch);
            if let Some(anchor) = session.book.position {
                view.restore(anchor);
            }
            session.view = Some(view);
            session.mode_guessed = guessed;
        }
        let title = info.title.clone().unwrap_or_else(|| {
            session
                .path
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default()
        });
        session.info = Some(info);
        self.with_ui(|ui| {
            // A reflowable document has no page before its layout: until
            // then there is nothing to show, and no position to save.
            if !reflowable {
                ui.set_status(ReaderStatus::Ready);
            }
            ui.set_title(title.into());
            ui.set_dimmer(settings.dimmer);
        });
        self.refresh(Instant::now());
    }

    /// Reading position, progress (0 to 1) and page count of the open document.
    pub fn position(&self) -> Option<(Anchor, f32, u32)> {
        let view = self.view()?;
        if let Some(anchor) = self.reflow_position() {
            let progress = self.reflow_progress(anchor).unwrap_or(0.0);
            return Some((anchor, progress, view.page_count() as u32));
        }
        let anchor = view.anchor();
        let count = view.page_count();
        let progress = match anchor {
            Anchor::Fixed { page, frac } if count > 1 => {
                ((page as f32 + frac) / (count - 1) as f32).clamp(0.0, 1.0)
            }
            _ => 1.0,
        };
        Some((anchor, progress, count as u32))
    }

    pub fn mode(&self) -> Option<ReadingMode> {
        self.view().map(|v| v.config().mode)
    }

    pub fn open_progress(&mut self, epoch: u64, done: f32) {
        if self.epoch() == Some(epoch) {
            self.with_ui(|ui| ui.set_open_progress(done));
        }
    }

    pub fn open_failed(&mut self, epoch: u64, error: ErrorCode) {
        if self.session.as_ref().is_none_or(|s| s.epoch != epoch) {
            return;
        }
        self.with_ui(|ui| {
            ui.set_status(ReaderStatus::Failed);
            ui.set_error(ui_error(error));
        });
    }

    pub fn sizes_changed(
        &mut self,
        epoch: u64,
        sizes: &[(usize, PageSize)],
        settings: &Settings,
        tone: PageTone,
    ) {
        let Some(session) = self.session.as_mut().filter(|s| s.epoch == epoch) else {
            return;
        };
        let Some(view) = session.view.as_mut() else {
            return;
        };
        view.update_sizes(sizes);
        // The automatic mode of image books is decided on measured pages.
        if session.mode_guessed {
            session.mode_guessed = false;
            if let Some(info) = &session.info {
                let all: Vec<PageSize> =
                    (0..view.page_count()).map(|i| view.page_size(i)).collect();
                let settings = session.book.apply(settings);
                let (mode, _) = default_mode(info, &all, &settings);
                view.set_config(view_config(info, mode, &settings, tone));
            }
        }
        self.refresh(Instant::now());
    }

    pub fn tile_ready(&mut self, key: TileKey, image: Image) -> bool {
        match self.session.as_mut() {
            Some(session) if session.epoch == key.epoch => {
                session.arrived.push_back((key, image));
                true
            }
            _ => false,
        }
    }

    /// Settings changed: new layout, transition or filter.
    pub fn apply_settings(&mut self, settings: &Settings, tone: PageTone) {
        let Some(session) = self.session.as_mut() else {
            return;
        };
        let (Some(view), Some(info)) = (session.view.as_mut(), session.info.as_ref()) else {
            return;
        };
        let mode = view.config().mode;
        let settings = session.book.apply(settings);
        view.set_config(view_config(info, mode, &settings, tone));
        self.with_ui(|ui| ui.set_dimmer(settings.dimmer));
        self.refresh(Instant::now());
    }

    /// Switches between pages and scrolling; returns the new mode.
    pub fn toggle_mode(&mut self, settings: &Settings, tone: PageTone) -> Option<ReadingMode> {
        let session = self.session.as_mut()?;
        let info = session.info.as_ref()?;
        // The view of a reflowable document may still be the one of the
        // previous mode: its new layout is asked for by the application.
        let view = session.view.as_mut().filter(|_| !info.caps.reflowable);
        let current = match &view {
            Some(view) => view.config().mode,
            None if info.caps.reflowable => {
                session.book.mode.unwrap_or(settings.default_mode_documents)
            }
            None => return None,
        };
        let mode = match current {
            ReadingMode::Paged => ReadingMode::Scroll,
            ReadingMode::Scroll => ReadingMode::Paged,
        };
        session.mode_guessed = false;
        session.book.mode = Some(mode);
        if let Some(view) = view {
            let settings = session.book.apply(settings);
            view.set_config(view_config(info, mode, &settings, tone));
        }
        self.refresh(Instant::now());
        Some(mode)
    }

    pub fn resized(&mut self, width: f32, height: f32, scale: f32) {
        self.area = (width, height);
        self.scale = scale;
        let viewport = self.viewport();
        if let Some(view) = self.view_mut() {
            view.resize(viewport, f64::from(scale));
        }
        self.refresh(Instant::now());
    }

    /// Drops every cached tile that is not on screen (low memory).
    pub fn trim_caches(&mut self) {
        let Some(view) = self.view() else {
            self.tiles.clear();
            return;
        };
        let display = view.display(Instant::now());
        let visible: std::collections::HashSet<TileKey> = display
            .main
            .iter()
            .chain(&display.under)
            .flat_map(|p| p.tiles.iter().map(|t| t.0))
            .collect();
        self.tiles.retain(|key, _| visible.contains(key));
    }

    /// Whether the visible pages are fully drawn and nothing moves.
    #[cfg(feature = "devtools")]
    pub fn is_settled(&mut self) -> bool {
        let Some(session) = self.session.as_ref() else {
            return true;
        };
        let Some(view) = session.view.as_ref() else {
            return false;
        };
        if !session.arrived.is_empty() || view.is_animating() {
            return false;
        }
        let display = view.display(Instant::now());
        display
            .main
            .iter()
            .chain(&display.under)
            .flat_map(|p| &p.tiles)
            .all(|(k, _)| self.tiles.contains(k) || session.failed.contains_key(&page_key(k)))
    }

    /// Applies the command-line checks of the reader (devtools).
    #[cfg(feature = "devtools")]
    pub fn view_for_checks(&mut self) -> Option<&mut ReaderView> {
        self.view_mut()
    }

    fn view_mut(&mut self) -> Option<&mut ReaderView> {
        self.session.as_mut().and_then(|s| s.view.as_mut())
    }

    pub fn view(&self) -> Option<&ReaderView> {
        self.session.as_ref().and_then(|s| s.view.as_ref())
    }

    fn react(&mut self, signals: impl IntoIterator<Item = Signal>) -> Reaction {
        let mut reaction = Reaction::default();
        for signal in signals {
            match signal {
                Signal::ToggleOverlay => self.toggle_overlay(),
                Signal::StartReached => reaction.notice = Some(crate::Notice::FirstPage),
                Signal::EndReached => reaction.notice = Some(crate::Notice::LastPage),
            }
        }
        reaction.animate = self.needs_frames();
        self.refresh(Instant::now());
        reaction
    }

    pub fn toggle_overlay(&mut self) {
        self.overlay = !self.overlay;
        let overlay = self.overlay;
        self.with_ui(|ui| ui.set_overlay(overlay));
    }

    /// Hides the overlay; returns whether it was shown.
    pub fn hide_overlay(&mut self) -> bool {
        let shown = self.overlay;
        if shown {
            self.toggle_overlay();
        }
        shown
    }

    pub fn pointer(&mut self, phase: PointerPhase, x: f32, y: f32) -> Reaction {
        let now = Instant::now();
        let (x, y) = (f64::from(x * self.scale), f64::from(y * self.scale));
        let signals = match self.view_mut() {
            // Opening, or failed: the menu has the way back.
            None if phase == PointerPhase::Up => vec![Signal::ToggleOverlay],
            None => Vec::new(),
            Some(view) => match phase {
                PointerPhase::Down => {
                    view.pointer_down(now, x, y);
                    Vec::new()
                }
                PointerPhase::Move => view.pointer_moved(now, x, y),
                PointerPhase::Up => view.pointer_up(now, x, y),
                PointerPhase::SecondFinger => {
                    view.second_finger(now);
                    Vec::new()
                }
                PointerPhase::Cancel => {
                    view.pointer_cancel(now);
                    Vec::new()
                }
            },
        };
        self.react(signals)
    }

    pub fn wheel(&mut self, dy: f32, ctrl: bool, x: f32, y: f32) -> Reaction {
        // Whole multiples of a Slint notch come from a mouse wheel: give each
        // notch its intended length. Other values are touchpad pixels.
        let notches = dy / SLINT_NOTCH;
        let delta = if dy != 0.0 && notches.fract() == 0.0 {
            f64::from(notches) * e_reader_core::view::control::WHEEL_NOTCH
        } else {
            f64::from(dy)
        };
        let at = (f64::from(x * self.scale), f64::from(y * self.scale));
        let signal = self
            .view_mut()
            .and_then(|view| view.wheel(Instant::now(), -delta, ctrl, at));
        self.react(signal)
    }

    pub fn pinch(&mut self, phase: PointerPhase, scale: f32, x: f32, y: f32) -> Reaction {
        let center = (f64::from(x * self.scale), f64::from(y * self.scale));
        if let Some(view) = self.view_mut() {
            match phase {
                PointerPhase::Down => view.pinch_start(Instant::now(), center),
                PointerPhase::Move => view.pinch_update(f64::from(scale), center),
                PointerPhase::Up => view.pinch_end(),
                PointerPhase::Cancel | PointerPhase::SecondFinger => {
                    view.pinch_end();
                    view.pointer_cancel(Instant::now());
                }
            }
        }
        self.react(None)
    }

    pub fn key(&mut self, key: NavKey) -> Reaction {
        let signal = self
            .view_mut()
            .and_then(|view| view.key(Instant::now(), key));
        self.react(signal)
    }

    pub fn seek(&mut self, page: usize) {
        if let Some(view) = self.view_mut() {
            view.goto(page);
        }
        self.refresh(Instant::now());
    }

    /// Resolves delayed gestures; returns the next deadline.
    pub fn poll(&mut self) -> (Reaction, Option<Instant>) {
        let signals = self
            .view_mut()
            .map(|view| view.poll(Instant::now()))
            .unwrap_or_default();
        let reaction = self.react(signals);
        (reaction, self.deadline())
    }

    pub fn deadline(&self) -> Option<Instant> {
        self.view().and_then(ReaderView::deadline)
    }

    pub fn needs_frames(&self) -> bool {
        self.session.as_ref().is_some_and(|s| {
            !s.arrived.is_empty() || s.view.as_ref().is_some_and(ReaderView::is_animating)
        })
    }

    /// One animation frame; returns whether more frames are needed.
    pub fn frame(&mut self, now: Instant) -> bool {
        let Some(session) = self.session.as_mut() else {
            return false;
        };
        if let Some(view) = session.view.as_mut() {
            view.frame(now);
        }
        for _ in 0..TILES_PER_FRAME {
            let Some((key, image)) = session.arrived.pop_front() else {
                break;
            };
            self.tiles.insert(key, image, key.bytes());
        }
        self.refresh(now);
        self.needs_frames()
    }

    /// Asks the document thread for the tiles that are still missing.
    pub fn request_tiles(&mut self, worker: &Worker) {
        let Some(session) = self.session.as_mut() else {
            return;
        };
        let Some(view) = session.view.as_ref() else {
            return;
        };
        let wanted = view.wanted_tiles(Instant::now());
        // What is on screen always fits, even strongly zoomed: evicting a
        // visible tile would render it again without end.
        let shown = wanted.shown_bytes;
        self.tiles.set_budget(budgets::TILES.max(shown + shown / 8));
        let missing = |keys: Vec<TileKey>| -> Vec<TileKey> {
            keys.into_iter()
                .filter(|k| {
                    !self.tiles.contains(k)
                        && !session.failed.contains_key(&page_key(k))
                        && !session.arrived.iter().any(|(a, _)| a == k)
                })
                .collect()
        };
        let wanted = (missing(wanted.visible), missing(wanted.preload));
        if wanted != session.requested {
            worker.set_tiles(wanted.0.clone(), wanted.1.clone());
            session.requested = wanted;
        }
        worker.set_current_page(view.current_page());
    }

    /// A page that cannot be drawn: an error takes its place, and its tiles
    /// are not asked for again at this size.
    pub fn tile_failed(&mut self, key: TileKey, error: ErrorCode) {
        if let Some(session) = self.session.as_mut().filter(|s| s.epoch == key.epoch) {
            session.failed.insert(page_key(&key), error);
            self.refresh(Instant::now());
        }
    }

    fn refresh(&mut self, now: Instant) {
        let percent = self
            .reflow_position()
            .and_then(|anchor| self.reflow_progress(anchor))
            .map_or(-1, |p| (p * 100.0).round() as i32);
        self.with_ui(|ui| ui.set_percent(percent));
        let Some(session) = self.session.as_mut() else {
            return;
        };
        let Some(view) = session.view.as_mut() else {
            return;
        };
        let display = view.display(now);
        let all_ready = display
            .main
            .iter()
            .flat_map(|p| &p.tiles)
            .all(|(k, _)| self.tiles.contains(k) || session.failed.contains_key(&page_key(k)));
        if all_ready && !display.old.is_empty() {
            view.drop_old_tiles();
        }
        let page = view.current_page() as i32 + 1;
        let count = view.page_count() as i32;
        let scroll = view.config().mode == ReadingMode::Scroll;
        let scale = self.scale;
        let tiles = &mut self.tiles;
        let mut place = |list: &[(TileKey, RectF)]| -> Vec<TileData> {
            list.iter()
                .filter_map(|(key, rect)| {
                    tiles
                        .get(key)
                        .map(|image| tile_data(rect, image.clone(), scale))
                })
                .collect()
        };
        let main_tiles: Vec<TileData> = display.main.iter().flat_map(|p| place(&p.tiles)).collect();
        let under_tiles: Vec<TileData> =
            display.under.iter().flat_map(|p| place(&p.tiles)).collect();
        let old_tiles: Vec<TileData> = if all_ready {
            Vec::new()
        } else {
            place(&display.old)
        };
        let pages: Vec<PageRectData> = display
            .main
            .iter()
            .map(|p| page_data(&p.placed.rect, scale))
            .collect();
        let under_pages: Vec<PageRectData> = display
            .under
            .iter()
            .map(|p| page_data(&p.placed.rect, scale))
            .collect();
        let failed: Vec<FailedPageData> = display
            .main
            .iter()
            .filter_map(|p| {
                let key = (p.placed.page as u32, p.placed.px.0, p.placed.px.1);
                let rect = page_data(&p.placed.rect, scale);
                Some(FailedPageData {
                    x: rect.x,
                    y: rect.y,
                    width: rect.width,
                    height: rect.height,
                    error: ui_error(*session.failed.get(&key)?),
                })
            })
            .collect();
        sync(&self.models.failed, failed);
        sync(&self.models.pages, pages);
        sync(&self.models.tiles, main_tiles);
        sync(&self.models.old_tiles, old_tiles);
        sync(&self.models.under_pages, under_pages);
        sync(&self.models.under_tiles, under_tiles);
        let marks = highlight_rows(&display, &self.highlights, self.current_hit, scale);
        sync(&self.models.highlights, marks);
        self.with_ui(|ui| {
            ui.set_page(page);
            ui.set_page_count(count);
            ui.set_scroll_mode(scroll);
            set_turn(&ui, &display, scale);
        });
    }
}

/// A page drawn at a given size.
fn page_key(key: &TileKey) -> (u32, u32, u32) {
    (key.page, key.width, key.height)
}

/// Highlights of the pages on screen, in logical pixels of the reading area.
fn highlight_rows(
    display: &e_reader_core::view::Display,
    highlights: &HashMap<usize, Vec<RectNorm>>,
    current: Option<(usize, f32)>,
    scale: f32,
) -> Vec<HighlightData> {
    let mut rows = Vec::new();
    for page in &display.main {
        let Some(rects) = highlights.get(&page.placed.page) else {
            continue;
        };
        let r = page.placed.rect;
        // The current match is the one nearest to the opened hit.
        let nearest = current
            .filter(|c| c.0 == page.placed.page)
            .and_then(|(_, frac)| {
                rects
                    .iter()
                    .enumerate()
                    .min_by(|a, b| (a.1.y0 - frac).abs().total_cmp(&(b.1.y0 - frac).abs()))
                    .map(|(i, _)| i)
            });
        for (i, n) in rects.iter().enumerate() {
            let x = r.x + f64::from(n.x0) * r.width;
            let y = r.y + f64::from(n.y0) * r.height;
            let rect = RectF::new(
                x,
                y,
                f64::from(n.x1 - n.x0) * r.width,
                f64::from(n.y1 - n.y0) * r.height,
            );
            let data = page_data(&rect, scale);
            rows.push(HighlightData {
                x: data.x,
                y: data.y,
                width: data.width,
                height: data.height,
                current: nearest == Some(i),
            });
        }
    }
    rows
}
