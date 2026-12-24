//! EPUB books: pagination invariants, stable anchors, search, rendering.

mod common;

use e_reader_core::document::{self, Document, LayoutParams, OpenContext, RenderRequest};
use e_reader_core::filters::PageFilter;
use e_reader_core::geometry::RectPx;
use e_reader_core::settings::EpubFont;
use e_reader_core::testkit;
use e_reader_core::view::Anchor;
use std::time::{Duration, Instant};

fn params(font_size: f32, scroll: bool) -> LayoutParams {
    LayoutParams {
        scroll,
        width: 420.0,
        height: 640.0,
        font: EpubFont::Literata,
        font_size,
        line_height: 1.5,
        margin: 24.0,
        justify: false,
        scale: 1.0,
    }
}

fn open(dir: &std::path::Path) -> Box<dyn Document> {
    let path = dir.join("book.epub");
    testkit::write_epub(&path, 12).unwrap();
    let mut ctx = OpenContext::new(Vec::new(), dir.join("cache"));
    document::open(&path, &mut ctx, None).unwrap()
}

fn layout(doc: &mut dyn Document, params: &LayoutParams) {
    doc.relayout(params).unwrap();
    while doc
        .layout_step(Instant::now() + Duration::from_millis(30))
        .is_some()
    {}
}

#[test]
fn paginates_every_chapter_on_new_pages() {
    let dir = tempfile::tempdir().unwrap();
    let mut doc = open(dir.path());
    assert!(doc.info().caps.reflowable && !doc.info().caps.zoom);
    assert_eq!(doc.info().title.as_deref(), Some("Demo book"));
    assert_eq!(doc.section_count(), 12);
    layout(doc.as_mut(), &params(18.0, false));
    let e_reader_core::view::ReflowMap {
        starts, lengths, ..
    } = doc.page_starts().unwrap();
    assert!(doc.page_count() > 24, "{} pages", doc.page_count());
    assert_eq!(starts.len(), doc.page_count());
    // Chapters in order, each starting at its first character on a new page.
    for section in 0..12u32 {
        let first = starts.iter().position(|s| s.0 == section).unwrap();
        assert_eq!(
            starts[first].1, 0,
            "chapter {section} does not start a page"
        );
    }
    assert!(starts.windows(2).all(|w| w[0] < w[1]), "pages out of order");
    assert!(lengths.iter().all(|&l| l > 1000));
    // Every page has the size of the reading area.
    assert!((0..doc.page_count()).all(|p| doc.page_size(p).height == 640.0));

    // Scroll mode: one tall page per chapter.
    layout(doc.as_mut(), &params(18.0, true));
    assert_eq!(doc.page_count(), 12);
    assert!(doc.page_size(0).height > 1500.0);
}

#[test]
fn no_line_is_lost_duplicated_or_too_low() {
    use e_reader_core::document::epub::{html, layout as epub_layout};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("b.epub");
    testkit::write_epub(&path, 2).unwrap();
    let mut zip = zip::ZipArchive::new(std::fs::File::open(&path).unwrap()).unwrap();
    let mut chapter_html = String::new();
    std::io::Read::read_to_string(
        &mut zip.by_name("OEBPS/text/chapter2.xhtml").unwrap(),
        &mut chapter_html,
    )
    .unwrap();
    let chapter = html::parse_chapter(&chapter_html, "OEBPS/text/chapter2.xhtml");
    let mut fonts = epub_layout::font_system();
    for size in [14.0, 18.0, 28.0] {
        let p = params(size, false);
        let mut setter = epub_layout::Typesetter {
            fonts: &mut fonts,
            params: &p,
        };
        let shaped: Vec<_> = chapter
            .blocks
            .iter()
            .map(|b| setter.shape(b, |_| Some((400, 300))))
            .collect();
        let pages = epub_layout::paginate(1, &chapter, &shaped, &p);
        let mut seen = Vec::new();
        for page in &pages {
            for segment in &page.segments {
                let block = &shaped[segment.block as usize];
                for line in segment.first_line..segment.first_line + segment.lines {
                    seen.push((segment.block, line));
                    let (top, height, _) = block.lines[line as usize];
                    let bottom = segment.y + top + height;
                    assert!(
                        bottom <= p.height - p.margin + 0.5 || segment.lines == 1,
                        "line below the page at size {size}"
                    );
                }
            }
            // A heading never ends a page.
            let last = page.segments.last().unwrap();
            let is_heading = matches!(
                chapter.blocks[last.block as usize].kind,
                html::BlockKind::Heading(_)
            );
            assert!(
                !is_heading || std::ptr::eq(page, pages.last().unwrap()),
                "heading at the end of a page"
            );
        }
        let expected: Vec<(u32, u32)> = shaped
            .iter()
            .enumerate()
            .flat_map(|(b, s)| (0..s.lines.len() as u32).map(move |l| (b as u32, l)))
            .collect();
        assert_eq!(
            seen, expected,
            "lines lost, duplicated or reordered at size {size}"
        );
    }
}

