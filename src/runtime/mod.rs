//! Elm-architecture runtime for Dewey applications.
//!
//! - **Model**: Application state
//! - **Message**: Events that update state
//! - **Update**: Pure function `(Model, Msg) -> (Model, Command)`
//! - **View**: Pure function `Model -> UI description`

use std::time::Duration;

use crate::core::{Position, Rect};
use crate::ontology::OntologyRegistry;

mod services;
mod tasks;
pub(crate) use services::Services;
#[cfg(all(feature = "mobile", target_os = "android"))]
pub(crate) use tasks::LinkSink;
pub use tasks::MsgSender;
pub(crate) use tasks::{Inbox, OwnedInbox};

/// A token that can be checked to determine if a task should be cancelled.
#[derive(Clone)]
pub struct CancellationToken {
    cancelled: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

impl CancellationToken {
    /// Create a new cancellation token.
    pub fn new() -> Self {
        Self {
            cancelled: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
        }
    }

    /// Check if cancellation has been requested.
    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Request cancellation.
    pub fn cancel(&self) {
        self.cancelled
            .store(true, std::sync::atomic::Ordering::Relaxed);
    }
}

impl Default for CancellationToken {
    fn default() -> Self {
        Self::new()
    }
}

/// A command returned from [`Model::update`] to request side effects.
pub enum Command<Msg> {
    /// No operation.
    None,
    /// Quit the application.
    Quit,
    /// Execute multiple commands.
    Batch(Vec<Command<Msg>>),
    /// Produce a message asynchronously after the current update.
    Message(Msg),
    /// Set the tick interval for animation / periodic updates.
    SetTickRate(Duration),
    /// Request that the agent ontology registry be exported to JSON.
    ExportOntology,
    /// Execute an agent action on a widget identified by agent_id.
    AgentAction {
        agent_id: String,
        action: String,
        params: serde_json::Value,
    },
    /// Show or hide the window without ending the program.
    ///
    /// The defining gesture of a tray application is "click the icon, toggle
    /// the window", and until this existed there was no way to say it: the
    /// only window operation a `Model` could reach was [`Command::Quit`], so
    /// closing to the tray and quitting were the same thing.
    SetWindowVisible(bool),
    /// Bring the window to the front and give it keyboard focus.
    FocusWindow,
    /// Minimise the window to the taskbar or dock.
    MinimiseWindow,
    /// Move the window's top-left corner to a screen position.
    SetWindowPosition { x: f32, y: f32 },
    /// Resize the window.
    SetWindowSize { width: f32, height: f32 },
    /// Keep the window above others, or stop doing so.
    SetAlwaysOnTop(bool),
    /// Enter or leave fullscreen.
    SetFullscreen(bool),
    /// Set the window title.
    SetWindowTitle(String),
    /// Run a closure on a thread of its own and deliver the message it
    /// returns to `update`.
    ///
    /// The window keeps drawing while it runs, and the message arrives at the
    /// start of a later frame. Until this release every host ran it inside
    /// `update`, on the UI thread, so a task that slept froze the window.
    /// Several tasks run at once and finish in any order; for a sequence, use
    /// [`Command::Stream`].
    Task(Box<dyn FnOnce() -> Msg + Send>),
    /// [`Command::Task`] with a deadline. Whichever comes first is delivered:
    /// the task's message, or `on_timeout` once `timeout` has passed. A result
    /// that arrives after the timeout is dropped. The task's thread is not
    /// stopped, since a thread cannot be; pair it with a
    /// [`CancellationToken`] if the work should give up.
    TaskWithTimeout {
        task: Box<dyn FnOnce() -> Msg + Send>,
        timeout: Duration,
        on_timeout: Msg,
    },
    /// [`Command::Task`] that can be asked to stop. The closure receives the
    /// token and polls it; the application keeps a clone and calls
    /// [`CancellationToken::cancel`] from a later `update`. Whatever the
    /// closure returns is delivered, so it decides what a cancelled task
    /// reports.
    TaskCancellable {
        task: Box<dyn FnOnce(CancellationToken) -> Msg + Send>,
        token: CancellationToken,
    },
    /// Run a closure on a thread of its own and let it send any number of
    /// messages, in order, through the [`MsgSender`] it is given: a download
    /// reporting progress, a reply arriving token by token, a socket read
    /// until it closes. `send` returns `false` once the application has ended.
    Stream(Box<dyn FnOnce(MsgSender<Msg>) + Send>),
    /// Put text on the clipboard. Done before the next command runs, so a
    /// paste later in the same update sees it. See [`crate::clipboard`] for
    /// which clipboard that is.
    WriteClipboard(String),
    /// Read the clipboard's text on a task thread, and deliver what the
    /// closure makes of it: `None` when it holds no text or cannot be read.
    ReadClipboard(Box<dyn FnOnce(Option<String>) -> Msg + Send>),
    /// Show an open-file dialog on a task thread, and deliver what the
    /// closure makes of the chosen paths: empty if the user cancelled, or if
    /// no dialog backend could show one. See [`crate::dialog`].
    OpenFile {
        dialog: crate::dialog::OpenFileDialog,
        on_pick: Box<dyn FnOnce(Vec<std::path::PathBuf>) -> Msg + Send>,
    },
    /// Show a save-file dialog on a task thread, and deliver what the closure
    /// makes of the chosen path: `None` if the user cancelled.
    SaveFile {
        dialog: crate::dialog::SaveFileDialog,
        on_pick: Box<dyn FnOnce(Option<std::path::PathBuf>) -> Msg + Send>,
    },
    /// Show a message box on a task thread, and deliver what the closure
    /// makes of the button pressed.
    ShowMessage {
        message: crate::dialog::MessageBox,
        on_close: Box<dyn FnOnce(crate::dialog::MessageBoxResult) -> Msg + Send>,
    },
    /// Show a system notification, on a task thread. Nothing comes back; a
    /// tap on a tagged one reaches [`Program::on_notification_tap`]. See
    /// [`crate::notification`] for where it appears.
    Notify(crate::notification::Notification),
    /// Remove the notification with this tag, if one is showing.
    CancelNotification(String),
    /// Ask the user for a runtime permission, on a task thread, and deliver
    /// what the closure makes of the answer. See [`crate::permission`].
    RequestPermission {
        permission: String,
        on_answer: Box<dyn FnOnce(crate::permission::PermissionAnswer) -> Msg + Send>,
    },
}

impl<Msg> Command<Msg> {
    /// [`Command::Task`] without the `Box::new`.
    pub fn task(task: impl FnOnce() -> Msg + Send + 'static) -> Self {
        Self::Task(Box::new(task))
    }

    /// [`Command::Stream`] without the `Box::new`.
    pub fn stream(task: impl FnOnce(MsgSender<Msg>) + Send + 'static) -> Self {
        Self::Stream(Box::new(task))
    }

    /// Copy `text` to the clipboard: [`Command::WriteClipboard`].
    pub fn copy_text(text: impl Into<String>) -> Self {
        Self::WriteClipboard(text.into())
    }

    /// Paste: read the clipboard and deliver `then(text)`.
    ///
    /// ```
    /// use dewey::prelude::*;
    ///
    /// # #[derive(Debug)] enum Msg { Pasted(Option<String>) }
    /// let paste: Command<Msg> = Command::read_clipboard(Msg::Pasted);
    /// ```
    pub fn read_clipboard(then: impl FnOnce(Option<String>) -> Msg + Send + 'static) -> Self {
        Self::ReadClipboard(Box::new(then))
    }

    /// Ask the user for files to open, and deliver `then(paths)`.
    ///
    /// ```
    /// use dewey::prelude::*;
    /// use dewey::dialog::{FileFilter, OpenFileDialog};
    /// use std::path::PathBuf;
    ///
    /// # #[derive(Debug)] enum Msg { Opened(Vec<PathBuf>) }
    /// let open: Command<Msg> = Command::open_file(
    ///     OpenFileDialog::new("Open a note")
    ///         .with_filter(FileFilter::new("Text", vec!["txt".into(), "md".into()])),
    ///     Msg::Opened,
    /// );
    /// ```
    pub fn open_file(
        dialog: crate::dialog::OpenFileDialog,
        then: impl FnOnce(Vec<std::path::PathBuf>) -> Msg + Send + 'static,
    ) -> Self {
        Self::OpenFile {
            dialog,
            on_pick: Box::new(then),
        }
    }

    /// Ask the user where to save, and deliver `then(path)`.
    pub fn save_file(
        dialog: crate::dialog::SaveFileDialog,
        then: impl FnOnce(Option<std::path::PathBuf>) -> Msg + Send + 'static,
    ) -> Self {
        Self::SaveFile {
            dialog,
            on_pick: Box::new(then),
        }
    }

    /// Show a system notification: [`Command::Notify`].
    ///
    /// ```
    /// use dewey::notification::Notification;
    /// use dewey::prelude::*;
    ///
    /// let remind: Command<()> =
    ///     Command::notify(Notification::new("Stand up").body("You have been sitting an hour"));
    /// ```
    pub fn notify(notification: crate::notification::Notification) -> Self {
        Self::Notify(notification)
    }

    /// Remove the notification tagged `tag`, if one is showing: once the
    /// chat it announced has been read, say.
    /// [`Command::CancelNotification`].
    ///
    /// ```
    /// use dewey::prelude::*;
    ///
    /// let read: Command<()> = Command::cancel_notification("c7f3a1");
    /// ```
    pub fn cancel_notification(tag: impl Into<String>) -> Self {
        Self::CancelNotification(tag.into())
    }

    /// Ask for a runtime permission and deliver `then(answer)`. Named as
    /// Android names it: `CAMERA` means `android.permission.CAMERA`.
    /// Granted at once where there is nothing to ask (the desktop), or the
    /// application already has it. See [`crate::permission`].
    ///
    /// ```
    /// use dewey::permission::PermissionAnswer;
    /// use dewey::prelude::*;
    ///
    /// # #[derive(Debug)] enum Msg { Camera(PermissionAnswer) }
    /// let ask: Command<Msg> = Command::request_permission("CAMERA", Msg::Camera);
    /// ```
    pub fn request_permission(
        permission: impl Into<String>,
        then: impl FnOnce(crate::permission::PermissionAnswer) -> Msg + Send + 'static,
    ) -> Self {
        Self::RequestPermission {
            permission: permission.into(),
            on_answer: Box::new(then),
        }
    }

    /// Show a message box, and deliver `then(button)`.
    pub fn message_box(
        message: crate::dialog::MessageBox,
        then: impl FnOnce(crate::dialog::MessageBoxResult) -> Msg + Send + 'static,
    ) -> Self {
        Self::ShowMessage {
            message,
            on_close: Box::new(then),
        }
    }
}

impl<Msg: std::fmt::Debug> std::fmt::Debug for Command<Msg> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::None => write!(f, "None"),
            Self::Quit => write!(f, "Quit"),
            Self::Batch(cmds) => f.debug_tuple("Batch").field(cmds).finish(),
            Self::Message(msg) => f.debug_tuple("Message").field(msg).finish(),
            Self::SetTickRate(d) => f.debug_tuple("SetTickRate").field(d).finish(),
            Self::ExportOntology => write!(f, "ExportOntology"),
            Self::SetWindowVisible(v) => f.debug_tuple("SetWindowVisible").field(v).finish(),
            Self::FocusWindow => write!(f, "FocusWindow"),
            Self::MinimiseWindow => write!(f, "MinimiseWindow"),
            Self::SetWindowPosition { x, y } => f
                .debug_struct("SetWindowPosition")
                .field("x", x)
                .field("y", y)
                .finish(),
            Self::SetWindowSize { width, height } => f
                .debug_struct("SetWindowSize")
                .field("width", width)
                .field("height", height)
                .finish(),
            Self::SetAlwaysOnTop(v) => f.debug_tuple("SetAlwaysOnTop").field(v).finish(),
            Self::SetFullscreen(v) => f.debug_tuple("SetFullscreen").field(v).finish(),
            Self::SetWindowTitle(t) => f.debug_tuple("SetWindowTitle").field(t).finish(),
            Self::AgentAction {
                agent_id,
                action,
                params,
            } => f
                .debug_struct("AgentAction")
                .field("agent_id", agent_id)
                .field("action", action)
                .field("params", params)
                .finish(),
            Self::Task(_) => write!(f, "Task(<fn>)"),
            Self::TaskWithTimeout { timeout, .. } => {
                write!(f, "TaskWithTimeout({}ms)", timeout.as_millis())
            }
            Self::TaskCancellable { .. } => write!(f, "TaskCancellable(<fn>)"),
            Self::Stream(_) => write!(f, "Stream(<fn>)"),
            Self::WriteClipboard(t) => f.debug_tuple("WriteClipboard").field(t).finish(),
            Self::ReadClipboard(_) => write!(f, "ReadClipboard(<fn>)"),
            Self::OpenFile { dialog, .. } => f.debug_tuple("OpenFile").field(dialog).finish(),
            Self::SaveFile { dialog, .. } => f.debug_tuple("SaveFile").field(dialog).finish(),
            Self::Notify(n) => f.debug_tuple("Notify").field(n).finish(),
            Self::CancelNotification(tag) => {
                f.debug_tuple("CancelNotification").field(tag).finish()
            }
            Self::RequestPermission { permission, .. } => f
                .debug_tuple("RequestPermission")
                .field(permission)
                .finish(),
            Self::ShowMessage { message, .. } => {
                f.debug_tuple("ShowMessage").field(message).finish()
            }
        }
    }
}

