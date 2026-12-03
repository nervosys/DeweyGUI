//! Agent session: processes agent requests against the ontology and model.

use std::collections::{HashMap, HashSet};

use crate::ontology::registry::OntologyRegistry;

use super::protocol::{
    AgentEvent, AgentRequest, AgentResponse, InjectedEvent, MIN_PROTOCOL_VERSION, PROTOCOL_VERSION,
    SERVER_CAPABILITIES,
};

/// Maximum subscriptions per agent session.
const MAX_SUBSCRIPTIONS: usize = 100;

/// Manages an agent's connection to a Dewey application.
#[derive(Default)]
pub struct AgentSession {
    subscriptions: HashSet<String>,
    /// Previous state snapshots keyed by agent_id for diffing.
    prev_states: HashMap<String, crate::ontology::Properties>,
}

/// The prefix of a refusal caused by the arguments rather than by the widget.
///
/// The driver has to tell the two apart: a widget missing from the tree still
/// dispatches, because a closed `Modal` renders nothing and still answers
/// `open`, while a call with a required argument missing must not run at all.
pub(crate) const INVALID_PARAMS: &str = "Invalid params";

impl AgentSession {
    pub fn new() -> Self {
        Self::default()
    }

    /// Check if the agent is subscribed to a specific event type.
    pub fn is_subscribed(&self, event_type: &str) -> bool {
        self.subscriptions.contains(event_type) || self.subscriptions.contains("*")
    }

    /// Compute state-change events by comparing current ontology tree to
    /// previously seen snapshots. Returns a list of [`AgentEvent::StateChanged`]
    /// for any widget whose serialized state differs from last time.
    pub fn compute_state_diffs(&mut self, registry: &OntologyRegistry) -> Vec<AgentEvent> {
        if !self.is_subscribed("state_changed") {
            return Vec::new();
        }

        let Some(tree) = registry.tree() else {
            return Vec::new();
        };

        let mut events = Vec::new();
        let mut stack: Vec<&crate::ontology::UiNode> = vec![&tree.root];

        while let Some(node) = stack.pop() {
            if let Some(ref id) = node.agent_id {
                let changed = match self.prev_states.get(id.as_ref()) {
                    Some(prev) => prev != &node.state,
                    None => true,
                };
                if changed {
                    events.push(AgentEvent::StateChanged {
                        agent_id: id.to_string(),
                        state: node.state.to_value(),
                    });
                    self.prev_states.insert(id.to_string(), node.state.clone());
                }
            }
            for child in &node.children {
                stack.push(child);
            }
        }

        events
    }

