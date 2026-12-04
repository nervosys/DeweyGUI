//! RPC transport: JSON Lines over stdin/stdout.
//!
//! Implements the stdio-based JSON Lines protocol used by AI coding agents
//! to embed and control Dewey applications.

use std::io::{self, BufRead, Write};
use std::time::Instant;

use super::driver::HeadlessDriver;
use super::protocol::{AgentResponse, RequestEnvelope};
use crate::runtime::Model;

/// Maximum allowed size for a single JSON request line (1 MB).
const MAX_LINE_BYTES: usize = 1_048_576;

/// Maximum requests per second before throttling.
const MAX_REQUESTS_PER_SEC: u32 = 1000;

/// How long a windowed application has to answer before it is called stopped.
///
/// A frame at 60 Hz is 17 ms, so this is three orders of magnitude of slack;
/// it exists so that a wedged frame loop is reported rather than hanging the
/// transport for the life of the process.
const ANSWER_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

/// The virtual window a transport lays out against unless told otherwise.
const DEFAULT_WIDTH: f32 = 1280.0;
const DEFAULT_HEIGHT: f32 = 720.0;

/// Runs a Dewey application over stdin/stdout JSON Lines protocol.
///
/// A thin frame around [`HeadlessDriver`]: this type owns the line reading,
/// the rate limit and the size cap, and the driver owns what a request means.
/// It used to own both, and the copy fell behind — an `execute_action` arriving
/// here was turned into a `Command::AgentAction` that the command loop logged
/// and discarded, so an agent over stdio could read the interface and change
/// nothing.
pub struct RpcTransport<M: Model + 'static> {
    driver: HeadlessDriver<M>,
}

impl<M: Model + 'static> RpcTransport<M> {
    /// Create a new RPC transport with the given model.
    pub fn new(model: M) -> Self {
        Self {
            driver: HeadlessDriver::new(model, DEFAULT_WIDTH, DEFAULT_HEIGHT),
        }
    }

    /// Create a transport whose virtual window is a given size.
    ///
    /// Bounds in the UI tree are laid out against this, so an agent that cares
    /// where things are should set it to the window the application expects.
    #[must_use]
    pub fn with_window(model: M, width: f32, height: f32) -> Self {
        Self {
            driver: HeadlessDriver::new(model, width, height),
        }
    }

    /// Run the RPC loop, reading from stdin and writing to stdout.
    pub fn run(mut self) -> io::Result<M> {
        self.driver.init();
        serve_stdio(&mut self.driver)?;
        Ok(self.driver.into_model())
    }
}

/// Whatever can answer an agent request.
///
/// The reading, the line cap and the rate limit are the same whether the
/// application is headless or has a window open; only the answering differs.
/// Splitting them here is what lets a windowed application be driven by the
/// same protocol, rather than a second loop being written for it — the last
/// two copies of this loop both answered `execute_action` with a `log::debug!`.
pub trait RequestSink {
    /// Answer one envelope, already parsed, as a line of JSON.
    fn answer(&mut self, envelope: &RequestEnvelope) -> String;

    /// Any events a subscribed agent is owed, as lines of JSON.
    fn drain_events(&mut self) -> Vec<String>;

    /// Whether the application is still running.
    fn is_running(&self) -> bool;
}

impl<M: Model + 'static> RequestSink for HeadlessDriver<M> {
    fn answer(&mut self, envelope: &RequestEnvelope) -> String {
        self.process_envelope_json(envelope)
    }

    fn drain_events(&mut self) -> Vec<String> {
        self.drain_events_json()
    }

    fn is_running(&self) -> bool {
        HeadlessDriver::is_running(self)
    }
}

/// One transport's worth of protocol handling, without the transport.
///
/// The stdio loop and the WebSocket loop each carried their own copy of the
/// rate limit, the oversize guard, the JSON parse, the dispatch and the event
/// drain. Two copies of a rate limiter drift — this crate has spent a lot of
/// its history on three copies of a click — so there is one, and each
/// transport supplies only the reading and writing it owns.
pub struct Protocol {
    window_start: Instant,
    request_count: u32,
}

impl Default for Protocol {
    fn default() -> Self {
        Self::new()
    }
}

impl Protocol {
    /// A session with a fresh rate-limit window.
    #[must_use]
    pub fn new() -> Self {
        Self {
            window_start: Instant::now(),
            request_count: 0,
        }
    }