/// The core trait for application models (Elm Architecture).
pub trait Model: Sized {
    /// The message type for this application.
    type Msg: Send + 'static;

    /// Handle a message and return an updated model plus optional command.
    fn update(&mut self, msg: Self::Msg) -> Command<Self::Msg>;

    /// Render the model into the GUI frame.
    ///
    /// Called each frame by the runtime. Widgets render through the
    /// abstract `Painter` available via `frame.painter()`.
    fn view(&self, frame: &mut Frame<'_>);

    /// Convert a raw event into an application message.
    /// Return `None` to ignore the event.
    /// Defaults to ignoring every event, which is what an application driven
    /// entirely by widget interaction and agent actions wants. Override to
    /// handle raw keyboard or mouse input.
    fn handle_event(&self, _event: crate::event::Event) -> Option<Self::Msg> {
        None
    }

    /// Convert something that happened to a mobile application — the Back
    /// button, leaving or returning to the foreground, low memory, the safe
    /// area moving — into a message. Return `None` to ignore it.
    ///
    /// Ignoring [`MobileEvent::Back`](crate::mobile::MobileEvent::Back) lets
    /// the default happen, which ends the application; return a message to
    /// keep it, for a dialog to close or a screen to go back from. Nothing
    /// else has a default. See [`crate::mobile::default_action`].
    ///
    /// A separate method rather than more [`Event`](crate::event::Event)
    /// variants: every application matches `Event`, and a variant added
    /// there breaks all of them. Desktop hosts never call this, and the
    /// headless driver calls it when an agent injects a `mobile` event, so an
    /// application's Back handling can be tested without a phone.
    fn handle_mobile(&self, _event: crate::mobile::MobileEvent) -> Option<Self::Msg> {
        None
    }

    /// Called once at startup. Return an initial command.
    fn init(&self) -> Command<Self::Msg> {
        Command::None
    }

    /// Called when the agent ontology is exported. Override to customize.
    fn register_ontology(&self, _registry: &mut OntologyRegistry) {}

    /// Called once after plugins have initialised, with what they contributed.
    ///
    /// A plugin's ontology registrations reach the agent protocol on their
    /// own. Its theme and message-catalogue contributions have nowhere else to
    /// go: widgets take a [`Style`](crate::core::Style) rather than reading an
    /// ambient theme, so the application is what consumes them. They were
    /// previously dropped as soon as `init` returned.
    fn plugins_ready(&mut self, _contributions: &crate::plugin::PluginContributions) {}

    /// Perform an agent-requested action and return its result.
    ///
    /// The ontology lets an agent *discover* an application; this is what lets
    /// it *act on* one. Without it, `execute_action` reaches only behaviour
    /// expressible as an injected click — which limits an agent to what a mouse
    /// can reach and leaves an application's real operations (open this file,
    /// search for that, export) unreachable.
    ///
    /// The returned value is sent back to the agent. The default returns null,
    /// meaning "this application defines no actions", so existing
    /// implementations are unaffected.
    ///
    /// Implementations should route to the same code the user interface calls.
    /// An action that exists only for agents is a second implementation waiting
    /// to disagree with the first.
    fn execute_action(
        &mut self,
        _agent_id: &str,
        _action: &str,
        _params: &serde_json::Value,
    ) -> serde_json::Value {
        serde_json::Value::Null
    }

    /// Application title (used as window title).
    fn title(&self) -> &str {
        "Dewey App"
    }
}

/// Drawing a widget deferred to the end of the frame. See [`Frame::overlay`].
pub type DeferredDraw = Box<dyn for<'b> FnOnce(&mut Frame<'b>) + Send>;

/// A rendering frame — abstraction over the GUI backend.
///
/// During `Model::view`, the frame provides methods to draw widgets
/// and manage the UI tree for agent discoverability. All rendering
/// goes through the [`Painter`](crate::paint::Painter) trait.
pub struct Frame<'a> {
    /// The available drawing area.
    pub area: Rect,
    /// The hit map for mouse routing.
    pub hit_map: &'a mut crate::event::HitMap,
    /// The ontology tree being built for this frame.
    ui_nodes: Vec<crate::ontology::UiNode>,
    /// The painter for this frame.
    painter: &'a mut dyn crate::paint::Painter,
    /// Whether anything is listening to the ontology this frame.
    ontology: bool,
    /// Messages widgets want dispatched when they are activated.
    messages: Vec<(
        std::borrow::Cow<'static, str>,
        &'static str,
        Box<dyn std::any::Any + Send>,
    )>,
    /// What a click on a widget means, for the widgets whose action takes
    /// parameters a click has to supply. See [`ClickParams`].
    clicks: Vec<(std::borrow::Cow<'static, str>, ClickParams)>,
    /// Drawing deferred until every widget has had its turn. See
    /// [`Frame::overlay`].
    overlays: Vec<DeferredDraw>,
    /// What a wheel turn over a widget means. See [`ClickParams`] for the
    /// same arrangement on the other gesture.
    scrolls: Vec<(std::borrow::Cow<'static, str>, ScrollParams)>,
    /// What a widget offers when a drag starts on it.
    drags: Vec<(std::borrow::Cow<'static, str>, crate::drag::DragSource)>,
    /// Interactive widgets that rendered without an id, and so cannot be
    /// clicked or addressed. Collected here because such a widget never
    /// reaches the UI tree to be noticed afterwards.
    unaddressable: Vec<&'static str>,
    /// Widgets the viewport excluded. Counted rather than built, so a reply
    /// can say how much of the interface it is showing without a second pass
    /// over the whole thing — which is what the first version of this did, and
    /// it cost more than the clipping saved.
    skipped: usize,
    /// Where the pointer is, if the host knows.
    ///
    /// A widget that wants to know whether it is under the pointer had to be
    /// told by the application, which meant the application doing the
    /// coordinate arithmetic the hit map already does. `Tooltip` is the case
    /// that made it obvious: it painted its trigger, held the tip text, and
    /// described it to an agent — so an agent could read a tooltip nobody
    /// could see.
    pointer: Option<Position>,
    /// When set, only widgets intersecting this rectangle are described.
    ///
    /// Clipping the finished tree kept the reply small and left the work in
    /// place: a thousand-row list still built a thousand `UiNode`s to throw
    /// away all but ten. Asking here instead means an off-screen widget costs
    /// nothing at all, the same way `ontology` already skips everything when
    /// no agent is attached.
    viewport: Option<Rect>,
}

impl<'a> Frame<'a> {
    /// Create a new frame with the given area, hit map, and painter.
    pub fn new(
        area: Rect,
        hit_map: &'a mut crate::event::HitMap,
        painter: &'a mut dyn crate::paint::Painter,
    ) -> Self {
        Self::with_ontology(area, hit_map, painter, true)
    }

    /// Create a frame, choosing whether to build the ontology tree.
    ///
    /// Building the tree costs an allocation-heavy `UiNode` per widget, and a
    /// frame that no agent will ever inspect throws all of it away. Pass
    /// `false` when no agent session is attached; hit-testing and painting are
    /// unaffected, so input keeps working either way.
    pub fn with_ontology(
        area: Rect,
        hit_map: &'a mut crate::event::HitMap,
        painter: &'a mut dyn crate::paint::Painter,
        ontology: bool,
    ) -> Self {
        Self {
            area,
            hit_map,
            ui_nodes: Vec::new(),
            painter,
            ontology,
            messages: Vec::new(),
            clicks: Vec::new(),
            overlays: Vec::new(),
            scrolls: Vec::new(),
            drags: Vec::new(),
            unaddressable: Vec::new(),
            skipped: 0,
            pointer: None,
            viewport: None,
        }
    }

    /// Tell this frame where the pointer is.
    ///
    /// Every host that has a pointer passes it; `tests/backend_parity.rs`
    /// fails for one that stops.
    #[must_use]
    pub fn with_pointer(mut self, pointer: Option<Position>) -> Self {
        self.pointer = pointer;
        self
    }

    /// Where the pointer is, if the host knows.
    #[must_use]
    pub fn pointer(&self) -> Option<Position> {
        self.pointer
    }

    /// Whether the pointer is inside `area`.
    ///
    /// False when the host does not know where the pointer is, which is the
    /// honest answer: headless with no mouse event yet injected, nothing is
    /// hovered.
    #[must_use]
    pub fn hovered(&self, area: Rect) -> bool {
        self.pointer.is_some_and(|p| area.contains(p))
    }

    /// Describe only the widgets intersecting `viewport`.
    #[must_use]
    pub fn clipped_to(mut self, viewport: Rect) -> Self {
        self.viewport = Some(viewport);
        self
    }

    /// Whether this frame is collecting ontology nodes.
    ///
    /// Widgets check this before building a [`UiNode`](crate::ontology::UiNode)
    /// so the construction cost is skipped, not just the registration.
    #[must_use]
    pub fn ontology_enabled(&self) -> bool {
        self.ontology
    }

    /// Whether this frame wants a description of a widget occupying `area`.
    ///
    /// Widgets call this instead of [`ontology_enabled`](Self::ontology_enabled)
    /// so that building a [`UiNode`](crate::ontology::UiNode) is skipped
    /// entirely for a widget outside the viewport, rather than the node being
    /// built and then discarded.
    pub fn describes(&mut self, area: Rect) -> bool {
        if !self.ontology {
            return false;
        }
        let Some(view) = self.viewport else {
            return true;
        };
        let visible = area.x < view.x + view.width
            && area.x + area.width > view.x
            && area.y < view.y + view.height
            && area.y + area.height > view.y;
        if !visible {
            self.skipped += 1;
        }
        visible
    }

    /// How many widgets the viewport excluded this frame.
    #[must_use]
    pub fn skipped(&self) -> usize {
        self.skipped
    }

    /// Get a mutable reference to the painter for this frame.
    pub fn painter(&mut self) -> &mut dyn crate::paint::Painter {
        self.painter
    }

    /// Register a widget in the UI tree for agent discoverability.
    pub fn register_widget(&mut self, node: crate::ontology::UiNode) {
        if !self.ontology {
            return;
        }
        self.ui_nodes.push(node);
    }

    /// Register a hitbox for mouse event routing.
    pub fn register_hitbox(
        &mut self,
        agent_id: impl Into<std::borrow::Cow<'static, str>>,
        bounds: Rect,
        z_order: u32,
    ) {
        self.hit_map.register(agent_id, bounds, z_order);
    }

    /// Register bounds that shut out everything drawn before them.
    ///
    /// What a modal dialog needs: a click over the backdrop must not reach the
    /// button it is covering, and Tab must not walk into it.
    pub fn register_barrier(
        &mut self,
        agent_id: impl Into<std::borrow::Cow<'static, str>>,
        bounds: Rect,
        z_order: u32,
    ) {
        self.hit_map.register_blocking(agent_id, bounds, z_order);
    }

    /// Register the message to dispatch when `agent_id` is activated.
    ///
    /// Widgets call this from [`Widget::action`](crate::widget::Button::action).
    /// The message is type-erased because [`Frame`] is not generic over the
    /// application's message type; the runtime downcasts it back.
    pub fn register_message(
        &mut self,
        agent_id: impl Into<std::borrow::Cow<'static, str>>,
        action: &'static str,
        msg: Box<dyn std::any::Any + Send>,
    ) {
        self.messages.push((agent_id.into(), action, msg));
    }

    /// Say what a click on this widget means, for an action that takes
    /// parameters.
    ///
    /// Call it after painting when the mapping depends on the layout the
    /// frame just computed. See [`ClickParams`].
    pub fn register_click(
        &mut self,
        agent_id: impl Into<std::borrow::Cow<'static, str>>,
        params: ClickParams,
    ) {
        self.clicks.push((agent_id.into(), params));
    }

    /// Say what a wheel turn over this widget means.
    pub fn register_scroll(
        &mut self,
        agent_id: impl Into<std::borrow::Cow<'static, str>>,
        params: ScrollParams,
    ) {
        self.scrolls.push((agent_id.into(), params));
    }

    /// Offer something to drag when a press lands on this widget.
    ///
    /// The closure is given the point the press landed on, because what is
    /// being dragged usually depends on where: a list offers the row under the
    /// pointer, not the list. Returning `None` means nothing is draggable
    /// there, and the press stays an ordinary click.
    pub fn register_drag(
        &mut self,
        agent_id: impl Into<std::borrow::Cow<'static, str>>,
        source: impl Fn(Position) -> Option<crate::event::DragPayload> + Send + 'static,
    ) {
        self.drags.push((agent_id.into(), Box::new(source)));
    }

    /// Take the drag sources widgets registered this frame.
    pub fn take_drags(&mut self) -> Vec<(std::borrow::Cow<'static, str>, crate::drag::DragSource)> {
        std::mem::take(&mut self.drags)
    }

    /// Take the scroll behaviours widgets registered this frame.
    pub fn take_scrolls(&mut self) -> Vec<(std::borrow::Cow<'static, str>, ScrollParams)> {
        std::mem::take(&mut self.scrolls)
    }

    /// Take the click behaviours widgets registered this frame.
    pub fn take_clicks(&mut self) -> Vec<(std::borrow::Cow<'static, str>, ClickParams)> {
        std::mem::take(&mut self.clicks)
    }

    /// Draw this after every widget has had its turn.
    ///
    /// A dropdown, a menu and a tooltip all have to appear over whatever comes
    /// after them in the view, and a widget painting inline is painted before
    /// it — so an open `Select` drawn where it stands is covered by the next
    /// field down. The closure owns what it needs (`Frame` is borrowed, so it
    /// cannot borrow anything from the widget) and runs once the frame's
    /// ordinary pass is finished.
    ///
    /// Anything registered from inside — a hitbox, a click map, a UI node —
    /// registers later than the widgets underneath, and a hitbox registered
    /// later wins a tie, so an option in an open dropdown takes the click
    /// rather than the field it covers.
    pub fn overlay(&mut self, draw: impl for<'b> FnOnce(&mut Frame<'b>) + Send + 'static) {
        self.overlays.push(Box::new(draw));
    }

    /// Run everything [`overlay`](Self::overlay) queued, and everything they
    /// queue in turn.
    ///
    /// Called by [`render`], which is what every host uses to run a view —
    /// three hosts each calling `Model::view` and each remembering to do this
    /// is the arrangement that has gone wrong in this crate four times.
    pub fn run_overlays(&mut self) {
        // A dropdown may open a submenu, which may open another. Bounded so a
        // widget that queues itself cannot hang the frame; eight is far more
        // nesting than an interface has, and stopping is better than freezing
        // in front of a user.
        const MAX_DEPTH: usize = 8;
        for _ in 0..MAX_DEPTH {
            let queued = std::mem::take(&mut self.overlays);
            if queued.is_empty() {
                return;
            }
            for draw in queued {
                draw(self);
            }
        }
        debug_assert!(
            self.overlays.is_empty(),
            "overlays still queued after {MAX_DEPTH} rounds: a widget is              queueing itself"
        );
        self.overlays.clear();
    }

    /// Record that an interactive widget rendered with no id.
    ///
    /// Such a widget looks correct on screen but is dead: no hitbox, no
    /// ontology node, and nothing an agent can name.
    pub fn note_unaddressable(&mut self, widget_type: &'static str) {
        self.unaddressable.push(widget_type);
    }

    /// Take the unaddressable-widget reports collected this frame.
    pub fn take_unaddressable(&mut self) -> Vec<&'static str> {
        std::mem::take(&mut self.unaddressable)
    }

    /// Take the messages widgets registered this frame.
    pub fn take_messages(
        &mut self,
    ) -> Vec<(
        std::borrow::Cow<'static, str>,
        &'static str,
        Box<dyn std::any::Any + Send>,
    )> {
        std::mem::take(&mut self.messages)
    }

    /// Take the collected UI nodes (consumed by the runtime after rendering).
    pub fn take_nodes(&mut self) -> Vec<crate::ontology::UiNode> {
        std::mem::take(&mut self.ui_nodes)
    }
}

