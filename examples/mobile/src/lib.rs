//! Dewey Notes: a small application that exercises everything a phone adds.
//!
//! - **Touch.** Tap a note to open it; drag the list to scroll it. A tap
//!   activates on lift, so a thumb that lands on a note to scroll does not
//!   open it.
//! - **Back.** Back from an open note returns to the list. Back from the list
//!   is not handled, so the default applies and the application ends.
//! - **The keyboard.** Tapping the text field raises the on-screen keyboard;
//!   tapping anywhere else lowers it.
//! - **The lifecycle.** The header counts how often the application has been
//!   sent to the background and brought back.
//! - **The safe area.** Everything is laid out inside the system bars; the
//!   header says how large they are.
//! - **The clipboard.** Copy on an open note puts it on the system clipboard;
//!   Paste on the list appends the clipboard's text to the draft.
//! - **Notifications.** Remind on an open note posts it as a notification,
//!   tagged with the note's id: Remind again replaces it rather than adding a
//!   second, deleting the note removes it, and tapping it opens the note. A
//!   locked screen shows only "Reminder". Remind asks for permission to post
//!   first (Android 13 and later show the system's dialog; the desktop has
//!   nothing to ask) and says so if the answer is no, or if Android will not
//!   ask again.
//! - **Dialogs.** Export on an open note saves it as a text document where
//!   the system's picker says; Import on the list picks text documents, asks
//!   whether to add them, and says how many it added.
//! - **Deep links.** `dewey-notes://note/3` opens note 3, from a page in a
//!   browser, another application, or
//!   `adb shell am start -a android.intent.action.VIEW -d dewey-notes://note/3`.
//!
//! And an agent can drive all of it: build with `--features agent` and
//! `adb forward tcp:7878 tcp:7878`, then speak the protocol to port 7878.

use dewey::backend::mobile_host::MobileOptions;
use dewey::dialog::{FileFilter, MessageBox, MessageBoxResult, OpenFileDialog, SaveFileDialog};
use dewey::mobile::{Insets, MobileEvent};
use dewey::notification::{LockScreen, Notification};
use dewey::permission::PermissionAnswer;
use dewey::prelude::*;
use dewey::widget::input::TextInputState;
use dewey::widget::scroll::ScrollState;
use std::cell::RefCell;

const ROW: f32 = 56.0;

pub struct Notes {
    notes: Vec<String>,
    /// Each note's id, which stays its own as notes are added and deleted
    /// around it: what a notification is tagged with.
    ids: Vec<u32>,
    next_id: u32,
    draft: String,
    open: Option<usize>,
    scroll: RefCell<ScrollState>,
    suspended: u32,
    resumed: u32,
    insets: Insets,
    /// Notes picked for import, waiting for the user to say yes.
    importing: Vec<String>,
}

impl Default for Notes {
    fn default() -> Self {
        Self {
            notes: (1..=30).map(|i| format!("Note {i}")).collect(),
            ids: (1..=30).collect(),
            next_id: 31,
            draft: String::new(),
            open: None,
            scroll: RefCell::new(ScrollState::new()),
            suspended: 0,
            resumed: 0,
            insets: Insets::ZERO,
            importing: Vec::new(),
        }
    }
}

#[derive(Debug)]
pub enum Msg {
    Type(String),
    Erase,
    Add,
    Open(usize),
    Close,
    Delete,
    Copy,
    Paste,
    Pasted(Option<String>),
    Remind,
    /// Whether notifications may be posted, asked for by Remind.
    RemindAllowed(PermissionAnswer),
    /// Pick text documents to add as notes.
    Import,
    /// The documents picked, as copies the application can read.
    Picked(Vec<std::path::PathBuf>),
    /// Whether to add what was picked.
    ImportAnswered(MessageBoxResult),
    /// A message was closed, and nothing follows from it.
    Dismissed,
    /// Save the open note as a text document.
    Export,
    /// Where to save it; `None` if the user backed out.
    ExportTo(Option<std::path::PathBuf>),
    /// The notification with this tag was tapped.
    Reminded(String),
    /// A deep link with the application's scheme, `dewey-notes://note/<id>`.
    Linked(String),
    Mobile(MobileEvent),
}

