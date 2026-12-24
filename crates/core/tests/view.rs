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
    let (page, frac) = fixed(view.shown_anchor());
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
    let wanted = view.wanted_tiles(now);
    let (visible, preload) = (wanted.visible, wanted.preload);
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

fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

/// A phone: 1440 x 3000 pixels, 3.75 pixels per unit, `count` A4 pages.
fn phone(mode: ReadingMode, count: usize) -> ReaderView {
    let sizes = vec![PageSize::new(595.0, 842.0, true); count];
    ReaderView::new(config(mode), sizes, (1440, 3000), 3.75, 1)
}

/// Runs the frames of `duration` milliseconds; returns the time reached.
fn run(view: &mut ReaderView, from: Instant, duration: u64) -> Instant {
    let mut t = from;
    for _ in 0..duration / 16 {
        t += ms(16);
        view.frame(t);
        view.poll(t);
    }
    t
}

fn offset(view: &ReaderView) -> f64 {
    let (page, frac) = fixed(view.shown_anchor());
    f64::from(page) + f64::from(frac)
}

/// Moves a finger by `by` in 100 ms and lifts it.
fn flick(view: &mut ReaderView, t0: Instant, from: (f64, f64), by: (f64, f64)) -> Vec<Signal> {
    view.pointer_down(t0, from.0, from.1);
    let mut signals = Vec::new();
    let mut t = t0;
    for i in 1..=10 {
        t = t0 + ms(i * 10);
        let part = i as f64 / 10.0;
        signals.extend(view.pointer_moved(t, from.0 + by.0 * part, from.1 + by.1 * part));
        view.frame(t);
    }
    signals.extend(view.pointer_up(t, from.0 + by.0, from.1 + by.1));
    signals
}

#[test]
fn a_flick_that_is_not_quite_vertical_keeps_its_inertia() {
    let distance = |sideways: f64| {
        let mut view = phone(ReadingMode::Scroll, 30);
        let t0 = Instant::now();
        flick(&mut view, t0, (700.0, 2500.0), (sideways, -1200.0));
        let released = offset(&view);
        run(&mut view, t0 + ms(100), 3000);
        assert!(!view.is_animating());
        offset(&view) - released
    };
    let straight = distance(0.0);
    assert!(straight > 1.0, "{straight}");
    for sideways in [15.0, -80.0, 300.0] {
        let slanted = distance(sideways);
        assert!((slanted - straight).abs() < 0.05, "{sideways}: {slanted}");
    }
}

#[test]
fn an_edge_stops_only_its_own_axis() {
    // Zoomed in, against the left edge: a flick down and to the left.
    let mut view = phone(ReadingMode::Scroll, 30);
    view.goto(5);
    view.set_zoom(3.0);
    let t0 = Instant::now();
    flick(&mut view, t0, (200.0, 2500.0), (1200.0, 0.0));
    let t = run(&mut view, t0 + ms(100), 2000);
    let before = offset(&view);
    flick(&mut view, t, (200.0, 2500.0), (400.0, -900.0));
    let released = offset(&view);
    run(&mut view, t + ms(100), 2000);
    assert!(released > before);
    assert!(offset(&view) > released + 0.1, "stopped at the left edge");
}

#[test]
fn a_pinch_is_never_a_tap() {
    // What Slint reports: the first finger goes down, the second one ends that
    // press, the pinch, then a press for the finger that stays.
    let mut view = phone(ReadingMode::Paged, 30);
    view.goto(10);
    let t0 = Instant::now();
    view.pointer_down(t0, 1200.0, 1500.0);
    view.second_finger(t0 + ms(40));
    view.pinch_start(t0 + ms(60), (1000.0, 1500.0));
    let mut t = t0 + ms(60);
    for i in 1..=20 {
        t += ms(16);
        view.frame(t);
        view.pinch_update(1.0 + f64::from(i) * 0.1, (1000.0, 1500.0));
    }
    view.pinch_end();
    assert!((view.zoom() - 3.0).abs() < 1e-6);
    view.pointer_down(t, 1200.0, 1500.0);
    assert!(view.pointer_up(t + ms(60), 1200.0, 1500.0).is_empty());
    let t = run(&mut view, t + ms(60), 800);
    assert_eq!(view.current_page(), 10);
    assert!((view.zoom() - 3.0).abs() < 1e-6);
    // The next tap is one again.
    view.pointer_down(t, 1200.0, 1500.0);
    view.pointer_up(t + ms(60), 1200.0, 1500.0);
    run(&mut view, t + ms(60), 800);
    assert_eq!(view.current_page(), 11);
}

