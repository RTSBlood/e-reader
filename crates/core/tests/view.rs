//! The reader view: anchors, layout changes, page turns and scrolling.

use e_reader_core::filters::PageFilter;
use e_reader_core::geometry::PageSize;
use e_reader_core::settings::{Direction, Fit, PageTransition, ReadingMode};
use e_reader_core::view::{Anchor, NavKey, ReaderView, Signal, ViewConfig};
use std::time::{Duration, Instant};

fn config(mode: ReadingMode) -> ViewConfig {
    ViewConfig {
        mode,
        fit: Fit::Page,
        direction: Direction::Ltr,
        transition: PageTransition::Curl,
        tap_zones: true,
        scroll_max_width: 900.0,
        scroll_gap: 8.0,
        zoom_enabled: true,
        filter: PageFilter::None,
    }
}

/// Deterministic pseudo-random numbers in `[0, 1)`.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % 1_000_000) as f64 / 1_000_000.0
    }
}

fn mixed_sizes(rng: &mut Rng, count: usize) -> Vec<PageSize> {
    (0..count)
        .map(|_| {
            PageSize::new(
                300.0 + 600.0 * rng.next() as f32,
                300.0 + 900.0 * rng.next() as f32,
                true,
            )
        })
        .collect()
}

fn fixed(anchor: Anchor) -> (u32, f32) {
    match anchor {
        Anchor::Fixed { page, frac } => (page, frac),
        other => panic!("{other:?}"),
    }
}

/// The anchor taken after restoring it is the same, within one pixel.
fn assert_same_anchor(view: &ReaderView, wanted: Anchor, page_height: f64) {
    let (page, frac) = fixed(view.anchor());
    let (want_page, want_frac) = fixed(wanted);
    let off = f64::from(frac - want_frac).abs() * page_height;
    let same = page == want_page && off <= 1.0;
    // Across a page boundary, the same point can be the bottom of one page or the top of the next.
    let boundary = page == want_page + 1 && frac < 0.01 && want_frac > 0.99;
    assert!(
        same || boundary,
        "{wanted:?} came back as {:?}",
        view.anchor()
    );
}

#[test]
fn anchors_survive_restore_resize_zoom_and_mode_changes() {
    let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
    for round in 0..60 {
        let sizes = mixed_sizes(&mut rng, 40);
        let mode = if round % 2 == 0 {
            ReadingMode::Scroll
        } else {
            ReadingMode::Paged
        };
        let viewport = (
            400 + (rng.next() * 1500.0) as u32,
            400 + (rng.next() * 1000.0) as u32,
        );
        let mut view = ReaderView::new(config(mode), sizes.clone(), viewport, 1.0 + rng.next(), 1);
        let page = (rng.next() * 30.0) as u32;
        let frac = (rng.next() * 0.5) as f32;
        let wanted = Anchor::Fixed { page, frac };
        view.restore(wanted);
        let height = f64::from(sizes[page as usize].height) * 4.0;
        if mode == ReadingMode::Scroll {
            assert_same_anchor(&view, wanted, height);
        }
        let before = view.anchor();
        view.resize((viewport.1, viewport.0), 1.5);
        view.resize(viewport, 2.0);
        assert_eq!(
            fixed(view.anchor()).0,
            fixed(before).0,
            "resize lost the page"
        );
        let refined: Vec<_> = (0..40)
            .step_by(3)
            .map(|i| (i, PageSize::new(500.0, 700.0, true)))
            .collect();
        view.update_sizes(&refined);
        assert_eq!(
            fixed(view.anchor()).0,
            fixed(before).0,
            "size refinement lost the page"
        );
        let mut other = config(if mode == ReadingMode::Scroll {
            ReadingMode::Paged
        } else {
            ReadingMode::Scroll
        });
        other.fit = Fit::Width;
        view.set_config(other);
        assert_eq!(
            fixed(view.anchor()).0,
            fixed(before).0,
            "mode change lost the page"
        );
    }
}

#[test]
fn zoom_keeps_the_focal_point_and_tiles_cover_pages() {
    let sizes = vec![PageSize::new(600.0, 800.0, true); 5];
    let mut view = ReaderView::new(config(ReadingMode::Scroll), sizes, (1000, 800), 1.0, 1);
    view.restore(Anchor::Fixed { page: 2, frac: 0.3 });
    let now = Instant::now();
    view.key(now, NavKey::ZoomIn);
    assert!((view.zoom() - 1.25).abs() < 1e-9);
    view.key(now, NavKey::ZoomReset);
    assert_eq!(view.zoom(), 1.0);

    // The displayed tiles of each page touch each other exactly.
    let display = view.display(now);
    for page in &display.main {
        let rect = page.placed.rect;
        let mut area = 0.0;
        for (_, tile) in e_reader_core::view::display::tile_rects(&page.placed, 1, PageFilter::None)
        {
            area += tile.width * tile.height;
        }
        assert!((area - rect.width * rect.height).abs() < 1e-6);
    }
    let (visible, preload) = view.wanted_tiles(now);
    assert!(!visible.is_empty() && !preload.is_empty());
    assert!(visible.iter().all(|k| !preload.contains(k)));
}

