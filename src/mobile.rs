//! What a phone adds to a window: touch, a Back button, a lifecycle and a
//! screen with parts nobody can draw on.
//!
//! Everything here is platform-free and owns nothing, so all of it is tested
//! without a device — the same split as the stdio transport and the MCP loop,
//! which became testable only once the part that owns the world was separated
//! from the part with the logic. The part that owns the world is
//! [`backend::mobile_host`](crate::backend), behind the `mobile` feature, and
//! the part between the two is [`backend::mobile`](crate::backend::mobile),
//! which drives the real frame loop from a headless `egui::Context`.
//!
//! # Why touch is interpreted here and not by egui
//!
//! egui turns the first finger into a mouse: a press where the finger lands, a
//! move wherever it goes, a release where it lifts. Dewey activates a widget on
//! the press, which is right for a mouse and wrong for a finger — a thumb that
//! lands on a button to scroll the list it sits in presses the button. And a
//! finger dragged over a list is a drag to the drag tracker and nothing at all
//! to the list, because only a wheel scrolls one.
//!
//! [`TouchInterpreter`] reads a touch the way a phone does: a tap activates on
//! lift, and only if the finger stayed put; a finger that travels scrolls
//! whatever scrolls beneath where it started, unless it started on something
//! draggable; and a finger held still is a long press, which arrives as the
//! secondary button, the same as a right-click.

use crate::core::{Position, Rect, Size};
use crate::event::{Event, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use std::time::Duration;

/// Something that happened to a mobile application rather than inside it.
///
/// Delivered through [`Model::handle_mobile`](crate::runtime::Model::handle_mobile),
/// not as an [`Event`]: `Event` is matched exhaustively by every application,
/// and a new variant there is a breaking change. This enum is
/// `#[non_exhaustive]` so the next one is not.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub enum MobileEvent {
    /// The system Back button or gesture.
    ///
    /// Return a message to consume it — close a dialog, go up a level. Return
    /// `None` and the default applies: the application ends, which on Android
    /// finishes the activity. See [`default_action`].
    Back,
    /// The application left the foreground. On Android its surface is gone
    /// and nothing is drawn until [`Resumed`](Self::Resumed); save anything
    /// worth keeping now, because the process may be killed without another
    /// word.
    Suspended,
    /// The application returned to the foreground after
    /// [`Suspended`](Self::Suspended). Not sent for the first start.
    Resumed,
    /// The system is short of memory. Drop caches.
    LowMemory,
    /// The parts of the screen covered by system bars, notches or rounded
    /// corners changed — on rotation, typically. The runtime already lays the
    /// application out inside them; this is for an application that wants to
    /// paint a background behind them.
    InsetsChanged(Insets),
}

impl MobileEvent {
    /// Parse the name an agent sends in an `inject_event` of type `mobile`.
    #[must_use]
    pub fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "back" => Self::Back,
            "suspend" | "suspended" => Self::Suspended,
            "resume" | "resumed" => Self::Resumed,
            "low_memory" => Self::LowMemory,
            _ => return None,
        })
    }
}

/// What the runtime does with a [`MobileEvent`] the application did not
/// consume.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DefaultAction {
    /// End the application, as `Command::Quit` would.
    Quit,
}

/// What happens to `event` when [`Model::handle_mobile`] returns `None`.
///
/// One function, called by every host, so the headless driver an agent tests
/// against and the device a person holds cannot disagree about what an
/// unhandled Back does.
///
/// [`Model::handle_mobile`]: crate::runtime::Model::handle_mobile
#[must_use]
pub fn default_action(event: MobileEvent) -> Option<DefaultAction> {
    match event {
        MobileEvent::Back => Some(DefaultAction::Quit),
        _ => None,
    }
}

/// Distances from each edge of the screen that the application should not put
/// anything interactive in, in logical points.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Insets {
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
    pub left: f32,
}

impl Insets {
    /// No insets.
    pub const ZERO: Self = Self {
        top: 0.0,
        right: 0.0,
        bottom: 0.0,
        left: 0.0,
    };

