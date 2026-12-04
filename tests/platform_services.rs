//! The clipboard and dialogs, as an application reaches them through
//! commands.
//!
//! Every host hands these commands to the shared inbox, so what is tested
//! here is what an application sees: a copy that a paste in the same update
//! sees, a dialog that runs while the window keeps drawing, an answer that
//! arrives as a message, and a headless run that never touches the clipboard
//! of the machine running it.

use dewey::agent::driver::HeadlessDriver;
use dewey::agent::protocol::AgentRequest;
use dewey::backend::mobile::{MobileShell, egui};
use dewey::clipboard::{ClipboardBackend, MemoryClipboard};
use dewey::dialog::{DialogBackend, MessageBox, MessageBoxResult, OpenFileDialog, SaveFileDialog};
use dewey::prelude::*;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

#[derive(Default)]
struct App {
    pasted: Vec<Option<String>>,
    opened: Option<Vec<PathBuf>>,
    saved: Option<Option<PathBuf>>,
    answered: Option<MessageBoxResult>,
}

#[derive(Debug)]
enum Msg {
    CopyThenPaste,
    Paste,
    Pasted(Option<String>),
    Open,
    Opened(Vec<PathBuf>),
    Save,
    Saved(Option<PathBuf>),
    Ask,
    Answered(MessageBoxResult),
}

impl Model for App {
    type Msg = Msg;

    fn update(&mut self, msg: Msg) -> Command<Msg> {
        match msg {
            Msg::CopyThenPaste => Command::Batch(vec![
                Command::copy_text("from the app"),
                Command::read_clipboard(Msg::Pasted),
            ]),
            Msg::Paste => Command::read_clipboard(Msg::Pasted),
            Msg::Pasted(text) => {
                self.pasted.push(text);
                Command::None
            }
            Msg::Open => {
                Command::open_file(OpenFileDialog::new("Open").with_multiple(true), Msg::Opened)
            }
            Msg::Opened(paths) => {
                self.opened = Some(paths);
                Command::None
            }
            Msg::Save => Command::save_file(
                SaveFileDialog::new("Save").with_name("notes.txt"),
                Msg::Saved,
            ),
            Msg::Saved(path) => {
                self.saved = Some(path);
                Command::None
            }
            Msg::Ask => Command::message_box(
                MessageBox::new("Discard?", "Your changes will be lost.").with_cancel(),
                Msg::Answered,
            ),
            Msg::Answered(answer) => {
                self.answered = Some(answer);
                Command::None
            }
        }
    }

    fn view(&self, frame: &mut Frame<'_>) {
        let rows = frame.area.rows_of(&[40.0, 40.0, 40.0, 40.0, 40.0]);
        for (row, id) in rows.iter().zip(["copy", "paste", "open", "save", "ask"]) {
            let msg = match id {
                "copy" => Msg::CopyThenPaste,
                "paste" => Msg::Paste,
                "open" => Msg::Open,
                "save" => Msg::Save,
                _ => Msg::Ask,
            };
            Button::new(id).action(id, msg).render(*row, frame);
        }
    }
}

/// A user who picks the same answers every time, after thinking about it for
/// `delay`.
struct Answers {
    delay: Duration,
}

impl DialogBackend for Answers {
    fn open_file(&self, config: &OpenFileDialog) -> Vec<PathBuf> {
        std::thread::sleep(self.delay);
        assert!(config.multiple, "the dialog's settings did not reach it");
        vec!["a.txt".into(), "b.txt".into()]
    }

    fn save_file(&self, config: &SaveFileDialog) -> Option<PathBuf> {
        std::thread::sleep(self.delay);
        Some(PathBuf::from("out").join(&config.default_name))
    }

    fn message_box(&self, config: &MessageBox) -> MessageBoxResult {
        std::thread::sleep(self.delay);
        if config.show_cancel {
            MessageBoxResult::Cancel
        } else {
            MessageBoxResult::Ok
        }
    }
}

fn click(id: &str) -> AgentRequest {
    AgentRequest::ExecuteAction {
        agent_id: id.into(),
        action: "click".into(),
        params: serde_json::Value::Null,
    }
}

fn driver() -> HeadlessDriver<App> {
    HeadlessDriver::new(App::default(), 400.0, 300.0)
}

// ── The headless driver ─────────────────────────────────────────────────────

#[test]
fn a_paste_after_a_copy_in_the_same_update_sees_the_copy() {
    let clipboard = Arc::new(MemoryClipboard::new());
    let mut d = driver().with_clipboard(Arc::clone(&clipboard));
    assert!(d.process_request(&click("copy")).success);
    // The copy happened before `update` returned; the paste is a task.
    assert_eq!(clipboard.read_text().as_deref(), Some("from the app"));
    assert!(d.wait_for_tasks(Duration::from_secs(5)));
    assert_eq!(d.model().pasted, vec![Some("from the app".to_string())]);
}

