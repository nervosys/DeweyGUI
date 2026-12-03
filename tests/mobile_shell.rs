//! The mobile host, driven with no phone and no window.
//!
//! `MobileShell` is everything the mobile host decides, wrapped around the
//! same `DeweyApp::frame` eframe runs on the desktop. An `egui::Context` with
//! nothing attached runs a real frame — real input conversion, real hit-map,
//! real handlers, real painting into egui's shape list — so each test here is
//! the whole path a finger takes on a device, minus winit and the GPU.
//!
//! Until this file, no windowed frame loop in this crate had ever been run by
//! a test: `backend_parity.rs` reads source text because "neither backend can
//! be started headlessly". This one can, because the part that owns the world
//! was split from the part that decides.

use dewey::backend::mobile::{MobileShell, egui};
use dewey::event::MouseEventKind;
use dewey::mobile::{Insets, MobileEvent, TouchPhase};
use dewey::prelude::*;
use dewey::widget::input::TextInputState;
use dewey::widget::scroll::ScrollState;
use std::cell::RefCell;
use std::time::Duration;

const W: f32 = 360.0;
const H: f32 = 640.0;

#[derive(Default)]
struct App {
    taps: Vec<&'static str>,
    secondary: u32,
    scroll: RefCell<ScrollState>,
    open: bool,
    lifecycle: Vec<MobileEvent>,
    typed: String,
    area: RefCell<Rect>,
}

#[derive(Debug)]
enum Msg {
    Tap(&'static str),
    Close,
    Mobile(MobileEvent),
    Type(String),
    Secondary,
}

impl Model for App {
    type Msg = Msg;

    fn update(&mut self, msg: Msg) -> Command<Msg> {
        match msg {
            Msg::Tap("open") => {
                self.taps.push("open");
                self.open = true;
            }
            Msg::Tap(what) => self.taps.push(what),
            Msg::Close => self.open = false,
            Msg::Mobile(e) => self.lifecycle.push(e),
            Msg::Type(t) => self.typed.push_str(&t),
            Msg::Secondary => self.secondary += 1,
        }
        Command::None
    }

    fn handle_event(&self, event: Event) -> Option<Msg> {
        match event {
            Event::TextInput(t) => Some(Msg::Type(t)),
            Event::Mouse(m) if m.kind == MouseEventKind::Click(MouseButton::Right) => {
                Some(Msg::Secondary)
            }
            _ => None,
        }
    }

    fn handle_mobile(&self, event: MobileEvent) -> Option<Msg> {
        match event {
            MobileEvent::Back => self.open.then_some(Msg::Close),
            other => Some(Msg::Mobile(other)),
        }
    }

    /// A text field and a button on top; below them a scroll region whose
    /// rows are buttons, which is what makes scrolling hard: a finger on the
    /// list is always on a row.
    fn view(&self, frame: &mut Frame<'_>) {
        *self.area.borrow_mut() = frame.area;
        let rows = frame.area.rows_of(&[48.0, 48.0]);
        let mut state = TextInputState::new();
        TextInput::new()
            .on_input("field", |app: &mut App, t: &str| app.typed = t.into())
            .render(rows[0], frame, &mut state);
        Button::new("Open")
            .action("open", Msg::Tap("open"))
            .render(rows[1], frame);

        let list = Rect::new(
            frame.area.x,
            rows[1].bottom(),
            frame.area.width,
            frame.area.bottom() - rows[1].bottom(),
        );
        ScrollArea::vertical()
            .on_scroll("list", |app: &mut App, _x, y| {
                if let Some(y) = y {
                    app.scroll.borrow_mut().offset_y = y;
                }
            })
            .render(list, frame, &mut self.scroll.borrow_mut());
        let offset = self.scroll.borrow().offset_y;
        for (i, id) in ["row_0", "row_1", "row_2", "row_3"].into_iter().enumerate() {
            let row = Rect::new(list.x, list.y + i as f32 * 60.0 - offset, list.width, 56.0);
            if let Some(visible) = row.intersection(&list) {
                Button::new(id)
                    .action(id, Msg::Tap(id))
                    .render(visible, frame);
            }
        }
    }
}

fn input() -> egui::RawInput {
    egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(W, H),
        )),
        ..Default::default()
    }
}

fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

struct Phone {
    ctx: egui::Context,
    shell: MobileShell<App>,
    clock: u64,
}

