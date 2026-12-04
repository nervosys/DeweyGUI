//! Runtime permissions on Android: `Activity.requestPermissions`, answered in
//! `onRequestPermissionsResult`, which `NativeActivity` drops and
//! `DeweyActivity` passes on to [`dewey_permission_result`].
//!
//! The request is made from the task thread that asked, which then waits for
//! the answer, as a dialog does. Without `DeweyActivity` nothing hears the
//! answer: a permission already granted is still [`Granted`], and anything
//! else is [`Denied`] without asking.
//!
//! Android says whether the user may still be asked
//! (`shouldShowRequestPermissionRationale`: yes only after one refusal), not
//! whether a dialog was shown, so telling [`Denied`] from [`Blocked`] after a
//! refusal goes by what it said before and after the request, and by whether
//! this application has asked for the permission before (kept in a file in
//! its data directory, which is cleared with the permissions themselves):
//!
//! - **Yes after:** the user's first refusal. [`Denied`].
//! - **Yes before, no after:** the second refusal, after which Android does
//!   not ask again. [`Blocked`].
//! - **No before and after, asked before:** Android refused without a
//!   dialog. [`Blocked`].
//! - **No before and after, never asked:** the dialog dismissed without an
//!   answer. [`Denied`].
//!
//! How quickly the answer came cannot tell these apart. Refusing without a
//! dialog took 2.4 seconds on the emulator, because Android still starts and
//! finishes its permission activity.
//!
//! [`Granted`]: PermissionAnswer::Granted
//! [`Denied`]: PermissionAnswer::Denied
//! [`Blocked`]: PermissionAnswer::Blocked

use super::AndroidApp;
use super::android_dialogs::{Answer, answer, ask};
use crate::permission::{PermissionAnswer, PermissionBackend, android_name};
use jni::objects::{JObject, JString, JValue};
use jni::{jni_sig, jni_str};
use std::path::PathBuf;
use std::time::Instant;

/// `PackageManager.GET_PERMISSIONS`.
const GET_PERMISSIONS: i32 = 0x1000;

/// `DeweyActivity.deweyPermissionResult`: on the UI thread.
pub(super) extern "system" fn dewey_permission_result<'local>(
    _env: jni::EnvUnowned<'local>,
    _this: JObject<'local>,
    request_code: jni::sys::jint,
    granted: jni::sys::jboolean,
) {
    answer(request_code, Answer::Permission(granted));
}

/// Permissions through `DeweyActivity`, or, without it (`bridged` false),
/// only what is already granted.
pub(super) struct AndroidPermissions {
    pub(super) app: AndroidApp,
    pub(super) bridged: bool,
    /// Held for the whole of a request. Android shows one permission dialog
    /// at a time and refuses a second request made while one is open, at
    /// once, as if the user had said no; so a request waits its turn.
    pub(super) one_at_a_time: std::sync::Mutex<()>,
}

impl AndroidPermissions {
    /// The file listing the permissions this application has asked for,
    /// one per line.
    fn asked_file(&self) -> Option<PathBuf> {
        Some(
            self.app
                .internal_data_path()?
                .join("dewey-permissions-asked"),
        )
    }

    fn asked_before(&self, name: &str) -> bool {
        self.asked_file()
            .and_then(|f| std::fs::read_to_string(f).ok())
            .is_some_and(|asked| asked.lines().any(|line| line == name))
    }

    fn remember_asking(&self, name: &str) {
        if self.asked_before(name) {
            return;
        }
        let Some(file) = self.asked_file() else {
            return;
        };
        let written = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&file)
            .and_then(|mut f| std::io::Write::write_all(&mut f, format!("{name}\n").as_bytes()));
        if let Err(e) = written {
            log::debug!("could not note that {name} was asked for: {e}");
        }
    }

    fn with_activity<T>(
        &self,
        f: impl FnOnce(&mut jni::Env<'_>, &JObject<'_>) -> jni::errors::Result<T>,
    ) -> Result<T, jni::errors::Error> {
        // SAFETY: as in `android_window_insets`.
        let vm = unsafe { jni::JavaVM::from_raw(self.app.vm_as_ptr().cast()) };
        vm.attach_current_thread(|env| {
            let activity = unsafe { JObject::from_raw(env, self.app.activity_as_ptr().cast()) };
            let result = f(env, &activity);
            if result.is_err() && env.exception_check() {
                env.exception_describe();
                env.exception_clear();
            }
            result
        })
    }

    /// Where the permission stands now, without asking.
    fn state(&self, name: &str) -> Result<State, jni::errors::Error> {
        self.with_activity(|env, activity| {
            let sdk = env
                .get_static_field(
                    jni_str!("android/os/Build$VERSION"),
                    jni_str!("SDK_INT"),
                    jni_sig!("I"),
                )?
                .i()?;
            // Before Android 13 notifications needed no permission, and
            // asking for one the system does not know is refused.
            if name == "android.permission.POST_NOTIFICATIONS" && sdk < 33 {
                return Ok(State {
                    granted: true,
                    declared: true,
                    may_ask: false,
                });
            }
            let permission = env.new_string(name)?;
            let granted = env
                .call_method(
                    activity,
                    jni_str!("checkSelfPermission"),
                    jni_sig!("(Ljava/lang/String;)I"),
                    &[JValue::Object(&permission)],
                )?
                .i()?
                == 0;
            let may_ask = env
                .call_method(
                    activity,
                    jni_str!("shouldShowRequestPermissionRationale"),
                    jni_sig!("(Ljava/lang/String;)Z"),
                    &[JValue::Object(&permission)],
                )?
                .z()?;
            Ok(State {
                granted,
                declared: declared(env, activity, name)?,
                may_ask,
            })
        })
    }
}

