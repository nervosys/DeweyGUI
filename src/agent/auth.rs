//! A shared secret an agent presents before a network transport serves it.
//!
//! `Program::with_agent_tcp` and `WsTransport` used to serve whoever
//! connected. On a desktop, loopback is reachable by every local process; on
//! Android, by every other application on the device. Any of them could read
//! the screen and press buttons in an application that had an agent port
//! open. IronChat, which needed better, put a proxy in front of Dewey's port,
//! and Dewey's own port behind it was still open to a local scan.
//!
//! With an [`AgentAuth`] set, the first line on a connection must be
//!
//! ```text
//! {"auth":"<token>"}
//! ```
//!
//! sent within [`AUTH_TIMEOUT`]. The transport answers `{"auth":"ok"}` and
//! serves the protocol unchanged from then on; anything else — a wrong token,
//! a request instead of the handshake, a line too long, silence — is answered
//! `{"auth":"denied"}` (or nothing, on silence) and the connection is closed
//! before any request reaches the application. One attempt per connection.
//! The handshake is the one IronChat's proxy already speaks, so its agents
//! work unchanged against Dewey's own port.
//!
//! stdio needs none of this: only the process that started the application
//! can write to its stdin.

use std::time::Duration;

/// How long a new connection has to authenticate before it is closed.
pub const AUTH_TIMEOUT: Duration = Duration::from_secs(5);

/// The handshake's answer to a token that matched.
pub const AUTH_OK: &str = r#"{"auth":"ok"}"#;

/// The handshake's answer to anything else, sent before closing.
pub const AUTH_DENIED: &str = r#"{"auth":"denied"}"#;

/// The token a network transport requires before serving an agent.
///
/// Make one with [`generate`](Self::generate) for each launch and hand it to
/// the agent out of band — printed to the terminal that started the
/// application, or written to a file only its user can read. It never appears
/// in the UI tree, a screenshot or a log, and its `Debug` output is redacted.
///
/// ```
/// use dewey::agent::AgentAuth;
///
/// let auth = AgentAuth::generate().expect("the OS has a random source");
/// assert_eq!(auth.secret().len(), 64); // 256 bits, as hex
/// let handshake = format!(r#"{{"auth":"{}"}}"#, auth.secret());
/// assert!(auth.admits(&handshake));
/// assert!(!auth.admits(r#"{"auth":"guess"}"#));
/// assert_eq!(format!("{auth:?}"), "AgentAuth(<redacted>)");
/// ```
#[derive(Clone)]
pub struct AgentAuth {
    token: std::sync::Arc<str>,
}

impl AgentAuth {
    /// A fresh 256-bit token from the operating system's random source,
    /// written as 64 lowercase hex digits.
    pub fn generate() -> std::io::Result<Self> {
        let mut bytes = [0u8; 32];
        // Through `Display`: `getrandom::Error` is a `std` error only with
        // getrandom's `std` feature, which a build without eframe lacks.
        getrandom::fill(&mut bytes)
            .map_err(|e| std::io::Error::other(format!("no random source: {e}")))?;
        let token: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
        Ok(Self {
            token: token.into(),
        })
    }

    /// A token the application chose itself — one it already shares with
    /// its agent, say.
    ///
    /// # Panics
    ///
    /// If `token` is empty, since an empty token would admit an agent that
    /// sends `{"auth":""}`, which is no protection at all.
    pub fn token(token: impl Into<String>) -> Self {
        let token = token.into();
        assert!(!token.is_empty(), "an empty agent token admits anyone");
        Self {
            token: token.into(),
        }
    }

    /// The token, to hand to the agent.
    pub fn secret(&self) -> &str {
        &self.token
    }

    /// Whether `line` is a handshake carrying this token: a JSON object whose
    /// only member is `"auth"`, a string equal to the token.
    ///
    /// The comparison takes the same time wherever the first difference is,
    /// so timing the answers does not reveal the token a byte at a time. The
    /// token's length is not secret: [`generate`](Self::generate) always
    /// makes 64 characters.
    pub fn admits(&self, line: &str) -> bool {
        let Ok(serde_json::Value::Object(object)) = serde_json::from_str(line.trim()) else {
            return false;
        };
        if object.len() != 1 {
            return false;
        }
        match object.get("auth") {
            Some(serde_json::Value::String(presented)) => {
                constant_time_eq(presented.as_bytes(), self.token.as_bytes())
            }
            _ => false,
        }
    }
}

impl std::fmt::Debug for AgentAuth {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("AgentAuth(<redacted>)")
    }
}

/// Equal, in time that depends on the lengths only.
fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let difference = a
        .iter()
        .zip(b)
        .fold(0u8, |acc, (x, y)| acc | std::hint::black_box(x ^ y));
    difference == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_generated_tokens_differ() {
        let a = AgentAuth::generate().unwrap();
        let b = AgentAuth::generate().unwrap();
        assert_ne!(a.secret(), b.secret());
        assert!(a.secret().bytes().all(|c| c.is_ascii_hexdigit()));
    }

    #[test]
    fn only_the_exact_handshake_is_admitted() {
        let auth = AgentAuth::token("s3cret");
        assert!(auth.admits(r#"{"auth":"s3cret"}"#));
        assert!(auth.admits("  {\"auth\": \"s3cret\"}\r"));
        for refused in [
            r#"{"auth":"s3cre"}"#,
            r#"{"auth":"s3cret!"}"#,
            r#"{"auth":"S3CRET"}"#,
            r#"{"auth":"s3cret","id":1}"#,
            r#"{"auth":["s3cret"]}"#,
            r#"{"id":1,"request":{"type":"ping"}}"#,
            r#""s3cret""#,
            "s3cret",
            "",
        ] {
            assert!(!auth.admits(refused), "admitted {refused:?}");
        }
    }

    #[test]
    #[should_panic(expected = "admits anyone")]
    fn an_empty_token_is_refused() {
        let _ = AgentAuth::token("");
    }
}
