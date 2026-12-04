# Phones

A Dewey application runs on Android and iOS unchanged: the same `Model`, the
same widgets, the same agent protocol. What a phone adds — touch, the Back
button, being sent to the background, the system bars, the on-screen keyboard —
is handled by the framework, and the few things only the application can decide
reach it as `Model::handle_mobile`.

| | Status |
|---|---|
| Android | **Runs.** Verified on an API 36 x86_64 emulator (see [What was run](#what-was-run)). Compiles for arm64-v8a, not yet run on a physical phone. |
| iOS | **Compiles, never run.** `cargo check --target aarch64-apple-ios` passes; nobody has run it on a simulator or a phone. Treat it as unverified. |
| Desktop | The same backend opens a phone-sized window, with the mouse standing in for a finger. This is how the example is developed. |

## Writing one

```toml
[dependencies]
deweygui = { version = "1.2", features = ["mobile"] }

[lib]
crate-type = ["cdylib", "rlib"]    # Android loads a shared library

[package.metadata.dewey.mobile]
app_id = "com.example.notes"
label = "Notes"
min_sdk = 26          # optional
target_sdk = 36       # optional
```

```rust
// src/lib.rs
use dewey::backend::mobile_host::MobileOptions;
use dewey::mobile::MobileEvent;
use dewey::prelude::*;

pub fn run(options: MobileOptions) {
    let program = Program::new(Notes::default());
    if let Err(e) = program.run_mobile(options) {
        log::error!("{e}");
    }
}

dewey::android_main!(run);   // expands to nothing off Android

// src/main.rs, for the desktop and iOS:
// fn main() { my_app::run(MobileOptions::default()) }
```

`examples/mobile` is a complete application (Dewey Notes) and the one every
claim on this page was checked against.

### What the application decides

```rust
fn handle_mobile(&self, event: MobileEvent) -> Option<Msg> {
    match event {
        // Consume Back while there is somewhere to go back to.
        MobileEvent::Back => self.open.map(|_| Msg::Close),
        MobileEvent::Suspended => Some(Msg::Save),
        _ => None,
    }
}
```

| Event | When | If the application returns `None` |
|---|---|---|
| `Back` | The system Back button or gesture | The application ends, as Back on an Android app's first screen does |
| `Suspended` | Sent to the background; the surface is gone | Nothing |
| `Resumed` | Brought back | Nothing |
| `LowMemory` | The system asks for memory back | Nothing |
| `InsetsChanged(Insets)` | The system bars, a notch or the keyboard moved | Nothing; layout already follows them |

### What the framework does

- **Touch.** A tap is a click, delivered when the finger lifts, so a thumb that
  lands on a button to scroll does not press it. Moving more than 8 points
  scrolls whatever scrollable region is under the finger, even when the finger
  is on one of its rows. A finger that starts on something draggable drags
  it. Holding still for 450 ms is a secondary click (a context menu), and does
  not press the button. A second finger is ignored. `TouchConfig` changes the
  numbers.
- **The safe area.** Layout and hit-testing happen inside the system bars, the
  display cut-out and the on-screen keyboard. On Android they are read from the
  platform's `WindowInsets` over JNI, because from Android 15 every
  application is drawn edge to edge and the native activity's own content
  rectangle is the whole screen. The agent's tree uses the same area, so an
  agent sees what a person can reach.
- **The keyboard.** Focusing a `TextInput` raises the on-screen keyboard; a tap
  on anything else lowers it. Text from the keyboard arrives as
  `Event::TextInput`, the same as a desktop keyboard's. The layout shrinks to
  stay above the keyboard while it is up.
- **Frames.** None unless something changed. With no tick, an idle application
  draws nothing, which is what a battery wants.

## Building

`scripts/mobile.py` builds, signs and installs without Gradle or Android
Studio. It needs the Android SDK (build-tools and a platform), the NDK,
`cargo-ndk`, and a JDK for `apksigner`. With the JDK's `javac` it also
compiles the one Java class a Dewey application has,
`scripts/android/DeweyActivity.java` (below); without it the activity is the
platform's `NativeActivity`, and only notification taps on a running
application are lost.

```sh
python scripts/mobile.py doctor                  # what is missing, and how to fix it
python scripts/mobile.py android build --release # an APK, signed with the debug key
python scripts/mobile.py android run --abi x86_64 --device emulator-5554
python scripts/mobile.py android run --agent     # with the agent port, see below
```

`--manifest-path` points it at your crate. A release build is signed with
`DEWEY_KEYSTORE`, `DEWEY_KEYSTORE_PASS` and `DEWEY_KEY_ALIAS` when they are
set, and with `~/.android/debug.keystore` (created if missing) when they are
not.

`python scripts/mobile.py ios run` exists and is unverified: there was no Mac
to run it on.

## Driving it with an agent

```rust
let program = Program::new(Notes::default()).with_agent_tcp("127.0.0.1:7878");
```

```sh
python scripts/mobile.py android run --agent     # adds INTERNET, runs adb forward
```

An agent on the development machine then speaks the ordinary protocol to
`127.0.0.1:7878`. So can every other application on the device, which is why
`--agent` is for development builds. Add `.with_agent_auth(AgentAuth::generate()?)`
and hand the token to the agent to keep them out; see
[agent-protocol.md](agent-protocol.md#authentication). It can also press Back and send the application away:

```json
{"id": "1", "request": {"type": "inject_event", "event": {"kind": "mobile", "event": "back"}}}
```

The reply says whether the application consumed it and whether it is still
running. The same request works against `HeadlessDriver`, so Back handling is
tested in CI with no phone at all. `tests/mobile_shell.rs` does exactly that,
for every behaviour above.

**Anything that can reach the port can operate the application.** Bind to
loopback, leave it off in a build you ship, and do not pass `--agent` for a
release.

## What was run

On an API 36 x86_64 emulator (1080×2400, density 420), each step checked by a
screenshot and by the agent's tree:

| Step | Result |
|---|---|
| Launch | Laid out inside the status and gesture bars (24 pt each) |
| Swipe 700 px up on the list's rows | List scrolled 266.7 pt (700 px at 2.625 px/pt), no row pressed |
| Tap a row | Note opened, on lift |
| System Back with a note open | Note closed, application still running |
| System Back on the list | Application ended; the next launch is a cold start |
| Tap the text field | Keyboard up, the list shrank to end above it (bottom inset 370 pt) |
| Type "Buy milk", Enter | Note added at the top |
| Tap outside the field | Keyboard down, layout restored |
| Home, then relaunch | `Suspended` and `Resumed` each delivered once |
| Agent `ping`, `get_tree`, `execute_action`, `get_state`, `validate`, `get_performance`, `screenshot`, `mobile back` over `adb forward` | All answered; `execute_action` opened a note, `validate` found nothing |

`get_performance` times Dewey's own work per frame (0.06 ms to render here),
not the GPU presenting it, so its frames per second on a phone are what the
CPU side could sustain, not what the screen shows.

Defects that run found, all fixed and most with a test:

- The content rectangle is the whole screen under edge-to-edge, so the title
  sat under the clock. Insets now come from `WindowInsets`.
- From API 36 Android handles Back itself (predictive back) and never told the
  application. The generated manifest opts out, which Android 16 honours.
- `ANativeActivity_showSoftInput` does not raise the keyboard on current
  Android. It is raised through `InputMethodManager` instead.
- winit drops Android's `InsetsChanged`, so the layout stayed under the
  keyboard until something else drew a frame. The host now redraws for a
  moment after raising or lowering it.
- The emulator's Vulkan driver takes a second to present a frame, long enough
  for Android to discard typed keys as stale ("Hello" arrived as "Hel"). In the
  emulator the backend draws with GL (100–190 ms); a phone keeps Vulkan.
  `WGPU_BACKEND` overrides either.
- A busy device delivers a whole swipe in a burst whose last position is the
  lift, and the lift's movement was ignored: 267 points of swipe scrolled 22.
- A tap drew a frame on landing, and at a second a frame the lift arrived late
  enough to read as a long press.
- Android keeps a finished activity's process and starts the next launch in it,
  where a second event loop cannot be created. `android_main!` ends the process
  when the application returns.
- wgpu's debug labels crashed the emulator's Vulkan driver, and its default
  limits exceeded what the emulator offers.

And four in the desktop code, which surfaced only because a phone uses it
differently:

- A right-click pressed a button, on every host. A long press is a
  right-click.
- A scroll over a list's rows did not reach the list, on every host: it was
  routed to the topmost widget only, which was a row.
- The default backend reported a wheel turn's position as (0, 0).
- In the default backend, two scrolls in one frame moved the list once: each
  computed its target from the offset the frame was drawn with.

## Against Tauri 2

Tauri 2 is a webview shell: the interface is a web page, the logic is Rust or
JavaScript, and the two talk over IPC. Dewey draws its own widgets from Rust
with no webview, and its interface can be driven by an agent through a
protocol rather than by scraping a DOM. What that comparison looks like today,
feature by feature:

| | Dewey | Tauri 2 |
|---|---|---|
| Windows, macOS, Linux | Yes | Yes |
| Web | wasm32 | (is a web page) |
| Android | Runs (emulator verified) | Yes |
| iOS | Compiles, unverified | Yes |
| Interface technology | Rust widgets, GPU drawn | HTML/CSS/JS in the system webview |
| Agent control | Built in: schema, tree, actions, validation | None; accessibility tree or DOM scraping |
| Build to APK | `scripts/mobile.py`, no Gradle | Gradle project generated |
| App bundle (AAB) for Play | **No** | Yes |
| iOS project / IPA | **No** | Xcode project generated |
| Desktop installers (MSI, DMG, deb, AppImage) | **No** | Yes |
| Auto-updater | **No** | Plugin |
| System tray | Yes (`system-tray`) | Yes |
| Multiple windows | **No** (`WindowManager` keeps records, opens nothing) | Yes |
| File and message dialogs | Desktop (`dialogs` feature) and Android (document picker, `AlertDialog`; emulator verified). Open answers with copies, Save with a file mirrored into the document; no directory picking on Android; **none on iOS** | Plugin |
| Clipboard | Desktop and Android (text; Android exercised on the emulator); **none on iOS** | Plugin |
| Notifications | Desktop (`notifications` feature) and Android, which asks for `POST_NOTIFICATIONS` on first use. Tags replace, cancel and report taps to `update` on Android and Linux, not on Windows or macOS; lock-screen privacy on Android. **None on iOS**; no action buttons | Plugin |
| Deep links / URL schemes | `Program::on_deep_link`. Android (emulator verified, running and cold); Windows and Linux when started with the link, the scheme registered by hand and **no forwarding to a running instance**; **none on macOS or iOS** | Plugin |
| Biometric prompt (Android `BiometricPrompt`) | **No** | Plugin |
| JNI access for other crates | `ndk_context` is initialised (JavaVM, Application); `MobileOptions::android_app` is public | Plugin API |
| Background work posting to the UI | Yes: `Command::Task`/`Stream` run on threads, `Program::sender` for long-lived workers | Async commands, events |
| iOS safe area | **No** (winit 0.30 cannot ask); set `MobileOptions::insets` | Yes |
| Runtime permissions | `Command::request_permission` → `Granted`, `Denied` or `Blocked`, on Android through the system's dialog (emulator verified); declared through `permissions = [...]` for `scripts/mobile.py`. Granted on the desktop; **none on iOS** | Capabilities system |

So Dewey is not yet a complete Tauri 2 replacement. It covers what a phone
application's *interface* needs, on Android today. The bolded rows are what
remains for the rest: packaging (AAB, IPA, desktop installers, signing for
stores), the platform services Tauri ships as plugins (desktop deep-link
registration and single-instance forwarding, deep links on Apple platforms, an
updater, the iOS clipboard, notifications and dialogs), real
multiple windows, and an iOS run on real hardware.

### Notifications on Android

`Command::notify` posts through `NotificationManager` on one channel,
"Notifications". From Android 13 the application needs `POST_NOTIFICATIONS`:
declare it in the package's metadata,

```toml
[package.metadata.dewey.mobile]
permissions = ["POST_NOTIFICATIONS"]
```

and the first notification sent without it asks the user. With
`DeweyActivity`, which hears the answer, that notification waits for it and
posts if the user allows it. Without, it is dropped, and later ones post once
allowed. An application that wants to say why before the dialog asks first
itself, with `Command::request_permission` (below), as the example's Remind
does. A tap brings the running
application forward as it was. All of this was exercised on the emulator
(API 36): the request dialog, the notification in the shade, and a tap from
the home screen returning to the same process with the same note open. The
first version of that tap started a second activity, which android-activity
cannot host, and the application restarted and lost its screen; the intent
now brings the existing task forward.

A notification with a [tag](../src/notification.rs) is posted under it, so
a second with the same tag replaces the first and
`Command::cancel_notification(tag)` removes it. A tap opens the application
with the tag in the intent's data (`dewey-notification:<tag>`), and the
library hands it to `Program::on_notification_tap`:

- **The tap starts the application.** The tag is in the intent the activity
  started with, and is read once at startup.
- **The application is running.** Android passes the intent to
  `Activity.onNewIntent`, which `NativeActivity` ignores and android-activity
  never hears of — nor does winit, which also drops `onResume`. So the
  activity `scripts/mobile.py` builds is `DeweyActivity`, `NativeActivity` with
  an `onNewIntent` that calls a native method the library registers at
  startup. It is the only Java in a Dewey application, and `mobile.py`
  compiles it with `javac` and `d8` from the SDK — no Gradle.

`LockScreen::Redacted(text)` makes a notification `VISIBILITY_PRIVATE` with a
public version showing only `text`; `LockScreen::Hidden` is
`VISIBILITY_SECRET`.

Exercised on the emulator (API 36), driven over the agent protocol:

- **Replace.** Remind twice on one note left one notification, tagged
  `note-3`, `vis=PRIVATE`, with a public version.
- **Cancel.** Delete on the note removed its notification.
- **Tap while running.** From the list, a tap on the notification opened
  that note in the same process, and the notification cleared.
- **Tap that starts the application.** With the process killed and the
  notification still showing, a tap started a new process on that note.

Android logs a tap's intent as `dat=dewey-notification:`, without the tag,
but keeps the tag in its notification records (`dumpsys notification`) for
as long as the notification shows.

### Deep links

An application names the schemes it takes and what a link means:

```rust
Program::new(Notes::default()).on_deep_link(["dewey-notes"], Msg::Linked)
```

`Msg::Linked(url)` gets the whole URL, as sent. A web page can send one, so
check it before acting on it: the example opens `dewey-notes://note/3` only
if it has a note 3, and logs anything else.

**Android.** The package metadata lists the same schemes,

```toml
[package.metadata.dewey.mobile]
deep_links = ["dewey-notes"]
```

and `scripts/mobile.py` gives the activity a `VIEW` intent filter for each
(`BROWSABLE`, so a page in a browser can open it). The link arrives through
the same two doors as a tap on a notification: the intent that starts the
application, or `DeweyActivity.onNewIntent` while it runs. The activity is
`singleTask`. Without that, a link sent while the application is in the
background starts a second activity in its task, and android-activity cannot
host two.

Exercised on the emulator (API 36) with
`am start -a android.intent.action.VIEW -d dewey-notes://note/N`, the model
read over the agent protocol:

- **Running, in front.** Note 2 opened in the same process.
- **Running, behind the home screen.** The task came forward, and note 5
  opened in the same process. The task held one activity.
- **Not a note.** `dewey-notes://settings` changed nothing and was logged.
- **Not running.** Note 7 opened in a new process.

**Windows and Linux** start the application with the link as an argument,
and the host delivers the first argument with a listed scheme once the
window opens. Nothing registers the scheme yet; an installer would. By hand:

- **Windows:** under `HKEY_CURRENT_USER\Software\Classes\dewey-notes`, set the
  default value to `URL:dewey-notes` and add an empty `URL Protocol` value.
  Then, under `shell\open\command` beneath it, set the default value to
  `"C:\path	o
otes.exe" "%1"`.
- **Linux:** a `.desktop` file in `~/.local/share/applications` with
  `Exec=/path/to/notes %u` and `MimeType=x-scheme-handler/dewey-notes;`,
  then `xdg-mime default notes.desktop x-scheme-handler/dewey-notes`.

Neither has been exercised: the argument parsing is unit-tested, but no OS
has launched a Dewey application from a link. A link that arrives while the
application is already open starts a **second instance**, which gets the
link. Forwarding it to the first, as Tauri's single-instance plugin does, is
not built.

**macOS and iOS** send links as Apple events to the application delegate,
which winit 0.30 does not pass on. They are not delivered.

### Runtime permissions

`Command::request_permission("CAMERA", Msg::Camera)` asks the user and
delivers a `PermissionAnswer`:

- **`Granted`.** At once, with no dialog, if the application already has
  the permission, and always on the desktop, which has no runtime
  permissions of this kind.
- **`Denied`.** The user said no. Asking again shows the dialog again, so say
  why first.
- **`Blocked`.** Android will not ask again: the user refused twice, or the
  permission is not in the manifest. Only Settings can change it. iOS and
  the web answer this too, since asking is not built there.

Names are Android's: `CAMERA` means `android.permission.CAMERA`, and the
permission must be in `permissions = [...]`. The answer arrives in
`DeweyActivity.onRequestPermissionsResult`, which `NativeActivity` drops.
Without `DeweyActivity` a permission already granted is still `Granted`,
and anything else is `Denied` without asking. Android shows one permission
dialog at a time and refuses a request made while one is open, so requests
are made one after another.

Android does not say whether a refusal came from the user or from its own
"don't ask again". Only `shouldShowRequestPermissionRationale` says whether
the user may still be asked, and that is yes only between the first refusal
and the second. So the host combines what it said before and after the
request with a note, in the application's data directory, of which
permissions it has asked for:

| May ask before | May ask after | Asked before | Answer |
|---|---|---|---|
| any | yes | any | `Denied` (first refusal) |
| yes | no | any | `Blocked` (second refusal) |
| no | no | yes | `Blocked` (refused without a dialog) |
| no | no | no | `Denied` (dismissed without an answer) |

How quickly the answer comes cannot settle it: refusing without a dialog
took 2.4 seconds on the emulator, because Android still starts and finishes
its permission activity. The first version tried timing, and the emulator
showed it reporting `Denied` for a blocked permission.

Exercised on the emulator (API 36), through the example's Remind. Remind asks
for `POST_NOTIFICATIONS` itself and explains a refusal:

- **Fresh install, Allow.** The dialog appeared, and the first notification
  posted.
- **Revoked, then refused.** `Denied`, and "Reminders are off".
- **Refused again.** Android's "don't ask again" button. `Blocked`, and
  "Reminders are blocked".
- **Remind once more.** No dialog. `Blocked`.

### Dialogs on Android

`Command::open_file`, `save_file` and `message_box` work on Android as on
the desktop: the dialog runs on a task thread, the application keeps
drawing, and the answer arrives as a message. Open and Save show the
system's document picker (`ACTION_OPEN_DOCUMENT`, `ACTION_CREATE_DOCUMENT`);
a message is an `AlertDialog` with OK, and Cancel when asked for.

Both go through `DeweyActivity`: the picker answers in `onActivityResult`,
which `NativeActivity` drops, and an `AlertDialog` has to be built on the UI
thread, which native code has no way to post to. Without a JDK when the APK
is built, every dialog answers as if cancelled.

A document on Android has no path, only a `content://` URI, and a dialog
answers with paths. So:

- **Open** copies each picked document into the application's cache
  directory, under the document's own name, and answers with the copies.
  Android may clear the cache while the application is not running.
- **Save** answers with a file in the cache directory, named as the document
  is, and keeps the document open. Each time a write to that file is closed —
  `std::fs::write` returning, a `File` dropped, a temporary file renamed over
  it — its contents are copied into the document. A path to the open
  document itself (`/proc/self/fd/<n>`) was tried first; reopening it is
  refused, because the file belongs to the storage provider.
- **Filters** become MIME types. The picker filters by type, not extension,
  so an extension Android has no type for means every document is offered.
- **Picking a directory** is not supported: the tree picker answers with a
  tree URI, which no copy or path stands in for.

Exercised on the emulator (API 36), through the mobile example's Export and
Import, the model read over the agent protocol and the system UI driven with
`uiautomator`:

- **Save.** Export on Note 1 offered `note-1.txt` in Downloads. After SAVE,
  `/sdcard/Download/note-1.txt` held "Note 1".
- **Open, then Cancel.** Import offered that document. The copy was read,
  the confirmation asked "Add 1 note(s)?", and Cancel left 30 notes.
- **Open, then OK.** 31 notes, the first "Note 1", then an OK-only "Imported"
  message, which Back dismissed.
- **Backing out.** Back in either picker changed nothing.

All of it in one process. The copying a save does is tested on Linux, where it
runs as well (`mobile_host/staging.rs`).