#[test]
fn a_pinch_right_after_a_page_turn_zooms_the_new_page() {
    let mut view = phone(ReadingMode::Paged, 30);
    let t0 = Instant::now();
    view.key(t0, NavKey::Right);
    view.frame(t0 + ms(50));
    view.pinch_start(t0 + ms(60), (700.0, 1500.0));
    view.pinch_update(2.0, (700.0, 1500.0));
    run(&mut view, t0 + ms(60), 800);
    view.pinch_end();
    assert_eq!((view.current_page(), view.zoom()), (1, 2.0));
}

#[test]
fn a_double_tap_counts_from_the_second_press() {
    let mut view = phone(ReadingMode::Paged, 3);
    let t0 = Instant::now();
    let mut signals = Vec::new();
    view.pointer_down(t0, 700.0, 1500.0);
    signals.extend(view.pointer_up(t0 + ms(80), 700.0, 1500.0));
    // Lands 160 ms later, and is lifted after the 250 ms.
    view.pointer_down(t0 + ms(240), 700.0, 1500.0);
    signals.extend(view.poll(t0 + ms(335)));
    signals.extend(view.pointer_up(t0 + ms(345), 700.0, 1500.0));
    run(&mut view, t0 + ms(345), 600);
    assert!(signals.is_empty(), "{signals:?}");
    assert!(view.zoom() > 2.0);
}

#[test]
fn a_swipe_back_during_a_turn_comes_back() {
    let mut view = phone(ReadingMode::Paged, 30);
    let t0 = Instant::now();
    flick(&mut view, t0, (1200.0, 1500.0), (-700.0, 0.0));
    let signals = flick(&mut view, t0 + ms(150), (200.0, 1500.0), (700.0, 0.0));
    assert!(signals.is_empty(), "{signals:?}");
    run(&mut view, t0 + ms(250), 1000);
    assert_eq!(view.current_page(), 0);
}

#[test]
fn quick_turns_in_scroll_mode_stop_at_the_top_of_a_page() {
    let mut view = phone(ReadingMode::Scroll, 30);
    let t0 = Instant::now();
    view.key(t0, NavKey::Right);
    view.frame(t0 + ms(16));
    view.key(t0 + ms(60), NavKey::Right);
    view.key(t0 + ms(90), NavKey::Right);
    let t = run(&mut view, t0 + ms(90), 3000);
    assert_eq!(fixed(view.shown_anchor()), (3, 0.0));
    view.key(t, NavKey::Left);
    view.key(t + ms(10), NavKey::Left);
    run(&mut view, t + ms(10), 3000);
    assert_eq!(fixed(view.shown_anchor()), (1, 0.0));
}

#[test]
fn turning_the_page_ends_the_scrolling_of_the_previous_one() {
    let mut view = phone(ReadingMode::Paged, 30);
    view.set_zoom(3.0);
    let t0 = Instant::now();
    view.wheel(t0, 2000.0, false, (0.0, 0.0));
    view.frame(t0 + ms(16));
    view.key(t0 + ms(30), NavKey::Right);
    run(&mut view, t0 + ms(30), 2000);
    assert!(!view.is_animating());
    assert_eq!(fixed(view.shown_anchor()), (1, 0.0));
}

#[test]
fn a_position_waits_for_the_real_size_of_the_pages() {
    // A webtoon whose first image is a short banner: every page is first
    // believed to be as short.
    let short = PageSize::new(800.0, 400.0, false);
    let wanted = Anchor::Fixed { page: 7, frac: 0.5 };
    let mut view = ReaderView::new(
        config(ReadingMode::Scroll),
        vec![short; 10],
        (1440, 3000),
        3.75,
        1,
    );
    view.restore(wanted);
    assert_eq!(view.anchor(), wanted);
    // Measured in batches, not in order.
    for batch in [7..10, 3..7, 0..3] {
        let sizes: Vec<_> = batch
            .map(|i| {
                let height = if i == 0 { 400.0 } else { 6000.0 };
                (i, PageSize::new(800.0, height, true))
            })
            .collect();
        view.update_sizes(&sizes);
    }
    assert_same_anchor(&view, wanted, 6000.0);
}

#[test]
fn measuring_pages_does_not_stop_the_scrolling() {
    let mut view = phone(ReadingMode::Scroll, 60);
    view.goto(30);
    let t0 = Instant::now();
    flick(&mut view, t0, (700.0, 2500.0), (0.0, -1200.0));
    let t = run(&mut view, t0 + ms(100), 48);
    let before = offset(&view);
    // Pages above turn out shorter: what is on screen does not move.
    let sizes: Vec<_> = (0..16)
        .map(|i| (i, PageSize::new(595.0, 400.0, true)))
        .collect();
    view.update_sizes(&sizes);
    assert!((offset(&view) - before).abs() < 1e-3);
    assert!(view.is_animating());
    run(&mut view, t, 3000);
    assert!(offset(&view) > before + 1.0);
}

