//! Renders one page, or one tile of it, to a PNG file without any interface.
//!
//! cargo run -p e-reader-core --example render -- <document> [options]
//!   --page <n>          page number, from 1 (default 1)
//!   --width <px>        width of the whole page in pixels (default 1200)
//!   --tile <col>,<row>  render only this tile of the page
//!   --filter <name>     none, sepia or invert
//!   --out <file.png>    output file (default page.png)

use e_reader_core::document::{self, OpenContext, PdfEngine, RenderRequest};
use e_reader_core::filters::PageFilter;
use e_reader_core::geometry::RectPx;
use e_reader_core::view::tiles;
use std::path::PathBuf;

fn main() {
    if let Err(err) = run() {
        eprintln!("error: {err}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let path = PathBuf::from(args.next().ok_or("missing document path")?);
    let (mut page, mut width, mut tile, mut filter, mut out) = (
        1usize,
        1200u32,
        None,
        PageFilter::None,
        PathBuf::from("page.png"),
    );
    while let Some(arg) = args.next() {
        let value = args.next().ok_or_else(|| format!("{arg} needs a value"))?;
        match arg.as_str() {
            "--page" => page = value.parse()?,
            "--width" => width = value.parse()?,
            "--tile" => {
                let (c, r) = value.split_once(',').ok_or("--tile takes col,row")?;
                tile = Some((c.parse::<u32>()?, r.parse::<u32>()?));
            }
            "--filter" => {
                filter = match value.as_str() {
                    "sepia" => PageFilter::Sepia,
                    "invert" => PageFilter::Invert,
                    _ => PageFilter::None,
                }
            }
            "--out" => out = PathBuf::from(value),
            other => return Err(format!("unknown option {other}").into()),
        }
    }
    let cache = std::env::temp_dir().join("e-reader-render-example");
    let mut ctx = OpenContext::new(PdfEngine::desktop_candidates(), cache);
    let mut doc = document::open(&path, &mut ctx, None)?;
    let index = page.clamp(1, doc.page_count()) - 1;
    let size = doc.page_size(index).sanitized();
    let height = (f64::from(width) * size.aspect()).round() as u32;
    let rect = match tile {
        Some((col, row)) => tiles::tile_rect(width, height, col, row),
        None => RectPx::new(0, 0, width, height),
    };
    let bitmap = doc.render(&RenderRequest {
        page: index,
        page_px: (width, height),
        rect,
        filter,
    })?;
    image::RgbaImage::from_raw(bitmap.width, bitmap.height, bitmap.pixels)
        .ok_or("bad bitmap")?
        .save(&out)?;
    println!(
        "{}: page {page} of {}, {}x{} region {rect:?}",
        out.display(),
        doc.page_count(),
        width,
        height
    );
    Ok(())
}
