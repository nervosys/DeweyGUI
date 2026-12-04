# Agent Protocol Specification

Version: 2 (backward-compatible with v1)

This file is checked against the code: `tests/docs_conformance.rs`
deserialises every request example as an `AgentRequest` or `AgentEvent`, runs
each one, and compares the documented response fields with what the server
actually sends. An example here that names a field the protocol does not have
fails the build.

## Transport

Messages are exchanged as **JSON Lines** — one JSON object per line, delimited
by `\n`. Three transport options are available:

| Transport    | Feature flag   | Description                                                                             |
| ------------ | -------------- | --------------------------------------------------------------------------------------- |
| stdin/stdout | (always)       | Default. Agent writes requests to the application's stdin, reads responses from stdout. |
| TCP          | (always)       | `Program::with_agent_tcp`: one connection per agent while the window is open.           |
| WebSocket    | `ws-transport` | Optional. Bidirectional over a single WebSocket connection.                             |

## Authentication

stdin and stdout need none: only the process that started the application can
write to them. A network transport is different. On a desktop, loopback is
reachable by every local process, and on Android by every other application
on the device, so an open agent port lets any of them read the screen and
press buttons. With a token set (`Program::with_agent_auth` for TCP,
`WsTransport::with_auth`), the first line on a connection must be

```json
{"auth": "<token>"}
```

sent within 5 seconds. The answer is `{"auth":"ok"}`, and the protocol below
follows unchanged. Anything else — a wrong token, a request instead of the
handshake, a line too long, silence — is answered `{"auth":"denied"}` and the
connection is closed before any request reaches the application. One attempt
per connection.

`AgentAuth::generate()` makes a 256-bit token, written as 64 hex digits. Give
it to the agent out of band: the terminal that started the application, or a
file only its user can read. It never appears in the UI tree, a screenshot or
a log. Without a token a TCP listener serves whoever connects, and logs a
warning saying so.

## Framing

Every request is wrapped in a `RequestEnvelope`:

```json
{"id": "req-1", "request": {"type": "ping"}}
```

The `id` field is optional. When present, the response echoes it back for
correlation.

## Handshake (Negotiate)

On connect, the agent should negotiate capabilities:

```json
{"id": "1", "request": {"type": "negotiate", "client_version": 1, "capabilities": ["batch_actions", "state_diffs"]}}
```

Response:

```json
{"success": true, "id": "1", "data": {"protocol_version": 2, "min_protocol_version": 1,
 "compatible": true, "framework": "dewey", "client_version": 1,
 "supported_capabilities": ["batch_actions", "state_diffs"],
 "server_capabilities": ["state_diffs", "batch_actions", "screenshot", "ws_transport",
 "protocol_v2", "validate", "strict_validate", "tree_viewport", "conditional_tree",
 "accesskit", "performance"]}}
```

`supported_capabilities` is the subset of what you asked for that this server
has; `server_capabilities` is everything it has.

A client speaking a version outside `min_protocol_version..=protocol_version`
gets `success: false`. It used to be told `compatible: false` inside a
successful response, which a client checking `success` — which is what a client
checks — sailed straight past.

## Request Types

### ping

Health check / keepalive.

```json
{"type": "ping"}
```

```json
{"success": true, "data": {"status": "pong", "framework": "dewey", "protocol_version": 2}}
```

There is no `version` field. This line used to show one, holding `"1.0.0"`,
and was written as prose rather than as a fenced block — so the check that
compares documented responses against real ones never parsed it.

### quit

Request graceful application shutdown.

```json
{"type": "quit"}
```

### query_ontology

Discover available widget types. Optional filters:

```json
{"type": "query_ontology", "query": "button", "role": "Action"}
```

Returns an array of matching `WidgetSchema` objects.

### get_schema

Get the full schema for a specific widget type.

```json
{"type": "get_schema", "widget_type": "Button"}
```

```json
{"success": true, "data": {"name": "Button", "description": "A clickable button", "default_role": "Action", "tags": ["button", "click", "action"], "usage_hint": "Button::new(\"Save\").enabled(true)", "properties": [], "actions": [{"name": "click", "description": "Click the button", "params": [], "idempotent": true, "mutates": false, "returns": null, "shortcut": null}]}}
```

### get_tree

Get the current UI tree snapshot — a hierarchical representation of all
widgets and their states.

