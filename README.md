[Version française](README.fr.md)

# e-reader

A lightweight reader for PDF, EPUB, CBZ and CBR books and folders of images,
for Android, Windows and Linux. Written in Rust.

[![Made with Slint](https://raw.githubusercontent.com/slint-ui/slint/master/logo/MadeWithSlint-logo-light.svg)](https://slint.dev)

| Library | EPUB, sepia theme | PDF search, dark theme |
|---|---|---|
| ![The library with its resume card](docs/screenshots/library.png) | ![A page of an EPUB book](docs/screenshots/reader-epub.png) | ![Search results in a PDF document](docs/screenshots/reader-pdf-search.png) |

The screenshots show the synthetic documents that `cargo xtask demo-files` generates.

## Features

- **Formats**: PDF, EPUB, CBZ, CBR, and folders of images (JPEG, PNG, WebP, GIF, BMP).
- **Two reading modes**: continuous vertical scrolling, as for webtoons, or one
  page at a time, as for novels. Each book remembers its own mode.
- **Page transitions**: a page that curls like paper, a slide, or none.
- **Library**: covers, a "continue reading" card, sorting and filtering, watched
  folders that are scanned again at startup.
- **Built-in file browser**, the same on every platform.
- **Reading tools**: table of contents, bookmarks, "go to page", text search
  (PDF and EPUB, with highlighted matches in PDF), password-protected PDF files.
- **Display**: light, sepia and dark themes, a dimmer, left-to-right or
  right-to-left reading (manga), fit to width, height or page, zoom.
- **EPUB typography**: font, size, line spacing, margins and justification,
  with the reading position kept when they change.
- **Languages**: English and French.
- Positions are saved as you read and restored exactly.

## Download

The [releases page](https://github.com/RTSBlood/e-reader/releases) has:

| Platform | File | Notes |
|---|---|---|
| Windows 10 and 11, x64 | `e-reader-<version>-windows-x64.zip` | unzip and run `e-reader.exe` |
| Linux, x64 | `e-reader-<version>-linux-x64.tar.gz` | see below |
| Android 8.0 and later, arm64 | `e-reader-<version>-android-arm64-v8a.apk` | install the APK; allow installing from this source |

`SHA256SUMS.txt` lists the checksums of these files. All of them are built by
GitHub Actions from the tagged source.

On Linux, extract the archive and run `./e-reader`. To add it to your
applications menu, copy `e-reader` and `libpdfium.so` together to a folder of
your choice (for example `~/.local/opt/e-reader/`), put a link to `e-reader` in
a folder of your `PATH`, then copy `e-reader.desktop` to
`~/.local/share/applications/` and `e-reader.svg` to
`~/.local/share/icons/hicolor/scalable/apps/`.

### Android notes

- e-reader reads your books where they are, so it asks for the **all files
  access** permission ("Manage all files"; on Android 8 to 10, the storage
  permission). Google Play does not accept this permission for a reader app,
  so e-reader is distributed through GitHub releases only.
- "Open with" from another app works when e-reader is not already running. If
  it is running, close it first. Files opened this way are copied into the
  app's storage and added to the library.
- 32-bit devices (`armeabi-v7a`) are not supported: the Slint renderer used on
  Android has no prebuilt build for them.

## Keyboard shortcuts (desktop)

| Key | Action |
|---|---|
| Right and Left arrows | next or previous page, following the reading direction (in right-to-left, Left moves forward) |
| Page Down, Space | forward one page, or 90% of the window when scrolling |
| Page Up, Shift+Space | back |
| Up and Down arrows | scroll by 120 px when scrolling |
| Home, End | first and last page |
| Ctrl + `+`, `-`, `0`; Ctrl + wheel | zoom in, zoom out, reset |
| Enter or right click | show or hide the reader menu |
| Ctrl+F, Ctrl+B, T, M | search, bookmark, contents, switch mode |
| F11 | full screen |
| Escape | close the panel, leave full screen, back to the library |
| Ctrl+O, Ctrl+`,` (library) | file browser, settings |

Single-letter shortcuts are off while you type in a text field. On the command
line, `e-reader <file>` opens a book directly and adds it to the library.

## Privacy

e-reader never connects to the network: no account, no telemetry, no update
check. The Android app does not even have the `INTERNET` permission. Settings,
the library and reading positions stay on your device: on Android they are
left out of the system backup and of transfers to a new phone. Logs never
contain the text of your documents, and file paths only appear at the debug
level.

## Building from source

### Desktop (Windows, Linux)

1. Install Rust with [rustup](https://rustup.rs). The toolchain version is
   pinned in `rust-toolchain.toml` and installed automatically.
2. On Linux, install the development packages that Slint needs. On Debian and
   Ubuntu:
   ```sh
   sudo apt install libfontconfig1-dev libxkbcommon-dev libwayland-dev libssl-dev pkg-config
   ```
3. Download PDFium (pinned version, checked against its SHA-256), then run:
   ```sh
   cargo xtask fetch-pdfium
   cargo run --release -p e-reader
   ```

`cargo xtask dist --target windows` or `--target linux` builds the release
archive into `dist/` (it needs [cargo-about](https://github.com/EmbarkStudios/cargo-about)
for the third-party notices: `cargo install cargo-about --locked --features cli`).

### Android

1. Install the Android SDK (with Android Studio or the command-line tools),
   then with `sdkmanager`: `platforms;android-35`, `build-tools;35.0.0` and
   `ndk;30.0.16248370` (NDK r30 or later). Install a JDK (17 or later).
2. Set `ANDROID_HOME` to the SDK folder (`cargo xtask apk` also looks in the
   default Android Studio location).
3. Add the Rust target and the packaging tool:
   ```sh
   rustup target add aarch64-linux-android
   cargo install cargo-apk2 --version 1.6.0 --locked
   ```
4. Build the debug APK into `dist/`, then install it on a device with USB
   debugging enabled:
   ```sh
   cargo xtask fetch-pdfium --target android
   cargo xtask apk
   adb install dist/e-reader-0.1.0-android-arm64-v8a-debug.apk
   ```

`cargo xtask apk --release` builds a signed APK; see
[docs/RELEASING.md](docs/RELEASING.md).

### Development

| Command | Purpose |
|---|---|
| `cargo xtask ci` | format check, Clippy, tests, then the privacy check |
| `cargo xtask privacy` | fail if tracked files or commits contain personal data |
| `cargo xtask demo-files` | write the synthetic test documents into `target/demo/` |
| `cargo xtask icons` | regenerate the Windows icon from its SVG source |
| `cargo xtask licenses` | write the third-party notices into `target/licenses/` |
| `cargo run -p e-reader --features devtools -- --snapshot shot.png` | screenshots and scripted checks (options in `crates/app/src/devtools.rs`) |
| `cargo run -p e-reader-core --example render -- <file> --page 3` | render a page to PNG without the interface |

## License

e-reader is licensed under either of the [Apache License, Version 2.0](LICENSE-APACHE)
or the [MIT license](LICENSE-MIT), at your option.

Unless you explicitly state otherwise, any contribution intentionally submitted
for inclusion in e-reader, as defined in the Apache-2.0 license, shall be dual
licensed as above, without any additional terms or conditions.

## Third-party components

| Component | Use | License |
|---|---|---|
| [Slint](https://slint.dev) | user interface | Slint Royalty-free License 2.0 |
| [PDFium](https://pdfium.googlesource.com/pdfium/), built by [pdfium-binaries](https://github.com/bblanchon/pdfium-binaries) | PDF rendering | BSD-3-Clause, and the licenses of its components |
| [Literata](https://github.com/googlefonts/literata) | EPUB reading font | SIL Open Font License 1.1 |
| [Lucide](https://lucide.dev) | icons | ISC |
| [cosmic-text](https://github.com/pop-os/cosmic-text) | EPUB text layout | MIT or Apache-2.0 |
| [rars](https://crates.io/crates/rars) | CBR (RAR) archives | MIT or Apache-2.0 |
| Other Rust crates | see `THIRD-PARTY-NOTICES.html` in each package | permissive licenses only |

The full notices ship with every package, and the About screen of the app
lists the main components.