#[test]
fn the_driver_has_a_clipboard_of_its_own() {
    // Two drivers, two clipboards: what one copies the other cannot paste,
    // so neither is the machine's.
    let mut first = driver();
    first.process_request(&click("copy"));
    assert!(first.wait_for_tasks(Duration::from_secs(5)));

    let mut second = driver();
    second.process_request(&click("paste"));
    assert!(second.wait_for_tasks(Duration::from_secs(5)));
    assert_eq!(second.model().pasted, vec![None]);
}

#[test]
fn with_nobody_to_answer_a_dialog_it_is_cancelled() {
    let mut d = driver();
    for id in ["open", "save", "ask"] {
        d.process_request(&click(id));
    }
    assert!(d.wait_for_tasks(Duration::from_secs(5)));
    assert_eq!(d.model().opened, Some(vec![]));
    assert_eq!(d.model().saved, Some(None));
    // `NullDialogBackend` has always answered a message box with OK.
    assert_eq!(d.model().answered, Some(MessageBoxResult::Ok));
}

#[test]
fn a_dialog_backend_answers_each_dialog_with_its_settings() {
    let mut d = driver().with_dialogs(Answers {
        delay: Duration::ZERO,
    });
    for id in ["open", "save", "ask"] {
        d.process_request(&click(id));
    }
    assert!(d.wait_for_tasks(Duration::from_secs(5)));
    assert_eq!(
        d.model().opened,
        Some(vec![PathBuf::from("a.txt"), PathBuf::from("b.txt")])
    );
    assert_eq!(
        d.model().saved,
        Some(Some(PathBuf::from("out").join("notes.txt")))
    );
    assert_eq!(d.model().answered, Some(MessageBoxResult::Cancel));
}

// ── The default backend's frame ─────────────────────────────────────────────

fn input() -> egui::RawInput {
    egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(400.0, 300.0),
        )),
        ..Default::default()
    }
}

#[test]
fn the_window_keeps_drawing_while_a_dialog_is_open() {
    const THINKING: Duration = Duration::from_millis(300);
    let clipboard = Arc::new(MemoryClipboard::new());
    let program = Program::new(App::default())
        .with_options(ProgramOptions {
            tick_rate: None,
            width: 400.0,
            height: 300.0,
            ..ProgramOptions::default()
        })
        .with_clipboard(Arc::clone(&clipboard))
        .with_dialogs(Answers { delay: THINKING });
    let ctx = egui::Context::default();
    let mut shell = MobileShell::new(program, &ctx);
    let mut clock = Duration::ZERO;
    shell.run(&ctx, input(), clock);

    let press = |shell: &mut MobileShell<App>, y: f32, clock: &mut Duration| {
        let at = Position::new(100.0, y);
        shell.touch(1, dewey::mobile::TouchPhase::Start, at, *clock);
        *clock += Duration::from_millis(16);
        shell.touch(1, dewey::mobile::TouchPhase::End, at, *clock);
        let started = Instant::now();
        shell.run(&ctx, input(), *clock);
        started.elapsed()
    };

    // Copy, through the window's own host rather than the driver's.
    press(&mut shell, 20.0, &mut clock);
    assert_eq!(clipboard.read_text().as_deref(), Some("from the app"));

    // Open: the frame that asks does not wait for the user to answer.
    let took = press(&mut shell, 100.0, &mut clock);
    assert!(
        took < THINKING / 2,
        "the frame that opened the dialog took {took:?}: it waited for the answer"
    );
    assert_eq!(shell.model().opened, None);

    let deadline = Instant::now() + Duration::from_secs(5);
    while shell.model().opened.is_none() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
        clock += Duration::from_millis(16);
        shell.run(&ctx, input(), clock);
    }
    assert_eq!(
        shell.model().opened,
        Some(vec![PathBuf::from("a.txt"), PathBuf::from("b.txt")])
    );
    assert_eq!(shell.model().pasted, vec![Some("from the app".to_string())]);
}

// ── Notifications ───────────────────────────────────────────────────────────

mod notifications {
    use super::{Duration, Instant, egui, input};
    use dewey::agent::driver::HeadlessDriver;
    use dewey::backend::mobile::MobileShell;
    use dewey::notification::{
        LockScreen, Notification, NotificationBackend, NotificationLog, NotificationTaps,
    };
    use dewey::prelude::*;
    use std::sync::Arc;

    struct Reminder;

    impl Model for Reminder {
        type Msg = ();
        fn update(&mut self, _: ()) -> Command<()> {
            Command::notify(Notification::new("Reminder").body("Water the plants"))
        }
        fn view(&self, frame: &mut Frame<'_>) {
            Button::new("Remind")
                .action("remind", ())
                .render(frame.area, frame);
        }
    }

