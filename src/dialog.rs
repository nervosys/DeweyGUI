//! Open, save and message dialogs.
//!
//! An application asks for one with [`Command::open_file`],
//! [`Command::save_file`] or [`Command::message_box`]; the dialog runs on a
//! task thread, so the window keeps drawing behind it, and the answer arrives
//! as a message.
//!
//! Which [`DialogBackend`] answers is the host's choice. With the `dialogs`
//! feature, a desktop window uses `NativeDialogBackend`: the system's own
//! dialogs on Windows and macOS, and the XDG desktop portal on Linux. On
//! Android the mobile host uses the system's document picker and an
//! `AlertDialog`; a picked document has no path there, so Open answers with
//! copies and Save with a file that is copied into the document whenever a
//! write to it is closed (docs/mobile.md). Everything else — the headless
//! driver, iOS, an Android build without `DeweyActivity`, a desktop build
//! without the feature — uses [`NullDialogBackend`], which answers as if the
//! user had cancelled. [`Program::with_dialogs`] replaces the host's choice, which is
//! how a test answers a dialog.
//!
//! Until the unreleased version this module was types only, and the runtime
//! never called a backend.
//!
//! [`Command::open_file`]: crate::runtime::Command::open_file
//! [`Command::save_file`]: crate::runtime::Command::save_file
//! [`Command::message_box`]: crate::runtime::Command::message_box
//! [`Program::with_dialogs`]: crate::runtime::Program::with_dialogs

use std::path::PathBuf;

use crate::ontology::*;

/// A file filter (e.g. "Images", &["png", "jpg"]).
#[derive(Debug, Clone)]
pub struct FileFilter {
    /// Display name for the filter.
    pub name: String,
    /// File extensions (without dot).
    pub extensions: Vec<String>,
}

impl FileFilter {
    /// Create a file filter.
    pub fn new(name: impl Into<String>, extensions: Vec<String>) -> Self {
        Self {
            name: name.into(),
            extensions,
        }
    }
}

/// Configuration for an open-file dialog.
#[derive(Debug, Clone, Default)]
pub struct OpenFileDialog {
    /// Dialog title.
    pub title: String,
    /// Starting directory.
    pub default_path: Option<PathBuf>,
    /// File filters.
    pub filters: Vec<FileFilter>,
    /// Allow multiple file selection.
    pub multiple: bool,
    /// Allow picking directories.
    pub directory: bool,
}

impl OpenFileDialog {
    /// Create an open-file dialog.
    pub fn new(title: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            ..Default::default()
        }
    }

    /// Set the starting directory.
    pub fn with_path(mut self, path: impl Into<PathBuf>) -> Self {
        self.default_path = Some(path.into());
        self
    }

    /// Add a file filter.
    pub fn with_filter(mut self, filter: FileFilter) -> Self {
        self.filters.push(filter);
        self
    }

    /// Allow multiple selection.
    pub fn with_multiple(mut self, multiple: bool) -> Self {
        self.multiple = multiple;
        self
    }

    /// Allow directory picking.
    pub fn with_directory(mut self, directory: bool) -> Self {
        self.directory = directory;
        self
    }
}

/// Configuration for a save-file dialog.
#[derive(Debug, Clone, Default)]
pub struct SaveFileDialog {
    /// Dialog title.
    pub title: String,
    /// Default file name.
    pub default_name: String,
    /// Starting directory.
    pub default_path: Option<PathBuf>,
    /// File filters.
    pub filters: Vec<FileFilter>,
}

impl SaveFileDialog {
    /// Create a save-file dialog.
    pub fn new(title: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            ..Default::default()
        }
    }

    /// Set the default file name.
    pub fn with_name(mut self, name: impl Into<String>) -> Self {
        self.default_name = name.into();
        self
    }

    /// Set the starting directory.
    pub fn with_path(mut self, path: impl Into<PathBuf>) -> Self {
        self.default_path = Some(path.into());
        self
    }

    /// Add a file filter.
    pub fn with_filter(mut self, filter: FileFilter) -> Self {
        self.filters.push(filter);
        self
    }
}

/// Result of a message box.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MessageBoxResult {
    Ok,
    Cancel,
    Yes,
    No,
}

/// A message box configuration.
#[derive(Debug, Clone)]
pub struct MessageBox {
    /// Title.
    pub title: String,
    /// Message body.
    pub message: String,
    /// Whether to show Cancel button.
    pub show_cancel: bool,
}

impl MessageBox {
    /// Create a message box.
    pub fn new(title: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            message: message.into(),
            show_cancel: false,
        }
    }

    /// Show a Cancel button.
    pub fn with_cancel(mut self) -> Self {
        self.show_cancel = true;
        self
    }
}