    /// The same inset on every edge.
    #[must_use]
    pub const fn uniform(v: f32) -> Self {
        Self {
            top: v,
            right: v,
            bottom: v,
            left: v,
        }
    }

    /// The insets that leave `content` of a window `window` across.
    ///
    /// Android reports the area an activity may draw in as a rectangle inside
    /// the window rather than as four distances; this is the conversion. Both
    /// in the same units. A content rectangle that pokes outside the window is
    /// clamped, so a malformed report yields zero rather than a negative inset.
    #[must_use]
    pub fn from_content_rect(window: Size, content: Rect) -> Self {
        Self {
            top: content.y.max(0.0),
            left: content.x.max(0.0),
            right: (window.width - (content.x + content.width)).max(0.0),
            bottom: (window.height - (content.y + content.height)).max(0.0),
        }
    }

    /// Scale every edge, to turn physical pixels into logical points.
    #[must_use]
    pub fn scaled(self, factor: f32) -> Self {
        Self {
            top: self.top * factor,
            right: self.right * factor,
            bottom: self.bottom * factor,
            left: self.left * factor,
        }
    }

    /// `area` with the insets taken off. Never negative in size.
    #[must_use]
    pub fn apply(self, area: Rect) -> Rect {
        let x = area.x + self.left;
        let y = area.y + self.top;
        Rect::new(
            x,
            y,
            (area.width - self.left - self.right).max(0.0),
            (area.height - self.top - self.bottom).max(0.0),
        )
    }

    /// Whether every edge is zero.
    #[must_use]
    pub fn is_zero(self) -> bool {
        self == Self::ZERO
    }
}

/// What lies under the point a finger first touched, as far as touch cares.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TouchTarget {
    /// A widget that offers a drag. A finger that travels drags it.
    Draggable,
    /// Anything else. A finger that travels scrolls whatever scrolls here.
    Other,
}

/// The phase of one finger, as the platform reports it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TouchPhase {
    Start,
    Move,
    End,
    /// The system took the touch away — a notification shade pulled down over
    /// it, say. Nothing the finger was doing completes.
    Cancel,
}

/// Thresholds for reading a touch.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TouchConfig {
    /// How far a finger may wander, in points, and still be a tap. Android's
    /// own touch slop is 8dp.
    pub slop: f32,
    /// How long a still finger takes to become a long press. Android's
    /// default is 400ms and iOS's 500ms.
    pub long_press: Duration,
    /// How many points of finger travel make one line of wheel scrolling.
    ///
    /// Widgets read a scroll delta in lines, because that is what a wheel
    /// reports, and a finger reports points. This is `ScrollArea`'s own line
    /// height, so content moves exactly as far as the finger did.
    pub line_height: f32,
}

