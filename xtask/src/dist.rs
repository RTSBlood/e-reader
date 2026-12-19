//! `cargo xtask dist`: builds the desktop application in release mode and
//! packs it with PDFium and the licenses into `dist/`.

use crate::{licenses, util};
use anyhow::{Context, Result, bail};
use std::fs::File;
use std::io::Write;
use std::path::Path;

const VERSION: &str = env!("CARGO_PKG_VERSION");

pub fn run(root: &Path, target: &str) -> Result<()> {
    let host = match std::env::consts::OS {
        "windows" => "windows",
        "linux" => "linux",
        other => bail!("no desktop package for {other}"),
    };
    if target != host {
        bail!("`--target {target}` must be built on {target}: this machine runs {host}");
    }
    let notices = licenses::run(root)?;
    util::cargo(
        root,
        &["build", "--release", "--locked", "--package", "e-reader"],
    )?;

    let name = format!("e-reader-{VERSION}-{target}-x64");
    let dist = root.join("dist");
    let stage = dist.join(&name);
    if stage.exists() {
        std::fs::remove_dir_all(&stage)?;
    }
    std::fs::create_dir_all(&stage)?;
    let release = root.join("target/release");
    let (binary, pdfium) = if target == "windows" {
        ("e-reader.exe", "vendor/pdfium/windows-x64/pdfium.dll")
    } else {
        ("e-reader", "vendor/pdfium/linux-x64/libpdfium.so")
    };
    std::fs::copy(release.join(binary), stage.join(binary))?;
    let pdfium = root.join(pdfium);
    let pdfium_name = pdfium.file_name().context("PDFium path")?;
    std::fs::copy(&pdfium, stage.join(pdfium_name)).with_context(|| {
        format!(
            "{} is missing: run `cargo xtask fetch-pdfium`",
            pdfium.display()
        )
    })?;
    std::fs::copy(&notices, stage.join(licenses::NOTICES))?;
    licenses::copy_files(root, &stage, false)?;
    if target == "linux" {
        let assets = root.join("crates/app/assets");
        std::fs::copy(
            assets.join("e-reader.desktop"),
            stage.join("e-reader.desktop"),
        )?;
        std::fs::copy(assets.join("icon/e-reader.svg"), stage.join("e-reader.svg"))?;
    }

    let archive = if target == "windows" {
        let path = dist.join(format!("{name}.zip"));
        write_zip(&stage, &name, &path)?;
        path
    } else {
        let path = dist.join(format!("{name}.tar.gz"));
        write_tar_gz(&stage, &name, &path)?;
        path
    };
    std::fs::remove_dir_all(&stage)?;
    println!(
        "wrote dist/{}",
        archive.file_name().unwrap_or_default().to_string_lossy()
    );
    Ok(())
}

/// Files of `dir`, recursively, as paths relative to it with `/` separators.
fn files(dir: &Path) -> Result<Vec<String>> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(current) = stack.pop() {
        for entry in std::fs::read_dir(&current)? {
            let path = entry?.path();
            if path.is_dir() {
                stack.push(path);
            } else {
                let relative = path.strip_prefix(dir)?.to_string_lossy().replace('\\', "/");
                out.push(relative);
            }
        }
    }
    out.sort();
    Ok(out)
}

fn write_zip(stage: &Path, name: &str, path: &Path) -> Result<()> {
    let mut zip = zip::ZipWriter::new(File::create(path)?);
    let options = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    for file in files(stage)? {
        zip.start_file(format!("{name}/{file}"), options)?;
        zip.write_all(&std::fs::read(stage.join(&file))?)?;
    }
    zip.finish()?;
    Ok(())
}

fn write_tar_gz(stage: &Path, name: &str, path: &Path) -> Result<()> {
    let gz = flate2::write::GzEncoder::new(File::create(path)?, flate2::Compression::best());
    let mut tar = tar::Builder::new(gz);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    for file in files(stage)? {
        let data = std::fs::read(stage.join(&file))?;
        let mut header = tar::Header::new_gnu();
        header.set_size(data.len() as u64);
        // Owner and group are left out: they would describe the build machine.
        let executable = file == "e-reader" || file.ends_with(".so");
        header.set_mode(if executable { 0o755 } else { 0o644 });
        header.set_mtime(now);
        header.set_cksum();
        tar.append_data(&mut header, format!("{name}/{file}"), data.as_slice())?;
    }
    tar.into_inner()?.finish()?;
    Ok(())
}
