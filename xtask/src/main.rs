//! Development tasks of e-reader, run with `cargo xtask <command>`.

mod android;
mod demo;
mod dist;
mod icons;
mod licenses;
mod pdfium;
mod privacy;
mod util;

use anyhow::{Result, bail};

const USAGE: &str = "\
usage: cargo xtask <command>

commands:
  ci                     fmt check, clippy, tests, then privacy
  privacy                fail if tracked files or commits leak personal data
  fetch-pdfium [--target host|windows-x64|linux-x64|android|all]
                         download the pinned PDFium build into vendor/pdfium/
  icons                  regenerate the Windows icon from its SVG source
  demo-files             generate the synthetic documents into target/demo/
  apk [--release] [--abi arm64-v8a|armeabi-v7a|x86_64|all]
                         package the Android application into dist/ with cargo-apk2
  licenses               write the third-party notices into target/licenses/ (cargo-about)
  dist --target windows|linux
                         build in release mode and pack the application into dist/";

fn main() {
    if let Err(err) = run() {
        eprintln!("error: {err:#}");
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some((command, rest)) = args.split_first() else {
        println!("{USAGE}");
        return Ok(());
    };
    let root = util::workspace_root()?;
    match command.as_str() {
        "ci" => ci(&root),
        "privacy" => privacy::run(&root),
        "icons" => icons::run(&root),
        "demo-files" => demo::run(&root),
        "licenses" => licenses::run(&root).map(drop),
        "dist" => match util::option(rest, "--target")? {
            Some(target) => dist::run(&root, target),
            None => bail!("`dist` needs `--target windows` or `--target linux`"),
        },
        "apk" => android::apk(
            &root,
            rest.iter().any(|a| a == "--release"),
            util::option(rest, "--abi")?.unwrap_or("all"),
        ),
        "fetch-pdfium" => pdfium::fetch(&root, util::option(rest, "--target")?.unwrap_or("host")),
        "help" | "--help" | "-h" => {
            println!("{USAGE}");
            Ok(())
        }
        other => bail!("unknown command `{other}`\n\n{USAGE}"),
    }
}

fn ci(root: &std::path::Path) -> Result<()> {
    util::cargo(root, &["fmt", "--all", "--check"])?;
    util::cargo(
        root,
        &[
            "clippy",
            "--workspace",
            "--all-targets",
            "--all-features",
            "--",
            "-D",
            "warnings",
        ],
    )?;
    util::cargo(root, &["test", "--workspace"])?;
    privacy::run(root)
}
