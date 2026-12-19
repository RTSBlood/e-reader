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

#[test]
fn probes_books_and_writes_covers() {
    use e_reader_core::worker::books::{LoadCover, ProbeBook};
    let dir = tempfile::tempdir().unwrap();
    let comic = dir.path().join("My comic.cbz");
    testkit::write_cbz(&comic, 3, false).unwrap();
    let strip = dir.path().join("strip");
    testkit::write_webtoon(&strip, 2, 100, 600).unwrap();
    let covers = dir.path().join("covers");
    let (worker, rx) = spawn(dir.path());
    for path in [comic.clone(), strip.clone(), dir.path().join("missing.cbz")] {
        worker.submit(
            Priority::Background,
            Box::new(ProbeBook {
                path,
                covers: covers.clone(),
            }),
        );
    }
    let mut probes = Vec::new();
    for _ in 0..3 {
        match next(&rx) {
            WorkerEvent::BookProbed { result, .. } => probes.push(result),
            other => panic!("unexpected {other:?}"),
        }
    }
    let comic_probe = probes[0].as_ref().unwrap();
    assert_eq!(
        (comic_probe.title.as_str(), comic_probe.page_count),
        ("My comic", 3)
    );
    assert_eq!(comic_probe.id.len(), 16);
    let strip_probe = probes[1].as_ref().unwrap();
    assert_eq!(
        strip_probe.format,
        e_reader_core::document::Format::ImageFolder
    );
    assert_eq!(strip_probe.title, "strip");
    assert!(probes[2].is_err());

    let cover = covers.join(format!("{}.jpg", comic_probe.id));
    assert!(cover.is_file());
    worker.submit(
        Priority::Background,
        Box::new(LoadCover {
            id: "x".into(),
            path: cover,
        }),
    );
    match next(&rx) {
        WorkerEvent::CoverReady {
            bitmap: Some(bitmap),
            ..
        } => {
            assert!(bitmap.width <= 300 && bitmap.height <= 450 && bitmap.height >= 300);
        }
        other => panic!("unexpected {other:?}"),
    }
}