    /// Answer one incoming message, giving the lines to write back.
    ///
    /// `oversized` is for a reader that stopped buffering at the cap and can
    /// say so without holding the whole line. An empty result means the
    /// message was nothing to answer — a blank line.
    pub fn handle(
        &mut self,
        sink: &mut impl RequestSink,
        text: &str,
        oversized: bool,
    ) -> Vec<String> {
        let trimmed = text.trim();
        if !oversized && trimmed.is_empty() {
            return Vec::new();
        }

        // The window is a second wide and resets when it expires, so a client
        // that pauses is not still paying for a burst it made a minute ago.
        if self.window_start.elapsed().as_secs() >= 1 {
            self.window_start = Instant::now();
            self.request_count = 0;
        }
        self.request_count += 1;
        if self.request_count > MAX_REQUESTS_PER_SEC {
            return vec![err(format!(
                "Rate limit exceeded ({MAX_REQUESTS_PER_SEC} req/s)"
            ))];
        }

        if oversized || trimmed.len() > MAX_LINE_BYTES {
            return vec![err(format!(
                "Request too large (max {MAX_LINE_BYTES} bytes)"
            ))];
        }

        let envelope: RequestEnvelope = match serde_json::from_str(trimmed) {
            Ok(e) => e,
            Err(e) => return vec![err(format!("Invalid JSON: {e}"))],
        };

        // The reply first, then anything a subscribed agent is owed by it. The
        // protocol accepted `subscribe` for a long time and nothing ever sent
        // anything back.
        let mut out = vec![sink.answer(&envelope)];
        out.extend(sink.drain_events());
        out
    }
}

/// An error reply, as a line.
fn err(message: String) -> String {
    serde_json::to_string(&AgentResponse::err(message)).unwrap_or_default()
}

/// Read JSON Lines requests from stdin and write the answers to stdout.
///
/// Returns when stdin closes or the application stops.
pub fn serve_stdio(sink: &mut impl RequestSink) -> io::Result<()> {
    let stdin = io::stdin();
    let stdout = io::stdout();
    serve(sink, stdin.lock(), stdout.lock())
}

/// The protocol loop, over any reader and writer.
///
/// Split out from [`serve_stdio`] because that function held stdin and stdout
/// directly, so nothing could drive it. Every request an agent makes over the
/// stdio transport passes through here, and none of it — the rate limit, the
/// oversize guard, the reply to malformed JSON, the events a subscriber is
/// sent, the shutdown on `quit` — could be checked by a test. The one part of
/// this crate an agent cannot avoid was the one part with no tests at all.
pub fn serve(
    sink: &mut impl RequestSink,
    mut reader: impl BufRead,
    mut stdout: impl Write,
) -> io::Result<()> {
    let mut protocol = Protocol::new();

    while let Some((raw, oversized)) = super::read_capped_line(&mut reader, MAX_LINE_BYTES)? {
        let line = String::from_utf8_lossy(&raw);
        for out in protocol.handle(sink, &line, oversized) {
            writeln!(stdout, "{out}")?;
        }
        stdout.flush()?;

        if !sink.is_running() {
            break;
        }
    }

    Ok(())
}

/// Accept agents over TCP at `addr` and hand their requests to a frame loop.
///
/// Each connection runs [`serve`] — the same loop as stdin and stdout, with
/// the same rate limit, oversize guard and shutdown on `quit` — through its
/// own [`ChannelSink`] onto the shared `jobs` channel, so the frame loop that
/// answers stdio answers these too and there is no second protocol to fall
/// behind. `wake` is called after each request so an idle window answers.
///
/// Returns the address actually bound, which differs from `addr` when it
/// asked for port 0. Listening happens on a thread of its own and lasts as
/// long as the process; a connection ends when its agent hangs up or the
/// application stops.
///
/// It is for hosts with no stdin to write to — a phone, where `adb forward`
/// carries a port from the development machine to the device. With `auth`,
/// each connection must open with the handshake [`super::auth`] describes,
/// and one that does not is closed before any request reaches the
/// application. Without it, anything that can reach the address can operate
/// the application; see
/// [`Program::with_agent_tcp`](crate::runtime::Program::with_agent_tcp).
pub fn serve_tcp(
    addr: &str,
    auth: Option<super::AgentAuth>,
    jobs: std::sync::mpsc::Sender<AgentJob>,
    wake: std::sync::Arc<dyn Fn() + Send + Sync>,
) -> io::Result<std::net::SocketAddr> {
    let listener = std::net::TcpListener::bind(addr)?;
    let bound = listener.local_addr()?;
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let stream = match stream {
                Ok(stream) => stream,
                Err(e) => {
                    log::debug!("agent connection failed: {e}");
                    continue;
                }
            };
            let jobs = jobs.clone();
            let wake = wake.clone();
            let auth = auth.clone();
            std::thread::spawn(move || {
                let mut reader = match stream.try_clone() {
                    Ok(reader) => io::BufReader::new(reader),
                    Err(e) => {
                        log::debug!("agent connection unusable: {e}");
                        return;
                    }
                };
                if let Some(auth) = &auth {
                    match authenticate(auth, &stream, &mut reader) {
                        Ok(true) => {}
                        Ok(false) => {
                            log::warn!("refused an agent connection that did not authenticate");
                            let _ = stream.shutdown(std::net::Shutdown::Both);
                            return;
                        }
                        Err(e) => {
                            log::debug!("agent connection ended during the handshake: {e}");
                            return;
                        }
                    }
                }
                let mut sink = ChannelSink::new(jobs, Box::new(move || wake()));
                if let Err(e) = serve(&mut sink, reader, stream) {
                    log::debug!("agent connection ended: {e}");
                }
            });
        }
    });
    Ok(bound)
}

