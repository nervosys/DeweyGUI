//! The mobile host's logic, with no window: touch, Back, the lifecycle, the
//! safe area and the on-screen keyboard, wrapped around the same frame loop
//! the desktop runs.
//!
//! [`MobileShell`] owns a Dewey application and is driven by whoever owns the
//! platform. On a phone that is the `mobile` feature's winit host, which turns
//! Android's and iOS's events into calls on this; in a test it is a plain
//! `egui::Context` with nothing attached, which is how all of this is checked
//! in CI without a device. An application with an event loop of its own can
//! drive one too.
//!
//! Nothing here reimplements the desktop. A tap becomes the same click a
//! mouse makes, routed through the same `Handlers::apply_primary_at`; a finger
//! dragged over a list becomes the same wheel turn, routed through the same
//! `Handlers::apply_scroll_under`; and every frame is `DeweyApp::frame`, the
//! function eframe calls on the desktop. What this adds is only what a phone
//! has and a desktop does not.
//!
//! ```
//! use dewey::backend::mobile::MobileShell;
//! use dewey::mobile::TouchPhase;
//! use dewey::prelude::*;
//! use std::time::Duration;
//!
//! struct App { taps: u32 }
//! #[derive(Debug)]
//! enum Msg { Tap }
//! impl Model for App {
//!     type Msg = Msg;
//!     fn update(&mut self, _: Msg) -> Command<Msg> { self.taps += 1; Command::None }
//!     fn view(&self, frame: &mut Frame<'_>) {
//!         let row = frame.area.rows_of(&[48.0])[0];
//!         Button::new("Tap").action("tap", Msg::Tap).render(row, frame);
//!     }
//! }
//!
//! let ctx = egui::Context::default();
//! let input = || egui::RawInput {
//!     screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(360.0, 640.0))),
//!     ..Default::default()
//! };
//! let mut shell = MobileShell::new(Program::new(App { taps: 0 }), &ctx);
//! let at = |ms| Duration::from_millis(ms);
//! shell.run(&ctx, input(), at(0)); // lay out once, so there is a button to hit
//!
//! shell.touch(1, TouchPhase::Start, Position::new(20.0, 20.0), at(10));
//! shell.touch(1, TouchPhase::End, Position::new(20.0, 20.0), at(60));
//! shell.run(&ctx, input(), at(70));
//! assert_eq!(shell.model().taps, 1);
//! ```

/// The egui this shell draws with, so a host names the same version.
pub use egui;

use crate::core::Position;
use crate::mobile::{Insets, MobileEvent, TouchConfig, TouchInterpreter, TouchPhase, TouchTarget};
use crate::runtime::{DeweyApp, Model, Program};
use std::time::Duration;

/// A Dewey application as a phone runs it, minus the phone.
pub struct MobileShell<M: Model> {
    app: DeweyApp<M>,
    touch: TouchInterpreter,
    suspended: bool,
}

impl<M: Model + 'static> MobileShell<M> {
    /// Wrap `program` for a host that draws into `ctx`.
    ///
    /// An agent transport chosen with [`Program::with_agent_tcp`] starts
    /// listening here, and wakes the host through `ctx`'s repaint callback.
    pub fn new(program: Program<M>, ctx: &egui::Context) -> Self {
        Self::with_touch(program, ctx, TouchConfig::default())
    }

    /// As [`new`](Self::new), with touch thresholds of your own.
    pub fn with_touch(program: Program<M>, ctx: &egui::Context, touch: TouchConfig) -> Self {
        let Program {
            model,
            options,
            plugins,
            agent,
            agent_auth,
            inbox,
        } = program;
        let mut app = DeweyApp::new(model, options, plugins, &agent, agent_auth, inbox, ctx);
        app.soft_keyboard = true;
        Self {
            app,
            touch: TouchInterpreter::new(touch),
            suspended: false,
        }
    }

    /// Read one finger. `at` is in logical points, `now` is any monotonic
    /// clock the host keeps, as long as it is the same one it passes to
    /// [`run`](Self::run).
    ///
    /// What the touch means is delivered on the next frame.
    pub fn touch(&mut self, id: u64, phase: TouchPhase, at: Position, now: Duration) {
        let hits = &self.app.hit_map;
        let handlers = &self.app.handlers;
        // Asked of the last frame, which is the one the finger was aimed at.
        let target = |p: Position| match hits.hit_test(p) {
            Some(id) if handlers.is_draggable(id) => TouchTarget::Draggable,
            _ => TouchTarget::Other,
        };
        let events = self.touch.touch(id, phase, at, now, target);
        self.app.injected.extend(events);
    }

    /// The system Back button or gesture. Returns whether the application
    /// consumed it; if it did not, it has stopped (see
    /// [`MobileEvent::Back`]).
    pub fn back(&mut self) -> bool {
        self.app.deliver_mobile(MobileEvent::Back)
    }

    /// The application left the foreground.
    pub fn suspended(&mut self) {
        if !self.suspended {
            self.suspended = true;
            self.app.deliver_mobile(MobileEvent::Suspended);
        }
    }

    /// The application came back. Ignored unless it had been suspended, so a
    /// host may call it for the first start without the model hearing of a
    /// return from somewhere it never went.
    pub fn resumed(&mut self) {
        if self.suspended {
            self.suspended = false;
            self.app.deliver_mobile(MobileEvent::Resumed);
        }
    }

    /// The system is short of memory.
    pub fn low_memory(&mut self) {
        self.app.deliver_mobile(MobileEvent::LowMemory);
    }

    /// Where the system bars and cut-outs are. The next frame lays the
    /// application out inside them; the model hears of it only when they
    /// change.
    pub fn set_insets(&mut self, insets: Insets) {
        if self.app.insets() != insets {
            self.app.set_insets(insets);
            self.app.deliver_mobile(MobileEvent::InsetsChanged(insets));
        }
    }

    /// The insets the application is laid out inside.
    #[must_use]
    pub fn insets(&self) -> Insets {
        self.app.insets()
    }

    /// Whether the application is suspended.
    #[must_use]
    pub fn is_suspended(&self) -> bool {
        self.suspended
    }

    /// Whether the application is still running. A host ends when this goes
    /// false — after an unhandled Back, a `Command::Quit`, or an agent's
    /// `quit`.
    #[must_use]
    pub fn is_running(&self) -> bool {
        self.app.is_running()
    }

    /// The application.
    #[must_use]
    pub fn model(&self) -> &M {
        self.app.model()
    }

    /// Where the focused widget is, when it takes text and so wants the
    /// on-screen keyboard. `None` when the keyboard should be down.
    #[must_use]
    pub fn keyboard_target(&self) -> Option<crate::core::Rect> {
        self.app.text_focus()
    }

    /// When the host must run a frame even if nothing else happens: the
    /// moment a finger held still becomes a long press.
    #[must_use]
    pub fn next_deadline(&self) -> Option<Duration> {
        self.touch.next_deadline()
    }

    /// One frame, drawn into `ctx`. Call this inside `egui::Context::run`, or
    /// use [`run`](Self::run), which does.
    pub fn frame(&mut self, ctx: &egui::Context, now: Duration) {
        let due = self.touch.poll(now);
        self.app.injected.extend(due);
        self.app.frame(ctx);
    }

    /// Run one frame of `ctx` with `input`, and return what egui produced for
    /// the host to paint and act on.
    pub fn run(
        &mut self,
        ctx: &egui::Context,
        input: egui::RawInput,
        now: Duration,
    ) -> egui::FullOutput {
        ctx.run(input, |ctx| self.frame(ctx, now))
    }
}
