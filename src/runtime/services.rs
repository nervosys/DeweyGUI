//! The platform services a command can ask for: the clipboard, dialogs,
//! notifications and runtime permissions.
//!
//! Held by the [`Inbox`](super::Inbox), since every host already hands it
//! each command first: the clipboard and dialog commands then mean the same
//! thing in every host, the way the task commands do. A host only says which
//! backends its platform has, with [`Services::native`] or
//! [`Services::headless`]; [`Program::with_clipboard`] and
//! [`Program::with_dialogs`] set one before the host gets the chance.
//!
//! [`Program::with_clipboard`]: super::Program::with_clipboard
//! [`Program::with_dialogs`]: super::Program::with_dialogs

use crate::clipboard::{ClipboardBackend, MemoryClipboard};
use crate::dialog::{DialogBackend, NullDialogBackend};
use crate::notification::{NotificationBackend, NotificationLog};
use crate::permission::{PermissionBackend, ScriptedPermissions};
use std::sync::Arc;

pub(crate) type Dialogs = Arc<dyn DialogBackend + Send + Sync>;

/// One backend for each service.
pub(crate) struct Services {
    pub(crate) clipboard: Arc<dyn ClipboardBackend>,
    pub(crate) dialogs: Dialogs,
    pub(crate) notifications: Arc<dyn NotificationBackend>,
    pub(crate) permissions: Arc<dyn PermissionBackend>,
}

impl Services {
    /// For a host with no screen: a clipboard of its own, so a test's copy
    /// never lands on the clipboard of the machine running it, and dialogs
    /// that answer as cancelled, since nobody is there to answer them.
    pub(crate) fn headless() -> Self {
        Self {
            clipboard: Arc::new(MemoryClipboard::new()),
            dialogs: Arc::new(NullDialogBackend),
            notifications: Arc::new(NotificationLog::new()),
            // Granted, unless a test scripts another answer.
            permissions: Arc::new(ScriptedPermissions::new()),
        }
    }

    /// For a window on this platform. The desktop clipboard on the desktop.
    /// On a phone, nothing here: Android's mobile host provides its own
    /// clipboard before this is asked, and iOS has none yet. Native dialogs
    /// on the desktop with the `dialogs` feature; cancelled everywhere else.
    /// Desktop notifications under `app_name` with the `notifications`
    /// feature; refused everywhere else, Android's host again providing its
    /// own first.
    #[cfg(any(feature = "egui-backend", feature = "agpu-backend"))]
    pub(crate) fn native(app_name: &str) -> Self {
        #[cfg(not(any(target_os = "android", target_os = "ios", target_arch = "wasm32")))]
        let clipboard: Arc<dyn ClipboardBackend> =
            Arc::new(crate::clipboard::SystemClipboard::new());
        #[cfg(any(target_os = "android", target_os = "ios", target_arch = "wasm32"))]
        let clipboard: Arc<dyn ClipboardBackend> = Arc::new(crate::clipboard::NoClipboard);

        #[cfg(all(
            feature = "dialogs",
            not(any(target_os = "android", target_os = "ios", target_arch = "wasm32"))
        ))]
        let dialogs: Dialogs = Arc::new(crate::dialog::NativeDialogBackend);
        #[cfg(not(all(
            feature = "dialogs",
            not(any(target_os = "android", target_os = "ios", target_arch = "wasm32"))
        )))]
        let dialogs: Dialogs = Arc::new(NullDialogBackend);

        #[cfg(all(
            feature = "notifications",
            not(any(target_os = "android", target_os = "ios", target_arch = "wasm32"))
        ))]
        let notifications: Arc<dyn NotificationBackend> =
            Arc::new(crate::notification::DesktopNotifications::new(app_name));
        #[cfg(not(all(
            feature = "notifications",
            not(any(target_os = "android", target_os = "ios", target_arch = "wasm32"))
        )))]
        let notifications: Arc<dyn NotificationBackend> = {
            let _ = app_name;
            Arc::new(crate::notification::NoNotifications)
        };

        // No runtime permissions on the desktop; on a phone or the web,
        // nothing here asks (Android's host brings its own).
        #[cfg(not(any(target_os = "android", target_os = "ios", target_arch = "wasm32")))]
        let permissions: Arc<dyn PermissionBackend> = Arc::new(crate::permission::NothingToAsk);
        #[cfg(any(target_os = "android", target_os = "ios", target_arch = "wasm32"))]
        let permissions: Arc<dyn PermissionBackend> = Arc::new(crate::permission::NoPermissions);

        Self {
            clipboard,
            dialogs,
            notifications,
            permissions,
        }
    }
}
