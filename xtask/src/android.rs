//! `cargo xtask apk`: packages the Android application with `cargo-apk2`,
//! one APK per ABI, and checks what Android requires of it.

use crate::licenses;
use anyhow::{Context, Result, bail};
use std::path::{Path, PathBuf};
use std::process::Command;

const VERSION: &str = env!("CARGO_PKG_VERSION");
/// Must match `target_sdk_version` in `crates/app/Cargo.toml`.
const TARGET_SDK: u32 = 35;
/// Oldest NDK the project is tested with (r30).
const MIN_NDK_MAJOR: u32 = 30;
const INSTALL_APK2: &str = "cargo install cargo-apk2 --version 1.6.0 --locked";

/// An Android ABI and its Rust target.
struct Abi {
    name: &'static str,
    triple: &'static str,
    is_64_bit: bool,
    /// Part of the releases (`--abi all`).
    published: bool,
}

const ABIS: [Abi; 3] = [
    Abi {
        name: "arm64-v8a",
        triple: "aarch64-linux-android",
        is_64_bit: true,
        published: true,
    },
    // Not published: rust-skia has no prebuilt Skia for this target, so it
    // only builds where Skia can be compiled from source.
    Abi {
        name: "armeabi-v7a",
        triple: "armv7-linux-androideabi",
        is_64_bit: false,
        published: false,
    },
    // For the emulator only.
    Abi {
        name: "x86_64",
        triple: "x86_64-linux-android",
        is_64_bit: true,
        published: false,
    },
];

/// The Android tools found on this machine.
struct Toolchain {
    sdk: PathBuf,
    ndk: PathBuf,
    build_tools: PathBuf,
    android_jar: PathBuf,
}

/// Builds one APK per ABI in `abi` (`all` = the published ones) into `dist/`.
pub fn apk(root: &Path, release: bool, abi: &str) -> Result<()> {
    let abis: Vec<&Abi> = match abi {
        "all" => ABIS.iter().filter(|a| a.published).collect(),
        name => vec![ABIS.iter().find(|a| a.name == name).with_context(|| {
            format!("unknown ABI `{name}` (arm64-v8a, armeabi-v7a, x86_64 or all)")
        })?],
    };
    let tools = Toolchain::find()?;
    check_cargo_apk2(root)?;
    for abi in &abis {
        prepare_runtime_libs(root, &tools, abi)?;
    }
    stage_manifest(root)?;
    stage_assets(root, release)?;

    let profile = if release { "release" } else { "debug" };
    let dist = root.join("dist");
    std::fs::create_dir_all(&dist)?;
    for abi in &abis {
        let mut args = vec![
            "apk2", "build", "-p", "e-reader", "--lib", "--target", abi.triple,
        ];
        if release {
            args.push("--release");
            if std::env::var_os("CARGO_APK_RELEASE_KEYSTORE").is_none()
                || std::env::var_os("CARGO_APK_RELEASE_KEYSTORE_PASSWORD").is_none()
            {
                bail!(
                    "a release APK must be signed: set CARGO_APK_RELEASE_KEYSTORE (path to the \
                     keystore) and CARGO_APK_RELEASE_KEYSTORE_PASSWORD, see docs/RELEASING.md"
                );
            }
        }
        cargo_with(root, &tools, &args)?;
        let built = root
            .join("target")
            .join(profile)
            .join("apk")
            .join("e-reader.apk");
        let suffix = if release { "" } else { "-debug" };
        let name = format!("e-reader-{VERSION}-android-{}{suffix}.apk", abi.name);
        let out = dist.join(&name);
        std::fs::copy(&built, &out)
            .with_context(|| format!("cargo-apk2 left no APK at {}", built.display()))?;
        check_apk(root, &tools, abi, profile, &out)?;
        println!("wrote dist/{name}");
    }
    Ok(())
}

impl Toolchain {
    fn find() -> Result<Self> {
        let sdk = sdk_dir().context(
            "Android SDK not found: set ANDROID_HOME (Android Studio installs it in \
             %LOCALAPPDATA%\\Android\\Sdk on Windows, ~/Android/Sdk on Linux)",
        )?;
        let ndk = ndk_dir(&sdk)?;
        let build_tools = newest_version(&sdk.join("build-tools"))
            .map(|(_, dir)| dir)
            .context("no Android build-tools: install `build-tools;35.0.0` with sdkmanager")?;
        let android_jar = match std::env::var_os("ANDROID_JAR") {
            Some(jar) => PathBuf::from(jar),
            None => sdk
                .join("platforms")
                .join(format!("android-{TARGET_SDK}"))
                .join("android.jar"),
        };
        if !android_jar.is_file() {
            bail!(
                "{} is missing: install `platforms;android-{TARGET_SDK}` with sdkmanager",
                android_jar.display()
            );
        }
        Ok(Toolchain {
            sdk,
            ndk,
            build_tools,
            android_jar,
        })
    }

