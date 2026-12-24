//! Folders of images and CBZ archives.

mod common;

use common::assert_same_region;
use e_reader_core::document::{self, DocError, Document, OpenContext, RenderRequest};
use e_reader_core::filters::PageFilter;
use e_reader_core::geometry::RectPx;
use e_reader_core::testkit;
use e_reader_core::view::tiles;
use image::{GrayImage, Rgb, RgbImage};
use std::path::Path;

fn context(dir: &Path) -> OpenContext {
    OpenContext::new(Vec::new(), dir.join("cache"))
}

fn full(doc: &mut dyn Document, page: usize, w: u32, h: u32) -> document::Bitmap {
    doc.render(&RenderRequest {
        page,
        page_px: (w, h),
        rect: RectPx::new(0, 0, w, h),
        filter: PageFilter::None,
    })
    .unwrap()
}

#[test]
fn folder_pages_in_natural_order_with_measured_sizes() {
    let dir = tempfile::tempdir().unwrap();
    let book = dir.path().join("book");
    std::fs::create_dir(&book).unwrap();
    let sizes = [("10.png", 30, 40), ("2.png", 20, 60), ("1.png", 50, 50)];
    for (name, w, h) in sizes {
        RgbImage::from_pixel(w, h, Rgb([200, 10, 10]))
            .save(book.join(name))
            .unwrap();
    }
    std::fs::write(book.join(".hidden.png"), b"x").unwrap();
    std::fs::write(book.join("notes.txt"), b"x").unwrap();
    std::fs::create_dir(book.join("sub.png")).unwrap();

    let mut doc = document::open(&book, &mut context(dir.path()), None).unwrap();
    assert_eq!(doc.page_count(), 3);
    assert_eq!(doc.info().title.as_deref(), Some("book"));
    // The first page is measured at once, the others start as estimates.
    let first = doc.page_size(0);
    assert!(first.exact && first.width == 50.0 && first.height == 50.0);
    assert!(!doc.page_size(2).exact);
    let mut measured = doc.measure_pages(2, 16);
    measured.sort_by_key(|m| m.0);
    assert_eq!(measured.len(), 2);
    assert_eq!((measured[0].1.width, measured[0].1.height), (20.0, 60.0));
    assert_eq!((measured[1].1.width, measured[1].1.height), (30.0, 40.0));
    assert!(doc.measure_pages(0, 16).is_empty());
}

#[test]
fn cbz_sorts_pages_and_ignores_other_entries() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("comic.cbz");
    testkit::write_cbz(&path, 6, true).unwrap();
    let mut doc = document::open(&path, &mut context(dir.path()), None).unwrap();
    assert_eq!(doc.page_count(), 6);
    for page in 0..6 {
        let bitmap = full(doc.as_mut(), page, 100, 150);
        let expected = testkit::comic_page(page as u32, 1000, 1500)
            .get_pixel(0, 0)
            .0;
        let got = &bitmap.pixels[..3];
        for (g, e) in got.iter().zip(expected) {
            assert!(
                g.abs_diff(e) < 16,
                "page {page} is out of order: {got:?} vs {expected:?}"
            );
        }
    }
}

#[test]
fn an_unreadable_first_page_does_not_refuse_the_book() {
    let dir = tempfile::tempdir().unwrap();
    let book = dir.path().join("book");
    std::fs::create_dir(&book).unwrap();
    std::fs::write(book.join("1.jpg"), b"").unwrap();
    GrayImage::new(40_000, 1).save(book.join("2.png")).unwrap();
    for name in ["3.png", "4.png"] {
        RgbImage::from_pixel(20, 30, Rgb([200, 10, 10]))
            .save(book.join(name))
            .unwrap();
    }
    let mut doc = document::open(&book, &mut context(dir.path()), None).unwrap();
    assert_eq!(doc.page_count(), 4);
    assert_eq!(
        (doc.page_size(0).width, doc.page_size(0).height),
        (20.0, 30.0)
    );
    let request = |page| RenderRequest {
        page,
        page_px: (20, 30),
        rect: RectPx::new(0, 0, 20, 30),
        filter: PageFilter::None,
    };
    assert!(doc.render(&request(0)).is_err());
    assert!(matches!(doc.render(&request(1)), Err(DocError::TooLarge)));
    assert!(doc.render(&request(2)).is_ok());
    // The cover is the first page that can be drawn.
    assert_eq!(doc.cover(20, 30).unwrap().pixels[..3], [200, 10, 10]);
}