/// A change to apply to the model when a widget is activated.
///
/// The Elm loop asks for a message type and an `update` arm per message, which
/// is the right shape for an application with real state transitions and the
/// wrong shape for a button that adds one to a number. A widget can carry one
/// of these instead, and the runtime applies it directly — no `Msg` variant, no
/// `update` arm, no `execute_action` handler, and it is driven by an agent
/// exactly like a message is.
pub type Mutation<M> = Box<dyn FnOnce(&mut M) + Send>;

/// A change that takes the widget's new value, as JSON.
///
/// What [`Mutation`] is for a button, this is for a text field or a slider:
/// the value arrives from a person typing or an agent's
/// `execute_action(id, "set_text", {"text": ...})`, by the same path.
pub type ValueMutation<M> = Box<dyn FnOnce(&mut M, &serde_json::Value) + Send>;

/// How a physical click supplies the parameters an action needs.
///
/// A widget action may take parameters — `select` takes an `index`,
/// `set_value` takes a `value` — and an agent calling `execute_action`
/// supplies them. A click supplies a point and nothing else, so every host
/// passed `serde_json::Value::Null` and every one of those handlers has an
/// `unwrap_or` behind it. The result was not that the click did nothing: a
/// click anywhere on a 0..100 slider set it to 0, and a click on any tab
/// selected the first. A wrong answer nothing reports is worse than none.
///
/// So a widget that registers a valued handler says here what a click on it
/// means. The choice is per widget because only the widget knows its own
/// layout, and it is mandatory: `tests/click_position.rs` fails for a widget
/// that registers a valued handler and does not say.
pub enum ClickParams {
    /// The handler ignores its parameters, so a click simply activates it.
    Ignored,
    /// The widget turns a point inside its bounds into the parameters.
    ///
    /// Registered after painting, so the closure can capture the layout the
    /// widget just computed — tab widths come from `measure_text` and are
    /// not known before the frame runs.
    ///
    /// Returning `None` means the point was inside the widget and on nothing
    /// in particular — below the last row of a list, say. The action does not
    /// fire, which is the whole point: the alternative is selecting row 0.
    FromPosition(Box<dyn Fn(crate::core::Position) -> Option<Click> + Send>),
    /// A click cannot say what this action needs, so it does nothing.
    ///
    /// `set_text` needs text and `scroll_to` needs a destination; a pointer
    /// landing on the widget is not an answer to either. The action stays
    /// available to `execute_action`, which does supply parameters.
    Unavailable,
}

impl ClickParams {
    /// Map a point to parameters with a closure.
    pub fn from_position(
        f: impl Fn(crate::core::Position) -> Option<Click> + Send + 'static,
    ) -> Self {
        Self::FromPosition(Box::new(f))
    }

    /// What a click at `at` fires, or `None` when it fires nothing.
    fn resolve(&self, at: Option<crate::core::Position>) -> Option<Click> {
        match self {
            Self::Ignored => Some(Click::none()),
            Self::Unavailable => None,
            Self::FromPosition(f) => at.and_then(f),
        }
    }
}

/// How a wheel turn supplies the parameters an action needs.
///
/// The same arrangement as [`ClickParams`], for the other pointer gesture. A
/// wheel over a scrollable region reached no widget at all: `Scroll` and
/// `VirtualList` advertise `scroll_to`, neither registered a hitbox, and no
/// host hit-tested a scroll — so the wheel produced an `Event::Mouse` the
/// application had to catch and turn into coordinates itself, which is the
/// arithmetic hit-testing exists to do.
pub enum ScrollParams {
    /// The widget turns a wheel turn over a point into the parameters.
    ///
    /// Given where the pointer is and how far the wheel moved, in that order.
    /// `None` means the turn means nothing here and no action fires.
    FromDelta(Box<dyn Fn(crate::core::Position, f32, f32) -> Option<Click> + Send>),
}

impl ScrollParams {
    /// Map a wheel turn to parameters with a closure.
    pub fn from_delta(
        f: impl Fn(crate::core::Position, f32, f32) -> Option<Click> + Send + 'static,
    ) -> Self {
        Self::FromDelta(Box::new(f))
    }
}

impl std::fmt::Debug for ScrollParams {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("FromDelta")
    }
}

/// What a click turned out to mean: which action, with which parameters.
///
/// The action is usually the widget's primary one and is left unset. It is
/// named when the point decides: clicking a `Tree` row means `expand` or
/// `collapse` depending on the row it landed on, and a widget that can only
/// ever fire the first action it registered can expand a tree and never
/// collapse one.
#[derive(Debug, Clone)]
pub struct Click {
    /// The action to fire, or `None` for the widget's primary one.
    pub action: Option<&'static str>,
    /// The parameters to fire it with.
    pub params: serde_json::Value,
}

impl Click {
    /// The primary action, with no parameters.
    #[must_use]
    pub fn none() -> Self {
        Self {
            action: None,
            params: serde_json::Value::Null,
        }
    }

    /// The primary action, with these parameters.
    #[must_use]
    pub fn params(params: serde_json::Value) -> Self {
        Self {
            action: None,
            params,
        }
    }

    /// A named action, with these parameters.
    #[must_use]
    pub fn action(action: &'static str, params: serde_json::Value) -> Self {
        Self {
            action: Some(action),
            params,
        }
    }
}

impl std::fmt::Debug for ClickParams {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Ignored => "Ignored",
            Self::FromPosition(_) => "FromPosition",
            Self::Unavailable => "Unavailable",
        })
    }
}

/// The changes the widgets of one frame registered, keyed by widget *and*
/// action.
///
/// A widget may register more than one: a `Tree` advertises `expand`,
/// `collapse`, `expand_all` and `collapse_all`, and an agent reading the
/// ontology may call any of them. Keying by id alone would silently keep only
/// the last.
///
/// Both the headless driver and the windowed backend dispatch through this one
/// type. They previously kept a map each and drifted apart, which is how a
/// handler bound to the wrong action name survived: fixing one copy did not
/// fix the other.
pub struct Handlers<M> {
    entries: Vec<(String, &'static str, Box<dyn std::any::Any + Send>)>,
    /// What a click on a widget supplies, for the widgets that said. Absent
    /// means the handler takes no parameters, which is the Button case.
    clicks: Vec<(String, ClickParams)>,
    /// What a wheel turn over a widget supplies. Absent means the widget does
    /// not scroll, and a turn over it does nothing.
    scrolls: Vec<(String, ScrollParams)>,
    /// What each widget offers to a drag. Absent means it is not draggable.
    drags: Vec<(String, crate::drag::DragSource)>,
    model: std::marker::PhantomData<fn(&mut M)>,
}

impl<M> Default for Handlers<M> {
    fn default() -> Self {
        Self {
            entries: Vec::new(),
            clicks: Vec::new(),
            scrolls: Vec::new(),
            drags: Vec::new(),
            model: std::marker::PhantomData,
        }
    }
}

impl<M: Model + 'static> std::fmt::Debug for Handlers<M> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Handlers")
            .field("registered", &self.list())
            .finish()
    }
}

