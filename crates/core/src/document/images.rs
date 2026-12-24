//! Books made of images: folders of images, and the shared engine used by
//! comic archives.

use super::{Bitmap, Capabilities, DocError, DocInfo, Document, Format, RenderRequest};
use crate::cache::{LruCache, budgets};
use crate::geometry::PageSize;
use crate::natural_sort;
use fast_image_resize::images::{Image, ImageRef};
use fast_image_resize::{FilterType, PixelType, ResizeAlg, ResizeOptions, Resizer};
use image::metadata::Orientation;
use image::{DynamicImage, ImageDecoder, ImageError, ImageReader};
use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Extensions of the image files that make pages.
pub const IMAGE_EXTENSIONS: [&str; 6] = ["jpg", "jpeg", "png", "webp", "gif", "bmp"];

const MAX_SIDE: u32 = 30_000;
const MAX_PIXELS: u64 = 120_000_000;
const MAX_DECODER_ALLOC: u64 = 1024 * 1024 * 1024;
/// Bytes read to find the size of an image without decoding it.
pub(crate) const HEAD_BYTES: usize = 512 * 1024;
/// Pages tried to open a book whose first pages are unreadable.
const FIRST_TRIES: usize = 32;

pub fn is_image_name(name: &str) -> bool {
    name.rsplit_once('.')
        .is_some_and(|(_, ext)| IMAGE_EXTENSIONS.iter().any(|e| ext.eq_ignore_ascii_case(e)))
}

/// Where the encoded pages of an image book come from.
pub trait PageSource {
    fn len(&self) -> usize;
    fn is_empty(&self) -> bool {
        self.len() == 0
    }
    /// The whole encoded image.
    fn read(&mut self, index: usize) -> Result<Vec<u8>, DocError>;
    /// At most `max` bytes from the start of the encoded image.
    fn read_head(&mut self, index: usize, max: usize) -> Result<Vec<u8>, DocError>;
}

/// A decoded image in its native pixel format (RGB for a JPEG, and so on).
pub(crate) struct Decoded {
    width: u32,
    height: u32,
    pixel_type: PixelType,
    data: Vec<u8>,
}

pub struct ImageBook<S: PageSource> {
    source: S,
    info: DocInfo,
    sizes: Vec<PageSize>,
    decoded: LruCache<usize, Arc<Decoded>>,
    resizer: Resizer,
}

impl<S: PageSource> ImageBook<S> {
    pub fn new(mut source: S, format: Format, title: Option<String>) -> Result<Self, DocError> {
        let count = source.len();
        if source.is_empty() {
            return Err(DocError::corrupt("no image"));
        }
        // The first readable page gives the estimate for all the others.
        let (readable, size) = first_size(&mut source)?;
        let mut sizes = vec![
            PageSize {
                exact: false,
                ..size
            };
            count
        ];
        // The unreadable pages before it keep the estimate.
        sizes[..=readable].fill(size);
        let info = DocInfo {
            format,
            title,
            author: None,
            caps: Capabilities {
                outline: false,
                search: false,
                zoom: true,
                reflowable: false,
            },
        };
        Ok(ImageBook {
            source,
            info,
            sizes,
            decoded: LruCache::new(budgets::SOURCES),
            resizer: Resizer::new(),
        })
    }

    fn decoded(&mut self, page: usize) -> Result<Arc<Decoded>, DocError> {
        if let Some(image) = self.decoded.get(&page) {
            return Ok(image.clone());
        }
        let bytes = self.source.read(page)?;
        // The size of the page is left to `measure_pages`, which reports it.
        let image = Arc::new(decode(&bytes)?);
        self.decoded.insert(page, image.clone(), image.data.len());
        Ok(image)
    }
}

/// The first page that can be measured, and its size. The error is the one of
/// the first page when none of the first [`FIRST_TRIES`] is readable.
fn first_size(source: &mut impl PageSource) -> Result<(usize, PageSize), DocError> {
    let mut error = None;
    for index in 0..source.len().min(FIRST_TRIES) {
        match measure(source, index) {
            Ok(size) => return Ok((index, size)),
            Err(err) => {
                error.get_or_insert(err);
            }
        }
    }
    Err(error.unwrap_or_else(|| DocError::corrupt("no image")))
}

/// Reads the size of a page from the start of its file, then from all of it.
fn measure(source: &mut impl PageSource, index: usize) -> Result<PageSize, DocError> {
    let head = source.read_head(index, HEAD_BYTES)?;
    let size = match header_size(&head) {
        Ok(size) => size,
        Err(_) if head.len() >= HEAD_BYTES => header_size(&source.read(index)?)?,
        Err(err) => return Err(err),
    };
    Ok(PageSize::new(size.0 as f32, size.1 as f32, true))
}

