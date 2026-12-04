//! Dialogs on Android: the system's document picker for open and save, and an
//! `AlertDialog` for a message.
//!
//! Each runs on the task thread that asked, as on the desktop, and that
//! thread waits for the answer. The picker answers in
//! `Activity.onActivityResult`, which `NativeActivity` drops, and an
//! `AlertDialog` has to be built on the UI thread, which native code cannot
//! post to; so both go through `DeweyActivity`
//! (`scripts/android/DeweyActivity.java`), which reports back through the two
//! native methods here. Without it — an APK built with no JDK — the
//! application gets `NullDialogBackend`, which answers as if cancelled.
//!
//! A picked document has no path on Android, only a `content://` URI, and
//! [`DialogBackend`] answers with paths:
//!
//! - **Open** copies each document into the cache directory, under its own
//!   name, and answers with the copies. Android may clear the cache while the
//!   application is not running.
//! - **Save** answers with a file in the cache directory, named as the
//!   document is, and keeps the document open for writing. Whenever a write
//!   to that file is closed — `std::fs::write` returning, a `File` dropped, a
//!   temporary file renamed over it — what it holds is copied into the
//!   document. The copying stops if the file's directory goes, as when
//!   Android clears the cache. A path to the open document itself
//!   (`/proc/self/fd/<n>`) does not work: reopening it is refused, since the
//!   file belongs to the storage provider, not the application.

use super::AndroidApp;
use super::staging::{file_name, mirror};
use crate::dialog::{
    DialogBackend, FileFilter, MessageBox, MessageBoxResult, OpenFileDialog, SaveFileDialog,
};
use jni::objects::{JObject, JString, JValue};
use jni::{jni_sig, jni_str};
use std::collections::HashMap;
use std::fs::File;
use std::os::fd::{FromRawFd, OwnedFd};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::{Mutex, mpsc};

/// `Activity.RESULT_OK`.
const RESULT_OK: i32 = -1;

/// What came back for a request.
pub(super) enum Answer {
    /// The picker's documents, as URIs; none if the user backed out.
    Documents(Vec<String>),
    /// Whether the message was answered with OK.
    Message(bool),
    /// Whether a runtime permission was granted.
    Permission(bool),
}

/// Requests waiting for an answer, by request code.
static WAITING: Mutex<Option<HashMap<i32, mpsc::Sender<Answer>>>> = Mutex::new(None);
static NEXT: AtomicI32 = AtomicI32::new(0);

/// A request code, and where its answer will arrive. Codes are positive and
/// fit in 16 bits, as an `Activity` asks of them, starting high enough to
/// stay out of the way of codes the application's own Java might use.
pub(super) fn ask() -> (i32, mpsc::Receiver<Answer>) {
    let code = 0x4400 + (NEXT.fetch_add(1, Ordering::Relaxed) & 0x0FFF);
    let (tx, rx) = mpsc::channel();
    WAITING
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get_or_insert_with(HashMap::new)
        .insert(code, tx);
    (code, rx)
}

pub(super) fn answer(code: i32, answer: Answer) {
    let waiting = WAITING
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_mut()
        .and_then(|w| w.remove(&code));
    match waiting {
        Some(tx) => {
            let _ = tx.send(answer);
        }
        // An activity result for a request the application's own Java made.
        None => log::debug!("an answer for request {code}, which no dialog is waiting for"),
    }
}

/// A Java string as a Rust one; `None` for null.
fn string(env: &mut jni::Env<'_>, s: JObject<'_>) -> jni::errors::Result<Option<String>> {
    if s.is_null() {
        return Ok(None);
    }
    Ok(Some(env.cast_local::<JString>(s)?.try_to_string(env)?))
}

fn uri_string(env: &mut jni::Env<'_>, uri: &JObject<'_>) -> jni::errors::Result<Option<String>> {
    if uri.is_null() {
        return Ok(None);
    }
    let s = env
        .call_method(
            uri,
            jni_str!("toString"),
            jni_sig!("()Ljava/lang/String;"),
            &[],
        )?
        .l()?;
    string(env, s)
}

