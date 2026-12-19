//! `cargo xtask licenses`: the third-party notices of the application,
//! generated with cargo-about, and the license files shipped next to it.

use anyhow::{Context, Result, bail};
use std::path::{Path, PathBuf};
use std::process::Command;

const INSTALL_ABOUT: &str = "cargo install cargo-about --locked --features cli";
pub const NOTICES: &str = "THIRD-PARTY-NOTICES.html";

/// License files shipped with every package, as (source, name in the package).
pub const FILES: [(&str, &str); 5] = [
    ("LICENSE-MIT", "LICENSE-MIT"),
    ("LICENSE-APACHE", "LICENSE-APACHE"),
    ("vendor/pdfium/LICENSE", "PDFium-LICENSE"),
    ("crates/core/fonts/OFL.txt", "Literata-OFL.txt"),
    ("crates/app/ui/icons/LICENSE", "Lucide-LICENSE"),
];

/// Writes `target/licenses/THIRD-PARTY-NOTICES.html` for the crates that
/// reach the application, and returns its path.
pub fn run(root: &Path) -> Result<PathBuf> {
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
    let found = Command::new(&cargo)
        .args(["about", "--version"])
        .output()
        .is_ok_and(|out| out.status.success());
    if !found {
        bail!("cargo-about is not installed: run `{INSTALL_ABOUT}`");
    }
    let out_dir = root.join("target/licenses");
    std::fs::create_dir_all(&out_dir)?;
    let out = out_dir.join(NOTICES);
    let args = [
        "about",
        "generate",
        "--config",
        "xtask/about.toml",
        "--manifest-path",
        "crates/app/Cargo.toml",
        "--locked",
        "--fail",
        "--output-file",
    ];
    println!(
        "> cargo {} {} xtask/about.hbs",
        args.join(" "),
        out.display()
    );
    let status = Command::new(&cargo)
        .args(args)
        .arg(&out)
        .arg("xtask/about.hbs")
        .current_dir(root)
        .status()
        .context("failed to start cargo-about")?;
    if !status.success() {
        bail!("cargo-about failed");
    }
    println!("wrote target/licenses/{NOTICES}");
    Ok(out)
}

/// Copies the license files and the notices of PDFium's own components
/// into `dir`: those in `PDFium-third-party/`, or with a `PDFium-` prefix
/// when `flat` (packagers on Windows would name the APK entries of a
/// subfolder with backslashes).
pub fn copy_files(root: &Path, dir: &Path, flat: bool) -> Result<()> {
    for (from, to) in FILES {
        std::fs::copy(root.join(from), dir.join(to)).with_context(|| {
            format!("copying {from} (run `cargo xtask fetch-pdfium` for PDFium's)")
        })?;
    }
    let slint = slint_license(root)?;
    std::fs::copy(&slint, dir.join("Slint-LICENSE.md"))
        .with_context(|| format!("copying {}", slint.display()))?;
    let pdfium = root.join("vendor/pdfium/licenses");
    let dest = dir.join("PDFium-third-party");
    if !flat {
        std::fs::create_dir_all(&dest)?;
    }
    for entry in
        std::fs::read_dir(&pdfium).with_context(|| format!("reading {}", pdfium.display()))?
    {
        let entry = entry?;
        if entry.file_type()?.is_file() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let to = if flat {
                dir.join(format!("PDFium-{name}"))
            } else {
                dest.join(name)
            };
            std::fs::copy(entry.path(), to)?;
        }
    }
    Ok(())
}

/// The text of the Slint Royalty-free License, from the Slint crate in use.
/// cargo-about 0.9 drops the text of `LicenseRef-*` licenses, so it ships as
/// its own file.
fn slint_license(root: &Path) -> Result<PathBuf> {
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
    let out = Command::new(cargo)
        .args(["metadata", "--format-version", "1", "--locked"])
        .args(["--manifest-path", "crates/app/Cargo.toml"])
        .current_dir(root)
        .output()
        .context("failed to start cargo metadata")?;
    if !out.status.success() {
        bail!(
            "cargo metadata failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    let metadata: serde_json::Value = serde_json::from_slice(&out.stdout)?;
    let manifest = metadata["packages"]
        .as_array()
        .and_then(|packages| packages.iter().find(|p| p["name"] == "slint"))
        .and_then(|slint| slint["manifest_path"].as_str())
        .context("the slint package is not in the dependency graph")?;
    let file = Path::new(manifest)
        .parent()
        .context("slint manifest path")?
        .join("LICENSES/LicenseRef-Slint-Royalty-free-2.0.md");
    if !file.is_file() {
        bail!("{} is missing", file.display());
    }
    Ok(file)
}
