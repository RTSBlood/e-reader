//! The common contract of every document format, format detection and opening.

pub mod archive;
#[cfg(feature = "cbr")]
pub mod cbr;
pub mod epub;
pub mod images;
pub mod pdf;

use crate::filters::PageFilter;
use crate::geometry::{PageSize, RectNorm, RectPx};
use crate::view::Anchor;
use std::path::{Path, PathBuf};

pub use pdf::PdfEngine;

/// Formats e-reader can open.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Format {
    Pdf,
    Epub,
    Cbz,
    Cbr,
    ImageFolder,
}

/// What a format allows the interface to offer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Capabilities {
    pub outline: bool,
    pub search: bool,
    pub zoom: bool,
    pub reflowable: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DocInfo {
    pub format: Format,
    pub title: Option<String>,
    pub author: Option<String>,
    pub caps: Capabilities,
}

/// Opaque RGBA pixels, 8 bits per channel.
#[derive(Clone, PartialEq, Eq)]
pub struct Bitmap {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

impl std::fmt::Debug for Bitmap {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Bitmap({}x{})", self.width, self.height)
    }
}

/// One tile to render: region `rect` of page `page` drawn at `page_px` pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RenderRequest {
    pub page: usize,
    /// Size of the whole page at the requested scale.
    pub page_px: (u32, u32),
    /// Region of the page to render, within `page_px`.
    pub rect: RectPx,
    pub filter: PageFilter,
}

/// Settings that drive the pagination of reflowable documents.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct LayoutParams {
    pub scroll: bool,
    /// Size of the reading area, logical pixels.
    pub width: f32,
    pub height: f32,
    pub font: crate::settings::EpubFont,
    pub font_size: f32,
    pub line_height: f32,
    pub margin: f32,
    pub justify: bool,
    /// Physical pixels per logical pixel.
    pub scale: f32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct OutlineItem {
    pub title: String,
    pub level: u32,
    pub target: Anchor,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SearchHit {
    pub page: usize,
    pub target: Anchor,
    /// Up to 40 characters before the match, the match, and up to 40 after.
    pub before: String,
    pub matched: String,
    pub after: String,
}

/// Pages tried to make a cover.
const COVER_TRIES: usize = 4;

/// Most search hits kept for one query.
pub const MAX_HITS: usize = 500;

/// An occurrence of a query in a text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextMatch {
    /// Position of the match, in characters.
    pub start: usize,
    pub before: String,
    pub matched: String,
    pub after: String,
}

/// Case-insensitive occurrences of `query` in `text`, without regular
/// expressions, each with up to `context` characters before and after. Any
/// white space matches any other (a no-break space, the end of a line).
pub fn find_in_text(text: &str, query: &str, context: usize) -> Vec<TextMatch> {
    let fold = |c: char| c.to_lowercase().next().unwrap_or(c);
    let space = |c: char| if c.is_whitespace() { ' ' } else { c };
    let chars: Vec<char> = text.chars().map(space).collect();
    let folded: Vec<char> = chars.iter().map(|&c| fold(c)).collect();
    let needle: Vec<char> = query.trim().chars().map(space).map(fold).collect();
    let mut hits = Vec::new();
    if needle.is_empty() || needle.len() > folded.len() {
        return hits;
    }
    let mut i = 0;
    while i + needle.len() <= folded.len() && hits.len() < MAX_HITS {
        if folded[i..i + needle.len()] == needle[..] {
            let end = i + needle.len();
            let before: String = chars[i.saturating_sub(context)..i].iter().collect();
            let after: String = chars[end..(end + context).min(chars.len())]
                .iter()
                .collect();
            hits.push(TextMatch {
                start: i,
                before,
                matched: chars[i..end].iter().collect(),
                after,
            });
            i = end;
        } else {
            i += 1;
        }
    }
    hits
}

/// Why a document or a page cannot be shown.
#[derive(Debug, thiserror::Error)]
pub enum DocError {
    #[error("file not found")]
    NotFound,
    #[error("unsupported format")]
    Unsupported,
    #[error("corrupt document: {0}")]
    Corrupt(String),
    #[error("password required")]
    PasswordRequired,
    #[error("incorrect password")]
    PasswordIncorrect,
    #[error("protected by DRM")]
    Drm,
    #[error("too large")]
    TooLarge,
    #[error("the PDF engine is not available")]
    EngineMissing,
    #[error("input/output error: {0}")]
    Io(std::io::Error),
    /// The opening was given up; nobody waits for the result.
    #[error("cancelled")]
    Cancelled,
}