/// The documents a picker's result carries: several in its clip data, or
/// one in its data.
fn documents(env: &mut jni::Env<'_>, data: &JObject<'_>) -> jni::errors::Result<Vec<String>> {
    let mut uris = Vec::new();
    let clip = env
        .call_method(
            data,
            jni_str!("getClipData"),
            jni_sig!("()Landroid/content/ClipData;"),
            &[],
        )?
        .l()?;
    if !clip.is_null() {
        let count = env
            .call_method(&clip, jni_str!("getItemCount"), jni_sig!("()I"), &[])?
            .i()?;
        for i in 0..count {
            let item = env
                .call_method(
                    &clip,
                    jni_str!("getItemAt"),
                    jni_sig!("(I)Landroid/content/ClipData$Item;"),
                    &[JValue::Int(i)],
                )?
                .l()?;
            let uri = env
                .call_method(
                    &item,
                    jni_str!("getUri"),
                    jni_sig!("()Landroid/net/Uri;"),
                    &[],
                )?
                .l()?;
            uris.extend(uri_string(env, &uri)?);
        }
    }
    if uris.is_empty() {
        let uri = env
            .call_method(
                data,
                jni_str!("getData"),
                jni_sig!("()Landroid/net/Uri;"),
                &[],
            )?
            .l()?;
        uris.extend(uri_string(env, &uri)?);
    }
    Ok(uris)
}

/// `DeweyActivity.deweyActivityResult`: on the UI thread.
pub(super) extern "system" fn dewey_activity_result<'local>(
    mut env: jni::EnvUnowned<'local>,
    _this: JObject<'local>,
    request_code: jni::sys::jint,
    result_code: jni::sys::jint,
    data: JObject<'local>,
) {
    env.with_env(|env| -> jni::errors::Result<()> {
        let uris = if result_code == RESULT_OK && !data.is_null() {
            documents(env, &data).unwrap_or_else(|e| {
                log::warn!("could not read what the picker chose: {e}");
                clear(env);
                Vec::new()
            })
        } else {
            Vec::new()
        };
        answer(request_code, Answer::Documents(uris));
        Ok(())
    })
    .resolve::<jni::errors::LogErrorAndDefault>()
}

/// `DeweyActivity.deweyMessageAnswered`: on the UI thread.
pub(super) extern "system" fn dewey_message_answered<'local>(
    _env: jni::EnvUnowned<'local>,
    _this: JObject<'local>,
    request_code: jni::sys::jint,
    ok: jni::sys::jboolean,
) {
    answer(request_code, Answer::Message(ok));
}

/// Clear a pending Java exception, logging it, so the next JNI call works.
fn clear(env: &mut jni::Env<'_>) {
    if env.exception_check() {
        env.exception_describe();
        env.exception_clear();
    }
}

/// Dialogs through `DeweyActivity`.
pub(super) struct AndroidDialogs {
    pub(super) app: AndroidApp,
}

impl AndroidDialogs {
    /// Run `f` with the activity, on this thread, attached to the VM.
    fn with_activity<T>(
        &self,
        f: impl FnOnce(&mut jni::Env<'_>, &JObject<'_>) -> jni::errors::Result<T>,
    ) -> Result<T, jni::errors::Error> {
        // SAFETY: as in `android_window_insets`.
        let vm = unsafe { jni::JavaVM::from_raw(self.app.vm_as_ptr().cast()) };
        vm.attach_current_thread(|env| {
            let activity = unsafe { JObject::from_raw(env, self.app.activity_as_ptr().cast()) };
            let result = f(env, &activity);
            if result.is_err() {
                clear(env);
            }
            result
        })
    }

