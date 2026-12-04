# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Changed

- **Tasks run off the UI thread, on every host.** `Command::Task`,
  `TaskWithTimeout` and `TaskCancellable` were documented as asynchronous and
  every host ran them inside `Model::update`: a task that slept froze the
  window, `TaskWithTimeout` blocked the frame for up to its whole timeout, and
  `TaskCancellable` finished before its token could be used. Each now runs on
  a thread of its own; its message reaches `update` at the start of a later
  frame, and an idle window is woken for it. `TaskWithTimeout` delivers
  whichever finishes first and drops the other.

  Code that relied on the old behaviour notices two things. A task's result is
  no longer in the model the moment `update` returns — `HeadlessDriver`
  delivers it before the next request, or call `wait_for_tasks`. And several
  tasks now finish in any order, so a sequence (a reply arriving word by word)
  belongs in one `Command::Stream`, as `examples/chat.rs` now does.

### Added

- **Runtime permissions.** `Command::request_permission(name, then)` delivers
  a `PermissionAnswer`: `Granted`, `Denied` (asking again shows the dialog
  again) or `Blocked` (only Settings can change it). Backends: Android's
  dialog through `DeweyActivity`'s new `onRequestPermissionsResult`;
  `NothingToAsk` on the desktop; `NoPermissions` on iOS and the web; and
  `ScriptedPermissions` in the headless driver, which grants unless told
  otherwise and records what was asked. `with_permissions` on `Program`,
  `AgpuProgram` and `HeadlessDriver`.
- On Android with `DeweyActivity`, the first notification sent without
  `POST_NOTIFICATIONS` waits for the user's answer and posts if allowed,
  instead of being dropped.
- **Dialogs on Android.** `Command::open_file`, `save_file` and
  `message_box` show the system's document picker and an `AlertDialog`,
  through `DeweyActivity`'s new `onActivityResult` and a hop to the UI
  thread. Open answers with copies of the picked documents in the cache
  directory. Save answers with a file there that is copied into the chosen
  document whenever a write to it is closed. Directory picking is not
  supported. Without `DeweyActivity` (no JDK at build time), dialogs still
  answer as if cancelled.
- **Deep links.** `Program::on_deep_link(["notes"], Msg::Link)`, also on
  `AgpuProgram` and `HeadlessDriver` (`open_deep_link` opens one in a test),
  and the `deep_link` module (`scheme`, `has_scheme`, `from_args`). On Android
  `scripts/mobile.py` adds a `VIEW` intent filter for each scheme in
  `deep_links = [...]`. A link reaches `update` from the intent that starts
  the application or, through `DeweyActivity`, one that arrives while it
  runs. On Windows and Linux the window hosts deliver the launch argument
  with a listed scheme. macOS and iOS do not deliver links.
- `scripts/mobile.py` makes the activity `singleTask`, so an intent from
  another task reaches the running activity instead of starting a second.
- **Notification tags.** `Notification::tag(id)`: a newer notification with
  the tag replaces the one showing, `Command::cancel_notification(id)`
  removes it, and a tap on it reaches `update` through
  `Program::on_notification_tap` (also on `AgpuProgram` and
  `HeadlessDriver`). Android and Linux; Windows and macOS ignore the tag.
  `Notification::lock_screen(LockScreen::Redacted(text) | Hidden | Show)`
  sets Android's lock-screen visibility. `NotificationLog` gains `showing()`
  and `cancelled()`, and `HeadlessDriver::tap_notification` taps one in a
  test. `NotificationBackend::notify` now takes a `NotificationTaps` to
  report taps through, and the trait gains `cancel`, defaulting to `false`.
- `scripts/mobile.py` compiles `scripts/android/DeweyActivity.java` when it
  finds a JDK and makes it the application's activity: `NativeActivity`
  plus the `onNewIntent` a running application hears a tap through.
- `Command::Stream` and `MsgSender`: a closure on its own thread sends any
  number of messages, in order. `send` returns `false` once the application
  has ended. `Command::task` and `Command::stream` build them without
  `Box::new`.
- `Program::sender` (and `AgpuProgram::sender`, `HeadlessDriver::sender`): a
  handle a long-lived worker uses to post messages from any thread — a socket
  reader, a sync loop, a push channel — instead of being polled on `Tick`.
- `HeadlessDriver::wait_for_tasks`, `deliver_posted` and `running_tasks`.
- **Clipboard.** `Command::copy_text` writes before the next command runs, so
  a paste later in the same update sees it; `Command::read_clipboard` reads
  on a task thread. The system clipboard on the desktop (`arboard`, already
  in the build through eframe), `ClipboardManager` over JNI on Android, and
  an in-memory clipboard in `HeadlessDriver`, so a test never touches the
  machine's. `Program::with_clipboard` (and agpu's and the driver's) sets
  another; `clipboard::{ClipboardBackend, MemoryClipboard, NoClipboard,
  SystemClipboard}`. Text only. No clipboard on iOS yet.
- **Notifications.** `Command::notify(Notification::new(title).body(..))`
  shows a system notification from a task thread. With the new
  `notifications` feature the desktop posts through `notify-rust` 4.15 (later
  releases need Rust 1.89): a toast on Windows, Notification Center on macOS,
  the freedesktop service over zbus on Linux. Android posts through
  `NotificationManager` whenever the `mobile` host runs there, on one
  channel, and asks for `POST_NOTIFICATIONS` the first time it is missing;
  a tap brings the running application forward. The headless driver keeps a
  `NotificationLog` instead of showing anything. `Program::with_notifications`
  (and agpu's and the driver's) sets another backend. A tap does not reach
  `update` yet.
- `scripts/mobile.py` reads `permissions = [...]` from the package's
  `[package.metadata.dewey.mobile]` into the manifest; short names mean
  `android.permission.*`. The notes example declares `POST_NOTIFICATIONS`
  and has Copy, Paste and Remind buttons.
- **Dialogs that open.** `Command::open_file`, `save_file` and `message_box`
  show a dialog on a task thread and deliver the answer as a message; the
  window keeps drawing meanwhile. The new `dialogs` feature adds
  `NativeDialogBackend` over `rfd` 0.17 (0.18 needs Rust 1.92): the system
  dialogs on Windows and macOS, the XDG portal on Linux. Without the feature,
  headless, and on phones, every dialog answers as cancelled.
  `Program::with_dialogs` sets another backend, which is how a test answers
  one. Until now `dialog.rs` was types only and the runtime never called a
  backend.

- **Phones, behind the new `mobile` feature.** `Program::run_mobile` runs an
  application on Android (a NativeActivity, entered through
  `dewey::android_main!`) and on iOS, over winit and egui-wgpu, and in a
  phone-sized desktop window for development. Android was run on an API 36
  emulator; iOS compiles and has never been run. See `docs/mobile.md`.
  - `Model::handle_mobile(MobileEvent)` for `Back`, `Suspended`, `Resumed`,
    `LowMemory` and `InsetsChanged`. Back the application does not consume
    ends it.
  - `mobile::TouchInterpreter`: a tap clicks on lift, travel past the slop
    scrolls whatever is under the finger, travel from something draggable
    drags it, and a held finger is a secondary click. Platform-free and
    tested headless.
  - The safe area (`mobile::Insets`) is applied to layout, hit-testing and the
    agent's tree. On Android it is read from `WindowInsets` over JNI, with the
    keyboard counted, since under Android 15's edge-to-edge the activity's
    content rectangle is the whole screen.
  - A focused `TextInput` raises the on-screen keyboard and a tap elsewhere
    lowers it; IME commits arrive as `Event::TextInput`.
  - `backend::mobile::MobileShell`, the platform-free half, which runs the
    default backend's own frame. `tests/mobile_shell.rs` drives it headless.
  - In the emulator the backend draws with GL: its Vulkan driver took a second
    per frame, long enough for Android to drop typed keys as stale.
    `WGPU_BACKEND` overrides the choice.
- `Program::with_agent_tcp(addr)`: the agent protocol over TCP while the window
  is open, which is how an agent reaches a phone (`adb forward`). Without
  `with_agent_auth`, anything that can reach the port can operate the
  application, and the listener logs a warning saying so.
- **A token for the network transports.** `Program::with_agent_auth` and
  `WsTransport::with_auth` take an `agent::AgentAuth`. The first line on a
  connection must then be `{"auth":"<token>"}` within 5 seconds, compared in
  constant time; anything else is answered `{"auth":"denied"}` and closed
  before a request reaches the model. `AgentAuth::generate` makes a 256-bit
  token from the OS (`getrandom`, already in the build through eframe), and
  its `Debug` output is redacted. A refused agent costs the next one nothing:
  `WsTransport`, which serves one connection, waits for another instead of
  ending. IronChat had put a token proxy in front of Dewey's port, which left
  that port open to a local scan; the handshake is the proxy's own, so its
  agents work against Dewey's port unchanged.
- An `inject_event` kind, `{"kind": "mobile", "event": "back"}` (also
  `suspend`, `resume`, `low_memory`), answered with whether the application
  consumed it and is still running. Works on `HeadlessDriver`.
- `scripts/mobile.py`: `doctor`, and `android build|run`, which build, sign and
  install an APK with cargo-ndk, aapt2, zipalign and apksigner, with no Gradle.
  The generated manifest opts out of predictive back, under which API 36 never
  delivered Back to a native activity.
- `examples/mobile`, Dewey Notes, the application all of the above was checked
  against.
- `HitMap::hits`, everything under a point topmost first, and
  `Handlers::apply_scroll_under`, which routes a scroll through it.
- CI builds the mobile feature for Android (both ABIs, and an APK) and for iOS
  (compile only).

- `PlatformTray`, behind the new `system-tray` feature: a real tray icon on
  Windows, macOS and Linux over `tray-icon` 0.24, implementing the
  `TrayBackend` trait that until now had no implementation but the null one.
  Menus, submenus, separators and check items are translated from Dewey's
  vocabulary, and the platform's own menu ids are mapped back to the ids the
  application chose, so `MenuItemClicked` carries `"quit"` rather than a
  number. On Linux the icon is a `StatusNotifierItem` published through
  libappindicator, which needs a GTK main loop: it gets a thread of its own
  running `gtk::main`, and that thread owns the only menu, because `muda`
  numbers items from a process-wide counter and a second menu built on the UI
  thread would share no id with the one on screen. `set_menu` and `set_tooltip`
  leave the request for it to pick up. A desktop with no tray leaves `show`
  returning an error and the application running without an icon; a session
  with no display is declined before the thread is spawned, since `gtk::init`
  there blocks for tens of seconds rather than reporting failure.

  The runtime still does not construct or poll a tray, which is the other half
  of what was reported: an application owns a `PlatformTray` and drives
  `poll_event` from its own `Model::update`.

  Contributed by the Tabinator build, which had been carrying this code
  privately since there was no backend to use.

  Merged from the `system-tray` branch on 14 September, after 1.2.0 was cut.
  Its CHANGELOG entry was written under `[Unreleased]` before 1.1.0 existed,
  so merging placed it inside the 1.1.0 section — a release tagged six days
  before this code reached master. Moved here, where it belongs.

