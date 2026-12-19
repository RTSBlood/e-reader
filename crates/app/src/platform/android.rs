//! Android: data folders, storage roots, file access permission, screen
//! kept on, links and files received from other applications. All JNI code
//! of the application is here.

use super::Dirs;
use crate::PlaceKind;
use jni::errors::Result as JniResult;
use jni::objects::{JObject, JObjectArray, JString, JValue};
use jni::{Env, JavaVM, jni_sig, jni_str};
use slint::android::AndroidApp;
use slint::android::android_activity::WindowManagerFlags;
use std::path::PathBuf;
use std::sync::OnceLock;

static APP: OnceLock<AndroidApp> = OnceLock::new();
static DIRS: OnceLock<Dirs> = OnceLock::new();

/// Keeps the activity handle and the internal folder of the application.
pub fn init(app: &AndroidApp) {
    let _ = APP.set(app.clone());
    if let Some(internal) = app.internal_data_path() {
        let _ = DIRS.set(Dirs {
            config: internal.clone(),
            data: internal.clone(),
            cache: internal.join("cache"),
        });
    }
}

pub fn dirs() -> Dirs {
    DIRS.get()
        .cloned()
        .unwrap_or_else(|| Dirs::under(std::env::temp_dir().join("e-reader")))
}

/// The library is packaged with the application and found by name.
pub fn pdfium_candidates() -> Vec<PathBuf> {
    vec![PathBuf::from("libpdfium.so")]
}

/// Runs `f` with a JNI environment attached to this thread and the activity.
/// A Java exception is cleared and turns into `None`.
fn with_activity<T>(f: impl FnOnce(&mut Env, &JObject) -> JniResult<T>) -> Option<T> {
    let app = APP.get()?;
    // SAFETY: `vm_as_ptr` is the JavaVM of this process, valid for its whole life.
    let vm = unsafe { JavaVM::from_raw(app.vm_as_ptr().cast()) };
    let result = vm.attach_current_thread(|env| {
        // SAFETY: `activity_as_ptr` is a global reference to the running
        // activity, kept alive by the native activity glue; it is only borrowed here.
        let activity = unsafe { JObject::from_raw(env, app.activity_as_ptr().cast()) };
        let result = f(env, &activity);
        if env.exception_check() {
            env.exception_clear();
        }
        // The reference belongs to the native activity glue: never delete it.
        std::mem::forget(activity);
        result
    });
    match result {
        Ok(value) => Some(value),
        Err(err) => {
            log::warn!("Android call failed: {err}");
            None
        }
    }
}

fn sdk_int(env: &mut Env) -> JniResult<i32> {
    env.get_static_field(
        jni_str!("android/os/Build$VERSION"),
        jni_str!("SDK_INT"),
        jni_sig!("I"),
    )?
    .i()
}

fn java_string(env: &mut Env, obj: JObject) -> JniResult<String> {
    let string = env.cast_local::<JString>(obj)?;
    Ok(string.mutf8_chars(env)?.into())
}

fn package_name(env: &mut Env, activity: &JObject) -> JniResult<String> {
    let name = env
        .call_method(
            activity,
            jni_str!("getPackageName"),
            jni_sig!("()Ljava/lang/String;"),
            &[],
        )?
        .l()?;
    java_string(env, name)
}

fn absolute_path(env: &mut Env, file: &JObject) -> JniResult<String> {
    let path = env
        .call_method(
            file,
            jni_str!("getAbsolutePath"),
            jni_sig!("()Ljava/lang/String;"),
            &[],
        )?
        .l()?;
    java_string(env, path)
}

fn parse_uri<'local>(env: &mut Env<'local>, text: &str) -> JniResult<JObject<'local>> {
    let text = env.new_string(text)?;
    env.call_static_method(
        jni_str!("android/net/Uri"),
        jni_str!("parse"),
        jni_sig!("(Ljava/lang/String;)Landroid/net/Uri;"),
        &[JValue::Object(&text)],
    )?
    .l()
}

fn start_activity(
    env: &mut Env,
    activity: &JObject,
    action: &str,
    uri: Option<&JObject>,
) -> JniResult<()> {
    let action = env.new_string(action)?;
    let intent = match uri {
        Some(uri) => env.new_object(
            jni_str!("android/content/Intent"),
            jni_sig!("(Ljava/lang/String;Landroid/net/Uri;)V"),
            &[JValue::Object(&action), JValue::Object(uri)],
        )?,
        None => env.new_object(
            jni_str!("android/content/Intent"),
            jni_sig!("(Ljava/lang/String;)V"),
            &[JValue::Object(&action)],
        )?,
    };
    env.call_method(
        activity,
        jni_str!("startActivity"),
        jni_sig!("(Landroid/content/Intent;)V"),
        &[JValue::Object(&intent)],
    )?;
    Ok(())
}