#[test]
fn keys_turn_pages_and_report_the_edges() {
    let sizes = vec![PageSize::new(600.0, 800.0, true); 3];
    let mut cfg = config(ReadingMode::Paged);
    cfg.transition = PageTransition::None;
    let mut view = ReaderView::new(cfg.clone(), sizes.clone(), (1000, 800), 1.0, 1);
    let now = Instant::now();
    assert_eq!(view.key(now, NavKey::Left), Some(Signal::StartReached));
    view.key(now, NavKey::Right);
    view.key(now, NavKey::PageDown);
    assert_eq!(view.current_page(), 2);
    assert_eq!(view.key(now, NavKey::Right), Some(Signal::EndReached));
    view.key(now, NavKey::Home);
    assert_eq!(view.current_page(), 0);

    // Right-to-left: the left arrow moves forward.
    cfg.direction = Direction::Rtl;
    let mut rtl = ReaderView::new(cfg, sizes.clone(), (1000, 800), 1.0, 1);
    rtl.key(now, NavKey::Left);
    assert_eq!(rtl.current_page(), 1);

    // With the curl, the page changes when the animation ends.
    let mut curl = ReaderView::new(config(ReadingMode::Paged), sizes, (1000, 800), 1.0, 1);
    curl.key(now, NavKey::Right);
    assert_eq!(curl.current_page(), 0);
    assert!(
        curl.display(now + Duration::from_millis(200))
            .turn
            .is_some()
    );
    curl.frame(now + Duration::from_millis(500));
    assert_eq!(curl.current_page(), 1);
    // A second key during an animation finishes it and chains the next one.
    curl.key(now, NavKey::Right);
    curl.key(now, NavKey::Left);
    assert_eq!(curl.current_page(), 2);
}

#[test]
fn drags_turn_pages_and_taps_use_zones() {
    let sizes = vec![PageSize::new(600.0, 800.0, true); 3];
    let mut view = ReaderView::new(config(ReadingMode::Paged), sizes, (1000, 800), 1.0, 1);
    let t0 = Instant::now();
    let ms = |n| t0 + Duration::from_millis(n);
    view.pointer_down(ms(0), 800.0, 400.0);
    view.pointer_moved(ms(20), 700.0, 400.0);
    view.pointer_moved(ms(40), 400.0, 400.0);
    view.pointer_up(ms(60), 350.0, 400.0);
    view.frame(ms(1000));
    assert_eq!(view.current_page(), 1);

    // A short drag that comes back is cancelled.
    view.pointer_down(ms(2000), 800.0, 400.0);
    view.pointer_moved(ms(2400), 760.0, 400.0);
    view.pointer_up(ms(2800), 760.0, 400.0);
    view.frame(ms(4000));
    assert_eq!(view.current_page(), 1);

    // Side zones turn at once; the center toggles the overlay after a delay.
    view.pointer_down(ms(5000), 950.0, 400.0);
    view.pointer_up(ms(5050), 950.0, 400.0);
    view.frame(ms(6000));
    assert_eq!(view.current_page(), 2);
    view.pointer_down(ms(7000), 500.0, 400.0);
    assert!(view.pointer_up(ms(7050), 500.0, 400.0).is_empty());
    assert_eq!(view.poll(ms(7400)), vec![Signal::ToggleOverlay]);
}

#[test]
fn inertia_stops_at_the_end_of_the_document() {
    let sizes = vec![PageSize::new(600.0, 800.0, true); 3];
    let mut view = ReaderView::new(config(ReadingMode::Scroll), sizes, (900, 800), 1.0, 1);
    let t0 = Instant::now();
    view.pointer_down(t0, 400.0, 700.0);
    for i in 1..=5 {
        view.pointer_moved(
            t0 + Duration::from_millis(i * 10),
            400.0,
            700.0 - i as f64 * 100.0,
        );
    }
    view.pointer_up(t0 + Duration::from_millis(60), 400.0, 100.0);
    assert!(view.is_animating());
    let mut t = t0;
    for _ in 0..400 {
        t += Duration::from_millis(16);
        view.frame(t);
    }
    assert!(!view.is_animating());
    let (page, frac) = fixed(view.anchor());
    // Stopped exactly at the bottom: the last page fills the view.
    assert_eq!(page, 2);
    assert!(frac > 0.0);
}
