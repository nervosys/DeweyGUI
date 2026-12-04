//! Runtime permissions: asking the user, while the application runs, for
//! something the platform withholds until they agree — the camera, a
//! location, posting notifications.
//!
//! An application asks with [`Command::request_permission`] and gets a
//! [`PermissionAnswer`] as a message:
//!
//! ```
//! use dewey::agent::driver::HeadlessDriver;
//! use dewey::permission::{PermissionAnswer, ScriptedPermissions};
//! use dewey::prelude::*;
//!
//! #[derive(Default)]
//! struct Scanner { answer: Option<PermissionAnswer> }
//! #[derive(Debug)]
//! enum Msg { Scan, Answered(PermissionAnswer) }
//! impl Model for Scanner {
//!     type Msg = Msg;
//!     fn update(&mut self, msg: Msg) -> Command<Msg> {
//!         match msg {
//!             Msg::Scan => Command::request_permission("CAMERA", Msg::Answered),
//!             Msg::Answered(answer) => {
//!                 self.answer = Some(answer);
//!                 Command::None
//!             }
//!         }
//!     }
//!     fn view(&self, _: &mut Frame<'_>) {}
//! }
//!
//! // A test says what the user answers; the default grants everything.
//! let mut app = HeadlessDriver::new(Scanner::default(), 200.0, 100.0)
//!     .with_permissions(ScriptedPermissions::new().answer("CAMERA", PermissionAnswer::Blocked));
//! app.sender().send(Msg::Scan);
//! app.wait_for_tasks(std::time::Duration::from_secs(5));
//! assert_eq!(app.model().answer, Some(PermissionAnswer::Blocked));
//! ```
//!
//! Permissions are named as Android names them. A short name, `CAMERA`,
//! means `android.permission.CAMERA`, and a dotted name is taken as written.
//!
//! | | What answers |
//! |---|---|
//! | Android | The system's dialog, through `DeweyActivity`. Already granted: [`Granted`](PermissionAnswer::Granted) at once, no dialog. The permission must be declared in the manifest (`permissions = [...]` for `scripts/mobile.py`), or the answer is [`Blocked`](PermissionAnswer::Blocked) |
//! | Windows, macOS, Linux | [`NothingToAsk`]: [`Granted`](PermissionAnswer::Granted). A desktop application has no runtime permissions of this kind |
//! | iOS, the web | [`NoPermissions`]: [`Blocked`](PermissionAnswer::Blocked). Asking is not built |
//! | Headless driver | [`ScriptedPermissions`]: granted unless the test says otherwise |
//!
//! [`Command::request_permission`]: crate::runtime::Command::request_permission

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

/// What became of a request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum PermissionAnswer {
    /// The application has the permission.
    Granted,
    /// The user said no. Asking again shows the dialog again; say why first.
    Denied,
    /// The platform will not ask: the user said no and not to ask again, a
    /// policy forbids it, the permission was not declared, or there is no
    /// way to ask on this platform. Only the system's settings can change
    /// it.
    Blocked,
}

impl PermissionAnswer {
    /// Whether the application has the permission.
    pub fn is_granted(self) -> bool {
        self == Self::Granted
    }
}

/// Whoever answers [`Command::request_permission`](crate::runtime::Command::request_permission).
pub trait PermissionBackend: Send + Sync {
    /// Ask for `permission`, as the application named it, and wait for the
    /// answer. Called on a task thread, never the UI thread.
    fn request(&self, permission: &str) -> PermissionAnswer;
}

impl<T: PermissionBackend + ?Sized> PermissionBackend for Arc<T> {
    fn request(&self, permission: &str) -> PermissionAnswer {
        (**self).request(permission)
    }
}

/// The permission's name without Android's prefix: `CAMERA` for both
/// `CAMERA` and `android.permission.CAMERA`.
///
/// ```
/// assert_eq!(dewey::permission::short_name("android.permission.CAMERA"), "CAMERA");
/// assert_eq!(dewey::permission::short_name("com.example.READ"), "com.example.READ");
/// ```
pub fn short_name(permission: &str) -> &str {
    permission
        .strip_prefix("android.permission.")
        .unwrap_or(permission)
}

/// The name Android knows the permission by: `android.permission.CAMERA` for
/// `CAMERA`, a dotted name as written.
///
/// ```
/// assert_eq!(dewey::permission::android_name("CAMERA"), "android.permission.CAMERA");
/// assert_eq!(dewey::permission::android_name("com.example.READ"), "com.example.READ");
/// ```
pub fn android_name(permission: &str) -> String {
    if permission.contains('.') {
        permission.to_string()
    } else {
        format!("android.permission.{permission}")
    }
}

/// A platform with no runtime permissions: every request is granted. The
/// desktop's.
#[derive(Debug, Default, Clone, Copy)]
pub struct NothingToAsk;

impl PermissionBackend for NothingToAsk {
    fn request(&self, _permission: &str) -> PermissionAnswer {
        PermissionAnswer::Granted
    }
}

/// A platform where asking is not built: every request is blocked.
#[derive(Debug, Default, Clone, Copy)]
pub struct NoPermissions;

impl PermissionBackend for NoPermissions {
    fn request(&self, permission: &str) -> PermissionAnswer {
        log::warn!("cannot ask for {permission} on this platform");
        PermissionAnswer::Blocked
    }
}

/// Answers a test chooses, and a record of what was asked. Anything it was
/// not told about is granted.
///
/// ```
/// use dewey::permission::{PermissionAnswer, PermissionBackend, ScriptedPermissions};
///
/// let user = ScriptedPermissions::new().answer("CAMERA", PermissionAnswer::Denied);
/// assert_eq!(user.request("android.permission.CAMERA"), PermissionAnswer::Denied);
/// assert_eq!(user.request("RECORD_AUDIO"), PermissionAnswer::Granted);
/// assert_eq!(user.asked(), ["CAMERA", "RECORD_AUDIO"]);
/// ```
#[derive(Debug, Default)]
pub struct ScriptedPermissions {
    answers: Mutex<HashMap<String, PermissionAnswer>>,
    asked: Mutex<Vec<String>>,
}

impl ScriptedPermissions {
    /// Grant everything.
    pub fn new() -> Self {
        Self::default()
    }

    /// Answer `permission` with `answer` from now on.
    #[must_use]
    pub fn answer(self, permission: &str, answer: PermissionAnswer) -> Self {
        self.set(permission, answer);
        self
    }

    /// Answer `permission` with `answer` from now on, as a user who changes
    /// their mind in the system's settings would.
    pub fn set(&self, permission: &str, answer: PermissionAnswer) {
        self.answers
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(short_name(permission).to_string(), answer);
    }

    /// Every permission asked for, in order, by its short name.
    pub fn asked(&self) -> Vec<String> {
        self.asked.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
}

impl PermissionBackend for ScriptedPermissions {
    fn request(&self, permission: &str) -> PermissionAnswer {
        let name = short_name(permission);
        self.asked
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(name.to_string());
        self.answers
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(name)
            .copied()
            .unwrap_or(PermissionAnswer::Granted)
    }
}
