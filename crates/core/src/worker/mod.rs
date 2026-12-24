//! The document thread: it owns the open document (and PDFium) and runs
//! every operation on documents, by priority.
//!
//! Priorities, highest first: control (open, close, relayout) in arrival
//! order; visible tiles; preload tiles; pagination; interactive jobs;
//! background jobs; scans of folders.
//! Tile lists are replaced as a whole, so a tile nobody needs any more is
//! never rendered. Long jobs run in slices of at most [`SLICE`] so that
//! visible tiles always come first. Every job runs under `catch_unwind`: a
//! broken file yields an error event, never a crash.

pub mod books;
pub mod reading;

use crate::document::{
    self, Bitmap, DocError, DocInfo, Document, ErrorCode, OpenContext, RenderRequest,
};
use crate::geometry::PageSize;
use crate::view::tiles::TileKey;
use std::collections::VecDeque;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// Longest uninterrupted run of a long job.
pub const SLICE: Duration = Duration::from_millis(30);
/// Pages measured per batch.
const MEASURE_BATCH: usize = 16;
/// Time given to the running task to finish when the application quits.
const QUIT_DELAY: Duration = Duration::from_secs(1);

/// Results sent back to the interface thread.
#[derive(Debug)]
pub enum WorkerEvent {
    Opened {
        epoch: u64,
        info: DocInfo,
        sizes: Vec<PageSize>,
    },
    /// Progress of a long opening (CBR extraction), from 0 to 1.
    OpenProgress {
        epoch: u64,
        done: f32,
    },
    /// Progress of the pagination of a reflowable document.
    LayoutProgress {
        epoch: u64,
        done: f32,
    },
    /// New pages of a reflowable document: their sizes and positions.
    LayoutReady {
        epoch: u64,
        sizes: Vec<PageSize>,
        map: crate::view::ReflowMap,
    },
    OpenFailed {
        epoch: u64,
        error: ErrorCode,
    },
    TileReady {
        key: TileKey,
        bitmap: Bitmap,
    },
    TileFailed {
        key: TileKey,
        error: ErrorCode,
    },
    PageSizesChanged {
        epoch: u64,
        sizes: Vec<(usize, PageSize)>,
    },
    OutlineReady {
        epoch: u64,
        items: Vec<crate::document::OutlineItem>,
    },
    /// Hits found since the previous report; `searched` sections out of `total`.
    SearchProgress {
        epoch: u64,
        id: u64,
        hits: Vec<crate::document::SearchHit>,
        searched: usize,
        total: usize,
        done: bool,
    },
    HighlightsReady {
        epoch: u64,
        page: usize,
        rects: Vec<crate::geometry::RectNorm>,
    },
    /// A file probed for the library.
    BookProbed {
        path: PathBuf,
        result: Result<crate::library::Probe, ErrorCode>,
    },
    /// A cover decoded for the library grid (`None` if it cannot be read).
    CoverReady {
        id: String,
        bitmap: Option<Bitmap>,
    },
    /// Result of a job submitted with [`Worker::submit`].
    JobDone {
        epoch: u64,
        result: Box<dyn std::any::Any + Send>,
    },
}

/// Receives the events; called on the document thread.
pub type EventSink = Box<dyn Fn(WorkerEvent) + Send + Sync>;

/// State of the document thread, lent to jobs.
pub struct DocState {
    pub ctx: OpenContext,
    pub doc: Option<Box<dyn Document>>,
    pub epoch: u64,
    /// Page the reader shows, refreshed before every job.
    pub current_page: usize,
}

/// Whether a job is finished or wants another slice.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Progress {
    Done,
    Again,
}

/// Work that runs on the document thread, possibly in several slices.
pub trait Job: Send {
    /// Runs until done or until `deadline`; `emit` sends events.
    fn run(
        &mut self,
        state: &mut DocState,
        deadline: Instant,
        emit: &dyn Fn(WorkerEvent),
    ) -> Progress;

    /// Tells the interface that the job panicked, if it waits for a result.
    fn failed(&self, _emit: &dyn Fn(WorkerEvent)) {}
}

/// Priority of a submitted job.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Priority {
    /// Something the user waits for in the reader.
    Interactive,
    /// Covers, and the book being opened.
    Background,
    /// Books found in folders, possibly by the hundred.
    Scan,
}

enum Control {
    Open {
        epoch: u64,
        path: PathBuf,
        password: Option<String>,
    },
    Close {
        epoch: u64,
    },
    Relayout {
        epoch: u64,
        params: crate::document::LayoutParams,
    },
}

impl Control {
    fn epoch(&self) -> u64 {
        match self {
            Control::Open { epoch, .. }
            | Control::Close { epoch }
            | Control::Relayout { epoch, .. } => *epoch,
        }
    }
}