impl<M: Model + 'static> Handlers<M> {
    /// Take everything the widgets registered while rendering `frame`.
    pub fn take_from(frame: &mut Frame<'_>) -> Self {
        Self {
            entries: frame
                .take_messages()
                .into_iter()
                .map(|(id, action, msg)| (id.into_owned(), action, msg))
                .collect(),
            clicks: frame
                .take_clicks()
                .into_iter()
                .map(|(id, params)| (id.into_owned(), params))
                .collect(),
            scrolls: frame
                .take_scrolls()
                .into_iter()
                .map(|(id, params)| (id.into_owned(), params))
                .collect(),
            drags: frame
                .take_drags()
                .into_iter()
                .map(|(id, source)| (id.into_owned(), source))
                .collect(),
            model: std::marker::PhantomData,
        }
    }

    /// Forget everything registered.
    pub fn clear(&mut self) {
        self.entries.clear();
        self.clicks.clear();
        self.scrolls.clear();
        self.drags.clear();
    }

    /// What `agent_id` offers to a drag that starts at `at`.
    ///
    /// This is what a host hands [`DragTracker::handle`](crate::drag::DragTracker::handle).
    #[must_use]
    pub fn drag_payload(&self, agent_id: &str, at: Position) -> Option<crate::event::DragPayload> {
        let (_, source) = self.drags.iter().find(|(id, _)| id == agent_id)?;
        source(at)
    }

    /// The `(widget, action)` pairs that have a handler, in registration order.
    #[must_use]
    pub fn list(&self) -> Vec<(String, &'static str)> {
        self.entries
            .iter()
            .map(|(id, action, _)| (id.clone(), *action))
            .collect()
    }

    /// Activate `agent_id` the way a click on it does, and return the command.
    ///
    /// Every host that turns a physical click into a widget's action goes
    /// through here — the headless driver, the agpu backend and the default
    /// one. Each had its own copy of "look up the primary action, then apply
    /// it", and this project has now twice watched the third copy of something
    /// be the one that disagreed.
    pub fn apply_primary(&mut self, agent_id: &str, model: &mut M) -> Option<Command<M::Msg>> {
        self.apply_primary_at(agent_id, None, model)
    }

    /// Activate `agent_id` the way a click at `at` does.
    ///
    /// This is the one a host calls: a click lands somewhere, and a widget
    /// whose action takes parameters needs to be told where. Passing `None`
    /// is the keyboard case — Enter on a focused widget — and a widget that
    /// needs a position is not activated by it, rather than being activated
    /// with a made-up one.
    ///
    /// Every host goes through here. Each used to keep its own copy of "look
    /// up the primary action, then apply it", and this project has twice
    /// watched the third copy of something be the one that disagreed.
    pub fn apply_primary_at(
        &mut self,
        agent_id: &str,
        at: Option<crate::core::Position>,
        model: &mut M,
    ) -> Option<Command<M::Msg>> {
        // A widget that said nothing takes no parameters: a `Button` carries a
        // message and a `Checkbox` a mutation, and neither reads the value.
        let click = match self.clicks.iter().find(|(id, _)| id == agent_id) {
            Some((_, params)) => params.resolve(at)?,
            None => Click::none(),
        };
        let action = match click.action {
            Some(named) => named,
            None => self.primary_action(agent_id)?,
        };
        self.apply(agent_id, action, &click.params, model)
    }

    /// Turn the wheel over `agent_id` by `(delta_x, delta_y)` at `at`.
    ///
    /// Returns `None` when the widget does not scroll or the turn means
    /// nothing to it — a list already at its end, say. Every host goes through
    /// here, for the same reason every host activates through
    /// [`apply_primary_at`](Self::apply_primary_at).
    pub fn apply_scroll_at(
        &mut self,
        agent_id: &str,
        at: crate::core::Position,
        delta_x: f32,
        delta_y: f32,
        model: &mut M,
    ) -> Option<Command<M::Msg>> {
        let (_, params) = self.scrolls.iter().find(|(id, _)| id == agent_id)?;
        let ScrollParams::FromDelta(f) = params;
        let scroll = f(at, delta_x, delta_y)?;
        let action = match scroll.action {
            Some(named) => named,
            None => self.primary_action(agent_id)?,
        };
        self.apply(agent_id, action, &scroll.params, model)
    }

    /// Turn the wheel at `at`, delivered to the topmost thing there that
    /// scrolls and means something by it.
    ///
    /// This is what every host calls for a wheel turn and for a finger
    /// dragged across a phone screen. Each host used to hit-test the point
    /// and hand the turn to whatever came back, which inside a `ScrollArea`
    /// is a row: the row does not scroll, so the region scrolled only when
    /// the pointer was over a gap between rows.
    ///
    /// A region already at its end passes the turn outwards, so an inner list
    /// that has run out lets the page around it move — which is what a browser
    /// does, and what a thumb on a phone expects.
    pub fn apply_scroll_under(
        &mut self,
        hits: &crate::event::HitMap,
        at: crate::core::Position,
        delta_x: f32,
        delta_y: f32,
        model: &mut M,
    ) -> Option<Command<M::Msg>> {
        let scrollable: Vec<String> = hits
            .hits(at)
            .into_iter()
            .filter(|id| self.scrolls.iter().any(|(s, _)| s == id))
            .map(str::to_owned)
            .collect();
        scrollable
            .iter()
            .find_map(|id| self.apply_scroll_at(id, at, delta_x, delta_y, model))
    }

    /// Whether `agent_id` offers anything to a drag.
    ///
    /// A finger that travels drags what it started on if that is draggable,
    /// and scrolls otherwise; this is how a mobile host tells which.
    #[must_use]
    pub fn is_draggable(&self, agent_id: &str) -> bool {
        self.drags.iter().any(|(id, _)| id == agent_id)
    }

    /// Whether `agent_id` takes typed text.
    ///
    /// The test is the handler, not the widget type: anything that registered
    /// `set_text` is something a person types into, which is what decides
    /// whether a phone should raise its keyboard when it is focused.
    #[must_use]
    pub fn accepts_text(&self, agent_id: &str) -> bool {
        self.entries
            .iter()
            .any(|(id, action, _)| id == agent_id && *action == "set_text")
    }

    /// The action a click on `agent_id` should fire: the first one registered.
    ///
    /// A click is physical — it means "activate this widget", not any
    /// particular action name. A `Checkbox` advertises `toggle` and a `Button`
    /// advertises `click`; pressing either must work.
    #[must_use]
    pub fn primary_action(&self, agent_id: &str) -> Option<&'static str> {
        self.entries
            .iter()
            .find(|(id, _, _)| id == agent_id)
            .map(|(_, action, _)| *action)
    }

    /// Apply the handler registered for `agent_id`/`action`, if there is one.
    ///
    /// Returns the command it produced, or `None` when nothing was registered
    /// under that exact pair — a widget answers for its own actions only, so
    /// `execute_action(id, "focus")` must not fire the handler bound to a
    /// click.
    pub fn apply(
        &mut self,
        agent_id: &str,
        action: &str,
        params: &serde_json::Value,
        model: &mut M,
    ) -> Option<Command<M::Msg>> {
        let at = self
            .entries
            .iter()
            .position(|(id, registered, _)| id == agent_id && *registered == action)?;
        let (_, _, boxed) = self.entries.remove(at);
        match boxed.downcast::<M::Msg>() {
            Ok(msg) => Some(Command::Message(*msg)),
            Err(other) => match other.downcast::<Mutation<M>>() {
                Ok(change) => {
                    (*change)(model);
                    Some(Command::None)
                }
                Err(other) => match other.downcast::<ValueMutation<M>>() {
                    Ok(change) => {
                        (*change)(model, params);
                        Some(Command::None)
                    }
                    Err(_) => {
                        debug_assert!(
                            false,
                            "widget `{agent_id}` carried neither this model's Msg nor a Mutation"
                        );
                        None
                    }
                },
            },
        }
    }
}

/// When the runtime builds the agent ontology tree.
///
/// Building it allocates a [`UiNode`](crate::ontology::UiNode) per widget. A
/// GUI redraws at 60 Hz; an agent inspects it a handful of times a second at
/// most, so building the tree on every frame does that work one to two orders
/// of magnitude more often than anything reads it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OntologyMode {
    /// Build the tree just before an agent reads it, by running an extra
    /// paint-free `view` pass. `Model::view` takes `&self`, so the pass has no
    /// side effects, and the tree an agent sees is current by construction.
    ///
    /// This is the default: the tree is always fresh when read, and normal
    /// frames skip the work entirely.
    #[default]
    OnDemand,
    /// Build the tree during every rendered frame.
    ///
    /// Use when something outside the agent request path reads the ontology
    /// registry and expects it to track the last rendered frame.
    EveryFrame,
    /// Never build the tree. Agents see an empty ontology.
    Disabled,
}

/// Run a model's view, then everything it deferred.
///
/// Every host renders through here. `Model::view` alone leaves whatever the
/// widgets queued with [`Frame::overlay`] undrawn — an open dropdown would
/// simply not appear — and three hosts each remembering to run them is the
/// arrangement that left the click path, Tab, modal blocking and the plugin
/// system working on one host and not another.
pub fn render<M: Model>(model: &M, frame: &mut Frame<'_>) {
    model.view(frame);
    frame.run_overlays();
}

/// Build an ontology tree for a model without painting anything.
///
/// Runs `view` against a [`NullPainter`](crate::paint::NullPainter), so it
/// costs widget construction and layout but no rendering. This is what
/// [`OntologyMode::OnDemand`] uses to answer an agent query.
pub fn build_ontology_tree<M: Model>(model: &M, area: Rect) -> crate::ontology::UiTree {
    let mut painter = crate::paint::NullPainter;
    let mut hit_map = crate::event::HitMap::new();
    let mut frame = Frame::with_ontology(area, &mut hit_map, &mut painter, true);
    render(model, &mut frame);

    let mut root = crate::ontology::UiNode::new("root", crate::ontology::SemanticRole::Container);
    root.children = frame.take_nodes();
    crate::ontology::UiTree::new(root)
}

/// Configuration for the application runner.
pub struct ProgramOptions {
    /// Tick interval for animation. `None` disables ticking.
    pub tick_rate: Option<Duration>,
    /// Initial window width in logical pixels.
    pub width: f32,
    /// Initial window height in logical pixels.
    pub height: f32,
    /// Whether to start in fullscreen.
    pub fullscreen: bool,
    /// Whether the window is resizable.
    pub resizable: bool,
    /// Whether to enable vsync.
    pub vsync: bool,
    /// Whether to use a transparent window.
    pub transparent: bool,
    /// Whether the window floats above others.
    ///
    /// A docked sidebar or utility panel needs this; without it the window is
    /// an ordinary one that disappears behind whatever is clicked next.
    pub always_on_top: bool,
    /// Whether the window has a title bar and borders.
    pub decorated: bool,
    /// Initial top-left position in logical pixels. `None` lets the platform
    /// place the window.
    pub position: Option<(f32, f32)>,
    /// Smallest size the window may be resized to.
    pub min_size: Option<(f32, f32)>,
    /// Largest size the window may be resized to.
    pub max_size: Option<(f32, f32)>,
    /// When to build the agent ontology tree. See [`OntologyMode`].
    pub ontology: OntologyMode,
}

impl Default for ProgramOptions {
    fn default() -> Self {
        Self {
            tick_rate: Some(Duration::from_millis(16)), // ~60fps
            width: 800.0,
            height: 600.0,
            fullscreen: false,
            resizable: true,
            vsync: true,
            transparent: false,
            always_on_top: false,
            decorated: true,
            position: None,
            min_size: None,
            max_size: None,
            ontology: OntologyMode::default(),
        }
    }
}

/// The main application runner.
///
/// Manages the event loop, rendering, and command dispatch.
/// When the "egui-backend" feature is enabled, this runs an eframe app.
#[cfg(feature = "egui-backend")]
pub struct Program<M: Model> {
    pub(crate) model: M,
    pub(crate) options: ProgramOptions,
    pub(crate) plugins: crate::plugin::PluginRegistry,
    pub(crate) agent: AgentTransport,
    /// What an agent over TCP must present first. See
    /// [`Program::with_agent_auth`].
    pub(crate) agent_auth: Option<crate::agent::AgentAuth>,
    /// Where tasks and senders post messages. Created with the program so a
    /// sender can be taken before the window opens.
    pub(crate) inbox: std::sync::Arc<Inbox<M::Msg>>,
}

/// Where a windowed application listens for an agent.
#[cfg(feature = "egui-backend")]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum AgentTransport {
    None,
    /// JSON Lines on stdin and stdout. See [`Program::with_agent`].
    Stdio,
    /// JSON Lines over TCP at this address. See [`Program::with_agent_tcp`].
    Tcp(String),
}