fn reader(bytes: &[u8]) -> Result<ImageReader<Cursor<&[u8]>>, DocError> {
    let mut reader = ImageReader::new(Cursor::new(bytes)).with_guessed_format()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_SIDE);
    limits.max_image_height = Some(MAX_SIDE);
    limits.max_alloc = Some(MAX_DECODER_ALLOC);
    reader.limits(limits);
    Ok(reader)
}

fn image_error(err: ImageError) -> DocError {
    match err {
        ImageError::Limits(_) => DocError::TooLarge,
        ImageError::Unsupported(_) => DocError::Unsupported,
        other => DocError::corrupt(other),
    }
}

fn swaps_sides(orientation: Orientation) -> bool {
    matches!(
        orientation,
        Orientation::Rotate90
            | Orientation::Rotate270
            | Orientation::Rotate90FlipH
            | Orientation::Rotate270FlipH
    )
}

/// Displayed size (after EXIF orientation) read from the header only.
pub(crate) fn header_size(bytes: &[u8]) -> Result<(u32, u32), DocError> {
    let mut decoder = reader(bytes)?.into_decoder().map_err(image_error)?;
    let (w, h) = decoder.dimensions();
    check_size(w, h)?;
    let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    Ok(if swaps_sides(orientation) {
        (h, w)
    } else {
        (w, h)
    })
}

fn check_size(width: u32, height: u32) -> Result<(), DocError> {
    if width == 0 || height == 0 {
        return Err(DocError::corrupt("empty image"));
    }
    if width > MAX_SIDE || height > MAX_SIDE || u64::from(width) * u64::from(height) > MAX_PIXELS {
        return Err(DocError::TooLarge);
    }
    Ok(())
}

fn decode(bytes: &[u8]) -> Result<Decoded, DocError> {
    let mut decoder = reader(bytes)?.into_decoder().map_err(image_error)?;
    let (w, h) = decoder.dimensions();
    check_size(w, h)?;
    let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    // For a GIF this is the first frame.
    let mut image = DynamicImage::from_decoder(decoder).map_err(image_error)?;
    image.apply_orientation(orientation);
    let (width, height) = (image.width(), image.height());
    let (pixel_type, data) = match image {
        DynamicImage::ImageLuma8(img) => (PixelType::U8, img.into_raw()),
        DynamicImage::ImageLumaA8(img) => (PixelType::U8x2, img.into_raw()),
        DynamicImage::ImageRgb8(img) => (PixelType::U8x3, img.into_raw()),
        DynamicImage::ImageRgba8(img) => (PixelType::U8x4, img.into_raw()),
        other if other.color().has_alpha() => (PixelType::U8x4, other.into_rgba8().into_raw()),
        other => (PixelType::U8x3, other.into_rgb8().into_raw()),
    };
    Ok(Decoded {
        width,
        height,
        pixel_type,
        data,
    })
}

/// Decodes an image and stretches it to `width` x `height`, as RGBA with its
/// transparency.
pub(crate) fn decode_scaled(
    bytes: &[u8],
    width: u32,
    height: u32,
    resizer: &mut Resizer,
) -> Result<Vec<u8>, DocError> {
    let image = decode(bytes)?;
    let src = ImageRef::new(image.width, image.height, &image.data, image.pixel_type)
        .map_err(DocError::corrupt)?;
    let mut dst = Image::new(width, height, image.pixel_type);
    let options = ResizeOptions::new().resize_alg(ResizeAlg::Convolution(if width < image.width {
        FilterType::Lanczos3
    } else {
        FilterType::Bilinear
    }));
    resizer
        .resize(&src, &mut dst, &options)
        .map_err(DocError::corrupt)?;
    let data = dst.buffer();
    Ok(match image.pixel_type {
        PixelType::U8x2 => data
            .as_chunks::<2>()
            .0
            .iter()
            .flat_map(|&[l, a]| [l, l, l, a])
            .collect(),
        PixelType::U8x4 => data.to_vec(),
        opaque => to_rgba(opaque, data),
    })
}

