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
    Ok(())
}
