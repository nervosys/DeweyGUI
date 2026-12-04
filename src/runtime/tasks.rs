//! Work off the UI thread, and the way its results come back.
//!
//! Every host ran `Command::Task` synchronously inside `Model::update`, under
//! a doc comment saying it was asynchronous. A task that slept for a second
//! froze the window for a second; `TaskWithTimeout` blocked the frame for up
//! to its whole timeout, waiting on a thread it had spawned only to wait for;
//! and `TaskCancellable` handed out a token that nothing could ever use, since
//! the task had finished before `update` returned it. Applications noticed:
//! `examples/chat.rs` streamed a reply as a batch of sleeping tasks and the
//! window froze until all of it appeared at once, and IronChat built its own
//! worker thread and polled it on every tick.
//!
//! Now each task runs on a thread of its own and posts its message to an
//! [`Inbox`], which the host drains at the start of each frame. Posting wakes
//! the host, so an idle window with no tick still sees the result promptly.
//! [`MsgSender`] is the same door held by application code: the handle a
//! [`Command::Stream`](super::Command::Stream) task is given, and the one
//! [`Program::sender`](super::Program::sender) returns for a worker that lives
//! as long as the application.
//!
//! One implementation, used by every host. The copies are what diverge.

use super::Command;
use super::services::{Dialogs, Services};
use crate::clipboard::{ClipboardBackend, NoClipboard};
use crate::dialog::NullDialogBackend;
use crate::notification::{NoNotifications, NotificationBackend, NotificationTaps};
use crate::permission::{NoPermissions, PermissionBackend};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

type Waker = Arc<dyn Fn() + Send + Sync>;

/// What the application makes of a tap on a notification: its tag, turned
/// into a message for `update`.
pub(crate) type TapHandler<Msg> = Arc<dyn Fn(String) -> Msg + Send + Sync>;

/// Where a host reports a deep link, from any thread: the whole URL.
#[cfg_attr(not(all(feature = "mobile", target_os = "android")), allow(dead_code))]
pub(crate) type LinkSink = Arc<dyn Fn(String) + Send + Sync>;

/// The application's `on_deep_link`: the schemes it takes, and what a link
/// with one of them means.
struct LinkHandler<Msg> {
    schemes: Vec<String>,
    make: TapHandler<Msg>,
}

/// Messages waiting for the UI thread, from tasks and from [`MsgSender`]s.
pub(crate) struct Inbox<Msg> {
    queue: Mutex<VecDeque<Msg>>,
    /// Signalled on every post and every task that ends, for
    /// [`wait_idle`](Self::wait_idle).
    changed: Condvar,
    /// Tasks started and not yet finished. A headless test waits on this.
    running: AtomicUsize,
    /// Set when the application has ended: posting is then refused, so a
    /// worker can tell it should stop.
    closed: AtomicBool,
    /// How to wake the host. Installed when the host starts; a message posted
    /// before then waits in the queue for the first frame.
    waker: Mutex<Option<Waker>>,
    /// Where `WriteClipboard` and `ReadClipboard` go. Set by the application,
    /// or else by the host for its platform.
    clipboard: Mutex<Option<Arc<dyn ClipboardBackend>>>,
    /// Who answers `OpenFile`, `SaveFile` and `ShowMessage`. Likewise.
    dialogs: Mutex<Option<Dialogs>>,
    /// Who shows `Notify`. Likewise.
    notifications: Mutex<Option<Arc<dyn NotificationBackend>>>,
    /// Who answers `RequestPermission`. Likewise.
    permissions: Mutex<Option<Arc<dyn PermissionBackend>>>,
    /// The application's `on_notification_tap`, if it gave one.
    on_tap: Mutex<Option<TapHandler<Msg>>>,
    /// The application's `on_deep_link`, if it gave one.
    on_link: Mutex<Option<Arc<LinkHandler<Msg>>>>,
}