/// Trait for native dialog backends.
pub trait DialogBackend {
    /// Show an open-file dialog. Returns selected paths, or empty if cancelled.
    fn open_file(&self, config: &OpenFileDialog) -> Vec<PathBuf>;

    /// Show a save-file dialog. Returns the chosen path, or None if cancelled.
    fn save_file(&self, config: &SaveFileDialog) -> Option<PathBuf>;

    /// Show a message box. Returns the user's response.
    fn message_box(&self, config: &MessageBox) -> MessageBoxResult;
}

impl<T: DialogBackend + ?Sized> DialogBackend for std::sync::Arc<T> {
    fn open_file(&self, config: &OpenFileDialog) -> Vec<PathBuf> {
        (**self).open_file(config)
    }

    fn save_file(&self, config: &SaveFileDialog) -> Option<PathBuf> {
        (**self).save_file(config)
    }

    fn message_box(&self, config: &MessageBox) -> MessageBoxResult {
        (**self).message_box(config)
    }
}

/// The platform's own dialogs, over `rfd`. Desktop only, with the `dialogs`
/// feature.
///
/// Each dialog runs on the task thread that asked for it. It has no parent
/// window — the window handle cannot leave the UI thread — so it is not
/// modal: the application keeps drawing and taking input while it is open,
/// and can open a second. On Linux it needs a desktop portal at runtime, and
/// `zenity` for message boxes; without them a dialog answers as cancelled.
#[cfg(all(
    feature = "dialogs",
    not(any(target_os = "android", target_os = "ios", target_arch = "wasm32"))
))]
#[derive(Debug, Default, Clone, Copy)]
pub struct NativeDialogBackend;

#[cfg(all(
    feature = "dialogs",
    not(any(target_os = "android", target_os = "ios", target_arch = "wasm32"))
))]
impl NativeDialogBackend {
    fn file_dialog(title: &str, path: &Option<PathBuf>, filters: &[FileFilter]) -> rfd::FileDialog {
        let mut dialog = rfd::FileDialog::new();
        if !title.is_empty() {
            dialog = dialog.set_title(title);
        }
        if let Some(path) = path {
            dialog = dialog.set_directory(path);
        }
        for filter in filters {
            dialog = dialog.add_filter(&filter.name, &filter.extensions);
        }
        dialog
    }
}

#[cfg(all(
    feature = "dialogs",
    not(any(target_os = "android", target_os = "ios", target_arch = "wasm32"))
))]
impl DialogBackend for NativeDialogBackend {
    fn open_file(&self, config: &OpenFileDialog) -> Vec<PathBuf> {
        let dialog = Self::file_dialog(&config.title, &config.default_path, &config.filters);
        let picked = match (config.directory, config.multiple) {
            (true, true) => dialog.pick_folders(),
            (true, false) => dialog.pick_folder().map(|p| vec![p]),
            (false, true) => dialog.pick_files(),
            (false, false) => dialog.pick_file().map(|p| vec![p]),
        };
        picked.unwrap_or_default()
    }

    fn save_file(&self, config: &SaveFileDialog) -> Option<PathBuf> {
        let mut dialog = Self::file_dialog(&config.title, &config.default_path, &config.filters);
        if !config.default_name.is_empty() {
            dialog = dialog.set_file_name(&config.default_name);
        }
        dialog.save_file()
    }

    fn message_box(&self, config: &MessageBox) -> MessageBoxResult {
        let buttons = if config.show_cancel {
            rfd::MessageButtons::OkCancel
        } else {
            rfd::MessageButtons::Ok
        };
        let answer = rfd::MessageDialog::new()
            .set_title(&config.title)
            .set_description(&config.message)
            .set_buttons(buttons)
            .show();
        match answer {
            rfd::MessageDialogResult::Ok => MessageBoxResult::Ok,
            rfd::MessageDialogResult::Yes => MessageBoxResult::Yes,
            rfd::MessageDialogResult::No => MessageBoxResult::No,
            // Closing the box without choosing counts as cancelling it; a box
            // with only OK has nothing else to report.
            rfd::MessageDialogResult::Cancel | rfd::MessageDialogResult::Custom(_) => {
                if config.show_cancel {
                    MessageBoxResult::Cancel
                } else {
                    MessageBoxResult::Ok
                }
            }
        }
    }
}

/// A stub dialog backend that always returns "cancelled" (for headless mode).
pub struct NullDialogBackend;

impl DialogBackend for NullDialogBackend {
    fn open_file(&self, _config: &OpenFileDialog) -> Vec<PathBuf> {
        Vec::new()
    }

