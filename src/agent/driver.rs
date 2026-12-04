//! Headless agent driver: run a Dewey app without a visible window.
//!
//! Uses an offscreen renderer for programmatic control. This enables:
//! - Automated testing of Dewey apps
//! - Agent-only operation (no human at the screen)
//! - CI/CD pipeline integration

use crate::ontology::OntologyRegistry;
use crate::runtime::{Command, Frame, Model, MsgSender};

use super::protocol::{AgentRequest, AgentResponse, RequestEnvelope};
use super::session::AgentSession;

/// A node and everything under it.
pub(crate) fn count_nodes(node: &crate::ontology::UiNode) -> usize {
    1 + node.children.iter().map(count_nodes).sum::<usize>()
}

/// Run a Dewey application headlessly, driven entirely by agent protocol messages.
pub struct HeadlessDriver<M: Model> {
    model: M,
    session: AgentSession,
    ontology: OntologyRegistry,
    running: bool,
    window_size: crate::core::Size,
    /// The edges kept clear for system bars on a phone. Zero elsewhere.
    insets: crate::mobile::Insets,
    hit_map: crate::event::HitMap,
    /// The keyboard focus ring, rebuilt from the hit map after every render.
    focus: crate::focus::FocusManager,
    /// Changes registered by widgets during the last render.
    handlers: crate::runtime::Handlers<M>,
    /// Interactive widgets that rendered without an id in the last frame.
    unaddressable: Vec<&'static str>,
    /// Bumped whenever a request could have changed the model. An agent that
    /// passes the version it last saw is told `unchanged` rather than being
    /// sent an identical tree.
    version: u64,
    /// The version the last state diff was taken at, so a subscribed session
    /// re-renders once per change rather than once per request.
    diffed_version: u64,
    /// Whether the quit has already been announced, so it is sent once.
    announced_quit: bool,
    /// Frame timings, so an agent can ask what its interface costs.
    ///
    /// The profiler was written, driven by the opt-in agpu backend alone, and
    /// read by nothing — the same shape as every other defect in this crate's
    /// history. It is driven here and by the default backend, and
    /// `get_performance` is what reads it.
    profiler: crate::profiling::Profiler,
    /// `Model::update` time measured since the last frame was rendered.
    ///
    /// An update happens while a request is being answered and the render
    /// happens after it, so the two halves of a frame cannot be bracketed
    /// together. This carries the first half into the frame it belongs to.
    pending_update: std::time::Duration,
    /// Whether the last frame counted its widgets. See [`end_frame`].
    ///
    /// [`end_frame`]: Self::end_frame
    widget_count_known: bool,
    /// The last place the pointer was told to be, so a widget can ask whether
    /// it is hovered without the application doing the arithmetic.
    pointer: Option<crate::core::Position>,
    /// Reads a drag out of press, movement and release. `Event::DragDrop` was
    /// deliverable by no host at all before this.
    drag: crate::drag::DragTracker,
    /// Window commands the application asked for, which this driver cannot
    /// carry out. See [`window_requests`](Self::window_requests).
    window_requests: Vec<&'static str>,
    /// Which host is driving. Reported with a performance answer, because
    /// frame cost measured without a display loop is a different number from
    /// frame cost measured with one, and an agent cannot tell them apart.
    host: &'static str,
    /// What the last render actually drew.
    ///
    /// Structure cannot show that a label is painted white on white; the draw
    /// commands can. Kept from the render `validate` already performs, so the
    /// contrast check costs a pass over a list rather than a second frame.
    painted: Vec<crate::backend::test::RenderOp>,
    /// Messages posted by tasks and [`MsgSender`]s, waiting for `update`.
    /// Closed when the driver is dropped.
    inbox: crate::runtime::OwnedInbox<M::Msg>,
    /// Whether requests deliver posted messages. False when a windowed host
    /// owns the inbox: it delivers them itself, so their commands reach its
    /// own `process_command`, where a window command is carried out rather
    /// than recorded.
    delivers_posted: bool,
}