    fn tool(&self, dir: &Path, name: &str) -> PathBuf {
        let exe = dir.join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
        if exe.exists() || !cfg!(windows) {
            exe
        } else {
            // Some build-tools are batch files on Windows.
            dir.join(format!("{name}.bat"))
        }
    }

    fn readelf(&self) -> PathBuf {
        let host = match std::env::consts::OS {
            "windows" => "windows-x86_64",
            "macos" => "darwin-x86_64",
            _ => "linux-x86_64",
        };
        let bin = self
            .ndk
            .join("toolchains/llvm/prebuilt")
            .join(host)
            .join("bin");
        self.tool(&bin, "llvm-readelf")
    }
}

fn sdk_dir() -> Option<PathBuf> {
    for var in ["ANDROID_HOME", "ANDROID_SDK_ROOT"] {
        if let Some(dir) = std::env::var_os(var).map(PathBuf::from)
            && dir.is_dir()
        {
            return Some(dir);
        }
    }
    let default = if cfg!(windows) {
        PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("Android/Sdk")
    } else if cfg!(target_os = "macos") {
        PathBuf::from(std::env::var_os("HOME")?).join("Library/Android/sdk")
    } else {
        PathBuf::from(std::env::var_os("HOME")?).join("Android/Sdk")
    };
    default.is_dir().then_some(default)
}

fn ndk_dir(sdk: &Path) -> Result<PathBuf> {
    for var in ["ANDROID_NDK_ROOT", "ANDROID_NDK_HOME", "NDK_HOME"] {
        if let Some(dir) = std::env::var_os(var).map(PathBuf::from)
            && dir.is_dir()
        {
            return Ok(dir);
        }
    }
    match newest_version(&sdk.join("ndk")) {
        Some((major, dir)) if major >= MIN_NDK_MAJOR => Ok(dir),
        _ => bail!(
            "Android NDK r{MIN_NDK_MAJOR} or newer not found: install it with sdkmanager \
             (`ndk;30.0.16248370`) or set ANDROID_NDK_ROOT"
        ),
    }
}

/// The subfolder of `dir` with the highest numeric version (`35.0.0`, `30.0.16248370`).
fn newest_version(dir: &Path) -> Option<(u32, PathBuf)> {
    let mut best: Option<(Vec<u32>, PathBuf)> = None;
    for entry in std::fs::read_dir(dir).ok()?.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let Ok(version) = name
            .split('.')
            .map(str::parse)
            .collect::<Result<Vec<u32>, _>>()
        else {
            continue; // `android-37.0`-style or preview folders
        };
        if best.as_ref().is_none_or(|(v, _)| version > *v) {
            best = Some((version, entry.path()));
        }
    }
    best.map(|(v, dir)| (v[0], dir))
}

/// Runs `cargo <args>` with the Android variables that cargo-apk2 and the
/// build scripts of Slint read.
fn cargo_with(root: &Path, tools: &Toolchain, args: &[&str]) -> Result<()> {
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
    println!("> cargo {}", args.join(" "));
    // cargo-apk2 compiles the generated R.java for the default class version
    // of the JDK, which d8 may not read yet (JDK 25 with build-tools 36):
    // Java 17 classes are read by every d8 in use. Options given on the
    // command line, such as Slint's own, still take precedence.
    let javac = std::env::var("JDK_JAVAC_OPTIONS").unwrap_or_default();
    let javac = format!("{javac} -source 17 -target 17");
    let status = Command::new(cargo)
        .args(args)
        .current_dir(root)
        .env("JDK_JAVAC_OPTIONS", javac.trim())
        .env("ANDROID_HOME", &tools.sdk)
        .env("ANDROID_SDK_ROOT", &tools.sdk)
        .env("ANDROID_NDK_ROOT", &tools.ndk)
        .env("ANDROID_NDK_HOME", &tools.ndk)
        // Slint looks for the newest platform folder, which may not be a plain number.
        .env("ANDROID_JAR", &tools.android_jar)
        .status()
        .context("failed to start cargo")?;
    if !status.success() {
        bail!("`cargo {}` failed", args.join(" "));
    }
    Ok(())
}

fn check_cargo_apk2(root: &Path) -> Result<()> {
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
    let found = Command::new(cargo)
        .args(["apk2", "--version"])
        .current_dir(root)
        .output()
        .is_ok_and(|out| out.status.success());
    if !found {
        bail!("cargo-apk2 is not installed: run `{INSTALL_APK2}`");
    }
    Ok(())
}

