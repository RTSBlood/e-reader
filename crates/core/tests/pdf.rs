//! PDF documents. PDFium is not thread-safe, so every check runs in one test.

mod common;

use common::assert_same_region;
use e_reader_core::document::{self, DocError, Document, OpenContext, PdfEngine, RenderRequest};
use e_reader_core::filters::PageFilter;
use e_reader_core::geometry::RectPx;
use e_reader_core::testkit;
use e_reader_core::view::tiles;

#[test]
fn pdf_documents() {
    let candidates = PdfEngine::desktop_candidates();
    let engine =
        PdfEngine::load(&candidates).expect("PDFium is missing: run cargo xtask fetch-pdfium");
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("sample.pdf");
    testkit::write_pdf(engine, &path, 60).unwrap();
    let mut ctx = OpenContext::new(candidates, dir.path().join("cache"));
    let mut doc = document::open(&path, &mut ctx, None).unwrap();

    page_sizes(doc.as_ref());
    tiles_match_the_whole_page(doc.as_mut());
    filters_apply(doc.as_mut());
    search_and_highlights(doc.as_mut());
    assert!(doc.outline().unwrap().is_empty());
    passwords(&mut ctx, dir.path());
    broken_files(&mut ctx, dir.path());
}

fn page_sizes(doc: &dyn Document) {
    assert_eq!(doc.page_count(), 60);
    let a4 = doc.page_size(0);
    assert!(a4.exact);
    assert!(
        (a4.width - 595.3).abs() < 1.0 && (a4.height - 841.9).abs() < 1.0,
        "{a4:?}"
    );
    let landscape = doc.page_size(7);
    assert!(landscape.width > landscape.height, "{landscape:?}");
    let letter = doc.page_size(23);
    assert_eq!((letter.width, letter.height), (612.0, 792.0));
}

fn render(
    doc: &mut dyn Document,
    page: usize,
    size: (u32, u32),
    rect: RectPx,
    filter: PageFilter,
) -> document::Bitmap {
    doc.render(&RenderRequest {
        page,
        page_px: size,
        rect,
        filter,
    })
    .unwrap()
}

fn tiles_match_the_whole_page(doc: &mut dyn Document) {
    for (page, (w, h)) in [
        (0usize, (2000u32, 2828u32)),
        (7, (3100, 2190)),
        (3, (1210, 1711)),
    ] {
        let whole = render(doc, page, (w, h), RectPx::new(0, 0, w, h), PageFilter::None);
        let (cols, rows) = tiles::grid(w, h);
        for row in 0..rows {
            for col in 0..cols {
                let rect = tiles::tile_rect(w, h, col, row);
                let tile = render(doc, page, (w, h), rect, PageFilter::None);
                assert_same_region(&whole, &tile, rect, 2);
            }
        }
        let ink = whole
            .pixels
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|p| p[0] < 128)
            .count();
        assert!(ink > 1000, "page {page} looks blank");
    }
}

fn filters_apply(doc: &mut dyn Document) {
    let rect = RectPx::new(0, 0, 60, 60);
    let plain = render(doc, 0, (600, 849), rect, PageFilter::None);
    let dark = render(doc, 0, (600, 849), rect, PageFilter::Invert);
    // The top-left corner is blank paper: white, then black once inverted.
    assert_eq!(&plain.pixels[..4], &[255, 255, 255, 255]);
    assert_eq!(&dark.pixels[..4], &[0, 0, 0, 255]);
}

fn search_and_highlights(doc: &mut dyn Document) {
    let hits = doc.search(4, "MARKER5").unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].matched, "marker5");
    assert!(hits[0].after.starts_with(' ') && hits[0].after.len() <= 40);
    match hits[0].target {
        e_reader_core::view::Anchor::Fixed { page, frac } => {
            assert_eq!(page, 4);
            assert!(frac > 0.1 && frac < 0.3, "{frac}");
        }
        other => panic!("{other:?}"),
    }
    assert!(doc.search(4, "marker6").unwrap().is_empty());
    let rects = doc.highlights(4, "marker5").unwrap();
    assert!(!rects.is_empty());
    for r in rects {
        assert!(
            0.0 <= r.x0 && r.x0 < r.x1 && r.x1 <= 1.0 && 0.0 <= r.y0 && r.y0 < r.y1 && r.y1 <= 1.0,
            "{r:?}"
        );
    }
}

fn passwords(ctx: &mut OpenContext, dir: &std::path::Path) {
    let path = dir.join("locked.pdf");
    testkit::write_encrypted_pdf(&path, "secret").unwrap();
    assert!(matches!(
        document::open(&path, ctx, None),
        Err(DocError::PasswordRequired)
    ));
    assert!(matches!(
        document::open(&path, ctx, Some("nope")),
        Err(DocError::PasswordIncorrect)
    ));
    let doc = document::open(&path, ctx, Some("secret")).unwrap();
    assert_eq!(doc.page_count(), 1);
}

fn broken_files(ctx: &mut OpenContext, dir: &std::path::Path) {
    let valid = dir.join("valid.cbz");
    testkit::write_cbz(&valid, 2, false).unwrap();
    for path in testkit::write_corrupt_files(&dir.join("corrupt"), &valid).unwrap() {
        let result = document::open(&path, ctx, None);
        assert!(result.is_err(), "{} opened", path.display());
    }
    let missing = document::open(&dir.join("missing.pdf"), ctx, None);
    assert!(matches!(missing, Err(DocError::NotFound)));
}