impl Model for Notes {
    type Msg = Msg;

    fn title(&self) -> &str {
        "Dewey Notes"
    }

    fn update(&mut self, msg: Msg) -> Command<Msg> {
        match msg {
            Msg::Type(text) => {
                if self.open.is_none() {
                    self.draft.push_str(&text);
                }
            }
            Msg::Erase => {
                self.draft.pop();
            }
            Msg::Add => {
                let text = self.draft.trim();
                if !text.is_empty() {
                    self.notes.insert(0, text.to_string());
                    self.ids.insert(0, self.next_id);
                    self.next_id += 1;
                    self.draft.clear();
                    self.scroll.borrow_mut().offset_y = 0.0;
                }
            }
            Msg::Open(i) => self.open = Some(i),
            Msg::Close => self.open = None,
            Msg::Delete => {
                if let Some(i) = self.open.take().filter(|&i| i < self.notes.len()) {
                    self.notes.remove(i);
                    let id = self.ids.remove(i);
                    // A reminder of a note that is gone would open nothing.
                    return Command::cancel_notification(tag(id));
                }
            }
            Msg::Copy => {
                if let Some(note) = self.open.and_then(|i| self.notes.get(i)) {
                    return Command::copy_text(note.clone());
                }
            }
            Msg::Paste => return Command::read_clipboard(Msg::Pasted),
            Msg::Pasted(text) => {
                if let Some(text) = text {
                    self.draft.push_str(&text);
                }
            }
            Msg::Remind => {
                if self.open.is_some() {
                    return Command::request_permission("POST_NOTIFICATIONS", Msg::RemindAllowed);
                }
            }
            Msg::RemindAllowed(PermissionAnswer::Denied) => {
                return Command::message_box(
                    MessageBox::new("Reminders are off", "Allow notifications to be reminded."),
                    |_| Msg::Dismissed,
                );
            }
            Msg::RemindAllowed(PermissionAnswer::Blocked) => {
                return Command::message_box(
                    MessageBox::new(
                        "Reminders are blocked",
                        "Turn on notifications for Dewey Notes in Settings.",
                    ),
                    |_| Msg::Dismissed,
                );
            }
            Msg::RemindAllowed(_) => {
                if let Some(i) = self.open.filter(|&i| i < self.notes.len()) {
                    return Command::notify(
                        Notification::new("Reminder")
                            .body(self.notes[i].clone())
                            .tag(tag(self.ids[i]))
                            .lock_screen(LockScreen::Redacted("Reminder".into())),
                    );
                }
            }
            Msg::Import => {
                return Command::open_file(
                    OpenFileDialog::new("Import notes")
                        .with_filter(text_files())
                        .with_multiple(true),
                    Msg::Picked,
                );
            }
            Msg::Picked(paths) => {
                self.importing = paths
                    .iter()
                    .filter_map(|p| std::fs::read_to_string(p).ok())
                    .map(|text| text.trim().to_string())
                    .filter(|text| !text.is_empty())
                    .collect();
                let n = self.importing.len();
                if n > 0 {
                    return Command::message_box(
                        MessageBox::new("Import", format!("Add {n} note(s)?")).with_cancel(),
                        Msg::ImportAnswered,
                    );
                }
            }
            Msg::ImportAnswered(answer) => {
                let notes = std::mem::take(&mut self.importing);
                if answer == MessageBoxResult::Ok {
                    let n = notes.len();
                    for note in notes {
                        self.notes.insert(0, note);
                        self.ids.insert(0, self.next_id);
                        self.next_id += 1;
                    }
                    return Command::message_box(
                        MessageBox::new("Imported", format!("Added {n} note(s).")),
                        |_| Msg::Dismissed,
                    );
                }
            }
            Msg::Dismissed => {}
            Msg::Export => {
                if let Some(i) = self.open.filter(|&i| i < self.notes.len()) {
                    return Command::save_file(
                        SaveFileDialog::new("Export note")
                            .with_name(format!("note-{}.txt", self.ids[i]))
                            .with_filter(text_files()),
                        Msg::ExportTo,
                    );
                }
            }
            Msg::ExportTo(path) => {
                let note = self.open.and_then(|i| self.notes.get(i));
                let written = match (path, note) {
                    (Some(path), Some(note)) => std::fs::write(&path, note).map_err(|e| (path, e)),
                    _ => Ok(()),
                };
                if let Err((path, e)) = written {
                    log::warn!("could not export to {}: {e}", path.display());
                }
            }
            Msg::Reminded(tag) => {
                let id = tag.strip_prefix("note-").and_then(|id| id.parse().ok());
                self.open_id(id);
            }
            Msg::Linked(url) => {
                // From outside the application: anything that is not a note
                // it has is ignored.
                let id = url
                    .strip_prefix(LINK_SCHEME)
                    .and_then(|rest| rest.strip_prefix("://note/"))
                    .and_then(|id| id.trim_end_matches('/').parse().ok());
                if id.is_none() {
                    log::info!("not a link to a note: {url}");
                }
                self.open_id(id);
            }
            Msg::Mobile(MobileEvent::Suspended) => self.suspended += 1,
            Msg::Mobile(MobileEvent::Resumed) => self.resumed += 1,
            Msg::Mobile(MobileEvent::InsetsChanged(insets)) => self.insets = insets,
            Msg::Mobile(other) => log::info!("mobile event: {other:?}"),
        }
        Command::None
    }

