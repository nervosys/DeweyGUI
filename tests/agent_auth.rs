//! A network transport serves only an agent that presents the token.
//!
//! `with_agent_tcp` and `WsTransport` served whoever connected: every local
//! process on a desktop, every other application on an Android device. What
//! is tested is the promise `agent::auth` makes — the right token is served
//! unchanged, and anything else is answered `{"auth":"denied"}` and closed
//! before a single request reaches the model.

use dewey::agent::AgentAuth;
use dewey::agent::driver::HeadlessDriver;
use dewey::agent::rpc::{AgentJob, answer_job, serve_tcp};
use dewey::backend::mobile::{MobileShell, egui};
use dewey::prelude::*;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

struct App;

impl Model for App {
    type Msg = ();
    fn update(&mut self, _: ()) -> Command<()> {
        Command::None
    }
    fn view(&self, frame: &mut Frame<'_>) {
        Label::new("hello")
            .agent_id("greeting")
            .render(frame.area, frame);
    }
}

const PING: &str = r#"{"id":"1","request":{"type":"ping"}}"#;

/// A listener with a frame loop behind it that counts the requests it is
/// handed, so a test can say "nothing reached the model".
fn listen(auth: Option<AgentAuth>) -> (SocketAddr, Arc<AtomicUsize>) {
    let (jobs, received) = std::sync::mpsc::channel::<AgentJob>();
    let answered = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&answered);
    std::thread::spawn(move || {
        let mut driver = HeadlessDriver::new(App, 200.0, 100.0);
        driver.init();
        while let Ok(job) = received.recv() {
            count.fetch_add(1, Ordering::SeqCst);
            answer_job(job, &mut driver);
        }
    });
    let addr = serve_tcp("127.0.0.1:0", auth, jobs, Arc::new(|| {})).expect("listen");
    (addr, answered)
}

fn connect(addr: SocketAddr) -> (TcpStream, BufReader<TcpStream>) {
    let stream = TcpStream::connect(addr).expect("connect");
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    let reader = BufReader::new(stream.try_clone().unwrap());
    (stream, reader)
}

fn line(reader: &mut BufReader<TcpStream>) -> String {
    let mut line = String::new();
    reader.read_line(&mut line).expect("a line");
    line.trim().to_string()
}

/// The server has hung up: the next read finds the end of the stream (or a
/// reset, on Windows, where an unread request makes the close abortive).
fn closed(reader: &mut BufReader<TcpStream>) -> bool {
    let mut rest = Vec::new();
    match reader.read_to_end(&mut rest) {
        Ok(_) => rest.is_empty(),
        Err(e) => e.kind() == std::io::ErrorKind::ConnectionReset,
    }
}

fn handshake(token: &str) -> String {
    serde_json::json!({ "auth": token }).to_string()
}

