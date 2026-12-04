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
//! # Tags
//!
//! A notification given a [`tag`](Notification::tag) is one the application
//! can come back to:
//!
//! - a newer notification with the same tag **replaces** it, rather than
//!   stacking a second one beside it;
//! - [`Command::cancel_notification`] **removes** it, say once the chat it was
//!   about has been read;
//! - a **tap** on it delivers the tag to `update`, through the function given
//!   to [`Program::on_notification_tap`], so the application can open what
//!   the notification was about.
//!
//! A tag is opaque to Dewey and is not shown, but the platform keeps it: in
//! its notification records, in a log, in the intent that reopens an Android
//! application. Use an identifier with no meaning outside the application —
//! a random id per conversation, not a contact's name or address.
//!
//! | | Android | Linux | Windows, macOS | Headless driver |
//! |---|---|---|---|---|
//! | Replace by tag | Yes | Yes | No: a second one appears | Yes (`showing`) |
//! | Cancel by tag | Yes | Yes | No | Yes (`cancelled`) |
//! | Tap reaches `update` | Yes | Yes | No | [`HeadlessDriver::tap_notification`] |
//! | Lock-screen privacy | Yes | No such setting | No such setting | Recorded |
//!
//! [`Program::with_notifications`]: crate::runtime::Program::with_notifications
//! [`Program::on_notification_tap`]: crate::runtime::Program::on_notification_tap
//! [`Command::cancel_notification`]: crate::runtime::Command::cancel_notification
//! [`HeadlessDriver::tap_notification`]: crate::agent::driver::HeadlessDriver::tap_notification

use std::sync::{Arc, Mutex};

/// A notification to show.
///
/// ```
/// use dewey::notification::{LockScreen, Notification};
///
/// let n = Notification::new("Ana")
///     .body("Are we still on for tonight?")
///     .tag("c7f3a1")
///     .lock_screen(LockScreen::Redacted("New message".into()));
/// assert_eq!(n.tag.as_deref(), Some("c7f3a1"));
/// ```
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Notification {
    /// The first line, in bold on most platforms.
    pub title: String,
    /// The text under it. May be empty.
    pub body: String,
    /// What the application calls this notification, if it will replace it,
    /// cancel it, or hear of a tap on it. See [the module](self#tags).
    pub tag: Option<String>,
    /// What a locked screen shows of it.
    pub lock_screen: LockScreen,
}

impl Notification {
    /// A notification with a title and no body.
    pub fn new(title: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            ..Self::default()
        }
    }

    /// Set the text under the title.
    #[must_use]
    pub fn body(mut self, body: impl Into<String>) -> Self {
        self.body = body.into();
        self
    }

    /// Name this notification, so a later one with the same tag replaces it,
    /// [`Command::cancel_notification`](crate::runtime::Command::cancel_notification)
    /// can remove it, and a tap on it reaches `update`. The platform keeps
    /// the tag, so it should mean nothing outside the application.
    #[must_use]
    pub fn tag(mut self, tag: impl Into<String>) -> Self {
        self.tag = Some(tag.into());
        self
    }

    /// Choose what a locked screen shows of this notification.
    #[must_use]
    pub fn lock_screen(mut self, lock_screen: LockScreen) -> Self {
        self.lock_screen = lock_screen;
        self
    }
}

/// What a locked screen shows of a notification.
///
/// Android is the platform with this setting; the desktop notification
/// services have none, and show a notification the same way locked or not
/// (macOS and Windows hide every application's notification content on the
/// lock screen when the user asks them to).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum LockScreen {
    /// Whatever the user's settings say for every application. On Android
    /// that is all of it, unless the user has chosen to hide sensitive
    /// content.
    #[default]
    Platform,
    /// All of it: title and body.
    Show,
    /// Only this text, in place of the title, with no body — "New message",
    /// say. Android's `VISIBILITY_PRIVATE` with a public version. An empty
    /// string leaves the text to the system ("Contents hidden").
    Redacted(String),
    /// Nothing: the notification does not appear until the screen is
    /// unlocked. Android's `VISIBILITY_SECRET`.
    Hidden,
}

/// Where a tap on a notification goes: the door a backend reports one
/// through, which ends in the application's
/// [`Program::on_notification_tap`](crate::runtime::Program::on_notification_tap).
///
/// The host builds it and hands it to every
/// [`notify`](NotificationBackend::notify), and a backend that hears of a
/// tap later — on a thread of its own, from a platform callback — keeps a
/// clone to report it with.
#[derive(Clone)]
pub struct NotificationTaps(Arc<dyn Fn(String) + Send + Sync>);

impl NotificationTaps {
    /// Taps reported to `handler`.
    pub fn new(handler: impl Fn(String) + Send + Sync + 'static) -> Self {
        Self(Arc::new(handler))
    }

    /// Taps nobody hears: for calling a backend outside an application.
    pub fn ignored() -> Self {
        Self::new(|_| {})
    }

    /// The notification tagged `tag` was tapped.
    pub fn tapped(&self, tag: impl Into<String>) {
        (self.0)(tag.into());
    }
}

