//! System notifications, as `Command::notify` reaches them.
//!
//! A host picks the backend for its platform: with the `notifications`
//! feature, the desktop's own (a toast on Windows, Notification Center on
//! macOS, the freedesktop notification service on Linux); Android's
//! `NotificationManager` on a phone; and in the headless driver a
//! [`NotificationLog`] that keeps what was sent, so a test can read it and
//! nothing appears on the machine running it. [`Program::with_notifications`]
//! replaces the host's choice.
//!
//! Shown and forgotten: a click on a notification does not reach the
//! application yet.
//!
//! [`Program::with_notifications`]: crate::runtime::Program::with_notifications

use std::sync::{Arc, Mutex};

/// A notification to show.
///
/// ```
/// use dewey::notification::Notification;
///
/// let n = Notification::new("Download finished").body("notes.zip, 2.1 MB");
/// assert_eq!(n.title, "Download finished");
/// ```
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Notification {
    /// The first line, in bold on most platforms.
    pub title: String,
    /// The text under it. May be empty.
    pub body: String,
}

impl Notification {
    /// A notification with a title and no body.
    pub fn new(title: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            body: String::new(),
        }
    }

    /// Set the text under the title.
    #[must_use]
    pub fn body(mut self, body: impl Into<String>) -> Self {
        self.body = body.into();
        self
    }
}

/// Somewhere a notification can be shown.
///
/// Called on a task thread, since posting one is a round trip to a system
/// service (D-Bus on Linux, WinRT on Windows).
pub trait NotificationBackend: Send + Sync {
    /// Show `notification`. Returns whether the platform took it; `false`
    /// when there is no service, or the user has not allowed notifications.
    fn notify(&self, notification: &Notification) -> bool;
}

impl<T: NotificationBackend + ?Sized> NotificationBackend for Arc<T> {
    fn notify(&self, notification: &Notification) -> bool {
        (**self).notify(notification)
    }
}

/// Keeps every notification it is given and shows none: what the headless
/// driver uses, and what a test hands to
/// [`Program::with_notifications`](crate::runtime::Program::with_notifications)
/// to see what was sent.
///
/// ```
/// use dewey::notification::{Notification, NotificationBackend, NotificationLog};
///
/// let log = NotificationLog::new();
/// log.notify(&Notification::new("Hello"));
/// assert_eq!(log.sent(), vec![Notification::new("Hello")]);
/// ```
#[derive(Debug, Default)]
pub struct NotificationLog {
    sent: Mutex<Vec<Notification>>,
}

impl NotificationLog {
    /// An empty log.
    pub fn new() -> Self {
        Self::default()
    }

    /// Everything sent so far, oldest first.
    pub fn sent(&self) -> Vec<Notification> {
        self.sent.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
}

impl NotificationBackend for NotificationLog {
    fn notify(&self, notification: &Notification) -> bool {
        self.sent
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(notification.clone());
        true
    }
}

/// No notifications: every one is refused. What a platform without a backend
/// gets — a desktop build without the `notifications` feature, iOS for now —
/// so the application hears `false` rather than nothing.
#[derive(Debug, Default, Clone, Copy)]
pub struct NoNotifications;

impl NotificationBackend for NoNotifications {
    fn notify(&self, notification: &Notification) -> bool {
        log::debug!(
            "no notification backend; dropped {:?} (enable the `notifications` feature)",
            notification.title
        );
        false
    }
}

/// The desktop's own notifications, over `notify-rust`. With the
/// `notifications` feature.
///
/// On Windows an application that no installer has registered has no
/// identity of its own to post a toast under, so the toast names
/// PowerShell's, as every unpackaged program's does. On Linux it needs a
/// notification service on the session bus, which every desktop has and a
/// bare window manager may not.
#[cfg(all(
    feature = "notifications",
    not(any(target_os = "android", target_os = "ios", target_arch = "wasm32"))
))]
#[derive(Debug, Default, Clone)]
pub struct DesktopNotifications {
    app_name: String,
}

#[cfg(all(
    feature = "notifications",
    not(any(target_os = "android", target_os = "ios", target_arch = "wasm32"))
))]
impl DesktopNotifications {
    /// Notifications posted under `app_name`, where the platform shows one.
    pub fn new(app_name: impl Into<String>) -> Self {
        Self {
            app_name: app_name.into(),
        }
    }
}

#[cfg(all(
    feature = "notifications",
    not(any(target_os = "android", target_os = "ios", target_arch = "wasm32"))
))]
impl NotificationBackend for DesktopNotifications {
    fn notify(&self, notification: &Notification) -> bool {
        let mut n = notify_rust::Notification::new();
        n.summary(&notification.title).body(&notification.body);
        if !self.app_name.is_empty() {
            n.appname(&self.app_name);
        }
        match n.show() {
            Ok(_) => true,
            Err(e) => {
                log::warn!("could not show a notification: {e}");
                false
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_log_shared_through_an_arc_sees_what_was_sent() {
        let log = Arc::new(NotificationLog::new());
        let backend: Arc<dyn NotificationBackend> = Arc::new(Arc::clone(&log));
        assert!(backend.notify(&Notification::new("a").body("b")));
        assert_eq!(log.sent(), vec![Notification::new("a").body("b")]);
    }

    #[test]
    fn no_notifications_refuses() {
        assert!(!NoNotifications.notify(&Notification::new("x")));
    }
}