impl Phone {
    fn new() -> Self {
        let ctx = egui::Context::default();
        let program = Program::new(App::default()).with_options(ProgramOptions {
            tick_rate: None,
            width: W,
            height: H,
            ..ProgramOptions::default()
        });
        let mut shell = MobileShell::new(program, &ctx);
        // One frame first, as on a device: nothing can be touched before
        // something has been drawn to touch.
        shell.run(&ctx, input(), ms(0));
        Self {
            ctx,
            shell,
            clock: 0,
        }
    }

    fn frame(&mut self) -> egui::FullOutput {
        self.clock += 16;
        self.shell.run(&self.ctx, input(), ms(self.clock))
    }

    fn touch(&mut self, phase: TouchPhase, x: f32, y: f32) {
        self.clock += 16;
        self.shell
            .touch(1, phase, Position::new(x, y), ms(self.clock));
    }

    fn tap(&mut self, x: f32, y: f32) {
        self.touch(TouchPhase::Start, x, y);
        self.touch(TouchPhase::End, x, y);
        self.frame();
    }

    fn model(&self) -> &App {
        self.shell.model()
    }
}

#[test]
fn a_tap_presses_the_button_under_it() {
    let mut phone = Phone::new();
    phone.tap(100.0, 70.0);
    assert_eq!(phone.model().taps, vec!["open"]);
}

#[test]
fn a_button_is_pressed_on_lift_not_on_landing() {
    let mut phone = Phone::new();
    phone.touch(TouchPhase::Start, 100.0, 70.0);
    phone.frame();
    assert!(
        phone.model().taps.is_empty(),
        "a finger landing must not press: it may be the start of a scroll"
    );
    phone.touch(TouchPhase::End, 100.0, 70.0);
    phone.frame();
    assert_eq!(phone.model().taps, vec!["open"]);
}

#[test]
fn dragging_a_list_by_its_rows_scrolls_it_and_presses_no_row() {
    let mut phone = Phone::new();
    // Land on row_1 and push the list up by two of ScrollArea's lines.
    phone.touch(TouchPhase::Start, 100.0, 180.0);
    phone.touch(TouchPhase::Move, 100.0, 156.0);
    phone.touch(TouchPhase::Move, 100.0, 132.0);
    phone.touch(TouchPhase::End, 100.0, 132.0);
    phone.frame();

    let offset = phone.model().scroll.borrow().offset_y;
    assert!(
        (offset - 48.0).abs() < 0.01,
        "the list followed the finger 48 points, and moved {offset}"
    );
    assert!(
        phone.model().taps.is_empty(),
        "the row the scroll started on was pressed: {:?}",
        phone.model().taps
    );
}

#[test]
fn a_held_finger_is_a_secondary_press_and_not_a_tap() {
    let mut phone = Phone::new();
    phone.touch(TouchPhase::Start, 100.0, 70.0);
    assert!(phone.shell.next_deadline().is_some());
    // Frames go by with the finger still.
    for _ in 0..40 {
        phone.frame();
    }
    phone.touch(TouchPhase::End, 100.0, 70.0);
    phone.frame();
    assert_eq!(phone.model().secondary, 1);
    assert!(phone.model().taps.is_empty(), "{:?}", phone.model().taps);
}

#[test]
fn back_is_the_application_s_while_it_wants_it_and_ends_it_after() {
    let mut phone = Phone::new();
    phone.tap(100.0, 70.0);
    assert!(phone.model().open);

    assert!(
        phone.shell.back(),
        "a model returning a message consumes Back"
    );
    phone.frame();
    assert!(!phone.model().open);
    assert!(phone.shell.is_running());

    assert!(
        !phone.shell.back(),
        "nothing to close: Back is not consumed"
    );
    assert!(
        !phone.shell.is_running(),
        "an unconsumed Back ends the application, as it finishes an activity"
    );
}

#[test]
fn the_lifecycle_reaches_the_model_once_per_change() {
    let mut phone = Phone::new();
    // A host calls `resumed` for the first start too; that is not a return.
    phone.shell.resumed();
    phone.shell.suspended();
    phone.shell.suspended();
    phone.shell.resumed();
    phone.shell.low_memory();
    assert_eq!(
        phone.model().lifecycle,
        vec![
            MobileEvent::Suspended,
            MobileEvent::Resumed,
            MobileEvent::LowMemory
        ]
    );
}