#[cfg(feature = "egui-backend")]
impl<M: Model + 'static> Program<M> {
    /// Create a new program with the given model.
    pub fn new(model: M) -> Self {
        Self {
            model,
            options: ProgramOptions::default(),
            plugins: crate::plugin::PluginRegistry::new(),
            agent: AgentTransport::None,
            agent_auth: None,
            inbox: Inbox::new(),
        }
    }

    /// A handle that delivers messages to the application from any thread,
    /// for a worker that lives as long as the application does: a socket
    /// reader, a sync loop, a push channel.
    ///
    /// Take it before [`run`](Self::run) and move it into the worker. Each
    /// message reaches `Model::update` at the start of the next frame, and
    /// sending wakes an idle window. `send` returns `false` once the
    /// application has ended. For work that one `update` starts, return
    /// [`Command::Stream`] instead.
    ///
    /// ```no_run
    /// use dewey::prelude::*;
    /// # #[derive(Default)] struct App;
    /// # #[derive(Debug)] enum Msg { Incoming(String) }
    /// # impl Model for App {
    /// #     type Msg = Msg;
    /// #     fn update(&mut self, _: Msg) -> Command<Msg> { Command::None }
    /// #     fn view(&self, _: &mut Frame<'_>) {}
    /// # }
    /// # fn next_message() -> Option<String> { None }
    /// let program = Program::new(App::default());
    /// let tx = program.sender();
    /// std::thread::spawn(move || {
    ///     while let Some(text) = next_message() {
    ///         if !tx.send(Msg::Incoming(text)) {
    ///             break; // the window has closed
    ///         }
    ///     }
    /// });
    /// program.run().unwrap();
    /// ```
    pub fn sender(&self) -> MsgSender<M::Msg> {
        MsgSender::new(std::sync::Arc::clone(&self.inbox))
    }

    /// Copy and paste through `clipboard` instead of the platform's. A test
    /// passes an `Arc<MemoryClipboard>` and keeps a clone to see what was
    /// copied. See [`crate::clipboard`].
    pub fn with_clipboard(
        self,
        clipboard: impl crate::clipboard::ClipboardBackend + 'static,
    ) -> Self {
        self.inbox.set_clipboard(std::sync::Arc::new(clipboard));
        self
    }

    /// Answer open, save and message dialogs with `dialogs` instead of the
    /// platform's. How a test answers a dialog. See [`crate::dialog`].
    pub fn with_dialogs(
        self,
        dialogs: impl crate::dialog::DialogBackend + Send + Sync + 'static,
    ) -> Self {
        self.inbox.set_dialogs(std::sync::Arc::new(dialogs));
        self
    }

    /// Show notifications through `notifications` instead of the platform's.
    /// A test passes an `Arc<NotificationLog>` and keeps a clone to read what
    /// was sent. See [`crate::notification`].
    pub fn with_notifications(
        self,
        notifications: impl crate::notification::NotificationBackend + 'static,
    ) -> Self {
        self.inbox
            .set_notifications(std::sync::Arc::new(notifications));
        self
    }

    /// Answer permission requests with `permissions` instead of the
    /// platform's. How a test plays a user who says no. See
    /// [`crate::permission`].
    pub fn with_permissions(
        self,
        permissions: impl crate::permission::PermissionBackend + 'static,
    ) -> Self {
        self.inbox.set_permissions(std::sync::Arc::new(permissions));
        self
    }

    /// What a tap on a tagged notification means: `handler` is given the
    /// tag, and the message it returns reaches `update` — on whichever
    /// platform reports taps (see [`crate::notification`]). Without one, a
    /// tap only brings the application forward.
    ///
    /// ```no_run
    /// use dewey::notification::Notification;
    /// use dewey::prelude::*;
    ///
    /// # #[derive(Default)] struct Chat { open: Option<String> }
    /// #[derive(Debug)]
    /// enum Msg { Incoming { chat: String }, Open(String) }
    /// impl Model for Chat {
    ///     type Msg = Msg;
    ///     fn update(&mut self, msg: Msg) -> Command<Msg> {
    ///         match msg {
    ///             // Tagged by conversation: a second message replaces the first.
    ///             Msg::Incoming { chat } => {
    ///                 Command::notify(Notification::new("New message").tag(chat))
    ///             }
    ///             Msg::Open(chat) => {
    ///                 self.open = Some(chat.clone());
    ///                 Command::cancel_notification(chat)
    ///             }
    ///         }
    ///     }
    ///     fn view(&self, _: &mut Frame<'_>) {}
    /// }
    /// Program::new(Chat::default())
    ///     .on_notification_tap(Msg::Open)
    ///     .run()
    ///     .unwrap();
    /// ```
    pub fn on_notification_tap(
        self,
        handler: impl Fn(String) -> M::Msg + Send + Sync + 'static,
    ) -> Self {
        self.inbox.set_tap_handler(std::sync::Arc::new(handler));
        self
    }

    /// Open deep links with these schemes as `handler(url)`, the whole URL.
    ///
    /// A link reaches `update` on Android, from the intent that starts the
    /// application or a later one while it runs, and on Windows and Linux,
    /// when the application is started with the link as an argument. The
    /// scheme still has to be registered with the system: on Android
    /// `scripts/mobile.py` does it from `deep_links = [...]` in the package
    /// metadata. See [`crate::deep_link`], which also says what macOS and
    /// iOS lack.
    ///
    /// A web page can send a link: check it before acting on it.
    ///
    /// ```no_run
    /// use dewey::prelude::*;
    ///
    /// # #[derive(Default)] struct Notes;
    /// #[derive(Debug)]
    /// enum Msg { Link(String) }
    /// # impl Model for Notes {
    /// #     type Msg = Msg;
    /// #     fn update(&mut self, _: Msg) -> Command<Msg> { Command::None }
    /// #     fn view(&self, _: &mut Frame<'_>) {}
    /// # }
    /// Program::new(Notes::default())
    ///     .on_deep_link(["notes"], Msg::Link) // notes://note/3
    ///     .run()
    ///     .unwrap();
    /// ```
    pub fn on_deep_link<S: Into<String>>(
        self,
        schemes: impl IntoIterator<Item = S>,
        handler: impl Fn(String) -> M::Msg + Send + Sync + 'static,
    ) -> Self {
        self.inbox.set_link_handler(
            schemes.into_iter().map(Into::into).collect(),
            std::sync::Arc::new(handler),
        );
        self
    }

    /// Serve the agent protocol on stdin/stdout while the window is open.
    ///
    /// Until this existed an application was agent-driven or windowed and
    /// never both: `RpcTransport`, the WebSocket transport and the MCP server
    /// each own the model, and so does `run`. The premise the project is built
    /// on — one application, a person and an agent both using it — held only
    /// if you picked one of them.
    ///
    /// A reader thread parses lines and hands each request to the frame loop,
    /// which answers it between frames with the model it is showing. An agent
    /// therefore sees what is on screen, and an action it takes is drawn on the
    /// next frame.
    #[must_use]
    pub fn with_agent(mut self) -> Self {
        self.agent = AgentTransport::Stdio;
        self
    }

    /// Serve the agent protocol over TCP at `addr` while the window is open.
    ///
    /// The same JSON Lines protocol as [`with_agent`](Self::with_agent), one
    /// connection per agent, answered between frames by the model on screen.
    /// It exists for the hosts that have no stdin an agent can write to — a
    /// phone, above all. With `127.0.0.1:7878` on an Android device or
    /// emulator, `adb forward tcp:7878 tcp:7878` gives an agent on the
    /// development machine the application running on the device.
    ///
    /// **Without [`with_agent_auth`](Self::with_agent_auth), anything that
    /// can reach the address can operate the application.** On a desktop,
    /// loopback is reachable by every local process; on Android it is
    /// reachable by every other application on the device, and the manifest
    /// must grant `INTERNET` for the socket to open at all. Bind to loopback,
    /// require a token, and leave this off in a build you ship.
    #[must_use]
    pub fn with_agent_tcp(mut self, addr: impl Into<String>) -> Self {
        self.agent = AgentTransport::Tcp(addr.into());
        self
    }

    /// Require `auth` before serving an agent over TCP: each connection must
    /// open with `{"auth":"<token>"}`, and one that does not is closed
    /// before any request reaches the model. See [`crate::agent::auth`].
    ///
    /// ```no_run
    /// use dewey::agent::AgentAuth;
    /// use dewey::prelude::*;
    ///
    /// # #[derive(Default)] struct App;
    /// # impl Model for App {
    /// #     type Msg = ();
    /// #     fn update(&mut self, _: ()) -> Command<()> { Command::None }
    /// #     fn view(&self, _: &mut Frame<'_>) {}
    /// # }
    /// let auth = AgentAuth::generate().expect("the OS has a random source");
    /// // Out of band: the terminal that started the application, not a log.
    /// eprintln!("agent token: {}", auth.secret());
    /// Program::new(App)
    ///     .with_agent_tcp("127.0.0.1:7878")
    ///     .with_agent_auth(auth)
    ///     .run()
    ///     .unwrap();
    /// ```
    ///
    /// stdio needs no token, since only the process that started the
    /// application can write to its stdin; this has no effect there.
    #[must_use]
    pub fn with_agent_auth(mut self, auth: crate::agent::AgentAuth) -> Self {
        self.agent_auth = Some(auth);
        self
    }

    /// Override the default program options.
    pub fn with_options(mut self, options: ProgramOptions) -> Self {
        self.options = options;
        self
    }

    /// Register a plugin. Plugins are initialised before the first frame.
    ///
    /// This existed only on `AgpuProgram`, which is the opt-in backend. Under
    /// the default one a plugin could not be registered at all, so `init`,
    /// `on_frame` and `on_shutdown` were never called and a plugin's ontology
    /// registrations never reached an agent.
    pub fn with_plugin(mut self, plugin: impl crate::plugin::Plugin + 'static) -> Self {
        self.plugins.register(plugin);
        self
    }

    /// Check the first frame and exit, without opening a window.
    ///
    /// Renders once through `HeadlessDriver` and reports the strict
    /// diagnostics: widgets that rendered with no id, duplicate ids, empty or
    /// offscreen bounds, text nobody can read, and actions advertised with
    /// nothing wired to any of them. Exits 1 if any of them is an error.
    fn validate_and_exit(mut self) -> ! {
        let mut ontology = OntologyRegistry::new();
        self.model.register_ontology(&mut ontology);
        // Plugins first: one may register the widgets the model then uses, and
        // validating without them reports faults the application does not have.
        let contributions = crate::plugin::initialise(&mut self.plugins, &mut ontology);
        self.model.plugins_ready(&contributions);

        let mut driver = crate::agent::driver::HeadlessDriver::new(
            self.model,
            self.options.width,
            self.options.height,
        );
        *driver.ontology_mut() = ontology;
        let findings = driver.validate_strict();
        let errors = findings
            .iter()
            .filter(|d| d.severity == crate::ontology::Severity::Error)
            .count();
        for finding in &findings {
            println!(
                "{:?} {}: {}",
                finding.severity, finding.code, finding.message
            );
        }
        println!("{} diagnostic(s), {errors} error(s)", findings.len());
        std::process::exit(if errors == 0 { 0 } else { 1 });
    }

    /// Run the application. This blocks until the window closes.
    pub fn run(self) -> Result<(), eframe::Error> {
        // `--dewey-validate` proves the interface is operable and exits,
        // without opening a window.
        //
        // Every example in this repository is a windowed binary, so nothing in
        // CI ever looked at what one of them builds: they were compiled and
        // never run. `tests/examples_validate.rs` reads their source text for
        // two mistakes visible from outside, which is not the same as asking
        // the interface whether it works.
        //
        // It lives here rather than in each example because an application
        // built with this crate wants it for the same reason: a check that the
        // screen it ships is operable, on a machine with no display.
        if std::env::args().any(|a| a == "--dewey-validate") {
            self.validate_and_exit();
        }

        let options = eframe::NativeOptions {
            viewport: {
                // Every field here was already declared on `ProgramOptions` or
                // `WindowConfig` and several never reached the window:
                // `fullscreen` produced a fullscreen window under the agpu
                // backend and was silently dropped under this one.
                let mut viewport = egui::ViewportBuilder::default()
                    .with_inner_size([self.options.width, self.options.height])
                    .with_resizable(self.options.resizable)
                    .with_transparent(self.options.transparent)
                    .with_fullscreen(self.options.fullscreen)
                    .with_decorations(self.options.decorated);
                if self.options.always_on_top {
                    viewport = viewport.with_always_on_top();
                }
                if let Some((x, y)) = self.options.position {
                    viewport = viewport.with_position([x, y]);
                }
                if let Some((w, h)) = self.options.min_size {
                    viewport = viewport.with_min_inner_size([w, h]);
                }
                if let Some((w, h)) = self.options.max_size {
                    viewport = viewport.with_max_inner_size([w, h]);
                }
                viewport
            },
            vsync: self.options.vsync,
            ..Default::default()
        };

        let title = self.model.title().to_string();

        eframe::run_native(
            &title,
            options,
            Box::new(move |cc| {
                Ok(Box::new(DeweyApp::new(
                    self.model,
                    self.options,
                    self.plugins,
                    &self.agent,
                    self.agent_auth,
                    self.inbox,
                    &cc.egui_ctx,
                )))
            }),
        )
    }
}