### Fixed

- **A right-click pressed a button, on every host.** Each host activated on
  `MouseEvent::is_click`, which is any button. On a phone a long press is a
  secondary click and pressed what it was held on. Hosts now use
  `MouseEvent::is_primary_click`, and `backend_parity` checks that none goes
  back.
- **A scroll over a list's rows did not reach the list, on every host.** It was
  routed to the topmost widget under the pointer, which was a row, and rows do
  not scroll. A list of buttons scrolled only in the gaps between them.
  Scrolls now walk everything under the pointer until something scrolls.
- **The default backend reported every wheel turn at (0, 0)**, so a scroll
  reached whatever was in the top-left corner. It reads the pointer now.
- **Two scrolls in one frame moved a list once** in the default backend: each
  computed its target from the offset the frame was drawn with. Adjacent
  scrolls at one position are merged before they are routed.
- **The `system-tray` feature was compiled by no CI job.** A whole platform
  backend arrived declared, documented and unbuilt, which is the hole
  `ws-transport`, `derive` and `agpu-backend` were added to CI to close. It is
  on the cross-platform job now — Windows and macOS need no system packages,
  while Linux would need `libgtk-3-dev` first.

  On its first run it earned the place: `every_menu_id_maps_back_to_the_one_
  the_application_chose` builds a real platform menu, and `muda` panics inside
  itself on a headless macOS runner rather than returning an error. It is
  `#[ignore]`d with the reason and the command to run it on a machine with a
  desktop session.

- An intra-doc link in `src/tray.rs` pointed at `PlatformTray`, which exists
  only behind the feature, so the default doc build CI runs could not resolve
  it. That was the Documentation job the PR had been failing.

## [1.2.0] - 2026-09-09

One question, asked properly: **what does a widget promise an agent, and is it
true?**

The ontology is now in the doc comments, because twelve paid runs showed that
is where a model looks — it read `examples/counter.rs` in every run and queried
the ontology in none. Each of the 29 widgets carries an Agent view block giving
its role, its actions with their parameter names, the state it publishes, its
capabilities, and which actions are safe to repeat. The blocks are generated
from each widget's own answers and a test fails the build when they drift.

Writing them down showed that some of the promises were false.

`Button::click` was declared non-mutating, which `AgentAction` turns into
*idempotent* — every button click in Dewey told an agent that retrying it was
safe. It also made the commonest control in any interface invisible to the
strict check that finds controls wired to nothing, and behind it were **eight
dead buttons across four examples**, including every button in `counter`, the
first Dewey code most agents read, and the Send button in `chat`, which worked
for a person through hand-written rect arithmetic and not for an agent at all.

Asking the same of the other 47 actions found `CommandPalette::execute` and
`Toolbar::click_item`. Asking it of the seven `Discoverable` implementors
outside `src/widget/` — the ones that really do run `execute_action` — found
`open_file`, `save_file` and `message_box`. Retrying a file save is not
idempotent.

Six false promises, and three guards so the next one is caught: the blocks must
match the code, the read-only set is written down, and a new `Discoverable`
fails the build until it is covered.

Everything below is the detail.

### Fixed

- **Two more actions were declared safe to repeat when they are not.** Having
  found `Button::click` marked non-mutating, the same question was put to all
  48 actions on the built-in widgets — by asking the objects, not by reading
  the source, after two attempts to parse the flag out of the text got it
  wrong in both directions.

  Seven were non-mutating. Four are genuine queries. `CommandPalette::execute`
  runs a command by id and `Toolbar::click_item` activates an item; both are
  now mutating. Both had the two consequences `click` had: an agent was told
  retrying them was safe, and the strict `unwired_widget` check could not see
  a palette or toolbar wired to nothing.

  `CommandPalette::search` stays a query: searching twice with one query gives
  one answer, which is what idempotent means here.

- **Three dialog actions promised the same thing, and the audit had missed
  them because it only looked at widgets.** `Discoverable` is implemented by
  seven types outside `src/widget/` — and those are the ones the trait's own
  documentation names as owning durable state, so unlike a widget they really
  do run `execute_action`. A wrong flag there is a promise an agent acts on
  directly.

  `open_file`, `save_file` and `message_box` were declared non-mutating and so
  idempotent. Retrying any of them opens a second dialog; retrying `save_file`
  after a timeout is how a file gets written twice. All three are mutating now.

  The other eleven implementors were right: `theme::get_token`,
  `i18n::translate`, `window::list`, `profiling::snapshot`, `plugin::list`,
  `tray::poll_event` and the rest all read and change nothing.

- **The Agent view blocks now say which actions are safe to repeat.** Every
  block opens with "Every action changes state unless it says otherwise", and
  the four widgets with a genuine query mark it: `list_items` on `Toolbar`,
  `list` and `search` on `CommandPalette`, `get_color`, `get_visible_range`.

  It is one word per action and it is the fact this crate got wrong six times.
  An agent deciding whether to re-send a call after a timeout now reads the
  answer in the file it was already reading, rather than inferring it from the
  action's name — which is how `execute` and `click_item` came to look safe.

- **The audit's scope is now checked instead of remembered.** Both lists in
  `tests/agent_view.rs` are written by hand, which is precisely how three
  defects stayed hidden: each round was scoped by an assumption nobody
  examined — first "the widget files", then "the built-in widgets".

  `the_lists_above_are_every_discoverable_there_is` walks the source for every
  `impl Discoverable` and fails on one no test builds, so a new widget cannot
  arrive without an Agent view block and a `mutates` check. It also fails the
  other way, on a listed type that no longer implements the trait.

  It skips doc comments, because the first time this was done by grep it found
  a `Badge` and an `Editor` that do not exist — they are worked examples in
  `src/widget/mod.rs`. The one real gap it turned up was `DatePickerState`.

- **The read-only set is now written down.**
  `only_genuine_queries_are_declared_repeatable` pins the five actions that may
  call themselves non-mutating and fails on any sixth, so adding one takes an
  argument rather than a default. It also asserts no action claims to both
  mutate and be idempotent. Verified by regressing `click` and watching it
  fail.

- **`Button`'s click was declared non-mutating, and eight dead buttons were
  hiding behind it.** `AgentAction::simple("click", ..., false)` set
  `mutates: false` and, because `simple` derives `idempotent: !mutates`, also
  advertised every button click to agents as **idempotent** — retrying one
  after a timeout was declared safe. On a Submit button it is not.

  The second consequence was worse. The strict `unwired_widget` check exists
  to find controls wired to nothing, and it only considers *mutating* actions,
  so the commonest control in any interface was the one it could not see.
  Correcting the flag surfaced eight dead buttons across four examples:

  | example | buttons that did nothing when clicked |
  |---|---|
  | `counter` | `increment_btn`, `decrement_btn`, `reset_btn` |
  | `canvas_drawing` | `btn_square`, `btn_circle`, `btn_clear` |
  | `chat` | `send_btn` |
  | `showcase` | `demo_btn` |

  `counter` is the one that matters: twelve paid runs read it in every single
  run, so it is the first Dewey code most agents see, and it was teaching a
  button that hit-tests and does nothing. It worked by keyboard only.

  `chat` is the most interesting. Its Send button *did* work for a person, via
  hand-written rect arithmetic in `handle_event` — and not for an agent, which
  is exactly the split between the two paths this framework exists to remove.
  It now uses `.action(...)`, and the stored rect and the hit-test that read it
  are gone.

  `showcase` carried a comment reading "Every widget here is wired", added
  earlier in this range while `demo_btn` directly above it was not. The comment
  now says why the check let it through.

- **`examples/counter.rs` says what it demonstrates.** It had a one-line
  header. Being the most-read file in the repository, it now states the three
  facts a reader needs: `.action(id, msg)` names a widget and gives it
  behaviour at once so a person and an agent take one path; a widget with no id
  can be operated by nobody; and an id alone is not enough, which is the
  mistake this very file was making.

### Added

- **The ontology, written into the source comments an agent reads.** Every
  built-in widget now carries an **Agent view** block in its doc comment: the
  role it publishes, the actions it accepts with their parameter names, the
  state fields it exposes, and its capabilities.

  This is the direct consequence of the runs. A model meeting this crate reads
  `examples/counter.rs`, `agent_headless.rs` and `llms.txt`; it does not query
  the ontology while writing code, and being told to did not change that. So
  the ontology has to be where the reader already is — which means prose, in
  the files.

  Written twice, it can disagree with itself, and a comment that lies about an
  interface is worse than none. So `tests/agent_view.rs` builds all 29 widgets,
  asks each the same questions the protocol asks, renders the block those
  answers imply, and fails the build on any difference. Verified by breaking it
  three ways: a block that overstates the actions, a block deleted, and — the
  one that matters — an action renamed in code with the comment left behind.
  Regenerate with `DEWEY_AGENT_VIEW=print cargo test --test agent_view --
  --nocapture`.

  Two details the generator gets right that a person writing these by hand
  would not. Capability payloads are reduced to the variant name, because
  `Toggleable { state: false }` would bake one throwaway instance's value into
  a doc about the type. And a widget with a companion `…State` says so —
  `TextInput` publishes only its placeholder, because the text belongs to the
  application, and a bare field list would have implied otherwise.

### Fixed

- **`benches/agentic/subject` documented a flag it never parsed.** Its header
  names `--serve` and `--mcp` as the two ways to talk to it. The code tested
  for `--truth` and `--mcp` and served on anything left over, so `--serve`
  worked by falling through and `--nonsense` started the server just the same.

  That is precisely the defect this benchmark exists to look for — something
  documented, plausible, and not actually wired — sitting in the program the
  benchmark points at, written the day before by the person looking for it.

  The flags are parsed now: one of `--serve`, `--mcp`, `--truth`, or no
  argument to serve. Anything else, including two conflicting flags, prints
  what it expected and exits 2 rather than quietly choosing.

### Documentation

- **ROADMAP.md now says what the runs found, including where it was wrong.**
  "Known limits" opened by predicting that an untrained model reads the source
  instead of asking, and was built on the thesis that the fix is the text a
  model reads before it decides.

  Half of that held. An agent writing a Dewey application does go around the
  ontology — zero calls in twelve runs — but not to the source: it reads the
  examples and `llms.txt`, and only three reads in twelve runs touched `src/`.

  The thesis did not hold. The arm with the instructions delivered behaved
  exactly like the arm without, and the additionally warned arm like both. What
  moved behaviour was not persuasion but the absence of an alternative: given a
  running program and a question only it can answer, the agent asks, and typed
  tools make asking cheaper than a raw pipe. The levers are kept because they
  are cheap and because the tooled arm is genuinely cheapest for driving — not
  because they change a writing agent's mind.

  The last open box in that section — "the run itself costs money and has not
  happened, so there are no numbers yet" — is closed with the numbers.


## [1.1.0] - 2026-09-08

Forty-eight commits. Two defect patterns and one method, and the question the
project is built on answered with money rather than argument.

