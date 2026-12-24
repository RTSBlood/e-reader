//! EPUB books: reading the container ([`package`]), turning chapters into
//! styled blocks ([`html`]), laying them out and paginating them.

pub mod html;
pub mod layout;
pub mod package;
mod render;

use super::images;
use super::{
    Bitmap, Capabilities, DocError, DocInfo, Document, Format, LayoutParams, OutlineItem,
    RenderRequest, SearchHit,
};
use crate::cache::{LruCache, budgets};
use crate::geometry::{PageSize, RectNorm};
use crate::view::{Anchor, ReflowMap};
use html::{BlockKind, Chapter};
use layout::{PageMap, Shaped, Typesetter};
use package::Package;
use render::Canvas;
use std::cell::RefCell;
use std::fs::File;
use std::io::{BufReader, Read};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Instant;
use zip::ZipArchive;

/// Layout caches kept on disk.
const KEEP_LAYOUTS: usize = 20;
/// To raise with any change of the parsing, the typesetting or the
/// pagination: a page saved by another version would show the wrong lines.
const LAYOUT_VERSION: u32 = 2;
/// Memory taken by a typeset character, roughly.
const TYPESET_BYTES: usize = 360;
/// Characters of context on each side of a search hit.
const EXCERPT: usize = 40;

thread_local! {
    /// The fonts, loaded at the first EPUB by the document thread and kept.
    static FONTS: RefCell<Option<cosmic_text::FontSystem>> = const { RefCell::new(None) };
}

fn with_fonts<T>(f: impl FnOnce(&mut cosmic_text::FontSystem) -> T) -> T {
    FONTS.with(|fonts| {
        let mut fonts = fonts.borrow_mut();
        f(fonts.get_or_insert_with(layout::font_system))
    })
}

/// Errors reported while reading an EPUB.
#[derive(Debug, thiserror::Error)]
pub enum EpubError {
    /// The archive or one of its required documents is missing or malformed.
    #[error("corrupt EPUB: {0}")]
    Corrupt(String),
    /// The book content is encrypted with a DRM scheme.
    #[error("protected by DRM")]
    Drm,
}

impl From<EpubError> for DocError {
    fn from(err: EpubError) -> Self {
        match err {
            EpubError::Corrupt(message) => DocError::Corrupt(message),
            EpubError::Drm => DocError::Drm,
        }
    }
}

/// The layout being built, a chapter at a time.
struct Pending {
    next: usize,
    pages: Vec<PageMap>,
    lengths: Vec<u32>,
}

/// An image at its displayed size: path, width and height. Its pixels are
/// kept as `None` when it cannot be read.
type ImageKey = (String, u32, u32);

pub struct EpubDoc {
    zip: ZipArchive<BufReader<File>>,
    path: PathBuf,
    package: Package,
    info: DocInfo,
    id: String,
    layouts: PathBuf,
    params: Option<LayoutParams>,
    pages: Vec<PageMap>,
    /// Positions of the pages.
    map: ReflowMap,
    pending: Option<Pending>,
    /// A chapter could not be read since the book was opened.
    unreadable: bool,
    chapters: LruCache<usize, Rc<Chapter>>,
    /// Typeset blocks, by chapter and block.
    shaped: LruCache<(usize, usize), Rc<Shaped>>,
    images: LruCache<ImageKey, Option<Rc<Vec<u8>>>>,
    resizer: fast_image_resize::Resizer,
    outline: Option<Vec<OutlineItem>>,
    swash: cosmic_text::SwashCache,
}

pub fn open_epub(path: &Path, cache_dir: &Path) -> Result<EpubDoc, DocError> {
    let mut zip = ZipArchive::new(BufReader::new(File::open(path)?)).map_err(DocError::corrupt)?;
    let package = package::read_package(&mut zip)?;
    let info = DocInfo {
        format: Format::Epub,
        title: package.title.clone(),
        author: package.author.clone(),
        caps: Capabilities {
            outline: true,
            search: true,
            zoom: false,
            reflowable: true,
        },
    };
    Ok(EpubDoc {
        zip,
        path: path.to_path_buf(),
        info,
        id: crate::fingerprint::file_id(path)?,
        layouts: cache_dir.join("layout"),
        map: ReflowMap {
            lengths: vec![0; package.spine.len()],
            ..Default::default()
        },
        package,
        params: None,
        pages: Vec::new(),
        pending: None,
        unreadable: false,
        chapters: LruCache::new(2),
        shaped: LruCache::new(budgets::TYPESET),
        images: LruCache::new(budgets::SOURCES),
        resizer: fast_image_resize::Resizer::new(),
        outline: None,
        swash: cosmic_text::SwashCache::new(),
    })
}