    fn save_file(&self, _config: &SaveFileDialog) -> Option<PathBuf> {
        None
    }

    fn message_box(&self, _config: &MessageBox) -> MessageBoxResult {
        MessageBoxResult::Ok
    }
}

impl Discoverable for NullDialogBackend {
    fn schema(&self) -> WidgetSchema {
        let mut schema = WidgetSchema::new(
            "DialogBackend",
            "Native file and message dialog system for open/save/alert workflows",
            SemanticRole::Configuration,
        );
        schema.usage_hint = Some("backend.open_file(&OpenFileDialog::new(\"Open\"))".into());
        schema.tags = vec![
            "dialog".into(),
            "file".into(),
            "open".into(),
            "save".into(),
            "message".into(),
        ];
        schema
    }

    fn capabilities(&self) -> Vec<AgentCapability> {
        vec![AgentCapability::Clickable]
    }

    fn actions(&self) -> Vec<AgentAction> {
        vec![
            AgentAction::with_params(
                "open_file",
                "Show an open-file dialog",
                vec![
                    ActionParam::optional(
                        "title",
                        "Dialog title",
                        ActionParamType::String,
                        serde_json::json!("Open"),
                    ),
                    ActionParam::optional(
                        "multiple",
                        "Allow multiple selection",
                        ActionParamType::Boolean,
                        serde_json::json!(false),
                    ),
                    ActionParam::optional(
                        "directory",
                        "Allow directory selection",
                        ActionParamType::Boolean,
                        serde_json::json!(false),
                    ),
                ],
                true,
            ),
            AgentAction::with_params(
                "save_file",
                "Show a save-file dialog",
                vec![
                    ActionParam::optional(
                        "title",
                        "Dialog title",
                        ActionParamType::String,
                        serde_json::json!("Save"),
                    ),
                    ActionParam::optional(
                        "default_name",
                        "Default file name",
                        ActionParamType::String,
                        serde_json::json!(""),
                    ),
                ],
                true,
            ),
            AgentAction::with_params(
                "message_box",
                "Show a message box alert",
                vec![
                    ActionParam::required("title", "Message box title", ActionParamType::String),
                    ActionParam::required("message", "Message body", ActionParamType::String),
                    ActionParam::optional(
                        "show_cancel",
                        "Show cancel button",
                        ActionParamType::Boolean,
                        serde_json::json!(false),
                    ),
                ],
                true,
            ),
        ]
    }

    fn semantic_role(&self) -> SemanticRole {
        SemanticRole::Configuration
    }

    fn agent_state(&self) -> serde_json::Value {
        serde_json::json!({
            "backend": "null",
            "note": "Headless mode — dialogs return empty/cancelled results",
        })
    }

    fn execute_action(
        &mut self,
        action: &str,
        params: &serde_json::Value,
    ) -> Result<serde_json::Value, String> {
        match action {
            "open_file" => {
                let title = params["title"].as_str().unwrap_or("Open");
                let multiple = params["multiple"].as_bool().unwrap_or(false);
                let directory = params["directory"].as_bool().unwrap_or(false);
                let config = OpenFileDialog::new(title)
                    .with_multiple(multiple)
                    .with_directory(directory);
                let result = self.open_file(&config);
                let paths: Vec<String> = result.iter().map(|p| p.display().to_string()).collect();
                Ok(serde_json::json!({ "paths": paths }))
            }
            "save_file" => {
                let title = params["title"].as_str().unwrap_or("Save");
                let name = params["default_name"].as_str().unwrap_or("");
                let config = SaveFileDialog::new(title).with_name(name);
                let result = self.save_file(&config);
                Ok(serde_json::json!({ "path": result.map(|p| p.display().to_string()) }))
            }
            "message_box" => {
                let title = params["title"].as_str().ok_or("missing title")?;
                let message = params["message"].as_str().ok_or("missing message")?;
                let mut config = MessageBox::new(title, message);
                if params["show_cancel"].as_bool().unwrap_or(false) {
                    config = config.with_cancel();
                }
                let result = self.message_box(&config);
                Ok(serde_json::json!({ "result": format!("{:?}", result) }))
            }
            _ => Err(format!("Unknown action: {action}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn null_dialog_returns_empty() {
        let backend = NullDialogBackend;
        let dialog = OpenFileDialog::new("Open").with_multiple(true);
        assert!(backend.open_file(&dialog).is_empty());

        let save = SaveFileDialog::new("Save").with_name("output.txt");
        assert!(backend.save_file(&save).is_none());

        let msg = MessageBox::new("Alert", "Hello").with_cancel();
        assert_eq!(backend.message_box(&msg), MessageBoxResult::Ok);
    }
}