**Something reported success and did nothing.** A click carries a point; every
host passed `null` as the action's parameters and fourteen widgets applied their
handler's `unwrap_or` instead — a 0..100 slider went to 0 wherever you clicked.
A button inside a modal could not be pressed. A `Tree`, a `Menu`, a `Select`, a
`Tooltip` and a `ColorPicker` could be operated by an agent and by no person, or
described more than they drew. A wheel turn reached no widget at all.
`Event::DragDrop` could be delivered by no host. Nine widgets in this
repository's own examples advertised actions with no handler.

**Something could not be tested, so it was not.** The stdio transport, the MCP
loop and the examples each owned stdin, stdout or a window. All of them turned
out to be correct; the risk was never that the code was broken, but that nothing
would have said so.

**And the method that found most of the rest: distrust a passing check.**
`both_backends_handle_every_command` asked whether each host *mentioned* each
variant, and a `log::debug!` mentions it. The documented-response check had a
floor of one pair. `examples_validate` read source text and never ran an
example.

The question: **does an agent use the ontology?** Twenty-four paid runs, $19.15.
Writing an application — twelve runs, zero ontology calls, 1.000 every time,
reading two examples and `llms.txt`. Driving one it did not write — twelve runs,
12/12 correct, and the arm with the MCP server the cheapest of three. Typed
tools earn their keep for agents that operate an interface and appear not to for
agents writing code. One model, n=4 per arm; read it as a direction.

Everything below is the detail.

### Performance

- A `UiNode` no longer sends what it has nothing to say about. Every node was
  paying a fixed toll for `"agent_id":null`, `"capabilities":[]`,
  `"label":null` and `"children":[]` — four facts an agent reads just as well
  from their absence — on the most expensive call in the protocol. Skipping
  them took this project's TodoMVC benchmark from **3471 bytes to 2679, and
  2021 estimated tokens to 1599**, with nothing removed that an agent could
  read. A 1000-row tree went from 401 kB to 311 kB, and the same list through
  a `viewport` from 11.7 kB to 9.0 kB.

  The economics move with it. The nine-step task priced in
  `observation_cost.rs` costs 2679 tokens asking against 3655 reading the
  source and looking at screenshots, so the penalty for not knowing the
  application describes itself went from **18% to 36%**. Break-even against
  reading the source once went from nine observations to **six** for the egui
  TodoMVC and from five to **two** for the Dewey one — which is the lever that
  matters, because a model is persuaded by an ontology being cheaper far more
  reliably than by being told to use it.

  Every skipped field carries `serde(default)`, so a reply that omits them
  still reads back; `tests/integration.rs` holds a tree reply to containing no
  `null`, `[]` or `{}` at all, and holds the round trip.
- `get_tree` builds the reply as bytes rather than as a `serde_json::Value`
  that is then serialised. For a 100-row interface the intermediate `Value`
  cost 379 µs of 557. The transports use `process_request_json`, which skips
  it: the reply an agent receives went **557 µs → 87 µs**, against egui's
  AccessKit tree at 264 µs. `process_request` still returns a `Value`, since an
  in-process caller wants to inspect the reply rather than send it.

- `get_tree` takes a `viewport` and describes only the widgets whose bounds
  intersect it. The tree previously described every widget in the interface,
  including those scrolled out of sight — measured against a screenshot of the
  same 1000-row application it was 35× larger and 3.7× slower, the one axis
  where a structured observation lost outright to a picture. Windowed, the same
  list is **9.0 kB against a screenshot's 16.7 kB, and 971 µs against
  1.53 ms**. The reply carries `total_nodes` and `shown_nodes` so an agent can
  tell a short list from a window onto a long one, and a container is kept when
  any descendant is visible. Clipping happens after the frame is built, so a
  list long enough for that to matter still wants `VirtualList` in the view.

- `query_ontology` serves the widget catalogue from cached bytes rather than
  cloning a `serde_json::Value` per request.

- `get_tree` accepts `since`, the `version` from a previous reply, and answers
  `unchanged` without rendering or serialising anything when the interface has
  not moved: **11.0 µs → 100 ns, 110× less**. Polling until something changes
  is the common agent pattern, and it was previously the most expensive thing
  an agent could do. The version advances on any request that could mutate the
  model; it is deliberately over-eager, since a needless refresh costs time
  while a missed one would hand an agent a stale screen.

- The headless driver no longer re-renders the application for requests that do
  not read the UI tree. `query_ontology` and `get_schema` are answered from the
  registry alone and dropped from ~1.1 µs to below timer resolution; the
  five-step agent loop went from 11.9 µs to 8.2 µs.

- `UiNode::widget_type`, `UiNode::agent_id`, and hit-map ids are now
  `Cow<'static, str>` instead of `String`. Every call site passes a string
  literal, so agentic frames no longer allocate a `String` per widget per
  field: 18.0 → 11.0 allocations per row (−39%).
- `UiNode::state` is now a `Properties` vector with borrowed keys rather than a
  `serde_json::Value`. Widgets built a `serde_json` map every frame and
  allocated a `String` for each key, though the keys are string literals baked
  into the widget; `Properties` serializes identically but costs one vector
  allocation and no key allocations: 11.0 → 8.0 allocations per row (−27%),
  3173 → 2308 bytes. Agentic frame build improved 23% at 100 rows and 21% at
  1000 rows.
- Widgets now build their `UiNode` at the end of `render`, after painting has
  finished borrowing their fields, so owned values move into the state instead
  of being cloned. `json!(expr)` takes its argument by reference, so
  `json!(self.text)` cloned the string every frame — and `List`, `Select`, and
  `Tabs` cloned an entire `Vec<String>` every frame, one allocation per item.
  8.0 → 6.0 allocations per row; 18.0 → 6.0 (−67%) cumulatively. Node
  registration still follows render order. `Table` and the four widgets with
  early returns in `render` were left unchanged.
- `UiNode` shrank from 304 to 176 bytes (−42%). `Accessibility` is 136 bytes of
  mostly-`None` options and was stored inline in every node, though no widget
  in the library sets it; it is now `Option<Box<Accessibility>>`. Bytes
  allocated per row fell 2290 → 1767 (−23%) with the allocation count
  unchanged. The JSON wire format is unchanged.
- `OntologyMode` decides when the ontology tree is built, and defaults to
  `OnDemand`: the tree is built on the next agent query by a paint-free `view`
  pass rather than during every rendered frame. A UI at 60 fps queried 5 times
  a second spends 1.9× less on the ontology at 1000 rows and 3–4× less at 5000.
  `Model::view` takes `&self`, so the pass has no side effects and the tree is
  built from current model state rather than the last painted frame.
  `EveryFrame` restores the previous behavior; `Disabled` skips it entirely.
- `runtime::build_ontology_tree` builds a tree from a model without painting.
- `Frame::with_ontology` and `Frame::ontology_enabled` let a frame skip
  building the tree. Widgets check before constructing a `UiNode`, so the cost
  is skipped rather than discarded: 18.0 → 4.0 allocations per row and
  3210 → 598 bytes (−81%). Hit-testing and painting are unaffected.

### Added

- **`t3-inspect`: the task that asks the half the other two cannot.** Written,
  self-checked and not yet run.

  The twelve runs of 8 September came with a caveat, and checking it turned up
  a mistake in the write-up published an hour earlier: `t2-todo` is a writing
  task as well. Both existing tasks hand the agent a specification and score
  the program it returns, so **neither ever puts a running application in
  front of it** — and the claim that `t2-todo` would ask the driving question
  was written without reading it. Corrected in both places it appeared.

  `benches/agentic/subject/` is an application the agent does not write. Its
  to-do list is built from a seed chosen at startup; the seed is never given
  to the agent and the source is identical every run, so the answer moves and
  the code does not. Reading the source cannot produce it; one `get_tree`
  can. The subject serves the JSON Lines protocol on stdin, and `--mcp` wraps
  the same model as an MCP server — so in that arm the tools point at *this*
  application rather than at an empty catalogue, which is what makes the arm
  mean anything for a driving task.

  `runner/selftest_drive.py` runs in CI and costs nothing. It checks the
  answer is reachable by asking, that 120 seeds give 8 distinct answers while
  the source stands still, that always guessing the commonest answer scores
  only 27%, and that the prompt leaks neither seed nor answer. Nine harness
  defects have been paid for at about a dollar each; this is where the tenth
  is cheap.
- **The agentic benchmark has run. Twelve valid runs, $11.98, and the answer is
  no.** Four runs in each of three arms on `t1-counter`. Every run built and
  scored 1.000. **Not one consulted the ontology.**

  The `mcp` arm is the result that matters: the server reported `connected` in
  all four runs, its tools were listed, and `initialize` delivered the
  instructions saying the application describes itself and the source need not
  be read. The model then used `Bash`, `PowerShell`, `Read` and `Write`, and
  **never invoked a single `mcp__` tool**. Naming tools in front of a model
  does not make it reach for them, and nothing was lost by not asking — the
  scores are identical across arms.

  What it read instead is the more interesting half: `examples/counter.rs` (12
  reads across the twelve runs), `examples/agent_headless.rs` (9), `llms.txt`
  (7). Only three reads touched `src/` at all. It did not grind through the
  crate; it read the curated static files this project already maintains, and
  preferred a good example to a live interface.

  The scope is narrow and the README says so. `t1-counter` is a **writing**
  task: there is no running application, so `get_tree`, `get_state`,
  `screenshot` and `validate` had nothing to point at, and the driving case —
  everything `observation_cost` prices — was never exercised. One model, one
  task, n=4 per arm, and a task too easy to separate the arms on quality.

  A ninth harness defect surfaced on the first paid run and cost it: Windows
  decoded the agent output as cp1252, hit a byte it could not map, the reader
  thread raised inside `subprocess`, `proc.stdout` came back `None` and the
  batch died on the next run with an `AttributeError`. `encoding="utf-8"` and
  `errors="replace"` now, because a transcript is evidence and a mangled
  character is worth more than a lost run.
- **`--dewey-validate`**: any application built with this crate can prove its
  first frame is operable and exit, without opening a window. `Program::run`
  checks for it before starting eframe, renders once through `HeadlessDriver`,
  prints the strict diagnostics and exits non-zero if any is an error.

  It exists because the examples were compiled and never run. Eleven windowed
  binaries, and `tests/examples_validate.rs` read their source text for two
  mistakes visible from outside — which is not the same as asking the interface
  whether it works. Asking found faults in three of the six:

  | example | widgets advertising actions with no handler |
  |---|---|
  | `canvas_drawing` | `drawing_canvas` |
  | `chat` | `chat_input`, `chat_scroll` |
  | `showcase` | `demo_canvas`, `demo_checkbox`, `demo_list`, `demo_select`, `demo_tree`, `radio_a` |

  Nine widgets, all now wired. The showcase is what an agent reads to learn
  what these widgets do, and six of them reported success and changed nothing —
  the defect this whole project exists to catch, shipping in its own
  demonstration.

  `scripts/check.sh --all` and CI run every windowed example with the flag, so
  a demonstration that stops working fails the build rather than waiting for
  somebody to open it.