impl std::fmt::Debug for NotificationTaps {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("NotificationTaps")
    }
}

/// Somewhere a notification can be shown.
///
/// Called on a task thread, since posting one is a round trip to a system
/// service (D-Bus on Linux, WinRT on Windows).
pub trait NotificationBackend: Send + Sync {
    /// Show `notification`, replacing any showing with the same tag. Returns
    /// whether the platform took it; `false` when there is no service, or the
    /// user has not allowed notifications. A tap on a tagged notification is
    /// reported to `taps`, if the platform says when one is tapped.
    fn notify(&self, notification: &Notification, taps: &NotificationTaps) -> bool;

    /// Remove the notification tagged `tag`, if it is still showing. Returns
    /// whether the platform could be asked to; the default, for a platform
    /// that cannot, is `false`.
    fn cancel(&self, tag: &str) -> bool {
        let _ = tag;
        false
    }
}

impl<T: NotificationBackend + ?Sized> NotificationBackend for Arc<T> {
    fn notify(&self, notification: &Notification, taps: &NotificationTaps) -> bool {
        (**self).notify(notification, taps)
    }

    fn cancel(&self, tag: &str) -> bool {
        (**self).cancel(tag)
    }
}

/// Keeps every notification it is given and shows none: what the headless
/// driver uses, and what a test hands to
/// [`Program::with_notifications`](crate::runtime::Program::with_notifications)
/// to see what was sent.
///
/// ```
/// use dewey::notification::{Notification, NotificationBackend, NotificationLog, NotificationTaps};
///
/// let log = NotificationLog::new();
/// let taps = NotificationTaps::ignored();
/// log.notify(&Notification::new("1 new message").tag("chat-a"), &taps);
/// log.notify(&Notification::new("2 new messages").tag("chat-a"), &taps);
/// log.notify(&Notification::new("1 new message").tag("chat-b"), &taps);
/// log.cancel("chat-b");
///
/// assert_eq!(log.sent().len(), 3);
/// assert_eq!(log.showing(), vec![Notification::new("2 new messages").tag("chat-a")]);
/// assert_eq!(log.cancelled(), vec!["chat-b".to_string()]);
/// ```
#[derive(Debug, Default)]
pub struct NotificationLog {
    state: Mutex<LogState>,
}

#[derive(Debug, Default)]
struct LogState {
    sent: Vec<Notification>,
    showing: Vec<Notification>,
    cancelled: Vec<String>,
}

impl NotificationLog {
    /// An empty log.
    pub fn new() -> Self {
        Self::default()
    }

    fn state(&self) -> std::sync::MutexGuard<'_, LogState> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Everything sent so far, oldest first, replaced ones included.
    pub fn sent(&self) -> Vec<Notification> {
        self.state().sent.clone()
    }

    /// What a user would see now: everything sent, less those a later one
    /// with the same tag replaced and those cancelled. Oldest first; a
    /// replacement takes the place of the one it replaced.
    pub fn showing(&self) -> Vec<Notification> {
        self.state().showing.clone()
    }

    /// Every tag cancelled so far, in order, whether or not anything with
    /// that tag was showing.
    pub fn cancelled(&self) -> Vec<String> {
        self.state().cancelled.clone()
    }
}

impl NotificationBackend for NotificationLog {
    fn notify(&self, notification: &Notification, _taps: &NotificationTaps) -> bool {
        let mut state = self.state();
        state.sent.push(notification.clone());
        let replaces = notification.tag.as_ref().and_then(|tag| {
            state
                .showing
                .iter()
                .position(|n| n.tag.as_ref() == Some(tag))
        });
        match replaces {
            Some(i) => state.showing[i] = notification.clone(),
            None => state.showing.push(notification.clone()),
        }
        true
    }

    fn cancel(&self, tag: &str) -> bool {
        let mut state = self.state();
        state.cancelled.push(tag.to_string());
        state.showing.retain(|n| n.tag.as_deref() != Some(tag));
        true
    }
}

/// No notifications: every one is refused. What a platform without a backend
/// gets — a desktop build without the `notifications` feature, iOS for now —
/// so the application hears `false` rather than nothing.
#[derive(Debug, Default, Clone, Copy)]
pub struct NoNotifications;

impl NotificationBackend for NoNotifications {
    fn notify(&self, notification: &Notification, _taps: &NotificationTaps) -> bool {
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
///
/// Tags work on Linux, where the notification service replaces, closes and
/// reports a click on a notification by its id. `notify-rust` offers none of
/// that on Windows or macOS, so there a tag is ignored: a second notification
/// appears beside the first, cancelling does nothing, and a click only
/// brings the platform's attention to the application.
#[cfg(all(
    feature = "notifications",
    not(any(target_os = "android", target_os = "ios", target_arch = "wasm32"))
))]
#[derive(Debug, Default)]
pub struct DesktopNotifications {
    app_name: String,
    /// The notification showing under each tag, to replace or close it.
    #[cfg(all(unix, not(target_os = "macos")))]
    showing: Mutex<std::collections::HashMap<String, notify_rust::NotificationHandle>>,
    /// Notification ids a thread is waiting on a click for. A replacement
    /// keeps its id, and the thread already waiting on it hears its click.
    #[cfg(all(unix, not(target_os = "macos")))]
    waiting: Arc<Mutex<std::collections::HashSet<u32>>>,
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
            #[cfg(all(unix, not(target_os = "macos")))]
            showing: Mutex::default(),
            #[cfg(all(unix, not(target_os = "macos")))]
            waiting: Arc::default(),
        }
    }
}