impl From<std::io::Error> for DocError {
    fn from(err: std::io::Error) -> Self {
        if err.kind() == std::io::ErrorKind::NotFound {
            DocError::NotFound
        } else {
            DocError::Io(err)
        }
    }
}

/// Copyable code of a [`DocError`], from which the interface picks a message.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ErrorCode {
    NotFound,
    Unsupported,
    Corrupt,
    PasswordRequired,
    PasswordIncorrect,
    Drm,
    TooLarge,
    EngineMissing,
    Io,
}

impl DocError {
    pub fn code(&self) -> ErrorCode {
        match self {
            DocError::NotFound => ErrorCode::NotFound,
            DocError::Unsupported => ErrorCode::Unsupported,
            DocError::Corrupt(_) => ErrorCode::Corrupt,
            DocError::PasswordRequired => ErrorCode::PasswordRequired,
            DocError::PasswordIncorrect => ErrorCode::PasswordIncorrect,
            DocError::Drm => ErrorCode::Drm,
            DocError::TooLarge => ErrorCode::TooLarge,
            DocError::EngineMissing => ErrorCode::EngineMissing,
            DocError::Io(_) | DocError::Cancelled => ErrorCode::Io,
        }
    }

    pub(crate) fn corrupt(err: impl std::fmt::Display) -> Self {
        DocError::Corrupt(err.to_string())
    }
}

/// An open document. Implementations live on the document thread only.
pub trait Document {
    fn info(&self) -> &DocInfo;
    fn page_count(&self) -> usize;
    /// Size of a page; an estimate until measured (see [`PageSize::exact`]).
    fn page_size(&self, page: usize) -> PageSize;
    fn render(&mut self, req: &RenderRequest) -> Result<Bitmap, DocError>;
    /// Measures up to `max` pages whose size is still an estimate, nearest
    /// to `around` first, and returns their real sizes.
    fn measure_pages(&mut self, _around: usize, _max: usize) -> Vec<(usize, PageSize)> {
        Vec::new()
    }
    /// Paginates again for new settings; returns whether the pages changed.
    fn relayout(&mut self, _params: &LayoutParams) -> Result<bool, DocError> {
        Ok(false)
    }
    /// Advances a layout started by [`Document::relayout`] until `deadline`;
    /// returns its progress (0 to 1), or `None` once the pages are ready.
    fn layout_step(&mut self, _deadline: std::time::Instant) -> Option<f32> {
        None
    }
    /// Reflowable documents: the chapter and first character of each page,
    /// and the length of each chapter, to convert positions.
    fn page_starts(&self) -> Option<crate::view::ReflowMap> {
        None
    }
    fn outline(&mut self) -> Result<Vec<OutlineItem>, DocError> {
        Ok(Vec::new())
    }
    /// Units of search: pages, or chapters for EPUB.
    fn section_count(&self) -> usize {
        self.page_count()
    }
    fn search(&mut self, _section: usize, _query: &str) -> Result<Vec<SearchHit>, DocError> {
        Ok(Vec::new())
    }
    fn highlights(&mut self, _page: usize, _query: &str) -> Result<Vec<RectNorm>, DocError> {
        Ok(Vec::new())
    }
    fn anchor_at(&self, page: usize, frac: f32) -> Anchor {
        Anchor::Fixed {
            page: page as u32,
            frac,
        }
        .sanitized()
    }
    /// Page and fraction of its height designated by `anchor`.
    fn resolve(&self, anchor: &Anchor) -> (usize, f32) {
        let last = self.page_count().saturating_sub(1);
        match anchor.sanitized() {
            Anchor::Fixed { page, frac } => ((page as usize).min(last), frac),
            Anchor::Reflow { .. } => (0, 0.0),
        }
    }
    /// Reading progress at `anchor`, from 0 to 1.
    fn progress(&self, anchor: &Anchor) -> f32 {
        let count = self.page_count();
        if count <= 1 {
            return if count == 1 { 1.0 } else { 0.0 };
        }
        let (page, frac) = self.resolve(anchor);
        ((page as f32 + frac) / (count - 1) as f32).clamp(0.0, 1.0)
    }
    /// Cover image fitted into `max_width × max_height`: the first page that
    /// can be drawn.
    fn cover(&mut self, max_width: u32, max_height: u32) -> Result<Bitmap, DocError> {
        let mut result = Err(DocError::corrupt("no page"));
        for page in 0..self.page_count().min(COVER_TRIES) {
            result = self.thumbnail(page, max_width, max_height);
            if result.is_ok() {
                break;
            }
        }
        result
    }
    /// A page fitted into `max_width × max_height`; a page taller than the
    /// box shows its top part at the full width of the box.
    fn thumbnail(
        &mut self,
        page: usize,
        max_width: u32,
        max_height: u32,
    ) -> Result<Bitmap, DocError> {
        let size = self.page_size(page).sanitized();
        let box_aspect = f64::from(max_height) / f64::from(max_width.max(1));
        let (page_px, rect) = if size.aspect() > box_aspect {
            let w = max_width.max(1);
            let h = (f64::from(w) * size.aspect()).round() as u32;
            ((w, h), RectPx::new(0, 0, w, max_height.min(h)))
        } else {
            let scale = (max_width as f32 / size.width).min(max_height as f32 / size.height);
            let w = ((size.width * scale).round() as u32).max(1);
            let h = ((size.height * scale).round() as u32).max(1);
            ((w, h), RectPx::new(0, 0, w, h))
        };
        self.render(&RenderRequest {
            page,
            page_px,
            rect,
            filter: PageFilter::None,
        })
    }
}