- **Drag-and-drop, which no host could deliver.** `Event::DragDrop` shipped in
  v1.1 with a complete vocabulary — five kinds, four payload types, a source
  and a target — and nothing produced any of it. The agpu backend converted an
  `agpu::Event::DragDrop` that the agpu crate never constructs; the default
  backend had no drag path at all; and the protocol could not inject a release,
  so `handle_event` was never called with one, on any host, by anybody.

  A drag is not an event a backend reports. It is a reading of three ordinary
  ones — a press, some movement, a release — and that reading is what belongs
  in one place: `drag::DragTracker`, which every host feeds and
  `tests/backend_parity.rs` holds them to. A press that never moves stays a
  click; letting go over a widget is a drop and over nothing is a cancel, which
  are different facts and were already different variants; leaving a target is
  announced before arriving at the next, so a target that highlights itself is
  never told it has two.

  A widget offers a payload through `Frame::register_drag`, which is given the
  point the press landed on — what is dragged usually depends on where.
  `List::draggable(true)` is the first to use it and carries
  `DragPayload::Index(row)`. Off by default, because a list that started
  reporting drags would change what every existing application sees for a
  press and a move.

  The protocol gained `mouse_release`. Without it a drop could not be
  completed by an agent or driven by a test, which is part of why this went
  unnoticed: the one host a test can drive could not express the gesture.
- `Frame::overlay` — drawing deferred until every widget has had its turn.
  A dropdown, a menu and a tooltip all have to appear over whatever comes
  after them in the view, and a widget painting inline is painted before it.
  The closure owns what it needs and runs at the end of the frame; anything it
  registers — a hitbox, a click map, a UI node — registers later than the
  widgets underneath, and a later hitbox wins a tie, so an option in an open
  list takes the click rather than the field it covers.

  Every host now renders through `runtime::render`, which runs the view and
  then the deferred pass. Three hosts each remembering to do the second half
  is the arrangement that left the click path, Tab, modal input blocking and
  the plugin system working on one host and not another;
  `tests/backend_parity.rs` fails for a host that calls `Model::view` directly
  and for a `render` that stops running the overlays.

  `OverlayStack` is not what does this and is still driven by nothing. It
  keeps bounds and z-order, which `HitMap` already keeps; forcing the deferred
  queue through it would have been the same mistake as the rest of this
  crate's dead subsystems, so ROADMAP.md says plainly that it is unused.

- `Select` draws its option list. It called itself a dropdown, painted the
  current value and an arrow, and never rendered the options — so a person
  could not see them, could not aim at one, and clicking the arrow had nothing
  to fire. It now has `Select::open(bool)`, whose state the application owns
  the way it owns a `Modal`'s (`SelectState` holds only the selection, and a
  second field would break every `SelectState { selected }` already written),
  and `on_open` for the toggle. A click on the field opens or closes the list
  and a click on an option picks that option — both naming their action, since
  neither is "whichever handler was registered first".

  Adding `toggle_open` made `validate --strict` report every `Select` that
  wires only `on_select`, which is correct: the action is advertised and an
  agent calling it would be told it worked. That check found the gap in this
  repository's own test fixture before a person did.
- `get_performance`, the fifteenth request: what the running interface costs
  per frame — render time, `Model::update` time, the widget count, and
  `avg_fps` where the host runs a display loop. This is one of the questions
  reading the source cannot answer at any price, which is the case the
  ontology is meant to make. It reports frames that have already happened and
  renders none itself: a frame drawn to answer what a frame costs would
  describe the question. Offered as an MCP tool too, and every request is now
  held to being one.

  Behind it, `Profiler` was another subsystem that shipped complete and was
  read by nothing: driven by the opt-in agpu backend alone, with no reader
  anywhere. And its `update` timer was never started by any host, so
  `FrameProfile::update` had been a constant zero for the life of the crate —
  advertised, compiled, documented, and measuring nothing. Every host now
  delivers messages through `HeadlessDriver::update_model`, which times them,
  and brackets its own frame; `tests/backend_parity.rs` fails if one stops.

  Two numbers are withheld rather than faked. `avg_fps` is absent headless,
  where a frame is rendered when an agent asks for one and frames per second
  would report how often the agent spoke. `widget_count` is `null` when the
  host rendered without building a UI tree — the default backend does that
  unless `OntologyMode::EveryFrame` is set, and a zero would be
  indistinguishable from an empty window. `FrameProfile::layout` stays zero
  and is not reported at all: Dewey lays out inside `Model::view`, so there is
  no separate pass to time.
- `benches/agentic/` — a harness that drives a real model at a task and
  records what it cost, and whether it consulted the ontology or read the
  source. Every other benchmark here prices a strategy; nothing observed a
  model picking one, which is the only place the question is settled. Two
  conditions, `bare` and `mcp`, so the instructions added to the MCP server
  can be tested rather than assumed. `runner/selftest.py` runs in CI and needs
  no model: it scores two reference solutions, which must come out at 1.000,
  and one whose button renders perfectly and has no id, which must not.
- `examples/mcp_server.rs`, an MCP server over an empty program whose registry
  holds every built-in schema. It answers the questions asked before there is
  an application — what widgets exist, what each accepts — which is what a
  coding agent wants while writing one.


- `benches/scaffold/src/bin/observation_cost.rs` prices what it costs an agent
  to find out what is on screen: five questions, answered by asking the
  application, by reading its source, or by looking at a picture, against
  Dewey, egui and iced. It contradicts the assumption the other benchmarks
  make. A full `get_tree` is 2021 estimated tokens and this TodoMVC's entire
  egui source is 801, so on an application that small an agent that reads the
  source once has paid less than one observation. The ontology wins on
  targeted reads (120 tokens), on change-polling (29), and on the three
  questions of five that source cannot answer at any price — not on bulk. On
  an application three times the size, which is still tiny, asking is ahead
  from the first observation. Run in CI, and its assertions are about that
  shape rather than the numbers.


- MCP `initialize` returns `instructions`, and the tool descriptions say why
  to call them rather than read the application's source. The performance case
  for an ontology assumes the agent asks it; a model that has not been told
  the application describes itself reads the source instead — slower, far
  larger, and an answer about what the code could do rather than what is on
  screen. This is the highest-leverage text in the project, because it is what
  a client puts in front of the model before it decides anything, and a test
  asserts it keeps saying so.


- `HitMap::register_blocking` and `Frame::register_barrier`, for a widget
  that must take the input it covers.


- The AccessKit tree carries which node has focus. A screen reader announces
  the focused node and nothing else, so the tree the bridge published was a
  list that could be read to a user but not walked — the same defect as Tab
  doing nothing, seen from the other side. `accesskit_bridge::publish` takes
  the widget the ring has just moved to and asks egui for focus on it, on the
  frame it moves and not on every frame after.


- **Keyboard focus works.** Tab and Shift+Tab walk the interactive widgets in
  render order, Enter and Space press the focused one by the same path a click
  takes, clicking a widget focuses it, and the runtime draws a focus ring. All
  three hosts drive it through `focus::handle_key` and `focus::draw_ring`, so
  an agent can Tab through an interface exactly as a person does.
  `FocusManager` had shipped as "Focus Management — Ring-buffer tab
  navigation" with nothing calling it, so pressing Tab did nothing at all.
- The ring is rebuilt from the hit map after every frame, so a widget is
  focusable exactly when it is interactive and has an id — there is no second
  registration to fall out of step with, and a `Label` is not a stop. The
  indicator is drawn centrally rather than by each widget: 29 widgets would be
  29 chances to forget, and a widget that forgot would be invisibly
  unreachable.
- `HitMap::focusables` and `HitMap::bounds_of`; `HeadlessDriver::focused_id`
  and `HeadlessDriver::painted`.


- `Program::with_agent` serves the agent protocol on stdin/stdout while the
  window is open. `RpcTransport`, the WebSocket transport and the MCP server
  each own the model, and so does `Program::run`, so an application was
  agent-driven or windowed and never both — the premise the project is built
  on held only if you picked one. A reader thread parses lines and hands each
  request to the frame loop, which answers it between frames with the model it
  is showing; an action an agent takes is drawn on that same frame.
- `agent::rpc::RequestSink`, `ChannelSink`, `answer_job` and `serve_stdio`.
  The reading, the line cap and the rate limit are the same whether or not
  there is a window, so they are now one loop rather than a second copy — the
  last two copies of that loop both answered `execute_action` with a
  `log::debug!`.
- `HeadlessDriver::model_mut`, `ontology_mut`, `reregister_ontology` and
  `set_window_size`, which is what the windowed backend needs to keep the
  driver in step with the window it is showing.


- `Program::with_plugin`, and `Model::plugins_ready`, which hands an
  application what its plugins contributed. See below: the plugin system had
  never run under the default backend.
- `plugin::initialise`, the shared initialisation both backends call. It is a
  free function because a backend that opens a window cannot be driven by a
  test, which is how the agpu version came to discard two of its three outputs
  unnoticed.

- `Command` gained eight window operations — `SetWindowVisible`,
  `FocusWindow`, `MinimiseWindow`, `SetWindowPosition`, `SetWindowSize`,
  `SetAlwaysOnTop`, `SetFullscreen` and `SetWindowTitle`. `Model::update` gets
  no `egui::Context` by design, and `Command` had no window operation but
  `Quit`, so "click the tray icon, show the window" could not be expressed at
  all. The egui backend queues them onto `ViewportCommand` and flushes them at
  the top of the next frame, before the running check, so a model that hid its
  window is not raced by one that quit; the agpu backend carries them out
  against its winit window immediately.
- `ProgramOptions` gained `always_on_top`, `decorated`, `position`, `min_size`
  and `max_size`. These existed in `WindowConfig` and never reached a window.

- `Validate { strict: true }` promotes every warning to an error and adds
  `unwired_widget`: a widget that publishes actions and has a handler for none
  of them. That stays silent by default, because answering through
  `Model::execute_action` is a different style rather than a fault — and it is
  also exactly how `Canvas`, `Chart` and `RichText` came to accept `clear` and
  do nothing. The test is not that strict passes; it is that every defect from
  this week fails it.
- `unreadable_text`, which computes the WCAG contrast ratio of painted text
  against what is behind it and reports what no structural check can see: a
  label painted white on white validates perfectly and cannot be read.
- `positional_id`, which reports agent ids naming a position rather than a
  thing (`button_3`, `row_0`), since such an id stops addressing the same
  widget the moment anything is inserted above it.

- The AccessKit bridge publishes the ontology to the platform accessibility
  tree, behind the `accesskit` feature, so a screen reader and an agent read
  the same interface. Widget text is taken from the `label`, `text`, `title`
  and `placeholder` properties rather than from a `label` field alone, which is
  where the widgets actually store it.

- MCP exposes `validate`, and `get_tree` accepts and declares `since`. Both
  were in the protocol and tested through the headless driver, and neither
  could be called by the client they were built for. `screenshot`'s `format`
  documents that `text` returns the golden-comparable rendering.

- `ontology::builtin::register_all` registers all 29 widget schemas in one
  call, with a module-count guard so a new widget module cannot be added
  without it.

- `scripts/check.sh` runs what CI runs, in fail-fastest order; `--all` adds the
  sibling `agpu` crate and both benchmark workspaces, which live outside this
  workspace and which `cargo check` here never compiles.

