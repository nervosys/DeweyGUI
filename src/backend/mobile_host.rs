//! The mobile host: a winit event loop that draws a Dewey application with
//! egui and wgpu on Android, iOS, and — for development — the desktop.
//!
//! Enabled by the `mobile` feature. It is deliberately thin: everything it
//! decides is decided by [`MobileShell`], which is tested without a window,
//! and every frame is the same `DeweyApp::frame` the desktop runs. This file
//! only moves events from the platform into the shell and pixels from egui to
//! the screen.
//!
//! # Why not eframe
//!
//! eframe runs on Android, and three things a phone needs cannot get through
//! it. winit reports the Back button as `NamedKey::BrowserBack`, egui has no
//! key for it, so eframe drops it and Back did nothing at all. winit reports
//! suspend and resume, and eframe uses them to drop and rebuild its surface
//! without telling the application. And egui raises the on-screen keyboard
//! only for its own `TextEdit`, so a Dewey `TextInput` could be focused and
//! never typed into. Owning the loop is what it takes to hear about all three.
//!
//! # Starting one
//!
//! An application crate has a library with the application in it and two
//! entry points: `fn main` for the desktop and iOS, and `android_main`, which
//! [`android_main!`](crate::android_main) writes, for Android.
//!
//! ```no_run
//! use dewey::backend::mobile_host::MobileOptions;
//! use dewey::prelude::*;
//! # struct App;
//! # impl Model for App {
//! #     type Msg = ();
//! #     fn update(&mut self, _: ()) -> Command<()> { Command::None }
//! #     fn view(&self, _: &mut Frame<'_>) {}
//! # }
//!
//! pub fn run(options: MobileOptions) {
//!     Program::new(App).run_mobile(options).expect("mobile host");
//! }
//!
//! dewey::android_main!(run);
//!
//! // In src/main.rs, for the desktop and for iOS:
//! fn main() {
//!     run(MobileOptions::default());
//! }
//! ```

use crate::backend::mobile::MobileShell;
use crate::core::Position;
use crate::mobile::{Insets, TouchConfig, TouchPhase};
use crate::runtime::{Model, Program};
use std::sync::Arc;
use std::time::{Duration, Instant};
use winit::application::ApplicationHandler;
use winit::event::{ElementState, MouseButton, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::keyboard::{Key, NamedKey};
use winit::window::{Window, WindowId};

/// The handle Android gives `android_main`. Re-exported so an application
/// does not depend on winit to name it.
#[cfg(target_os = "android")]
pub use winit::platform::android::activity::AndroidApp;

/// How to run on a phone.
#[derive(Default)]
pub struct MobileOptions {
    /// The activity, on Android. Required there; [`android_main!`](crate::android_main)
    /// fills it in.
    #[cfg(target_os = "android")]
    pub android_app: Option<AndroidApp>,
    /// Insets to lay out inside, overriding what the platform reports.
    ///
    /// Android reports its own; iOS does not yet (winit 0.30 has no safe-area
    /// query), so an iOS application with a notch should set this. On the
    /// desktop it previews how a layout fares around system bars.
    pub insets: Option<Insets>,
    /// Touch thresholds.
    pub touch: TouchConfig,
    /// Read the mouse as a finger: the left button is a touch, and travel
    /// scrolls rather than drags. For developing a phone layout on a desktop.
    pub mouse_as_touch: bool,
}

impl MobileOptions {
    /// Options for an Android activity.
    #[cfg(target_os = "android")]
    #[must_use]
    pub fn android(app: AndroidApp) -> Self {
        Self {
            android_app: Some(app),
            ..Self::default()
        }
    }
}

/// Why the mobile host could not run.
#[derive(Debug)]
pub enum MobileError {
    /// The event loop could not be created or failed while running.
    EventLoop(winit::error::EventLoopError),
    /// Android needs its activity handle, and none was given.
    MissingAndroidApp,
}

impl std::fmt::Display for MobileError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::EventLoop(e) => write!(f, "event loop: {e}"),
            Self::MissingAndroidApp => {
                f.write_str("MobileOptions::android_app is required on Android")
            }
        }
    }
}

impl std::error::Error for MobileError {}

impl From<winit::error::EventLoopError> for MobileError {
    fn from(e: winit::error::EventLoopError) -> Self {
        Self::EventLoop(e)
    }
}

impl<M: Model + 'static> Program<M> {
    /// Run on a phone — or on the desktop, as a phone would.
    ///
    /// Blocks until the application ends: an unhandled Back, a
    /// `Command::Quit`, an agent's `quit`, or the window closing.
    pub fn run_mobile(self, options: MobileOptions) -> Result<(), MobileError> {
        let mut builder = EventLoop::<Wake>::with_user_event();
        #[cfg(target_os = "android")]
        let android_app = {
            use winit::platform::android::EventLoopBuilderExtAndroid;
            let app = options
                .android_app
                .clone()
                .ok_or(MobileError::MissingAndroidApp)?;
            builder.with_android_app(app.clone());
            app
        };
        let event_loop = builder.build()?;
        let proxy = event_loop.create_proxy();

        let ctx = egui::Context::default();
        // A request for a repaint from another thread — an agent's request
        // arriving, say — has to wake a loop that is asleep waiting for input.
        {
            let proxy = proxy.clone();
            ctx.set_request_repaint_callback(move |info| {
                if info.delay.is_zero() {
                    let _ = proxy.send_event(Wake);
                }
            });
        }

        // Taps on notifications and deep links: the one that started this
        // process, and later ones while it runs. And whether the activity is
        // DeweyActivity, which dialogs go through.
        #[cfg(target_os = "android")]
        let bridged = android_intents::install(&android_app, self.inbox.taps(), self.inbox.links());
        // Android's clipboard, dialogs, notifications and permissions, unless
        // the application brought its own. Dialogs and the answer to a
        // permission request need DeweyActivity: the document picker answers
        // in onActivityResult and a permission in onRequestPermissionsResult,
        // both of which NativeActivity drops, and an AlertDialog is built on
        // the UI thread.
        #[cfg(target_os = "android")]
        let permissions = std::sync::Arc::new(android_permissions::AndroidPermissions {
            app: android_app.clone(),
            bridged,
            one_at_a_time: std::sync::Mutex::new(()),
        });
        #[cfg(target_os = "android")]
        self.inbox.provide(crate::runtime::Services {
            clipboard: std::sync::Arc::new(AndroidClipboard {
                app: android_app.clone(),
            }),
            dialogs: if bridged {
                std::sync::Arc::new(android_dialogs::AndroidDialogs {
                    app: android_app.clone(),
                })
            } else {
                std::sync::Arc::new(crate::dialog::NullDialogBackend)
            },
            notifications: std::sync::Arc::new(AndroidNotifications {
                app: android_app.clone(),
                asked: std::sync::atomic::AtomicBool::new(false),
                next_id: std::sync::atomic::AtomicI32::new(1),
                permissions: bridged.then(|| std::sync::Arc::clone(&permissions)),
            }),
            permissions,
        });

        let title = self.model.title().to_string();
        let size = (self.options.width, self.options.height);
        let shell = MobileShell::with_touch(self, &ctx, options.touch);

        let mut host = Host {
            shell,
            ctx,
            title,
            size,
            insets: options.insets,
            mouse_as_touch: options.mouse_as_touch,
            window: None,
            state: None,
            painter: None,
            surface: false,
            started: false,
            epoch: Instant::now(),
            next_repaint: None,
            settling_until: None,
            cursor: Position::ZERO,
            mouse_down: false,
            closing: false,
            proxy,
            #[cfg(target_os = "android")]
            android_app,
            #[cfg(target_os = "android")]
            keyboard_shown: false,
        };
        event_loop.run_app(&mut host)?;
        Ok(())
    }
}