#[test]
fn the_right_token_is_served_and_the_protocol_is_unchanged() {
    let auth = AgentAuth::generate().unwrap();
    let (addr, answered) = listen(Some(auth.clone()));
    let (mut stream, mut reader) = connect(addr);
    writeln!(stream, "{}", handshake(auth.secret())).unwrap();
    assert_eq!(line(&mut reader), r#"{"auth":"ok"}"#);
    writeln!(stream, "{PING}").unwrap();
    let reply: serde_json::Value = serde_json::from_str(&line(&mut reader)).unwrap();
    assert_eq!(reply["success"], true, "{reply}");
    assert_eq!(answered.load(Ordering::SeqCst), 1);
}

#[test]
fn a_wrong_token_is_denied_and_reaches_nothing() {
    let (addr, answered) = listen(Some(AgentAuth::generate().unwrap()));
    let (mut stream, mut reader) = connect(addr);
    // The handshake and a request behind it, in one write, as an agent that
    // does not wait for the answer would send them.
    write!(stream, "{}\n{PING}\n", handshake("guess")).unwrap();
    assert_eq!(line(&mut reader), r#"{"auth":"denied"}"#);
    assert!(closed(&mut reader), "the connection stayed open");
    assert_eq!(
        answered.load(Ordering::SeqCst),
        0,
        "a request reached the model"
    );
}

#[test]
fn a_request_instead_of_the_handshake_is_denied() {
    let (addr, answered) = listen(Some(AgentAuth::token("s3cret")));
    let (mut stream, mut reader) = connect(addr);
    writeln!(stream, "{PING}").unwrap();
    assert_eq!(line(&mut reader), r#"{"auth":"denied"}"#);
    assert!(closed(&mut reader));
    assert_eq!(answered.load(Ordering::SeqCst), 0);
}

#[test]
fn an_agent_that_says_nothing_is_dropped_after_the_timeout() {
    let (addr, answered) = listen(Some(AgentAuth::token("s3cret")));
    let (_stream, mut reader) = connect(addr);
    let started = Instant::now();
    assert_eq!(line(&mut reader), r#"{"auth":"denied"}"#);
    let waited = started.elapsed();
    assert!(
        waited >= dewey::agent::auth::AUTH_TIMEOUT - Duration::from_millis(200),
        "closed after {waited:?}, before the timeout"
    );
    assert!(closed(&mut reader));
    assert_eq!(answered.load(Ordering::SeqCst), 0);
}

#[test]
fn a_refused_agent_does_not_lock_out_the_next() {
    let auth = AgentAuth::token("s3cret");
    let (addr, _) = listen(Some(auth.clone()));
    let (mut intruder, mut intruder_reader) = connect(addr);
    let (mut agent, mut agent_reader) = connect(addr);
    writeln!(intruder, "{}", handshake("nope")).unwrap();
    assert_eq!(line(&mut intruder_reader), r#"{"auth":"denied"}"#);
    writeln!(agent, "{}", handshake("s3cret")).unwrap();
    assert_eq!(line(&mut agent_reader), r#"{"auth":"ok"}"#);
}

#[test]
fn without_a_token_the_listener_serves_as_it_always_has() {
    let (addr, answered) = listen(None);
    let (mut stream, mut reader) = connect(addr);
    writeln!(stream, "{PING}").unwrap();
    let reply: serde_json::Value = serde_json::from_str(&line(&mut reader)).unwrap();
    assert_eq!(reply["success"], true, "{reply}");
    assert_eq!(answered.load(Ordering::SeqCst), 1);
}

// ── Through the windowed host ───────────────────────────────────────────────

/// A port nothing is listening on, for `with_agent_tcp`, which does not
/// report the port it bound.
fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

#[test]
fn with_agent_auth_guards_the_window_s_own_listener() {
    let port = free_port();
    let auth = AgentAuth::generate().unwrap();
    let program = Program::new(App)
        .with_options(ProgramOptions {
            tick_rate: None,
            width: 200.0,
            height: 100.0,
            ..ProgramOptions::default()
        })
        .with_agent_tcp(format!("127.0.0.1:{port}"))
        .with_agent_auth(auth.clone());
    let ctx = egui::Context::default();
    let mut shell = MobileShell::new(program, &ctx);
    let input = || egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(200.0, 100.0),
        )),
        ..Default::default()
    };
    let mut clock = Duration::ZERO;
    shell.run(&ctx, input(), clock);

    // The agents talk on threads; the frame loop answers here.
    let addr: SocketAddr = format!("127.0.0.1:{port}").parse().unwrap();
    let secret = auth.secret().to_string();
    let agents = std::thread::spawn(move || {
        let (mut intruder, mut intruder_reader) = connect(addr);
        write!(intruder, "{}\n{PING}\n", handshake("guess")).unwrap();
        let refused = line(&mut intruder_reader);

        let (mut agent, mut agent_reader) = connect(addr);
        writeln!(agent, "{}", handshake(&secret)).unwrap();
        let accepted = line(&mut agent_reader);
        writeln!(agent, "{PING}").unwrap();
        let reply = line(&mut agent_reader);
        (refused, accepted, reply)
    });
    let deadline = Instant::now() + Duration::from_secs(10);
    while !agents.is_finished() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
        clock += Duration::from_millis(16);
        shell.run(&ctx, input(), clock);
    }
    let (refused, accepted, reply) = agents.join().unwrap();
    assert_eq!(refused, r#"{"auth":"denied"}"#);
    assert_eq!(accepted, r#"{"auth":"ok"}"#);
    let reply: serde_json::Value = serde_json::from_str(&reply).unwrap();
    assert_eq!(reply["success"], true, "{reply}");
}

// ── The WebSocket transport ─────────────────────────────────────────────────

#[cfg(feature = "ws-transport")]
#[test]
fn the_websocket_transport_waits_out_a_refused_agent_and_serves_the_next() {
    use tungstenite::Message;

    let port = free_port();
    let auth = AgentAuth::token("s3cret");
    let transport =
        dewey::agent::WsTransport::new(App, format!("127.0.0.1:{port}")).with_auth(auth);
    let server = std::thread::spawn(move || transport.run().map(|_| ()));
    let url = format!("ws://127.0.0.1:{port}");
    let open = || {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            match tungstenite::connect(&url) {
                Ok((socket, _)) => return socket,
                Err(_) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(20));
                }
                Err(e) => panic!("could not connect: {e}"),
            }
        }
    };
    let text = |socket: &mut tungstenite::WebSocket<_>| loop {
        match socket.read().expect("a message") {
            Message::Text(t) => return t.to_string(),
            _ => continue,
        }
    };

    let mut intruder = open();
    intruder.send(Message::Text(handshake("guess"))).unwrap();
    assert_eq!(text(&mut intruder), r#"{"auth":"denied"}"#);

    let mut agent = open();
    agent.send(Message::Text(handshake("s3cret"))).unwrap();
    assert_eq!(text(&mut agent), r#"{"auth":"ok"}"#);
    agent.send(Message::Text(PING.into())).unwrap();
    let reply: serde_json::Value = serde_json::from_str(&text(&mut agent)).unwrap();
    assert_eq!(reply["success"], true, "{reply}");
    agent
        .send(Message::Text(
            r#"{"id":"q","request":{"type":"quit"}}"#.into(),
        ))
        .unwrap();
    server.join().unwrap().unwrap();
}