/// Reports the progress of a long opening, from 0 to 1.
pub type ProgressFn = Box<dyn FnMut(f32) + Send>;
/// Whether a long opening should stop.
pub type CancelledFn = Box<dyn Fn() -> bool + Send>;

/// Everything the document thread needs to open documents.
pub struct OpenContext {
    /// Where to look for the PDF engine, in order.
    pub pdfium_candidates: Vec<PathBuf>,
    pub pdf: Option<PdfEngine>,
    /// Folder for extracted archives and layout caches.
    pub cache_dir: PathBuf,
    /// Set while a document opens, for long openings (CBR extraction).
    pub progress: Option<ProgressFn>,
    /// Tells a long opening to give up: its document is no longer wanted.
    pub cancelled: Option<CancelledFn>,
    /// Opens only to read the metadata and the cover of a book: a CBR is
    /// then read in memory instead of being extracted.
    pub probing: bool,
}

impl OpenContext {
    pub fn new(pdfium_candidates: Vec<PathBuf>, cache_dir: PathBuf) -> Self {
        OpenContext {
            pdfium_candidates,
            pdf: None,
            cache_dir,
            progress: None,
            cancelled: None,
            probing: false,
        }
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.as_ref().is_some_and(|cancelled| cancelled())
    }

    pub fn report_progress(&mut self, fraction: f32) {
        if let Some(progress) = self.progress.as_mut() {
            progress(fraction);
        }
    }

    /// The PDF engine, loaded on first use.
    pub fn pdf_engine(&mut self) -> Result<PdfEngine, DocError> {
        if let Some(engine) = self.pdf {
            return Ok(engine);
        }
        let engine = PdfEngine::load(&self.pdfium_candidates)?;
        self.pdf = Some(engine);
        Ok(engine)
    }
}

/// Format given by the file extension, or `ImageFolder` for a directory.
pub fn format_from_path(path: &Path) -> Option<Format> {
    if path.is_dir() {
        return Some(Format::ImageFolder);
    }
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    match ext.as_str() {
        "pdf" => Some(Format::Pdf),
        "epub" => Some(Format::Epub),
        "cbz" => Some(Format::Cbz),
        "cbr" => Some(Format::Cbr),
        _ => None,
    }
}

/// Format given by the first bytes of the file.
pub fn sniff_format(path: &Path) -> Option<Format> {
    use std::io::Read;
    let mut head = [0u8; 8];
    let mut file = std::fs::File::open(path).ok()?;
    let n = file.read(&mut head).ok()?;
    let head = &head[..n];
    if head.starts_with(b"%PDF") {
        Some(Format::Pdf)
    } else if head.starts_with(b"PK\x03\x04") {
        let zip = zip::ZipArchive::new(std::io::BufReader::new(file)).ok()?;
        Some(if zip.index_for_name("META-INF/container.xml").is_some() {
            Format::Epub
        } else {
            Format::Cbz
        })
    } else if head.starts_with(b"Rar!") {
        Some(Format::Cbr)
    } else {
        None
    }
}