```json
{"type": "get_tree"}
```

Every reply carries a `version`. Pass the one you last saw as `since` and an
unchanged interface answers `{"unchanged": true, "version": N}` instead of
resending an identical tree:

```json
{"type": "get_tree", "since": 12}
```

This is the difference between a re-poll costing a render and a serialisation
and one costing a comparison — 100 ns against roughly 5 µs for a 100-row
interface, at 30 bytes instead of 31 kB. Re-polling is the commonest thing an
agent does, so it is worth threading the version through.

Pass `viewport` to be described only the widgets whose bounds intersect a
rectangle — the region the agent can actually see:

```json
{"type": "get_tree", "viewport": {"x": 0, "y": 0, "width": 480, "height": 800}}
```

The reply then carries `total_nodes` and `shown_nodes`, so a short list is
distinguishable from a window onto a long one. Without it the tree describes
every widget including those scrolled out of view: at 1000 rows that is 311 kB
against 9.0 kB clipped, and against 16.7 kB for a screenshot of the same
window.

Clipping happens after the frame is built, so it reduces what the agent reads
rather than what the framework builds — the reply's size stays flat as the list
grows but the time to produce it does not. A list long enough for that to
matter wants `VirtualList` in the view.

### validate

Check the rendered interface for structural faults — the ways a GUI can be
broken while compiling, rendering, and looking correct.

```json
{"type": "validate"}
```

```json
{"success": true, "data": {"ok": true, "errors": 0, "diagnostics": []}}
```

```jsonc
{"ok": false, "errors": 1, "diagnostics": [
  {"severity": "error", "code": "unaddressable_widget", "widget_type": "Button",
   "message": "1 `Button` widget(s) rendered without an id, so they are not
               hit-testable and no agent can act on them; give each one
               `.action(id, msg)`"}]}
```

Codes:

| code | severity | meaning |
| ---- | -------- | ------- |
| `unaddressable_widget` | error | an interactive widget rendered with no id: it has no hitbox, no tree node, and nothing to name |
| `duplicate_agent_id` | error | two widgets share an id, so an action naming it is ambiguous |
| `zero_size_widget` | error | bounds with no area — it cannot be seen or clicked |
| `offscreen_widget` | warning | bounds outside the window |
| `unadvertised_action` | error | a handler is bound to an action its widget does not publish, so an agent following the ontology would call a name that does nothing |
| `unhandled_action` | warning | a widget wired for some of its actions accepts the rest and silently ignores them |
| `unreadable_text` | error | text drawn at a WCAG contrast below 1.6 against the fill behind it |
| `positional_id` | warning | sibling ids are numbered by position, so removing one renames the rest |

Pass `strict` when the application is meant to be driven unattended:

```json
{"type": "validate", "strict": true}
```

Strict promotes every warning to an error and adds one code that is otherwise
silent:

| code | meaning |
| ---- | ------- |
| `unwired_widget` | the widget publishes actions and has a handler for none of them |

That is legitimate by default — an application may answer through
`Model::execute_action` instead — and it is also exactly how `Canvas`, `Chart`
and `RichText` came to accept `clear` and do nothing.

`validate` reports structure, and one thing about appearance: text drawn
against a flat fill it cannot be read against. It does not check contrast
against a gradient or an image, overlapping widgets, or whether the layout is
any good — it is not a substitute for looking at the interface.

### get_performance

Ask what the running interface costs per frame.

```json
{"type": "get_performance"}
```

```json
{"success": true, "data": {"host": "headless", "frames_total": 3, "frames_measured": 3, "last_frame": {"frame_number": 2, "total_ms": 0.41, "update_ms": 0.02, "render_ms": 0.39, "widget_count": 7}, "avg_frame_time_ms": 0.44, "max_frame_time_ms": 0.52, "measures": "..."}}
```

This is one of the questions reading the source cannot answer at any price.
The source says what the program could do; this says what it is doing, on this
machine, at this size, with this much data in it.

`host` says who measured. Under `egui` the numbers come from a display loop and
`avg_fps` is included. Headless there is no loop — a frame is rendered when an
agent asks for one — so frames per second would report how often the agent
spoke rather than how fast the interface is, and the field is left out.

