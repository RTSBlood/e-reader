//! Development tasks of e-reader, run with `cargo xtask <command>`.

mod demo;
mod icons;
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
  demo-files             generate the synthetic documents into target/demo/";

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