    fn handle_event(&self, event: Event) -> Option<Msg> {
        match event {
            Event::TextInput(text) => Some(Msg::Type(text)),
            Event::Key(k) if k.kind == dewey::event::KeyEventKind::Press => match k.code {
                KeyCode::Backspace => Some(Msg::Erase),
                KeyCode::Enter => Some(Msg::Add),
                _ => None,
            },
            _ => None,
        }
    }

    fn handle_mobile(&self, event: MobileEvent) -> Option<Msg> {
        match event {
            // Consumed only while a note is open. On the list it is left to
            // the default, which ends the application, as Back does on the
            // first screen of any Android application.
            MobileEvent::Back => self.open.map(|_| Msg::Close),
            other => Some(Msg::Mobile(other)),
        }
    }

    fn view(&self, frame: &mut Frame<'_>) {
        let full = frame.area;
        let area = full.inner(&Margin::uniform(8.0));
        frame
            .painter()
            .fill_rect(full, Color::from_rgb8(24, 24, 32), 0.0);
        match self.open {
            Some(i) => self.detail(i, area, frame),
            None => self.list(area, frame),
        }
    }
}

impl Notes {
    /// Open the note with this id, if there is one.
    fn open_id(&mut self, id: Option<u32>) {
        if let Some(i) = id.and_then(|id| self.ids.iter().position(|&n| n == id)) {
            self.open = Some(i);
        }
    }

    fn header(&self, title: String, area: Rect, frame: &mut Frame<'_>) {
        let rows = area.rows_of(&[28.0, 18.0]);
        Label::new(title)
            .agent_id("title")
            .fg(Color::WHITE)
            .render(rows[0], frame);
        Label::new(format!(
            "suspended {} · resumed {} · insets {:.0}/{:.0}",
            self.suspended, self.resumed, self.insets.top, self.insets.bottom
        ))
        .agent_id("status")
        .fg(Color::GRAY)
        .render(rows[1], frame);
    }