impl<Msg: Send + 'static> Inbox<Msg> {
    pub(crate) fn new() -> Arc<Self> {
        Arc::new(Self {
            queue: Mutex::new(VecDeque::new()),
            changed: Condvar::new(),
            running: AtomicUsize::new(0),
            closed: AtomicBool::new(false),
            waker: Mutex::new(None),
            clipboard: Mutex::new(None),
            dialogs: Mutex::new(None),
            notifications: Mutex::new(None),
            permissions: Mutex::new(None),
            on_tap: Mutex::new(None),
            on_link: Mutex::new(None),
        })
    }

    /// Use this clipboard, whatever the host would have picked.
    pub(crate) fn set_clipboard(&self, clipboard: Arc<dyn ClipboardBackend>) {
        *self.clipboard.lock().unwrap_or_else(|e| e.into_inner()) = Some(clipboard);
    }

    /// Use these dialogs, whatever the host would have picked.
    pub(crate) fn set_dialogs(&self, dialogs: Dialogs) {
        *self.dialogs.lock().unwrap_or_else(|e| e.into_inner()) = Some(dialogs);
    }

    /// Show notifications here, whatever the host would have picked.
    pub(crate) fn set_notifications(&self, notifications: Arc<dyn NotificationBackend>) {
        *self.notifications.lock().unwrap_or_else(|e| e.into_inner()) = Some(notifications);
    }

    /// Answer permission requests here, whatever the host would have picked.
    pub(crate) fn set_permissions(&self, permissions: Arc<dyn PermissionBackend>) {
        *self.permissions.lock().unwrap_or_else(|e| e.into_inner()) = Some(permissions);
    }

    /// Turn a tap on a tagged notification into this message.
    pub(crate) fn set_tap_handler(&self, handler: TapHandler<Msg>) {
        *self.on_tap.lock().unwrap_or_else(|e| e.into_inner()) = Some(handler);
    }

    /// The message a tap on the notification tagged `tag` means, if the
    /// application said what it means.
    pub(crate) fn tap_message(&self, tag: String) -> Option<Msg> {
        let handler = self
            .on_tap
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        match handler {
            Some(handler) => Some(handler(tag)),
            None => {
                log::debug!("a notification was tapped and no on_notification_tap was given");
                None
            }
        }
    }

    /// Turn a deep link with one of `schemes` into this message.
    pub(crate) fn set_link_handler(&self, schemes: Vec<String>, handler: TapHandler<Msg>) {
        for scheme in &schemes {
            if crate::deep_link::scheme(&format!("{scheme}:")).as_deref()
                != Some(scheme.to_ascii_lowercase().as_str())
            {
                log::warn!("{scheme:?} is not a URL scheme: no link will have it");
            }
        }
        *self.on_link.lock().unwrap_or_else(|e| e.into_inner()) = Some(Arc::new(LinkHandler {
            schemes,
            make: handler,
        }));
    }

    /// The message the link `url` means, if the application takes links with
    /// its scheme.
    pub(crate) fn link_message(&self, url: String) -> Option<Msg> {
        let handler = self
            .on_link
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        match handler {
            Some(h) if crate::deep_link::has_scheme(&url, &h.schemes) => Some((h.make)(url)),
            Some(h) => {
                // On Android the manifest chose what to send; a link it let
                // through and the application refuses means the two lists
                // disagree.
                log::warn!(
                    "a deep link arrived with a scheme on_deep_link does not list ({:?}):                      dropped",
                    h.schemes
                );
                None
            }
            None => {
                log::debug!("a deep link arrived and no on_deep_link was given");
                None
            }
        }
    }

    /// Where a host reports deep links: posted here as the application's
    /// message. Holds the inbox weakly, as [`taps`](Self::taps) does.
    #[cfg_attr(not(all(feature = "mobile", target_os = "android")), allow(dead_code))]
    pub(crate) fn links(self: &Arc<Self>) -> LinkSink {
        let inbox = Arc::downgrade(self);
        Arc::new(move |url| {
            if let Some(inbox) = inbox.upgrade() {
                if let Some(msg) = inbox.link_message(url) {
                    inbox.post(msg);
                }
            }
        })
    }

    /// Deliver the link in `args` that the application was started to open,
    /// if there is one: how Windows and Linux pass it. For the desktop
    /// hosts, which call it with the process's arguments.
    #[cfg_attr(
        not(any(feature = "egui-backend", feature = "agpu-backend")),
        allow(dead_code)
    )]
    pub(crate) fn post_launch_link(&self, args: impl IntoIterator<Item = std::ffi::OsString>) {
        let handler = self
            .on_link
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let Some(handler) = handler else { return };
        if let Some(url) = crate::deep_link::from_args(args, &handler.schemes) {
            self.post((handler.make)(url));
        }
    }

    /// Where a backend reports taps: posted here as the application's
    /// message, from whatever thread the platform reports them on. Holds the
    /// inbox weakly, so a platform callback that outlives the application
    /// posts into nothing rather than keeping it alive.
    pub(crate) fn taps(self: &Arc<Self>) -> NotificationTaps {
        let inbox = Arc::downgrade(self);
        NotificationTaps::new(move |tag| {
            if let Some(inbox) = inbox.upgrade() {
                if let Some(msg) = inbox.tap_message(tag) {
                    inbox.post(msg);
                }
            }
        })
    }

    /// The host's backends, for each service the application has not set.
    pub(crate) fn provide(&self, services: Services) {
        self.clipboard
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get_or_insert(services.clipboard);
        self.dialogs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get_or_insert(services.dialogs);
        self.notifications
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get_or_insert(services.notifications);
        self.permissions
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get_or_insert(services.permissions);
    }

    fn permissions(&self) -> Arc<dyn PermissionBackend> {
        let permissions = self.permissions.lock().unwrap_or_else(|e| e.into_inner());
        permissions
            .clone()
            .unwrap_or_else(|| Arc::new(NoPermissions))
    }

    pub(crate) fn notifications(&self) -> Arc<dyn NotificationBackend> {
        let notifications = self.notifications.lock().unwrap_or_else(|e| e.into_inner());
        notifications
            .clone()
            .unwrap_or_else(|| Arc::new(NoNotifications))
    }

    fn clipboard(&self) -> Arc<dyn ClipboardBackend> {
        let clipboard = self.clipboard.lock().unwrap_or_else(|e| e.into_inner());
        clipboard.clone().unwrap_or_else(|| Arc::new(NoClipboard))
    }

    fn dialogs(&self) -> Dialogs {
        let dialogs = self.dialogs.lock().unwrap_or_else(|e| e.into_inner());
        dialogs
            .clone()
            .unwrap_or_else(|| Arc::new(NullDialogBackend))
    }

    /// How the host is woken when a message arrives. Only a windowed host
    /// has anything to wake.
    #[cfg(any(feature = "egui-backend", feature = "agpu-backend", test))]
    pub(crate) fn set_waker(&self, waker: impl Fn() + Send + Sync + 'static) {
        *self.waker.lock().unwrap_or_else(|e| e.into_inner()) = Some(Arc::new(waker));
    }

    /// Refuse further posts. Called when the application ends.
    pub(crate) fn close(&self) {
        self.closed.store(true, Ordering::SeqCst);
        self.changed.notify_all();
    }

    fn post(&self, msg: Msg) -> bool {
        if self.closed.load(Ordering::SeqCst) {
            return false;
        }
        self.queue
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push_back(msg);
        self.changed.notify_all();
        self.wake();
        true
    }

    fn wake(&self) {
        // Cloned out so the waker runs without the lock held: it may call
        // back into a host that posts.
        let waker = self.waker.lock().unwrap_or_else(|e| e.into_inner()).clone();
        if let Some(wake) = waker {
            wake();
        }
    }

    /// Everything waiting, oldest first.
    pub(crate) fn drain(&self) -> Vec<Msg> {
        self.queue
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .drain(..)
            .collect()
    }

    /// Tasks still running.
    pub(crate) fn running(&self) -> usize {
        self.running.load(Ordering::SeqCst)
    }

    /// Block until no task is running and nothing is queued, or the deadline
    /// passes. Returns whether it got there. Messages are left in the queue
    /// for the caller to drain.
    ///
    /// Only for a host with no frame loop of its own — the headless driver,
    /// where a test needs to say "and now the download has finished".
    pub(crate) fn wait_idle(&self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        let mut queue = self.queue.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            if self.running() == 0 {
                return true;
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return false;
            }
            queue = self
                .changed
                .wait_timeout(queue, left)
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
    }

    /// One running task is done. Under the queue's lock, which
    /// [`wait_idle`](Self::wait_idle) holds from its check to its wait: without
    /// it, a task ending between the two was missed and the wait ran to its
    /// deadline.
    fn finish_one(&self) {
        let _queue = self.queue.lock().unwrap_or_else(|e| e.into_inner());
        self.running.fetch_sub(1, Ordering::SeqCst);
        self.changed.notify_all();
    }

    /// Run `work` on a thread of its own, counted as a running task until it
    /// returns, panics included.
    fn spawn(self: &Arc<Self>, work: impl FnOnce() + Send + 'static) {
        struct Finished<Msg: Send + 'static>(Arc<Inbox<Msg>>);
        impl<Msg: Send + 'static> Drop for Finished<Msg> {
            fn drop(&mut self) {
                self.0.finish_one();
                // A task that ends without posting still changes something a
                // headless caller is waiting on.
                self.0.wake();
            }
        }
        self.running.fetch_add(1, Ordering::SeqCst);
        let finished = Finished(Arc::clone(self));
        let spawned = std::thread::Builder::new()
            .name("dewey-task".into())
            .spawn(move || {
                let _finished = finished;
                work();
            });
        if let Err(e) = spawned {
            // The closure, and the guard inside it, were dropped with the
            // error, so the count is already back where it was.
            log::error!("could not start a task thread: {e}");
        }
    }

    /// Start a task, clipboard, dialog or notification command and return
    /// `None`, or hand
    /// any other command back for the host to carry out.
    ///
    /// Every host calls this first in its `process_command`, so these
    /// commands mean the same thing everywhere.
    pub(crate) fn start(self: &Arc<Self>, cmd: Command<Msg>) -> Option<Command<Msg>> {
        match cmd {
            Command::Task(task) => {
                let inbox = Arc::clone(self);
                self.spawn(move || {
                    inbox.post(task());
                });
                None
            }
            Command::TaskCancellable { task, token } => {
                let inbox = Arc::clone(self);
                self.spawn(move || {
                    let msg = task(token);
                    inbox.post(msg);
                });
                None
            }
            Command::Stream(task) => {
                let sender = MsgSender {
                    inbox: Arc::clone(self),
                };
                self.spawn(move || task(sender));
                None
            }
            Command::TaskWithTimeout {
                task,
                timeout,
                on_timeout,
            } => {
                // Whichever finishes first is delivered, and the other is
                // dropped. The task's thread is not stopped — a thread cannot
                // be — so a result that arrives late is discarded, which is
                // what a timeout promises the application.
                let settled = Arc::new(AtomicBool::new(false));
                let inbox = Arc::clone(self);
                let first = Arc::clone(&settled);
                self.spawn(move || {
                    let msg = task();
                    if !first.swap(true, Ordering::SeqCst) {
                        inbox.post(msg);
                    }
                });
                let inbox = Arc::clone(self);
                // The timer is not a counted task: a headless caller waiting
                // for work to finish should not wait out a timeout the work
                // already beat. It is counted only until it fires or loses.
                let timer = Arc::clone(&settled);
                self.running.fetch_add(1, Ordering::SeqCst);
                let spawned = std::thread::Builder::new()
                    .name("dewey-task-timeout".into())
                    .spawn(move || {
                        let deadline = Instant::now() + timeout;
                        // Woken by every post and task end, so it stops
                        // counting as soon as the task wins.
                        let mut queue = inbox.queue.lock().unwrap_or_else(|e| e.into_inner());
                        while !timer.load(Ordering::SeqCst) {
                            let left = deadline.saturating_duration_since(Instant::now());
                            if left.is_zero() {
                                break;
                            }
                            queue = inbox
                                .changed
                                .wait_timeout(queue, left)
                                .unwrap_or_else(|e| e.into_inner())
                                .0;
                        }
                        drop(queue);
                        if !timer.swap(true, Ordering::SeqCst) {
                            inbox.post(on_timeout);
                        }
                        inbox.finish_one();
                    });
                if let Err(e) = spawned {
                    self.running.fetch_sub(1, Ordering::SeqCst);
                    log::error!("could not start a task timer: {e}");
                }
                None
            }
            Command::WriteClipboard(text) => {
                // On this thread, so a read started after it sees it.
                self.clipboard().write_text(&text);
                None
            }
            Command::ReadClipboard(then) => {
                let clipboard = self.clipboard();
                self.deliver(move || then(clipboard.read_text()));
                None
            }
            Command::OpenFile { dialog, on_pick } => {
                let dialogs = self.dialogs();
                self.deliver(move || on_pick(dialogs.open_file(&dialog)));
                None
            }
            Command::SaveFile { dialog, on_pick } => {
                let dialogs = self.dialogs();
                self.deliver(move || on_pick(dialogs.save_file(&dialog)));
                None
            }
            Command::ShowMessage { message, on_close } => {
                let dialogs = self.dialogs();
                self.deliver(move || on_close(dialogs.message_box(&message)));
                None
            }
            Command::Notify(notification) => {
                // Nothing comes back now; a tap on it, later, through `taps`.
                let notifications = self.notifications();
                let taps = self.taps();
                self.spawn(move || {
                    notifications.notify(&notification, &taps);
                });
                None
            }
            Command::RequestPermission {
                permission,
                on_answer,
            } => {
                // Waits for the user, so on a task thread like a dialog.
                let permissions = self.permissions();
                self.deliver(move || on_answer(permissions.request(&permission)));
                None
            }
            Command::CancelNotification(tag) => {
                let notifications = self.notifications();
                self.spawn(move || {
                    notifications.cancel(&tag);
                });
                None
            }
            other => Some(other),
        }
    }

    /// Run `work` on a task thread and post the message it returns.
    fn deliver(self: &Arc<Self>, work: impl FnOnce() -> Msg + Send + 'static) {
        let inbox = Arc::clone(self);
        self.spawn(move || {
            inbox.post(work());
        });
    }
}