#[test]
fn insets_move_the_layout_and_the_agent_s_view_with_it() {
    let mut phone = Phone::new();
    let insets = Insets {
        top: 24.0,
        right: 0.0,
        bottom: 48.0,
        left: 0.0,
    };
    phone.shell.set_insets(insets);
    phone.shell.set_insets(insets);
    phone.frame();

    assert_eq!(
        *phone.model().area.borrow(),
        Rect::new(0.0, 24.0, W, H - 72.0),
        "the view is laid out inside the system bars"
    );
    assert_eq!(
        phone.model().lifecycle,
        vec![MobileEvent::InsetsChanged(insets)],
        "told once, when they changed"
    );

    // The button moved down with everything else, so a tap where it used to
    // be (y 70, now inside the text field at 24..72) does not press it ...
    phone.tap(100.0, 60.0);
    assert!(phone.model().taps.is_empty());
    // ... and a tap where it is now does.
    phone.tap(100.0, 90.0);
    assert_eq!(phone.model().taps, vec!["open"]);
}

#[test]
fn focusing_a_text_field_raises_the_keyboard_and_a_tap_elsewhere_lowers_it() {
    let mut phone = Phone::new();
    let out = phone.frame();
    assert!(out.platform_output.ime.is_none(), "nothing focused yet");

    phone.tap(100.0, 20.0);
    let out = phone.frame();
    let ime = out
        .platform_output
        .ime
        .expect("a focused TextInput must ask egui for the on-screen keyboard");
    assert!(ime.rect.contains(egui::pos2(100.0, 20.0)));
    assert!(phone.shell.keyboard_target().is_some());

    // Tap the empty space at the bottom: nothing there, so focus goes and the
    // keyboard with it.
    phone.tap(100.0, H - 10.0);
    let out = phone.frame();
    assert!(out.platform_output.ime.is_none());
    assert!(phone.shell.keyboard_target().is_none());
}

#[test]
fn text_from_the_on_screen_keyboard_arrives_as_text() {
    // An on-screen keyboard commits text through the IME rather than as key
    // presses; it must reach the model as `Event::TextInput` like any other.
    let mut phone = Phone::new();
    let mut raw = input();
    raw.events
        .push(egui::Event::Ime(egui::ImeEvent::Commit("héllo".into())));
    phone.shell.run(&phone.ctx, raw, ms(500));
    assert_eq!(phone.model().typed, "héllo");
}

#[test]
fn an_agent_can_press_back_and_send_the_application_away() {
    // The same events through the protocol, on the headless driver every
    // agent test uses, so Back handling is testable with no host at all.
    let mut driver = dewey::agent::driver::HeadlessDriver::new(App::default(), W, H);
    let mut ask = |json: &str| {
        let request: dewey::agent::protocol::AgentRequest = serde_json::from_str(json).unwrap();
        driver.process_request(&request)
    };
    ask(r#"{"type":"get_tree"}"#);
    let r = ask(r#"{"type":"inject_event","event":{"kind":"mobile","event":"suspend"}}"#);
    assert!(r.success);
    assert_eq!(r.data.unwrap()["consumed"], true);

    let r = ask(r#"{"type":"inject_event","event":{"kind":"mobile","event":"shake"}}"#);
    assert!(!r.success, "an unknown name is refused, not ignored");

    let r = ask(r#"{"type":"inject_event","event":{"kind":"mobile","event":"back"}}"#);
    let data = r.data.unwrap();
    assert_eq!(data["consumed"], false);
    assert_eq!(data["running"], false);
    assert!(!driver.is_running());
    assert_eq!(driver.model().lifecycle, vec![MobileEvent::Suspended]);
}

#[test]
fn a_slow_drag_with_frames_between_moves_scrolls_the_whole_way() {
    // A phone draws between finger movements; each frame the list is drawn
    // at its new offset and the next movement starts from there.
    let mut phone = Phone::new();
    phone.touch(TouchPhase::Start, 100.0, 300.0);
    let mut y = 300.0;
    for _ in 0..10 {
        y -= 12.0;
        phone.touch(TouchPhase::Move, 100.0, y);
        phone.frame();
    }
    phone.touch(TouchPhase::End, 100.0, y);
    phone.frame();
    let offset = phone.model().scroll.borrow().offset_y;
    assert!(
        (offset - 120.0).abs() < 0.01,
        "the finger travelled 120 points and the list {offset}"
    );
}