/// Converts resized pixels of any supported type to opaque RGBA over white.
fn to_rgba(pixel_type: PixelType, data: &[u8]) -> Vec<u8> {
    let over_white = |c: u8, a: u8| {
        ((u16::from(c) * u16::from(a) + 255 * (255 - u16::from(a)) + 127) / 255) as u8
    };
    let mut out = Vec::with_capacity(data.len() / pixel_type.size() * 4);
    match pixel_type {
        PixelType::U8 => data
            .iter()
            .for_each(|&g| out.extend_from_slice(&[g, g, g, 255])),
        PixelType::U8x2 => data.as_chunks::<2>().0.iter().for_each(|&[l, a]| {
            let g = over_white(l, a);
            out.extend_from_slice(&[g, g, g, 255]);
        }),
        PixelType::U8x3 => data
            .as_chunks::<3>()
            .0
            .iter()
            .for_each(|&[r, g, b]| out.extend_from_slice(&[r, g, b, 255])),
        _ => data.as_chunks::<4>().0.iter().for_each(|&[r, g, b, a]| {
            out.extend_from_slice(&[over_white(r, a), over_white(g, a), over_white(b, a), 255]);
        }),
    }
    out
}

impl<S: PageSource> Document for ImageBook<S> {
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
        let image = self.decoded(req.page)?;
        let (page_w, page_h) = (
            f64::from(req.page_px.0.max(1)),
            f64::from(req.page_px.1.max(1)),
        );
        let (src_w, src_h) = (f64::from(image.width), f64::from(image.height));
        let rect = req.rect;
        if rect.width == 0 || rect.height == 0 {
            return Err(DocError::corrupt("empty tile"));
        }
        // Region of the source image that the tile shows.
        let sx = f64::from(rect.x) * src_w / page_w;
        let sy = f64::from(rect.y) * src_h / page_h;
        let sw = f64::from(rect.width) * src_w / page_w;
        let sh = f64::from(rect.height) * src_h / page_h;
        let filter = if page_w < src_w {
            FilterType::Lanczos3
        } else {
            FilterType::Bilinear
        };
        let src = ImageRef::new(image.width, image.height, &image.data, image.pixel_type)
            .map_err(DocError::corrupt)?;
        let mut dst = Image::new(rect.width, rect.height, image.pixel_type);
        let options = ResizeOptions::new()
            .resize_alg(ResizeAlg::Convolution(filter))
            .crop(sx, sy, sw, sh);
        self.resizer
            .resize(&src, &mut dst, &options)
            .map_err(DocError::corrupt)?;
        Ok(Bitmap {
            width: rect.width,
            height: rect.height,
            pixels: to_rgba(image.pixel_type, dst.buffer()),
        })
    }

    fn measure_pages(&mut self, around: usize, max: usize) -> Vec<(usize, PageSize)> {
        let mut pending: Vec<usize> = (0..self.sizes.len())
            .filter(|&i| !self.sizes[i].exact)
            .collect();
        pending.sort_by_key(|&i| i.abs_diff(around));
        pending.truncate(max);
        let mut measured = Vec::with_capacity(pending.len());
        for index in pending {
            let size = match measure(&mut self.source, index) {
                Ok(size) => size,
                // An unreadable page keeps its estimate; rendering will report the error.
                Err(_) => PageSize {
                    exact: true,
                    ..self.sizes[index]
                },
            };
            self.sizes[index] = size;
            measured.push((index, size));
        }
        measured
    }
}

/// The images of one folder, without recursion.
pub struct FolderSource {
    files: Vec<PathBuf>,
}

impl FolderSource {
    /// Pages in the given order.
    pub fn new(files: Vec<PathBuf>) -> Self {
        FolderSource { files }
    }
}

impl PageSource for FolderSource {
    fn len(&self) -> usize {
        self.files.len()
    }

    fn read(&mut self, index: usize) -> Result<Vec<u8>, DocError> {
        let path = self
            .files
            .get(index)
            .ok_or_else(|| DocError::corrupt("page index"))?;
        Ok(std::fs::read(path)?)
    }

    fn read_head(&mut self, index: usize, max: usize) -> Result<Vec<u8>, DocError> {
        let path = self
            .files
            .get(index)
            .ok_or_else(|| DocError::corrupt("page index"))?;
        let mut head = Vec::new();
        std::fs::File::open(path)?
            .take(max as u64)
            .read_to_end(&mut head)?;
        Ok(head)
    }
}

/// Image files directly inside `dir`, hidden files excluded, in natural order.
pub fn list_images(dir: &Path) -> std::io::Result<Vec<PathBuf>> {
    let mut files: Vec<(String, PathBuf)> = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') || !is_image_name(&name) || !entry.file_type()?.is_file() {
            continue;
        }
        files.push((name, entry.path()));
    }
    files.sort_by(|a, b| natural_sort::compare(&a.0, &b.0));
    Ok(files.into_iter().map(|(_, path)| path).collect())
}

pub fn open_folder(dir: &Path) -> Result<ImageBook<FolderSource>, DocError> {
    let files = list_images(dir)?;
    let title = dir.file_name().map(|n| n.to_string_lossy().into_owned());
    ImageBook::new(FolderSource { files }, Format::ImageFolder, title)
}
