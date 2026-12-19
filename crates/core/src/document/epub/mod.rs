//! EPUB books: reading the container ([`package`]), turning chapters into
//! styled blocks ([`html`]), laying them out and paginating them.

pub mod html;
pub mod layout;
pub mod package;
mod render;

use super::{
    Bitmap, Capabilities, DocError, DocInfo, Document, Format, LayoutParams, OutlineItem,
    RenderRequest, SearchHit,
};
use crate::cache::LruCache;
use crate::geometry::{PageSize, RectNorm};
use crate::view::{Anchor, ReflowMap};
use html::{BlockKind, Chapter};
use layout::{PageMap, Shaped, Typesetter};
use package::Package;
use render::Canvas;
use std::cell::RefCell;
use std::fs::File;
use std::io::{BufReader, Cursor, Read};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Instant;
use zip::ZipArchive;

/// Layout caches kept on disk.
const KEEP_LAYOUTS: usize = 20;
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

pub struct EpubDoc {
    zip: ZipArchive<BufReader<File>>,
    package: Package,
    info: DocInfo,
    id: String,
    layouts: PathBuf,
    params: Option<LayoutParams>,
    pages: Vec<PageMap>,
    /// Characters of each chapter.
    lengths: Vec<u32>,
    pending: Option<Pending>,
    chapters: LruCache<usize, Rc<Chapter>>,
    /// Typeset blocks of the chapter drawn last.
    shaped: Option<(usize, Vec<Option<Shaped>>)>,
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
        info,
        id: crate::fingerprint::file_id(path)?,
        layouts: cache_dir.join("layout"),
        lengths: vec![0; package.spine.len()],
        package,
        params: None,
        pages: Vec::new(),
        pending: None,
        chapters: LruCache::new(2),
        shaped: None,
        swash: cosmic_text::SwashCache::new(),
    })
}

/// Natural size of an image of the book, from its header.
fn image_size(zip: &mut ZipArchive<BufReader<File>>, path: &str) -> Option<(u32, u32)> {
    let bytes = read_entry(zip, path)?;
    image::ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .ok()?
        .into_dimensions()
        .ok()
}

fn read_entry(zip: &mut ZipArchive<BufReader<File>>, path: &str) -> Option<Vec<u8>> {
    const MAX: u64 = 64 * 1024 * 1024;
    let entry = zip.by_name(path).ok()?;
    let mut data = Vec::new();
    entry.take(MAX).read_to_end(&mut data).ok()?;
    Some(data)
}

impl EpubDoc {
    fn chapter(&mut self, section: usize) -> Rc<Chapter> {
        if let Some(chapter) = self.chapters.get(&section) {
            return chapter.clone();
        }
        let path = self.package.spine.get(section).cloned().unwrap_or_default();
        let html = package::read_text(&mut self.zip, &path).unwrap_or_default();
        let chapter = Rc::new(html::parse_chapter(&html, &path));
        self.chapters.insert(section, chapter.clone(), 1);
        chapter
    }

    fn typeset(&mut self, chapter: &Chapter, params: &LayoutParams) -> Vec<Shaped> {
        let zip = &mut self.zip;
        with_fonts(|fonts| {
            let mut setter = Typesetter { fonts, params };
            chapter
                .blocks
                .iter()
                .map(|block| setter.shape(block, |path| image_size(zip, path)))
                .collect()
        })
    }

    fn layout_file(&self, params: &LayoutParams) -> PathBuf {
        let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
        for byte in format!("{params:?}").bytes() {
            hash = (hash ^ u64::from(byte)).wrapping_mul(0x100_0000_01b3);
        }
        self.layouts.join(format!("{}-{hash:016x}.json", self.id))
    }