/// Writes the `android_main` an Android activity starts in.
///
/// `run` is a function taking [`MobileOptions`]; the macro calls it with
/// options carrying the activity. On every other target it expands to
/// nothing, so an application crate can invoke it unconditionally.
///
/// When `run` returns, the process ends. Android keeps the process of a
/// finished activity cached and starts the next launch in it, and a second
/// `android_main` in one process cannot work: winit makes one event loop per
/// process, and the agent's port is still bound by the first. Measured on the
/// emulator: Back closed the application, the next launch showed nothing at
/// all. Ending the process makes the next launch a cold start.
///
/// ```
/// use dewey::backend::mobile_host::MobileOptions;
///
/// fn run(options: MobileOptions) {
///     // Program::new(MyApp::default()).run_mobile(options)
///     # let _ = options;
/// }
///
/// dewey::android_main!(run);
/// # fn main() {}
/// ```
///
/// (The doctest checks it on the desktop, where it expands to nothing;
/// `examples/mobile` compiles the Android expansion.)
#[macro_export]
macro_rules! android_main {
    ($run:path) => {
        #[cfg(target_os = "android")]
        #[unsafe(no_mangle)]
        fn android_main(app: $crate::backend::mobile_host::AndroidApp) {
            $run($crate::backend::mobile_host::MobileOptions::android(app));
            ::std::process::exit(0);
        }
    };
}

/// What the system bars, the display cut-out and the on-screen keyboard
/// cover, in physical pixels, asked of Android's `WindowInsets`.
///
/// `content_rect`, which is what a native activity is told, cannot answer
/// this: from Android 15 every application is drawn edge to edge, so the
/// content rectangle is the whole window, and the first run on a phone put the
/// title under the clock and the last row under the gesture bar. Only the Java
/// view hierarchy knows, so this asks it over JNI — as Tauri does for the same
/// reason.
///
/// The keyboard is included: an application drawn edge to edge is not resized
/// when the keyboard rises, it is told how much of it is covered. Counting the
/// keyboard as an inset is what keeps a field at the bottom of the screen
/// above the keys.
///
/// Returns `None` before the view is laid out, and on anything older than
/// Android 11 (API 30) that cannot answer and whose legacy calls fail too.
#[cfg(target_os = "android")]
fn android_window_insets(app: &AndroidApp) -> Option<Insets> {
    use jni::objects::{JObject, JValue};
    use jni::{jni_sig, jni_str};

    // SAFETY: android-activity hands out the process's JavaVM and a global
    // reference to the activity, both valid for as long as `app` is.
    let vm = unsafe { jni::JavaVM::from_raw(app.vm_as_ptr().cast()) };
    let result = vm.attach_current_thread(|env| -> jni::errors::Result<Option<Insets>> {
        let activity = unsafe { JObject::from_raw(env, app.activity_as_ptr().cast()) };
        let window = env
            .call_method(
                &activity,
                jni_str!("getWindow"),
                jni_sig!("()Landroid/view/Window;"),
                &[],
            )?
            .l()?;
        let decor = env
            .call_method(
                &window,
                jni_str!("getDecorView"),
                jni_sig!("()Landroid/view/View;"),
                &[],
            )?
            .l()?;
        let insets = env
            .call_method(
                &decor,
                jni_str!("getRootWindowInsets"),
                jni_sig!("()Landroid/view/WindowInsets;"),
                &[],
            )?
            .l()?;
        if insets.is_null() {
            return Ok(None);
        }
        let types = jni_str!("android/view/WindowInsets$Type");
        let mut mask = 0;
        for name in [
            jni_str!("systemBars"),
            jni_str!("displayCutout"),
            jni_str!("ime"),
        ] {
            mask |= env
                .call_static_method(types, name, jni_sig!("()I"), &[])?
                .i()?;
        }
        let edges = env
            .call_method(
                &insets,
                jni_str!("getInsets"),
                jni_sig!("(I)Landroid/graphics/Insets;"),
                &[JValue::Int(mask)],
            )?
            .l()?;
        let left = env
            .get_field(&edges, jni_str!("left"), jni_sig!("I"))?
            .i()?;
        let top = env.get_field(&edges, jni_str!("top"), jni_sig!("I"))?.i()?;
        let right = env
            .get_field(&edges, jni_str!("right"), jni_sig!("I"))?
            .i()?;
        let bottom = env
            .get_field(&edges, jni_str!("bottom"), jni_sig!("I"))?
            .i()?;
        Ok(Some(Insets {
            top: top as f32,
            right: right as f32,
            bottom: bottom as f32,
            left: left as f32,
        }))
    });
    match result {
        Ok(insets) => insets,
        Err(e) => {
            log::debug!("WindowInsets unavailable: {e}");
            None
        }
    }
}

/// Raise or lower the on-screen keyboard through `InputMethodManager`.
///
/// The NDK's own call does not do it on current Android, so this asks the
/// service the Java side would: `showSoftInput` on the activity's decor view to
/// raise, `hideSoftInputFromWindow` with its token to lower. The view takes no
/// text itself (its `inputType` is `TYPE_NULL`), so the keyboard sends key
/// events, which winit already turns into text.
#[cfg(target_os = "android")]
fn android_soft_keyboard(app: &AndroidApp, show: bool) {
    use jni::objects::{JObject, JValue};
    use jni::{jni_sig, jni_str};

    // SAFETY: as in `android_window_insets`.
    let vm = unsafe { jni::JavaVM::from_raw(app.vm_as_ptr().cast()) };
    let result = vm.attach_current_thread(|env| -> jni::errors::Result<()> {
        let activity = unsafe { JObject::from_raw(env, app.activity_as_ptr().cast()) };
        let service = env.new_string("input_method")?;
        let imm = env
            .call_method(
                &activity,
                jni_str!("getSystemService"),
                jni_sig!("(Ljava/lang/String;)Ljava/lang/Object;"),
                &[JValue::Object(&service)],
            )?
            .l()?;
        let window = env
            .call_method(
                &activity,
                jni_str!("getWindow"),
                jni_sig!("()Landroid/view/Window;"),
                &[],
            )?
            .l()?;
        let decor = env
            .call_method(
                &window,
                jni_str!("getDecorView"),
                jni_sig!("()Landroid/view/View;"),
                &[],
            )?
            .l()?;
        if show {
            env.call_method(
                &imm,
                jni_str!("showSoftInput"),
                jni_sig!("(Landroid/view/View;I)Z"),
                &[JValue::Object(&decor), JValue::Int(0)],
            )?;
        } else {
            let token = env
                .call_method(
                    &decor,
                    jni_str!("getWindowToken"),
                    jni_sig!("()Landroid/os/IBinder;"),
                    &[],
                )?
                .l()?;
            env.call_method(
                &imm,
                jni_str!("hideSoftInputFromWindow"),
                jni_sig!("(Landroid/os/IBinder;I)Z"),
                &[JValue::Object(&token), JValue::Int(0)],
            )?;
        }
        Ok(())
    });
    if let Err(e) = result {
        log::warn!(
            "could not {} the keyboard: {e}",
            if show { "show" } else { "hide" }
        );
    }
}

/// Which graphics APIs to try: `WGPU_BACKEND` if set, else GL in the Android
/// emulator, else wgpu's own choice (Vulkan first, on a phone).
///
/// The emulator's Vulkan driver (`ranchu`) took a second to present each
/// frame, measured on an API 36 image; GL on the same emulator took 100 to
/// 190 ms. At a second a frame, typed characters waited long enough for
/// Android to discard them as stale: "Hello" arrived as "Hel". A real phone's
/// Vulkan has no such problem, so this is the emulator only.
/// Android's clipboard, through `ClipboardManager` over JNI.
///
/// Reads come from a task thread, which `attach_current_thread` attaches to
/// the VM for the length of the call; `ClipData` and `ClipboardManager` are
/// framework classes, which a native thread's class loader finds. Android 10
/// and later let only the application in the foreground read the clipboard,
/// which a running Dewey application is.
#[cfg(target_os = "android")]
struct AndroidClipboard {
    app: AndroidApp,
}

