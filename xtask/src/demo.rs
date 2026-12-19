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
    testkit::write_pdf(engine, &out.join("Demo document.pdf"), 300)
        .map_err(|e| anyhow!("PDF: {e}"))?;
    testkit::write_cbz(&out.join("Demo comic.cbz"), 24, false).context("CBZ")?;
    testkit::write_webtoon(&out.join("Demo webtoon"), 12, 800, 6000).context("webtoon")?;
    testkit::write_corrupt_files(&out.join("corrupt"), &out.join("Demo comic.cbz"))
        .context("corrupt files")?;
    Ok(())
}
