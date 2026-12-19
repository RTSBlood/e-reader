//! The document thread and its queue.

use e_reader_core::document::{ErrorCode, OpenContext};
use e_reader_core::filters::PageFilter;
use e_reader_core::testkit;
use e_reader_core::view::tiles::TileKey;
use e_reader_core::worker::{DocState, Job, Priority, Progress, Worker, WorkerEvent};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

fn spawn(dir: &std::path::Path) -> (Worker, Receiver<WorkerEvent>) {
    let (tx, rx) = channel();
    let ctx = OpenContext::new(Vec::new(), dir.join("cache"));
    let worker = Worker::spawn(ctx, Box::new(move |event| drop(tx.send(event)))).unwrap();
    (worker, rx)
}

fn next(rx: &Receiver<WorkerEvent>) -> WorkerEvent {
    rx.recv_timeout(Duration::from_secs(20))
        .expect("no event from the document thread")
}

fn key(epoch: u64, page: u32) -> TileKey {
    TileKey {
        epoch,
        page,
        width: 200,
        height: 300,
        col: 0,
        row: 0,
        filter: PageFilter::None,
    }
}

#[test]
fn opens_measures_and_renders() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("comic.cbz");
    testkit::write_cbz(&path, 6, false).unwrap();
    let (worker, rx) = spawn(dir.path());

    let epoch = worker.open(path, None);
    match next(&rx) {
        WorkerEvent::Opened {
            epoch: e, sizes, ..
        } => {
            assert_eq!(e, epoch);
            assert_eq!(sizes.len(), 6);
            assert!(sizes[0].exact && !sizes[5].exact);
        }
        other => panic!("unexpected {other:?}"),
    }
    match next(&rx) {
        WorkerEvent::PageSizesChanged { epoch: e, sizes } => {
            assert_eq!(e, epoch);
            assert_eq!(sizes.len(), 5);
        }
        other => panic!("unexpected {other:?}"),
    }

    worker.set_tiles(vec![key(epoch, 2), key(epoch - 1, 3)], vec![key(epoch, 4)]);
    let mut ready = Vec::new();
    while ready.len() < 2 {
        match next(&rx) {
            WorkerEvent::TileReady { key, bitmap } => {
                assert_eq!((bitmap.width, bitmap.height), (200, 300));
                ready.push(key.page);
            }
            other => panic!("unexpected {other:?}"),
        }
    }
    // Visible first, and the tile of a past epoch is never rendered.
    assert_eq!(ready, vec![2, 4]);
    assert!(rx.recv_timeout(Duration::from_millis(300)).is_err());
}

#[test]
fn reports_open_failures() {
    let dir = tempfile::tempdir().unwrap();
    let broken = dir.path().join("broken.cbz");
    std::fs::write(&broken, b"not a zip").unwrap();
    let (worker, rx) = spawn(dir.path());
    let epoch = worker.open(broken, None);
    match next(&rx) {
        WorkerEvent::OpenFailed { epoch: e, error } => {
            assert_eq!(e, epoch);
            assert_ne!(error, ErrorCode::NotFound);
        }
        other => panic!("unexpected {other:?}"),
    }
    let epoch = worker.open(dir.path().join("missing.cbz"), None);
    assert!(
        matches!(next(&rx), WorkerEvent::OpenFailed { epoch: e, error: ErrorCode::NotFound } if e == epoch)
    );
}

struct Panics;

impl Job for Panics {
    fn run(&mut self, _: &mut DocState, _: Instant, _: &dyn Fn(WorkerEvent)) -> Progress {
        panic!("deliberate failure");
    }
}

/// Needs three slices, then reports how many it ran.
struct Sliced(u32);

impl Job for Sliced {
    fn run(&mut self, state: &mut DocState, _: Instant, emit: &dyn Fn(WorkerEvent)) -> Progress {
        self.0 += 1;
        if self.0 < 3 {
            return Progress::Again;
        }
        emit(WorkerEvent::JobDone {
            epoch: state.epoch,
            result: Box::new(self.0),
        });
        Progress::Done
    }
}

#[test]
fn survives_panics_and_resumes_sliced_jobs() {
    let dir = tempfile::tempdir().unwrap();
    let (worker, rx) = spawn(dir.path());
    worker.submit(Priority::Interactive, Box::new(Panics));
    worker.submit(Priority::Background, Box::new(Sliced(0)));
    match next(&rx) {
        WorkerEvent::JobDone { result, .. } => assert_eq!(result.downcast_ref::<u32>(), Some(&3)),
        other => panic!("unexpected {other:?}"),
    }
}