impl<M: Model + 'static> HeadlessDriver<M> {
    /// Create a new headless driver with the given model and virtual window size.
    pub fn new(model: M, width: f32, height: f32) -> Self {
        let mut ontology = OntologyRegistry::new();
        model.register_ontology(&mut ontology);

        Self {
            model,
            session: AgentSession::new(),
            ontology,
            running: true,
            window_size: crate::core::Size::new(width, height),
            insets: crate::mobile::Insets::ZERO,
            hit_map: crate::event::HitMap::new(),
            focus: crate::focus::FocusManager::new(),
            handlers: crate::runtime::Handlers::default(),
            unaddressable: Vec::new(),
            version: 0,
            diffed_version: 0,
            announced_quit: false,
            profiler: crate::profiling::Profiler::default(),
            pending_update: std::time::Duration::ZERO,
            widget_count_known: true,
            pointer: None,
            drag: crate::drag::DragTracker::new(),
            window_requests: Vec::new(),
            host: "headless",
            painted: Vec::new(),
            inbox: {
                let inbox = crate::runtime::Inbox::new();
                inbox.provide(crate::runtime::Services::headless());
                crate::runtime::OwnedInbox::new(inbox)
            },
            delivers_posted: true,
        }
    }

    /// Copy and paste through `clipboard`. The driver starts with a
    /// [`MemoryClipboard`](crate::clipboard::MemoryClipboard) of its own, so
    /// a test never touches the clipboard of the machine running it; pass an
    /// `Arc` of one and keep a clone to look at what was copied.
    pub fn with_clipboard(
        self,
        clipboard: impl crate::clipboard::ClipboardBackend + 'static,
    ) -> Self {
        self.inbox.set_clipboard(std::sync::Arc::new(clipboard));
        self
    }

    /// Show notifications through `notifications`. The driver starts with a
    /// [`NotificationLog`](crate::notification::NotificationLog) of its own,
    /// which shows nothing; pass an `Arc` of one and keep a clone to read
    /// what was sent.
    pub fn with_notifications(
        self,
        notifications: impl crate::notification::NotificationBackend + 'static,
    ) -> Self {
        self.inbox
            .set_notifications(std::sync::Arc::new(notifications));
        self
    }

    /// Answer permission requests with `permissions`. The driver starts
    /// with [`ScriptedPermissions`](crate::permission::ScriptedPermissions),
    /// which grants everything; pass an `Arc` of one and keep a clone to
    /// change answers or read what was asked.
    pub fn with_permissions(
        self,
        permissions: impl crate::permission::PermissionBackend + 'static,
    ) -> Self {
        self.inbox.set_permissions(std::sync::Arc::new(permissions));
        self
    }

    /// The same as [`Program::on_notification_tap`](crate::runtime::Program::on_notification_tap).
    pub fn on_notification_tap(
        self,
        handler: impl Fn(String) -> M::Msg + Send + Sync + 'static,
    ) -> Self {
        self.inbox.set_tap_handler(std::sync::Arc::new(handler));
        self
    }

    /// Tap the notification tagged `tag`, as a user would: the message
    /// [`on_notification_tap`](Self::on_notification_tap) makes of it reaches
    /// `update` now. Returns whether there was a handler to make one.
    ///
    /// It does not check that such a notification was sent;
    /// [`NotificationLog::showing`](crate::notification::NotificationLog::showing)
    /// says what a user could have tapped.
    pub fn tap_notification(&mut self, tag: impl Into<String>) -> bool {
        match self.inbox.tap_message(tag.into()) {
            Some(msg) => {
                self.version = self.version.wrapping_add(1);
                let cmd = self.update_model(msg);
                self.process_command(cmd);
                true
            }
            None => false,
        }
    }

    /// The same as [`Program::on_deep_link`](crate::runtime::Program::on_deep_link).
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

    /// Open `url` as the platform would hand it over: the message
    /// [`on_deep_link`](Self::on_deep_link) makes of it reaches `update` now.
    /// Returns whether it did — false with no handler, or for a scheme the
    /// handler does not list.
    pub fn open_deep_link(&mut self, url: impl Into<String>) -> bool {
        match self.inbox.link_message(url.into()) {
            Some(msg) => {
                self.version = self.version.wrapping_add(1);
                let cmd = self.update_model(msg);
                self.process_command(cmd);
                true
            }
            None => false,
        }
    }

    /// Answer open, save and message dialogs with `dialogs`. The driver
    /// starts with [`NullDialogBackend`](crate::dialog::NullDialogBackend),
    /// which answers as if the user cancelled.
    pub fn with_dialogs(
        self,
        dialogs: impl crate::dialog::DialogBackend + Send + Sync + 'static,
    ) -> Self {
        self.inbox.set_dialogs(std::sync::Arc::new(dialogs));
        self
    }

    /// A handle that delivers messages to this application from any thread.
    ///
    /// They reach `Model::update` before the next request is answered, or on
    /// [`deliver_posted`](Self::deliver_posted). See [`MsgSender`].
    pub fn sender(&self) -> MsgSender<M::Msg> {
        MsgSender::new(std::sync::Arc::clone(&self.inbox))
    }

    /// Deliver every message tasks and senders have posted so far, and return
    /// how many there were. Each request does this first, so an agent never
    /// reads a screen older than the results that have already arrived.
    pub fn deliver_posted(&mut self) -> usize {
        let posted = self.take_posted();
        let n = posted.len();
        for msg in posted {
            let cmd = self.update_model(msg);
            self.process_command(cmd);
        }
        n
    }

    /// Block until every task this application started has finished or
    /// `timeout` passes, then deliver what they posted. Returns whether they
    /// all finished.
    ///
    /// Tasks run on threads of their own, so a test that starts one and reads
    /// the model straight after sees it unfinished. This is the "and now the
    /// download completes" step. A worker from [`sender`](Self::sender) is not
    /// a task and is not waited for.
    pub fn wait_for_tasks(&mut self, timeout: std::time::Duration) -> bool {
        let deadline = std::time::Instant::now() + timeout;
        loop {
            let idle = self
                .inbox
                .wait_idle(deadline.saturating_duration_since(std::time::Instant::now()));
            // Delivering can start more tasks; wait for those too.
            if self.deliver_posted() == 0 && idle {
                return true;
            }
            if !idle || std::time::Instant::now() >= deadline {
                self.deliver_posted();
                return self.inbox.running() == 0;
            }
        }
    }

    /// Tasks started and not yet finished.
    pub fn running_tasks(&self) -> usize {
        self.inbox.running()
    }

    /// Posted messages, taken for a host to deliver through its own
    /// `process_command`. Marks the tree changed when there were any: they are
    /// updates no request made, and the `since` shortcut would otherwise tell
    /// an agent nothing had moved.
    pub(crate) fn take_posted(&mut self) -> Vec<M::Msg> {
        let posted = self.inbox.drain();
        if !posted.is_empty() {
            self.version = self.version.wrapping_add(1);
        }
        posted
    }

    /// The inbox, for the windowed host that owns it. Gated like
    /// `set_host`: a build with `default-features = false` has no such host,
    /// and an ungated helper is dead code there.
    #[cfg(feature = "egui-backend")]
    pub(crate) fn inbox(&self) -> &std::sync::Arc<crate::runtime::Inbox<M::Msg>> {
        &self.inbox
    }

    /// Use the program's inbox, so a sender taken from `Program::sender`
    /// before the window opened reaches this application, and leave
    /// delivering it to the host.
    #[cfg(feature = "egui-backend")]
    pub(crate) fn host_inbox(&mut self, inbox: std::sync::Arc<crate::runtime::Inbox<M::Msg>>) {
        self.inbox = crate::runtime::OwnedInbox::new(inbox);
        self.delivers_posted = false;
    }

    /// Deliver a message to the model, timing how long it takes.
    ///
    /// Every host routes its updates through here. `Model::update` is the half
    /// of a frame an application controls, and it was the half no profiler
    /// measured: `FrameProfile::update` was filled from a timer nothing ever
    /// started, on every host, so it read zero for the life of the crate.
    pub fn update_model(&mut self, msg: M::Msg) -> Command<M::Msg> {
        let started = std::time::Instant::now();
        let cmd = self.model.update(msg);
        self.pending_update += started.elapsed();
        cmd
    }

    /// Frame timings collected by whichever host is driving.
    pub fn profiler(&self) -> &crate::profiling::Profiler {
        &self.profiler
    }

    /// Name the host, so a performance answer says where its numbers came
    /// from. Defaults to `headless`.
    /// Gated because the only caller is the default backend, and a benchmark
    /// that depends on this crate with `default-features = false` builds
    /// without it — where an ungated helper is dead code and `-D warnings`
    /// is a red CI job.
    #[cfg(feature = "egui-backend")]
    pub(crate) fn set_host(&mut self, host: &'static str) {
        self.host = host;
    }

    /// Open a frame for timing, folding in the update time already spent.
    ///
    /// Public to the crate because the default backend renders through egui's
    /// own closure rather than through [`render`](Self::render_clipped), and
    /// has to bracket the frame itself.
    pub(crate) fn begin_frame(&mut self) {
        self.profiler.begin_frame();
        let update = std::mem::take(&mut self.pending_update);
        self.profiler.record("update", update);
    }

    /// Close a frame, recording what it drew.
    ///
    /// `widgets` is `None` when the host rendered without building a UI tree —
    /// which the default backend does unless `OntologyMode::EveryFrame` is set,
    /// because nothing was going to read the tree. There is nothing to count in
    /// that case, and a reported zero would be indistinguishable from an empty
    /// interface, so the count is withheld instead.
    pub(crate) fn end_frame(&mut self, render: std::time::Duration, widgets: Option<usize>) {
        self.profiler.record("render", render);
        self.widget_count_known = widgets.is_some();
        self.profiler.count_widgets(widgets.unwrap_or(0));
        self.profiler.end_frame();
    }

    /// What one frame timing covers, sent with every performance answer so an
    /// agent is not left to guess what the milliseconds contain.
    const MEASURES: &'static str = concat!(
        "A frame is one `Model::view` and the painting it produced, plus the ",
        "`Model::update` calls delivered before it. Layout happens inside ",
        "`view` and is not timed separately.",
    );

    /// What the profiler has to say, in the shape `get_performance` answers.
    ///
    /// `avg_fps` is omitted unless the host runs a display loop. Headless,
    /// a frame is rendered when an agent asks for one, so frames per second
    /// would describe how often the agent spoke and not how fast the
    /// interface is.
    pub fn performance(&self) -> serde_json::Value {
        let looped = self.host != "headless";
        let last = self.profiler.last_frame().map(|f| {
            serde_json::json!({
                "frame_number": f.frame_number,
                "total_ms": f.total.as_secs_f64() * 1000.0,
                "update_ms": f.update.as_secs_f64() * 1000.0,
                "render_ms": f.render.as_secs_f64() * 1000.0,
                "widget_count": self
                    .widget_count_known
                    .then_some(f.widget_count),
            })
        });
        let mut out = serde_json::json!({
            "host": self.host,
            "frames_total": self.profiler.frame_number(),
            "frames_measured": self.profiler.history().len(),
            "last_frame": last,
            "avg_frame_time_ms": self.profiler.avg_frame_time().as_secs_f64() * 1000.0,
            "max_frame_time_ms": self.profiler.max_frame_time().as_secs_f64() * 1000.0,
            "measures": Self::MEASURES,
        });
        if looped {
            out["avg_fps"] = serde_json::json!(self.profiler.avg_fps());
        }
        out
    }

    /// The window commands the application asked for, in order.
    ///
    /// A headless driver has no window, so `Command::SetFullscreen` and the
    /// rest cannot be carried out. They are named here rather than dropped, so
    /// a test can assert that the application asked — which the comment over
    /// that arm claimed for a while above code that only logged.
    ///
    /// Names only: enough to assert the request happened, which is what a
    /// windowless host can honestly say about it.
    #[must_use]
    pub fn window_requests(&self) -> &[&'static str] {
        &self.window_requests
    }

    fn note_window_request(&mut self, what: &'static str) {
        log::debug!("window command recorded, not carried out: {what}");
        self.window_requests.push(what);
    }

    /// Whether the application is still running.
    pub fn is_running(&self) -> bool {
        self.running
    }

    /// Hand a [`MobileEvent`](crate::mobile::MobileEvent) to the model, as a
    /// phone would, and apply the default if the model did not take it.
    ///
    /// Returns whether the model consumed it. An unconsumed `Back` stops the
    /// driver, exactly as it finishes the activity on a device; the windowed
    /// host does the same through the same [`crate::mobile::default_action`].
    pub fn deliver_mobile(&mut self, event: crate::mobile::MobileEvent) -> bool {
        if let Some(msg) = self.model.handle_mobile(event) {
            let cmd = self.update_model(msg);
            self.process_command(cmd);
            return true;
        }
        match crate::mobile::default_action(event) {
            Some(crate::mobile::DefaultAction::Quit) => self.running = false,
            None => {}
        }
        false
    }

    /// Access the current model.
    /// Take the model back, consuming the driver.
    #[must_use]
    pub fn into_model(self) -> M {
        self.model
    }

    pub fn model(&self) -> &M {
        &self.model
    }

    /// Access the model for update.
    ///
    /// A windowed backend holds its application inside a driver so that the
    /// same code answers an agent whether or not there is a window open, and
    /// it needs to run `update` on the model it is showing.
    pub fn model_mut(&mut self) -> &mut M {
        &mut self.model
    }

    /// Access the ontology registry.
    pub fn ontology(&self) -> &OntologyRegistry {
        &self.ontology
    }

    /// Access the ontology registry for writing.
    ///
    /// A windowed backend has already built a tree with the real painter and
    /// puts it here, rather than making the driver render the same frame a
    /// second time.
    pub fn ontology_mut(&mut self) -> &mut OntologyRegistry {
        &mut self.ontology
    }

    /// Rebuild the ontology registry from the model.
    ///
    /// What `Command::ExportOntology` does, on a driver that owns both.
    pub fn reregister_ontology(&mut self) {
        self.model.register_ontology(&mut self.ontology);
    }

    /// Tell the driver how large the window actually is.
    ///
    /// Everything the driver reports — the tree, the bounds in it, whether a
    /// widget is `offscreen_widget` — is measured against this. A windowed
    /// backend must keep it in step with the window, or an agent is answered
    /// about a window that does not exist.
    pub fn set_window_size(&mut self, size: crate::core::Size) {
        self.window_size = size;
    }

    /// Lay the application out inside `insets`, as a phone host does.
    ///
    /// The mobile host draws inside the system bars, and the driver answering
    /// its agent must render the same layout: before this, an agent driving a
    /// phone was told the title sat at the top of the screen, under the status
    /// bar, while the person holding it saw it 24 points lower — and every
    /// click the agent aimed from the tree landed that far off.
    pub fn set_insets(&mut self, insets: crate::mobile::Insets) {
        self.insets = insets;
    }

    /// What the last render drew.
    ///
    /// The draw commands rather than the structure: whether a label can be
    /// read against its background, and whether the focused widget was given
    /// a ring, are questions a tree cannot answer.
    pub fn painted(&self) -> &[crate::backend::test::RenderOp] {
        &self.painted
    }

    /// The widget that currently has keyboard focus, if any.
    ///
    /// The ring is rebuilt from the hit map after each render, so this is
    /// meaningful only once something has been rendered.
    pub fn focused_id(&self) -> Option<&str> {
        self.focus.focused_id()
    }

    /// Access the agent session.
    pub fn session(&self) -> &AgentSession {
        &self.session
    }

    /// Get the virtual window size.
    pub fn window_size(&self) -> crate::core::Size {
        self.window_size
    }

    /// Process a single agent request and return the response.
    pub fn process_request(&mut self, request: &AgentRequest) -> AgentResponse {
        // Results that have already arrived come first, so an agent never
        // reads a screen older than them.
        if self.delivers_posted {
            self.deliver_posted();
        }
        // Only the requests that actually read the tree pay for building it.
        // Answering `get_schema` or `ping` used to re-render the whole
        // application first.
        // An agent polling a screen that has not moved gets told so, without
        // the application being rendered or the tree serialised.
        if let AgentRequest::GetTree {
            since: Some(seen),
            viewport: None,
        } = request
        {
            if *seen == self.version {
                return AgentResponse::ok(serde_json::json!({
                    "unchanged": true,
                    "version": self.version,
                }));
            }
        }

        if Self::needs_tree(request) {
            match request {
                AgentRequest::GetTree { viewport, .. } => self.render_clipped(*viewport),
                _ => self.render(),
            }
        }

        let (mut response, should_quit) = self.session.process_request(request, &self.ontology);

        // Handle execute_action by dispatching through the model.
        if let AgentRequest::ExecuteAction {
            agent_id,
            action,
            params,
        } = request
        {
            // An argument the widget declared and the caller did not supply is
            // a refusal, and dispatching anyway did two bad things at once: it
            // ran the handler with the argument missing — `Toolbar::on_item`
            // reads `item_id`, finds nothing and hands the model an empty
            // string — and then overwrote the reason with `success: true`. An
            // agent that called `click_item` with the wrong parameter name was
            // told the call was dispatched, and the toolbar did not move.
            //
            // Only that refusal stops here. "Widget not found" must still
            // dispatch: a closed `Modal` renders nothing and still answers
            // `open`, which is the case the rest of this block exists for.
            if response
                .error
                .as_deref()
                .is_some_and(|e| e.starts_with(crate::agent::session::INVALID_PARAMS))
            {
                return response;
            }
            // A widget that carries its own message needs no handler in the
            // application at all; fall back to `execute_action` for the rest.
            let handled = self.dispatch(agent_id, action, params);
            let result = if handled {
                // The session answers from the UI tree, and a widget can carry
                // a handler without appearing in it: a closed `CommandPalette`
                // renders nothing but still advertises `open`. The change
                // reached the model, so the call succeeded.
                response.success = true;
                response.error = None;
                serde_json::Value::Null
            } else {
                // Nothing was wired for this action. If the widget does not
                // even advertise it, say so rather than reporting success:
                // an agent that is told a call worked has no reason to look
                // again, and this is exactly how a `click` on a `Checkbox`
                // that advertises `toggle` passed silently in this project's
                // own benchmark.
                if let Some(err) = self.unknown_action(agent_id, action) {
                    response.success = false;
                    response.error = Some(err);
                }
                self.model.execute_action(agent_id, action, params)
            };
            if !result.is_null() {
                response.success = true;
                response.error = None;
                response.data = Some(result);
            }
        }

        // `screenshot format=text` returns the golden-comparable snapshot
        // rather than a JSON tree.
        if let AgentRequest::Screenshot { format } = request {
            if format == "text" {
                let snap = self
                    .ontology
                    .tree()
                    .map(crate::ontology::UiTree::snapshot)
                    .unwrap_or_default();
                response = AgentResponse::ok(serde_json::json!({
                    "format": "text",
                    "kind": "snapshot",
                    "snapshot": snap,
                }));
            }
        }

        // Answered here because the profiler belongs to the host, not to the
        // session. Deliberately not in `needs_tree`: rendering a frame in
        // order to report what a frame costs would make the answer describe
        // the question.
        if matches!(request, AgentRequest::GetPerformance) {
            response = AgentResponse::ok(self.performance());
        }

        // Structural check: answered here because it needs the frame's own
        // record of what rendered, which the session cannot see.
        if let AgentRequest::Validate { strict } = request {
            let findings = self.validate_with(*strict);
            let errors = findings
                .iter()
                .filter(|d| d.severity == crate::ontology::Severity::Error)
                .count();
            response = AgentResponse::ok(serde_json::json!({
                "ok": errors == 0,
                "errors": errors,
                "diagnostics": findings,
            }));
        }

        // Handle batch actions.
        if let AgentRequest::BatchActions { actions } = request {
            // Each entry takes the same path a single `execute_action` does:
            // the handler a widget registered first, then the application's
            // own `execute_action`. Calling only the latter meant a batch
            // never reached a handler-wired widget at all, which is every
            // widget this framework's builders produce.
            let mut results = Vec::with_capacity(actions.len());
            let mut failed_at = None;
            for (index, entry) in actions.iter().enumerate() {
                if self.dispatch(&entry.agent_id, &entry.action, &entry.params) {
                    results.push(serde_json::Value::Null);
                    continue;
                }
                if let Some(err) = self.unknown_action(&entry.agent_id, &entry.action) {
                    failed_at = Some((index, err));
                    break;
                }
                // A single `execute_action` naming a widget that is not there
                // is refused by the session; a batch entry was skipped in
                // silence, so the two disagreed about the same mistake.
                let known = self
                    .ontology
                    .tree()
                    .is_some_and(|tree| tree.find(&entry.agent_id).is_some());
                if !known {
                    failed_at = Some((index, format!("no widget named `{}`", entry.agent_id)));
                    break;
                }
                let result =
                    self.model
                        .execute_action(&entry.agent_id, &entry.action, &entry.params);
                results.push(result);
            }

            // Stopping at the first failure is what this can honestly offer.
            // Rolling back would mean snapshotting an arbitrary application
            // model, which nothing here can do — so an agent is told how far
            // the batch got instead of being told it was atomic.
            let applied = results.len();
            match failed_at {
                Some((index, err)) => {
                    response.success = false;
                    response.error = Some(err);
                    response.data = Some(serde_json::json!({
                        "applied": applied,
                        "failed_at": index,
                        "results": results,
                    }));
                }
                None if results.iter().any(|value| !value.is_null()) => {
                    response.data = Some(serde_json::Value::Array(results));
                }
                None => {}
            }
        }

        // Handle injected events
        if let AgentRequest::InjectEvent { event } = request {
            if let super::protocol::InjectedEvent::Mobile { event: name } = event {
                match crate::mobile::MobileEvent::from_name(name) {
                    Some(mobile) => {
                        let consumed = self.deliver_mobile(mobile);
                        response.data = Some(serde_json::json!({
                            "consumed": consumed,
                            "running": self.running,
                        }));
                    }
                    None => {
                        response.success = false;
                        response.error = Some(format!(
                            "unknown mobile event `{name}`: expected back, suspend,                              resume or low_memory"
                        ));
                    }
                }
            }
            // A resize changes the window this driver lays out against.
            // Forwarding the event alone left `window_size` at whatever it was
            // constructed with, so the next render used the old size and
            // `validate` measured "offscreen" against a window that had moved.
            if let super::protocol::InjectedEvent::Resize { width, height } = event {
                self.window_size = crate::core::Size::new(*width, *height);
            }
            if let Some(ev) = AgentSession::convert_injected_event(event) {
                // A click lands on whatever the hit map says is under it, so a
                // widget with an `action` responds without the application
                // doing coordinate arithmetic in `handle_event`.
                if let crate::event::Event::Mouse(m) = &ev {
                    // Every mouse event says where the pointer is, moves
                    // included: a widget asking whether it is hovered is
                    // asking about the last one of these.
                    self.pointer = Some(m.position);
                    // Press, movement and release read as a drag. Delivered
                    // before the click below, so an application sees the drop
                    // before it sees anything the release did.
                    let hit = self.hit_map.hit_test(m.position).map(str::to_owned);
                    let handlers = &self.handlers;
                    let drags = self
                        .drag
                        .handle(m, hit.as_deref(), |id, at| handlers.drag_payload(id, at));
                    for drag in drags {
                        if let Some(msg) =
                            self.model.handle_event(crate::event::Event::DragDrop(drag))
                        {
                            let cmd = self.update_model(msg);
                            self.process_command(cmd);
                        }
                    }
                    // A wheel turn goes to whatever is under it, the same way
                    // a click does. Before this it became an `Event::Mouse`
                    // the application had to catch and turn into coordinates
                    // itself — the arithmetic hit-testing exists to do.
                    if let crate::event::MouseEventKind::Scroll { delta_x, delta_y } = m.kind {
                        self.dispatch_scroll(m.position, delta_x, delta_y);
                    }
                    if m.is_primary_click() {
                        if let Some(id) = self.hit_map.hit_test(m.position).map(str::to_owned) {
                            // Clicking a widget focuses it, so a keyboard user
                            // continues from where the pointer left off.
                            self.focus.focus_on(&id);
                            self.dispatch_primary(&id, Some(m.position));
                        }
                    }
                }
                // Tab, Shift+Tab, Enter and Space, through the one
                // implementation every host shares.
                if let crate::event::Event::Key(k) = &ev {
                    if k.kind == crate::event::KeyEventKind::Press {
                        match crate::focus::handle_key(k, &mut self.focus) {
                            crate::focus::FocusAction::Activate(id) => {
                                self.dispatch_primary(&id, None);
                            }
                            crate::focus::FocusAction::Moved
                            | crate::focus::FocusAction::Ignored => {}
                        }
                    }
                }
                if let Some(msg) = self.model.handle_event(ev) {
                    let cmd = self.update_model(msg);
                    self.process_command(cmd);
                }
            }
        }

        // Stamp the version onto a tree reply so the agent can ask
        // conditionally next time.
        if matches!(request, AgentRequest::GetTree { .. }) {
            if let Some(data) = response.data.as_mut() {
                if let Some(obj) = data.as_object_mut() {
                    obj.insert("version".into(), serde_json::json!(self.version));
                }
            }
        }

        // Anything that can mutate the model invalidates a cached tree.
        // Over-counting only costs a needless refresh; under-counting would
        // hand an agent a stale screen, so the set is deliberately broad.
        if Self::may_mutate(request) {
            self.version = self.version.wrapping_add(1);
        }

        if should_quit {
            self.running = false;
        }

        response
    }

    /// Whether this request could change what the interface shows.
    fn may_mutate(request: &AgentRequest) -> bool {
        matches!(
            request,
            AgentRequest::ExecuteAction { .. }
                | AgentRequest::BatchActions { .. }
                | AgentRequest::InjectEvent { .. }
        )
    }

    /// Process a framed request envelope.
    pub fn process_envelope(&mut self, envelope: &RequestEnvelope) -> AgentResponse {
        let mut response = self.process_request(&envelope.request);
        if let Some(ref id) = envelope.id {
            response = response.with_id(id.clone());
        }
        response
    }

    /// Inject a tick event.
    pub fn tick(&mut self) {
        if self.delivers_posted {
            self.deliver_posted();
        }
        if let Some(msg) = self.model.handle_event(crate::event::Event::Tick) {
            let cmd = self.update_model(msg);
            self.process_command(cmd);
        }
    }

    /// Run the init command for the model.
    pub fn init(&mut self) {
        let cmd = self.model.init();
        self.process_command(cmd);
    }

    /// Compute state-change events by diffing the current ontology tree
    /// against previously seen states. Returns events for subscribed agents.
    pub fn compute_state_diffs(&mut self) -> Vec<super::protocol::AgentEvent> {
        self.session.compute_state_diffs(&self.ontology)
    }

    /// Events to push after answering a request, as JSON lines.
    ///
    /// `subscribe` was accepted by both transports and honoured by neither:
    /// nothing ever called `compute_state_diffs`, so an agent subscribed and
    /// then waited for events that were never going to arrive. Returns empty
    /// when nothing is subscribed, so an unsubscribed session pays a set
    /// lookup and no diff.
    pub fn drain_events_json(&mut self) -> Vec<String> {
        let mut out = Vec::new();

        // The application asked to stop. An agent watching the stream should
        // hear that from the stream rather than from the socket closing.
        if !self.running && !self.announced_quit {
            self.announced_quit = true;
            if self.session.is_subscribed("app_quit") {
                if let Ok(json) = serde_json::to_string(&super::protocol::AgentEvent::AppQuit) {
                    out.push(json);
                }
            }
        }

        if !self.session.is_subscribed("state_changed") {
            return out;
        }
        // A mutating request renders *before* it dispatches, so the tree in
        // the registry describes the screen as it was a moment before the
        // change. Diffing it would compare the old state against itself and
        // report nothing — which is how the first version of this passed its
        // own delivery test and reported no events at all.
        //
        // The version counter already marks anything that could have mutated,
        // so a re-render happens once per actual change rather than once per
        // request.
        if self.diffed_version != self.version {
            self.render();
            self.diffed_version = self.version;
        }
        out.extend(
            self.compute_state_diffs()
                .iter()
                .filter_map(|event| serde_json::to_string(event).ok()),
        );
        out
    }

    /// Render the model view to build/refresh the UI tree in the ontology.
    fn render(&mut self) {
        self.render_clipped(None);
    }

    /// Render, describing only the widgets a viewport shows.
    ///
    /// The viewport goes in before the frame runs rather than being applied to
    /// the finished tree: a widget outside it never becomes a `UiNode` at all.
    /// Clipping afterwards kept the reply small and left the work in place,
    /// which is why the clipped time still grew with the length of a list.
    ///
    /// Hit-testing and painting are untouched — an off-screen widget is still
    /// laid out and still clickable, it is simply not described.
    fn render_clipped(&mut self, viewport: Option<crate::agent::protocol::Viewport>) {
        // Under a windowed host this is not a frame anybody saw: it is an
        // offscreen render done to answer an agent, and the display loop is
        // already timing the real ones. Recording both under one label would
        // mix two different things into one average.
        let timed = self.host == "headless";
        if timed {
            self.begin_frame();
        }
        let started = std::time::Instant::now();
        let area = self.insets.apply(crate::core::Rect::new(
            0.0,
            0.0,
            self.window_size.width,
            self.window_size.height,
        ));
        self.hit_map.clear();
        let mut backend =
            crate::backend::test::TestBackend::new(self.window_size.width, self.window_size.height);
        let mut frame =
            Frame::new(area, &mut self.hit_map, &mut backend).with_pointer(self.pointer);
        if let Some(view) = viewport {
            frame = frame.clipped_to(crate::core::Rect::new(
                view.x,
                view.y,
                view.width,
                view.height,
            ));
        }
        crate::runtime::render(&self.model, &mut frame);

        self.unaddressable = frame.take_unaddressable();
        // Render order is tab order, and a widget registers a hitbox exactly
        // when it is interactive and addressable — which is the condition for
        // being focusable, so the ring needs no second registration to fall
        // out of step with.
        self.focus.rebuild(frame.hit_map.focusables());
        crate::focus::draw_ring(&mut frame, &self.focus);
        self.handlers = crate::runtime::Handlers::take_from(&mut frame);

        let skipped = frame.skipped();
        let nodes = frame.take_nodes();
        drop(frame);
        self.painted = backend.ops().to_vec();
        let shown = nodes.len();
        // Every widget, not every top-level one: a row inside a list is a
        // widget that was laid out, painted and hit-tested like any other, and
        // a per-frame count that says "3" for a hundred-row table measures
        // nothing an agent could act on.
        let widgets: usize = nodes.iter().map(count_nodes).sum();
        if !nodes.is_empty() || viewport.is_some() {
            let mut root =
                crate::ontology::UiNode::new("root", crate::ontology::SemanticRole::Container);
            root.children = nodes;
            let mut tree = crate::ontology::UiTree::new(root);
            if viewport.is_some() {
                tree.shown_nodes = Some(shown);
                tree.total_nodes = Some(shown + skipped);
            }
            self.ontology.set_tree(tree);
        }
        if timed {
            self.end_frame(started.elapsed(), Some(widgets));
        }
    }

    /// Check the rendered interface for structural faults.
    ///
    /// Renders once, then reports widgets that cannot be clicked or addressed,
    /// duplicated ids, and bounds that are empty or offscreen. An agent can
    /// call this after scaffolding an interface to confirm it is operable
    /// without opening a window.
    pub fn validate(&mut self) -> Vec<crate::ontology::Diagnostic> {
        self.validate_with(false)
    }

    /// Check the interface the way an unattended agent needs it to be.
    ///
    /// Every warning becomes an error, and a widget that publishes actions
    /// with nothing wired to any of them is reported — which the ordinary
    /// check leaves alone, because answering through `Model::execute_action`
    /// is a different style rather than a fault.
    pub fn validate_strict(&mut self) -> Vec<crate::ontology::Diagnostic> {
        self.validate_with(true)
    }

    fn validate_with(&mut self, strict: bool) -> Vec<crate::ontology::Diagnostic> {
        self.render();
        let tree = self.ontology.tree().cloned().unwrap_or_else(|| {
            crate::ontology::UiTree::new(crate::ontology::UiNode::new(
                "root",
                crate::ontology::SemanticRole::Container,
            ))
        });
        let handlers = self.handlers.list();
        let mut found = crate::ontology::diagnostics::check(
            &tree,
            &self.unaddressable,
            self.window_size,
            &handlers,
            &self.ontology,
            strict,
        );
        found.extend(crate::ontology::diagnostics::check_contrast(&self.painted));
        found
    }

    /// Answer a request as the JSON bytes a transport will send.
    ///
    /// For everything but `get_tree` this is `process_request` followed by
    /// serialisation. `get_tree` is special because it is the one reply large
    /// enough for the intermediate `serde_json::Value` to dominate: building
    /// one for a 100-row interface costs 379 µs where writing the same tree
    /// straight out as bytes costs 44 µs. A transport only ever wanted the
    /// bytes, so it need not pay for the `Value` on the way.
    ///
    /// `process_request` still returns a `Value`, because an in-process caller
    /// usually wants to inspect the reply rather than send it.
    /// Answer a framed envelope as the JSON bytes a transport will send.
    ///
    /// Carries the request id through onto the reply, as
    /// [`process_envelope`](Self::process_envelope) does.
    pub fn process_envelope_json(&mut self, envelope: &RequestEnvelope) -> String {
        let json = self.process_request_json(&envelope.request);
        let Some(id) = envelope.id.as_deref() else {
            return json;
        };
        // Splice the id in rather than reparse: the tree reply is the large
        // one, and rebuilding it as a `Value` to add a field would give back
        // everything the direct path saved.
        match json.strip_prefix('{') {
            Some(rest) => format!(
                "{{{}{}",
                serde_json::json!({ "id": id })
                    .as_object()
                    .map(|o| {
                        o.iter()
                            .map(|(k, v)| format!("{}:{},", serde_json::json!(k), v))
                            .collect::<String>()
                    })
                    .unwrap_or_default(),
                rest
            ),
            None => json,
        }
    }

    pub fn process_request_json(&mut self, request: &AgentRequest) -> String {
        // The unfiltered catalogue is constant, so it is emitted from a string
        // serialised once for the process. Going through `process_request`
        // deep-clones a thirty-schema `Value` and then serialises it, which
        // costs about as much as building the reply from scratch would.
        if let AgentRequest::QueryOntology {
            query: None,
            role: None,
        } = request
        {
            if let Some(cached) = self.ontology.catalogue_str() {
                return format!("{{\"success\":true,\"data\":{cached}}}");
            }
        }

        let AgentRequest::GetTree { since, viewport } = request else {
            let response = self.process_request(request);
            return serde_json::to_string(&response).unwrap_or_default();
        };

        // The unchanged reply is small; the ordinary path is fine for it.
        if let Some(seen) = since {
            if *seen == self.version {
                let response = self.process_request(request);
                return serde_json::to_string(&response).unwrap_or_default();
            }
        }

        self.render_clipped(*viewport);

        #[derive(serde::Serialize)]
        struct Payload<'a> {
            #[serde(flatten)]
            tree: Option<&'a crate::ontology::UiTree>,
            version: u64,
        }
        #[derive(serde::Serialize)]
        struct Envelope<'a> {
            success: bool,
            data: Payload<'a>,
        }

        serde_json::to_string(&Envelope {
            success: true,
            data: Payload {
                tree: self.ontology.tree(),
                version: self.version,
            },
        })
        .unwrap_or_default()
    }

    /// A stable text rendering of the interface, for golden comparison.
    ///
    /// See [`UiTree::snapshot`](crate::ontology::UiTree::snapshot). Renders
    /// first, so the result reflects current model state.
    pub fn snapshot(&mut self) -> String {
        self.render();
        self.ontology
            .tree()
            .map(crate::ontology::UiTree::snapshot)
            .unwrap_or_default()
    }

    /// Whether answering this request requires a freshly rendered UI tree.
    ///
    /// Type catalogue queries (`query_ontology`, `get_schema`), liveness checks
    /// and session bookkeeping are answered from the registry alone.
    fn needs_tree(request: &AgentRequest) -> bool {
        matches!(
            request,
            AgentRequest::GetTree { .. }
                | AgentRequest::GetState { .. }
                | AgentRequest::ExecuteAction { .. }
                | AgentRequest::BatchActions { .. }
                | AgentRequest::InjectEvent { .. }
                | AgentRequest::Screenshot { .. }
                | AgentRequest::Validate { .. }
        )
    }

    /// Dispatch the message a widget registered for `agent_id`, if any.
    ///
    /// Returns whether a message was found and applied. This is what lets a
    /// button be driven without the application writing an `execute_action`
    /// arm for it.
    /// Fire whatever action the widget registered, as a mouse click does.
    ///
    /// A click is physical: it means "activate this widget", not any
    /// particular action name. A `Checkbox` advertises `toggle`, a `Button`
    /// advertises `click`, and pressing either must work.
    /// Why `action` cannot apply to `agent_id`, if the ontology rules it out.
    ///
    /// Only speaks when the widget is in the tree and its type's schema is
    /// known: a name the widget never published is wrong however the
    /// application is written, while a name it does publish may still be
    /// served by `Model::execute_action`.
    fn unknown_action(&self, agent_id: &str, action: &str) -> Option<String> {
        let node = self.ontology.tree()?.find(agent_id)?;
        let schema = self.ontology.get_schema(&node.widget_type)?;
        if schema.actions.is_empty() || schema.actions.iter().any(|a| a.name == action) {
            return None;
        }
        let advertised: Vec<&str> = schema.actions.iter().map(|a| a.name.as_str()).collect();
        Some(format!(
            "`{}` does not accept `{action}`; it advertises: {}",
            node.widget_type,
            advertised.join(", ")
        ))
    }

    fn dispatch_scroll(&mut self, at: crate::core::Position, delta_x: f32, delta_y: f32) -> bool {
        let Some(cmd) =
            self.handlers
                .apply_scroll_under(&self.hit_map, at, delta_x, delta_y, &mut self.model)
        else {
            return false;
        };
        self.process_command(cmd);
        true
    }

    fn dispatch_primary(&mut self, agent_id: &str, at: Option<crate::core::Position>) -> bool {
        let Some(cmd) = self
            .handlers
            .apply_primary_at(agent_id, at, &mut self.model)
        else {
            return false;
        };
        self.process_command(cmd);
        true
    }

    fn dispatch(&mut self, agent_id: &str, action: &str, params: &serde_json::Value) -> bool {
        let Some(cmd) = self
            .handlers
            .apply(agent_id, action, params, &mut self.model)
        else {
            return false;
        };
        self.process_command(cmd);
        true
    }

    fn process_command(&mut self, cmd: Command<M::Msg>) {
        // Tasks, in the one implementation every host shares.
        let Some(cmd) = self.inbox.start(cmd) else {
            return;
        };
        match cmd {
            Command::None => {}
            Command::Quit => {
                self.running = false;
                self.inbox.close();
            }
            Command::Batch(cmds) => {
                for c in cmds {
                    self.process_command(c);
                }
            }
            Command::Message(msg) => {
                let cmd = self.update_model(msg);
                self.process_command(cmd);
            }
            Command::SetTickRate(_) => {
                // Headless: ignored (caller controls ticking)
            }
            Command::ExportOntology => {
                self.model.register_ontology(&mut self.ontology);
            }
            Command::AgentAction {
                agent_id,
                action,
                params,
            } => {
                // This arm was a `log::debug!` and nothing else — the third
                // copy of the same line, in the same position, that had
                // already been found and fixed in both backends. It survived
                // in the one host an agent actually drives, and
                // `backend_parity`'s check for it listed only the two that
                // open a window.
                if self.dispatch(&agent_id, &action, &params) {
                    return;
                }
                if let Some(node) = self.ontology.tree().and_then(|t| t.find(&agent_id)) {
                    if let Err(e) =
                        self.ontology
                            .validate_action_params(&node.widget_type, &action, &params)
                    {
                        log::warn!("AgentAction validation failed for {agent_id}.{action}: {e}");
                        return;
                    }
                }
                let result = self.model.execute_action(&agent_id, &action, &params);
                if result.is_null() {
                    log::debug!("AgentAction reached nothing: {agent_id}.{action}({params})");
                }
            }
            // A headless driver has no window, so these are recorded rather
            // than carried out — which is what this comment already claimed,
            // above an arm that only logged. `window_requests` is the record
            // it described, so a test can assert the application asked.
            Command::SetWindowVisible(_) => self.note_window_request("set_window_visible"),
            Command::FocusWindow => self.note_window_request("focus_window"),
            Command::MinimiseWindow => self.note_window_request("minimise_window"),
            Command::SetWindowPosition { .. } => self.note_window_request("set_window_position"),
            Command::SetWindowSize { .. } => self.note_window_request("set_window_size"),
            Command::SetAlwaysOnTop(_) => self.note_window_request("set_always_on_top"),
            Command::SetFullscreen(_) => self.note_window_request("set_fullscreen"),
            Command::SetWindowTitle(_) => self.note_window_request("set_window_title"),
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