    /// Start `intent` for a result and wait for the documents it answers
    /// with.
    fn pick(
        &self,
        what: &str,
        intent: impl for<'local> FnOnce(&mut jni::Env<'local>) -> jni::errors::Result<JObject<'local>>,
    ) -> Vec<String> {
        let (code, rx) = ask();
        let started = self.with_activity(|env, activity| {
            let intent = intent(env)?;
            env.call_method(
                activity,
                jni_str!("deweyStartForResult"),
                jni_sig!("(Landroid/content/Intent;I)V"),
                &[JValue::Object(&intent), JValue::Int(code)],
            )?;
            Ok(())
        });
        if let Err(e) = started {
            answer(code, Answer::Documents(Vec::new()));
            log::warn!("could not open the {what} picker: {e}");
        }
        match rx.recv() {
            Ok(Answer::Documents(uris)) => uris,
            _ => Vec::new(),
        }
    }

    /// Copy the document at `uri` into `dir`, under its own name.
    fn copy(&self, uri: &str, dir: &Path) -> std::io::Result<PathBuf> {
        let (fd, name) = self
            .with_activity(|env, activity| {
                let resolver = resolver(env, activity)?;
                let uri = parse(env, uri)?;
                let name = display_name(env, &resolver, &uri).unwrap_or_else(|e| {
                    log::debug!("no display name: {e}");
                    clear(env);
                    None
                });
                Ok((descriptor(env, &resolver, &uri, "r")?, name))
            })
            .map_err(std::io::Error::other)?;
        // SAFETY: `detachFd` handed this descriptor over; nothing else
        // closes it.
        let mut source = unsafe { File::from_raw_fd(fd) };
        std::fs::create_dir_all(dir)?;
        let path = dir.join(file_name(name.as_deref()));
        std::io::copy(&mut source, &mut File::create(&path)?)?;
        Ok(path)
    }

    fn cache_dir(&self) -> Option<PathBuf> {
        self.with_activity(|env, activity| {
            let dir = env
                .call_method(
                    activity,
                    jni_str!("getCacheDir"),
                    jni_sig!("()Ljava/io/File;"),
                    &[],
                )?
                .l()?;
            let path = env
                .call_method(
                    &dir,
                    jni_str!("getAbsolutePath"),
                    jni_sig!("()Ljava/lang/String;"),
                    &[],
                )?
                .l()?;
            string(env, path)
        })
        .ok()
        .flatten()
        .map(PathBuf::from)
    }
}

impl DialogBackend for AndroidDialogs {
    fn open_file(&self, config: &OpenFileDialog) -> Vec<PathBuf> {
        if config.directory {
            // The tree picker answers with a tree URI, which no copy or path
            // stands in for.
            log::warn!("picking a directory is not supported on Android");
            return Vec::new();
        }
        let uris = self.pick("open", |env| {
            let intent = new_intent(env, "android.intent.action.OPEN_DOCUMENT")?;
            openable(env, &intent)?;
            set_types(env, &intent, &config.filters, "*/*")?;
            if config.multiple {
                let key = env.new_string("android.intent.extra.ALLOW_MULTIPLE")?;
                env.call_method(
                    &intent,
                    jni_str!("putExtra"),
                    jni_sig!("(Ljava/lang/String;Z)Landroid/content/Intent;"),
                    &[JValue::Object(&key), JValue::Bool(true)],
                )?;
            }
            Ok(intent)
        });
        if uris.is_empty() {
            return Vec::new();
        }
        let Some(cache) = self.cache_dir() else {
            log::warn!("no cache directory to copy the picked documents into");
            return Vec::new();
        };
        // A directory per pick, so two documents with one name, picked at
        // different times, are both kept.
        let dir = cache.join("picked").join(unique());
        let mut paths = Vec::new();
        for (i, uri) in uris.iter().enumerate() {
            // Two picked documents can share a name: each gets its own
            // directory within the pick's.
            match self.copy(uri, &dir.join(i.to_string())) {
                Ok(path) => paths.push(path),
                Err(e) => log::warn!("could not copy a picked document: {e}"),
            }
        }
        paths
    }