#[derive(Default)]
struct Queue {
    control: VecDeque<Control>,
    visible: VecDeque<TileKey>,
    preload: VecDeque<TileKey>,
    /// The tile being rendered: asking for it again would render it twice.
    rendering: Option<TileKey>,
    layout: Option<Box<dyn Job>>,
    interactive: VecDeque<Box<dyn Job>>,
    background: VecDeque<Box<dyn Job>>,
    scan: VecDeque<Box<dyn Job>>,
    /// Counts the cancellations: a running job of an older generation is
    /// not queued again.
    generation: u64,
    shutdown: bool,
}

enum Task {
    Control(Control),
    Tile(TileKey),
    Layout(Box<dyn Job>),
    Job(Box<dyn Job>, Priority),
}

impl Queue {
    fn pop(&mut self) -> Option<Task> {
        if let Some(control) = self.control.pop_front() {
            return Some(Task::Control(control));
        }
        if let Some(key) = self
            .visible
            .pop_front()
            .or_else(|| self.preload.pop_front())
        {
            self.rendering = Some(key);
            return Some(Task::Tile(key));
        }
        if let Some(job) = self.layout.take() {
            return Some(Task::Layout(job));
        }
        [Priority::Interactive, Priority::Background, Priority::Scan]
            .into_iter()
            .find_map(|priority| Some(Task::Job(self.jobs(priority).pop_front()?, priority)))
    }

    fn jobs(&mut self, priority: Priority) -> &mut VecDeque<Box<dyn Job>> {
        match priority {
            Priority::Interactive => &mut self.interactive,
            Priority::Background => &mut self.background,
            Priority::Scan => &mut self.scan,
        }
    }

    fn is_empty(&self) -> bool {
        self.control.is_empty()
            && self.visible.is_empty()
            && self.preload.is_empty()
            && self.layout.is_none()
            && self.interactive.is_empty()
            && self.background.is_empty()
            && self.scan.is_empty()
    }

    fn drop_document_work(&mut self) {
        self.visible.clear();
        self.preload.clear();
        self.layout = None;
        self.cancel_interactive();
    }

    fn cancel_interactive(&mut self) {
        self.interactive.clear();
        self.generation += 1;
    }
}