/// The frame loop every egui-drawn host runs: eframe's on the desktop, and
/// the mobile host's own winit loop on a phone.
///
/// One type, because the alternative is a copy, and in this project the copy
/// nobody could test has always been the one that was wrong.
#[cfg(feature = "egui-backend")]
pub(crate) struct DeweyApp<M: Model> {
    /// The application, held inside the driver that answers agent requests.
    ///
    /// The driver owns the model, the ontology and the protocol's meaning, so
    /// a windowed application and a headless one are answered by the same
    /// code. Every previous attempt to answer requests somewhere else produced
    /// a copy that fell behind: both network transports could read the
    /// interface and change nothing for as long as they had their own loop.
    driver: crate::agent::driver::HeadlessDriver<M>,
    /// Requests waiting to be answered, when [`Program::with_agent`] was used.
    agent_jobs: Option<std::sync::mpsc::Receiver<crate::agent::rpc::AgentJob>>,
    pub(crate) hit_map: crate::event::HitMap,
    /// The keyboard focus ring, rebuilt from the hit map after every frame.
    focus: crate::focus::FocusManager,
    /// Reads a drag out of press, movement and release.
    drag: crate::drag::DragTracker,
    /// The widget a screen reader was last told about.
    ///
    /// Focus is announced on the frame it moves and not on every frame after,
    /// because asking egui for focus repeatedly fights anything else that
    /// wants it.
    announced_focus: Option<String>,
    options: ProgramOptions,
    running: bool,
    last_tick: std::time::Instant,
    /// Whether the window had keyboard focus last frame, so that a change can
    /// be reported as an event. egui exposes focus as state, not an event.
    focused: bool,
    /// The window size last frame, for the same reason.
    last_size: crate::core::Size,
    /// Whether files were hovering last frame, so the hover is reported once
    /// at each end rather than on every frame in between.
    hovering_files: bool,
    /// Whether the ontology tree is also published to the platform
    /// accessibility API. Set once at startup; the tree must then be built
    /// every frame, because a screen reader reads it between agent requests.
    accessibility: bool,
    /// Window operations waiting for a frame to send them on.
    ///
    /// `Model::update` runs without an `egui::Context` — deliberately, so that
    /// an application is not written against one backend — so a command that
    /// moves the window is queued here and flushed when the frame that has a
    /// context comes round.
    pending_viewport: Vec<egui::ViewportCommand>,
    /// What the widgets registered while rendering the last frame.
    ///
    /// A click is hit-tested against `hit_map` and activated through this, so
    /// a `Button::action` fires without the application doing coordinate
    /// arithmetic in `handle_event`. Both are from the previous frame, which
    /// is the frame the user was looking at when they pressed the button.
    pub(crate) handlers: Handlers<M>,
    /// Plugins, initialised before the first frame and ticked on every one.
    plugins: crate::plugin::PluginRegistry,
    /// Whether the plugin shutdown hook has run, so it runs exactly once.
    shut_down: bool,
    /// Events a host produced itself, delivered ahead of egui's on the next
    /// frame. The mobile host reads touches and puts what they mean here.
    pub(crate) injected: Vec<crate::event::Event>,
    /// The edges the application must keep clear of: system bars, a notch.
    /// Zero on the desktop. Set through [`set_insets`](Self::set_insets),
    /// which tells the driver too.
    insets: crate::mobile::Insets,
    /// Whether a focused text field asks for an on-screen keyboard. Only a
    /// host with one sets this; on a desktop it would turn on the platform
    /// IME for every focused field, which nobody asked for.
    pub(crate) soft_keyboard: bool,
    /// Whether focus last moved because of the pointer rather than a key.
    pointer_focus: bool,
}

#[cfg(feature = "egui-backend")]
// `+ 'static`: `Handlers<M>` boxes a message as `dyn Any + Send`, so every
// host that dispatches through it needs the bound. `DeweyApp` is only ever
// constructed for an `M` that eframe already requires to be `'static`.
impl<M: Model + 'static> DeweyApp<M> {
    pub(crate) fn new(
        mut model: M,
        options: ProgramOptions,
        mut plugins: crate::plugin::PluginRegistry,
        agent: &AgentTransport,
        agent_auth: Option<crate::agent::AgentAuth>,
        inbox: std::sync::Arc<Inbox<M::Msg>>,
        ctx: &egui::Context,
    ) -> Self {
        let initial_size = crate::core::Size::new(options.width, options.height);
        let mut ontology = OntologyRegistry::new();
        model.register_ontology(&mut ontology);
        // Before `init`: a plugin registers widgets and capabilities that the
        // model's first command may already depend on.
        let contributions = crate::plugin::initialise(&mut plugins, &mut ontology);
        model.plugins_ready(&contributions);
        let init_cmd = model.init();

        let mut driver = crate::agent::driver::HeadlessDriver::new(
            model,
            initial_size.width,
            initial_size.height,
        );
        *driver.ontology_mut() = ontology;
        // A performance answer says which host measured it: frames timed
        // inside a display loop and frames rendered on demand are different
        // numbers wearing the same units.
        driver.set_host("egui");
        // A message posted while nothing is drawing must still be seen: an
        // idle window with no tick would otherwise hold it until the mouse
        // moved.
        let repaint = ctx.clone();
        inbox.set_waker(move || repaint.request_repaint());
        inbox.provide(Services::native(driver.model().title()));
        inbox.post_launch_link(std::env::args_os().skip(1));
        driver.host_inbox(inbox);

        // The reader thread parses stdin and waits on the frame loop for each
        // answer; it holds no part of the model. It also holds an
        // `egui::Context` so it can wake a window that has nothing to redraw —
        // without that, a request to an idle application is never answered,
        // because `update` only runs when something asks it to.
        let agent_jobs = match agent {
            AgentTransport::None => None,
            AgentTransport::Stdio => {
                let (jobs, receiver) = std::sync::mpsc::channel();
                let ctx = ctx.clone();
                std::thread::spawn(move || {
                    let wake = Box::new(move || ctx.request_repaint());
                    let mut sink = crate::agent::rpc::ChannelSink::new(jobs, wake);
                    if let Err(e) = crate::agent::rpc::serve_stdio(&mut sink) {
                        log::warn!("agent transport stopped: {e}");
                    }
                });
                Some(receiver)
            }
            AgentTransport::Tcp(addr) => {
                let (jobs, receiver) = std::sync::mpsc::channel();
                let ctx = ctx.clone();
                let wake: std::sync::Arc<dyn Fn() + Send + Sync> =
                    std::sync::Arc::new(move || ctx.request_repaint());
                let guarded = agent_auth.is_some();
                match crate::agent::rpc::serve_tcp(addr, agent_auth, jobs, wake) {
                    Ok(bound) if guarded => {
                        log::info!("agent protocol listening on {bound}, token required");
                    }
                    Ok(bound) => log::warn!(
                        "agent protocol listening on {bound} with no token: anything that                          can reach it can operate this window (see Program::with_agent_auth)"
                    ),
                    Err(e) => log::warn!("agent transport could not listen on {addr}: {e}"),
                }
                Some(receiver)
            }
        };

        let mut app = Self {
            driver,
            agent_jobs,
            hit_map: crate::event::HitMap::new(),
            focus: crate::focus::FocusManager::new(),
            drag: crate::drag::DragTracker::new(),
            announced_focus: None,
            options,
            running: true,
            last_tick: std::time::Instant::now(),
            accessibility: cfg!(feature = "accesskit"),
            focused: true,
            last_size: initial_size,
            hovering_files: false,
            pending_viewport: Vec::new(),
            handlers: Handlers::default(),
            plugins,
            shut_down: false,
            injected: Vec::new(),
            insets: crate::mobile::Insets::ZERO,
            soft_keyboard: false,
            pointer_focus: false,
        };
        app.process_command(init_cmd);
        app
    }

    /// Lay out inside `insets` from the next frame, and answer the agent
    /// about the same layout.
    pub(crate) fn set_insets(&mut self, insets: crate::mobile::Insets) {
        self.insets = insets;
        self.driver.set_insets(insets);
    }

    /// The insets the application is laid out inside.
    pub(crate) fn insets(&self) -> crate::mobile::Insets {
        self.insets
    }

    /// Whether the application is still running. A host ends its loop when
    /// this goes false.
    pub(crate) fn is_running(&self) -> bool {
        self.running
    }

    /// Stop the application, running the plugin shutdown hook.
    pub(crate) fn quit(&mut self) {
        self.running = false;
        self.shutdown();
    }

    /// The model, for a host that needs to read it.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn model(&self) -> &M {
        self.driver.model()
    }

    /// Hand a [`MobileEvent`](crate::mobile::MobileEvent) to the model, and
    /// apply the default if it did not take it.
    ///
    /// Returns whether the model consumed it. The headless driver does the
    /// same through [`HeadlessDriver::deliver_mobile`](crate::agent::driver::HeadlessDriver::deliver_mobile),
    /// and both consult [`crate::mobile::default_action`] for what happens
    /// otherwise.
    pub(crate) fn deliver_mobile(&mut self, event: crate::mobile::MobileEvent) -> bool {
        if let Some(msg) = self.driver.model().handle_mobile(event) {
            let cmd = self.driver.update_model(msg);
            self.process_command(cmd);
            return true;
        }
        match crate::mobile::default_action(event) {
            Some(crate::mobile::DefaultAction::Quit) => self.quit(),
            None => {}
        }
        false
    }

    /// Where the focused widget is, if it takes typed text.
    pub(crate) fn text_focus(&self) -> Option<Rect> {
        let id = self.focus.focused_id()?;
        if !self.handlers.accepts_text(id) {
            return None;
        }
        self.hit_map.bounds_of(id)
    }

    /// Answer every agent request the transport thread has queued.
    ///
    /// Non-blocking: whatever has arrived is answered, and the frame carries
    /// on. The reader thread is the one that waits.
    fn answer_agent_jobs(&mut self) {
        let Some(jobs) = self.agent_jobs.as_ref() else {
            return;
        };
        // Collected first: `answer_job` needs the driver mutably, and the
        // receiver lives beside it in `self`.
        let waiting: Vec<_> = jobs.try_iter().collect();
        for job in waiting {
            crate::agent::rpc::answer_job(job, &mut self.driver);
        }
        if !self.driver.is_running() {
            self.running = false;
        }
    }

    /// Run the plugin shutdown hook once, however the application is ending.
    ///
    /// `eframe::App::on_exit` would be the obvious place, and its signature
    /// gains a `glow::Context` parameter when anything in the dependency graph
    /// enables eframe's `glow` feature — as `benches/scaffold` does through
    /// egui — so implementing it breaks the build for a downstream crate and
    /// not for this one.
    fn shutdown(&mut self) {
        if !self.shut_down {
            self.shut_down = true;
            self.plugins.on_shutdown();
        }
    }

    fn process_command(&mut self, cmd: Command<M::Msg>) {
        // Tasks, in the one implementation every host shares.
        let Some(cmd) = self.driver.inbox().start(cmd) else {
            return;
        };
        match cmd {
            Command::None => {}
            Command::Quit => {
                self.running = false;
                self.driver.inbox().close();
            }
            Command::Batch(cmds) => {
                for c in cmds {
                    self.process_command(c);
                }
            }
            Command::Message(msg) => {
                let cmd = self.driver.update_model(msg);
                self.process_command(cmd);
            }
            Command::SetTickRate(duration) => {
                // The comment here said "handled by egui's repaint
                // scheduling", and egui schedules from `options.tick_rate`,
                // which nothing updated — so a model asking to tick faster
                // was answered on agpu and ignored on the backend
                // `Program::run` uses.
                self.options.tick_rate = Some(duration);
            }
            Command::ExportOntology => {
                self.driver.reregister_ontology();
            }
            Command::AgentAction {
                agent_id,
                action,
                params,
            } => {
                // This arm was a `log::debug!` and nothing else — the same
                // line, in the same shape, as the one that made the stdio and
                // WebSocket transports unable to act. A model returning this
                // command reached its own widget under agpu and reached
                // nothing here.
                if let Some(cmd) =
                    self.handlers
                        .apply(&agent_id, &action, &params, self.driver.model_mut())
                {
                    self.process_command(cmd);
                    return;
                }
                // On demand: refresh the tree just before it is read, so the
                // frame loop never pays for it.
                if self.options.ontology == OntologyMode::OnDemand {
                    let area = self.insets.apply(Rect::new(
                        0.0,
                        0.0,
                        self.last_size.width,
                        self.last_size.height,
                    ));
                    let tree = build_ontology_tree(self.driver.model(), area);
                    self.driver.ontology_mut().set_tree(tree);
                }
                if let Some(node) = self.driver.ontology().find_node(&agent_id) {
                    if let Err(e) = self.driver.ontology().validate_action_params(
                        &node.widget_type,
                        &action,
                        &params,
                    ) {
                        log::warn!("AgentAction validation failed for {agent_id}.{action}: {e}");
                        return;
                    }
                }
                log::debug!("AgentAction: {agent_id}.{action}({params})");
            }
            Command::SetWindowVisible(visible) => {
                self.pending_viewport
                    .push(egui::ViewportCommand::Visible(visible));
            }
            Command::FocusWindow => {
                self.pending_viewport
                    .push(egui::ViewportCommand::Visible(true));
                self.pending_viewport.push(egui::ViewportCommand::Focus);
            }
            Command::MinimiseWindow => {
                self.pending_viewport
                    .push(egui::ViewportCommand::Minimized(true));
            }
            Command::SetWindowPosition { x, y } => {
                self.pending_viewport
                    .push(egui::ViewportCommand::OuterPosition(egui::pos2(x, y)));
            }
            Command::SetWindowSize { width, height } => {
                self.pending_viewport
                    .push(egui::ViewportCommand::InnerSize(egui::vec2(width, height)));
            }
            Command::SetAlwaysOnTop(on) => {
                self.pending_viewport
                    .push(egui::ViewportCommand::WindowLevel(if on {
                        egui::WindowLevel::AlwaysOnTop
                    } else {
                        egui::WindowLevel::Normal
                    }));
            }
            Command::SetFullscreen(on) => {
                self.pending_viewport
                    .push(egui::ViewportCommand::Fullscreen(on));
            }
            Command::SetWindowTitle(title) => {
                self.pending_viewport
                    .push(egui::ViewportCommand::Title(title));
            }
            Command::Task(_)
            | Command::TaskWithTimeout { .. }
            | Command::TaskCancellable { .. }
            | Command::Stream(_)
            | Command::WriteClipboard(_)
            | Command::ReadClipboard(_)
            | Command::OpenFile { .. }
            | Command::SaveFile { .. }
            | Command::ShowMessage { .. }
            | Command::Notify(_)
            | Command::CancelNotification(_)
            | Command::RequestPermission { .. } => unreachable!("carried out by the inbox above"),
        }
    }
}