#[test]
fn anchors_survive_a_change_of_text_size() {
    let dir = tempfile::tempdir().unwrap();
    let mut doc = open(dir.path());
    layout(doc.as_mut(), &params(18.0, false));
    let positions = [(0u32, 0u32), (3, 1200), (7, 2500), (11, 40)];
    for &(section, offset) in &positions {
        let anchor = Anchor::Reflow { section, offset };
        let (page, frac) = doc.resolve(&anchor);
        match doc.anchor_at(page, frac) {
            Anchor::Reflow {
                section: s,
                offset: o,
            } => {
                assert_eq!(s, section);
                assert!(o.abs_diff(offset) <= 2, "{offset} came back as {o}");
            }
            other => panic!("{other:?}"),
        }
    }
    let before: Vec<usize> = positions
        .iter()
        .map(|&(s, o)| {
            doc.resolve(&Anchor::Reflow {
                section: s,
                offset: o,
            })
            .0
        })
        .collect();
    layout(doc.as_mut(), &params(26.0, false));
    for (i, &(section, offset)) in positions.iter().enumerate() {
        let (page, frac) = doc.resolve(&Anchor::Reflow { section, offset });
        let Anchor::Reflow {
            section: s,
            offset: o,
        } = doc.anchor_at(page, frac)
        else {
            panic!()
        };
        assert_eq!(s, section);
        assert!(o.abs_diff(offset) <= 2);
        assert!(
            page >= before[i],
            "bigger text cannot move a position to an earlier page"
        );
    }
    let progress = doc.progress(&Anchor::Reflow {
        section: 11,
        offset: 40,
    });
    assert!(progress > 0.85 && progress < 1.0, "{progress}");
}

#[test]
fn searches_outlines_and_renders() {
    let dir = tempfile::tempdir().unwrap();
    let mut doc = open(dir.path());
    layout(doc.as_mut(), &params(18.0, false));
    let hits = doc.search(4, "NEEDLE5").unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].matched, "needle5");
    let Anchor::Reflow { section, .. } = hits[0].target else {
        panic!()
    };
    assert_eq!(section, 4);
    assert_eq!(doc.resolve(&hits[0].target).0, hits[0].page);

    let outline = doc.outline().unwrap();
    assert_eq!(outline.len(), 24);
    assert_eq!(outline[1].level, 1);
    assert!(matches!(outline[1].target, Anchor::Reflow { section: 0, offset } if offset > 0));

    let (w, h) = (840u32, 1280u32);
    for filter in [PageFilter::None, PageFilter::Invert] {
        let page = doc
            .render(&RenderRequest {
                page: 0,
                page_px: (w, h),
                rect: RectPx::new(0, 0, w, h),
                filter,
            })
            .unwrap();
        let paper = page.pixels[0];
        let ink = page
            .pixels
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|p| p[0].abs_diff(paper) > 100)
            .count();
        assert!(ink > 2000, "page looks blank with {filter:?}");
    }
    let cover = doc.cover(300, 450).unwrap();
    assert_eq!((cover.width, cover.height), (300, 450));
}

/// Opens an EPUB made of `chapters` (XHTML bodies) and paginates it.
fn book_of(
    dir: &std::path::Path,
    chapters: &[&str],
    files: &[(&str, &[u8])],
    params: &LayoutParams,
) -> Box<dyn Document> {
    let path = dir.join("made.epub");
    testkit::write_epub_of(&path, chapters, files).unwrap();
    let mut ctx = OpenContext::new(Vec::new(), dir.join("cache"));
    let mut doc = document::open(&path, &mut ctx, None).unwrap();
    layout(doc.as_mut(), params);
    doc
}

/// A page drawn at one pixel per unit.
fn draw(doc: &mut dyn Document, page: usize) -> document::Bitmap {
    let size = doc.page_size(page);
    let (w, h) = (size.width as u32, size.height.round() as u32);
    doc.render(&RenderRequest {
        page,
        page_px: (w, h),
        rect: RectPx::new(0, 0, w, h),
        filter: PageFilter::None,
    })
    .unwrap()
}

fn dark(page: &document::Bitmap, x: u32, y: u32) -> bool {
    page.pixels[((y * page.width + x) * 4) as usize] < 128
}

#[test]
fn a_search_goes_to_the_match_whatever_the_spaces() {
    let dir = tempfile::tempdir().unwrap();
    let text = format!(
        "<p>Il ne savait pas\u{a0}! {}</p><p>Pourquoi pas\u{a0}? Parce\u{202f}que</p>",
        "mot ".repeat(3000)
    );
    let mut doc = book_of(dir.path(), &["<p>a</p>", &text], &[], &params(18.0, false));
    let hits = doc.search(1, "pas ?").unwrap();
    assert_eq!(hits.len(), 1);
    let Anchor::Reflow { section, offset } = hits[0].target else {
        panic!()
    };
    assert_eq!(section, 1);
    assert!(offset > 12_000, "{offset}");
    assert_eq!(hits[0].page, doc.page_count() - 1);
    // The same word twice: each hit has its own place.
    let offsets: Vec<_> = doc
        .search(1, "pas")
        .unwrap()
        .iter()
        .map(|h| h.page)
        .collect();
    assert_eq!(offsets, [1, doc.page_count() - 1]);
}