/// Whether e-reader may read the files of the device.
pub fn has_storage_access() -> bool {
    with_activity(|env, activity| {
        if sdk_int(env)? >= 30 {
            env.call_static_method(
                jni_str!("android/os/Environment"),
                jni_str!("isExternalStorageManager"),
                jni_sig!("()Z"),
                &[],
            )?
            .z()
        } else {
            let permission = env.new_string("android.permission.READ_EXTERNAL_STORAGE")?;
            let granted = env
                .call_method(
                    activity,
                    jni_str!("checkSelfPermission"),
                    jni_sig!("(Ljava/lang/String;)I"),
                    &[JValue::Object(&permission)],
                )?
                .i()?;
            Ok(granted == 0)
        }
    })
    .unwrap_or(false)
}

/// Opens the system screen that grants access to all files (Android 11+),
/// or asks for the read permission (Android 8 to 10).
pub fn request_storage_access() {
    with_activity(|env, activity| {
        if sdk_int(env)? >= 30 {
            let package = package_name(env, activity)?;
            let uri = parse_uri(env, &format!("package:{package}"))?;
            if start_activity(
                env,
                activity,
                "android.settings.MANAGE_APP_ALL_FILES_ACCESS_PERMISSION",
                Some(&uri),
            )
            .is_err()
            {
                env.exception_clear();
                start_activity(
                    env,
                    activity,
                    "android.settings.MANAGE_ALL_FILES_ACCESS_PERMISSION",
                    None,
                )?;
            }
        } else {
            let permission = env.new_string("android.permission.READ_EXTERNAL_STORAGE")?;
            let array = env.new_object_array(1, jni_str!("java/lang/String"), JObject::null())?;
            array.set_element(env, 0, &permission)?;
            env.call_method(
                activity,
                jni_str!("requestPermissions"),
                jni_sig!("([Ljava/lang/String;I)V"),
                &[JValue::Object(&array), JValue::Int(1)],
            )?;
        }
        Ok(())
    });
}

/// Internal storage and SD cards, for the file browser.
pub fn places() -> Vec<(PlaceKind, String, PathBuf)> {
    with_activity(|env, activity| {
        let package = package_name(env, activity)?;
        let primary = env
            .call_static_method(
                jni_str!("android/os/Environment"),
                jni_str!("getExternalStorageDirectory"),
                jni_sig!("()Ljava/io/File;"),
                &[],
            )?
            .l()?;
        let primary = absolute_path(env, &primary)?;
        let mut places = vec![(PlaceKind::Internal, String::new(), PathBuf::from(&primary))];
        let dirs = env
            .call_method(
                activity,
                jni_str!("getExternalFilesDirs"),
                jni_sig!("(Ljava/lang/String;)[Ljava/io/File;"),
                &[JValue::Object(&JObject::null())],
            )?
            .l()?;
        let dirs = env.cast_local::<JObjectArray>(dirs)?;
        let suffix = format!("/Android/data/{package}/files");
        for index in 0..dirs.len(env)? {
            let dir = dirs.get_element(env, index)?;
            if dir.is_null() {
                continue;
            }
            let path = absolute_path(env, &dir)?;
            let Some(root) = path.strip_suffix(&suffix) else {
                continue;
            };
            if root != primary {
                let name = root.rsplit('/').next().unwrap_or(root).to_string();
                places.push((PlaceKind::Card, name, PathBuf::from(root)));
            }
        }
        Ok(places)
    })
    .unwrap_or_default()
}

/// Folder the file browser shows first.
pub fn home_dir() -> PathBuf {
    places()
        .into_iter()
        .next()
        .map_or_else(|| PathBuf::from("/storage/emulated/0"), |p| p.2)
}

pub fn open_url(url: &str) {
    with_activity(|env, activity| {
        let uri = parse_uri(env, url)?;
        start_activity(env, activity, "android.intent.action.VIEW", Some(&uri))
    });
}

/// Android ships the notices inside the application: the releases page lists them.
pub fn licenses_file() -> Option<PathBuf> {
    None
}

pub fn set_keep_screen_on(on: bool) {
    if let Some(app) = APP.get() {
        let flag = WindowManagerFlags::KEEP_SCREEN_ON;
        if on {
            app.set_window_flags(flag, WindowManagerFlags::empty());
        } else {
            app.set_window_flags(WindowManagerFlags::empty(), flag);
        }
    }
}

