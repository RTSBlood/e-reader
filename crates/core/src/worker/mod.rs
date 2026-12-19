//! The document thread: it owns the open document (and PDFium) and runs
//! every operation on documents, by priority.
//!
//! Priorities, highest first: control (open, close, relayout) in arrival
//! order; visible tiles; preload tiles; interactive jobs; background jobs.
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
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// Longest uninterrupted run of a long job.
pub const SLICE: Duration = Duration::from_millis(30);
/// Pages measured per batch.
const MEASURE_BATCH: usize = 16;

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
    /// New pages of a reflowable document: sizes, (chapter, first character)
    /// of each page and length of each chapter.
    LayoutReady {
        epoch: u64,
        sizes: Vec<PageSize>,
        starts: Vec<(u32, u32)>,
        lengths: Vec<u32>,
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
}

/// Priority of a submitted job.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Priority {
    Interactive,
    Background,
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

#[derive(Default)]
struct Queue {
    control: VecDeque<Control>,
    visible: VecDeque<TileKey>,
    preload: VecDeque<TileKey>,
    interactive: VecDeque<Box<dyn Job>>,
    background: VecDeque<Box<dyn Job>>,
    shutdown: bool,
}

enum Task {
    Control(Control),
    Tile(TileKey),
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
            return Some(Task::Tile(key));
        }
        if let Some(job) = self.interactive.pop_front() {
            return Some(Task::Job(job, Priority::Interactive));
        }
        self.background
            .pop_front()
            .map(|job| Task::Job(job, Priority::Background))
    }

    fn is_empty(&self) -> bool {
        self.control.is_empty()
            && self.visible.is_empty()
            && self.preload.is_empty()
            && self.interactive.is_empty()
            && self.background.is_empty()
    }

    fn drop_document_work(&mut self) {
        self.visible.clear();
        self.preload.clear();
        self.interactive.clear();
    }
}

struct Shared {
    queue: Mutex<Queue>,
    wake: Condvar,
    epoch: AtomicU64,
    /// Page the reader shows, to measure pages nearest to it first.
    current_page: AtomicUsize,
    /// A task is running.
    busy: std::sync::atomic::AtomicBool,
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
            current_page: AtomicUsize::new(0),
            busy: std::sync::atomic::AtomicBool::new(false),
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

    /// Opens a document, replacing the current one; returns its epoch.
    pub fn open(&self, path: PathBuf, password: Option<String>) -> u64 {
        let epoch = self.shared.epoch.fetch_add(1, Ordering::SeqCst) + 1;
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
        let epoch = self.shared.epoch.fetch_add(1, Ordering::SeqCst) + 1;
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
            q.visible = visible.into();
            q.preload = preload.into();
        });
    }

    pub fn set_current_page(&self, page: usize) {
        self.shared.current_page.store(page, Ordering::Relaxed);
    }

    pub fn submit(&self, priority: Priority, job: Box<dyn Job>) {
        self.push(|q| match priority {
            Priority::Interactive => q.interactive.push_back(job),
            Priority::Background => q.background.push_back(job),
        });
    }

    /// Whether no task runs or waits.
    pub fn is_idle(&self) -> bool {
        let queue = self.shared.lock();
        queue.is_empty() && !self.shared.busy.load(Ordering::SeqCst)
    }

    /// Drops the pending interactive jobs (for example a search being replaced).
    pub fn cancel_interactive(&self) {
        self.push(|q| q.interactive.clear());
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.push(|q| q.shutdown = true);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn run(shared: &Shared, ctx: OpenContext, sink: Arc<EventSink>) {
    let mut state = DocState {
        ctx,
        doc: None,
        epoch: 0,
        current_page: 0,
    };
    let emit = |event: WorkerEvent| sink(event);
    loop {
        let task = {
            let mut queue = shared.lock();
            loop {
                if queue.shutdown {
                    return;
                }
                if let Some(task) = queue.pop() {
                    shared.busy.store(true, Ordering::SeqCst);
                    break task;
                }
                queue = shared
                    .wake
                    .wait(queue)
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
            }
        };
        match task {
            Task::Control(control) => {
                guarded(|| control_task(shared, &mut state, control, &sink), || {})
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
            }
            Task::Job(mut job, priority) => {
                state.current_page = shared.current_page.load(Ordering::Relaxed);
                let deadline = Instant::now() + SLICE;
                let progress = guarded(|| job.run(&mut state, deadline, &emit), || Progress::Done);
                if progress == Progress::Again {
                    let mut queue = shared.lock();
                    match priority {
                        Priority::Interactive => queue.interactive.push_back(job),
                        Priority::Background => queue.background.push_back(job),
                    }
                }
            }
        }
        shared.busy.store(false, Ordering::SeqCst);
    }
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

fn control_task(shared: &Shared, state: &mut DocState, control: Control, sink: &Arc<EventSink>) {
    let emit = |event: WorkerEvent| sink(event);
    match control {
        Control::Open {
            epoch,
            path,
            password,
        } => {
            state.doc = None;
            state.epoch = epoch;
            log::debug!("opening {}", path.display());
            let progress_sink = sink.clone();
            state.ctx.progress = Some(Box::new(move |done| {
                progress_sink(WorkerEvent::OpenProgress { epoch, done })
            }));
            let opened = document::open(&path, &mut state.ctx, password.as_deref());
            state.ctx.progress = None;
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
                Ok(_) => shared
                    .lock()
                    .interactive
                    .push_front(Box::new(Paginate { epoch })),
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
        let crate::view::ReflowMap { starts, lengths } = doc.page_starts().unwrap_or_default();
        emit(WorkerEvent::LayoutReady {
            epoch: self.epoch,
            sizes,
            starts,
            lengths,
        });
        Progress::Done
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