    fn save_file(&self, config: &SaveFileDialog) -> Option<PathBuf> {
        let uris = self.pick("save", |env| {
            let intent = new_intent(env, "android.intent.action.CREATE_DOCUMENT")?;
            openable(env, &intent)?;
            // One type: the document's. A filter's first extension says it.
            let first = config.filters.iter().flat_map(|f| &f.extensions).next();
            let mime = match first {
                Some(ext) => mime_type(env, ext)?,
                None => None,
            };
            let mime = env.new_string(mime.as_deref().unwrap_or("application/octet-stream"))?;
            env.call_method(
                &intent,
                jni_str!("setType"),
                jni_sig!("(Ljava/lang/String;)Landroid/content/Intent;"),
                &[JValue::Object(&mime)],
            )?;
            if !config.default_name.is_empty() {
                let key = env.new_string("android.intent.extra.TITLE")?;
                let name = env.new_string(&config.default_name)?;
                env.call_method(
                    &intent,
                    jni_str!("putExtra"),
                    jni_sig!("(Ljava/lang/String;Ljava/lang/String;)Landroid/content/Intent;"),
                    &[JValue::Object(&key), JValue::Object(&name)],
                )?;
            }
            Ok(intent)
        });
        let uri = uris.into_iter().next()?;
        let opened = self.with_activity(|env, activity| {
            let resolver = resolver(env, activity)?;
            let uri = parse(env, &uri)?;
            let name = display_name(env, &resolver, &uri).unwrap_or_else(|e| {
                log::debug!("no display name: {e}");
                clear(env);
                None
            });
            Ok((descriptor(env, &resolver, &uri, "rw")?, name))
        });
        let (fd, name) = match opened {
            Ok(opened) => opened,
            Err(e) => {
                log::warn!("could not open the document to save to: {e}");
                return None;
            }
        };
        // SAFETY: `detachFd` handed this descriptor over; nothing else
        // closes it.
        let document = File::from(unsafe { OwnedFd::from_raw_fd(fd) });
        let dir = self.cache_dir()?.join("saving").join(unique());
        let name = file_name(name.as_deref().or(Some(config.default_name.as_str())));
        match mirror(&dir, &name, document) {
            Ok(path) => Some(path),
            Err(e) => {
                log::warn!("could not stage the document to save: {e}");
                None
            }
        }
    }

    fn message_box(&self, config: &MessageBox) -> MessageBoxResult {
        let (code, rx) = ask();
        let shown = self.with_activity(|env, activity| {
            let title = env.new_string(&config.title)?;
            let message = env.new_string(&config.message)?;
            env.call_method(
                activity,
                jni_str!("deweyShowMessage"),
                jni_sig!("(Ljava/lang/String;Ljava/lang/String;ZI)V"),
                &[
                    JValue::Object(&title),
                    JValue::Object(&message),
                    JValue::Bool(config.show_cancel),
                    JValue::Int(code),
                ],
            )?;
            Ok(())
        });
        if let Err(e) = shown {
            answer(code, Answer::Message(false));
            log::warn!("could not show a message: {e}");
        }
        let ok = matches!(rx.recv(), Ok(Answer::Message(true)));
        // As on the desktop: backing out of a box with only OK is OK.
        if ok || !config.show_cancel {
            MessageBoxResult::Ok
        } else {
            MessageBoxResult::Cancel
        }
    }
}

/// A directory name no earlier one in this process has had.
fn unique() -> String {
    static COUNT: AtomicI32 = AtomicI32::new(0);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or_default();
    format!("{nanos}-{}", COUNT.fetch_add(1, Ordering::Relaxed))
}

fn new_intent<'local>(
    env: &mut jni::Env<'local>,
    action: &str,
) -> jni::errors::Result<JObject<'local>> {
    let action = env.new_string(action)?;
    env.new_object(
        jni_str!("android/content/Intent"),
        jni_sig!("(Ljava/lang/String;)V"),
        &[JValue::Object(&action)],
    )
}

/// Only documents that can be opened as a stream: not virtual ones.
fn openable(env: &mut jni::Env<'_>, intent: &JObject<'_>) -> jni::errors::Result<()> {
    let category = env.new_string("android.intent.category.OPENABLE")?;
    env.call_method(
        intent,
        jni_str!("addCategory"),
        jni_sig!("(Ljava/lang/String;)Landroid/content/Intent;"),
        &[JValue::Object(&category)],
    )?;
    Ok(())
}

/// The MIME type Android knows for a file extension.
fn mime_type(env: &mut jni::Env<'_>, extension: &str) -> jni::errors::Result<Option<String>> {
    let map = env
        .call_static_method(
            jni_str!("android/webkit/MimeTypeMap"),
            jni_str!("getSingleton"),
            jni_sig!("()Landroid/webkit/MimeTypeMap;"),
            &[],
        )?
        .l()?;
    let extension = env.new_string(extension.trim_start_matches('.').to_ascii_lowercase())?;
    let mime = env
        .call_method(
            &map,
            jni_str!("getMimeTypeFromExtension"),
            jni_sig!("(Ljava/lang/String;)Ljava/lang/String;"),
            &[JValue::Object(&extension)],
        )?
        .l()?;
    string(env, mime)
}