#[test]
fn a_word_wider_than_the_page_is_broken() {
    let dir = tempfile::tempdir().unwrap();
    let text = format!(
        "<h1>Avertissementsanscoupure</h1><p>{}</p><ul><li>{}</li></ul>",
        "m".repeat(200),
        "w".repeat(200)
    );
    let mut doc = book_of(dir.path(), &[&text], &[], &params(32.0, false));
    let page = draw(doc.as_mut(), 0);
    let margin = 24;
    for y in 0..page.height {
        for x in page.width - margin + 2..page.width {
            assert!(!dark(&page, x, y), "ink in the margin at {x},{y}");
        }
    }
}

#[test]
fn jumps_follow_the_layout_in_scroll_mode() {
    let dir = tempfile::tempdir().unwrap();
    let mut picture = Vec::new();
    image::RgbImage::from_pixel(300, 500, image::Rgb([250, 250, 250]))
        .write_to(
            &mut std::io::Cursor::new(&mut picture),
            image::ImageFormat::Png,
        )
        .unwrap();
    // The case of the name is wrong, as in some books.
    let text = format!(
        "{}<h1>MMMM</h1>{}",
        r#"<img src="Picture.png"/>"#.repeat(4),
        "<p>Some text after the title.</p>".repeat(30)
    );
    let mut doc = book_of(
        dir.path(),
        &[&text],
        &[("picture.PNG", &picture)],
        &params(18.0, true),
    );
    let page = draw(doc.as_mut(), 0);
    let first_ink = (0..page.height)
        .find(|&y| (0..page.width).any(|x| dark(&page, x, y)))
        .unwrap();
    assert!(first_ink > 2000, "the pictures are missing: {first_ink}");
    let hit = doc.search(0, "MMMM").unwrap().remove(0);
    let (_, frac) = doc.resolve(&hit.target);
    let y = frac * page.height as f32;
    assert!(
        (first_ink as f32 - y) > 0.0 && (first_ink as f32 - y) < 40.0,
        "the title is at {first_ink}, the jump goes to {y}"
    );
    let Anchor::Reflow { offset, .. } = doc.anchor_at(0, frac) else {
        panic!()
    };
    let Anchor::Reflow { offset: wanted, .. } = hit.target else {
        panic!()
    };
    assert!(offset.abs_diff(wanted) <= 1);
}

#[test]
fn tiles_of_a_long_chapter_match_the_whole_page() {
    let dir = tempfile::tempdir().unwrap();
    let mut doc = open(dir.path());
    layout(doc.as_mut(), &params(18.0, true));
    let whole = draw(doc.as_mut(), 1);
    let (w, h) = (whole.width, whole.height);
    for top in (0..h).step_by(377) {
        let rect = RectPx::new(0, top, w, 377.min(h - top));
        let tile = doc
            .render(&RenderRequest {
                page: 1,
                page_px: (w, h),
                rect,
                filter: PageFilter::None,
            })
            .unwrap();
        common::assert_same_region(&whole, &tile, rect, 0);
    }
}

#[test]
fn a_layout_is_saved_and_asked_for_once() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("made.epub");
    testkit::write_epub_of(&path, &["<p>one</p>"], &[]).unwrap();
    let saved = || std::fs::read_dir(dir.path().join("cache/layout")).map_or(0, |d| d.count());
    let mut ctx = OpenContext::new(Vec::new(), dir.path().join("cache"));
    let mut doc = document::open(&path, &mut ctx, None).unwrap();
    layout(doc.as_mut(), &params(18.0, false));
    assert_eq!(saved(), 1);
    // Asking again for the same layout keeps the pages.
    assert!(!doc.relayout(&params(18.0, false)).unwrap());
    assert_eq!(doc.page_count(), 1);
}

/// Run with `cargo test --release -- --ignored` to measure the speed of pagination.
#[test]
#[ignore]
fn layout_speed() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("big.epub");
    testkit::write_epub(&path, 60).unwrap();
    let mut ctx = OpenContext::new(Vec::new(), dir.path().join("cache"));
    let mut doc = document::open(&path, &mut ctx, None).unwrap();
    // Load the fonts first: that cost is paid once per run, not per book.
    layout(doc.as_mut(), &params(18.0, false));
    let start = Instant::now();
    layout(doc.as_mut(), &params(19.0, false));
    let chars: u32 = doc.page_starts().unwrap().lengths.iter().sum();
    let rate = f64::from(chars) / start.elapsed().as_secs_f64();
    println!("layout: {chars} characters, {:.0} characters/s", rate);
    assert!(rate > 300_000.0, "{rate:.0} characters/s");
}