/// Where a permission stands.
struct State {
    granted: bool,
    /// In the manifest. Android refuses an undeclared permission without
    /// asking.
    declared: bool,
    /// `shouldShowRequestPermissionRationale`: the user refused before and
    /// may still be asked.
    may_ask: bool,
}

/// Whether the application's manifest asks for `name`.
fn declared(
    env: &mut jni::Env<'_>,
    activity: &JObject<'_>,
    name: &str,
) -> jni::errors::Result<bool> {
    let manager = env
        .call_method(
            activity,
            jni_str!("getPackageManager"),
            jni_sig!("()Landroid/content/pm/PackageManager;"),
            &[],
        )?
        .l()?;
    let package = env
        .call_method(
            activity,
            jni_str!("getPackageName"),
            jni_sig!("()Ljava/lang/String;"),
            &[],
        )?
        .l()?;
    let info = env
        .call_method(
            &manager,
            jni_str!("getPackageInfo"),
            jni_sig!("(Ljava/lang/String;I)Landroid/content/pm/PackageInfo;"),
            &[JValue::Object(&package), JValue::Int(GET_PERMISSIONS)],
        )?
        .l()?;
    let requested = env
        .get_field(
            &info,
            jni_str!("requestedPermissions"),
            jni_sig!("[Ljava/lang/String;"),
        )?
        .l()?;
    if requested.is_null() {
        return Ok(false);
    }
    let requested = env.cast_local::<jni::objects::JObjectArray<JString>>(requested)?;
    let count = requested.len(env)?;
    for i in 0..count {
        let item = requested.get_element(env, i)?;
        if !item.is_null() && item.try_to_string(env)? == name {
            return Ok(true);
        }
    }
    Ok(false)
}

impl PermissionBackend for AndroidPermissions {
    fn request(&self, permission: &str) -> PermissionAnswer {
        let name = android_name(permission);
        let _turn = self.one_at_a_time.lock().unwrap_or_else(|e| e.into_inner());
        let before = match self.state(&name) {
            Ok(state) => state,
            Err(e) => {
                log::warn!("could not read where {name} stands: {e}");
                return PermissionAnswer::Denied;
            }
        };
        if before.granted {
            return PermissionAnswer::Granted;
        }
        if !before.declared {
            log::warn!(
                "{name} is not in the manifest, so Android refuses it without asking: \
                 declare it (scripts/mobile.py: permissions = [\"{}\"])",
                crate::permission::short_name(&name)
            );
            return PermissionAnswer::Blocked;
        }
        if !self.bridged {
            log::warn!(
                "{name} is not granted, and without DeweyActivity the answer to a request \
                 cannot be heard: not asking"
            );
            return PermissionAnswer::Denied;
        }

        let (code, rx) = ask();
        let started = Instant::now();
        let asked = self.with_activity(|env, activity| {
            let permission = env.new_string(&name)?;
            let wanted = env.new_object_array(1, jni_str!("java/lang/String"), &permission)?;
            env.call_method(
                activity,
                jni_str!("requestPermissions"),
                jni_sig!("([Ljava/lang/String;I)V"),
                &[JValue::Object(&wanted), JValue::Int(code)],
            )?;
            Ok(())
        });
        if let Err(e) = asked {
            answer(code, Answer::Permission(false));
            log::warn!("could not ask for {name}: {e}");
        }
        let granted = matches!(rx.recv(), Ok(Answer::Permission(true)));
        let took = started.elapsed();
        if granted {
            self.remember_asking(&name);
            return PermissionAnswer::Granted;
        }
        let asked_before = self.asked_before(&name);
        self.remember_asking(&name);
        let after = self.state(&name);
        let answer = match &after {
            Ok(after) if after.granted => PermissionAnswer::Granted,
            Ok(after) if !after.may_ask && (before.may_ask || asked_before) => {
                PermissionAnswer::Blocked
            }
            _ => PermissionAnswer::Denied,
        };
        log::info!(
            "{name}: {answer:?} (may ask before: {}, after: {:?}; asked before: \
             {asked_before}; answered in {took:?})",
            before.may_ask,
            after.as_ref().map(|a| a.may_ask).ok(),
        );
        answer
    }
}