#[cfg(target_os = "android")]
impl crate::clipboard::ClipboardBackend for AndroidClipboard {
    fn read_text(&self) -> Option<String> {
        use jni::objects::{JObject, JString, JValue};
        use jni::{jni_sig, jni_str};

        // SAFETY: as in `android_window_insets`.
        let vm = unsafe { jni::JavaVM::from_raw(self.app.vm_as_ptr().cast()) };
        let result = vm.attach_current_thread(|env| -> jni::errors::Result<Option<String>> {
            let activity = unsafe { JObject::from_raw(env, self.app.activity_as_ptr().cast()) };
            let service = env.new_string("clipboard")?;
            let manager = env
                .call_method(
                    &activity,
                    jni_str!("getSystemService"),
                    jni_sig!("(Ljava/lang/String;)Ljava/lang/Object;"),
                    &[JValue::Object(&service)],
                )?
                .l()?;
            let clip = env
                .call_method(
                    &manager,
                    jni_str!("getPrimaryClip"),
                    jni_sig!("()Landroid/content/ClipData;"),
                    &[],
                )?
                .l()?;
            if clip.is_null() {
                return Ok(None);
            }
            let count = env
                .call_method(&clip, jni_str!("getItemCount"), jni_sig!("()I"), &[])?
                .i()?;
            if count == 0 {
                return Ok(None);
            }
            let item = env
                .call_method(
                    &clip,
                    jni_str!("getItemAt"),
                    jni_sig!("(I)Landroid/content/ClipData$Item;"),
                    &[JValue::Int(0)],
                )?
                .l()?;
            // Whatever the item holds — text, a URI, an intent — as text.
            let text = env
                .call_method(
                    &item,
                    jni_str!("coerceToText"),
                    jni_sig!("(Landroid/content/Context;)Ljava/lang/CharSequence;"),
                    &[JValue::Object(&activity)],
                )?
                .l()?;
            if text.is_null() {
                return Ok(None);
            }
            let string = env
                .call_method(
                    &text,
                    jni_str!("toString"),
                    jni_sig!("()Ljava/lang/String;"),
                    &[],
                )?
                .l()?;
            let string = env.cast_local::<JString>(string)?;
            Ok(Some(string.try_to_string(env)?))
        });
        result.unwrap_or_else(|e| {
            log::warn!("could not read the clipboard: {e}");
            None
        })
    }

    fn write_text(&self, text: &str) -> bool {
        use jni::objects::{JObject, JValue};
        use jni::{jni_sig, jni_str};

        // SAFETY: as in `android_window_insets`.
        let vm = unsafe { jni::JavaVM::from_raw(self.app.vm_as_ptr().cast()) };
        let result = vm.attach_current_thread(|env| -> jni::errors::Result<()> {
            let activity = unsafe { JObject::from_raw(env, self.app.activity_as_ptr().cast()) };
            let service = env.new_string("clipboard")?;
            let manager = env
                .call_method(
                    &activity,
                    jni_str!("getSystemService"),
                    jni_sig!("(Ljava/lang/String;)Ljava/lang/Object;"),
                    &[JValue::Object(&service)],
                )?
                .l()?;
            let label = env.new_string("text")?;
            let text = env.new_string(text)?;
            let clip = env
                .call_static_method(
                    jni_str!("android/content/ClipData"),
                    jni_str!("newPlainText"),
                    jni_sig!(
                        "(Ljava/lang/CharSequence;Ljava/lang/CharSequence;)Landroid/content/ClipData;"
                    ),
                    &[JValue::Object(&label), JValue::Object(&text)],
                )?
                .l()?;
            env.call_method(
                &manager,
                jni_str!("setPrimaryClip"),
                jni_sig!("(Landroid/content/ClipData;)V"),
                &[JValue::Object(&clip)],
            )?;
            Ok(())
        });
        match result {
            Ok(()) => true,
            Err(e) => {
                log::warn!("could not write the clipboard: {e}");
                false
            }
        }
    }
}

/// Android's notifications, through `NotificationManager` over JNI.
///
/// Each is posted on one channel, "Notifications", created the first time and
/// left alone after (creating an existing channel changes nothing, so a user
/// who silenced it stays silenced). Tapping one opens the application.
///
/// From Android 13 (API 33) posting needs `POST_NOTIFICATIONS`, declared in
/// the manifest (`permissions = ["POST_NOTIFICATIONS"]` for
/// `scripts/mobile.py`) and granted by the user. The first notification sent
/// without it asks for it, once per launch. With `DeweyActivity`, which hears
/// the answer, that notification waits for it and posts if the user allows
/// it. Without, it is dropped and later ones post once the user has allowed
/// it. An application that asks first itself, with
/// `Command::request_permission`, can say why before the system's dialog.
#[cfg(target_os = "android")]
struct AndroidNotifications {
    app: AndroidApp,
    asked: std::sync::atomic::AtomicBool,
    next_id: std::sync::atomic::AtomicI32,
    /// Asks and waits for the answer: with `DeweyActivity` only.
    permissions: Option<std::sync::Arc<android_permissions::AndroidPermissions>>,
}

#[cfg(target_os = "android")]
impl AndroidNotifications {
    /// `requestPermissions`' request code, which nothing reads.
    const REQUEST_CODE: i32 = 0x6465;
    /// `NotificationManager.IMPORTANCE_DEFAULT`: a sound, no pop-up.
    const IMPORTANCE_DEFAULT: i32 = 3;
    /// `PendingIntent.FLAG_IMMUTABLE`, required from API 31.
    const FLAG_IMMUTABLE: i32 = 0x0400_0000;
    /// `Intent.FLAG_ACTIVITY_NEW_TASK | FLAG_ACTIVITY_SINGLE_TOP`: bring the
    /// running application's task forward and leave its activity as it is.
    /// The launch intent alone started a second `NativeActivity` whenever the
    /// task had not been started from the launcher (`am start`, an IDE), and
    /// android-activity cannot run two in one process: the application
    /// restarted and lost what was on screen.
    const BRING_BACK: i32 = 0x1000_0000 | 0x2000_0000;
    /// `PendingIntent.FLAG_UPDATE_CURRENT`. A tagged notification's intent
    /// is the same for every notification with that tag, so updating it
    /// changes nothing; an untagged one's is never replaced.
    const FLAG_UPDATE_CURRENT: i32 = 0x0800_0000;
    /// The id every tagged notification is posted under: Android tells
    /// notifications apart by tag and id together, and Dewey's are told apart
    /// by tag. Untagged ones count up from 1 under no tag.
    const TAGGED_ID: i32 = 0;
    /// `Notification.VISIBILITY_*`.
    const VISIBILITY_PUBLIC: i32 = 1;
    const VISIBILITY_PRIVATE: i32 = 0;
    const VISIBILITY_SECRET: i32 = -1;

    /// The `NotificationManager`.
    fn manager<'local>(
        env: &mut jni::Env<'local>,
        activity: &jni::objects::JObject<'_>,
    ) -> jni::errors::Result<jni::objects::JObject<'local>> {
        use jni::objects::JValue;
        use jni::{jni_sig, jni_str};
        let service = env.new_string("notification")?;
        env.call_method(
            activity,
            jni_str!("getSystemService"),
            jni_sig!("(Ljava/lang/String;)Ljava/lang/Object;"),
            &[JValue::Object(&service)],
        )?
        .l()
    }
}