    fn save_layout(&self) {
        let Some(params) = &self.params else { return };
        let bytes = serde_json::to_vec(&(&self.pages, &self.lengths)).unwrap_or_default();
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

    fn map(&self) -> ReflowMap {
        ReflowMap {
            starts: self.pages.iter().map(|p| (p.section, p.start)).collect(),
            lengths: self.lengths.clone(),
        }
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
        if self.params.as_ref() == Some(params) && self.pending.is_none() {
            return Ok(false);
        }
        self.params = Some(params.clone());
        self.shaped = None;
        let cached = std::fs::read(self.layout_file(params))
            .ok()
            .and_then(|bytes| serde_json::from_slice::<(Vec<PageMap>, Vec<u32>)>(&bytes).ok())
            .filter(|(pages, lengths)| {
                !pages.is_empty() && lengths.len() == self.package.spine.len()
            });
        match cached {
            Some((pages, lengths)) => {
                self.pages = pages;
                self.lengths = lengths;
                self.pending = None;
            }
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
        self.pages = pending.pages;
        self.lengths = pending.lengths;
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
        if self.shaped.as_ref().is_none_or(|(s, _)| *s != section) {
            self.shaped = Some((section, (0..chapter.blocks.len()).map(|_| None).collect()));
        }
        let mut canvas = Canvas::new(req.rect, scale, req.filter);
        for segment in &page.segments {
            let index = segment.block as usize;
            let Some(block) = chapter.blocks.get(index) else {
                continue;
            };
            let needs_shape = self
                .shaped
                .as_ref()
                .is_some_and(|(_, list)| list.get(index).is_some_and(Option::is_none));
            if needs_shape {
                let zip = &mut self.zip;
                let shaped = with_fonts(|fonts| {
                    Typesetter {
                        fonts,
                        params: &params,
                    }
                    .shape(block, |path| image_size(zip, path))
                });
                if let Some((_, list)) = self.shaped.as_mut() {
                    list[index] = Some(shaped);
                }
            }
            let Some(Some(shaped)) = self.shaped.as_ref().and_then(|(_, list)| list.get(index))
            else {
                continue;
            };
            let x = params.margin + shaped.indent;
            match &block.kind {
                BlockKind::Image { path } => {
                    let Some((w, h)) = shaped.image else { continue };
                    let (pw, ph) = (
                        ((w * scale).round() as u32).max(1),
                        ((h * scale).round() as u32).max(1),
                    );
                    let decoded = read_entry(&mut self.zip, path)
                        .and_then(|bytes| image::load_from_memory(&bytes).ok());
                    if let Some(img) = decoded {
                        let resized = img
                            .resize_exact(pw, ph, image::imageops::FilterType::Triangle)
                            .into_rgba8();
                        canvas.image(x, segment.y, pw, ph, resized.as_raw());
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
                            shaped,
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
        Some(self.map())
    }

    fn outline(&mut self) -> Result<Vec<OutlineItem>, DocError> {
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
        Ok(items)
    }

    fn section_count(&self) -> usize {
        self.package.spine.len()
    }

    fn search(&mut self, section: usize, query: &str) -> Result<Vec<SearchHit>, DocError> {
        let chapter = self.chapter(section);
        let needle = query.trim().chars().count();
        let mut hits = Vec::new();
        let mut from = 0usize;
        for (before, matched, after) in crate::document::find_in_text(&chapter.text, query, EXCERPT)
        {
            // The hit sits after its excerpt; find it again to know its offset.
            let offset = find_offset(&chapter.text, &matched, from).unwrap_or(from);
            from = offset + needle.max(1);
            let page = self.map().page_of(section as u32, offset as u32);
            hits.push(SearchHit {
                page,
                target: Anchor::Reflow {
                    section: section as u32,
                    offset: offset as u32,
                },
                before,
                matched,
                after,
            });
        }
        Ok(hits)
    }

    fn highlights(&mut self, _page: usize, _query: &str) -> Result<Vec<RectNorm>, DocError> {
        Ok(Vec::new())
    }

    fn anchor_at(&self, page: usize, frac: f32) -> Anchor {
        self.map().to_reflow(page, frac)
    }

    fn resolve(&self, anchor: &Anchor) -> (usize, f32) {
        self.map().to_fixed(*anchor)
    }

    fn progress(&self, anchor: &Anchor) -> f32 {
        self.map().progress(*anchor)
    }

    fn cover(&mut self, max_width: u32, max_height: u32) -> Result<Bitmap, DocError> {
        let path = self
            .package
            .cover
            .clone()
            .ok_or(DocError::corrupt("no cover"))?;
        let bytes = read_entry(&mut self.zip, &path).ok_or(DocError::corrupt("no cover"))?;
        let img = image::load_from_memory(&bytes).map_err(DocError::corrupt)?;
        let rgba = img.thumbnail(max_width, max_height).into_rgba8();
        let (width, height) = rgba.dimensions();
        let mut pixels = rgba.into_raw();
        for pixel in pixels.as_chunks_mut::<4>().0 {
            pixel[3] = 255;
        }
        Ok(Bitmap {
            width,
            height,
            pixels,
        })
    }
}

/// Char offset of the first case-insensitive match of `matched` from char `from`.
fn find_offset(text: &str, matched: &str, from: usize) -> Option<usize> {
    let fold = |c: char| c.to_lowercase().next().unwrap_or(c);
    let chars: Vec<char> = text.chars().map(fold).collect();
    let needle: Vec<char> = matched.chars().map(fold).collect();
    if needle.is_empty() {
        return None;
    }
    (from..chars.len().saturating_sub(needle.len() - 1))
        .find(|&i| chars[i..i + needle.len()] == needle[..])
}
