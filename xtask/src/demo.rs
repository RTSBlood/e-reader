//! Generates the synthetic demonstration documents into `target/demo/`.

use anyhow::{Context, Result, anyhow};
use e_reader_core::document::PdfEngine;
use e_reader_core::testkit;
use std::path::Path;

pub fn run(root: &Path) -> Result<()> {
    let out = root.join("target").join("demo");
    generate(&out)?;
    println!("demo files written to target/demo/");
    Ok(())
}

/// Writes every demonstration document into `out`.
pub fn generate(out: &Path) -> Result<()> {
    std::fs::create_dir_all(out)?;
    let engine = PdfEngine::load(&PdfEngine::desktop_candidates())
        .map_err(|_| anyhow!("PDFium is missing: run cargo xtask fetch-pdfium"))?;
    testkit::write_demo(engine, out).map_err(|e| anyhow!("demo documents: {e}"))?;
    testkit::write_corrupt_files(&out.join("corrupt"), &out.join("Demo comic.cbz"))
        .context("corrupt files")?;
    testkit::write_many(&out.join("library-200"), 200).context("library of 200 books")?;
    write_cbr(&out.join("Demo comic.cbz"), &out.join("Demo comic.cbr")).context("CBR")?;
    Ok(())
}

/// Writes the pages of a CBZ into a RAR 5 archive, as a demonstration CBR.
fn write_cbr(cbz: &Path, cbr: &Path) -> Result<()> {
    let mut zip = zip::ZipArchive::new(std::fs::File::open(cbz)?)?;
    let mut builder = rars::builder::Builder::new(rars::ArchiveVersion::Rar50);
    for index in 0..zip.len() {
        let mut entry = zip.by_index(index)?;
        let name = entry.name()?.into_owned();
        let mut data = Vec::new();
        std::io::Read::read_to_end(&mut entry, &mut data)?;
        builder
            .add_bytes(name.into_bytes(), data, None, None)
            .map_err(|e| anyhow!("RAR: {e}"))?;
    }
    std::fs::write(cbr, builder.to_bytes().map_err(|e| anyhow!("RAR: {e}"))?)?;
    Ok(())
}