#[cfg(target_os = "android")]
impl crate::notification::NotificationBackend for AndroidNotifications {
    // Taps come through `android_intents`, which hears of them whether or not
    // this process posted the notification.
    fn notify(
        &self,
        notification: &crate::notification::Notification,
        _taps: &crate::notification::NotificationTaps,
    ) -> bool {
        use jni::objects::{JObject, JValue};
        use jni::{jni_sig, jni_str};
        use std::sync::atomic::Ordering;

        // With DeweyActivity the answer can be waited for: ask once, and post
        // this one if the user allows it. A permission already granted, or
        // not needed before Android 13, is Granted without asking.
        if let Some(permissions) = &self.permissions {
            use crate::permission::PermissionBackend;
            if !self.asked.swap(true, Ordering::SeqCst)
                && !permissions.request("POST_NOTIFICATIONS").is_granted()
            {
                log::warn!("notification dropped: the user did not allow notifications");
                return false;
            }
        }

        // SAFETY: as in `android_window_insets`.
        let vm = unsafe { jni::JavaVM::from_raw(self.app.vm_as_ptr().cast()) };
        let result = vm.attach_current_thread(|env| -> jni::errors::Result<bool> {
            let activity = unsafe { JObject::from_raw(env, self.app.activity_as_ptr().cast()) };

            let sdk = env
                .get_static_field(
                    jni_str!("android/os/Build$VERSION"),
                    jni_str!("SDK_INT"),
                    jni_sig!("I"),
                )?
                .i()?;
            if sdk >= 33 {
                let permission = env.new_string("android.permission.POST_NOTIFICATIONS")?;
                let granted = env
                    .call_method(
                        &activity,
                        jni_str!("checkSelfPermission"),
                        jni_sig!("(Ljava/lang/String;)I"),
                        &[JValue::Object(&permission)],
                    )?
                    .i()?
                    == 0;
                if !granted {
                    // Without DeweyActivity: ask, and drop this one, since
                    // the answer cannot be heard.
                    if self.permissions.is_none() && !self.asked.swap(true, Ordering::SeqCst) {
                        let wanted = env.new_object_array(
                            1,
                            jni_str!("java/lang/String"),
                            &permission,
                        )?;
                        env.call_method(
                            &activity,
                            jni_str!("requestPermissions"),
                            jni_sig!("([Ljava/lang/String;I)V"),
                            &[JValue::Object(&wanted), JValue::Int(Self::REQUEST_CODE)],
                        )?;
                    }
                    log::warn!(
                        "notification dropped: POST_NOTIFICATIONS is not granted{}",
                        if self.asked.load(Ordering::SeqCst) {
                            " (asked the user)"
                        } else {
                            ""
                        }
                    );
                    return Ok(false);
                }
            }

            let manager = Self::manager(env, &activity)?;
            let channel_id = env.new_string("dewey")?;
            let channel_name = env.new_string("Notifications")?;
            let channel = env.new_object(
                jni_str!("android/app/NotificationChannel"),
                jni_sig!("(Ljava/lang/String;Ljava/lang/CharSequence;I)V"),
                &[
                    JValue::Object(&channel_id),
                    JValue::Object(&channel_name),
                    JValue::Int(Self::IMPORTANCE_DEFAULT),
                ],
            )?;
            env.call_method(
                &manager,
                jni_str!("createNotificationChannel"),
                jni_sig!("(Landroid/app/NotificationChannel;)V"),
                &[JValue::Object(&channel)],
            )?;

            // The application's own icon, or the platform's information one
            // for a package that has none.
            let info = env
                .call_method(
                    &activity,
                    jni_str!("getApplicationInfo"),
                    jni_sig!("()Landroid/content/pm/ApplicationInfo;"),
                    &[],
                )?
                .l()?;
            let mut icon = env
                .get_field(&info, jni_str!("icon"), jni_sig!("I"))?
                .i()?;
            if icon == 0 {
                icon = env
                    .get_static_field(
                        jni_str!("android/R$drawable"),
                        jni_str!("ic_dialog_info"),
                        jni_sig!("I"),
                    )?
                    .i()?;
            }

            // Opens the application when the notification is tapped.
            let package = env
                .call_method(
                    &activity,
                    jni_str!("getPackageName"),
                    jni_sig!("()Ljava/lang/String;"),
                    &[],
                )?
                .l()?;
            let packages = env
                .call_method(
                    &activity,
                    jni_str!("getPackageManager"),
                    jni_sig!("()Landroid/content/pm/PackageManager;"),
                    &[],
                )?
                .l()?;
            let launch = env
                .call_method(
                    &packages,
                    jni_str!("getLaunchIntentForPackage"),
                    jni_sig!("(Ljava/lang/String;)Landroid/content/Intent;"),
                    &[JValue::Object(&package)],
                )?
                .l()?;

            let title = env.new_string(&notification.title)?;
            let body = env.new_string(&notification.body)?;
            let builder = env.new_object(
                jni_str!("android/app/Notification$Builder"),
                jni_sig!("(Landroid/content/Context;Ljava/lang/String;)V"),
                &[JValue::Object(&activity), JValue::Object(&channel_id)],
            )?;
            env.call_method(
                &builder,
                jni_str!("setSmallIcon"),
                jni_sig!("(I)Landroid/app/Notification$Builder;"),
                &[JValue::Int(icon)],
            )?;
            env.call_method(
                &builder,
                jni_str!("setContentTitle"),
                jni_sig!("(Ljava/lang/CharSequence;)Landroid/app/Notification$Builder;"),
                &[JValue::Object(&title)],
            )?;
            env.call_method(
                &builder,
                jni_str!("setContentText"),
                jni_sig!("(Ljava/lang/CharSequence;)Landroid/app/Notification$Builder;"),
                &[JValue::Object(&body)],
            )?;
            env.call_method(
                &builder,
                jni_str!("setAutoCancel"),
                jni_sig!("(Z)Landroid/app/Notification$Builder;"),
                &[JValue::Bool(true)],
            )?;

            use crate::notification::LockScreen;
            let visibility = match &notification.lock_screen {
                LockScreen::Show => Some(Self::VISIBILITY_PUBLIC),
                LockScreen::Redacted(_) => Some(Self::VISIBILITY_PRIVATE),
                LockScreen::Hidden => Some(Self::VISIBILITY_SECRET),
                _ => None,
            };
            if let Some(visibility) = visibility {
                env.call_method(
                    &builder,
                    jni_str!("setVisibility"),
                    jni_sig!("(I)Landroid/app/Notification$Builder;"),
                    &[JValue::Int(visibility)],
                )?;
            }
            // Not a let chain: those need Rust 1.88, and the crate's MSRV is
            // 1.85 (the parser refuses one even in code compiled out).
            let redacted = match &notification.lock_screen {
                LockScreen::Redacted(text) if !text.is_empty() => Some(text),
                _ => None,
            };
            if let Some(text) = redacted {
                // What the locked screen shows instead: the text alone.
                let public = env.new_object(
                    jni_str!("android/app/Notification$Builder"),
                    jni_sig!("(Landroid/content/Context;Ljava/lang/String;)V"),
                    &[JValue::Object(&activity), JValue::Object(&channel_id)],
                )?;
                env.call_method(
                    &public,
                    jni_str!("setSmallIcon"),
                    jni_sig!("(I)Landroid/app/Notification$Builder;"),
                    &[JValue::Int(icon)],
                )?;
                let text = env.new_string(text)?;
                env.call_method(
                    &public,
                    jni_str!("setContentTitle"),
                    jni_sig!("(Ljava/lang/CharSequence;)Landroid/app/Notification$Builder;"),
                    &[JValue::Object(&text)],
                )?;
                let public = env
                    .call_method(
                        &public,
                        jni_str!("build"),
                        jni_sig!("()Landroid/app/Notification;"),
                        &[],
                    )?
                    .l()?;
                env.call_method(
                    &builder,
                    jni_str!("setPublicVersion"),
                    jni_sig!("(Landroid/app/Notification;)Landroid/app/Notification$Builder;"),
                    &[JValue::Object(&public)],
                )?;
            }

            let id = match notification.tag {
                Some(_) => Self::TAGGED_ID,
                None => self.next_id.fetch_add(1, Ordering::SeqCst),
            };
            if !launch.is_null() {
                env.call_method(
                    &launch,
                    jni_str!("addFlags"),
                    jni_sig!("(I)Landroid/content/Intent;"),
                    &[JValue::Int(Self::BRING_BACK)],
                )?;
                // The tag rides in the intent's data, which makes each tag's
                // intent distinct (extras do not count when Android decides
                // whether two pending intents are the same one, so a tag in
                // an extra could come back as an older notification's).
                if let Some(tag) = &notification.tag {
                    let uri = android_intents::tag_uri(env, tag)?;
                    env.call_method(
                        &launch,
                        jni_str!("setData"),
                        jni_sig!("(Landroid/net/Uri;)Landroid/content/Intent;"),
                        &[JValue::Object(&uri)],
                    )?;
                }
                let pending = env
                    .call_static_method(
                        jni_str!("android/app/PendingIntent"),
                        jni_str!("getActivity"),
                        jni_sig!(
                            "(Landroid/content/Context;ILandroid/content/Intent;I)Landroid/app/PendingIntent;"
                        ),
                        &[
                            JValue::Object(&activity),
                            JValue::Int(id),
                            JValue::Object(&launch),
                            JValue::Int(Self::FLAG_IMMUTABLE | Self::FLAG_UPDATE_CURRENT),
                        ],
                    )?
                    .l()?;
                env.call_method(
                    &builder,
                    jni_str!("setContentIntent"),
                    jni_sig!("(Landroid/app/PendingIntent;)Landroid/app/Notification$Builder;"),
                    &[JValue::Object(&pending)],
                )?;
            }
            let built = env
                .call_method(
                    &builder,
                    jni_str!("build"),
                    jni_sig!("()Landroid/app/Notification;"),
                    &[],
                )?
                .l()?;
            // Under a tag, a notification replaces the one showing with it.
            let tag = match &notification.tag {
                Some(tag) => env.new_string(tag)?,
                None => jni::objects::JString::null(),
            };
            env.call_method(
                &manager,
                jni_str!("notify"),
                jni_sig!("(Ljava/lang/String;ILandroid/app/Notification;)V"),
                &[JValue::Object(&tag), JValue::Int(id), JValue::Object(&built)],
            )?;
            Ok(true)
        });
        result.unwrap_or_else(|e| {
            log::warn!("could not post a notification: {e}");
            false
        })
    }