    fn sent_within(log: &NotificationLog, deadline: Duration) -> Vec<Notification> {
        let until = Instant::now() + deadline;
        while log.sent().is_empty() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(5));
        }
        log.sent()
    }

    #[test]
    fn the_driver_keeps_what_was_sent_and_shows_nothing() {
        let log = Arc::new(NotificationLog::new());
        let mut d =
            HeadlessDriver::new(Reminder, 200.0, 100.0).with_notifications(Arc::clone(&log));
        d.process_request(&dewey::agent::protocol::AgentRequest::ExecuteAction {
            agent_id: "remind".into(),
            action: "click".into(),
            params: serde_json::Value::Null,
        });
        assert!(d.wait_for_tasks(Duration::from_secs(5)));
        assert_eq!(
            log.sent(),
            vec![Notification::new("Reminder").body("Water the plants")]
        );
    }

    #[test]
    fn the_window_s_host_sends_it_too() {
        let log = Arc::new(NotificationLog::new());
        let program = Program::new(Reminder)
            .with_options(ProgramOptions {
                tick_rate: None,
                width: 400.0,
                height: 300.0,
                ..ProgramOptions::default()
            })
            .with_notifications(Arc::clone(&log));
        let ctx = egui::Context::default();
        let mut shell = MobileShell::new(program, &ctx);
        let mut clock = Duration::ZERO;
        shell.run(&ctx, input(), clock);
        let at = Position::new(50.0, 50.0);
        shell.touch(1, dewey::mobile::TouchPhase::Start, at, clock);
        clock += Duration::from_millis(16);
        shell.touch(1, dewey::mobile::TouchPhase::End, at, clock);
        shell.run(&ctx, input(), clock);
        assert_eq!(
            sent_within(&log, Duration::from_secs(5)),
            vec![Notification::new("Reminder").body("Water the plants")]
        );
    }

    /// IronChat's case: one notification per conversation, replaced as
    /// messages arrive, opened by a tap, cancelled once read.
    #[derive(Default)]
    struct Chats {
        open: Option<String>,
    }

    #[derive(Debug)]
    enum ChatMsg {
        Incoming { chat: String, count: u32 },
        Open(String),
    }

    impl Model for Chats {
        type Msg = ChatMsg;
        fn update(&mut self, msg: ChatMsg) -> Command<ChatMsg> {
            match msg {
                ChatMsg::Incoming { chat, count } => Command::notify(
                    Notification::new(format!("{count} new messages"))
                        .tag(chat)
                        .lock_screen(LockScreen::Redacted("New message".into())),
                ),
                ChatMsg::Open(chat) => {
                    self.open = Some(chat.clone());
                    Command::cancel_notification(chat)
                }
            }
        }
        fn view(&self, _: &mut Frame<'_>) {}
    }

    fn incoming(chat: &str, count: u32) -> ChatMsg {
        ChatMsg::Incoming {
            chat: chat.into(),
            count,
        }
    }

    #[test]
    fn a_tag_replaces_a_tap_opens_and_reading_cancels() {
        let log = Arc::new(NotificationLog::new());
        let mut d = HeadlessDriver::new(Chats::default(), 200.0, 100.0)
            .with_notifications(Arc::clone(&log))
            .on_notification_tap(ChatMsg::Open);
        for msg in [incoming("a", 1), incoming("a", 2), incoming("b", 1)] {
            d.sender().send(msg);
            // One at a time: each notification is shown on a task thread,
            // and a replacement has to arrive after what it replaces.
            assert!(d.wait_for_tasks(Duration::from_secs(5)));
        }
        let showing: Vec<_> = log.showing().into_iter().map(|n| n.title).collect();
        assert_eq!(showing, ["2 new messages", "1 new messages"]);
        assert_eq!(
            log.sent()[0].lock_screen,
            LockScreen::Redacted("New message".into())
        );

        assert!(d.tap_notification("a"));
        assert_eq!(d.model().open.as_deref(), Some("a"));
        assert!(d.wait_for_tasks(Duration::from_secs(5)));
        assert_eq!(log.cancelled(), ["a"]);
        assert_eq!(
            log.showing().into_iter().map(|n| n.tag).collect::<Vec<_>>(),
            [Some("b".to_string())]
        );
    }

    #[test]
    fn a_tap_with_no_handler_delivers_nothing() {
        let mut d = HeadlessDriver::new(Chats::default(), 200.0, 100.0);
        assert!(!d.tap_notification("a"));
        assert_eq!(d.model().open, None);
    }

    /// A backend that reports a tap on everything it shows, at once, from
    /// the task thread — as a platform callback would, from its own.
    struct TappedAtOnce;

    impl NotificationBackend for TappedAtOnce {
        fn notify(&self, n: &Notification, taps: &NotificationTaps) -> bool {
            if let Some(tag) = &n.tag {
                taps.tapped(tag.clone());
            }
            true
        }
    }

    #[test]
    fn a_deep_link_reaches_update_only_with_a_scheme_the_application_lists() {
        let mut d = HeadlessDriver::new(Chats::default(), 200.0, 100.0)
            .on_deep_link(["chat"], |url: String| {
                ChatMsg::Open(url.trim_start_matches("chat:").to_string())
            });
        assert!(d.open_deep_link("chat:c7f3a1"));
        assert_eq!(d.model().open.as_deref(), Some("c7f3a1"));
        assert!(!d.open_deep_link("https://example.com/chat:other"));
        assert_eq!(d.model().open.as_deref(), Some("c7f3a1"));

        let mut without = HeadlessDriver::new(Chats::default(), 200.0, 100.0);
        assert!(!without.open_deep_link("chat:c7f3a1"));
        assert_eq!(without.model().open, None);
    }

    #[test]
    fn a_tap_a_backend_reports_reaches_the_window_s_update() {
        let program = Program::new(Chats::default())
            .with_options(ProgramOptions {
                tick_rate: None,
                width: 400.0,
                height: 300.0,
                ..ProgramOptions::default()
            })
            .with_notifications(TappedAtOnce)
            .on_notification_tap(ChatMsg::Open);
        program.sender().send(incoming("c7f3a1", 1));
        let ctx = egui::Context::default();
        let mut shell = MobileShell::new(program, &ctx);
        let mut clock = Duration::ZERO;
        let until = Instant::now() + Duration::from_secs(5);
        while shell.model().open.is_none() && Instant::now() < until {
            shell.run(&ctx, input(), clock);
            clock += Duration::from_millis(16);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(shell.model().open.as_deref(), Some("c7f3a1"));
    }
}

mod permissions {
    use super::*;
    use dewey::permission::{PermissionAnswer, ScriptedPermissions};

    #[derive(Default)]
    struct Camera {
        answers: Vec<PermissionAnswer>,
    }

    #[derive(Debug)]
    enum Msg {
        Ask(&'static str),
        Answered(PermissionAnswer),
    }

    impl Model for Camera {
        type Msg = Msg;
        fn update(&mut self, msg: Msg) -> Command<Msg> {
            match msg {
                Msg::Ask(permission) => Command::request_permission(permission, Msg::Answered),
                Msg::Answered(answer) => {
                    self.answers.push(answer);
                    Command::None
                }
            }
        }
        fn view(&self, _: &mut Frame<'_>) {}
    }

    fn ask(d: &mut HeadlessDriver<Camera>, permission: &'static str) {
        d.sender().send(Msg::Ask(permission));
        assert!(d.wait_for_tasks(Duration::from_secs(5)));
    }

    #[test]
    fn the_answer_a_test_scripts_is_the_answer_update_gets() {
        let user = Arc::new(ScriptedPermissions::new().answer("CAMERA", PermissionAnswer::Denied));
        let mut d = HeadlessDriver::new(Camera::default(), 200.0, 100.0)
            .with_permissions(Arc::clone(&user));
        ask(&mut d, "CAMERA");
        // The user changes their mind in Settings.
        user.set("android.permission.CAMERA", PermissionAnswer::Granted);
        ask(&mut d, "android.permission.CAMERA");
        assert_eq!(
            d.model().answers,
            [PermissionAnswer::Denied, PermissionAnswer::Granted]
        );
        assert_eq!(user.asked(), ["CAMERA", "CAMERA"]);
    }

    #[test]
    fn the_driver_grants_what_it_was_not_told_about() {
        let mut d = HeadlessDriver::new(Camera::default(), 200.0, 100.0);
        ask(&mut d, "RECORD_AUDIO");
        assert_eq!(d.model().answers, [PermissionAnswer::Granted]);
    }

    /// The desktop's window host has no runtime permissions to ask for.
    #[test]
    fn a_desktop_window_has_nothing_to_ask() {
        let program = Program::new(Camera::default()).with_options(ProgramOptions {
            tick_rate: None,
            width: 400.0,
            height: 300.0,
            ..ProgramOptions::default()
        });
        program.sender().send(Msg::Ask("CAMERA"));
        let ctx = egui::Context::default();
        let mut shell = MobileShell::new(program, &ctx);
        let mut clock = Duration::ZERO;
        let until = Instant::now() + Duration::from_secs(5);
        while shell.model().answers.is_empty() && Instant::now() < until {
            shell.run(&ctx, input(), clock);
            clock += Duration::from_millis(16);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(shell.model().answers, [PermissionAnswer::Granted]);
    }
}