/// Natural size of an image of the book, from its header.
fn image_size(zip: &mut ZipArchive<BufReader<File>>, path: &str) -> Option<(u32, u32)> {
    let head = read_entry(zip, path, images::HEAD_BYTES as u64)?;
    match images::header_size(&head) {
        Ok(size) => Some(size),
        Err(_) if head.len() >= images::HEAD_BYTES => {
            images::header_size(&read_entry(zip, path, MAX_IMAGE)?).ok()
        }
        Err(_) => None,
    }
}

/// Largest image file read.
const MAX_IMAGE: u64 = 64 * 1024 * 1024;

/// At most `max` bytes of an entry, whose name may have the wrong case.
fn read_entry(zip: &mut ZipArchive<BufReader<File>>, path: &str, max: u64) -> Option<Vec<u8>> {
    let index = package::find_entry(zip, path)?;
    let entry = zip.by_index(index).ok()?;
    let mut data = Vec::new();
    entry.take(max).read_to_end(&mut data).ok()?;
    Some(data)
}

impl EpubDoc {
    fn chapter(&mut self, section: usize) -> Rc<Chapter> {
        if let Some(chapter) = self.chapters.get(&section) {
            return chapter.clone();
        }
        let path = self.package.spine.get(section).cloned().unwrap_or_default();
        match package::read_text(&mut self.zip, &path) {
            Ok(html) => {
                let chapter = Rc::new(html::parse_chapter(&html, &path));
                self.chapters.insert(section, chapter.clone(), 1);
                chapter
            }
            Err(err) => {
                log::debug!("cannot read a chapter: {err}");
                self.unreadable = true;
                Rc::new(html::parse_chapter("", &path))
            }
        }
    }

    /// Typesets a chapter to paginate it. Only the positions of the lines
    /// are kept: the glyphs of a long chapter take hundreds of megabytes.
    fn typeset(&mut self, chapter: &Chapter, params: &LayoutParams) -> Vec<Shaped> {
        let zip = &mut self.zip;
        with_fonts(|fonts| {
            let mut setter = Typesetter { fonts, params };
            chapter
                .blocks
                .iter()
                .map(|block| {
                    let mut shaped = setter.shape(block, |path| image_size(zip, path));
                    shaped.buffer = None;
                    shaped.line_chars = Vec::new();
                    shaped
                })
                .collect()
        })
    }

    /// A typeset block of a chapter, from the cache if it was drawn lately.
    fn shaped(
        &mut self,
        section: usize,
        index: usize,
        block: &html::Block,
        params: &LayoutParams,
    ) -> Rc<Shaped> {
        if let Some(shaped) = self.shaped.get(&(section, index)) {
            return shaped.clone();
        }
        let zip = &mut self.zip;
        let shaped = Rc::new(with_fonts(|fonts| {
            Typesetter { fonts, params }.shape(block, |path| image_size(zip, path))
        }));
        let chars: usize = block.spans.iter().map(|s| s.text.len()).sum();
        self.shaped.insert(
            (section, index),
            shaped.clone(),
            (chars + 1) * TYPESET_BYTES,
        );
        shaped
    }

    /// The pixels of an image at its displayed size. Every tile of a page
    /// asks for them: decoding is much slower than drawing.
    fn image(&mut self, path: &str, width: u32, height: u32) -> Option<Rc<Vec<u8>>> {
        let key = (path.to_owned(), width, height);
        if let Some(image) = self.images.get(&key) {
            return image.clone();
        }
        let image = read_entry(&mut self.zip, path, MAX_IMAGE)
            .and_then(|bytes| images::decode_scaled(&bytes, width, height, &mut self.resizer).ok())
            .map(Rc::new);
        let size = image.as_ref().map_or(0, |pixels| pixels.len());
        self.images.insert(key, image.clone(), size);
        image
    }

    fn layout_file(&self, params: &LayoutParams) -> PathBuf {
        let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
        for byte in format!("{LAYOUT_VERSION} {params:?}").bytes() {
            hash = (hash ^ u64::from(byte)).wrapping_mul(0x100_0000_01b3);
        }
        self.layouts.join(format!("{}-{hash:016x}.json", self.id))
    }

