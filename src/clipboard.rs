//! The clipboard, as `Command::copy_text` and `Command::read_clipboard` reach
//! it.
//!
//! Text only. A host picks the backend for its platform: the system clipboard
//! on the desktop, Android's `ClipboardManager` on a phone, and an in-memory
//! one in the headless driver, so an agent's or a test's copy never touches
//! the clipboard of the machine running it. [`Program::with_clipboard`]
//! replaces the host's choice.
//!
//! [`Program::with_clipboard`]: crate::runtime::Program::with_clipboard

use std::sync::{Arc, Mutex};

/// Somewhere text can be copied to and pasted from.
///
/// Reads run on a task thread, since reading the X11 selection waits on
/// whichever application owns it; writes run on the UI thread, so a copy
/// followed by a paste in the same update sees the copy.
pub trait ClipboardBackend: Send + Sync {
    /// The clipboard's text, or `None` if it holds none or cannot be read.
    fn read_text(&self) -> Option<String>;

    /// Replace the clipboard's contents with `text`. Returns whether it did.
    fn write_text(&self, text: &str) -> bool;
}

impl<T: ClipboardBackend + ?Sized> ClipboardBackend for Arc<T> {
    fn read_text(&self) -> Option<String> {
        (**self).read_text()
    }

    fn write_text(&self, text: &str) -> bool {
        (**self).write_text(text)
    }
}

/// A clipboard that lives in the process: what the headless driver uses, and
/// what a test hands to [`Program::with_clipboard`] to see what was copied.
///
/// ```
/// use dewey::clipboard::{ClipboardBackend, MemoryClipboard};
///
/// let clipboard = MemoryClipboard::new();
/// assert_eq!(clipboard.read_text(), None);
/// clipboard.write_text("copied");
/// assert_eq!(clipboard.read_text().as_deref(), Some("copied"));
/// ```
///
/// [`Program::with_clipboard`]: crate::runtime::Program::with_clipboard
#[derive(Debug, Default)]
pub struct MemoryClipboard {
    text: Mutex<Option<String>>,
}

impl MemoryClipboard {
    /// An empty clipboard.
    pub fn new() -> Self {
        Self::default()
    }
}

impl ClipboardBackend for MemoryClipboard {
    fn read_text(&self) -> Option<String> {
        self.text.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    fn write_text(&self, text: &str) -> bool {
        *self.text.lock().unwrap_or_else(|e| e.into_inner()) = Some(text.to_owned());
        true
    }
}

/// No clipboard: reads find nothing and writes fail. What a platform without
/// a backend yet gets — iOS, for now — so the application hears "nothing
/// there" rather than nothing at all.
#[derive(Debug, Default, Clone, Copy)]
pub struct NoClipboard;

impl ClipboardBackend for NoClipboard {
    fn read_text(&self) -> Option<String> {
        None
    }

    fn write_text(&self, _text: &str) -> bool {
        false
    }
}

/// The desktop's own clipboard, over `arboard`: Windows, macOS, and X11 (or
/// XWayland) on Linux.
///
/// One handle for the life of the application. On X11 the copying
/// application serves its clipboard to whoever pastes, so dropping the handle
/// after each copy would lose the text the moment the copy returned. Opened
/// on first use rather than at start, since a machine with no display has
/// none to open, and kept closed until a later attempt succeeds.
#[cfg(all(
    any(feature = "egui-backend", feature = "agpu-backend"),
    not(any(target_os = "android", target_os = "ios", target_arch = "wasm32"))
))]
#[derive(Default)]
pub struct SystemClipboard {
    handle: Mutex<Option<arboard::Clipboard>>,
}

#[cfg(all(
    any(feature = "egui-backend", feature = "agpu-backend"),
    not(any(target_os = "android", target_os = "ios", target_arch = "wasm32"))
))]
impl SystemClipboard {
    /// The system clipboard, opened when first used.
    pub fn new() -> Self {
        Self::default()
    }

    fn with<R>(&self, f: impl FnOnce(&mut arboard::Clipboard) -> Option<R>) -> Option<R> {
        let mut handle = self.handle.lock().unwrap_or_else(|e| e.into_inner());
        if handle.is_none() {
            match arboard::Clipboard::new() {
                Ok(opened) => *handle = Some(opened),
                Err(e) => {
                    log::warn!("could not open the system clipboard: {e}");
                    return None;
                }
            }
        }
        handle.as_mut().and_then(f)
    }
}

#[cfg(all(
    any(feature = "egui-backend", feature = "agpu-backend"),
    not(any(target_os = "android", target_os = "ios", target_arch = "wasm32"))
))]
impl ClipboardBackend for SystemClipboard {
    fn read_text(&self) -> Option<String> {
        self.with(|c| c.get_text().ok())
    }

    fn write_text(&self, text: &str) -> bool {
        self.with(|c| match c.set_text(text) {
            Ok(()) => Some(()),
            Err(e) => {
                log::warn!("could not write the system clipboard: {e}");
                None
            }
        })
        .is_some()
    }
}

#[cfg(all(
    any(feature = "egui-backend", feature = "agpu-backend"),
    not(any(target_os = "android", target_os = "ios", target_arch = "wasm32"))
))]
impl std::fmt::Debug for SystemClipboard {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SystemClipboard")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memory_round_trips_and_an_arc_shares_it() {
        let shared = Arc::new(MemoryClipboard::new());
        let held: Arc<dyn ClipboardBackend> = Arc::new(Arc::clone(&shared));
        assert!(held.write_text("one"));
        assert_eq!(shared.read_text().as_deref(), Some("one"));
    }

    #[test]
    fn no_clipboard_says_so() {
        assert!(!NoClipboard.write_text("x"));
        assert_eq!(NoClipboard.read_text(), None);
    }
}
