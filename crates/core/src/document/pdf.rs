//! PDF documents, rendered by PDFium.
//!
//! PDFium is not thread-safe: the engine is bound once per process, by the
//! thread that will make every call (the document thread), and leaked so
//! that documents and pages can borrow it for `'static`.

use super::{
    Bitmap, Capabilities, DocError, DocInfo, Document, Format, OutlineItem, RenderRequest,
    SearchHit,
};
use crate::cache::{LruCache, budgets};
use crate::filters;
use crate::geometry::{PageSize, RectNorm, RectPx};
use crate::view::Anchor;
use pdfium_render::prelude::*;
use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

static BOUND: AtomicBool = AtomicBool::new(false);

thread_local! {
    static ENGINE: Cell<Option<&'static Pdfium>> = const { Cell::new(None) };
}

/// Pages kept open so that consecutive tiles do not parse the page again.
const OPEN_PAGES: usize = 3;

/// Most outline entries read, against hostile documents.
const MAX_OUTLINE: usize = 5000;
const MAX_OUTLINE_DEPTH: u32 = 32;
/// Characters of context on each side of a search hit.
const EXCERPT: usize = 40;
const A4: PageSize = PageSize {
    width: 595.0,
    height: 842.0,
    exact: true,
};

/// A full-width band of a rendered page: page, page size, top and height.
type StripKey = (usize, u32, u32, u32, u32);

/// Handle to the PDFium library, valid on the thread that loaded it.
#[derive(Clone, Copy)]
pub struct PdfEngine {
    pdfium: &'static Pdfium,
}

impl std::fmt::Debug for PdfEngine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("PdfEngine")
    }
}

impl PdfEngine {
    /// Binds the first library of `candidates` that loads; an empty path
    /// means the library of the system. Calling it again on the same thread
    /// returns the same engine.
    pub fn load(candidates: &[PathBuf]) -> Result<PdfEngine, DocError> {
        if let Some(pdfium) = ENGINE.get() {
            return Ok(PdfEngine { pdfium });
        }
        if BOUND.load(Ordering::SeqCst) {
            log::error!("the PDF engine belongs to another thread");
            return Err(DocError::EngineMissing);
        }
        for candidate in candidates {
            let bindings = if candidate.as_os_str().is_empty() {
                Pdfium::bind_to_system_library()
            } else {
                Pdfium::bind_to_library(candidate)
            };
            match bindings {
                Ok(bindings) => {
                    BOUND.store(true, Ordering::SeqCst);
                    let pdfium: &'static Pdfium = Box::leak(Box::new(Pdfium::new(bindings)));
                    ENGINE.set(Some(pdfium));
                    log::debug!("PDF engine loaded from {}", candidate.display());
                    return Ok(PdfEngine { pdfium });
                }
                Err(err) => log::debug!("no PDF engine at {}: {err}", candidate.display()),
            }
        }
        log::warn!("no PDF engine found");
        Err(DocError::EngineMissing)
    }

    /// Where to look for PDFium on desktop: `EREADER_PDFIUM_DIR`, the folder
    /// of the executable, `vendor/pdfium/<platform>/` in the current folder
    /// or one of its parents, then the system library.
    pub fn desktop_candidates() -> Vec<PathBuf> {
        let mut dirs = Vec::new();
        if let Some(dir) = std::env::var_os("EREADER_PDFIUM_DIR") {
            dirs.push(PathBuf::from(dir));
        }
        if let Some(dir) = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(Path::to_path_buf))
        {
            dirs.push(dir);
        }
        let platform = if cfg!(windows) {
            "windows-x64"
        } else {
            "linux-x64"
        };
        if let Ok(cwd) = std::env::current_dir() {
            for dir in cwd.ancestors() {
                dirs.push(dir.join("vendor").join("pdfium").join(platform));
            }
        }
        let mut candidates: Vec<PathBuf> = dirs
            .iter()
            .map(Pdfium::pdfium_platform_library_name_at_path)
            .filter(|path| path.is_file())
            .collect();
        candidates.push(PathBuf::new());
        candidates
    }

    /// Creates an empty document, for generated test files.
    pub fn create_document(&self) -> Result<PdfDocument<'static>, PdfiumError> {
        self.pdfium.create_new_pdf()
    }
}