#[test]
fn a_page_drawn_before_it_is_measured_still_reports_its_size() {
    let dir = tempfile::tempdir().unwrap();
    let book = dir.path().join("book");
    std::fs::create_dir(&book).unwrap();
    for n in 0..6u32 {
        RgbImage::from_pixel(if n == 4 { 80 } else { 40 }, 60, Rgb([9, 9, 9]))
            .save(book.join(format!("{n}.png")))
            .unwrap();
    }
    let mut doc = document::open(&book, &mut context(dir.path()), None).unwrap();
    full(doc.as_mut(), 4, 40, 60);
    let measured = doc.measure_pages(4, 16);
    assert_eq!(measured[0].0, 4);
    assert_eq!(measured[0].1.width, 80.0);
    assert_eq!(measured.len(), 5);
}

#[test]
fn oversized_images_are_refused() {
    let dir = tempfile::tempdir().unwrap();
    let book = dir.path().join("big");
    std::fs::create_dir(&book).unwrap();
    GrayImage::new(40_000, 1).save(book.join("1.png")).unwrap();
    let err = document::open(&book, &mut context(dir.path()), None)
        .err()
        .unwrap();
    assert!(matches!(err, DocError::TooLarge), "{err:?}");
}

#[test]
fn broken_files_give_errors_not_panics() {
    let dir = tempfile::tempdir().unwrap();
    let valid = dir.path().join("valid.cbz");
    testkit::write_cbz(&valid, 4, false).unwrap();
    let corrupt = testkit::write_corrupt_files(&dir.path().join("corrupt"), &valid).unwrap();
    let mut ctx = context(dir.path());
    for path in corrupt
        .iter()
        .filter(|p| p.extension().is_some_and(|e| e == "cbz"))
    {
        assert!(
            document::open(path, &mut ctx, None).is_err(),
            "{}",
            path.display()
        );
    }
    // A page that cannot be decoded fails alone; the others stay readable.
    let book = dir.path().join("mixed");
    std::fs::create_dir(&book).unwrap();
    RgbImage::from_pixel(10, 10, Rgb([1, 2, 3]))
        .save(book.join("1.png"))
        .unwrap();
    std::fs::write(book.join("2.jpg"), b"\xFF\xD8\xFF garbage").unwrap();
    let mut doc = document::open(&book, &mut ctx, None).unwrap();
    let req = |page| RenderRequest {
        page,
        page_px: (10, 10),
        rect: RectPx::new(0, 0, 10, 10),
        filter: PageFilter::None,
    };
    assert!(doc.render(&req(1)).is_err());
    assert!(doc.render(&req(0)).is_ok());
    assert_eq!(doc.measure_pages(0, 4).len(), 1);
}

#[test]
fn tiles_match_the_whole_page() {
    let dir = tempfile::tempdir().unwrap();
    let book = dir.path().join("strip");
    testkit::write_webtoon(&book, 1, 800, 3000).unwrap();
    let mut doc = document::open(&book, &mut context(dir.path()), None).unwrap();
    for (w, h) in [(1700u32, 6375u32), (500, 1875)] {
        let whole = full(doc.as_mut(), 0, w, h);
        let (cols, rows) = tiles::grid(w, h);
        for row in 0..rows {
            for col in 0..cols {
                let rect = tiles::tile_rect(w, h, col, row);
                let tile = doc
                    .render(&RenderRequest {
                        page: 0,
                        page_px: (w, h),
                        rect,
                        filter: PageFilter::None,
                    })
                    .unwrap();
                assert_same_region(&whole, &tile, rect, 2);
            }
        }
    }
}
