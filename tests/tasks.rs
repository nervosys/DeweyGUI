//! Work off the UI thread, as each host runs it.
//!
//! `src/runtime/tasks.rs` tests the inbox on its own. These test what an
//! application sees: a task started from a button, its result arriving later
//! without the frame waiting for it, an agent polling and being told the
//! screen changed, a worker posting from outside, and the end of the
//! application telling that worker to stop.
//!
//! Two hosts, both headless: `HeadlessDriver`, which every agent transport
//! uses, and the default backend's own frame, run through `MobileShell` with
//! an `egui::Context` and no window.

use dewey::agent::driver::HeadlessDriver;
use dewey::agent::protocol::AgentRequest;
use dewey::backend::mobile::{MobileShell, egui};
use dewey::prelude::*;
use std::time::{Duration, Instant};

#[derive(Default)]
struct App {
    status: String,
    lines: Vec<String>,
    from_outside: Vec<String>,
}

#[derive(Debug)]
enum Msg {
    Fetch,
    Fetched(String),
    Read,
    Line(String),
    Outside(String),
}

/// How long the pretend download takes. Long enough that a frame which waited
/// for it is unmistakable, short enough to keep the suite quick.
const SLOW: Duration = Duration::from_millis(300);

impl Model for App {
    type Msg = Msg;

    fn update(&mut self, msg: Msg) -> Command<Msg> {
        match msg {
            Msg::Fetch => {
                self.status = "loading".into();
                Command::task(|| {
                    std::thread::sleep(SLOW);
                    Msg::Fetched("done".into())
                })
            }
            Msg::Fetched(s) => {
                self.status = s;
                Command::None
            }
            Msg::Read => Command::stream(|tx| {
                for i in 0..20 {
                    std::thread::sleep(Duration::from_millis(2));
                    if !tx.send(Msg::Line(format!("line {i}"))) {
                        return;
                    }
                }
            }),
            Msg::Line(l) => {
                self.lines.push(l);
                Command::None
            }
            Msg::Outside(s) => {
                self.from_outside.push(s);
                Command::None
            }
        }
    }

    fn view(&self, frame: &mut Frame<'_>) {
        let rows = frame.area.rows_of(&[40.0, 40.0, 40.0]);
        Button::new("Fetch")
            .action("fetch", Msg::Fetch)
            .render(rows[0], frame);
        Button::new("Read")
            .action("read", Msg::Read)
            .render(rows[1], frame);
        Label::new(self.status.clone())
            .agent_id("status")
            .render(rows[2], frame);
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
fn a_task_does_not_hold_up_the_request_that_started_it() {
    let mut d = driver();
    let started = Instant::now();
    assert!(d.process_request(&click("fetch")).success);
    let took = started.elapsed();
    assert!(
        took < SLOW / 2,
        "clicking took {took:?}: the task ran inside the request, on the caller's thread"
    );
    assert_eq!(d.model().status, "loading");
    assert_eq!(d.running_tasks(), 1);

    assert!(d.wait_for_tasks(Duration::from_secs(5)));
    assert_eq!(d.model().status, "done");
}

#[test]
fn an_agent_polling_with_since_is_told_a_result_arrived() {
    // `get_tree` with `since` answers "unchanged" without rendering. A task's
    // result is an update no request made, so the shortcut must not hide it.
    let mut d = driver();
    let tree = d.process_request(&AgentRequest::GetTree {
        since: None,
        viewport: None,
    });
    let seen = tree.data.unwrap()["version"].as_u64().unwrap();
    d.process_request(&click("fetch"));
    let after_click = d
        .process_request(&AgentRequest::GetTree {
            since: None,
            viewport: None,
        })
        .data
        .unwrap()["version"]
        .as_u64()
        .unwrap();
    assert_ne!(seen, after_click);

    // Let the download finish without delivering it, then poll.
    let deadline = Instant::now() + Duration::from_secs(5);
    while d.running_tasks() > 0 && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    let polled = d
        .process_request(&AgentRequest::GetTree {
            since: Some(after_click),
            viewport: None,
        })
        .data
        .unwrap();
    assert!(
        polled.get("unchanged").is_none(),
        "the agent was told nothing changed after the result arrived: {polled}"
    );
    assert_eq!(d.model().status, "done");
}

#[test]
fn a_stream_arrives_whole_and_in_order() {
    let mut d = driver();
    d.process_request(&click("read"));
    assert!(d.wait_for_tasks(Duration::from_secs(5)));
    let expected: Vec<String> = (0..20).map(|i| format!("line {i}")).collect();
    assert_eq!(d.model().lines, expected);
}

#[test]
fn a_worker_s_messages_reach_the_model_and_learn_when_it_has_gone() {
    let mut d = driver();
    let tx = d.sender();
    let worker = std::thread::spawn(move || {
        assert!(tx.send(Msg::Outside("hello".into())));
        tx
    });
    let tx = worker.join().unwrap();
    // The next request delivers it.
    d.process_request(&AgentRequest::Ping);
    assert_eq!(d.model().from_outside, vec!["hello".to_string()]);

    drop(d);
    assert!(tx.is_closed());
    assert!(
        !tx.send(Msg::Outside("anyone?".into())),
        "a send after the application ended was accepted"
    );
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
fn the_window_keeps_drawing_while_a_task_runs_and_shows_the_result_later() {
    let ctx = egui::Context::default();
    let program = Program::new(App::default()).with_options(ProgramOptions {
        tick_rate: None,
        width: 400.0,
        height: 300.0,
        ..ProgramOptions::default()
    });
    // Taken before the window exists, as a long-lived worker would.
    let outside = program.sender();
    let mut shell = MobileShell::new(program, &ctx);
    let mut clock = Duration::ZERO;
    shell.run(&ctx, input(), clock);

    // Press Fetch: a finger down and up on it, then a frame.
    let at = Position::new(100.0, 20.0);
    shell.touch(1, dewey::mobile::TouchPhase::Start, at, clock);
    clock += Duration::from_millis(16);
    shell.touch(1, dewey::mobile::TouchPhase::End, at, clock);
    let started = Instant::now();
    shell.run(&ctx, input(), clock);
    let frame_took = started.elapsed();
    assert_eq!(
        shell.model().status,
        "loading",
        "the button was not pressed"
    );
    assert!(
        frame_took < SLOW / 2,
        "the frame that started the task took {frame_took:?}: it waited for the task"
    );

    // Frames go on while it runs; the result shows up on one of them.
    let deadline = Instant::now() + Duration::from_secs(5);
    while shell.model().status != "done" && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
        clock += Duration::from_millis(16);
        shell.run(&ctx, input(), clock);
    }
    assert_eq!(shell.model().status, "done");

    // A message from outside arrives on the next frame, and asks for one.
    assert!(outside.send(Msg::Outside("pushed".into())));
    let out = shell.run(&ctx, input(), clock);
    assert_eq!(shell.model().from_outside, vec!["pushed".to_string()]);
    drop(out);

    // Settle until a frame asks for nothing more, so the check below is about
    // the post and not about a frame that wanted another anyway.
    for _ in 0..10 {
        if !ctx.has_requested_repaint() {
            break;
        }
        clock += Duration::from_millis(16);
        drop(shell.run(&ctx, input(), clock));
    }
    assert!(
        !ctx.has_requested_repaint(),
        "the window never went idle, so the next assertion would prove nothing"
    );
    assert!(outside.send(Msg::Outside("idle".into())));
    assert!(
        ctx.has_requested_repaint(),
        "a message posted to an idle window did not ask for a frame, so it would \
         wait for the mouse to move"
    );
}