pub struct PdfDoc {
    // Declared before `document` so that pages are closed first.
    open_pages: Vec<(usize, PdfPage<'static>)>,
    document: PdfDocument<'static>,
    info: DocInfo,
    sizes: Vec<PageSize>,
    /// Rendered bands, shared by the tiles of one row.
    strips: LruCache<StripKey, std::sync::Arc<Vec<u8>>>,
}

impl PdfDoc {
    pub fn open(
        engine: PdfEngine,
        path: &Path,
        password: Option<&str>,
    ) -> Result<PdfDoc, DocError> {
        let document = engine
            .pdfium
            .load_pdf_from_file(path, password)
            .map_err(|err| map_error(err, password.is_some()))?;
        let pages = document.pages();
        let mut sizes = Vec::with_capacity(usize::try_from(pages.len()).unwrap_or(0));
        let mut last = None;
        for index in pages.as_range() {
            // A page that cannot be read (truncated file) takes the size of
            // the one before it, and shows an error in its place.
            if let Ok(rect) = pages.page_size(index) {
                last =
                    Some(PageSize::new(rect.width().value, rect.height().value, true).sanitized());
            }
            sizes.push(last.unwrap_or(A4));
        }
        if last.is_none() {
            return Err(DocError::corrupt("no readable page"));
        }
        let meta = |tag| {
            document
                .metadata()
                .get(tag)
                .map(|m| m.value().trim().to_string())
                .filter(|v| !v.is_empty())
        };
        let info = DocInfo {
            format: Format::Pdf,
            title: meta(PdfDocumentMetadataTagType::Title),
            author: meta(PdfDocumentMetadataTagType::Author),
            caps: Capabilities {
                outline: true,
                search: true,
                zoom: true,
                reflowable: false,
            },
        };
        Ok(PdfDoc {
            open_pages: Vec::new(),
            document,
            info,
            sizes,
            strips: LruCache::new(budgets::SOURCES),
        })
    }

    fn page(&mut self, index: usize) -> Result<&PdfPage<'static>, DocError> {
        if let Some(pos) = self.open_pages.iter().position(|(i, _)| *i == index) {
            let entry = self.open_pages.remove(pos);
            self.open_pages.push(entry);
        } else {
            let page_index =
                PdfPageIndex::try_from(index).map_err(|_| DocError::corrupt("page index"))?;
            let page = self
                .document
                .pages()
                .get(page_index)
                .map_err(DocError::corrupt)?;
            if self.open_pages.len() >= OPEN_PAGES {
                self.open_pages.remove(0);
            }
            self.open_pages.push((index, page));
        }
        match self.open_pages.last() {
            Some((_, page)) => Ok(page),
            None => Err(DocError::corrupt("page cache")),
        }
    }
}

fn map_error(err: PdfiumError, had_password: bool) -> DocError {
    match err {
        PdfiumError::PdfiumLibraryInternalError(PdfiumInternalError::PasswordError) => {
            if had_password {
                DocError::PasswordIncorrect
            } else {
                DocError::PasswordRequired
            }
        }
        PdfiumError::PdfiumLibraryInternalError(PdfiumInternalError::SecurityError) => {
            DocError::Drm
        }
        PdfiumError::PdfiumLibraryInternalError(PdfiumInternalError::FileError) => {
            DocError::NotFound
        }
        PdfiumError::IoError(err) => DocError::from(err),
        other => DocError::corrupt(other),
    }
}

/// Converts a pixel count to PDFium's signed type, refusing absurd sizes.
fn pixels(value: u32) -> Result<Pixels, DocError> {
    Pixels::try_from(value).map_err(|_| DocError::TooLarge)
}

impl Document for PdfDoc {
    fn info(&self) -> &DocInfo {
        &self.info
    }

    fn page_count(&self) -> usize {
        self.sizes.len()
    }