`update_ms` is time in `Model::update` for the messages that frame delivered;
`render_ms` is `Model::view` and the painting it drove. Dewey has no separate
layout pass, so layout is inside `render_ms` and is not reported on its own.
`widget_count` is every node including nested ones, and is `null` when the host
rendered without building a UI tree — the default backend does that unless
`OntologyMode::EveryFrame` is set, and a count of zero would be
indistinguishable from an empty window.

`get_performance` does not render a frame to answer. Rendering one in order to
report what a frame costs would make the answer describe the question, so it
reports the frames that have already happened, and says `frames_measured: 0`
until one has.

Under a windowed host the frames counted are the ones the display loop drew.
An offscreen render done to answer a `get_tree` is not a frame anybody saw,
and mixing it into the same average would describe two different things at
once.

### get_state

Get the state of a specific widget by its `agent_id`.

```json
{"type": "get_state", "agent_id": "counter_label"}
```

```json
{"success": true, "data": {"agent_id": "counter_label", "widget_type": "Label", "role": "Display", "state": {"text": "Count: 0"}, "bounds": {"x": 0.0, "y": 40.0, "width": 480.0, "height": 40.0}}}
```

Absent fields are absent, not null: a widget with no accessibility label and no
capabilities sends neither key. The tree does the same, and on the commonest
read in the protocol it is the difference between 207 bytes and 176.

### execute_action

Invoke an action on a specific widget.

```json
{"type": "execute_action", "agent_id": "inc_btn", "action": "click", "params": {}}
```

```json
{"success": true, "data": {"status": "dispatched", "agent_id": "inc_btn", "action": "click", "params": null}}
```

### inject_event

Inject a synthetic event into the application event pipeline.

#### Key press

```json
{"type": "inject_event", "event": {"kind": "key", "code": "+", "modifiers": []}}
```

#### Mouse click

```json
{"type": "inject_event", "event": {"kind": "mouse_click", "x": 100, "y": 200, "button": "left"}}
```

The click lands on whatever the hit map says is under it, and the widget is
told where. A widget whose action takes a parameter reads it from the point:
a click three quarters along a 0..100 `Slider` means 75, and a click on the
second tab means the second tab.

A click that lands on the widget and on nothing in particular — below the
last row of a `List`, past the last tab — does nothing. So does a click on a
widget whose action a point cannot answer for: `set_text` needs text and
`scroll_to` needs a destination. Use `execute_action` for those; it carries
parameters and a click does not.

#### Mouse release

```json
{"type": "inject_event", "event": {"kind": "mouse_release", "x": 240, "y": 30, "button": "left"}}
```

A press, some movement and a release read as a drag: the application receives
`DragStart`, `DragOver`/`DragLeave` as the pointer crosses widgets, and then
either `Drop` — carrying the source id, the target id and the payload — or
`DragCancel` if it was let go over nothing. A press and release with no
movement between them stays an ordinary click.

Only a widget that offers a payload can start one, so most presses are just
presses.

#### Mouse move

```json
{"type": "inject_event", "event": {"kind": "mouse_move", "x": 150, "y": 250}}
```

#### Mouse scroll

```json
{"type": "inject_event", "event": {"kind": "mouse_scroll", "x": 100, "y": 200, "delta_x": 0, "delta_y": -3}}
```

#### Text input

```json
{"type": "inject_event", "event": {"kind": "text_input", "text": "Hello"}}
```

#### Window resize

```json
{"type": "inject_event", "event": {"kind": "resize", "width": 1280, "height": 720}}
```

#### Resize

```json
{"type": "inject_event", "event": {"kind": "resize", "width": 900, "height": 300}}
```

Changes the window the interface is laid out against, so the next `get_tree`
describes the new layout and `validate` measures `offscreen_widget` against the
new bounds. This is how a responsive layout is tested without opening a window.

#### Mobile

```json
{"type": "inject_event", "event": {"kind": "mobile", "event": "back"}}
```

What a phone does that a desktop has no event for. `event` is one of `back`
(the system Back button or gesture), `suspend` (sent to the background),
`resume` (brought back) and `low_memory`; anything else is an error. It reaches
`Model::handle_mobile` exactly as the phone's own event would, on any host —
the headless driver included, so an application's Back handling is tested
without a phone.