    fn cancel(&self, tag: &str) -> bool {
        use jni::objects::{JObject, JValue};
        use jni::{jni_sig, jni_str};

        // SAFETY: as in `android_window_insets`.
        let vm = unsafe { jni::JavaVM::from_raw(self.app.vm_as_ptr().cast()) };
        let result = vm.attach_current_thread(|env| -> jni::errors::Result<()> {
            let activity = unsafe { JObject::from_raw(env, self.app.activity_as_ptr().cast()) };
            let manager = Self::manager(env, &activity)?;
            let tag = env.new_string(tag)?;
            env.call_method(
                &manager,
                jni_str!("cancel"),
                jni_sig!("(Ljava/lang/String;I)V"),
                &[JValue::Object(&tag), JValue::Int(Self::TAGGED_ID)],
            )?;
            Ok(())
        });
        result
            .map_err(|e| log::warn!("could not cancel a notification: {e}"))
            .is_ok()
    }
}

/// Taps on notifications and deep links, from Android to the application's
/// `on_notification_tap` and `on_deep_link`.
///
/// Both are read from the intent that started the activity, once, and from
/// each later one `DeweyActivity` passes on from `onNewIntent`. A deep link
/// is a `VIEW` intent whose data has one of the application's schemes; the
/// manifest's intent filters, from `deep_links = [...]`, decide which.
///
/// A tagged notification opens the application with an intent whose data is
/// `dewey-notification:<tag>`. If the tap started the process, that intent is
/// the activity's own, read once at startup. If the application was already
/// running, Android hands the intent to `Activity.onNewIntent` — a callback
/// `NativeActivity` drops, and android-activity never sees. So
/// `scripts/mobile.py` builds the application's activity from
/// `scripts/android/DeweyActivity.java`: `NativeActivity` plus an
/// `onNewIntent` that passes the intent to a native method, registered here.
/// With the plain `NativeActivity` (no JDK when the APK was built), a tap
/// that starts the application still arrives; one on a running application
/// only brings it forward, and a deep link to a running application is lost.
#[cfg(target_os = "android")]
mod android_dialogs;

#[cfg(target_os = "android")]
mod android_permissions;

#[cfg(any(target_os = "android", target_os = "linux"))]
mod staging;

#[cfg(target_os = "android")]
mod android_intents {
    use super::AndroidApp;
    use crate::notification::NotificationTaps;
    use crate::runtime::LinkSink;
    use jni::objects::{JObject, JString, JValue};
    use jni::{jni_sig, jni_str};
    use std::sync::Mutex;

    /// The scheme of the data a tagged notification's intent carries.
    const SCHEME: &str = "dewey-notification";

    /// `Intent.ACTION_VIEW`, what a deep link is sent as.
    const ACTION_VIEW: &str = "android.intent.action.VIEW";

    /// Where `deweyIntent` reports, set once the application starts.
    static TAPS: Mutex<Option<NotificationTaps>> = Mutex::new(None);
    static LINKS: Mutex<Option<LinkSink>> = Mutex::new(None);

    /// What an intent brought.
    enum Arrived {
        /// A tap on the notification with this tag.
        Tap(String),
        /// A deep link: the whole URI.
        Link(String),
    }