/// PDFium must be next to the application; if it was linked against the
/// shared C++ library, that library must be packaged too.
fn prepare_runtime_libs(root: &Path, tools: &Toolchain, abi: &Abi) -> Result<()> {
    let dir = root.join("vendor/pdfium/android").join(abi.name);
    let pdfium = dir.join("libpdfium.so");
    if !pdfium.is_file() {
        bail!(
            "{} is missing: run `cargo xtask fetch-pdfium --target android`",
            pdfium.display()
        );
    }
    if needed_libs(tools, &pdfium)?
        .iter()
        .any(|l| l == "libc++_shared.so")
    {
        let host = tools.readelf();
        let sysroot = host
            .parent()
            .and_then(Path::parent)
            .context("unexpected NDK layout")?
            .join("sysroot/usr/lib");
        let triple = if abi.name == "armeabi-v7a" {
            "arm-linux-androideabi"
        } else {
            abi.triple
        };
        let lib = sysroot.join(triple).join("libc++_shared.so");
        std::fs::copy(&lib, dir.join("libc++_shared.so"))
            .with_context(|| format!("copying {}", lib.display()))?;
    }
    Ok(())
}

/// Writes the manifest that cargo-apk2 packages: the one of the
/// repository, with the version of the workspace.
fn stage_manifest(root: &Path) -> Result<()> {
    let source = root.join("crates/app/android/AndroidManifest.xml");
    let xml = std::fs::read_to_string(&source)?;
    if xml.matches("<manifest ").count() != 1 || xml.contains("android:versionCode") {
        bail!(
            "{} must have one <manifest> tag, without a version",
            source.display()
        );
    }
    let version = format!(
        "<manifest android:versionCode=\"{}\" android:versionName=\"{VERSION}\" ",
        version_code(VERSION)?
    );
    let dir = root.join("target/android");
    std::fs::create_dir_all(&dir)?;
    std::fs::write(
        dir.join("AndroidManifest.xml"),
        xml.replacen("<manifest ", &version, 1),
    )?;
    Ok(())
}

/// The Android version code of `version` (`1.2.3` gives 1002003): it grows
/// with every release.
fn version_code(version: &str) -> Result<u32> {
    let core = version.split(['-', '+']).next().unwrap_or(version);
    let parts: Vec<u32> = core
        .split('.')
        .map(str::parse)
        .collect::<Result<_, _>>()
        .with_context(|| format!("version `{version}` is not major.minor.patch"))?;
    match parts[..] {
        [major, minor, patch] if major < 2000 && minor < 1000 && patch < 1000 => {
            Ok(major * 1_000_000 + minor * 1_000 + patch)
        }
        _ => bail!("version `{version}` does not fit an Android version code"),
    }
}

/// Puts the licenses at the root of the folder that cargo-apk2 packages as
/// assets.
/// Release APKs get freshly generated notices; debug ones the last ones made.
fn stage_assets(root: &Path, release: bool) -> Result<()> {
    let dir = root.join("target/android/assets");
    if dir.exists() {
        std::fs::remove_dir_all(&dir)?;
    }
    std::fs::create_dir_all(&dir)?;
    licenses::copy_files(root, &dir, true)?;
    let notices = if release {
        licenses::run(root)?
    } else {
        root.join("target/licenses").join(licenses::NOTICES)
    };
    if notices.is_file() {
        std::fs::copy(&notices, dir.join(licenses::NOTICES))?;
    } else {
        println!("note: no third-party notices in this debug APK (run `cargo xtask licenses`)");
    }
    Ok(())
}

/// Checks the packaged APK: page alignment of the native libraries (needed
/// on 16 KiB page devices), no network permission, and no Android backup.
fn check_apk(root: &Path, tools: &Toolchain, abi: &Abi, profile: &str, apk: &Path) -> Result<()> {
    if abi.is_64_bit {
        let libs = [
            root.join("target")
                .join(abi.triple)
                .join(profile)
                .join("libe_reader.so"),
            root.join("vendor/pdfium/android")
                .join(abi.name)
                .join("libpdfium.so"),
        ];
        for lib in &libs {
            let align = load_alignment(tools, lib)?;
            if align < 0x4000 {
                bail!(
                    "{} is aligned on {align} bytes, Android needs 16 KiB",
                    lib.display()
                );
            }
        }
    }
    let zipalign = tools.tool(&tools.build_tools, "zipalign");
    let out = Command::new(&zipalign)
        .args(["-c", "-P", "16", "4"])
        .arg(apk)
        .output()
        .with_context(|| format!("failed to start {}", zipalign.display()))?;
    if !out.status.success() {
        bail!(
            "{} is not aligned for 16 KiB pages:\n{}",
            apk.display(),
            String::from_utf8_lossy(&out.stdout)
        );
    }
    let aapt2 = tools.tool(&tools.build_tools, "aapt2");
    let out = Command::new(&aapt2)
        .args(["dump", "permissions"])
        .arg(apk)
        .output()
        .with_context(|| format!("failed to start {}", aapt2.display()))?;
    let permissions = String::from_utf8_lossy(&out.stdout);
    if !out.status.success() {
        bail!("aapt2 could not read {}", apk.display());
    }
    if permissions.contains("android.permission.INTERNET") {
        bail!("{} asks for the network permission", apk.display());
    }
    let out = Command::new(&aapt2)
        .args(["dump", "xmltree", "--file", "AndroidManifest.xml"])
        .arg(apk)
        .output()
        .with_context(|| format!("failed to start {}", aapt2.display()))?;
    if !out.status.success() {
        bail!("aapt2 could not read the manifest of {}", apk.display());
    }
    let manifest = String::from_utf8_lossy(&out.stdout);
    if !keeps_data_on_device(&manifest) {
        bail!(
            "{} lets Android back up or transfer the app's data: the manifest needs \
             allowBackup=\"false\" and dataExtractionRules",
            apk.display()
        );
    }
    Ok(())
}