- Handlers on the remaining common interactive widgets, each bound to the
  action it advertises: `List::on_select`, `Select::on_select`,
  `Tabs::on_select`, `Table::on_select`, `TextArea::on_input`,
  `Splitter::on_change`, `Toolbar::on_item`, `Menu::on_item` and
  `Radio::on_select`. An application driven by any of these writes no
  `execute_action` handler.

- `TextInput::on_input(id, |model, text| ...)` and
  `Slider::on_change(id, |model, value| ...)` carry the change a value widget
  makes, including the new value. It arrives the same way whether a person
  edited the widget or an agent sent
  `execute_action(id, "set_text", {"text": ...})`, so an application writes no
  handler for it. The TodoMVC benchmark now has no `execute_action` at all.
- `runtime::ValueMutation<M>`, the type those widgets carry.

- `Button::on(id, |model| ...)` and `Checkbox::on(id, ...)` let a widget carry
  the change it makes instead of a message. The Elm loop asks for a message
  type and an `update` arm per message, which is the right shape for real state
  transitions and the wrong shape for a button that adds one to a number. An
  application can now have no `Msg` variants at all, and such a widget is
  driven by an agent exactly as a message-carrying one is. `action` remains for
  changes that must return a `Command`.
- `runtime::Mutation<M>`, the type a widget carries for the above.
- `Rect::rows_of`, `cols_of`, `split_rows` and `split_columns` for the common
  splits that previously needed a `Layout` and a named `Constraint` per band.

- `UiTree::snapshot` and `HeadlessDriver::snapshot` render the interface as
  stable text, with properties in sorted order and bounds rounded to whole
  pixels, so two renders of one interface are byte-identical. An agent can keep
  one as a golden file and diff against it to prove a change did what it
  intended and nothing else — the assertion a pixel diff cannot make, since it
  cannot say *what* moved. Also available over the protocol as
  `screenshot` with `format: "text"`.

- `AgentRequest::Validate` and `HeadlessDriver::validate` check a rendered
  interface for structural faults an agent cannot see from a screenshot:
  widgets that rendered without an id (unclickable and unaddressable, though
  they look correct), duplicate agent ids, zero-size bounds, and offscreen
  bounds. Returns `ontology::Diagnostic` values carrying a stable code, the
  widget id and type, and how to fix it. This is how an agent confirms the GUI
  it just scaffolded is operable rather than merely rendering.
- `Frame::note_unaddressable` / `take_unaddressable`, which is how `Button` and
  `Checkbox` report themselves when rendered with no id — such a widget never
  reaches the UI tree, so it cannot be noticed afterwards.

- `Button::action(id, msg)` and `Checkbox::action(id, msg)` wire a widget for a
  person and an agent in one call. The runtime routes a mouse click through the
  hit map to the message, and an agent's `execute_action(id, "click")`
  dispatches the same one, so an application no longer writes a
  `Model::execute_action` arm for ordinary buttons. Cuts the agent-driveable
  TodoMVC by 16% (1612 → 1357 tokens); the premium for being agent-driveable at
  all fell from +37% to +13%, and from +36% to +2% on a counter. Costs one
  boxed message per interactive widget per frame.
- `Rect::rows(height)` and `Rect::columns(width)` yield successive strips of a
  rectangle, replacing the hand-written cursor and overflow check that list
  rendering needed.

- `benches/scaffold` — canonical counter app implemented in Dewey (with and
  without agent affordances), egui, and iced, with `measure.py` reporting what
  an agent must write and how long it waits for `cargo check`.
- TodoMVC added to `benches/scaffold` as the complex canonical app, in all four
  variants, plus an `agent_task` benchmark driving a nine-step agent workflow
  against it: 51.9 µs end to end, ≈19,000 runs per second, asserted before it
  is timed.
- `agent_loop` benchmark measuring the full headless discover → understand →
  act → verify loop over the agent protocol: 11.9 µs end to end, ≈84,000 loops
  per second.
- `Model::handle_event` has a default implementation returning `None`, so an
  application driven entirely by widget interaction and agent actions no longer
  has to write it.

- `benches/comparative` — a standalone crate benchmarking frame-build cost
  against egui 0.31 and iced 0.13, plus an `allocs` binary reporting
  deterministic per-frame allocation counts and a `timing` binary that
  interleaves frameworks and reports minimum frame time, so results stay
  meaningful on a contended machine.
- Regression tests covering the ontology gate: hitboxes and draw calls must be
  identical whether or not the ontology is built.

### Fixed

- **`Command::AgentAction` was still a `log::debug!` on the headless driver.**
  It is how a model drives one of its own widgets. The same line, in the same
  position, was found and fixed in both backends earlier in this cycle — and
  survived in the third host, the one an agent actually drives, because the
  parity check written to catch it listed only the two that open a window.

- **`Command::SetTickRate` was dropped by the default backend.** Its arm was a
  comment saying "handled by egui's repaint scheduling"; egui schedules from
  `options.tick_rate`, which that arm never wrote. A model asking to tick
  faster was answered under agpu and ignored under the backend `Program::run`
  uses.

- The headless driver's window commands were a `log::debug!` under a comment
  saying they were "recorded rather than ignored so a test can assert the
  application asked". There was no record. `HeadlessDriver::window_requests`
  is one now: names, in order, which is what a windowless host can honestly
  say about a request to go fullscreen.

  All three came out of one audit, prompted by a check I already knew was
  weak. `both_backends_handle_every_command` asks whether each host *mentions*
  each variant, and the `AgentAction` defect had already shown what mentioning
  is worth. `no_command_arm_is_only_a_comment` replaces that reasoning: an arm
  that is only a comment, only a log line, or empty is a command dropped, and
  the two genuinely inapplicable cases are named with the reason. It found the
  window-command arm on its first run.
- **`ColorPicker` had nothing to pick from.** It called itself "HSV/hex color
  selection" and painted a swatch of the current colour, the label and the hex
  value. There was no hue strip and no saturation-value square, so `set_color`
  was reachable only through `execute_action` — a display an agent could write
  to and a person could only look at.

  The swatch now opens a real picker: a saturation-value square and a hue
  strip, drawn through `Frame::overlay` as a grid of flat fills, because
  `Painter` has nine primitives and none of them is a gradient. A click in the
  square picks a saturation and a value at full precision — the drawing is
  quantised into cells, the reading is not — and a click on the strip moves the
  hue while keeping the saturation and value the colour already had.

  That last part is why the conversion goes both ways: `set_color` speaks in
  `r`, `g`, `b`, so changing only the hue means reading the other two back out
  of the current colour first. Both directions are unit-tested against each
  other, including grey, which has no hue and would divide by the zero
  difference between its channels.

  As with `Select` and `Menu`, adding `toggle_open` made `validate --strict`
  report every picker wiring only `on_color`. It found the gap in this
  repository's own fixture again, which is three for three.
- **A wheel turn over a scrollable region reached no widget.** `ScrollArea`
  and `VirtualList` both advertise `scroll_to`, neither registered a hitbox,
  and no host hit-tested a scroll — so a turn became an `Event::Mouse` the
  application had to catch and convert to coordinates itself. That is the
  arithmetic hit-testing exists to do, and it is exactly where the click path
  was at the start of this cycle.

  `ScrollParams` is the wheel's answer to `ClickParams`: the widget says what
  a turn over it means, because only the widget knows. `ScrollArea` converts
  notches to pixels and adds them to its current offset — `scroll_to` takes an
  absolute position and a wheel gives a delta — and `VirtualList` converts
  them to rows, since its action takes an index and only it knows how tall a
  row is. A turn that would change nothing, like scrolling up at the top,
  fires nothing.

  Every host routes it through `Handlers::apply_scroll_at`, and
  `tests/backend_parity.rs` fails for one that looks at a wheel turn without
  routing it, or that hit-tests a click and not a turn.

- `ColorPicker` refused clicks with a reason that named geometry it does not
  have: "reproducing the saturation-value square's geometry here". It has
  never drawn a saturation-value square. It paints a swatch of the current
  colour, the label and the hex value — a display, not a picker — so there is
  nothing on screen to choose from and `set_color` is reachable only through
  `execute_action`. ROADMAP.md stops calling it "HSV/hex color selection".

  A reason that names something the code does not contain is worse than no
  reason: it reads as a small deferred task rather than a missing feature, and
  it is what let me claim in the previous round that no widget was left which
  an agent could drive and a person could not. One was.
- **`DatePicker` and `CommandPalette` could be operated by an agent and by
  nobody else.** Both were left declaring `ClickParams::Unavailable` two
  commits ago with the reason "mapping a point to a day means reproducing that
  layout here, which is not written". It is written now.

  `DatePicker` paints a calendar and answered no click on it. `set_date` takes
  a year, a month and a day; a click supplied none, so the handler read its
  `unwrap_or`s — **1 January 1970, wherever you clicked**. The month arrows
  were worse than unmapped: they were painted inside one string with the month
  name between them, so where the `▶` ended up depended on the width of the
  word "September" and could not be hit-tested at any price. They are painted
  as their own runs now, in the cells the click map names. A blank cell before
  the first of the month refuses the click rather than rounding to a day.

  `CommandPalette` covered the window with a hitbox and answered nothing.
  `execute` takes a `command_id`; a click supplied none, so the handler ran the
  empty string. A click on a result now runs it, a click on the dimmed area
  around the palette closes it, and a click on the title or the query line does
  neither. The palette is a fuzzy launcher whose entire point is being clicked.

  Both now compute their layout once and share it between the painting and the
  click map, for the same reason `List`, `Table`, `Tree` and `Menu` do: the
  same arithmetic written twice is how a click lands a row off.
- **`Tooltip` drew its label and never its tip.** The text was held,
  published to the ontology, and painted by nothing — while the widget's own
  doc comment said "visual tooltip popups are handled by the backend". None
  was, on any host. An agent could read a tooltip that no person could ever
  see, which is the `Tree` asymmetry pointing the other way.

  Showing it needed the frame to know where the pointer is, and nothing did:
  a widget asking whether it was hovered had to be told by the application,
  which meant the application redoing the arithmetic the hit map already does.
  `Frame::with_pointer`, `Frame::pointer` and `Frame::hovered` fill that in,
  every host passes what it knows, and the tip is drawn through
  `Frame::overlay` so it sits over what comes after it. The node reports
  `showing`, which is a different fact from whether the widget has a tip.

  `tests/backend_parity.rs` fails for a host that stops passing it. The first
  version of that check asked only whether `with_pointer` appeared and passed
  with the driver changed to `with_pointer(None)` — which is the entire defect
  spelled out — so it now checks the expression each host passes.

- `get_state` sent `"label":null` and `"capabilities":[]`. The tree stopped
  sending its empty fields a few commits ago; this reply is assembled by hand
  in the session and was missed, on the cheapest and commonest read in the
  protocol — **207 bytes to 176, 120 estimated tokens to 104**. The nine-step
  task priced in `observation_cost.rs` is 2535 tokens asking against 3655
  reading, so the penalty for not knowing the application describes itself
  goes from 36% to **44%**, and break-even against reading the egui TodoMVC once is **five**
  observations rather than six.

  `query_ontology` grew, 16153 bytes to 16441: `Select` and `Menu` each
  advertise a `toggle_open` they did not have. The catalogue costs more
  because there is more to say.
