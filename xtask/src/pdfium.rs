//! Download of the prebuilt PDFium library (bblanchon/pdfium-binaries).
//!
//! The release matches the `pdfium_latest` feature of the pinned
//! `pdfium-render` version; every archive is checked against its SHA-256.

use anyhow::{Context, Result, bail};
use sha2::{Digest, Sha256};
use std::io::Read;
use std::path::{Path, PathBuf};

/// PDFium build bound by `pdfium-render` 0.9.7 (`pdfium_latest` = `pdfium_8179`).
const RELEASE: &str = "8179";

struct Archive {
    /// File name in the GitHub release.
    file: &'static str,
    sha256: &'static str,
    /// Path of the library inside the archive.
    member: &'static str,
    /// Destination under `vendor/pdfium/`.
    dest: &'static str,
}

const WINDOWS_X64: Archive = Archive {
    file: "pdfium-win-x64.tgz",
    sha256: "836a77c9053f624839c66010cddea7b675628a36b8831d2330178bb169d241b6",
    member: "bin/pdfium.dll",
    dest: "windows-x64/pdfium.dll",
};
const LINUX_X64: Archive = Archive {
    file: "pdfium-linux-x64.tgz",
    sha256: "b4766a6bf2856efbcc6c3cc7d6ae9022bdc6bb36ddc1acdd92d1f1873f773f4b",
    member: "lib/libpdfium.so",
    dest: "linux-x64/libpdfium.so",
};
const ANDROID: [Archive; 3] = [
    Archive {
        file: "pdfium-android-arm64.tgz",
        sha256: "e74f8d3deb968dcf7e09a15152f19393df932ffc4e519149e61e8e0ee15c9753",
        member: "lib/libpdfium.so",
        dest: "android/arm64-v8a/libpdfium.so",
    },
    Archive {
        file: "pdfium-android-arm.tgz",
        sha256: "e4270c933ba496681cde6274389b598d97383403acb75ec10fe8b8de1aa51007",
        member: "lib/libpdfium.so",
        dest: "android/armeabi-v7a/libpdfium.so",
    },
    Archive {
        file: "pdfium-android-x64.tgz",
        sha256: "fd7f3afdae094549e77b44a95e88ff00cb59e84ba5eb5fc79470ccf10c85ccf9",
        member: "lib/libpdfium.so",
        dest: "android/x86_64/libpdfium.so",
    },
];

pub fn fetch(root: &Path, target: &str) -> Result<()> {
    let archives: Vec<&Archive> = match target {
        "host" if cfg!(windows) => vec![&WINDOWS_X64],
        "host" if cfg!(target_os = "linux") => vec![&LINUX_X64],
        "host" => bail!("no prebuilt PDFium is pinned for this host"),
        "windows-x64" => vec![&WINDOWS_X64],
        "linux-x64" => vec![&LINUX_X64],
        "android" => ANDROID.iter().collect(),
        "all" => [&WINDOWS_X64, &LINUX_X64]
            .into_iter()
            .chain(&ANDROID)
            .collect(),
        other => bail!("unknown target `{other}`"),
    };
    let vendor = root.join("vendor").join("pdfium");
    for archive in archives {
        install(&vendor, archive).with_context(|| format!("installing {}", archive.file))?;
    }
    Ok(())
}

fn install(vendor: &Path, archive: &Archive) -> Result<()> {
    let dest = vendor.join(archive.dest);
    let stamp = stamp_path(&dest);
    if dest.is_file() && std::fs::read_to_string(&stamp).is_ok_and(|s| s.trim() == archive.sha256) {
        println!("{} is up to date", archive.dest);
        return Ok(());
    }
    let url = format!(
        "https://github.com/bblanchon/pdfium-binaries/releases/download/chromium%2F{RELEASE}/{}",
        archive.file
    );
    println!("downloading {url}");
    let bytes = download(&url)?;
    let digest = hex(&Sha256::digest(&bytes));
    if digest != archive.sha256 {
        bail!(
            "SHA-256 mismatch: expected {}, got {digest}",
            archive.sha256
        );
    }
    extract(&bytes, archive.member, &dest, vendor)?;
    std::fs::write(&stamp, archive.sha256)?;
    println!("installed {}", archive.dest);
    Ok(())
}

fn stamp_path(dest: &Path) -> PathBuf {
    let mut name = dest.file_name().unwrap_or_default().to_os_string();
    name.push(".sha256");
    dest.with_file_name(name)
}

fn download(url: &str) -> Result<Vec<u8>> {
    use ureq::tls::{RootCerts, TlsConfig, TlsProvider};
    let tls = TlsConfig::builder()
        .provider(TlsProvider::NativeTls)
        .root_certs(RootCerts::PlatformVerifier)
        .build();
    let agent = ureq::Agent::config_builder()
        .tls_config(tls)
        .build()
        .new_agent();
    let mut response = agent.get(url).call()?;
    Ok(response
        .body_mut()
        .with_config()
        .limit(64 * 1024 * 1024)
        .read_to_vec()?)
}

/// Writes the library and the license files (`LICENSE`, `licenses/`) of PDFium.
fn extract(tgz: &[u8], member: &str, dest: &Path, vendor: &Path) -> Result<()> {
    let mut tar = tar::Archive::new(flate2::read::GzDecoder::new(tgz));
    let mut found = false;
    for entry in tar.entries()? {
        let mut entry = entry?;
        if !entry.header().entry_type().is_file() {
            continue;
        }
        let path = entry.path()?.to_string_lossy().replace('\\', "/");
        let out = if path == member {
            found = true;
            dest.to_path_buf()
        } else if path == "LICENSE" || is_license_file(&path) {
            vendor.join(&path)
        } else {
            continue;
        };
        if let Some(parent) = out.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut data = Vec::new();
        entry.read_to_end(&mut data)?;
        std::fs::write(&out, data)?;
    }
    if !found {
        bail!("`{member}` is missing from the archive");
    }
    Ok(())
}

/// `licenses/<name>` with a plain file name, never a path that could escape.
fn is_license_file(path: &str) -> bool {
    path.strip_prefix("licenses/").is_some_and(|name| {
        !name.is_empty() && !name.contains(['/', '\\']) && !name.starts_with('.')
    })
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}