/// The application's own hold on its inbox: when the host that owns it is
/// dropped, the inbox is closed, and a worker holding a [`MsgSender`] learns
/// so from `send` returning `false` rather than posting into nothing forever.
///
/// A wrapper rather than `Drop` on the host, which would forbid moving the
/// model out of it (`HeadlessDriver::into_model`).
pub(crate) struct OwnedInbox<Msg>(Arc<Inbox<Msg>>);

impl<Msg> OwnedInbox<Msg> {
    pub(crate) fn new(inbox: Arc<Inbox<Msg>>) -> Self {
        Self(inbox)
    }
}

impl<Msg> std::ops::Deref for OwnedInbox<Msg> {
    type Target = Arc<Inbox<Msg>>;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl<Msg> Drop for OwnedInbox<Msg> {
    fn drop(&mut self) {
        self.0.closed.store(true, Ordering::SeqCst);
        self.0.changed.notify_all();
    }
}

/// Delivers messages to a running application from any thread.
///
/// A [`Command::Stream`](super::Command::Stream) task is handed one; a worker
/// that outlives any single command gets one from
/// [`Program::sender`](super::Program::sender) or
/// [`HeadlessDriver::sender`](crate::agent::driver::HeadlessDriver::sender).
/// Each message reaches `Model::update` on the UI thread, in the order it was
/// sent, at the start of the next frame — and sending wakes an idle window, so
/// that frame comes promptly with no tick running.
///
/// ```
/// use dewey::prelude::*;
///
/// # #[derive(Default)] struct App { lines: Vec<String> }
/// # #[derive(Debug)] enum Msg { Line(String), Done }
/// # impl Model for App {
/// #     type Msg = Msg;
/// #     fn update(&mut self, msg: Msg) -> Command<Msg> {
/// #         if let Msg::Line(l) = msg { self.lines.push(l) }
/// #         Command::None
/// #     }
/// #     fn view(&self, _: &mut Frame<'_>) {}
/// # }
/// let fetch: Command<Msg> = Command::stream(|tx| {
///     for line in ["one", "two", "three"] {
///         // `send` is false once the application has ended: stop working.
///         if !tx.send(Msg::Line(line.into())) {
///             return;
///         }
///     }
///     tx.send(Msg::Done);
/// });
/// ```
pub struct MsgSender<Msg> {
    inbox: Arc<Inbox<Msg>>,
}

impl<Msg> Clone for MsgSender<Msg> {
    fn clone(&self) -> Self {
        Self {
            inbox: Arc::clone(&self.inbox),
        }
    }
}

impl<Msg> std::fmt::Debug for MsgSender<Msg> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MsgSender")
            .field("closed", &self.inbox.closed.load(Ordering::SeqCst))
            .finish()
    }
}