    /// `dewey-notification:<tag>`, the tag escaped.
    pub(super) fn tag_uri<'local>(
        env: &mut jni::Env<'local>,
        tag: &str,
    ) -> jni::errors::Result<JObject<'local>> {
        let tag = env.new_string(tag)?;
        let encoded = env
            .call_static_method(
                jni_str!("android/net/Uri"),
                jni_str!("encode"),
                jni_sig!("(Ljava/lang/String;)Ljava/lang/String;"),
                &[JValue::Object(&tag)],
            )?
            .l()?;
        let encoded = env.cast_local::<JString>(encoded)?.try_to_string(env)?;
        let uri = env.new_string(format!("{SCHEME}:{encoded}"))?;
        env.call_static_method(
            jni_str!("android/net/Uri"),
            jni_str!("parse"),
            jni_sig!("(Ljava/lang/String;)Landroid/net/Uri;"),
            &[JValue::Object(&uri)],
        )?
        .l()
    }

    /// A Java string as a Rust one; `None` for null.
    fn string(env: &mut jni::Env<'_>, s: JObject<'_>) -> jni::errors::Result<Option<String>> {
        if s.is_null() {
            return Ok(None);
        }
        Ok(Some(env.cast_local::<JString>(s)?.try_to_string(env)?))
    }

    /// The tap or link `intent` carries, if it carries one — taken out of
    /// the intent, so the activity's intent is not read a second time.
    fn take(env: &mut jni::Env<'_>, intent: &JObject<'_>) -> jni::errors::Result<Option<Arrived>> {
        if intent.is_null() {
            return Ok(None);
        }
        let data = env
            .call_method(
                intent,
                jni_str!("getData"),
                jni_sig!("()Landroid/net/Uri;"),
                &[],
            )?
            .l()?;
        if data.is_null() {
            return Ok(None);
        }
        let scheme = env
            .call_method(
                &data,
                jni_str!("getScheme"),
                jni_sig!("()Ljava/lang/String;"),
                &[],
            )?
            .l()?;
        let arrived = if string(env, scheme)?.as_deref() == Some(SCHEME) {
            // Decoded, as the tag was before `tag_uri` escaped it.
            let tag = env
                .call_method(
                    &data,
                    jni_str!("getSchemeSpecificPart"),
                    jni_sig!("()Ljava/lang/String;"),
                    &[],
                )?
                .l()?;
            string(env, tag)?.map(Arrived::Tap)
        } else {
            let action = env
                .call_method(
                    intent,
                    jni_str!("getAction"),
                    jni_sig!("()Ljava/lang/String;"),
                    &[],
                )?
                .l()?;
            if string(env, action)?.as_deref() == Some(ACTION_VIEW) {
                // As sent, not decoded: the application parses it.
                let url = env
                    .call_method(
                        &data,
                        jni_str!("toString"),
                        jni_sig!("()Ljava/lang/String;"),
                        &[],
                    )?
                    .l()?;
                string(env, url)?.map(Arrived::Link)
            } else {
                None
            }
        };
        if arrived.is_none() {
            return Ok(None);
        }
        env.call_method(
            intent,
            jni_str!("setData"),
            jni_sig!("(Landroid/net/Uri;)Landroid/content/Intent;"),
            &[JValue::Object(&JObject::null())],
        )?;
        Ok(arrived)
    }

    fn report(arrived: Arrived) {
        match arrived {
            Arrived::Tap(tag) => {
                let taps = TAPS.lock().unwrap_or_else(|e| e.into_inner()).clone();
                match taps {
                    Some(taps) => taps.tapped(tag),
                    None => log::warn!("a notification was tapped before the application started"),
                }
            }
            Arrived::Link(url) => {
                let links = LINKS.lock().unwrap_or_else(|e| e.into_inner()).clone();
                match links {
                    Some(links) => links(url),
                    None => log::warn!("a deep link arrived before the application started"),
                }
            }
        }
    }

    /// `DeweyActivity.deweyIntent(Intent)`: the activity was handed a new
    /// intent while running. On the activity's (Java) main thread.
    extern "system" fn dewey_intent<'local>(
        mut env: jni::EnvUnowned<'local>,
        _this: JObject<'local>,
        intent: JObject<'local>,
    ) {
        env.with_env(|env| -> jni::errors::Result<()> {
            if let Some(arrived) = take(env, &intent)? {
                report(arrived);
            }
            Ok(())
        })
        .resolve::<jni::errors::LogErrorAndDefault>()
    }

    /// Report taps to `taps` and links to `links`: the one in the intent
    /// that started the activity, now, and later ones as they come, if the
    /// activity is `DeweyActivity`.
    ///
    /// Returns whether the activity is `DeweyActivity`, whose native methods
    /// are now registered: dialogs need them too.
    pub(super) fn install(app: &AndroidApp, taps: NotificationTaps, links: LinkSink) -> bool {
        *TAPS.lock().unwrap_or_else(|e| e.into_inner()) = Some(taps);
        *LINKS.lock().unwrap_or_else(|e| e.into_inner()) = Some(links);

        let mut bridged = false;
        // SAFETY: as in `android_window_insets`.
        let vm = unsafe { jni::JavaVM::from_raw(app.vm_as_ptr().cast()) };
        let result = vm.attach_current_thread(|env| -> jni::errors::Result<Option<Arrived>> {
            let activity = unsafe { JObject::from_raw(env, app.activity_as_ptr().cast()) };
            let class = env.get_object_class(&activity)?;
            // SAFETY: each function takes (env, this) and then the
            // arguments its signature names, in order, and returns nothing.
            let methods = unsafe {
                [
                    jni::NativeMethod::from_raw_parts(
                        jni_str!("deweyIntent"),
                        jni_str!("(Landroid/content/Intent;)V"),
                        dewey_intent as *mut std::ffi::c_void,
                    ),
                    jni::NativeMethod::from_raw_parts(
                        jni_str!("deweyActivityResult"),
                        jni_str!("(IILandroid/content/Intent;)V"),
                        super::android_dialogs::dewey_activity_result as *mut std::ffi::c_void,
                    ),
                    jni::NativeMethod::from_raw_parts(
                        jni_str!("deweyMessageAnswered"),
                        jni_str!("(IZ)V"),
                        super::android_dialogs::dewey_message_answered as *mut std::ffi::c_void,
                    ),
                    jni::NativeMethod::from_raw_parts(
                        jni_str!("deweyPermissionResult"),
                        jni_str!("(IZ)V"),
                        super::android_permissions::dewey_permission_result
                            as *mut std::ffi::c_void,
                    ),
                ]
            };
            // SAFETY: the method table above is valid for the call.
            match unsafe { env.register_native_methods(&class, &methods) } {
                Ok(()) => {
                    bridged = true;
                    log::debug!("notification taps, deep links and dialogs: DeweyActivity");
                }
                Err(e) => {
                    // RegisterNatives leaves NoSuchMethodError pending.
                    if env.exception_check() {
                        env.exception_clear();
                    }
                    log::info!(
                        "the activity is not DeweyActivity ({e}): while the application runs, \
                         a tap on a notification only brings it forward, a deep link is lost, \
                         and there are no dialogs. scripts/mobile.py builds DeweyActivity \
                         when it finds a JDK."
                    )
                }
            }
            let intent = env
                .call_method(
                    &activity,
                    jni_str!("getIntent"),
                    jni_sig!("()Landroid/content/Intent;"),
                    &[],
                )?
                .l()?;
            take(env, &intent)
        });
        match result {
            Ok(Some(arrived)) => report(arrived),
            Ok(None) => {}
            Err(e) => log::warn!("could not read the intent that started the activity: {e}"),
        }
        bridged
    }
}

fn backends(default: egui_wgpu::wgpu::Backends) -> egui_wgpu::wgpu::Backends {
    if let Some(chosen) = egui_wgpu::wgpu::Backends::from_env() {
        return chosen;
    }
    #[cfg(target_os = "android")]
    if android_emulator() {
        log::info!("running in the Android emulator: drawing with GL");
        return egui_wgpu::wgpu::Backends::GL;
    }
    default
}

/// Whether this is the Android emulator, which sets `ro.kernel.qemu` (older
/// images) or `ro.boot.qemu` (newer ones) to 1.
#[cfg(target_os = "android")]
fn android_emulator() -> bool {
    fn property(name: &std::ffi::CStr) -> Vec<u8> {
        // PROP_VALUE_MAX, from <sys/system_properties.h>.
        let mut value = [0u8; 92];
        // SAFETY: a NUL-terminated name and a buffer of PROP_VALUE_MAX bytes,
        // which is the most the call writes.
        let n = unsafe { libc::__system_property_get(name.as_ptr(), value.as_mut_ptr().cast()) };
        value[..n.clamp(0, 91) as usize].to_vec()
    }
    property(c"ro.kernel.qemu") == b"1" || property(c"ro.boot.qemu") == b"1"
}