#[test]
fn an_empty_document_accepts_every_input() {
    for mode in [ReadingMode::Paged, ReadingMode::Scroll] {
        let mut view = ReaderView::new(config(mode), Vec::new(), (1440, 3000), 3.75, 1);
        let t0 = Instant::now();
        for key in [
            NavKey::Left,
            NavKey::Right,
            NavKey::PageDown,
            NavKey::Home,
            NavKey::End,
            NavKey::ZoomIn,
        ] {
            view.key(t0, key);
        }
        flick(&mut view, t0, (700.0, 2500.0), (300.0, -900.0));
        run(&mut view, t0, 500);
        assert!(view.wanted_tiles(t0).visible.is_empty());
    }
}

#[test]
fn preloading_fits_in_the_tile_cache() {
    use e_reader_core::cache::budgets;
    // Large enough to pass the budget of a computer too.
    let sizes = vec![PageSize::new(595.0, 842.0, true); 30];
    let mut cfg = config(ReadingMode::Scroll);
    cfg.scroll_max_width = 4000.0;
    for zoom in [1.0, 2.5] {
        let mut view = ReaderView::new(cfg.clone(), sizes.clone(), (3840, 2160), 1.0, 1);
        view.goto(3);
        view.set_zoom(zoom);
        let wanted = view.wanted_tiles(Instant::now());
        let (visible, preload) = (wanted.visible, wanted.preload);
        let bytes = |keys: &[e_reader_core::view::tiles::TileKey]| -> usize {
            keys.iter().map(|k| k.bytes()).sum()
        };
        assert!(!visible.is_empty() && !preload.is_empty());
        assert!(
            bytes(&visible) + bytes(&preload) <= budgets::TILES,
            "zoom {zoom}: {} + {} MiB",
            bytes(&visible) >> 20,
            bytes(&preload) >> 20
        );
    }
}

#[test]
fn a_smooth_scroll_ends_when_the_pages_turn_out_shorter() {
    for mode in [ReadingMode::Scroll, ReadingMode::Paged] {
        let mut cfg = config(mode);
        cfg.fit = Fit::Width;
        let tall = PageSize::new(800.0, 6000.0, false);
        let mut view = ReaderView::new(cfg, vec![tall; 3], (1440, 3000), 3.75, 1);
        let t0 = Instant::now();
        for _ in 0..12 {
            view.wheel(t0, 900.0, false, (0.0, 0.0));
        }
        let t = run(&mut view, t0, 48);
        let sizes: Vec<_> = (0..3)
            .map(|i| (i, PageSize::new(800.0, 2000.0, true)))
            .collect();
        view.update_sizes(&sizes);
        run(&mut view, t, 3000);
        assert!(!view.is_animating(), "{mode:?} never stops");
    }
}

#[test]
fn rotating_a_zoomed_page_keeps_its_middle() {
    // A page narrower than the screen, in the middle of it.
    let mut view = ReaderView::new(
        config(ReadingMode::Paged),
        vec![PageSize::new(595.0, 842.0, true)],
        (3000, 1440),
        3.75,
        1,
    );
    view.set_zoom(2.0);
    view.resize((1440, 3000), 3.75);
    let placed = view.display(Instant::now()).main[0].placed.rect;
    let middle = (720.0 - placed.x) / placed.width;
    assert!((middle - 0.5).abs() < 0.01, "{middle}");
}

#[test]
fn a_line_found_in_a_long_chapter_is_on_screen() {
    // A whole chapter in one page, as in a scrolled EPUB.
    for height in [5_000.0, 1_500_000.0] {
        let size = PageSize::new(400.0, height, true);
        let mut view = ReaderView::new(config(ReadingMode::Scroll), vec![size], (400, 750), 1.0, 1);
        let line = Anchor::Fixed { page: 0, frac: 0.6 };
        view.show_line(line);
        let rect = view.display(Instant::now()).main[0].placed.rect;
        let y = rect.y + 0.6 * rect.height;
        assert!((40.0..200.0).contains(&y), "{height}: the line is at {y}");
        assert_eq!(view.anchor(), line);
    }
}

#[test]
fn a_zoom_gesture_still_counts_the_tiles_on_screen() {
    let mut view = phone(ReadingMode::Paged, 3);
    let t0 = Instant::now();
    view.set_zoom(3.0);
    view.drop_old_tiles();
    let still = view.wanted_tiles(t0);
    view.pinch_start(t0, (700.0, 1500.0));
    let gesture = view.wanted_tiles(t0);
    assert!(gesture.visible.is_empty());
    assert!(still.shown_bytes > 0);
    assert_eq!(gesture.shown_bytes, still.shown_bytes);
}
