//! A file the application writes, copied into a document it cannot name by
//! path: how a save on Android reaches the document the picker chose. Linux
//! too, where the copying is tested.

use std::ffi::CString;
use std::fs::File;
use std::io::{Seek, SeekFrom, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

/// Create `dir/name`, empty, and copy it into `document` each time a write
/// to it is closed, on a thread of its own, until `dir` goes. The watch is in
/// place before this returns, so no write the caller makes is missed.
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub(super) fn mirror(dir: &Path, name: &str, document: File) -> std::io::Result<PathBuf> {
    std::fs::create_dir_all(dir)?;
    let path = dir.join(name);
    File::create(&path)?;

    // SAFETY: plain system calls; the descriptor is owned from here on.
    let raw = unsafe { libc::inotify_init1(libc::IN_CLOEXEC) };
    if raw < 0 {
        return Err(std::io::Error::last_os_error());
    }
    let inotify = unsafe { OwnedFd::from_raw_fd(raw) };
    let c_dir = CString::new(dir.as_os_str().as_bytes()).map_err(std::io::Error::other)?;
    // The directory, not the file: a write that goes to a temporary file
    // and is renamed over this one replaces the file being watched.
    let mask = libc::IN_CLOSE_WRITE | libc::IN_MOVED_TO | libc::IN_DELETE_SELF | libc::IN_MOVE_SELF;
    // SAFETY: a valid descriptor and a NUL-terminated path.
    if unsafe { libc::inotify_add_watch(inotify.as_raw_fd(), c_dir.as_ptr(), mask) } < 0 {
        return Err(std::io::Error::last_os_error());
    }

    let staged = path.clone();
    let wanted = name.as_bytes().to_vec();
    std::thread::Builder::new()
        .name("dewey-save".into())
        .spawn(move || {
            let mut document = document;
            let mut buf = [0u8; 4096];
            let header = std::mem::size_of::<libc::inotify_event>();
            loop {
                // SAFETY: reading into a buffer of the length given.
                let n =
                    unsafe { libc::read(inotify.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len()) };
                if n < 0
                    && std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted
                {
                    continue;
                }
                if n <= 0 {
                    break;
                }
                let n = n as usize;
                let (mut changed, mut gone) = (false, false);
                let mut at = 0;
                while at + header <= n {
                    // SAFETY: the kernel wrote a whole event here.
                    let event: libc::inotify_event =
                        unsafe { std::ptr::read_unaligned(buf.as_ptr().add(at).cast()) };
                    let named = &buf[at + header..(at + header + event.len as usize).min(n)];
                    let named = named.split(|&b| b == 0).next().unwrap_or_default();
                    if event.mask & (libc::IN_CLOSE_WRITE | libc::IN_MOVED_TO) != 0
                        && named == wanted.as_slice()
                    {
                        changed = true;
                    }
                    if event.mask & (libc::IN_DELETE_SELF | libc::IN_MOVE_SELF | libc::IN_IGNORED)
                        != 0
                    {
                        gone = true;
                    }
                    at += header + event.len as usize;
                }
                if changed {
                    if let Err(e) = copy_into(&staged, &mut document) {
                        log::warn!("could not write the saved document: {e}");
                    }
                }
                if gone {
                    break;
                }
            }
        })?;
    Ok(path)
}

/// Replace what `document` holds with the file at `from`.
fn copy_into(from: &Path, document: &mut File) -> std::io::Result<()> {
    let bytes = std::fs::read(from)?;
    document.set_len(0)?;
    document.seek(SeekFrom::Start(0))?;
    document.write_all(&bytes)?;
    document.flush()
}

/// A name a provider gave, made safe to use as one file name: no directory
/// parts, nothing empty.
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub(super) fn file_name(name: Option<&str>) -> String {
    let name = name
        .unwrap_or_default()
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or_default()
        .trim();
    if name.is_empty() || name == "." || name == ".." {
        "document".to_string()
    } else {
        name.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    fn scratch(what: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!("dewey-staging-{what}-{nanos}"))
    }

    /// What `path` holds once it holds `want`, or after five seconds.
    fn eventually(path: &Path, want: &str) -> String {
        let until = Instant::now() + Duration::from_secs(5);
        loop {
            let got = std::fs::read_to_string(path).unwrap_or_default();
            if got == want || Instant::now() > until {
                return got;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn a_name_from_a_provider_is_one_file_name() {
        assert_eq!(file_name(Some("notes.txt")), "notes.txt");
        assert_eq!(file_name(Some("../../etc/passwd")), "passwd");
        assert_eq!(file_name(Some(r"a\b.txt")), "b.txt");
        assert_eq!(file_name(Some("..")), "document");
        assert_eq!(file_name(Some("  ")), "document");
        assert_eq!(file_name(None), "document");
    }

    #[test]
    fn each_write_to_the_staged_file_reaches_the_document() {
        let root = scratch("writes");
        std::fs::create_dir_all(&root).unwrap();
        let document_path = root.join("document");
        let document = File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(true)
            .open(&document_path)
            .unwrap();
        let staged = mirror(&root.join("staging"), "note.txt", document).unwrap();
        assert_eq!(staged.file_name().unwrap(), "note.txt");
        assert_eq!(std::fs::read(&staged).unwrap(), b"");

        std::fs::write(&staged, "a longer first draft").unwrap();
        assert_eq!(
            eventually(&document_path, "a longer first draft"),
            "a longer first draft"
        );

        // Shorter: none of the first draft is left at the end.
        std::fs::write(&staged, "final").unwrap();
        assert_eq!(eventually(&document_path, "final"), "final");

        // Written beside it and renamed over it, as careful savers do.
        let beside = staged.with_extension("tmp");
        std::fs::write(&beside, "renamed").unwrap();
        std::fs::rename(&beside, &staged).unwrap();
        assert_eq!(eventually(&document_path, "renamed"), "renamed");

        // A file beside it that is not it changes nothing.
        std::fs::write(staged.with_file_name("other.txt"), "other").unwrap();
        std::thread::sleep(Duration::from_millis(200));
        assert_eq!(std::fs::read_to_string(&document_path).unwrap(), "renamed");

        std::fs::remove_dir_all(&root).unwrap();
    }
}