struct Shared {
    queue: Mutex<Queue>,
    wake: Condvar,
    epoch: AtomicU64,
    /// Epoch of the latest open or close: an older opening is not wanted any more.
    document: AtomicU64,
    stopping: AtomicBool,
    /// Page the reader shows, to measure pages nearest to it first.
    current_page: AtomicUsize,
    /// A task is running.
    busy: AtomicBool,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Queue> {
        // A poisoned lock only means a panic happened while it was held;
        // the queue itself stays consistent.
        self.queue
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

/// Handle to the document thread. Dropping it stops the thread.
pub struct Worker {
    shared: Arc<Shared>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Worker {
    pub fn spawn(ctx: OpenContext, sink: EventSink) -> std::io::Result<Worker> {
        let shared = Arc::new(Shared {
            queue: Mutex::new(Queue::default()),
            wake: Condvar::new(),
            epoch: AtomicU64::new(0),
            document: AtomicU64::new(0),
            stopping: AtomicBool::new(false),
            current_page: AtomicUsize::new(0),
            busy: AtomicBool::new(false),
        });
        let thread_shared = shared.clone();
        let thread = std::thread::Builder::new()
            .name("documents".into())
            .spawn(move || run(&thread_shared, ctx, Arc::new(sink)))?;
        Ok(Worker {
            shared,
            thread: Some(thread),
        })
    }

    fn push(&self, change: impl FnOnce(&mut Queue)) {
        change(&mut self.shared.lock());
        self.shared.wake.notify_one();
    }

    /// New epoch for another document, or none: gives up the current opening.
    fn new_document(&self) -> u64 {
        let epoch = self.shared.epoch.fetch_add(1, Ordering::SeqCst) + 1;
        self.shared.document.store(epoch, Ordering::SeqCst);
        epoch
    }

    /// Opens a document, replacing the current one; returns its epoch.
    pub fn open(&self, path: PathBuf, password: Option<String>) -> u64 {
        let epoch = self.new_document();
        self.shared.current_page.store(0, Ordering::Relaxed);
        self.push(|q| {
            q.drop_document_work();
            q.control.push_back(Control::Open {
                epoch,
                path,
                password,
            });
        });
        epoch
    }

    /// Paginates the open reflowable document again; returns the new epoch.
    pub fn relayout(&self, params: crate::document::LayoutParams) -> u64 {
        let epoch = self.shared.epoch.fetch_add(1, Ordering::SeqCst) + 1;
        self.push(|q| {
            q.drop_document_work();
            q.control.push_back(Control::Relayout { epoch, params });
        });
        epoch
    }

    /// Closes the current document and forgets its pending work.
    pub fn close(&self) {
        let epoch = self.new_document();
        self.push(|q| {
            q.drop_document_work();
            q.control.push_back(Control::Close { epoch });
        });
    }

    /// Epoch of the latest open or relayout.
    pub fn epoch(&self) -> u64 {
        self.shared.epoch.load(Ordering::SeqCst)
    }

    /// Replaces the tiles to render, visible ones first, each list in order.
    pub fn set_tiles(&self, visible: Vec<TileKey>, preload: Vec<TileKey>) {
        self.push(|q| {
            let rendering = q.rendering;
            let waiting = |keys: Vec<TileKey>| -> VecDeque<TileKey> {
                keys.into_iter()
                    .filter(|key| Some(*key) != rendering)
                    .collect()
            };
            q.visible = waiting(visible);
            q.preload = waiting(preload);
        });
    }

    pub fn set_current_page(&self, page: usize) {
        self.shared.current_page.store(page, Ordering::Relaxed);
    }

    pub fn submit(&self, priority: Priority, job: Box<dyn Job>) {
        self.push(|q| q.jobs(priority).push_back(job));
    }

    /// Whether no task runs or waits.
    pub fn is_idle(&self) -> bool {
        let queue = self.shared.lock();
        queue.is_empty() && !self.shared.busy.load(Ordering::SeqCst)
    }

    /// Drops the interactive jobs, the running one included at the end of
    /// its slice (for example a search being replaced).
    pub fn cancel_interactive(&self) {
        self.push(Queue::cancel_interactive);
    }
}

impl Drop for Worker {
    /// Waits for the running task, but not for long: the application is
    /// quitting and everything is saved.
    fn drop(&mut self) {
        self.shared.stopping.store(true, Ordering::SeqCst);
        self.push(|q| q.shutdown = true);
        let limit = Instant::now() + QUIT_DELAY;
        if let Some(thread) = self.thread.take() {
            while !thread.is_finished() && Instant::now() < limit {
                std::thread::sleep(Duration::from_millis(2));
            }
            if thread.is_finished() {
                let _ = thread.join();
            }
        }
    }
}

fn run(shared: &Arc<Shared>, ctx: OpenContext, sink: Arc<EventSink>) {
    let mut state = DocState {
        ctx,
        doc: None,
        epoch: 0,
        current_page: 0,
    };
    let emit = |event: WorkerEvent| sink(event);
    loop {
        let (task, generation) = {
            let mut queue = shared.lock();
            loop {
                if queue.shutdown {
                    return;
                }
                if let Some(task) = queue.pop() {
                    shared.busy.store(true, Ordering::SeqCst);
                    break (task, queue.generation);
                }
                queue = shared
                    .wake
                    .wait(queue)
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
            }
        };
        match task {
            Task::Control(control) => {
                let epoch = control.epoch();
                guarded(
                    || control_task(shared, &mut state, control, &sink),
                    || {
                        emit(WorkerEvent::OpenFailed {
                            epoch,
                            error: ErrorCode::Corrupt,
                        })
                    },
                )
            }
            Task::Tile(key) => {
                if key.epoch == state.epoch {
                    let result = guarded(
                        || render_tile(&mut state, key),
                        || Err(DocError::corrupt("panic")),
                    );
                    emit(match result {
                        Ok(bitmap) => WorkerEvent::TileReady { key, bitmap },
                        Err(err) => WorkerEvent::TileFailed {
                            key,
                            error: err.code(),
                        },
                    });
                }
                shared.lock().rendering = None;
            }
            Task::Layout(mut job) => {
                if run_slice(job.as_mut(), &mut state, &emit) == Progress::Again {
                    // Unless a new layout was asked for meanwhile. That of a
                    // closed document stops by itself: its epoch is over.
                    shared.lock().layout.get_or_insert(job);
                }
            }
            Task::Job(mut job, priority) => {
                state.current_page = shared.current_page.load(Ordering::Relaxed);
                if run_slice(job.as_mut(), &mut state, &emit) == Progress::Again {
                    let mut queue = shared.lock();
                    if priority != Priority::Interactive || queue.generation == generation {
                        queue.jobs(priority).push_back(job);
                    }
                }
            }
        }
        shared.busy.store(false, Ordering::SeqCst);
    }
}

fn run_slice(job: &mut dyn Job, state: &mut DocState, emit: &dyn Fn(WorkerEvent)) -> Progress {
    let deadline = Instant::now() + SLICE;
    let progress = guarded(|| Some(job.run(state, deadline, emit)), || None);
    progress.unwrap_or_else(|| {
        job.failed(emit);
        Progress::Done
    })
}

/// Runs `f`, turning a panic into the value of `fallback`.
fn guarded<T>(f: impl FnOnce() -> T, fallback: impl FnOnce() -> T) -> T {
    match catch_unwind(AssertUnwindSafe(f)) {
        Ok(value) => value,
        Err(_) => {
            log::error!("a document task panicked");
            fallback()
        }
    }
}

fn control_task(
    shared: &Arc<Shared>,
    state: &mut DocState,
    control: Control,
    sink: &Arc<EventSink>,
) {
    let emit = |event: WorkerEvent| sink(event);
    match control {
        Control::Open {
            epoch,
            path,
            password,
        } => {
            state.doc = None;
            state.epoch = epoch;
            let wanted = shared.clone();
            let cancelled = move || {
                wanted.document.load(Ordering::SeqCst) != epoch
                    || wanted.stopping.load(Ordering::SeqCst)
            };
            if cancelled() {
                return;
            }
            log::debug!("opening {}", path.display());
            state.ctx.probing = false;
            state.ctx.cancelled = Some(Box::new(cancelled));
            let progress_sink = sink.clone();
            state.ctx.progress = Some(Box::new(move |done| {
                progress_sink(WorkerEvent::OpenProgress { epoch, done })
            }));
            let opened = document::open(&path, &mut state.ctx, password.as_deref());
            state.ctx.progress = None;
            state.ctx.cancelled = None;
            match opened {
                Ok(doc) => {
                    let sizes = (0..doc.page_count())
                        .map(|i| doc.page_size(i))
                        .collect::<Vec<_>>();
                    let estimated = sizes.iter().any(|s| !s.exact);
                    emit(WorkerEvent::Opened {
                        epoch,
                        info: doc.info().clone(),
                        sizes,
                    });
                    state.doc = Some(doc);
                    if estimated {
                        shared
                            .lock()
                            .background
                            .push_front(Box::new(MeasurePages { epoch }));
                    }
                }
                Err(DocError::Cancelled) => {}
                Err(err) => {
                    log::info!("cannot open the document: {err}");
                    emit(WorkerEvent::OpenFailed {
                        epoch,
                        error: err.code(),
                    });
                }
            }
        }
        Control::Close { epoch } => {
            state.doc = None;
            state.epoch = epoch;
        }
        Control::Relayout { epoch, params } => {
            state.epoch = epoch;
            let Some(doc) = state.doc.as_mut() else {
                return;
            };
            match doc.relayout(&params) {
                Ok(_) => shared.lock().layout = Some(Box::new(Paginate { epoch })),
                Err(err) => emit(WorkerEvent::OpenFailed {
                    epoch,
                    error: err.code(),
                }),
            }
        }
    }
}

/// Paginates a reflowable document a slice at a time.
struct Paginate {
    epoch: u64,
}

impl Job for Paginate {
    fn run(
        &mut self,
        state: &mut DocState,
        deadline: Instant,
        emit: &dyn Fn(WorkerEvent),
    ) -> Progress {
        if state.epoch != self.epoch {
            return Progress::Done;
        }
        let Some(doc) = state.doc.as_mut() else {
            return Progress::Done;
        };
        if let Some(done) = doc.layout_step(deadline) {
            emit(WorkerEvent::LayoutProgress {
                epoch: self.epoch,
                done,
            });
            return Progress::Again;
        }
        let sizes = (0..doc.page_count()).map(|i| doc.page_size(i)).collect();
        emit(WorkerEvent::LayoutReady {
            epoch: self.epoch,
            sizes,
            map: doc.page_starts().unwrap_or_default(),
        });
        Progress::Done
    }

    fn failed(&self, emit: &dyn Fn(WorkerEvent)) {
        emit(WorkerEvent::OpenFailed {
            epoch: self.epoch,
            error: ErrorCode::Corrupt,
        });
    }
}

fn render_tile(state: &mut DocState, key: TileKey) -> Result<Bitmap, DocError> {
    let doc = state.doc.as_mut().ok_or(DocError::NotFound)?;
    doc.render(&RenderRequest {
        page: key.page as usize,
        page_px: (key.width, key.height),
        rect: key.rect(),
        filter: key.filter,
    })
}

/// Measures the real size of estimated pages, nearest to the current page first.
struct MeasurePages {
    epoch: u64,
}

impl Job for MeasurePages {
    fn run(
        &mut self,
        state: &mut DocState,
        deadline: Instant,
        emit: &dyn Fn(WorkerEvent),
    ) -> Progress {
        if state.epoch != self.epoch {
            return Progress::Done;
        }
        let Some(doc) = state.doc.as_mut() else {
            return Progress::Done;
        };
        let around = state.current_page;
        while Instant::now() < deadline {
            let sizes = doc.measure_pages(around, MEASURE_BATCH);
            if sizes.is_empty() {
                return Progress::Done;
            }
            emit(WorkerEvent::PageSizesChanged {
                epoch: self.epoch,
                sizes,
            });
        }
        Progress::Again
    }
}