    fn page_size(&self, page: usize) -> PageSize {
        self.sizes
            .get(page)
            .copied()
            .unwrap_or(PageSize::new(1.0, 1.0, false))
    }

    fn render(&mut self, req: &RenderRequest) -> Result<Bitmap, DocError> {
        let rect = req.rect;
        let (page_w, page_h) = req.page_px;
        if rect.width == 0 || rect.height == 0 || rect.right() > page_w || rect.bottom() > page_h {
            return Err(DocError::corrupt("tile outside of the page"));
        }
        // PDFium rasterizes text identically for any vertical offset of the
        // origin, but not for horizontal ones: render the full-width band of
        // the tile's row, then cut the tile out of it.
        let key = (req.page, page_w, page_h, rect.y, rect.height);
        let strip = match self.strips.get(&key) {
            Some(strip) => strip.clone(),
            None => {
                let strip = std::sync::Arc::new(self.render_band(
                    req.page,
                    req.page_px,
                    rect.y,
                    rect.height,
                )?);
                self.strips.insert(key, strip.clone(), strip.len());
                strip
            }
        };
        let row_bytes = page_w as usize * 4;
        let mut pixels = Vec::with_capacity(rect.area() as usize * 4);
        for y in 0..rect.height as usize {
            let start = y * row_bytes + rect.x as usize * 4;
            pixels.extend_from_slice(&strip[start..start + rect.width as usize * 4]);
        }
        filters::apply(req.filter, &mut pixels);
        Ok(Bitmap {
            width: rect.width,
            height: rect.height,
            pixels,
        })
    }

    fn outline(&mut self) -> Result<Vec<OutlineItem>, DocError> {
        let mut items = Vec::new();
        let root = self.document.bookmarks().root();
        let mut left = MAX_OUTLINE;
        self.outline_level(root, 0, &mut left, &mut items);
        Ok(items)
    }

    fn search(&mut self, section: usize, query: &str) -> Result<Vec<SearchHit>, DocError> {
        let page = self.page(section)?;
        let text = page.text().map_err(DocError::corrupt)?;
        let matches = super::find_in_text(&text.inside_rect(everywhere()), query, EXCERPT);
        if matches.is_empty() {
            return Ok(Vec::new());
        }
        let bounds = match_bounds(page, &text, query);
        Ok(matches
            .into_iter()
            .enumerate()
            .map(|(i, found)| {
                // The top of the n-th match found by PDFium positions the hit.
                let frac = bounds
                    .get(i)
                    .and_then(|rects| rects.iter().map(|r| r.y0).reduce(f32::min))
                    .map_or(0.0, |top| top.clamp(0.0, 1.0));
                SearchHit {
                    page: section,
                    target: Anchor::Fixed {
                        page: section as u32,
                        frac,
                    },
                    before: found.before,
                    matched: found.matched,
                    after: found.after,
                }
            })
            .collect())
    }

    fn highlights(&mut self, page: usize, query: &str) -> Result<Vec<RectNorm>, DocError> {
        let page = self.page(page)?;
        let text = page.text().map_err(DocError::corrupt)?;
        Ok(match_bounds(page, &text, query)
            .into_iter()
            .flatten()
            // Text cut off by the crop box is not on the page.
            .filter(|r| r.x1 > 0.0 && r.y1 > 0.0 && r.x0 < 1.0 && r.y0 < 1.0)
            .map(|r| RectNorm {
                x0: r.x0.max(0.0),
                y0: r.y0.max(0.0),
                x1: r.x1.min(1.0),
                y1: r.y1.min(1.0),
            })
            .collect())
    }
}

/// A rectangle around any text: a page may be rotated, cropped, or have its
/// origin anywhere, which its size does not tell.
fn everywhere() -> PdfRect {
    const FAR: f32 = 1.0e6;
    PdfRect::new_from_values(-FAR, -FAR, FAR, FAR)
}