- **`Menu` was a bar with no menu, and was wired only while an agent was
  watching.** It held its items, advertised `select_item` for them, and
  painted a title and nothing else — so there was nothing on screen to pick.
  The `UiNode` it published carried the title alone, so an agent could not
  learn what there was to pick either. And its handler was registered inside
  `if frame.describes(area)`, a block that exists for publishing that node and
  is skipped on every frame which is not building a tree — which, under the
  default `OntologyMode::OnDemand`, is every ordinary frame the windowed
  backend draws. The menu had a handler when an agent looked and none when a
  person clicked.

  It now opens: `Menu::open(bool)` and `on_open` follow `Select`, the items
  are drawn through `Frame::overlay` so they fall over what is beneath, a
  click on the bar toggles them and a click on an item chooses it. A disabled
  item is greyed and refuses the click rather than answering it. The node
  publishes every item with its shortcut and whether it is enabled.

  `tests/click_position.rs` gained the general form of the second half:
  **no widget may register a hitbox, a handler, a click map or a barrier
  inside `if frame.describes(..)`**. Describing a widget is optional; wiring
  it is not, and the two look alike in the source. Verified by moving
  `Toolbar`'s hitbox into its describe block and watching the check fail.
- **A widget inside an open `Modal` could not be pressed.** The backdrop
  registers a barrier so a click cannot fall through to what the dialog
  covers — but it registered it at `u32::MAX`, and `hit_test` takes the
  highest z-order among everything from the barrier onward. The backdrop
  therefore outranked every widget the dialog itself drew, and nothing can
  register above `u32::MAX`. The dimming worked, the blocking worked, and the
  OK button did nothing. The blocking is done by *being* a barrier — `HitMap`
  stops considering anything registered before one — so the z-order only ever
  needed to lose to the dialog's own content, and is now 0.

- **`Tree` could be operated by an agent and by nobody else.** It advertised
  `expand`, `collapse`, `expand_all` and `collapse_all`, registered handlers
  for all four, and registered no hitbox — so no click reached it, and because
  the focus ring is built from the hit map, neither did Tab. It now registers
  one, and a click on a branch toggles it: `ClickParams` learned to name the
  action as well as the parameters, because a click that can only fire the
  first handler registered can expand a tree and never collapse one.

  Painting and hit-testing now come from one flatten of the visible rows
  rather than two traversals, which is what keeps a click on the row it was
  drawn on. `TreeNode::find_by_path` and `find_by_path_mut` are public:
  `on_change` hands an application a `TreeChange::Expand(path)` and there was
  no way in the public API to do anything with it.

  `tests/click_position.rs` now also fails for a widget that registers a
  handler and is reachable by no pointer at all, unless it is named with a
  reason. Four are: `chart`, `rich_text` and `scroll`, whose actions are not
  pointer gestures, and `menu`, which paints a title bar and no items — the
  gap there is the painting, and ROADMAP.md now says so rather than marking it
  complete.
- **A click on any widget whose action takes a parameter applied the
  handler's fallback instead of the click.** A click supplies a point; every
  host supplied `serde_json::Value::Null` as the parameters, and each of these
  handlers has an `unwrap_or` behind it. So a click anywhere on a 0..100
  slider set it to **0** — outside the range on a 10..100 one — a click on any
  tab selected the **first**, a click anywhere on a toolbar fired an item id
  of `""`, a click on a text field set it to the **empty string**, and a click
  in either panel of a splitter snapped the divider to the **middle**.
  Fourteen widgets were in that position. Nothing reported any of it: the
  action succeeded, it just did something nobody asked for.

  A widget now says what a click on it means, through `ClickParams`:
  `FromPosition` maps the point to parameters, `Ignored` is for a handler that
  reads none, and `Unavailable` means a click cannot answer and so does
  nothing. `Slider`, `Tabs`, `List`, `Table` and `Toolbar` map the point —
  including the case of landing on no row, which returns nothing rather than
  clamping to the nearest, because clamping is how clicking below a list comes
  to select its last row. The rest declare `Unavailable` with the reason in a
  comment: `set_text` needs text, `scroll_to` needs a destination, and a
  `Select` paints no options to aim at.

  Hosts activate through `Handlers::apply_primary_at`, which takes the
  position. `None` is the keyboard case — Enter on a focused slider does
  nothing rather than zeroing it. `tests/click_position.rs` fails for a
  clickable widget with a valued handler that does not declare, and
  `tests/backend_parity.rs` fails for a host that activates without passing
  the coordinates. Both were verified by breaking what they catch.
- The MCP description of `batch_actions` still said "atomically". The protocol
  reference stopped claiming that when it turned out a failing entry did not
  even stop the ones after it; the same claim survived in the one place a
  coding agent actually reads. No tool description may promise atomicity, and
  a test enforces it.


- **A modal dialog blocked nothing.** `Modal` dimmed what was behind it and
  registered no bounds at all, so a click went straight through the backdrop
  and pressed the button underneath — and once Tab worked, it walked into the
  widgets the dialog was covering. The roadmap listed the widget as "dialog
  overlay with backdrop dimming and input blocking". It now registers a
  barrier over its area: everything drawn before it stops being clickable and
  stops being a focus stop, and everything drawn after it — the dialog's own
  buttons — behaves normally. A closed dialog blocks nothing, which is
  asserted, or the test for the open case would prove nothing.


- `Command::AgentAction` was a `log::debug!` and nothing else under the
  default backend — the same line, in the same position, as the one that left
  both network transports unable to act. A model returning it to drive one of
  its own widgets reached the widget under agpu and reached nothing here. It
  now dispatches through the handlers and validates parameters against the
  ontology, as agpu does. The existing command-parity test passed throughout,
  because it asks whether each backend *mentions* every variant, and
  mentioning it is exactly what the log line did.


- **Clicking a widget did nothing under the default backend.** It converted a
  mouse click into an `Event::Mouse`, handed it to `Model::handle_event`, and
  stopped: it never called `HitMap::hit_test` and held no `Handlers` at all.
  `Button::action`, `Button::on`, `Checkbox::on`, `TextInput::on_input`,
  `Slider::on_change` and the nine other widget handlers were therefore inert
  under the backend `Program::run` uses — the one the README's quick start
  runs on. The same wiring worked through the headless driver, so every test
  passed, and under `agpu`, which is opt-in and off by default. The default
  backend now hit-tests a click and activates the widget under it.

- All three hosts activate a widget through the new
  `Handlers::apply_primary`. Each had its own copy of "look up the primary
  action, then apply it", and a divergent third copy is how a handler came to
  be bound to the wrong action name earlier in this cycle.


- **The plugin system existed only under a backend that is not the default.**
  It shipped as a v1.2 framework feature and the lifecycle was driven solely by
  `AgpuProgram`, which is opt-in and off by default. `Program` had no
  `with_plugin` at all, so under the backend nearly everyone uses a plugin
  could not be registered, `init` / `on_frame` / `on_shutdown` were never
  called, and a plugin's ontology registrations never reached an agent. Both
  backends now drive it, and a test asserts both do — neither opens a window in
  a test, which is why nothing noticed.

- A plugin's theme and message-catalogue contributions were dropped as soon as
  `init` returned. The agpu backend built an `I18n` and a `Theme`, lent them to
  every plugin, and let both fall out of scope at the end of the block; only
  the ontology survived, because that borrow outlived it. Two of the four
  contributions the module advertises were discarded before the first frame.
  `initialise` returns them and both backends pass them to
  `Model::plugins_ready`.

- **The stdio and WebSocket transports could not act.** `RpcTransport` and
  `WsTransport` each carried their own copy of the request loop, written before
  `HeadlessDriver` grew most of what it knows. Both turned an `execute_action`
  into a `Command::AgentAction`, and both command loops answered it with a
  `log::debug!`. An agent connected over stdio or a WebSocket could read the
  interface and change nothing: no handler dispatch, no `Model::execute_action`,
  no version, no conditional `get_tree`, no `validate`, no refusal of an
  unadvertised action. Every feature of the preceding week existed only for the
  in-process driver. Both are now a frame around `HeadlessDriver`: they own the
  socket, the line cap and the rate limit, and the driver owns what a request
  means.

- `batch_actions` called `Model::execute_action` directly and never reached the
  handler a widget registers - the path every widget builder here produces — so
  a batch against a normal interface reported success and changed nothing. Each
  entry now takes the same path a single `execute_action` does. The protocol
  also called batches atomic: nothing rolled back, and a failing entry did not
  stop the ones after it, so an agent got a success and a half-applied change
  with no way to tell which half. A batch now stops at the first failure and
  reports `applied` and `failed_at`; it is still not atomic, and the reference
  says so and says why. A batch entry naming a widget that does not exist was
  also skipped in silence while a single `execute_action` refused it; the two
  now agree.

- `subscribe` accepted any event name at all, so an agent could subscribe to
  `render_update`, hold a success, and wait for something nothing was ever
  going to emit. Undeliverable names are refused with the list of what does
  arrive. `app_quit` is now delivered, announced once. A request over the cap
  of 100 names previously took as many as fit and returned success, subscribing
  an agent to some of what it asked for with no way to tell which; it is now a
  refusal naming the limit.

- `negotiate` reported `compatible: false` inside a *successful* response, so an
  incompatible client sailed past its own handshake. It now fails, with the
  version range in the error and `compatible` still in the data.

- `SERVER_CAPABILITIES` had not moved since before `validate`, strict
  validation, the tree viewport, conditional reads and the AccessKit bridge
  existed. A handshake that does not mention a feature is a feature that goes
  unused.

- An agent-injected `Resize` left the driver's own `window_size` unchanged, so
  the next `get_tree` rendered against the old window and `validate` measured
  `offscreen_widget` against it too. An agent testing a responsive layout was
  given answers about a window that had never changed.

- `Event::Resize` was emitted on every frame by the default backend, because
  `screen_rect` is set every frame whether or not it changed; it fired sixty
  times a second. It is now change-detected.

- The default backend emitted five of the twelve event kinds, and never
  delivered a dropped file at all. Both backends now emit all twelve, including
  `FileDrop`, `FileHover` and `FileHoverCancelled`, pinned by a backend-parity
  test.

- `ProgramOptions::fullscreen` was honoured by agpu and silently dropped by the
  default backend; the five newer window options were added to the default
  backend and not to agpu. The parity test now covers both directions.

- `agpu` advertised a complete ontology and registered none of it.
  `register_gpu_ontology` registers the five GPU schemas that were written and
  never wired up. Its `multiwindow`, `accessibility` and `plugin` modules now
  say plainly that nothing in the crate drives them.

- `Checkbox`'s handler answered `click`, but its ontology advertises `toggle`.
  An agent following the ontology called the name the widget published and
  nothing happened. Handlers are now bound to the advertised action, a mouse
  click fires whichever action the widget registered, and `validate` reports an
  `unadvertised_action` when the two disagree — the check exists because this
  shipped.

