//! Generates the Windows icon from the SVG source of the application icon.

use anyhow::{Context, Result};
use resvg::{tiny_skia, usvg};
use std::path::Path;

const SOURCE: &str = "crates/app/assets/icon/e-reader.svg";
const OUTPUT: &str = "crates/app/assets/icon/e-reader.ico";
const SIZES: [u32; 7] = [16, 20, 24, 32, 48, 64, 256];

pub fn run(root: &Path) -> Result<()> {
    let svg = std::fs::read(root.join(SOURCE)).context("reading the icon source")?;
    let tree = usvg::Tree::from_data(&svg, &usvg::Options::default(), &usvg::Resolvers::default())?;
    let mut icon_dir = ico::IconDir::new(ico::ResourceType::Icon);
    for size in SIZES {
        let rgba = render(&tree, size)?;
        let image = ico::IconImage::from_rgba_data(size, size, rgba);
        icon_dir.add_entry(ico::IconDirEntry::encode(&image)?);
    }
    let file = std::fs::File::create(root.join(OUTPUT))?;
    icon_dir.write(std::io::BufWriter::new(file))?;
    println!("wrote {OUTPUT}");
    Ok(())
}

/// Renders the icon as straight (not premultiplied) RGBA at `size` × `size`.
pub fn render(tree: &usvg::Tree, size: u32) -> Result<Vec<u8>> {
    let mut pixmap = tiny_skia::Pixmap::new(size, size).context("invalid icon size")?;
    let scale = size as f32 / tree.size().width().max(tree.size().height());
    resvg::render(
        tree,
        tiny_skia::Transform::from_scale(scale, scale),
        &mut pixmap.as_mut(),
    );
    Ok(pixmap.take_demultiplied())
}