/// True when the manifest dump of `aapt2 dump xmltree` turns off Android
/// backup and sets the data extraction rules (device-to-device transfer).
fn keeps_data_on_device(manifest: &str) -> bool {
    let attribute = |name: &str| {
        manifest
            .lines()
            .map(str::trim)
            .find(|l| l.starts_with("A: ") && l.contains(&format!("android:{name}(")))
            .and_then(|l| l.rsplit_once('=').map(|(_, value)| value.to_owned()))
    };
    attribute("allowBackup").as_deref() == Some("false")
        && attribute("dataExtractionRules").is_some_and(|v| v.starts_with('@'))
}

fn readelf(tools: &Toolchain, flags: &str, lib: &Path) -> Result<String> {
    let out = Command::new(tools.readelf())
        .arg(flags)
        .arg(lib)
        .output()
        .context("failed to start llvm-readelf from the NDK")?;
    if !out.status.success() {
        bail!("llvm-readelf failed on {}", lib.display());
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

fn needed_libs(tools: &Toolchain, lib: &Path) -> Result<Vec<String>> {
    let dynamic = readelf(tools, "-d", lib)?;
    Ok(dynamic
        .lines()
        .filter(|l| l.contains("(NEEDED)"))
        .filter_map(|l| Some(l.split_once('[')?.1.trim_end_matches(']').to_owned()))
        .collect())
}

/// The smallest alignment of the loadable segments of `lib`.
fn load_alignment(tools: &Toolchain, lib: &Path) -> Result<u64> {
    let headers = readelf(tools, "-lW", lib)?;
    headers
        .lines()
        .filter(|l| l.trim_start().starts_with("LOAD"))
        .map(|l| {
            let field = l.split_whitespace().last().unwrap_or_default();
            u64::from_str_radix(field.trim_start_matches("0x"), 16)
                .with_context(|| format!("unexpected segment line in {}", lib.display()))
        })
        .try_fold(u64::MAX, |min, align| Ok(min.min(align?)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_codes_grow_with_versions() {
        assert_eq!(version_code("0.1.0").unwrap(), 1_000);
        assert_eq!(version_code("1.2.3").unwrap(), 1_002_003);
        assert_eq!(version_code("2.0.0-rc.1").unwrap(), 2_000_000);
        assert!(version_code("1.2").is_err());
        assert!(version_code("1.1000.0").is_err());
    }

    #[test]
    fn backup_check_reads_the_manifest_dump() {
        const NS: &str = "http://schemas.android.com/apk/res/android";
        let dump = |backup: &str, rules: bool| {
            let mut s = format!(
                "N: android={NS} (line=5)\n  E: manifest (line=5)\n    E: application (line=18)\n\
                 \x20     A: {NS}:allowBackup(0x01010280)={backup}\n"
            );
            if rules {
                s += &format!("      A: {NS}:dataExtractionRules(0x0101063e)=@0x7f040000\n");
            }
            s
        };
        assert!(keeps_data_on_device(&dump("false", true)));
        assert!(!keeps_data_on_device(&dump("true", true)));
        assert!(!keeps_data_on_device(&dump("false", false)));
        assert!(!keeps_data_on_device("E: application (line=18)\n"));
    }

    #[test]
    fn picks_the_newest_numeric_version() {
        let dir = tempfile_dir();
        for name in ["27.2.12479018", "30.0.16248370", "android-37.0", "9.0.0"] {
            std::fs::create_dir_all(dir.join(name)).unwrap();
        }
        let (major, path) = newest_version(&dir).unwrap();
        assert_eq!(major, 30);
        assert!(path.ends_with("30.0.16248370"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    fn tempfile_dir() -> PathBuf {
        let dir = std::env::temp_dir().join(format!("xtask-android-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }
}