/// The file another application asked e-reader to open at launch, copied
/// into `imports/` when it comes from a content provider. Reads the disk:
/// call it off the interface thread.
pub fn opened_with(imports: PathBuf) -> Option<PathBuf> {
    with_activity(|env, activity| {
        let intent = env
            .call_method(
                activity,
                jni_str!("getIntent"),
                jni_sig!("()Landroid/content/Intent;"),
                &[],
            )?
            .l()?;
        if intent.is_null() {
            return Ok(None);
        }
        let uri = env
            .call_method(
                &intent,
                jni_str!("getData"),
                jni_sig!("()Landroid/net/Uri;"),
                &[],
            )?
            .l()?;
        if uri.is_null() {
            return Ok(None);
        }
        let scheme = env
            .call_method(
                &uri,
                jni_str!("getScheme"),
                jni_sig!("()Ljava/lang/String;"),
                &[],
            )?
            .l()?;
        let scheme = if scheme.is_null() {
            String::new()
        } else {
            java_string(env, scheme)?
        };
        if scheme == "file" {
            let path = env
                .call_method(
                    &uri,
                    jni_str!("getPath"),
                    jni_sig!("()Ljava/lang/String;"),
                    &[],
                )?
                .l()?;
            return Ok(Some(PathBuf::from(java_string(env, path)?)));
        }
        let resolver = env
            .call_method(
                activity,
                jni_str!("getContentResolver"),
                jni_sig!("()Landroid/content/ContentResolver;"),
                &[],
            )?
            .l()?;
        let mime = env
            .call_method(
                &resolver,
                jni_str!("getType"),
                jni_sig!("(Landroid/net/Uri;)Ljava/lang/String;"),
                &[JValue::Object(&uri)],
            )?
            .l()?;
        let mime = if mime.is_null() {
            String::new()
        } else {
            java_string(env, mime)?
        };
        let mode = env.new_string("r")?;
        let descriptor = env
            .call_method(
                &resolver,
                jni_str!("openFileDescriptor"),
                jni_sig!("(Landroid/net/Uri;Ljava/lang/String;)Landroid/os/ParcelFileDescriptor;"),
                &[JValue::Object(&uri), JValue::Object(&mode)],
            )?
            .l()?;
        if descriptor.is_null() {
            return Ok(None);
        }
        // The name is a nicety: without it the file gets a generated one.
        let name = display_name(env, &resolver, &uri).unwrap_or_else(|_| {
            env.exception_clear();
            None
        });
        let fd = env
            .call_method(&descriptor, jni_str!("detachFd"), jni_sig!("()I"), &[])?
            .i()?;
        Ok(copy_import(fd, name.as_deref(), &mime, &imports))
    })
    .flatten()
}

/// The name of the file behind `uri`, as its content provider shows it.
fn display_name(env: &mut Env, resolver: &JObject, uri: &JObject) -> JniResult<Option<String>> {
    let null = JObject::null();
    let cursor = env
        .call_method(
            resolver,
            jni_str!("query"),
            jni_sig!(
                "(Landroid/net/Uri;[Ljava/lang/String;Ljava/lang/String;[Ljava/lang/String;Ljava/lang/String;)Landroid/database/Cursor;"
            ),
            &[
                JValue::Object(uri),
                JValue::Object(&null),
                JValue::Object(&null),
                JValue::Object(&null),
                JValue::Object(&null),
            ],
        )?
        .l()?;
    if cursor.is_null() {
        return Ok(None);
    }
    let mut name = None;
    if env
        .call_method(&cursor, jni_str!("moveToFirst"), jni_sig!("()Z"), &[])?
        .z()?
    {
        let column = env.new_string("_display_name")?;
        let index = env
            .call_method(
                &cursor,
                jni_str!("getColumnIndex"),
                jni_sig!("(Ljava/lang/String;)I"),
                &[JValue::Object(&column)],
            )?
            .i()?;
        if index >= 0 {
            let value = env
                .call_method(
                    &cursor,
                    jni_str!("getString"),
                    jni_sig!("(I)Ljava/lang/String;"),
                    &[JValue::Int(index)],
                )?
                .l()?;
            if !value.is_null() {
                name = Some(java_string(env, value)?);
            }
        }
    }
    env.call_method(&cursor, jni_str!("close"), jni_sig!("()V"), &[])?;
    Ok(name)
}

/// Copies the content behind a detached file descriptor into `imports/`.
fn copy_import(
    fd: i32,
    name: Option<&str>,
    mime: &str,
    imports: &std::path::Path,
) -> Option<PathBuf> {
    use std::os::fd::FromRawFd;
    // SAFETY: `detachFd` handed over this descriptor: this file now owns it and closes it.
    let file = unsafe { std::fs::File::from_raw_fd(fd) };
    match crate::imports::store(file, name, mime, imports) {
        Ok(path) => Some(path),
        Err(err) => {
            log::warn!("cannot copy the received file: {err}");
            None
        }
    }
}