    fn list(&self, area: Rect, frame: &mut Frame<'_>) {
        let parts = area.rows_of(&[50.0, 52.0]);
        let list = Rect::new(
            area.x,
            parts[1].bottom() + 8.0,
            area.width,
            (area.bottom() - parts[1].bottom() - 8.0).max(0.0),
        );

        // The list first, so the header drawn after it wins a tap where a
        // row scrolled half out of view still overlaps.
        ScrollArea::vertical()
            .on_scroll("notes_scroll", |app: &mut Notes, _x, y| {
                if let Some(y) = y {
                    let max = (app.notes.len() as f32 * ROW - 200.0).max(0.0);
                    app.scroll.borrow_mut().offset_y = y.min(max);
                }
            })
            .render(list, frame, &mut self.scroll.borrow_mut());
        let offset = self.scroll.borrow().offset_y;
        frame.painter().push_clip(list);
        for (i, note) in self.notes.iter().enumerate() {
            let row = Rect::new(
                list.x,
                list.y + i as f32 * ROW - offset,
                list.width,
                ROW - 6.0,
            );
            // Only the part of a row inside the list can be tapped.
            let Some(visible) = row.intersection(&list) else {
                continue;
            };
            if visible.height < 1.0 {
                continue;
            }
            Button::new(note.clone())
                .action(format!("note_{i}"), Msg::Open(i))
                .render(visible, frame);
        }
        frame.painter().pop_clip();

        self.header(format!("Notes ({})", self.notes.len()), parts[0], frame);
        let input = parts[1].cols_of(&[parts[1].width - 240.0, 80.0, 80.0, 80.0]);
        let mut state = TextInputState::new();
        state.text = self.draft.clone();
        state.cursor = self.draft.chars().count();
        TextInput::new()
            .placeholder("Write a note…")
            .on_input("draft", |app: &mut Notes, text: &str| {
                app.draft = text.into();
            })
            .render(input[0].inner(&Margin::uniform(4.0)), frame, &mut state);
        Button::new("Paste")
            .action("paste", Msg::Paste)
            .render(input[1].inner(&Margin::uniform(4.0)), frame);
        Button::new("Add")
            .action("add", Msg::Add)
            .render(input[2].inner(&Margin::uniform(4.0)), frame);
        Button::new("Import")
            .action("import", Msg::Import)
            .render(input[3].inner(&Margin::uniform(4.0)), frame);
    }

    fn detail(&self, i: usize, area: Rect, frame: &mut Frame<'_>) {
        let rows = area.rows_of(&[50.0, 80.0, 52.0, 52.0, 52.0, 52.0, 52.0]);
        self.header("Note".into(), rows[0], frame);
        Label::new(self.notes.get(i).cloned().unwrap_or_default())
            .agent_id("note_text")
            .fg(Color::WHITE)
            .render(rows[1], frame);
        Button::new("Back")
            .action("back", Msg::Close)
            .render(rows[2].inner(&Margin::uniform(4.0)), frame);
        Button::new("Delete")
            .action("delete", Msg::Delete)
            .render(rows[3].inner(&Margin::uniform(4.0)), frame);
        Button::new("Copy")
            .action("copy", Msg::Copy)
            .render(rows[4].inner(&Margin::uniform(4.0)), frame);
        Button::new("Remind")
            .action("remind", Msg::Remind)
            .render(rows[5].inner(&Margin::uniform(4.0)), frame);
        Button::new("Export")
            .action("export", Msg::Export)
            .render(rows[6].inner(&Margin::uniform(4.0)), frame);
    }
}

/// Plain text, the only kind of document Import and Export deal in.
fn text_files() -> FileFilter {
    FileFilter::new("Text", vec!["txt".into()])
}

/// The tag of the note with this id's notification.
fn tag(id: u32) -> String {
    format!("note-{id}")
}

/// Run the application. The desktop and iOS call this from `main`; Android
/// from the `android_main` below.
/// The scheme of this application's links. Also in Cargo.toml's
/// `deep_links`, which is what Android is told.
pub const LINK_SCHEME: &str = "dewey-notes";

pub fn run(options: MobileOptions) {
    #[cfg(target_os = "android")]
    android_logger::init_once(
        android_logger::Config::default().with_max_level(log::LevelFilter::Info),
    );
    // No tick: nothing here animates, and on a phone a frame drawn sixty
    // times a second while nothing changes is battery spent on nothing. The
    // host still draws on every touch, every agent request and every change.
    let program = Program::new(Notes::default())
        .with_options(ProgramOptions {
            tick_rate: None,
            width: 390.0,
            height: 780.0,
            ..ProgramOptions::default()
        })
        .on_notification_tap(Msg::Reminded)
        .on_deep_link([LINK_SCHEME], Msg::Linked);
    // An agent on the development machine reaches a device through
    // `adb forward tcp:7878 tcp:7878`. Off unless asked for: anything that
    // can reach the port can operate the application.
    let program = if std::env::var_os("DEWEY_AGENT_TCP").is_some() || cfg!(feature = "agent") {
        program.with_agent_tcp("127.0.0.1:7878")
    } else {
        program
    };
    if let Err(e) = program.run_mobile(options) {
        log::error!("{e}");
    }
}

dewey::android_main!(run);