    /// Process an incoming agent request and return a response.
    ///
    /// Returns `(response, should_quit)`.
    pub fn process_request(
        &mut self,
        request: &AgentRequest,
        registry: &OntologyRegistry,
    ) -> (AgentResponse, bool) {
        match request {
            AgentRequest::QueryOntology { query, role } => {
                // The unfiltered query is the catalogue, and the catalogue is
                // constant; serve the copy that was serialised once.
                if query.is_none() && role.is_none() {
                    if let Some(cached) = registry.catalogue_json() {
                        return (AgentResponse::ok(cached.clone()), false);
                    }
                }
                let schemas = if let Some(q) = query {
                    registry.search(q)
                } else {
                    registry
                        .list_types()
                        .iter()
                        .filter_map(|name| registry.get_schema(name))
                        .collect()
                };

                let schemas: Vec<_> = if let Some(role_str) = role {
                    schemas
                        .into_iter()
                        .filter(|s| s.default_role.to_string() == *role_str)
                        .collect()
                } else {
                    schemas
                };

                let data = serde_json::to_value(&schemas).unwrap_or_default();
                (AgentResponse::ok(data), false)
            }

            AgentRequest::GetSchema { widget_type } => match registry.get_schema(widget_type) {
                Some(schema) => {
                    let data = serde_json::to_value(schema).unwrap_or_default();
                    (AgentResponse::ok(data), false)
                }
                None => (
                    AgentResponse::err(format!("Unknown widget type: {widget_type}")),
                    false,
                ),
            },

            // The driver replaces this: validation needs the frame's own record
            // of what rendered, which a session cannot see.
            AgentRequest::Validate { .. } => (
                AgentResponse::ok(serde_json::json!({ "ok": true, "diagnostics": [] })),
                false,
            ),

            AgentRequest::GetTree { .. } => {
                let tree = registry.export_tree();
                (AgentResponse::ok(tree), false)
            }

            AgentRequest::GetState { agent_id } => match registry.find_node(agent_id) {
                Some(node) => {
                    // Built field by field rather than with one `json!`, so
                    // that what has nothing to say says nothing. `UiNode` skips
                    // its empty fields on the way out; this reply is assembled
                    // here and went on sending `"label":null` and
                    // `"capabilities":[]` on the cheapest and commonest read in
                    // the protocol, which is the one the case for asking rather
                    // than reading rests on.
                    let mut data = serde_json::Map::new();
                    if let Some(id) = &node.agent_id {
                        data.insert("agent_id".into(), serde_json::json!(id));
                    }
                    data.insert("widget_type".into(), serde_json::json!(node.widget_type));
                    data.insert("role".into(), serde_json::json!(node.role));
                    if !node.state.is_empty() {
                        data.insert("state".into(), node.state.to_value());
                    }
                    if let Some(label) = &node.label {
                        data.insert("label".into(), serde_json::json!(label));
                    }
                    if let Some(bounds) = &node.bounds {
                        data.insert("bounds".into(), serde_json::json!(bounds));
                    }
                    if !node.capabilities.is_empty() {
                        data.insert("capabilities".into(), serde_json::json!(node.capabilities));
                    }
                    (AgentResponse::ok(serde_json::Value::Object(data)), false)
                }
                None => (
                    AgentResponse::err(format!("Widget not found: {agent_id}")),
                    false,
                ),
            },

            AgentRequest::ExecuteAction {
                agent_id,
                action,
                params,
            } => match registry.find_node(agent_id) {
                Some(node) => {
                    if let Err(e) =
                        registry.validate_action_params(&node.widget_type, action, params)
                    {
                        return (
                            AgentResponse::err(format!(
                                "{INVALID_PARAMS} for {}.{}: {e}",
                                node.widget_type, action
                            )),
                            false,
                        );
                    }
                    let data = serde_json::json!({
                        "status": "dispatched",
                        "agent_id": agent_id,
                        "action": action,
                        "params": params,
                    });
                    (AgentResponse::ok(data), false)
                }
                None => (
                    AgentResponse::err(format!("Widget not found: {agent_id}")),
                    false,
                ),
            },

            AgentRequest::InjectEvent { .. } => (
                AgentResponse::ok(serde_json::json!({"status": "injected"})),
                false,
            ),

            AgentRequest::Subscribe { events } => {
                // Refuse an event that will never be sent rather than accept
                // it and leave the agent waiting. `*` means everything that is
                // deliverable, not everything that is nameable.
                let unknown: Vec<&str> = events
                    .iter()
                    .map(String::as_str)
                    .filter(|e| *e != "*" && !super::protocol::DELIVERABLE_EVENTS.contains(e))
                    .collect();
                if !unknown.is_empty() {
                    return (
                        AgentResponse::err(format!(
                            "no such event: {}. This delivers {}",
                            unknown.join(", "),
                            super::protocol::DELIVERABLE_EVENTS.join(", ")
                        )),
                        false,
                    );
                }

                // Truncating silently would leave an agent subscribed to some
                // of what it asked for with a success in hand and no way to
                // tell which. The cap is a limit, and a request that exceeds
                // it is a request that failed.
                let remaining = MAX_SUBSCRIPTIONS.saturating_sub(self.subscriptions.len());
                if events.len() > remaining {
                    return (
                        AgentResponse::err(format!(
                            "{} subscriptions requested with room for {remaining};                              the limit is {MAX_SUBSCRIPTIONS}",
                            events.len()
                        )),
                        false,
                    );
                }
                self.subscriptions.extend(events.iter().cloned());
                (
                    AgentResponse::ok(serde_json::json!({
                        "subscriptions": self.subscriptions.iter().collect::<Vec<_>>()
                    })),
                    false,
                )
            }

            AgentRequest::Unsubscribe { events } => {
                for e in events {
                    self.subscriptions.remove(e);
                }
                (
                    AgentResponse::ok(serde_json::json!({
                        "subscriptions": self.subscriptions.iter().collect::<Vec<_>>()
                    })),
                    false,
                )
            }

            // The driver replaces this: only a host that renders frames has
            // timings, and a session sees neither.
            AgentRequest::GetPerformance => (
                AgentResponse::err("no host is driving this session, so no frame has been timed"),
                false,
            ),

            AgentRequest::Ping => (
                AgentResponse::ok(serde_json::json!({
                    "status": "pong",
                    "protocol_version": PROTOCOL_VERSION,
                    "framework": "dewey",
                })),
                false,
            ),

            AgentRequest::Quit => (
                AgentResponse::ok(serde_json::json!({"status": "quitting"})),
                true,
            ),

            AgentRequest::Screenshot { format } => {
                // Every format was answered with the UI tree, labelled with
                // whatever was asked for — so `format: "png"` came back as
                // `{"format": "png", "kind": "ui_tree"}`, which is a tree
                // wearing the wrong label. Rasterising for an agent is a
                // feature this crate does not have; saying so is better than
                // appearing to have it.
                if !matches!(format.as_str(), "json" | "text") {
                    return (
                        AgentResponse::err(format!(
                            "`{format}` is not a screenshot format here; this \
                             returns `json` for the UI tree or `text` for a \
                             stable rendering. Nothing rasterises pixels for an \
                             agent"
                        )),
                        false,
                    );
                }
                let tree = registry.export_tree();
                (
                    AgentResponse::ok(serde_json::json!({
                        "format": format,
                        "kind": "ui_tree",
                        "tree": tree,
                    })),
                    false,
                )
            }

            AgentRequest::BatchActions { actions } => {
                let mut results = Vec::new();
                for entry in actions {
                    match registry.find_node(&entry.agent_id) {
                        Some(node) => {
                            if let Err(e) = registry.validate_action_params(
                                &node.widget_type,
                                &entry.action,
                                &entry.params,
                            ) {
                                results.push(serde_json::json!({
                                    "agent_id": entry.agent_id,
                                    "action": entry.action,
                                    "status": "error",
                                    "error": format!("{}.{}: {e}", node.widget_type, entry.action),
                                }));
                            } else {
                                results.push(serde_json::json!({
                                    "agent_id": entry.agent_id,
                                    "action": entry.action,
                                    "status": "dispatched",
                                    "params": entry.params,
                                }));
                            }
                        }
                        None => {
                            results.push(serde_json::json!({
                                "agent_id": entry.agent_id,
                                "action": entry.action,
                                "status": "error",
                                "error": format!("Widget not found: {}", entry.agent_id),
                            }));
                        }
                    }
                }
                (
                    AgentResponse::ok(serde_json::json!({ "results": results })),
                    false,
                )
            }

            AgentRequest::Negotiate {
                client_version,
                capabilities,
            } => {
                let compatible =
                    *client_version >= MIN_PROTOCOL_VERSION && *client_version <= PROTOCOL_VERSION;

                let supported_caps: Vec<&str> = capabilities
                    .iter()
                    .filter_map(|c| {
                        if SERVER_CAPABILITIES.contains(&c.as_str()) {
                            Some(c.as_str())
                        } else {
                            None
                        }
                    })
                    .collect();

                // An incompatible client used to be told so inside a
                // successful response, so one checking `success` — which is
                // what a client checks — carried on regardless. The handshake
                // failing is the point of having one.
                let mut response = AgentResponse::ok(serde_json::json!({
                    "protocol_version": PROTOCOL_VERSION,
                    "min_protocol_version": MIN_PROTOCOL_VERSION,
                    "client_version": client_version,
                    "compatible": compatible,
                    "supported_capabilities": supported_caps,
                    "server_capabilities": SERVER_CAPABILITIES,
                    "framework": "dewey",
                }));
                if !compatible {
                    response.success = false;
                    response.error = Some(format!(
                        "client speaks protocol {client_version}; this server                          speaks {MIN_PROTOCOL_VERSION} to {PROTOCOL_VERSION}"
                    ));
                }
                (response, false)
            }
        }
    }