impl<Msg: Send + 'static> MsgSender<Msg> {
    pub(crate) fn new(inbox: Arc<Inbox<Msg>>) -> Self {
        Self { inbox }
    }

    /// Queue a message for `Model::update` and wake the application.
    ///
    /// Returns `false`, and drops the message, once the application has
    /// ended. A worker that loops should stop when it sees that.
    pub fn send(&self, msg: Msg) -> bool {
        self.inbox.post(msg)
    }

    /// Whether the application has ended, so nothing sent will arrive.
    pub fn is_closed(&self) -> bool {
        self.inbox.closed.load(Ordering::SeqCst)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::CancellationToken;

    fn wait(inbox: &Inbox<u32>) -> Vec<u32> {
        assert!(
            inbox.wait_idle(Duration::from_secs(5)),
            "tasks never finished"
        );
        inbox.drain()
    }

    fn link_inbox() -> Arc<Inbox<u32>> {
        let inbox = Inbox::<u32>::new();
        // The message is the URL's length: enough to tell links apart.
        inbox.set_link_handler(
            vec!["notes".into()],
            Arc::new(|url: String| url.len() as u32),
        );
        inbox
    }

    #[test]
    fn a_link_from_another_thread_is_posted_only_with_a_listed_scheme() {
        let inbox = link_inbox();
        let links = inbox.links();
        std::thread::spawn(move || {
            links("NOTES://note/3".into());
            links("https://example.com".into());
        })
        .join()
        .unwrap();
        assert_eq!(inbox.drain(), vec!["NOTES://note/3".len() as u32]);
    }

    #[test]
    fn the_launch_link_is_the_argument_with_a_listed_scheme() {
        let inbox = link_inbox();
        inbox.post_launch_link(["--verbose".into(), "notes:3".into(), "notes:4".into()]);
        assert_eq!(inbox.drain(), vec![7]);

        let without = Inbox::<u32>::new();
        without.post_launch_link(["notes:3".into()]);
        assert!(without.drain().is_empty());
    }

    #[test]
    fn a_link_after_the_application_has_gone_goes_nowhere() {
        let inbox = link_inbox();
        let links = inbox.links();
        drop(inbox);
        links("notes:3".into());
    }

    #[test]
    fn a_task_runs_off_the_calling_thread() {
        let inbox = Inbox::<u32>::new();
        let started = Instant::now();
        let none = inbox.start(Command::Task(Box::new(|| {
            std::thread::sleep(Duration::from_millis(200));
            7
        })));
        assert!(none.is_none());
        assert!(
            started.elapsed() < Duration::from_millis(100),
            "starting a task blocked for {:?}: it ran on the caller's thread",
            started.elapsed()
        );
        assert_eq!(inbox.running(), 1);
        assert_eq!(wait(&inbox), vec![7]);
    }

    #[test]
    fn a_stream_delivers_every_message_in_order() {
        let inbox = Inbox::<u32>::new();
        inbox.start(Command::Stream(Box::new(|tx| {
            for i in 0..100 {
                tx.send(i);
            }
        })));
        assert_eq!(wait(&inbox), (0..100).collect::<Vec<_>>());
    }

    #[test]
    fn a_timeout_delivers_whichever_finishes_first_and_only_that() {
        let inbox = Inbox::<u32>::new();
        inbox.start(Command::TaskWithTimeout {
            task: Box::new(|| {
                std::thread::sleep(Duration::from_millis(300));
                1
            }),
            timeout: Duration::from_millis(50),
            on_timeout: 2,
        });
        assert_eq!(wait(&inbox), vec![2], "the timeout must win");
        // The slow task finishes later and must not be delivered as well.
        std::thread::sleep(Duration::from_millis(400));
        assert!(
            inbox.drain().is_empty(),
            "a late result arrived after the timeout"
        );

        let started = Instant::now();
        inbox.start(Command::TaskWithTimeout {
            task: Box::new(|| 3),
            timeout: Duration::from_secs(30),
            on_timeout: 4,
        });
        assert_eq!(wait(&inbox), vec![3], "the task must win");
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "waiting for a task that finished at once took {:?}: the timer was waited out",
            started.elapsed()
        );
    }

    #[test]
    fn a_cancellable_task_can_be_cancelled_while_it_runs() {
        let inbox = Inbox::<u32>::new();
        let token = CancellationToken::new();
        inbox.start(Command::TaskCancellable {
            task: Box::new(|token: CancellationToken| {
                let mut spins = 0;
                while !token.is_cancelled() && spins < 500 {
                    std::thread::sleep(Duration::from_millis(10));
                    spins += 1;
                }
                if token.is_cancelled() { 0 } else { 1 }
            }),
            token: token.clone(),
        });
        std::thread::sleep(Duration::from_millis(50));
        token.cancel();
        assert_eq!(wait(&inbox), vec![0], "the task never saw the cancellation");
    }

    #[test]
    fn posting_wakes_the_host_and_is_refused_once_closed() {
        let inbox = Inbox::<u32>::new();
        let woken = Arc::new(AtomicUsize::new(0));
        let count = Arc::clone(&woken);
        inbox.set_waker(move || {
            count.fetch_add(1, Ordering::SeqCst);
        });
        let tx = MsgSender::new(Arc::clone(&inbox));
        assert!(tx.send(1));
        assert!(
            woken.load(Ordering::SeqCst) >= 1,
            "a post did not wake the host"
        );
        inbox.close();
        assert!(!tx.send(2), "a post after the end was accepted");
        assert!(tx.is_closed());
        assert_eq!(inbox.drain(), vec![1]);
    }

    #[test]
    fn a_panicking_task_is_not_counted_forever() {
        let inbox = Inbox::<u32>::new();
        inbox.start(Command::Task(Box::new(|| panic!("task failed"))));
        assert!(inbox.wait_idle(Duration::from_secs(5)));
        assert!(inbox.drain().is_empty());
    }
}