#[cfg(all(
    feature = "notifications",
    not(any(target_os = "android", target_os = "ios", target_arch = "wasm32"))
))]
impl NotificationBackend for DesktopNotifications {
    fn notify(&self, notification: &Notification, taps: &NotificationTaps) -> bool {
        let mut n = notify_rust::Notification::new();
        n.summary(&notification.title).body(&notification.body);
        if !self.app_name.is_empty() {
            n.appname(&self.app_name);
        }
        #[cfg(all(unix, not(target_os = "macos")))]
        if let Some(tag) = &notification.tag {
            return self.notify_tagged(n, tag, taps);
        }
        let _ = taps;
        match n.show() {
            Ok(_) => true,
            Err(e) => {
                log::warn!("could not show a notification: {e}");
                false
            }
        }
    }

    fn cancel(&self, tag: &str) -> bool {
        #[cfg(all(unix, not(target_os = "macos")))]
        {
            let handle = self
                .showing
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(tag);
            if let Some(handle) = handle {
                handle.close();
            }
            true
        }
        #[cfg(not(all(unix, not(target_os = "macos"))))]
        {
            log::debug!("notification tags are not supported here; {tag:?} not cancelled");
            false
        }
    }
}

#[cfg(all(
    feature = "notifications",
    unix,
    not(any(target_os = "macos", target_os = "android", target_os = "ios"))
))]
impl DesktopNotifications {
    /// Show a tagged notification on the freedesktop service: in place of
    /// the one showing under `tag`, with a default action so a click is
    /// reported, and a thread waiting for that click.
    fn notify_tagged(
        &self,
        mut n: notify_rust::Notification,
        tag: &str,
        taps: &NotificationTaps,
    ) -> bool {
        let mut showing = self.showing.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(previous) = showing.get(tag) {
            n.id(previous.id());
        }
        // "default" is the action a click on the notification's body invokes.
        n.action("default", "Open");
        let handle = match n.show() {
            Ok(handle) => handle,
            Err(e) => {
                log::warn!("could not show a notification: {e}");
                return false;
            }
        };
        let id = handle.id();
        showing.insert(tag.to_string(), handle);
        drop(showing);

        let newly_waiting = self
            .waiting
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(id);
        if newly_waiting {
            let waiting = Arc::clone(&self.waiting);
            let taps = taps.clone();
            let tag = tag.to_string();
            let spawned = std::thread::Builder::new()
                .name("dewey-notification".into())
                .spawn(move || {
                    // Returns on the click, or when the notification closes.
                    notify_rust::handle_action(id, |action: &notify_rust::ActionResponse| {
                        if let notify_rust::ActionResponse::Custom("default") = action {
                            taps.tapped(tag.clone());
                        }
                    });
                    waiting
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .remove(&id);
                });
            if let Err(e) = spawned {
                log::warn!("could not wait for a click on a notification: {e}");
                self.waiting
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .remove(&id);
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_log_shared_through_an_arc_sees_what_was_sent() {
        let log = Arc::new(NotificationLog::new());
        let backend: Arc<dyn NotificationBackend> = Arc::new(Arc::clone(&log));
        let taps = NotificationTaps::ignored();
        assert!(backend.notify(&Notification::new("a").body("b"), &taps));
        assert!(backend.cancel("x"));
        assert_eq!(log.sent(), vec![Notification::new("a").body("b")]);
        assert_eq!(log.cancelled(), vec!["x".to_string()]);
    }

    #[test]
    fn a_replacement_keeps_its_place_and_untagged_ones_stack() {
        let log = NotificationLog::new();
        let taps = NotificationTaps::ignored();
        log.notify(&Notification::new("a1").tag("a"), &taps);
        log.notify(&Notification::new("plain"), &taps);
        log.notify(&Notification::new("plain"), &taps);
        log.notify(&Notification::new("a2").tag("a"), &taps);
        let titles: Vec<_> = log.showing().into_iter().map(|n| n.title).collect();
        assert_eq!(titles, ["a2", "plain", "plain"]);
    }

    #[test]
    fn no_notifications_refuses_and_cannot_cancel() {
        let taps = NotificationTaps::ignored();
        assert!(!NoNotifications.notify(&Notification::new("x"), &taps));
        assert!(!NoNotifications.cancel("x"));
    }

    #[test]
    fn taps_reach_their_handler() {
        let heard = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&heard);
        let taps = NotificationTaps::new(move |tag| sink.lock().unwrap().push(tag));
        taps.clone().tapped("chat-a");
        assert_eq!(*heard.lock().unwrap(), ["chat-a"]);
    }
}