/// How to ask for a GPU device on a phone.
///
/// egui-wgpu asks for `wgpu::Limits::default()` on anything but GL, which is
/// a desktop's limits, and a phone GPU is entitled to refuse them. The first
/// run on an Android emulator did: "Limit 'max_uniform_buffer_binding_size'
/// value 65536 is better than allowed 16384", no device, no surface, and an
/// activity that closed as it opened — and plenty of real phones report the
/// same 16 KiB. egui needs a uniform buffer of a few bytes, so this asks for
/// the downlevel limits every GPU wgpu supports must meet, with the largest
/// texture the adapter really has.
///
/// It also asks for no debug labels and no validation, which wgpu turns on in
/// every debug build. A phone has no validation layer to give, and labelling
/// objects is what crashed the second run: the emulator's Vulkan driver
/// segfaults inside `vkSetDebugUtilsObjectNameEXT` the first time egui-wgpu
/// names a buffer. `WGPU_DEBUG=1` and `WGPU_VALIDATION=1` still turn them on.
fn wgpu_configuration() -> egui_wgpu::WgpuConfiguration {
    use egui_wgpu::wgpu;
    let defaults = egui_wgpu::WgpuSetupCreateNew::default();
    let setup = egui_wgpu::WgpuSetupCreateNew {
        instance_descriptor: wgpu::InstanceDescriptor {
            flags: wgpu::InstanceFlags::empty().with_env(),
            backends: backends(defaults.instance_descriptor.backends),
            ..defaults.instance_descriptor
        },
        device_descriptor: Arc::new(|adapter: &wgpu::Adapter| {
            let base = if adapter.get_info().backend == wgpu::Backend::Gl {
                wgpu::Limits::downlevel_webgl2_defaults()
            } else {
                wgpu::Limits::downlevel_defaults()
            };
            wgpu::DeviceDescriptor {
                label: Some("dewey mobile device"),
                required_features: wgpu::Features::default(),
                required_limits: base.using_resolution(adapter.limits()),
                memory_hints: wgpu::MemoryHints::MemoryUsage,
            }
        }),
        ..defaults
    };
    egui_wgpu::WgpuConfiguration {
        wgpu_setup: egui_wgpu::WgpuSetup::CreateNew(setup),
        ..egui_wgpu::WgpuConfiguration::default()
    }
}

/// How long the safe area may keep moving after the keyboard is asked for,
/// and how often to look while it does. Android's keyboard animation takes
/// about 300 ms; this leaves room for a slow device.
#[cfg(target_os = "android")]
const SETTLE: Duration = Duration::from_millis(800);
const SETTLE_STEP: Duration = Duration::from_millis(50);

/// Wakes the loop: another thread asked for a frame.
#[derive(Debug, Clone, Copy)]
struct Wake;

struct Host<M: Model + 'static> {
    shell: MobileShell<M>,
    ctx: egui::Context,
    title: String,
    size: (f32, f32),
    insets: Option<Insets>,
    mouse_as_touch: bool,
    window: Option<Arc<Window>>,
    state: Option<egui_winit::State>,
    painter: Option<egui_wgpu::winit::Painter>,
    /// Whether there is a surface to draw on. False while suspended: on
    /// Android the native window is gone, and touching it panics.
    surface: bool,
    /// Whether the first `resumed` has happened, which is the start and not a
    /// return.
    started: bool,
    epoch: Instant,
    next_repaint: Option<Instant>,
    /// Until when to keep drawing although nothing asked to: the keyboard is
    /// sliding in or out and the safe area with it. Android announces the end
    /// of that as `InsetsChanged`, which winit 0.30 drops, so the layout
    /// stayed under the keyboard until something else caused a frame.
    settling_until: Option<Instant>,
    cursor: Position,
    mouse_down: bool,
    closing: bool,
    #[allow(dead_code)]
    proxy: EventLoopProxy<Wake>,
    #[cfg(target_os = "android")]
    android_app: AndroidApp,
    /// Whether the on-screen keyboard was last asked to be up.
    #[cfg(target_os = "android")]
    keyboard_shown: bool,
}

impl<M: Model + 'static> Host<M> {
    fn now(&self) -> Duration {
        self.epoch.elapsed()
    }

    fn redraw(&self) {
        if let Some(w) = &self.window {
            w.request_redraw();
        }
    }

    /// Points per physical pixel, the conversion everything from the platform
    /// needs before the shell sees it.
    fn points(&self) -> f32 {
        let scale = self.window.as_ref().map_or(1.0, |w| w.scale_factor()) as f32;
        let zoom = self.ctx.zoom_factor();
        1.0 / (scale * zoom).max(f32::EPSILON)
    }

    /// The insets the platform reports, in points, unless overridden.
    fn platform_insets(&self) -> Insets {
        if let Some(insets) = self.insets {
            return insets;
        }
        #[cfg(target_os = "android")]
        if let Some(window) = &self.window {
            // Physical pixels, from the platform's own `WindowInsets`.
            if let Some(edges) = android_window_insets(&self.android_app) {
                return edges.scaled(self.points());
            }
            // Older than `WindowInsets` can answer, or the view is not laid
            // out yet: the content rectangle is the best there is. Under
            // Android 15's edge-to-edge it is the whole window, which is why
            // it is not the first choice.
            let r = self.android_app.content_rect();
            if r.right > r.left && r.bottom > r.top {
                let size = window.inner_size();
                let content = crate::core::Rect::new(
                    r.left as f32,
                    r.top as f32,
                    (r.right - r.left) as f32,
                    (r.bottom - r.top) as f32,
                );
                let window = crate::core::Size::new(size.width as f32, size.height as f32);
                return Insets::from_content_rect(window, content).scaled(self.points());
            }
        }
        Insets::ZERO
    }

    fn attach(&mut self, event_loop: &ActiveEventLoop) {
        let window = match &self.window {
            Some(w) => w.clone(),
            None => {
                let attrs = Window::default_attributes()
                    .with_title(self.title.clone())
                    .with_inner_size(winit::dpi::LogicalSize::new(self.size.0, self.size.1));
                match event_loop.create_window(attrs) {
                    Ok(w) => {
                        let w = Arc::new(w);
                        self.window = Some(w.clone());
                        w
                    }
                    Err(e) => {
                        log::error!("could not create a window: {e}");
                        event_loop.exit();
                        return;
                    }
                }
            }
        };

        let painter = self.painter.get_or_insert_with(|| {
            pollster::block_on(egui_wgpu::winit::Painter::new(
                self.ctx.clone(),
                wgpu_configuration(),
                1,
                None,
                false,
                true,
            ))
        });
        if let Err(e) =
            pollster::block_on(painter.set_window(egui::ViewportId::ROOT, Some(window.clone())))
        {
            log::error!("could not create a surface: {e}");
            event_loop.exit();
            return;
        }
        let max_texture = painter.max_texture_side();
        let state = self.state.get_or_insert_with(|| {
            egui_winit::State::new(
                self.ctx.clone(),
                egui::ViewportId::ROOT,
                event_loop,
                Some(window.scale_factor() as f32),
                window.theme(),
                max_texture,
            )
        });
        state.set_max_texture_side(max_texture.unwrap_or(2048));
        self.surface = true;
        window.request_redraw();
    }

    fn paint(&mut self, event_loop: &ActiveEventLoop) {
        if !self.surface {
            return;
        }

        let insets = self.platform_insets();
        self.shell.set_insets(insets);
        let (Some(window), Some(state), Some(painter)) = (
            self.window.clone(),
            self.state.as_mut(),
            self.painter.as_mut(),
        ) else {
            return;
        };
        let input = state.take_egui_input(&window);
        let now = self.epoch.elapsed();
        let output = self.shell.run(&self.ctx, input, now);
        state.handle_platform_output(&window, output.platform_output);
        // egui-winit has just asked winit to show or hide the keyboard, and
        // on Android that request is `ANativeActivity_showSoftInput` with
        // SHOW_IMPLICIT, which current Android ignores for a native activity:
        // the field focused and no keyboard came. Asked again, directly.
        #[cfg(target_os = "android")]
        {
            let want = self.shell.keyboard_target().is_some();
            if want != self.keyboard_shown {
                self.keyboard_shown = want;
                android_soft_keyboard(&self.android_app, want);
                self.settling_until = Some(Instant::now() + SETTLE);
            }
        }

        let ppp = output.pixels_per_point;
        let primitives = self.ctx.tessellate(output.shapes, ppp);
        painter.paint_and_update_textures(
            egui::ViewportId::ROOT,
            ppp,
            [0.0, 0.0, 0.0, 1.0],
            &primitives,
            &output.textures_delta,
            Vec::new(),
        );

        self.next_repaint = None;
        if let Some(viewport) = output.viewport_output.get(&egui::ViewportId::ROOT) {
            for command in &viewport.commands {
                match command {
                    egui::ViewportCommand::Close => self.closing = true,
                    egui::ViewportCommand::Title(t) => window.set_title(t),
                    egui::ViewportCommand::Visible(v) => window.set_visible(*v),
                    egui::ViewportCommand::Minimized(m) => window.set_minimized(*m),
                    egui::ViewportCommand::Focus => window.focus_window(),
                    egui::ViewportCommand::Fullscreen(on) => window
                        .set_fullscreen(on.then_some(winit::window::Fullscreen::Borderless(None))),
                    egui::ViewportCommand::InnerSize(s) => {
                        let _ = window.request_inner_size(winit::dpi::LogicalSize::new(s.x, s.y));
                    }
                    egui::ViewportCommand::OuterPosition(p) => {
                        window.set_outer_position(winit::dpi::LogicalPosition::new(p.x, p.y));
                    }
                    egui::ViewportCommand::WindowLevel(level) => {
                        window.set_window_level(match level {
                            egui::WindowLevel::AlwaysOnTop => {
                                winit::window::WindowLevel::AlwaysOnTop
                            }
                            egui::WindowLevel::AlwaysOnBottom => {
                                winit::window::WindowLevel::AlwaysOnBottom
                            }
                            egui::WindowLevel::Normal => winit::window::WindowLevel::Normal,
                        });
                    }
                    other => log::debug!("viewport command not carried out on mobile: {other:?}"),
                }
            }
            if viewport.repaint_delay < Duration::from_secs(3600) {
                self.next_repaint = Some(Instant::now() + viewport.repaint_delay);
            }
        }
        match self.settling_until {
            Some(until) if until > Instant::now() => {
                let soon = Instant::now() + SETTLE_STEP;
                self.next_repaint = Some(self.next_repaint.map_or(soon, |at| at.min(soon)));
            }
            Some(_) => self.settling_until = None,
            None => {}
        }

        if self.closing || !self.shell.is_running() {
            event_loop.exit();
        }
    }

    fn touch(&mut self, id: u64, phase: TouchPhase, at: Position) {
        log::trace!("touch {id} {phase:?} at {at:?}");
        let now = self.now();
        self.shell.touch(id, phase, at, now);
        // A finger landing changes nothing on screen, so it draws nothing. It
        // used to, and on a device that takes a second to draw a frame — the
        // emulator, rendering in software — the lift was read only after that
        // frame, a second after the landing, and every tap became a long
        // press. A long press that comes due wakes the loop on its own.
        if phase != TouchPhase::Start {
            self.redraw();
        }
    }
}