impl Default for TouchConfig {
    fn default() -> Self {
        Self {
            slop: 8.0,
            long_press: Duration::from_millis(450),
            line_height: crate::widget::scroll::LINE_HEIGHT,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Mode {
    /// Down, and not yet anything else.
    Pending,
    Scrolling,
    Dragging,
    /// Fired as a long press; whatever the finger does next is ignored.
    Spent,
}

#[derive(Debug, Clone, Copy)]
struct Active {
    id: u64,
    target: TouchTarget,
    start: Position,
    last: Position,
    started_at: Duration,
    mode: Mode,
}

/// Turns fingers into the pointer events Dewey's hosts already route.
///
/// Feed it every touch with the time it happened; call [`poll`](Self::poll)
/// while a finger is down so a long press fires without the finger moving.
/// What comes out is ordinary [`Event::Mouse`] events, so a tap reaches a
/// button through the same `Handlers::apply_primary_at` a click does and a
/// scroll reaches a list through the same scroll routing a wheel does. Touch
/// gets no second implementation of either.
///
/// One finger at a time. A second finger while the first is down is ignored:
/// Dewey has no pinch or rotate vocabulary, and pretending a second finger is
/// a second mouse would press things nobody meant to.
#[derive(Debug, Clone, Default)]
pub struct TouchInterpreter {
    config: TouchConfig,
    active: Option<Active>,
}

fn mouse(kind: MouseEventKind, at: Position) -> Event {
    Event::Mouse(MouseEvent {
        kind,
        position: at,
        modifiers: KeyModifiers::empty(),
    })
}

fn distance(a: Position, b: Position) -> f32 {
    let (dx, dy) = (a.x - b.x, a.y - b.y);
    (dx * dx + dy * dy).sqrt()
}

impl TouchInterpreter {
    /// An interpreter with the given thresholds.
    #[must_use]
    pub fn new(config: TouchConfig) -> Self {
        Self {
            config,
            active: None,
        }
    }

    /// Whether a finger is down.
    #[must_use]
    pub fn is_active(&self) -> bool {
        self.active.is_some()
    }

    /// When [`poll`](Self::poll) next has something to do: the moment a still
    /// finger becomes a long press. A host sleeping until then wakes in time.
    #[must_use]
    pub fn next_deadline(&self) -> Option<Duration> {
        match self.active {
            Some(a) if a.mode == Mode::Pending => Some(a.started_at + self.config.long_press),
            _ => None,
        }
    }

    /// Read one touch. `target` is asked about only when a finger lands, and
    /// is what decides whether travel drags or scrolls.
    pub fn touch(
        &mut self,
        id: u64,
        phase: TouchPhase,
        at: Position,
        now: Duration,
        target: impl FnOnce(Position) -> TouchTarget,
    ) -> Vec<Event> {
        // A long press that came due between events fires before this event
        // is read, so lifting a finger after holding it is not read as a tap.
        let mut out = self.poll(now);
        match phase {
            TouchPhase::Start => {
                if self.active.is_some() {
                    return out;
                }
                self.active = Some(Active {
                    id,
                    target: target(at),
                    start: at,
                    last: at,
                    started_at: now,
                    mode: Mode::Pending,
                });
                // Where the pointer is, for hover and for a widget asking.
                out.push(mouse(MouseEventKind::Move, at));
            }
            TouchPhase::Move => {
                let Some(a) = self.active.as_mut().filter(|a| a.id == id) else {
                    return out;
                };
                match a.mode {
                    Mode::Pending if distance(at, a.start) > self.config.slop => {
                        match a.target {
                            TouchTarget::Draggable => {
                                a.mode = Mode::Dragging;
                                out.push(mouse(MouseEventKind::Click(MouseButton::Left), a.start));
                                out.push(mouse(MouseEventKind::Move, at));
                            }
                            TouchTarget::Other => {
                                a.mode = Mode::Scrolling;
                                out.extend(scroll(a.start, a.start, at, self.config.line_height));
                            }
                        }
                        a.last = at;
                    }
                    Mode::Pending | Mode::Spent => {}
                    Mode::Scrolling => {
                        out.extend(scroll(a.start, a.last, at, self.config.line_height));
                        a.last = at;
                    }
                    Mode::Dragging => {
                        out.push(mouse(MouseEventKind::Move, at));
                        a.last = at;
                    }
                }
            }
            TouchPhase::End => {
                let Some(a) = self.active.filter(|a| a.id == id) else {
                    return out;
                };
                self.active = None;
                match a.mode {
                    // A tap lands where the finger first touched: within the
                    // slop the two are the same place to a person, and the
                    // start is what they aimed at.
                    Mode::Pending => {
                        out.push(mouse(MouseEventKind::Click(MouseButton::Left), a.start));
                        out.push(mouse(MouseEventKind::Release(MouseButton::Left), a.start));
                    }
                    Mode::Dragging => {
                        out.push(mouse(MouseEventKind::Release(MouseButton::Left), at));
                    }
                    // Where the finger lifted is the last movement. A phone
                    // that is busy drawing hands over a burst of touch at
                    // once — the landing, one early move, and the lift at the
                    // end — and ignoring the lift's position dropped the rest
                    // of the travel: on the emulator a 267-point swipe moved
                    // the list 22.
                    Mode::Scrolling => {
                        out.extend(scroll(a.start, a.last, at, self.config.line_height));
                    }
                    Mode::Spent => {}
                }
            }
            TouchPhase::Cancel => {
                let Some(a) = self.active.filter(|a| a.id == id) else {
                    return out;
                };
                self.active = None;
                // A drag the system interrupted ends where it began, which the
                // drag tracker reads as a drop on its own source: nothing
                // moves. Scrolling has already happened and stays happened.
                if a.mode == Mode::Dragging {
                    out.push(mouse(MouseEventKind::Release(MouseButton::Left), a.start));
                }
            }
        }
        out
    }

    /// Fire a long press if one has come due.
    pub fn poll(&mut self, now: Duration) -> Vec<Event> {
        let Some(a) = self.active.as_mut() else {
            return Vec::new();
        };
        if a.mode != Mode::Pending || now < a.started_at + self.config.long_press {
            return Vec::new();
        }
        a.mode = Mode::Spent;
        vec![
            mouse(MouseEventKind::Click(MouseButton::Right), a.start),
            mouse(MouseEventKind::Release(MouseButton::Right), a.start),
        ]
    }
}

/// A finger moving from `from` to `to`, as a wheel turn anchored at `anchor`.
///
/// Anchored where the finger landed rather than where it is, so a list keeps
/// scrolling when the finger strays off its edge — which is what a list on a
/// phone does. Finger up is content up, which is a wheel turned down, which is
/// a negative delta.
fn scroll(anchor: Position, from: Position, to: Position, line: f32) -> Option<Event> {
    let (dx, dy) = ((to.x - from.x) / line, (to.y - from.y) / line);
    if dx == 0.0 && dy == 0.0 {
        return None;
    }
    Some(mouse(
        MouseEventKind::Scroll {
            delta_x: dx,
            delta_y: dy,
        },
        anchor,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    fn p(x: f32, y: f32) -> Position {
        Position::new(x, y)
    }

    fn kinds(events: &[Event]) -> Vec<MouseEventKind> {
        events
            .iter()
            .filter_map(|e| match e {
                Event::Mouse(m) => Some(m.kind),
                _ => None,
            })
            .collect()
    }

    fn other(_: Position) -> TouchTarget {
        TouchTarget::Other
    }

    #[test]
    fn a_tap_activates_on_lift_not_on_landing() {
        let mut t = TouchInterpreter::default();
        let down = t.touch(1, TouchPhase::Start, p(10.0, 10.0), ms(0), other);
        assert_eq!(kinds(&down), vec![MouseEventKind::Move]);
        let up = t.touch(1, TouchPhase::End, p(12.0, 11.0), ms(80), other);
        assert_eq!(
            kinds(&up),
            vec![
                MouseEventKind::Click(MouseButton::Left),
                MouseEventKind::Release(MouseButton::Left)
            ]
        );
        // At the point aimed at, not the point lifted from.
        let Event::Mouse(m) = &up[0] else { panic!() };
        assert_eq!(m.position, p(10.0, 10.0));
    }

    #[test]
    fn a_finger_that_travels_scrolls_and_presses_nothing() {
        let mut t = TouchInterpreter::default();
        t.touch(1, TouchPhase::Start, p(100.0, 300.0), ms(0), other);
        let moved = t.touch(1, TouchPhase::Move, p(100.0, 252.0), ms(30), other);
        // 48 points up is two 24-point lines of content moving up: a wheel
        // turned down, anchored where the finger landed.
        let [Event::Mouse(m)] = moved.as_slice() else {
            panic!("{moved:?}")
        };
        assert_eq!(
            m.kind,
            MouseEventKind::Scroll {
                delta_x: 0.0,
                delta_y: -2.0
            }
        );
        assert_eq!(m.position, p(100.0, 300.0));
        let up = t.touch(1, TouchPhase::End, p(100.0, 252.0), ms(60), other);
        assert!(kinds(&up).is_empty(), "a scroll must not end in a click");
    }

    #[test]
    fn the_lift_is_the_last_movement() {
        let mut t = TouchInterpreter::default();
        t.touch(1, TouchPhase::Start, p(0.0, 300.0), ms(0), other);
        t.touch(1, TouchPhase::Move, p(0.0, 276.0), ms(10), other);
        // No moves reported between there and where the finger came off.
        let up = t.touch(1, TouchPhase::End, p(0.0, 36.0), ms(20), other);
        assert_eq!(
            kinds(&up),
            vec![MouseEventKind::Scroll {
                delta_x: 0.0,
                delta_y: -10.0
            }]
        );
    }

    #[test]
    fn scrolling_reports_each_step_not_the_running_total() {
        let mut t = TouchInterpreter::default();
        t.touch(1, TouchPhase::Start, p(0.0, 100.0), ms(0), other);
        t.touch(1, TouchPhase::Move, p(0.0, 76.0), ms(10), other);
        let second = t.touch(1, TouchPhase::Move, p(0.0, 52.0), ms(20), other);
        assert_eq!(
            kinds(&second),
            vec![MouseEventKind::Scroll {
                delta_x: 0.0,
                delta_y: -1.0
            }]
        );
    }

    #[test]
    fn wandering_inside_the_slop_is_still_a_tap() {
        let mut t = TouchInterpreter::default();
        t.touch(1, TouchPhase::Start, p(50.0, 50.0), ms(0), other);
        assert!(kinds(&t.touch(1, TouchPhase::Move, p(55.0, 54.0), ms(20), other)).is_empty());
        let up = t.touch(1, TouchPhase::End, p(55.0, 54.0), ms(40), other);
        assert_eq!(kinds(&up)[0], MouseEventKind::Click(MouseButton::Left));
    }

    #[test]
    fn travel_from_something_draggable_drags_it() {
        let mut t = TouchInterpreter::default();
        let drag = |_: Position| TouchTarget::Draggable;
        t.touch(1, TouchPhase::Start, p(20.0, 20.0), ms(0), drag);
        let moved = t.touch(1, TouchPhase::Move, p(20.0, 60.0), ms(30), drag);
        assert_eq!(
            kinds(&moved),
            vec![
                MouseEventKind::Click(MouseButton::Left),
                MouseEventKind::Move
            ]
        );
        let up = t.touch(1, TouchPhase::End, p(20.0, 90.0), ms(60), drag);
        assert_eq!(kinds(&up), vec![MouseEventKind::Release(MouseButton::Left)]);
        let Event::Mouse(m) = &up[0] else { panic!() };
        assert_eq!(
            m.position,
            p(20.0, 90.0),
            "a drop lands where the finger lifts"
        );
    }

    #[test]
    fn a_still_finger_becomes_a_long_press_once() {
        let mut t = TouchInterpreter::default();
        t.touch(1, TouchPhase::Start, p(5.0, 5.0), ms(0), other);
        assert_eq!(t.next_deadline(), Some(ms(450)));
        assert!(t.poll(ms(449)).is_empty());
        assert_eq!(
            kinds(&t.poll(ms(450))),
            vec![
                MouseEventKind::Click(MouseButton::Right),
                MouseEventKind::Release(MouseButton::Right)
            ]
        );
        assert!(t.poll(ms(900)).is_empty(), "fires once");
        assert_eq!(t.next_deadline(), None);
        // Lifting after a long press is not also a tap.
        assert!(kinds(&t.touch(1, TouchPhase::End, p(5.0, 5.0), ms(950), other)).is_empty());
    }

    #[test]
    fn a_long_press_due_before_the_lift_is_not_read_as_a_tap() {
        // The host polls once a frame. A lift that arrives after the deadline
        // but before the next poll must not be a tap.
        let mut t = TouchInterpreter::default();
        t.touch(1, TouchPhase::Start, p(5.0, 5.0), ms(0), other);
        let up = t.touch(1, TouchPhase::End, p(5.0, 5.0), ms(700), other);
        assert_eq!(
            kinds(&up),
            vec![
                MouseEventKind::Click(MouseButton::Right),
                MouseEventKind::Release(MouseButton::Right)
            ]
        );
    }

    #[test]
    fn a_second_finger_is_ignored() {
        let mut t = TouchInterpreter::default();
        t.touch(1, TouchPhase::Start, p(10.0, 10.0), ms(0), other);
        assert!(
            t.touch(2, TouchPhase::Start, p(90.0, 90.0), ms(5), other)
                .is_empty()
        );
        assert!(
            t.touch(2, TouchPhase::Move, p(90.0, 10.0), ms(10), other)
                .is_empty()
        );
        assert!(
            t.touch(2, TouchPhase::End, p(90.0, 10.0), ms(15), other)
                .is_empty()
        );
        let up = t.touch(1, TouchPhase::End, p(10.0, 10.0), ms(20), other);
        assert_eq!(kinds(&up)[0], MouseEventKind::Click(MouseButton::Left));
    }

    #[test]
    fn a_cancelled_touch_completes_nothing() {
        let mut t = TouchInterpreter::default();
        t.touch(1, TouchPhase::Start, p(10.0, 10.0), ms(0), other);
        assert!(
            t.touch(1, TouchPhase::Cancel, p(10.0, 10.0), ms(20), other)
                .is_empty()
        );
        assert!(!t.is_active());

        // A cancelled drag is released where it began, so nothing moves.
        let drag = |_: Position| TouchTarget::Draggable;
        t.touch(1, TouchPhase::Start, p(10.0, 10.0), ms(0), drag);
        t.touch(1, TouchPhase::Move, p(10.0, 80.0), ms(20), drag);
        let cancelled = t.touch(1, TouchPhase::Cancel, p(10.0, 80.0), ms(30), drag);
        let [Event::Mouse(m)] = cancelled.as_slice() else {
            panic!("{cancelled:?}")
        };
        assert_eq!(m.kind, MouseEventKind::Release(MouseButton::Left));
        assert_eq!(m.position, p(10.0, 10.0));
    }

    #[test]
    fn insets_from_a_content_rect() {
        let window = Size::new(400.0, 800.0);
        let content = Rect::new(0.0, 24.0, 400.0, 728.0);
        assert_eq!(
            Insets::from_content_rect(window, content),
            Insets {
                top: 24.0,
                right: 0.0,
                bottom: 48.0,
                left: 0.0
            }
        );
        // A report wider than the window does not produce a negative inset.
        let wild = Rect::new(-5.0, 0.0, 420.0, 800.0);
        assert_eq!(Insets::from_content_rect(window, wild), Insets::ZERO);
    }

    #[test]
    fn insets_shrink_an_area_and_never_invert_it() {
        let area = Rect::new(0.0, 0.0, 100.0, 200.0);
        let inset = Insets {
            top: 10.0,
            right: 5.0,
            bottom: 20.0,
            left: 5.0,
        };
        assert_eq!(inset.apply(area), Rect::new(5.0, 10.0, 90.0, 170.0));
        assert_eq!(Insets::uniform(500.0).apply(area).width, 0.0);
        assert_eq!(inset.scaled(0.5).top, 5.0);
    }

    #[test]
    fn only_back_has_a_default() {
        assert_eq!(default_action(MobileEvent::Back), Some(DefaultAction::Quit));
        for quiet in [
            MobileEvent::Suspended,
            MobileEvent::Resumed,
            MobileEvent::LowMemory,
            MobileEvent::InsetsChanged(Insets::ZERO),
        ] {
            assert_eq!(default_action(quiet), None, "{quiet:?}");
        }
    }

    #[test]
    fn agent_names_parse() {
        assert_eq!(MobileEvent::from_name("back"), Some(MobileEvent::Back));
        assert_eq!(
            MobileEvent::from_name("suspend"),
            Some(MobileEvent::Suspended)
        );
        assert_eq!(MobileEvent::from_name("resume"), Some(MobileEvent::Resumed));
        assert_eq!(
            MobileEvent::from_name("low_memory"),
            Some(MobileEvent::LowMemory)
        );
        assert_eq!(MobileEvent::from_name("shake"), None);
    }
}