- A widget handler answers for its own action only. Dispatch previously fired
  on any `click`, so once value widgets existed an unrelated action could have
  run a text field's `set_text` handler with no value and silently cleared it.
  Handlers are now registered with their action name and matched against it.

- Mouse clicks now route to widgets. `HitMap::hit_test` was never called
  anywhere: Dewey built a hit map every frame and discarded it, so every
  application had to store widget rectangles and compare coordinates by hand in
  `handle_event`.

- Corrected the comparative performance table. The first version was measured
  with criterion on a machine at 100% CPU and overstated egui's cost by ~2× and
  iced's by ~3× at 5000 rows; it also ranked 3000 rows slower than 5000 rows.
  Re-measured with the interleaved minimum-time harness.

### Changed

- The default backend holds its application inside a `HeadlessDriver` rather
  than owning the model directly. Nothing about an application changes; it is
  what lets the same code answer an agent with or without a window, instead of
  the fourth copy of request handling being written for the windowed case.


- `UiNode.accessibility` is `Option<Box<Accessibility>>` rather than
  `Accessibility`. Read it with `UiNode::accessibility()`, which returns an
  empty set when unset; `with_accessibility` is unchanged and stores nothing
  for an all-default value.
- `ProgramOptions::ontology` is an `OntologyMode` rather than a `bool`, and the
  ontology tree is no longer rebuilt during every rendered frame by default.
  Code reading the ontology registry outside the agent request path should call
  `runtime::build_ontology_tree`, or select `OntologyMode::EveryFrame`.

- `UiNode.widget_type` and `UiNode.agent_id` changed type (`String` →
  `Cow<'static, str>`). Code that constructs these with literals or `String`s
  is unaffected; code that reads the fields as `&String` needs `&*` or
  `.as_ref()`.
- `UiNode.state` changed type (`serde_json::Value` → `Properties`). The JSON
  wire format is unchanged. `with_state` accepts anything convertible, so
  passing a `serde_json::Value` still works; code that called `Value` methods
  on the field directly should use `Properties::get`/`iter`, or `to_value()`
  for a `serde_json::Value`. `Properties` compares by content, not key order,
  so `StateChanged` is not emitted for a state that merely round-tripped
  through JSON.

### Documentation

- **The claims the runs contradicted, corrected; and the file agents actually
  read, fixed.**

  `docs/agent-prompt.md` said this fragment was "a cheap and plausible measure,
  not a demonstrated one". It is demonstrated now, in two halves that point
  opposite ways: on a writing task twelve runs never called a tool, four of them
  with the server connected and the instructions delivered, and scored 1.000
  anyway; on a driving task the tooled arm was the cheapest of three. The file
  now says both, and says which case each applies to.

  `observation_cost.rs` said "not model behaviour" and left it there. It now
  says that every saving it prices assumes an agent that asks, that twelve runs
  on a writing task did not ask, and that on a driving task the same harness
  found the opposite. It is the price of asking, not evidence that anybody does.

  `llms.txt` was read in **7 of the 12** writing runs, which makes it the most
  consulted file in the repository — and its "Writing an application" section
  contained no Rust at all. It pointed the reader at the MCP server, the exact
  thing every one of those runs declined to use. It now opens with a whole
  working application, the three mistakes that are easiest to make, and the
  `--dewey-validate` invocation that catches them.

  That sample is `examples/quickstart.rs` verbatim — the same file the README
  quick start is checked against — so cargo compiles it on every build and two
  documents share one source of truth.
  `the_llms_index_shows_the_compiled_example` fails if they drift, because an
  unverified sample in the most-read file in the repository is the worst place
  in the project to have one, and I very nearly left it there.
- **The protocol reference showed what to ask and, for thirteen of fifteen
  requests, not what comes back.** `documented_responses_match_what_the_server
  _sends` had a floor of `checked >= 1`, so it could pass having compared a
  single pair. It was comparing two. The reference now shows the real reply for
  `ping`, `get_schema`, `get_state`, `execute_action`, `validate`, `subscribe`,
  `negotiate`, `get_performance` and `screenshot` — generated by running them,
  not written from memory — and the floor is eight.

- Two things that check found once it could see them:

  `ping` was documented as answering `{"status": "pong", "framework": "dewey",
  "version": "1.0.0"}`. There is no `version` field; it is `protocol_version`,
  and it is `2`. The line had been written as prose rather than as a fenced
  block, so the check never parsed it — a response example that is not JSON is
  a response example nothing holds to account.

  `negotiate`'s documented `server_capabilities` was missing `performance`,
  added to the server earlier in this cycle. The check compared keys and not
  values, so a stale list inside a correctly-named array was invisible. That
  one array is what an agent branches on, so it is now compared against
  `SERVER_CAPABILITIES` element by element.

- The comparison walks nested objects. It stopped at the top level of `data`,
  so `data.last_frame.render_ms` — a field an agent reads by name — was
  checked against nothing.
- The `animation` module is declared undriven, which it always was. Thirty-four
  easing functions, `Tween`, `Spring`, `Timeline` and `KeyframeSequence` all
  work and are tested, and **nothing in the crate calls `Animation::tick`** —
  no host advances an animation, so one moves only if the application does it
  from `update`. `tests/reachability.rs` now holds it to the same bargain as
  `memory`, `gpu`, `theme` and `overlay`: drive it, or carry the sentence
  saying you do not. It was the one undriven module the check did not list.

  There is a design gap behind it. `Animation::tick` takes a delta and
  `Event::Tick` carries none, while documenting itself as being "for
  animations" — so an application has to keep its own `Instant` to use the
  event for the purpose it names. Giving the variant a duration breaks every
  `match` on `Event`, so it is recorded rather than quietly changed.

- The progress table said things that were not true. `Web backend: Complete`
  described a module whose own header says it is a painter and not a runner —
  no event loop, no `main`, nothing that starts an application. `Widgets (30):
  Complete` counted `Menu`, which paints no items. `Agent protocol (14)` is
  fifteen requests. The test counts (`101` unit, `58` integration, `5`
  doctests) were `93`, `210` and `29`.
- `llms.txt`, the machine-readable index a model reads before anything else,
  and `docs/agent-prompt.md`, the same instructions the MCP server returns from
  `initialize` for clients that surface none. Doc conformance checks the index
  against the crate: every request type listed must exist and every one that
  exists must be listed, the counts and the licence must match Cargo.toml, and
  every file it points at must be there. The first version of that check asked
  whether a request name appeared anywhere in the file and passed with
  `validate` deleted from the list, because a paragraph below mentions it too.


- `examples/agent_demo.rs` told the reader to pipe three JSON Lines requests
  to a window that reads no stdin, and all three were in a format the protocol
  has never accepted: externally tagged, with a numeric `id`, naming
  `GetWidgetState` and `PerformAction`, neither of which exists. Doc
  conformance now reads every example's header as well as the README and the
  protocol reference — the worst protocol documentation in the repository was
  the only kind nothing checked.

- The README claimed "Focus Management — Ring-buffer tab navigation" and
  "Overlay System — Modal dialogs and overlay stacking". Both name real types
  that nothing drives; the entries now say what they are and what an
  application still has to do.


- Two more modules said they did a job nothing asks them to do. `focus`
  offered "ring-based Tab/Shift+Tab keyboard navigation" and no backend
  registers a widget in the ring, nothing routes Tab to `focus_next`, and no
  widget draws a focus indicator — pressing Tab in a Dewey application does
  nothing. `overlay` offered a stack "rendered above the main UI" and no frame
  renders one, so a pushed overlay appears nowhere and blocks nothing; the
  `Modal` widget draws its own backdrop and does not go through it. Both now
  say so, are `[~]` on the roadmap, and are covered by the reachability test.
  Agents are unaffected by the focus gap, since an agent addresses a widget by
  id rather than tabbing to it. Keyboard users are not.


- `Event::DragDrop` says that no backend emits one. The agpu backend converts
  an `agpu::Event::DragDrop`, and nothing in the agpu crate ever constructs
  one; the default backend has no drag-drop path; the agent protocol cannot
  inject one. `handle_event` is therefore never called with it, and the types
  are vocabulary for an application tracking a drag out of mouse events
  itself. File drops are a different event and do work on both backends.


- Three modules described themselves doing a job they do not do. `memory`
  offered "arena-based allocation for per-frame temporaries" and no allocation
  in Dewey goes through it; `gpu` offered a batch that "minimises draw calls"
  and nothing builds or submits one; `theme` said tokens let widgets be
  "theme-switched at runtime" when no widget reads an ambient theme at all.
  Each now says plainly that nothing in this crate drives it, and the roadmap
  marks all three `[~]`. The reachability test grew a third state for exactly
  this: a working implementation nobody calls, which is neither driven nor
  types-only.


- The README's headline protocol example — the one showing that any language
  able to write lines of JSON can drive a Dewey application — never parsed. It
  used a numeric `id` where the envelope takes a string, externally-tagged
  requests where the protocol is internally tagged, and three request names
  that never existed. It is the first thing a reader sees and the last thing
  anything checked; `tests/docs_conformance.rs` now deserialises every JSON
  block in the README and the protocol reference, and compares documented
  responses against what the server actually sends.

- The README quick start did not compile: it returned
  `Result<(), eframe::Error>`, where `Result` in this crate's prelude is
  Dewey's own one-parameter alias, and it declared two messages and sent
  neither. It now lives in `examples/quickstart.rs`, which cargo compiles on
  every build, and a test asserts the README block and the file are the same
  text.

- All three ignored doctests were hiding code that does not compile. The two
  `Widget` trait examples called `Painter::draw_text`, which has never existed,
  and passed a two-argument `fill_rect` that takes three; the web backend's
  example imported and called `WebRunner`, a type nobody ever wrote. A test now
  refuses a doctest marked `ignore` without a stated reason.

- The protocol reference's handshake example showed `min_version` where the
  field is `min_protocol_version`, omitted `compatible` and
  `supported_capabilities`, and listed five server capabilities where there are
  ten.

- Recorded the `wgpu` validation warning, its `wgpu_hal=off` workaround, and
  why the eframe pin cannot move: wgpu-hal 30 needs `windows 0.62` and agpu
  pins wgpu 24, which needs `windows 0.58`.

- `CONTRIBUTING.md` said to branch from and open pull requests against `main`.
  The branch is `master` — the same mismatch meant the CI workflow triggered on
  a branch that does not exist, so CI had never run.

### Internal

- **The two transports carried two copies of the same protocol.** The stdio
  loop and the WebSocket loop each had their own rate limit, oversize guard,
  JSON parse, dispatch and event drain. Two copies of a rate limiter drift,
  and this crate has spent much of its history on three copies of a click.

  `rpc::Protocol` is the one copy. Each transport now owns only its reading
  and writing: stdio holds a reader and a writer, the WebSocket loop holds the
  socket, and both hand every message to the same `handle`. `WsTransport` lost
  its own `MAX_REQUESTS_PER_SEC` in the process — a second limit that was
  never checked against the first.

  `WsTransport::run` still binds a `TcpListener` and accepts inside itself, so
  the socket half remains undriveable by a test. What the last commit recorded
  as untested is now mostly tested, because the part worth testing is no
  longer inside it: `tests/stdio_transport.rs` drives `Protocol` directly for
  blank messages, an oversize flag believed without parsing, a message refused
  on its own length, the reply preceding the events it caused, and one
  rate-limit window shared by whichever transport is using it.

  The ten stdio tests written in the previous commit passed unchanged across
  the refactor, which is what they were for.
