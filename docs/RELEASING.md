# Releasing e-reader

Releases are built and published by GitHub Actions (`.github/workflows/release.yml`)
when a version tag is pushed. The workflow builds the Windows and Linux
packages and the signed Android APK, computes `SHA256SUMS.txt`, and creates the
GitHub release with generated notes.

## Only publish binaries built by GitHub Actions

Never upload a binary built on your own computer. Rust binaries contain the
absolute paths of the machine that built them (for example the folder of the
Cargo registry, inside your home folder), which would publish your user name.
Packages made by `cargo xtask dist` or `cargo xtask apk` on your computer are
for local testing only.

## One-time setup: the Android signing key

Android only installs updates signed with the same key as the installed app, so
create the key once and keep it safe.

1. Create a keystore with a neutral distinguished name, outside the repository:
   ```sh
   keytool -genkeypair -v -keystore e-reader-release.keystore -alias e-reader \
     -keyalg RSA -keysize 4096 -validity 10000 -dname "CN=e-reader"
   ```
   Use the same password for the keystore and the key (PKCS12 keystores
   require it).
2. Back it up, with its password, somewhere safe and private (a password
   manager, an encrypted drive). If it is lost, users will have to uninstall
   the app before installing a new version, and lose their library.
3. Never commit it: `*.keystore` and `*.jks` are ignored by Git, but keep the
   file outside the repository folder anyway.
4. In the repository settings on GitHub, under *Secrets and variables* >
   *Actions*, add two repository secrets:
   - `ANDROID_KEYSTORE_BASE64`: the keystore encoded in Base64, on one line.
     On Linux: `base64 -w0 e-reader-release.keystore`. On Windows (PowerShell):
     `[Convert]::ToBase64String([IO.File]::ReadAllBytes("e-reader-release.keystore"))`.
   - `ANDROID_KEYSTORE_PASSWORD`: its password.

Without these secrets the Android job of the release workflow fails with a
message that names them, and no release is created.

## Making a release

1. Update `version` in `[workspace.package]` of the root `Cargo.toml`, run
   `cargo xtask ci`, and commit (`chore: release 0.2.0`).
2. Create and push the tag; it must be the version prefixed with `v`:
   ```sh
   git tag v0.2.0
   git push origin v0.2.0
   ```
3. Follow the *Release* workflow in the *Actions* tab. When it succeeds, the
   release page lists the Windows `.zip`, the Linux `.tar.gz`, the Android
   `.apk` and `SHA256SUMS.txt`. Edit the generated notes if needed.

## Local signed APK (optional)

To test a signed release APK locally, point cargo-apk2 at the keystore:

```sh
export CARGO_APK_RELEASE_KEYSTORE=/path/to/e-reader-release.keystore
export CARGO_APK_RELEASE_KEYSTORE_PASSWORD=...
cargo xtask apk --release
```

Do not publish the result (see above).