impl<M: Model + 'static> ApplicationHandler<Wake> for Host<M> {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        self.attach(event_loop);
        if self.started {
            self.shell.resumed();
        }
        self.started = true;
    }

    fn suspended(&mut self, _event_loop: &ActiveEventLoop) {
        // The surface first: on Android the native window is already being
        // torn down, and drawing to it after this point panics.
        self.surface = false;
        if let Some(painter) = self.painter.as_mut() {
            if let Err(e) = pollster::block_on(painter.set_window(egui::ViewportId::ROOT, None)) {
                log::warn!("dropping the surface: {e}");
            }
        }
        self.shell.suspended();
    }

    fn user_event(&mut self, _event_loop: &ActiveEventLoop, _: Wake) {
        self.redraw();
    }

    fn memory_warning(&mut self, _event_loop: &ActiveEventLoop) {
        self.shell.low_memory();
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        let Some(window) = self.window.clone() else {
            return;
        };
        let points = self.points();
        match &event {
            // Touch is read here and never reaches egui, which would turn the
            // first finger into a mouse that presses on landing.
            WindowEvent::Touch(t) => {
                let phase = match t.phase {
                    winit::event::TouchPhase::Started => TouchPhase::Start,
                    winit::event::TouchPhase::Moved => TouchPhase::Move,
                    winit::event::TouchPhase::Ended => TouchPhase::End,
                    winit::event::TouchPhase::Cancelled => TouchPhase::Cancel,
                };
                let at = Position::new(t.location.x as f32 * points, t.location.y as f32 * points);
                self.touch(t.id, phase, at);
                return;
            }
            // Back. winit names Android's key `BrowserBack`, egui has no key
            // for it, and so under eframe it went nowhere. A mouse's back
            // button is the same request on a desktop.
            WindowEvent::KeyboardInput { event: key, .. }
                if matches!(
                    key.logical_key,
                    Key::Named(NamedKey::BrowserBack | NamedKey::GoBack)
                ) =>
            {
                if key.state == ElementState::Pressed && !key.repeat {
                    self.shell.back();
                    if !self.shell.is_running() {
                        event_loop.exit();
                        return;
                    }
                    self.redraw();
                }
                return;
            }
            WindowEvent::MouseInput {
                state: ElementState::Pressed,
                button: MouseButton::Back,
                ..
            } => {
                self.shell.back();
                if !self.shell.is_running() {
                    event_loop.exit();
                    return;
                }
                self.redraw();
                return;
            }
            WindowEvent::CursorMoved { position, .. } if self.mouse_as_touch => {
                self.cursor = Position::new(position.x as f32 * points, position.y as f32 * points);
                if self.mouse_down {
                    self.touch(0, TouchPhase::Move, self.cursor);
                }
                return;
            }
            WindowEvent::MouseInput {
                state,
                button: MouseButton::Left,
                ..
            } if self.mouse_as_touch => {
                let pressed = *state == ElementState::Pressed;
                self.mouse_down = pressed;
                let phase = if pressed {
                    TouchPhase::Start
                } else {
                    TouchPhase::End
                };
                self.touch(0, phase, self.cursor);
                return;
            }
            WindowEvent::RedrawRequested => {
                self.paint(event_loop);
                return;
            }
            WindowEvent::Resized(size) => {
                if let (Some(painter), Some(w), Some(h)) = (
                    self.painter.as_mut(),
                    std::num::NonZeroU32::new(size.width),
                    std::num::NonZeroU32::new(size.height),
                ) {
                    painter.on_window_resized(egui::ViewportId::ROOT, w, h);
                }
            }
            WindowEvent::CloseRequested => {
                // Seen by egui, and so by the model as `CloseRequested` on
                // the next frame; the loop ends after that frame is drawn.
                self.closing = true;
            }
            _ => {}
        }
        if let Some(state) = self.state.as_mut() {
            let response = state.on_window_event(&window, &event);
            if response.repaint || self.closing {
                window.request_redraw();
            }
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        // A finger held still becomes a long press on time, not on the next
        // event that happens to arrive.
        let touch = self.shell.next_deadline().map(|at| self.epoch + at);
        let next = match (touch, self.next_repaint) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        match next {
            Some(at) if at <= Instant::now() => {
                self.redraw();
                event_loop.set_control_flow(ControlFlow::Wait);
            }
            Some(at) => event_loop.set_control_flow(ControlFlow::WaitUntil(at)),
            None => event_loop.set_control_flow(ControlFlow::Wait),
        }
    }

    fn new_events(&mut self, _event_loop: &ActiveEventLoop, cause: winit::event::StartCause) {
        if matches!(cause, winit::event::StartCause::ResumeTimeReached { .. }) {
            self.redraw();
        }
    }
}