/// Bounds of every match of `query` on `page` as fractions of the displayed
/// page (PDFium search, case-insensitive).
fn match_bounds(page: &PdfPage<'_>, text: &PdfPageText<'_>, query: &str) -> Vec<Vec<RectNorm>> {
    let Ok(search) = text.search(query.trim(), &PdfSearchOptions::new()) else {
        return Vec::new();
    };
    search
        .iter(PdfSearchDirection::SearchForward)
        .take(super::MAX_HITS)
        .map(|segments| {
            segments
                .iter()
                .filter_map(|s| displayed(page, &s.bounds()))
                .collect()
        })
        .collect()
}

/// A rectangle of the page's own coordinates as fractions of the page as it
/// is displayed, after its rotation and crop box.
fn displayed(page: &PdfPage<'_>, rect: &PdfRect) -> Option<RectNorm> {
    /// Side of the imaginary bitmap that PDFium converts to: fine enough for a highlight.
    const SIDE: Pixels = 20_000;
    let config = PdfRenderConfig::new().set_fixed_size(SIDE, SIDE);
    let corner = |x, y| {
        let (x, y) = page.points_to_pixels(x, y, &config).ok()?;
        Some((x as f32 / SIDE as f32, y as f32 / SIDE as f32))
    };
    let (ax, ay) = corner(rect.left(), rect.top())?;
    let (bx, by) = corner(rect.right(), rect.bottom())?;
    Some(RectNorm {
        x0: ax.min(bx),
        y0: ay.min(by),
        x1: ax.max(bx),
        y1: ay.max(by),
    })
}

impl PdfDoc {
    /// Reads a level of bookmarks and what is below. `left` counts the
    /// bookmarks still accepted, kept or not: in a hostile document they can
    /// point to each other in a circle.
    fn outline_level(
        &self,
        first: Option<PdfBookmark<'_>>,
        level: u32,
        left: &mut usize,
        out: &mut Vec<OutlineItem>,
    ) {
        let mut next = first;
        while let Some(bookmark) = next {
            if *left == 0 {
                return;
            }
            *left -= 1;
            let page = bookmark.destination().and_then(|d| d.page_index().ok());
            if let Some(page) = page {
                out.push(OutlineItem {
                    title: bookmark.title().unwrap_or_default().trim().to_string(),
                    level,
                    target: Anchor::Fixed {
                        page: u32::try_from(page).unwrap_or(0),
                        frac: 0.0,
                    },
                });
            }
            if level < MAX_OUTLINE_DEPTH {
                self.outline_level(bookmark.first_child(), level + 1, left, out);
            }
            next = bookmark.next_sibling();
        }
    }

    /// Renders rows `[top, top + height)` of the page drawn at `page_px`, as opaque RGBA.
    fn render_band(
        &mut self,
        page: usize,
        page_px: (u32, u32),
        top: u32,
        height: u32,
    ) -> Result<Vec<u8>, DocError> {
        let band = RectPx::new(0, top, page_px.0, height);
        let config = PdfRenderConfig::new()
            .set_fixed_size(pixels(page_px.0)?, pixels(page_px.1)?)
            .set_origin(0, -pixels(top)?)
            .set_format(PdfBitmapFormat::BGRA)
            .set_reverse_byte_order(true)
            .set_clear_color(PdfColor::WHITE)
            .render_annotations(true)
            .render_form_data(true)
            .use_lcd_text_rendering(false)
            .set_text_smoothing(true);
        let mut bitmap = PdfBitmap::empty(
            pixels(band.width)?,
            pixels(band.height)?,
            PdfBitmapFormat::BGRA,
        )
        .map_err(|_| DocError::TooLarge)?;
        self.page(page)?
            .render_into_bitmap_with_config(&mut bitmap, &config)
            .map_err(DocError::corrupt)?;
        let mut rgba = bitmap.as_rgba_bytes();
        if rgba.len() != band.area() as usize * 4 {
            return Err(DocError::corrupt("unexpected bitmap size"));
        }
        for pixel in rgba.as_chunks_mut::<4>().0 {
            pixel[3] = 255;
        }
        Ok(rgba)
    }
}