/// Opens `path`, by its extension first, then by its content if that fails.
pub fn open(
    path: &Path,
    ctx: &mut OpenContext,
    password: Option<&str>,
) -> Result<Box<dyn Document>, DocError> {
    if !path.exists() {
        return Err(DocError::NotFound);
    }
    let by_extension = format_from_path(path);
    let first = match by_extension {
        Some(format) => open_as(format, path, ctx, password),
        None => Err(DocError::Unsupported),
    };
    match first {
        Ok(doc) => Ok(doc),
        Err(err @ (DocError::PasswordRequired | DocError::PasswordIncorrect | DocError::Drm)) => {
            Err(err)
        }
        Err(err @ (DocError::EngineMissing | DocError::NotFound | DocError::Cancelled)) => Err(err),
        Err(err) => match sniff_format(path) {
            Some(format) if Some(format) != by_extension => open_as(format, path, ctx, password),
            _ => Err(err),
        },
    }
}

fn open_as(
    format: Format,
    path: &Path,
    ctx: &mut OpenContext,
    password: Option<&str>,
) -> Result<Box<dyn Document>, DocError> {
    match format {
        Format::Pdf => Ok(Box::new(pdf::PdfDoc::open(
            ctx.pdf_engine()?,
            path,
            password,
        )?)),
        Format::Cbz => Ok(Box::new(archive::open_cbz(path)?)),
        Format::ImageFolder => Ok(Box::new(images::open_folder(path)?)),
        #[cfg(feature = "cbr")]
        Format::Cbr if ctx.probing => cbr::open_to_probe(path, ctx),
        #[cfg(feature = "cbr")]
        Format::Cbr => Ok(Box::new(cbr::open_cbr(path, ctx)?)),
        #[cfg(not(feature = "cbr"))]
        Format::Cbr => Err(DocError::Unsupported),
        Format::Epub => Ok(Box::new(epub::open_epub(path, &ctx.cache_dir)?)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_text_ignoring_case() {
        let hits = find_in_text("Le Chat et le chat.\nUn CHAT", "chat", 3);
        assert_eq!(hits.len(), 3);
        assert_eq!(
            hits[0],
            TextMatch {
                start: 3,
                before: "Le ".to_string(),
                matched: "Chat".to_string(),
                after: " et".to_string()
            }
        );
        assert_eq!(hits[2].before, "Un ");
        assert_eq!(
            hits.iter().map(|h| h.start).collect::<Vec<_>>(),
            [3, 14, 23]
        );
        assert!(find_in_text("abc", "", 3).is_empty());
        assert!(find_in_text("ab", "abc", 3).is_empty());
        assert_eq!(find_in_text("Éte été ÉTÉ", "été", 0).len(), 2);
    }

    #[test]
    fn any_white_space_matches_in_a_search() {
        let text = "Pas là. Pourquoi pas\u{a0}? Et\u{202f}! la\nfin";
        let starts = |query| -> Vec<usize> {
            find_in_text(text, query, 5)
                .iter()
                .map(|h| h.start)
                .collect()
        };
        assert_eq!(starts("pas ?"), [17]);
        assert_eq!(starts("PAS\u{a0}?"), [17]);
        assert_eq!(starts("et !"), [23]);
        assert_eq!(starts("la fin"), [28]);
    }

    #[test]
    fn detects_format_by_extension_and_content() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(format_from_path(dir.path()), Some(Format::ImageFolder));
        assert_eq!(format_from_path(Path::new("a/B.PDF")), Some(Format::Pdf));
        assert_eq!(format_from_path(Path::new("x.Cbz")), Some(Format::Cbz));
        assert_eq!(format_from_path(Path::new("x.txt")), None);

        let pdf = dir.path().join("renamed.bin");
        std::fs::write(&pdf, b"%PDF-1.7\n").unwrap();
        assert_eq!(sniff_format(&pdf), Some(Format::Pdf));
        let rar = dir.path().join("r.bin");
        std::fs::write(&rar, b"Rar!\x1a\x07\x01\x00").unwrap();
        assert_eq!(sniff_format(&rar), Some(Format::Cbr));

        let zip_path = dir.path().join("z.bin");
        let mut writer = zip::ZipWriter::new(std::fs::File::create(&zip_path).unwrap());
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        writer
            .start_file("META-INF/container.xml", options)
            .unwrap();
        writer.finish().unwrap();
        assert_eq!(sniff_format(&zip_path), Some(Format::Epub));

        let junk = dir.path().join("j.bin");
        std::fs::write(&junk, b"hello").unwrap();
        assert_eq!(sniff_format(&junk), None);
    }
}