    /// Convert an injected event to a framework Event.
    pub fn convert_injected_event(event: &InjectedEvent) -> Option<crate::event::Event> {
        use crate::event::*;
        match event {
            InjectedEvent::Key { code, modifiers } => {
                let key_code = parse_key_code(code)?;
                let mut mods = KeyModifiers::empty();
                for m in modifiers {
                    match m.to_lowercase().as_str() {
                        "shift" => mods |= KeyModifiers::SHIFT,
                        "ctrl" | "control" => mods |= KeyModifiers::CONTROL,
                        "alt" => mods |= KeyModifiers::ALT,
                        "super" | "meta" | "command" => mods |= KeyModifiers::SUPER,
                        _ => {}
                    }
                }
                Some(Event::Key(KeyEvent::new(key_code, mods)))
            }
            InjectedEvent::MouseClick { x, y, button } => {
                let btn = match button.to_lowercase().as_str() {
                    "left" => MouseButton::Left,
                    "right" => MouseButton::Right,
                    "middle" => MouseButton::Middle,
                    _ => MouseButton::Left,
                };
                Some(Event::Mouse(MouseEvent {
                    kind: MouseEventKind::Click(btn),
                    position: crate::core::Position::new(*x, *y),
                    modifiers: KeyModifiers::empty(),
                }))
            }
            InjectedEvent::MouseRelease { x, y, button } => {
                let btn = match button.to_lowercase().as_str() {
                    "right" => MouseButton::Right,
                    "middle" => MouseButton::Middle,
                    _ => MouseButton::Left,
                };
                Some(Event::Mouse(MouseEvent {
                    kind: MouseEventKind::Release(btn),
                    position: crate::core::Position::new(*x, *y),
                    modifiers: KeyModifiers::empty(),
                }))
            }
            InjectedEvent::MouseMove { x, y } => Some(Event::Mouse(MouseEvent {
                kind: MouseEventKind::Move,
                position: crate::core::Position::new(*x, *y),
                modifiers: KeyModifiers::empty(),
            })),
            InjectedEvent::MouseScroll {
                x,
                y,
                delta_x,
                delta_y,
            } => Some(Event::Mouse(MouseEvent {
                kind: MouseEventKind::Scroll {
                    delta_x: *delta_x,
                    delta_y: *delta_y,
                },
                position: crate::core::Position::new(*x, *y),
                modifiers: KeyModifiers::empty(),
            })),
            InjectedEvent::TextInput { text } => Some(Event::TextInput(text.clone())),
            InjectedEvent::Resize { width, height } => {
                Some(Event::Resize(crate::core::Size::new(*width, *height)))
            }
            // Not an `Event`: it goes to `Model::handle_mobile`, which the
            // driver calls itself.
            InjectedEvent::Mobile { .. } => None,
        }
    }
}

fn parse_key_code(code: &str) -> Option<crate::event::KeyCode> {
    use crate::event::KeyCode;
    match code.to_lowercase().as_str() {
        "enter" | "return" => Some(KeyCode::Enter),
        "tab" => Some(KeyCode::Tab),
        "backspace" => Some(KeyCode::Backspace),
        "escape" | "esc" => Some(KeyCode::Esc),
        "space" | " " => Some(KeyCode::Char(' ')),
        "left" => Some(KeyCode::Left),
        "right" => Some(KeyCode::Right),
        "up" => Some(KeyCode::Up),
        "down" => Some(KeyCode::Down),
        "home" => Some(KeyCode::Home),
        "end" => Some(KeyCode::End),
        "pageup" => Some(KeyCode::PageUp),
        "pagedown" => Some(KeyCode::PageDown),
        "delete" | "del" => Some(KeyCode::Delete),
        "insert" => Some(KeyCode::Insert),
        s if s.len() == 1 => s.chars().next().map(KeyCode::Char),
        s if s.starts_with('f') => s[1..].parse::<u8>().ok().map(KeyCode::F),
        _ => None,
    }
}