    fn save_layout(&self) {
        let Some(params) = &self.params else { return };
        // A chapter missing because the storage went away is not missing for good.
        if self.unreadable
            && crate::fingerprint::file_id(&self.path).ok().as_deref() != Some(&self.id)
        {
            return;
        }
        let bytes = serde_json::to_vec(&(&self.pages, &self.map.lengths)).unwrap_or_default();
        if let Err(err) = crate::storage::write_atomic(&self.layout_file(params), &bytes) {
            log::warn!("cannot save a layout: {err}");
            return;
        }
        // Keeps the most recent layouts only.
        let Ok(entries) = std::fs::read_dir(&self.layouts) else {
            return;
        };
        let mut files: Vec<(std::time::SystemTime, PathBuf)> = entries
            .flatten()
            .map(|e| {
                (
                    e.metadata()
                        .and_then(|m| m.modified())
                        .unwrap_or(std::time::UNIX_EPOCH),
                    e.path(),
                )
            })
            .collect();
        files.sort_by_key(|f| std::cmp::Reverse(f.0));
        for (_, file) in files.into_iter().skip(KEEP_LAYOUTS) {
            let _ = std::fs::remove_file(file);
        }
    }

    /// Replaces the pages by a finished layout.
    fn set_pages(&mut self, pages: Vec<PageMap>, lengths: Vec<u32>) {
        let scroll = self.params.as_ref().is_some_and(|p| p.scroll);
        self.map = ReflowMap {
            starts: pages.iter().map(|p| (p.section, p.start)).collect(),
            lengths,
            stops: if scroll {
                pages
                    .iter()
                    .map(|p| {
                        let height = p.height.max(1.0);
                        p.segments.iter().map(|s| (s.start, s.y / height)).collect()
                    })
                    .collect()
            } else {
                Vec::new()
            },
        };
        self.pages = pages;
        self.pending = None;
    }
}

impl Document for EpubDoc {
    fn info(&self) -> &DocInfo {
        &self.info
    }

    fn page_count(&self) -> usize {
        self.pages.len()
    }

    fn page_size(&self, page: usize) -> PageSize {
        let width = self.params.as_ref().map_or(1.0, |p| p.width);
        let height = self.pages.get(page).map_or(1.0, |p| p.height);
        PageSize::new(width, height, true)
    }

    fn relayout(&mut self, params: &LayoutParams) -> Result<bool, DocError> {
        if self.params.as_ref() == Some(params) {
            // Done already, or in progress: `layout_step` goes on.
            return Ok(false);
        }
        self.params = Some(params.clone());
        self.shaped.clear();
        let cached = std::fs::read(self.layout_file(params))
            .ok()
            .and_then(|bytes| serde_json::from_slice::<(Vec<PageMap>, Vec<u32>)>(&bytes).ok())
            .filter(|(pages, lengths)| {
                !pages.is_empty() && lengths.len() == self.package.spine.len()
            });
        match cached {
            Some((pages, lengths)) => self.set_pages(pages, lengths),
            None => {
                self.pending = Some(Pending {
                    next: 0,
                    pages: Vec::new(),
                    lengths: vec![0; self.package.spine.len()],
                })
            }
        }
        Ok(true)
    }

    fn layout_step(&mut self, deadline: Instant) -> Option<f32> {
        let params = self.params.clone()?;
        let total = self.package.spine.len();
        let mut pending = self.pending.take()?;
        while pending.next < total {
            let chapter = self.chapter(pending.next);
            let shaped = self.typeset(&chapter, &params);
            pending.lengths[pending.next] = chapter.text.chars().count() as u32;
            pending.pages.extend(layout::paginate(
                pending.next as u32,
                &chapter,
                &shaped,
                &params,
            ));
            pending.next += 1;
            if Instant::now() >= deadline && pending.next < total {
                let done = pending.next as f32 / total as f32;
                self.pending = Some(pending);
                return Some(done);
            }
        }
        self.set_pages(pending.pages, pending.lengths);
        self.save_layout();
        None
    }

