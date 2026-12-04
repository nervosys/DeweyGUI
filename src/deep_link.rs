//! Deep links: a URL with the application's own scheme, such as
//! `notes://note/3`, that opens the application and reaches `update`.
//!
//! The application names its schemes and what a link means once, on
//! `Program`, `AgpuProgram` or `HeadlessDriver`:
//!
//! ```
//! use dewey::agent::driver::HeadlessDriver;
//! use dewey::prelude::*;
//!
//! #[derive(Default)]
//! struct Notes { open: Option<String> }
//! #[derive(Debug)]
//! enum Msg { Link(String) }
//! impl Model for Notes {
//!     type Msg = Msg;
//!     fn update(&mut self, Msg::Link(url): Msg) -> Command<Msg> {
//!         // Input from outside: check it before acting on it.
//!         self.open = url.strip_prefix("notes://note/").map(String::from);
//!         Command::None
//!     }
//!     fn view(&self, _: &mut Frame<'_>) {}
//! }
//!
//! // Program::new(Notes::default()).on_deep_link(["notes"], Msg::Link).run()
//! let mut app = HeadlessDriver::new(Notes::default(), 200.0, 100.0)
//!     .on_deep_link(["notes"], Msg::Link);
//! assert!(app.open_deep_link("notes://note/3"));
//! assert_eq!(app.model().open.as_deref(), Some("3"));
//! assert!(!app.open_deep_link("https://example.com")); // not a listed scheme
//! ```
//!
//! and each host hands over the links the platform gives it:
//!
//! | | How the link arrives | Scheme registered by |
//! |---|---|---|
//! | Android | The intent that starts the activity, or a later one to `DeweyActivity` | `scripts/mobile.py`, from `deep_links = [...]` in the package metadata |
//! | Windows, Linux | The first command-line argument with a listed scheme, when the application starts | The installer, or by hand (registry or `.desktop` file; see `docs/mobile.md`) |
//! | macOS, iOS | **Not delivered**: they send links as Apple events, which winit 0.30 does not pass on | — |
//! | Headless driver | [`HeadlessDriver::open_deep_link`] | — |
//!
//! A link is anything that can open the application, including a page in a
//! browser: treat it as input from outside, and check it before acting on it.
//!
//! [`HeadlessDriver::open_deep_link`]: crate::agent::driver::HeadlessDriver::open_deep_link

use std::ffi::OsString;

/// The scheme of `url`, in lower case: what comes before its first `:`, if
/// that is a scheme as RFC 3986 spells one (a letter, then letters, digits,
/// `+`, `-` or `.`).
///
/// ```
/// use dewey::deep_link::scheme;
///
/// assert_eq!(scheme("Notes://note/3").as_deref(), Some("notes"));
/// assert_eq!(scheme("no scheme here"), None);
/// ```
pub fn scheme(url: &str) -> Option<String> {
    let (scheme, _) = url.split_once(':')?;
    let mut chars = scheme.chars();
    let first = chars.next()?;
    let valid = first.is_ascii_alphabetic()
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'));
    valid.then(|| scheme.to_ascii_lowercase())
}

/// Whether `url` has one of `schemes`, compared without regard to case.
///
/// ```
/// use dewey::deep_link::has_scheme;
///
/// assert!(has_scheme("notes://note/3", &["notes"]));
/// assert!(!has_scheme("https://example.com", &["notes"]));
/// ```
pub fn has_scheme<S: AsRef<str>>(url: &str, schemes: &[S]) -> bool {
    scheme(url).is_some_and(|s| schemes.iter().any(|w| w.as_ref().eq_ignore_ascii_case(&s)))
}

/// The first of `args` that is a link with one of `schemes`: how Windows and
/// Linux hand a link to the application they start to open it.
///
/// A single-letter scheme never matches, so a Windows path such as
/// `C:\notes.txt` is not taken for a link.
///
/// ```
/// use dewey::deep_link::from_args;
///
/// let args = ["--verbose", r"C:\notes.txt", "notes://note/3"].map(Into::into);
/// assert_eq!(from_args(args, &["notes"]).as_deref(), Some("notes://note/3"));
/// ```
pub fn from_args<S: AsRef<str>>(
    args: impl IntoIterator<Item = OsString>,
    schemes: &[S],
) -> Option<String> {
    args.into_iter()
        .filter_map(|arg| arg.into_string().ok())
        .find(|arg| scheme(arg).is_some_and(|s| s.len() > 1) && has_scheme(arg, schemes))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_scheme_is_what_rfc_3986_allows_before_the_colon() {
        assert_eq!(scheme("x-notes+v1.2:path").as_deref(), Some("x-notes+v1.2"));
        assert_eq!(scheme("1notes://x"), None);
        assert_eq!(scheme("no tes://x"), None);
        assert_eq!(scheme(":nothing"), None);
        assert_eq!(scheme("nothing"), None);
    }

    #[test]
    fn a_drive_letter_is_not_a_link() {
        let args = [r"c:\notes".into()];
        assert_eq!(from_args(args, &["c"]), None);
    }

    #[test]
    fn only_listed_schemes_are_links() {
        let args = ["https://example.com".into(), "notes:3".into()];
        assert_eq!(from_args(args, &["NOTES"]).as_deref(), Some("notes:3"));
        assert_eq!(from_args(Vec::<OsString>::new(), &["notes"]), None);
    }
}