#[cfg(feature = "egui-backend")]
impl<M: Model + 'static> eframe::App for DeweyApp<M> {
    fn update(&mut self, ctx: &egui::Context, _eframe: &mut eframe::Frame) {
        self.frame(ctx);
    }
}

#[cfg(feature = "egui-backend")]
impl<M: Model + 'static> DeweyApp<M> {
    /// One frame: answer the agent, deliver input, render, publish.
    ///
    /// eframe calls this through `eframe::App::update`, and the mobile host
    /// calls it from its own winit loop inside `egui::Context::run`. A test
    /// can call it the same way with no window at all, which is how the
    /// mobile behaviour is checked without a phone.
    pub(crate) fn frame(&mut self, ctx: &egui::Context) {
        // Before the running check: a model that hid its window still expects
        // the hide to happen.
        for cmd in self.pending_viewport.drain(..) {
            ctx.send_viewport_cmd(cmd);
        }

        if !self.running {
            self.shutdown();
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }

        self.plugins.on_frame();

        // What tasks and senders posted since the last frame, oldest first,
        // ahead of the agent and of input: it happened before either.
        for msg in self.driver.take_posted() {
            let cmd = self.driver.update_model(msg);
            self.process_command(cmd);
        }

        // Answer whatever the agent transport has waiting, with the model as
        // it is now. Before rendering, so an action taken here is drawn on
        // this frame rather than the next one.
        self.answer_agent_jobs();

        // What the host read itself — touches, on a phone — goes first: it
        // happened before anything egui collected this frame. Then egui's.
        let mut events = std::mem::take(&mut self.injected);
        events.extend(convert_egui_events(ctx));
        let mut events = coalesce_scrolls(events);

        // Files hovering over the window are republished every frame for as
        // long as the pointer is over it. The events are the hover starting
        // and the hover ending, not sixty a second saying it is still there.
        let hovering: Vec<String> = ctx.input(|i| {
            i.raw
                .hovered_files
                .iter()
                .filter_map(|f| f.path.as_ref())
                .map(|p| p.to_string_lossy().into_owned())
                .collect()
        });
        if !hovering.is_empty() && !self.hovering_files {
            self.hovering_files = true;
            events.push(crate::event::Event::FileHover(hovering));
        } else if hovering.is_empty() && self.hovering_files {
            self.hovering_files = false;
            // A drop ends the hover by landing; anything else cancels it.
            if !events
                .iter()
                .any(|e| matches!(e, crate::event::Event::FileDrop(_)))
            {
                events.push(crate::event::Event::FileHoverCancelled);
            }
        }

        // Size and focus are both state that egui reports every frame, and an
        // application wants to hear about the change. Emitting on every frame
        // instead would put a resize event in front of the model sixty times a
        // second while nothing moved.
        let size = ctx.input(|i| i.screen_rect());
        let size = crate::core::Size::new(size.width(), size.height());
        if (size.width - self.last_size.width).abs() > f32::EPSILON
            || (size.height - self.last_size.height).abs() > f32::EPSILON
        {
            self.last_size = size;
            // Everything the driver reports to an agent is measured against
            // its own window size, so a real resize has to reach it or an
            // agent is answered about a window that no longer exists.
            self.driver.set_window_size(size);
            events.push(crate::event::Event::Resize(size));
        }

        // Focus is state rather than an event: egui reports where it is, and
        // the change is what an application wants to hear about.
        let focused = ctx.input(|i| i.viewport().focused.unwrap_or(true));
        if focused != self.focused {
            self.focused = focused;
            events.push(if focused {
                crate::event::Event::FocusGained
            } else {
                crate::event::Event::FocusLost
            });
        }

        for event in events {
            // The window closing is the end of the application whether or not
            // the model turns it into a `Quit`; a plugin that holds a file
            // handle should hear about it either way.
            if matches!(event, crate::event::Event::CloseRequested) {
                self.shutdown();
            }
            // A click goes to whatever the hit map says is under it. This
            // backend converted the click into an `Event::Mouse`, handed it to
            // `handle_event` and stopped: it never hit-tested and held no
            // handlers, so `Button::action` — the wiring the README's quick
            // start is built on — did nothing under the backend `Program::run`
            // actually uses. It worked headless and under agpu, so every test
            // passed.
            if let crate::event::Event::Mouse(m) = &event {
                let hit = self.hit_map.hit_test(m.position).map(str::to_owned);
                let handlers = &self.handlers;
                let drags = self
                    .drag
                    .handle(m, hit.as_deref(), |id, at| handlers.drag_payload(id, at));
                for drag in drags {
                    if let Some(msg) = self
                        .driver
                        .model()
                        .handle_event(crate::event::Event::DragDrop(drag))
                    {
                        let cmd = self.driver.update_model(msg);
                        self.process_command(cmd);
                    }
                }
                if let crate::event::MouseEventKind::Scroll { delta_x, delta_y } = m.kind {
                    if let Some(cmd) = self.handlers.apply_scroll_under(
                        &self.hit_map,
                        m.position,
                        delta_x,
                        delta_y,
                        self.driver.model_mut(),
                    ) {
                        self.process_command(cmd);
                    }
                }
                if m.is_primary_click() {
                    if let Some(id) = self.hit_map.hit_test(m.position).map(str::to_owned) {
                        // Clicking a widget focuses it, so a keyboard user
                        // continues from where the pointer left off.
                        self.focus.focus_on(&id);
                        self.pointer_focus = true;
                        if let Some(cmd) = self.handlers.apply_primary_at(
                            &id,
                            Some(m.position),
                            self.driver.model_mut(),
                        ) {
                            self.process_command(cmd);
                        }
                    } else if self.soft_keyboard {
                        // A tap on nothing puts the keyboard away, which is
                        // what a phone does. A desktop keeps focus where it
                        // was, as it always has.
                        self.focus.blur();
                    }
                }
            }
            // Tab, Shift+Tab, Enter and Space, through the one implementation
            // every host shares. The event is still delivered to the model
            // afterwards, so an application that wants Tab for something of its
            // own still receives it.
            if let crate::event::Event::Key(k) = &event {
                if k.kind == crate::event::KeyEventKind::Press {
                    let action = crate::focus::handle_key(k, &mut self.focus);
                    if action != crate::focus::FocusAction::Ignored {
                        self.pointer_focus = false;
                    }
                    if let crate::focus::FocusAction::Activate(id) = action {
                        if let Some(cmd) =
                            self.handlers
                                .apply_primary_at(&id, None, self.driver.model_mut())
                        {
                            self.process_command(cmd);
                        }
                    }
                }
            }
            if let Some(msg) = self.driver.model().handle_event(event) {
                let cmd = self.driver.update_model(msg);
                self.process_command(cmd);
            }
        }

        // Emit tick events at the configured rate
        if let Some(tick_rate) = self.options.tick_rate {
            if self.last_tick.elapsed() >= tick_rate {
                self.last_tick = std::time::Instant::now();
                if let Some(msg) = self.driver.model().handle_event(crate::event::Event::Tick) {
                    let cmd = self.driver.update_model(msg);
                    self.process_command(cmd);
                }
            }
        }

        // Render
        self.hit_map.clear();
        let available = ctx.available_rect();
        // Inside the safe area: on a phone, the status bar, the navigation
        // bar and a notch are drawn over the window, and a button under one
        // of them can be seen and not pressed.
        let area = self.insets.apply(Rect::new(
            available.min.x,
            available.min.y,
            available.width(),
            available.height(),
        ));

        // `Frame::new` builds the ontology unconditionally, so this backend
        // was paying for a tree on every frame regardless of `OntologyMode` —
        // the option is documented as defaulting to `OnDemand` and the agpu
        // backend honours it. Screen-reader support needs the tree every
        // frame, so accessibility forces it back on.
        let build_tree = self.options.ontology == OntologyMode::EveryFrame || self.accessibility;

        // Where the pointer is, so a widget can ask whether it is hovered
        // instead of the application computing it from raw events. egui
        // reports this as state rather than as an event, which is what a
        // hover is.
        let pointer = ctx
            .input(|i| i.pointer.latest_pos())
            .map(|p| crate::core::Position::new(p.x, p.y));

        // The closure borrows `self.hit_map` through the frame, so what the
        // widgets registered comes out here and is stored after it returns.
        let mut handlers = Handlers::default();
        // The closure borrows `self.hit_map` through the frame, so the ring is
        // rebuilt on a value moved out of `self` and put back after.
        let mut focus = std::mem::take(&mut self.focus);
        // A screen reader announces the focused node and nothing else, so the
        // ring having moved is the thing it has to be told.
        let newly_focused = match focus.focused_id() {
            Some(id) if self.announced_focus.as_deref() != Some(id) => Some(id.to_string()),
            _ => None,
        };
        match (&newly_focused, focus.focused_id()) {
            (Some(id), _) => self.announced_focus = Some(id.clone()),
            // Focus left the interface — because the widget holding it stopped
            // rendering, say. Forgetting is what lets the same widget be
            // announced again if it comes back.
            (None, None) => self.announced_focus = None,
            (None, Some(_)) => {}
        }
        // The frame the profiler measures is this closure: `Model::view` plus
        // the painting it drove. The update half was timed as it happened and
        // is folded in by `begin_frame`.
        self.driver.begin_frame();
        let started = std::time::Instant::now();
        let mut widgets = build_tree.then_some(0usize);
        egui::CentralPanel::default().show(ctx, |ui| {
            let mut egui_painter = crate::backend::egui_backend::EguiPainter::new(ctx);
            let mut frame =
                Frame::with_ontology(area, &mut self.hit_map, &mut egui_painter, build_tree)
                    .with_pointer(pointer);
            render(self.driver.model(), &mut frame);
            // Render order is tab order, and a widget registers a hitbox
            // exactly when it is interactive and addressable.
            focus.rebuild(frame.hit_map.focusables());
            // A touchscreen draws no ring around what a finger tapped; one
            // appears when a hardware keyboard moves focus, as on Android and
            // iOS. A desktop draws it either way, as it always has.
            if !(self.soft_keyboard && self.pointer_focus) {
                crate::focus::draw_ring(&mut frame, &focus);
            }
            handlers = Handlers::take_from(&mut frame);

            // Collect UI tree
            let nodes = frame.take_nodes();
            if widgets.is_some() {
                widgets = Some(nodes.iter().map(crate::agent::driver::count_nodes).sum());
            }
            if !nodes.is_empty() {
                let root =
                    crate::ontology::UiNode::new("root", crate::ontology::SemanticRole::Container);
                let mut root = root;
                root.children = nodes;
                self.driver
                    .ontology_mut()
                    .set_tree(crate::ontology::UiTree::new(root));
            }

            #[cfg(feature = "accesskit")]
            if self.accessibility {
                if let Some(tree) = self.driver.ontology().tree() {
                    crate::accesskit_bridge::publish(ui, tree, newly_focused.as_deref());
                }
            }
            let _ = ui;
        });
        self.driver.end_frame(started.elapsed(), widgets);
        self.handlers = handlers;
        self.focus = focus;

        // Raise the on-screen keyboard while a text field has focus, and
        // lower it when nothing that takes text does. egui asks for one only
        // for its own `TextEdit`, which no Dewey widget is, so on a phone a
        // `TextInput` could be focused and never typed into. Setting the IME
        // output is how egui-winit is told; it calls `set_ime_allowed`, which
        // is what shows the keyboard on Android and iOS.
        if self.soft_keyboard {
            if let Some(rect) = self.text_focus() {
                let r = egui::Rect::from_min_size(
                    egui::pos2(rect.x, rect.y),
                    egui::vec2(rect.width, rect.height),
                );
                ctx.output_mut(|o| {
                    o.ime = Some(egui::output::IMEOutput {
                        rect: r,
                        cursor_rect: r,
                    });
                });
            }
        }

        // Schedule next repaint at the tick rate to avoid overwhelming the swapchain
        if let Some(tick_rate) = self.options.tick_rate {
            ctx.request_repaint_after(tick_rate);
        }
    }
}