    fn render(&mut self, req: &RenderRequest) -> Result<Bitmap, DocError> {
        let params = self.params.clone().ok_or(DocError::corrupt("no layout"))?;
        let page = self
            .pages
            .get(req.page)
            .cloned()
            .ok_or(DocError::corrupt("page index"))?;
        let scale = req.page_px.0 as f32 / params.width.max(1.0);
        let section = page.section as usize;
        let chapter = self.chapter(section);
        let mut canvas = Canvas::new(req.rect, scale, req.filter);
        // What the tile shows, in the units of the page. Glyphs can stick out of their line.
        let overhang = 2.0 * params.font_size;
        let tile_top = req.rect.y as f32 / scale - overhang;
        let tile_bottom = req.rect.bottom() as f32 / scale + overhang;
        for segment in &page.segments {
            if segment.y + segment.height < tile_top || segment.y > tile_bottom {
                continue;
            }
            let index = segment.block as usize;
            let Some(block) = chapter.blocks.get(index) else {
                continue;
            };
            let shaped = self.shaped(section, index, block, &params);
            let x = params.margin + shaped.indent;
            match &block.kind {
                BlockKind::Image { path } => {
                    let Some((w, h)) = shaped.image else { continue };
                    let (pw, ph) = (
                        ((w * scale).round() as u32).max(1),
                        ((h * scale).round() as u32).max(1),
                    );
                    if let Some(pixels) = self.image(path, pw, ph) {
                        canvas.image(x, segment.y, pw, ph, &pixels);
                    }
                }
                BlockKind::Rule => {
                    let ink = canvas.ink;
                    canvas.fill(
                        params.margin,
                        segment.y + params.font_size / 2.0,
                        params.width - 2.0 * params.margin,
                        1.0,
                        ink,
                    );
                }
                _ => {
                    let (first, count) = (segment.first_line as usize, segment.lines as usize);
                    with_fonts(|fonts| {
                        canvas.text(
                            fonts,
                            &mut self.swash,
                            &shaped,
                            (x, segment.y),
                            first..first + count,
                        )
                    });
                }
            }
        }
        Ok(canvas.bitmap)
    }

    fn page_starts(&self) -> Option<ReflowMap> {
        Some(self.map.clone())
    }

    fn outline(&mut self) -> Result<Vec<OutlineItem>, DocError> {
        // The anchors do not depend on the layout: read once per book.
        if let Some(items) = &self.outline {
            return Ok(items.clone());
        }
        let toc = self.package.toc.clone();
        let mut items = Vec::new();
        for entry in toc {
            let Some(section) = self.package.spine.iter().position(|p| *p == entry.path) else {
                continue;
            };
            let offset = match &entry.fragment {
                Some(fragment) => self
                    .chapter(section)
                    .anchors
                    .get(fragment)
                    .copied()
                    .unwrap_or(0),
                None => 0,
            };
            items.push(OutlineItem {
                title: entry.title,
                level: entry.level,
                target: Anchor::Reflow {
                    section: section as u32,
                    offset: offset as u32,
                },
            });
        }
        self.outline = Some(items.clone());
        Ok(items)
    }

    fn section_count(&self) -> usize {
        self.package.spine.len()
    }

    fn search(&mut self, section: usize, query: &str) -> Result<Vec<SearchHit>, DocError> {
        let chapter = self.chapter(section);
        Ok(crate::document::find_in_text(&chapter.text, query, EXCERPT)
            .into_iter()
            .map(|found| {
                let (section, offset) = (section as u32, found.start as u32);
                SearchHit {
                    page: self.map.page_of(section, offset),
                    target: Anchor::Reflow { section, offset },
                    before: found.before,
                    matched: found.matched,
                    after: found.after,
                }
            })
            .collect())
    }

    fn highlights(&mut self, _page: usize, _query: &str) -> Result<Vec<RectNorm>, DocError> {
        Ok(Vec::new())
    }

    fn anchor_at(&self, page: usize, frac: f32) -> Anchor {
        self.map.to_reflow(page, frac)
    }

    fn resolve(&self, anchor: &Anchor) -> (usize, f32) {
        self.map.to_fixed(*anchor)
    }

    fn progress(&self, anchor: &Anchor) -> f32 {
        self.map.progress(*anchor)
    }

    fn cover(&mut self, max_width: u32, max_height: u32) -> Result<Bitmap, DocError> {
        let path = self
            .package
            .cover
            .clone()
            .ok_or(DocError::corrupt("no cover"))?;
        let bytes = read_entry(&mut self.zip, &path, MAX_IMAGE)
            .ok_or_else(|| DocError::corrupt("no cover"))?;
        let img = image::load_from_memory(&bytes).map_err(DocError::corrupt)?;
        let rgba = img.thumbnail(max_width, max_height).into_rgba8();
        let (width, height) = rgba.dimensions();
        let mut pixels = rgba.into_raw();
        for pixel in pixels.as_chunks_mut::<4>().0 {
            // Over white paper.
            let alpha = u16::from(pixel[3]);
            for channel in &mut pixel[..3] {
                *channel = ((u16::from(*channel) * alpha + 255 * (255 - alpha) + 127) / 255) as u8;
            }
            pixel[3] = 255;
        }
        Ok(Bitmap {
            width,
            height,
            pixels,
        })
    }
}
