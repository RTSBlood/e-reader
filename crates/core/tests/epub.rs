//! EPUB books: pagination invariants, stable anchors, search, rendering.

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
    let e_reader_core::view::ReflowMap { starts, lengths } = doc.page_starts().unwrap();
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