/// Merge wheel turns that arrive together at the same point into one.
///
/// A widget maps a turn to an absolute destination from the offset it had when
/// it was drawn, so two turns delivered between the same two frames both start
/// from that offset and the second lands where the first did: the content
/// moves once. A finger reports movement faster than a phone redraws, so on
/// touch this halved every scroll, and a fast wheel lost turns the same way.
/// Summed, the widget sees the whole movement once.
#[cfg(feature = "egui-backend")]
fn coalesce_scrolls(events: Vec<crate::event::Event>) -> Vec<crate::event::Event> {
    use crate::event::{Event, MouseEventKind};
    let mut out: Vec<Event> = Vec::with_capacity(events.len());
    for event in events {
        if let Event::Mouse(m) = &event {
            if let MouseEventKind::Scroll { delta_x, delta_y } = m.kind {
                if let Some(Event::Mouse(last)) = out.last_mut() {
                    if let MouseEventKind::Scroll {
                        delta_x: lx,
                        delta_y: ly,
                    } = &mut last.kind
                    {
                        if last.position == m.position && last.modifiers == m.modifiers {
                            *lx += delta_x;
                            *ly += delta_y;
                            continue;
                        }
                    }
                }
            }
        }
        out.push(event);
    }
    out
}

/// Convert egui input events to Dewey events.
#[cfg(feature = "egui-backend")]
fn convert_egui_events(ctx: &egui::Context) -> Vec<crate::event::Event> {
    let mut events = Vec::new();
    let input = ctx.input(|i| i.clone());

    // Files dragged onto the window. egui collects these outside its event
    // stream, so a backend that only walks `input.events` never sees them —
    // which is why the default backend delivered none of this while the agpu
    // one delivered all of it.
    //
    // These are the same three events agpu emits, not a second way of saying
    // the same thing: an application must not have to ask which backend it is
    // running on to know which event a dropped file arrives as.
    // A drop is a single moment, so it belongs here. The hover around it is a
    // state that egui republishes every frame, and is handled where the last
    // frame is remembered.
    if !input.raw.dropped_files.is_empty() {
        let dropped: Vec<String> = input
            .raw
            .dropped_files
            .iter()
            .filter_map(|f| f.path.as_ref())
            .map(|p| p.to_string_lossy().into_owned())
            .collect();
        if !dropped.is_empty() {
            events.push(crate::event::Event::FileDrop(dropped));
        }
    }

    for event in &input.events {
        match event {
            egui::Event::Key {
                key,
                pressed,
                modifiers,
                ..
            } => {
                if let Some(code) = convert_egui_key(*key) {
                    let mut mods = crate::event::KeyModifiers::empty();
                    if modifiers.shift {
                        mods |= crate::event::KeyModifiers::SHIFT;
                    }
                    if modifiers.ctrl || modifiers.command {
                        mods |= crate::event::KeyModifiers::CONTROL;
                    }
                    if modifiers.alt {
                        mods |= crate::event::KeyModifiers::ALT;
                    }
                    let kind = if *pressed {
                        crate::event::KeyEventKind::Press
                    } else {
                        crate::event::KeyEventKind::Release
                    };
                    events.push(crate::event::Event::Key(crate::event::KeyEvent {
                        code,
                        modifiers: mods,
                        kind,
                    }));
                }
            }
            egui::Event::Text(text) => {
                events.push(crate::event::Event::TextInput(text.clone()));
            }
            // An on-screen keyboard, and an input method composing characters
            // on any platform, delivers text as a commit rather than as key
            // presses. Only committed text is text; a preedit is a proposal.
            egui::Event::Ime(egui::ImeEvent::Commit(text)) if !text.is_empty() => {
                events.push(crate::event::Event::TextInput(text.clone()));
            }
            egui::Event::PointerButton {
                pos,
                button,
                pressed,
                modifiers,
            } => {
                let btn = match button {
                    egui::PointerButton::Primary => crate::event::MouseButton::Left,
                    egui::PointerButton::Secondary => crate::event::MouseButton::Right,
                    egui::PointerButton::Middle => crate::event::MouseButton::Middle,
                    _ => crate::event::MouseButton::Left,
                };
                let mut mods = crate::event::KeyModifiers::empty();
                if modifiers.shift {
                    mods |= crate::event::KeyModifiers::SHIFT;
                }
                if modifiers.ctrl || modifiers.command {
                    mods |= crate::event::KeyModifiers::CONTROL;
                }
                if modifiers.alt {
                    mods |= crate::event::KeyModifiers::ALT;
                }
                let kind = if *pressed {
                    crate::event::MouseEventKind::Click(btn)
                } else {
                    crate::event::MouseEventKind::Release(btn)
                };
                events.push(crate::event::Event::Mouse(crate::event::MouseEvent {
                    kind,
                    position: crate::core::Position::new(pos.x, pos.y),
                    modifiers: mods,
                }));
            }
            egui::Event::PointerMoved(pos) => {
                events.push(crate::event::Event::Mouse(crate::event::MouseEvent {
                    kind: crate::event::MouseEventKind::Move,
                    position: crate::core::Position::new(pos.x, pos.y),
                    modifiers: crate::event::KeyModifiers::empty(),
                }));
            }
            egui::Event::MouseWheel { delta, .. } => {
                // Where the pointer is. This was `Position::ZERO`, and every
                // host hit-tests a turn to find what it scrolls — so under
                // this backend the wheel scrolled whatever was in the window's
                // top-left corner, and nothing if that was not scrollable.
                let at = input
                    .pointer
                    .latest_pos()
                    .map_or(crate::core::Position::ZERO, |p| {
                        crate::core::Position::new(p.x, p.y)
                    });
                events.push(crate::event::Event::Mouse(crate::event::MouseEvent {
                    kind: crate::event::MouseEventKind::Scroll {
                        delta_x: delta.x,
                        delta_y: delta.y,
                    },
                    position: at,
                    modifiers: crate::event::KeyModifiers::empty(),
                }));
            }
            _ => {}
        }
    }

    if input.viewport().close_requested() {
        events.push(crate::event::Event::CloseRequested);
    }

    events
}

/// Convert egui key to Dewey KeyCode.
#[cfg(feature = "egui-backend")]
fn convert_egui_key(key: egui::Key) -> Option<crate::event::KeyCode> {
    use crate::event::KeyCode;
    Some(match key {
        egui::Key::ArrowDown => KeyCode::Down,
        egui::Key::ArrowLeft => KeyCode::Left,
        egui::Key::ArrowRight => KeyCode::Right,
        egui::Key::ArrowUp => KeyCode::Up,
        egui::Key::Escape => KeyCode::Esc,
        egui::Key::Tab => KeyCode::Tab,
        egui::Key::Backspace => KeyCode::Backspace,
        egui::Key::Enter => KeyCode::Enter,
        egui::Key::Space => KeyCode::Char(' '),
        egui::Key::Insert => KeyCode::Insert,
        egui::Key::Delete => KeyCode::Delete,
        egui::Key::Home => KeyCode::Home,
        egui::Key::End => KeyCode::End,
        egui::Key::PageUp => KeyCode::PageUp,
        egui::Key::PageDown => KeyCode::PageDown,
        egui::Key::F1 => KeyCode::F(1),
        egui::Key::F2 => KeyCode::F(2),
        egui::Key::F3 => KeyCode::F(3),
        egui::Key::F4 => KeyCode::F(4),
        egui::Key::F5 => KeyCode::F(5),
        egui::Key::F6 => KeyCode::F(6),
        egui::Key::F7 => KeyCode::F(7),
        egui::Key::F8 => KeyCode::F(8),
        egui::Key::F9 => KeyCode::F(9),
        egui::Key::F10 => KeyCode::F(10),
        egui::Key::F11 => KeyCode::F(11),
        egui::Key::F12 => KeyCode::F(12),
        egui::Key::A => KeyCode::Char('a'),
        egui::Key::B => KeyCode::Char('b'),
        egui::Key::C => KeyCode::Char('c'),
        egui::Key::D => KeyCode::Char('d'),
        egui::Key::E => KeyCode::Char('e'),
        egui::Key::F => KeyCode::Char('f'),
        egui::Key::G => KeyCode::Char('g'),
        egui::Key::H => KeyCode::Char('h'),
        egui::Key::I => KeyCode::Char('i'),
        egui::Key::J => KeyCode::Char('j'),
        egui::Key::K => KeyCode::Char('k'),
        egui::Key::L => KeyCode::Char('l'),
        egui::Key::M => KeyCode::Char('m'),
        egui::Key::N => KeyCode::Char('n'),
        egui::Key::O => KeyCode::Char('o'),
        egui::Key::P => KeyCode::Char('p'),
        egui::Key::Q => KeyCode::Char('q'),
        egui::Key::R => KeyCode::Char('r'),
        egui::Key::S => KeyCode::Char('s'),
        egui::Key::T => KeyCode::Char('t'),
        egui::Key::U => KeyCode::Char('u'),
        egui::Key::V => KeyCode::Char('v'),
        egui::Key::W => KeyCode::Char('w'),
        egui::Key::X => KeyCode::Char('x'),
        egui::Key::Y => KeyCode::Char('y'),
        egui::Key::Z => KeyCode::Char('z'),
        egui::Key::Num0 => KeyCode::Char('0'),
        egui::Key::Num1 => KeyCode::Char('1'),
        egui::Key::Num2 => KeyCode::Char('2'),
        egui::Key::Num3 => KeyCode::Char('3'),
        egui::Key::Num4 => KeyCode::Char('4'),
        egui::Key::Num5 => KeyCode::Char('5'),
        egui::Key::Num6 => KeyCode::Char('6'),
        egui::Key::Num7 => KeyCode::Char('7'),
        egui::Key::Num8 => KeyCode::Char('8'),
        egui::Key::Num9 => KeyCode::Char('9'),
        _ => return None,
    })
}