/// Read the handshake from a new connection within [`super::auth::AUTH_TIMEOUT`]
/// and answer it. Returns whether the agent may go on; on `false` the denial
/// has been sent and the caller closes the connection.
///
/// The deadline is set on the reader's own handle: it is a `try_clone` of the
/// stream, and on Windows a duplicated socket does not share the original's
/// read timeout, so a deadline set on `stream` let a silent agent hold its
/// connection open for ever.
fn authenticate(
    auth: &super::AgentAuth,
    stream: &std::net::TcpStream,
    reader: &mut io::BufReader<std::net::TcpStream>,
) -> io::Result<bool> {
    let mut writer = stream;
    reader
        .get_ref()
        .set_read_timeout(Some(super::auth::AUTH_TIMEOUT))?;
    let admitted = match super::read_capped_line(reader, MAX_LINE_BYTES) {
        Ok(Some((line, false))) => auth.admits(&String::from_utf8_lossy(&line)),
        // Too long, closed, or silent past the deadline.
        Ok(_) => false,
        Err(e)
            if matches!(
                e.kind(),
                io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
            ) =>
        {
            false
        }
        Err(e) => return Err(e),
    };
    if !admitted {
        let _ = writeln!(writer, "{}", super::auth::AUTH_DENIED);
        let _ = writer.flush();
        return Ok(false);
    }
    reader.get_ref().set_read_timeout(None)?;
    writeln!(writer, "{}", super::auth::AUTH_OK)?;
    writer.flush()?;
    Ok(true)
}

/// One request waiting for the frame loop to answer it.
pub struct AgentJob {
    envelope: RequestEnvelope,
    reply: std::sync::mpsc::Sender<Vec<String>>,
}

/// A [`RequestSink`] that hands each request to another thread and waits.
///
/// This is how a windowed application is agent-driven. `Program::run` owns the
/// model on the thread that owns the window, so a transport cannot also own it;
/// the transport thread sends the parsed envelope here and blocks until the
/// frame loop answers. Latency is therefore up to one frame, which for a
/// protocol whose replies are measured in microseconds is the whole cost.
///
/// Before this existed, an application was agent-driven or windowed and never
/// both — the framework's premise held only if you picked one.
pub struct ChannelSink {
    jobs: std::sync::mpsc::Sender<AgentJob>,
    /// Wake the frame loop, so a request is answered by an idle window.
    ///
    /// Without this the transport blocks forever on an application that has
    /// nothing to redraw: a windowed backend runs `update` when something asks
    /// it to, and a request arriving on another thread is not something it
    /// knows to ask about.
    wake: Box<dyn Fn() + Send>,
    /// Subscription events that came back with the last reply.
    pending: Vec<String>,
    running: bool,
}

impl ChannelSink {
    /// Create a sink that sends to `jobs` and calls `wake` after each send.
    #[must_use]
    pub fn new(jobs: std::sync::mpsc::Sender<AgentJob>, wake: Box<dyn Fn() + Send>) -> Self {
        Self {
            jobs,
            wake,
            pending: Vec::new(),
            running: true,
        }
    }
}

impl RequestSink for ChannelSink {
    fn answer(&mut self, envelope: &RequestEnvelope) -> String {
        let (reply, answers) = std::sync::mpsc::channel();
        let job = AgentJob {
            envelope: envelope.clone(),
            reply,
        };
        if self.jobs.send(job).is_err() {
            // The window has gone. Say so rather than hanging.
            self.running = false;
            return serde_json::to_string(&AgentResponse::err("application has stopped"))
                .unwrap_or_default();
        }
        (self.wake)();
        // Bounded, because an agent that is never answered is worse than one
        // that is told the application is not responding: a wedged frame loop
        // would otherwise hang the transport for as long as the process lives.
        match answers.recv_timeout(ANSWER_TIMEOUT) {
            Ok(mut lines) if !lines.is_empty() => {
                let first = lines.remove(0);
                self.pending = lines;
                first
            }
            Ok(_) => serde_json::to_string(&AgentResponse::err("application sent no answer"))
                .unwrap_or_default(),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                serde_json::to_string(&AgentResponse::err("application did not answer within 5s"))
                    .unwrap_or_default()
            }
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                self.running = false;
                serde_json::to_string(&AgentResponse::err("application has stopped"))
                    .unwrap_or_default()
            }
        }
    }

    fn drain_events(&mut self) -> Vec<String> {
        std::mem::take(&mut self.pending)
    }

    fn is_running(&self) -> bool {
        self.running
    }
}

/// Answer one job from the frame loop, using the driver that owns the model.
///
/// The reply carries the response first and any subscription events after it,
/// which is the order [`serve_stdio`] writes them in.
pub fn answer_job<M: Model + 'static>(job: AgentJob, driver: &mut HeadlessDriver<M>) {
    let mut lines = vec![driver.process_envelope_json(&job.envelope)];
    lines.extend(driver.drain_events_json());
    let _ = job.reply.send(lines);
}