The reply's `data` says what happened: `consumed` is whether the application
handled it, and `running` whether it is still running. Back that the
application does not consume ends it, as Back on the first screen of an
Android application does, so `{"consumed": false, "running": false}` is the
last reply that session will get.

On a phone the protocol is served over TCP (`Program::with_agent_tcp`), and an
agent on the development machine reaches it through `adb forward tcp:7878
tcp:7878`. Every other application on the device can reach it too; see
[Authentication](#authentication) and [mobile.md](mobile.md).

### subscribe

Subscribe to server-pushed events. Available event types:
- `state_changed` — widget state changes (diff-only)
- `render_update` — UI tree changes
- `action_result` — action completion results

```json
{"type": "subscribe", "events": ["state_changed"]}
```

```json
{"success": true, "data": {"subscriptions": ["state_changed"]}}
```

### unsubscribe

```json
{"type": "unsubscribe", "events": ["state_changed"]}
```

### screenshot

Capture a snapshot of the current frame. Currently returns the UI tree in
JSON format.

```json
{"type": "screenshot", "format": "json"}
```

### batch_actions

Entries run in order and each takes the same path a single `execute_action`
does — the widget's handler first, then `Model::execute_action`. The batch
stops at the first failure and reports how far it got:

```json
{"applied": 1, "failed_at": 1, "results": [null]}
```

It is **not** atomic and nothing is rolled back: undoing a partial batch would
mean snapshotting an arbitrary application model, which nothing here can do.
An agent is told where the batch stopped instead.

Execute multiple actions in a single request:

```json
{
  "type": "batch_actions",
  "actions": [
    {"agent_id": "btn_a", "action": "click", "params": {}},
    {"agent_id": "slider_1", "action": "set_value", "params": {"value": 50}}
  ]
}
```

Response includes a `results` array with one entry per action.

## MCP

The same requests are available as MCP tools, one per request type, including
`validate` and `get_tree`'s `since`. See `McpServer`.

## Response Format

All responses share a common shape:

```json
{
  "success": true,
  "id": "req-1",
  "data": { ... },
  "error": null
}
```

| Field     | Type             | Description                                    |
| --------- | ---------------- | ---------------------------------------------- |
| `success` | `bool`           | Whether the request succeeded                  |
| `id`      | `string \| null` | Echoed request ID (if provided)                |
| `data`    | `object \| null` | Response payload                               |
| `error`   | `string \| null` | Error message (only when `success` is `false`) |

## Server-Pushed Events

Subscribe with `{"type": "subscribe", "events": ["state_changed"]}` and the
transport writes an event on the same stream — a further JSON line over stdio,
a further message over a WebSocket — after any request that changed something.
An event names the widget and carries its new state, so an agent does not have
to re-read the tree to find out what happened:

```json
{"type": "state_changed", "agent_id": "readout", "state": {"text": "count 1"}}
```

Only widgets whose state actually differs are reported, and a subscribed
session re-renders once per change rather than once per request. Nothing is
computed at all when nothing is subscribed.

Two events are deliverable: `state_changed` and `app_quit`. `subscribe` refuses
any other name rather than accepting it and leaving you waiting — `AgentEvent`
declares six variants and four of them are never sent. `*` subscribes to the
two that are.

When subscribed, the server pushes `AgentEvent` objects:

```json
{"type": "state_changed", "agent_id": "counter_label", "state": {"text": "Count: 5"}}
{"type": "render_update", "tree": { ... }}
{"type": "action_result", "agent_id": "btn_a", "action": "click", "result": {"clicked": true}}
{"type": "app_quit"}
{"type": "error", "message": "Widget not found: xyz"}
```

## Semantic Roles

Widgets are classified by role for ontology queries:

| Role         | Widgets                                                      |
| ------------ | ------------------------------------------------------------ |
| `Action`     | Button, Toolbar                                              |
| `Input`      | TextInput, TextArea, Slider, Select, ColorPicker, DatePicker |
| `Display`    | Label, ProgressBar, Image, Chart, RichText                   |
| `Toggle`     | Checkbox, Radio                                              |
| `Container`  | Container, Panel, Scroll, Splitter, Modal                    |
| `Navigation` | Menu, Tabs, CommandPalette                                   |
| `Data`       | List, Table, Tree, VirtualList                               |
| `Feedback`   | Tooltip                                                      |
| `Drawing`    | Canvas                                                       |