- **The MCP loop a coding agent connects to had no tests, for the same reason
  the stdio one did not.** `McpServer::run` held `io::stdin()` and
  `io::stdout()`, so nothing could drive it. The tool list and the argument
  parsing had unit tests; the loop that frames them had none — not the
  JSON-RPC envelope, not the refusal of a wrong version, not the code an
  unknown method answers with, and not `initialize`.

  `initialize` is where `INSTRUCTIONS` reaches the model. That string is the
  whole of this project's argument that an agent should ask the application
  rather than read its source, and **nothing checked it was ever sent** —
  `src/agent/mcp.rs` asserts what the text says, and no test asserted the
  client receives it. Verified by emptying it and watching the new test fail.

  `McpServer::serve(reader, writer)` is the same loop over anything, and
  `run` calls it with stdin and stdout. `tests/mcp_server.rs` drives it: the
  instructions arriving and still naming `get_tree`, every advertised tool
  carrying a description and an input schema, a `tools/call` reaching the
  model and changing it, `-32601` for an unknown method, `-32700` for
  malformed JSON with the connection surviving, `-32600` for a wrong
  `jsonrpc` version carrying the id back, and every line written being an
  addressed JSON-RPC message.
- **The stdio protocol loop had no tests, because it could not have any.**
  `serve_stdio` held `io::stdin()` and `io::stdout()` directly, so nothing
  could drive it: the rate limit, the oversize guard, the reply to malformed
  JSON, the events a subscriber is sent and the shutdown on `quit` were all
  unverifiable. `src/agent/rpc.rs` — the transport every agent uses — had zero
  tests, on the one surface an agent cannot avoid.

  `serve(sink, reader, writer)` is the same loop over anything, and
  `serve_stdio` calls it with stdin and stdout. `tests/stdio_transport.rs`
  drives it against a real `HeadlessDriver`, so a reply is what an application
  would actually send: ids matched one-to-one and in order, malformed JSON
  answered without closing the connection, blank lines skipped, an oversized
  line refused by size while the loop continues, `quit` closing it, a
  subscriber receiving `state_changed` after the reply that caused it, and a
  thousand-and-first request in one window refused rather than dropped.

  Everything passed on the first run. The transport was correct and
  unverifiable, which is the same position `HeadlessDriver` was in before the
  backends were held to it — and it is where every defect in this cycle has
  come from. Two of the tests were checked by breaking what they cover.
- **Three declared features were built by no CI job.** `ws-transport`,
  `derive` and `agpu-backend` are in `Cargo.toml`, documented, and listed as
  complete in the roadmap; every job ran with the default features or
  `accesskit`. Each could have stopped compiling at any point with nothing to
  notice. All three build clean today — checked under `-D warnings` — and CI
  and `scripts/check.sh --all` now compile them, and run the tests for the two
  that have any.

- `#[derive(Widget)]` had no user at all: not a widget, not a test, not an
  example, and its only usage example was an `ignore`d doctest, so nothing
  compiled that either. A proc macro nobody invokes is worse off than an
  unused function — it can emit code that does not compile, and there is
  nothing to find out. `tests/derive_widget.rs` compiles the struct from the
  macro's own documentation and checks what it generates: the container
  attributes reaching the schema, the documented defaults, `#[widget(skip)]`
  keeping a field out of `agent_state`, and the refusal naming the widget and
  the action. The `ignore` stays — the generated code names `dewey::ontology`
  and the macro crate cannot depend on the crate that depends on it — but it
  now says why, and points at the test that does compile it.
- CI runs. It was configured to trigger on `main` in a repository whose branch
  is `master`, and had never executed; the crate did not build on Linux when it
  was first switched on. The workflow now covers the sibling `agpu` crate and
  both benchmark workspaces, which are excluded from the package and so were
  never compiled by anything, and gates on allocation budgets and on three
  benchmarks that assert their own correctness before they time anything.
- New standing checks, each verified by breaking the thing it catches: strict
  validation, reachability in both crates, backend parity, protocol property
  tests, an example audit, and doc conformance.

## [1.0.0] - 2025-07-05

### Added

#### Core Architecture
- Elm architecture runtime (Model/Msg/Command/View)
- `Program` runner with `ProgramOptions` (width, height, tick rate)
- `DeweyApp` eframe integration with wgpu backend (`EguiPainter`)
- `Frame` abstraction with `Painter` trait (backend-agnostic rendering)
- `Painter` trait — 9 primitives (fill_rect, stroke_rect, fill_circle, stroke_circle, line, text, measure_text, push_clip, pop_clip)
- `NullPainter` for headless/no-op rendering
- `EguiPainter` for GPU-accelerated rendering via egui/wgpu
- All 30 widgets decoupled from egui — render exclusively through `Painter`
- `Rect` geometry type with hit-testing, splitting, padding
- Layout engine (Horizontal/Vertical, Constraint-based splits)
- Focus management (Tab/Shift+Tab ring navigation)
- Theme system (semantic tokens, dark/light presets, custom themes)
- Overlay manager for layered rendering
- Animation interpolation (linear, ease-in/out, spring, bounce)
- Error types (`DeweyError`, `DeweyResult`)

#### Task Command Execution
- Synchronous task execution in HeadlessDriver, RpcTransport, DeweyApp
- Async task support via `Command::Task` with `CancellationToken`
- Task cancellation and timeout handling

#### Agent Protocol
- JSON Lines stdin/stdout protocol (14 request types)
- `HeadlessDriver` for running apps without a window
- `RpcTransport` for bidirectional agent communication
- `AgentSession` managing subscriptions and state diffs
- Request types: Ping, Quit, QueryOntology, GetSchema, GetTree, GetState, ExecuteAction, InjectEvent, Subscribe, Unsubscribe, Screenshot, BatchActions, Negotiate, ListActions
- `RequestEnvelope` / `AgentResponse` with request ID correlation
- Screenshot implementation (returns UiTree snapshot)
- State diff subscriptions (only send changed fields)
- Batch action execution (multiple actions in one request)
- Agent capability negotiation handshake
- WebSocket transport (`WsTransport`) alternative to stdin/stdout (feature-gated `ws-transport`)
- Protocol versioning (v2) with backward compatibility

#### Ontology System
- `Discoverable` trait on every widget (schema, capabilities, actions, state)
- `WidgetSchema` with `SemanticRole` classification
- `AgentCapability` enum (22+ granular capabilities)
- `AgentAction` with typed parameter validation
- `OntologyRegistry` with filtering by role/query
- `UiTree` / `UiNode` for hierarchical widget introspection
- `Accessibility` struct (label, description, keyboard_shortcut, live_region)

#### Widgets (30 total)
- Button — clickable action with enabled/disabled state
- Label — static/dynamic text display
- Checkbox — boolean toggle
- Radio — single-selection indicator
- TextInput — single-line text entry with cursor state
- TextArea — multi-line text editing with selection
- Slider — numeric value selection with range
- ProgressBar — determinate progress indicator
- Select — dropdown selection with label
- List — scrollable item list with selection
- Tabs — tabbed navigation
- Table — columnar data with sortable headers
- Scroll — scrollable content container
- Container — styled box with padding/border
- Panel — named content section
- Menu — hierarchical menu with submenus
- Tooltip — hover text with label display
- Tree — hierarchical expand/collapse with path-based actions
- Canvas — custom drawing surface with DrawCommand API
- Image — URI and RGBA display with fit modes (Cover, Contain, Fill, Original)
- Modal — dialog overlay with backdrop dimming and input blocking
- ColorPicker — HSV/hex color selection with preview
- Toolbar — action grouping with separators
- Splitter — resizable panels (horizontal/vertical)
- CommandPalette — fuzzy-search command launcher
- VirtualList — virtualized scrolling for large datasets
- RichText — Markdown rendering with `TextSpan` and `parse_markdown()`
- DatePicker — calendar grid with date selection
- Chart — Line/Bar/Pie charts via `Series` data
- DragDrop — drag-and-drop support with `DragPayload` types

#### Framework Features
- Hot-reload support for theme changes (`ThemeWatcher`, `load_from_json`, `save_to_json`)
- Internationalization framework (`I18n`, `MessageCatalog`, locale fallback, `t_fmt()`)
- Plugin system (`Plugin` trait, `PluginRegistry`, `PluginContext`)

#### Backend & Platform
- Web backend (`WebPainter` with `WebRenderOp` for wasm32/Canvas 2D)
- Headless rendering to image buffer (`ImagePainter` software rasterizer)
- Software rasterizer (pixel-level fill_rect, fill_circle, line, stroke, alpha blending)
- Multi-window support (`WindowManager`, `WindowConfig`, focus tracking)
- System tray integration (`TrayBackend` trait, `TrayConfig`, `NullTrayBackend`)
- Native file dialogs (`DialogBackend` trait, `OpenFileDialog`, `SaveFileDialog`, `MessageBox`)

#### Performance & Polish
- GPU-accelerated canvas rendering (`RenderBatch`, `RenderPrimitive`, quad merging)
- Profiling instrumentation (`Profiler`, `FrameProfile`, FPS/timing/widget count tracking)
- Memory optimization (`Arena` bump allocator, `VecPool` buffer reuse, `InlineString`)

#### Utilities
- Fuzzy matching (Jaro-Winkler scoring)
- Undo/Redo stack with configurable depth
- Backend configuration builder (window size, transparency, icon, decorations)
- State persistence (`StateStore` with serde serialization)

#### Animation
- 34 easing functions (linear, quad, cubic, quart, quint, sine, expo, circ, back, elastic, bounce)
- `Tween` interpolation with duration and easing
- `Spring` physics-based animation
- `Timeline` for coordinated animations
- `KeyframeSequence` for multi-keyframe animations

#### Testing & CI
- 108 tests (67 unit + 34 integration + doc tests)
- Test backend with `Painter` impl for non-GPU validation
- Criterion benchmark suite (easing, tween, ontology, virtual list)
- CI/CD pipeline (check, test, clippy, fmt, doc)

#### Examples
- `hello` — minimal Dewey application
- `counter` — Elm architecture with key events
- `agent_demo` — headless agent protocol interaction
- `showcase` — all major widgets in one window
- `canvas_drawing` — interactive shape builder
- `ontology_explorer` — headless ontology discovery
- `agent_headless` — full TodoApp agent session simulation
- `chat` — AI chat interface with simulated streaming responses

[Unreleased]: https://github.com/nervosys/DeweyGUI/compare/v1.0.0...HEAD
[1.0.0]: https://github.com/nervosys/DeweyGUI/releases/tag/v1.0.0