/// Offer only documents of the filters' types. The picker filters by MIME
/// type, not by extension: an extension with no type Android knows means
/// every document is offered.
fn set_types(
    env: &mut jni::Env<'_>,
    intent: &JObject<'_>,
    filters: &[FileFilter],
    otherwise: &str,
) -> jni::errors::Result<()> {
    let mut types = Vec::new();
    for ext in filters.iter().flat_map(|f| &f.extensions) {
        match mime_type(env, ext)? {
            Some(mime) if !types.contains(&mime) => types.push(mime),
            Some(_) => {}
            None => {
                types.clear();
                break;
            }
        }
    }
    let single = match types.as_slice() {
        [one] => one.as_str(),
        _ => otherwise,
    };
    let single = env.new_string(single)?;
    env.call_method(
        intent,
        jni_str!("setType"),
        jni_sig!("(Ljava/lang/String;)Landroid/content/Intent;"),
        &[JValue::Object(&single)],
    )?;
    if types.len() > 1 {
        let first = env.new_string(&types[0])?;
        let array =
            env.new_object_array(types.len() as i32, jni_str!("java/lang/String"), &first)?;
        for (i, mime) in types.iter().enumerate().skip(1) {
            let mime = env.new_string(mime)?;
            array.set_element(env, i, &mime)?;
        }
        let key = env.new_string("android.intent.extra.MIME_TYPES")?;
        env.call_method(
            intent,
            jni_str!("putExtra"),
            jni_sig!("(Ljava/lang/String;[Ljava/lang/String;)Landroid/content/Intent;"),
            &[JValue::Object(&key), JValue::Object(&array)],
        )?;
    }
    Ok(())
}

fn resolver<'local>(
    env: &mut jni::Env<'local>,
    activity: &JObject<'_>,
) -> jni::errors::Result<JObject<'local>> {
    env.call_method(
        activity,
        jni_str!("getContentResolver"),
        jni_sig!("()Landroid/content/ContentResolver;"),
        &[],
    )?
    .l()
}

fn parse<'local>(env: &mut jni::Env<'local>, uri: &str) -> jni::errors::Result<JObject<'local>> {
    let uri = env.new_string(uri)?;
    env.call_static_method(
        jni_str!("android/net/Uri"),
        jni_str!("parse"),
        jni_sig!("(Ljava/lang/String;)Landroid/net/Uri;"),
        &[JValue::Object(&uri)],
    )?
    .l()
}

/// A file descriptor for the document, handed over to the caller.
fn descriptor(
    env: &mut jni::Env<'_>,
    resolver: &JObject<'_>,
    uri: &JObject<'_>,
    mode: &str,
) -> jni::errors::Result<i32> {
    let mode = env.new_string(mode)?;
    let pfd = env
        .call_method(
            resolver,
            jni_str!("openFileDescriptor"),
            jni_sig!("(Landroid/net/Uri;Ljava/lang/String;)Landroid/os/ParcelFileDescriptor;"),
            &[JValue::Object(uri), JValue::Object(&mode)],
        )?
        .l()?;
    if pfd.is_null() {
        return Err(jni::errors::Error::NullPtr("openFileDescriptor"));
    }
    env.call_method(&pfd, jni_str!("detachFd"), jni_sig!("()I"), &[])?
        .i()
}

/// The name the document's provider gives it.
fn display_name(
    env: &mut jni::Env<'_>,
    resolver: &JObject<'_>,
    uri: &JObject<'_>,
) -> jni::errors::Result<Option<String>> {
    let column = env.new_string("_display_name")?;
    let columns = env.new_object_array(1, jni_str!("java/lang/String"), &column)?;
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
                JValue::Object(&columns),
                JValue::Object(&null),
                JValue::Object(&null),
                JValue::Object(&null),
            ],
        )?
        .l()?;
    if cursor.is_null() {
        return Ok(None);
    }
    let name = if env
        .call_method(&cursor, jni_str!("moveToFirst"), jni_sig!("()Z"), &[])?
        .z()?
    {
        let name = env
            .call_method(
                &cursor,
                jni_str!("getString"),
                jni_sig!("(I)Ljava/lang/String;"),
                &[JValue::Int(0)],
            )?
            .l()?;
        string(env, name)?
    } else {
        None
    };
    env.call_method(&cursor, jni_str!("close"), jni_sig!("()V"), &[])?;
    Ok(name)
}
