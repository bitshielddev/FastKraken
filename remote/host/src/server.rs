use std::convert::Infallible;
use std::fmt;
use std::io::{ErrorKind, IsTerminal};
use std::net::{Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::time::Duration;

use anyhow::{Error, Result, anyhow, ensure};
use axum::body::{Body, Bytes};
use axum::extract::ws::{CloseFrame, Message, WebSocket, WebSocketUpgrade, close_code};
use axum::extract::{FromRequestParts, Request};
use axum::http::{HeaderValue, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use fk_remote_protocol::{ClientMessage, LARGEST_MESSAGE};
use futures::{SinkExt, StreamExt};
use hyper::body::Incoming;
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper_util::rt::{TokioIo, TokioTimer};
use qrcode::render::unicode::Dense1x2;
use tokio::net::TcpStream;
use tokio::signal::unix::{SignalKind, signal};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio::time::{Instant, interval_at, sleep, sleep_until, timeout};

use crate::files::StaticFiles;
use crate::guard::{self, Challenge, Challenges, Token};
use crate::notes::note;
use crate::sink::{Outgoing, Sink};
use crate::stream::{Watched, Written};

pub const DEFAULT_PORT: u16 = 8137;
pub const SHOTS_VARIABLE: &str = "FASTKRAKEN_REMOTE_SHOTS";
pub(crate) const HAS_QUIT: &str = "The application has quit.";

const MOST_CONNECTIONS: usize = 64;
const LARGEST_HEAD: usize = 16 * 1024;
const LONGEST_HEAD: Duration = Duration::from_secs(10);
const PAUSE_WITHOUT_FILES: Duration = Duration::from_millis(250);
const QUEUED_EVENTS: usize = 1024;
const LONGEST_FAREWELL: Duration = Duration::from_secs(1);
const LEAST_PROGRESS: u64 = 1024;
const LIMITS: Limits = Limits {
    ping_every: Duration::from_secs(10),
    silence: Duration::from_secs(30),
    stall: Duration::from_secs(10),
};

#[derive(Clone, Copy)]
struct Limits {
    ping_every: Duration,
    silence: Duration,
    stall: Duration,
}

pub struct Options {
    pub port: u16,
    pub client: PathBuf,
    pub shots: Option<PathBuf>,
}

pub enum Event {
    Connected { id: u64, sink: SocketSink },
    Message { id: u64, message: ClientMessage },
    Disconnected { id: u64 },
    Stop { reason: &'static str },
}

pub struct SocketSink(UnboundedSender<Outgoing>);

impl Sink for SocketSink {
    fn send(&self, message: Outgoing) {
        self.0.send(message).ok();
    }
}

#[derive(Clone)]
pub struct Stopper(async_channel::Sender<Event>);

impl Stopper {
    pub fn stop(&self, reason: &'static str) {
        self.0.send_blocking(Event::Stop { reason }).ok();
    }
}

#[derive(Debug)]
pub enum StartError {
    PortTaken(Error),
    PageMissing(Error),
    Other(Error),
}

impl fmt::Display for StartError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (Self::PortTaken(error) | Self::PageMissing(error) | Self::Other(error)) = self;
        write!(formatter, "{error:#}")
    }
}

impl std::error::Error for StartError {}

struct Shots {
    folder: PathBuf,
    count: AtomicU32,
}

struct Context {
    challenges: Challenges,
    limits: Limits,
    files: StaticFiles,
    shots: Option<Shots>,
    events: async_channel::Sender<Event>,
    connections: AtomicU64,
}

pub struct Server {
    port: u16,
    token: Arc<Token>,
    stopper: Stopper,
    pub(crate) events: async_channel::Receiver<Event>,
}

pub fn answers(port: u16) -> bool {
    std::net::TcpStream::connect((Ipv4Addr::LOCALHOST, port)).is_ok()
}

fn listen(port: u16) -> Result<std::net::TcpListener, StartError> {
    let address = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let refused = |error: Error| error.context(format!("cannot listen on {address}"));
    if answers(port) {
        return Err(StartError::PortTaken(refused(anyhow!("another program answers there"))));
    }
    std::net::TcpListener::bind(address).map_err(|error| {
        let kind = if error.kind() == ErrorKind::AddrInUse { StartError::PortTaken } else { StartError::Other };
        kind(refused(error.into()))
    })
}

impl Server {
    pub fn start(options: Options) -> Result<Self, StartError> {
        Self::start_with(options, LIMITS)
    }

    fn start_with(options: Options, limits: Limits) -> Result<Self, StartError> {
        let files = StaticFiles::read(&options.client).map_err(StartError::PageMissing)?;
        let listener = listen(options.port)?;
        Self::serve(listener, files, options.shots, limits).map_err(StartError::Other)
    }

    fn serve(listener: std::net::TcpListener, files: StaticFiles, shots: Option<PathBuf>, limits: Limits) -> Result<Self> {
        if let Some(folder) = &shots {
            ensure!(folder.is_dir(), "{SHOTS_VARIABLE} does not name a folder: {}", folder.display());
        }
        listener.set_nonblocking(true)?;
        let port = listener.local_addr()?.port();
        let token = Arc::new(Token::random()?);
        let (sender, events) = async_channel::bounded(QUEUED_EVENTS);
        let context = Arc::new(Context {
            challenges: Challenges::new(token.clone(), std::time::Instant::now()),
            limits,
            files,
            shots: shots.map(|folder| Shots { folder, count: AtomicU32::new(0) }),
            events: sender,
            connections: AtomicU64::new(0),
        });
        std::thread::Builder::new().name("remote files".into()).spawn(context.files.pack())?;
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
        let stopper = Stopper(context.events.clone());
        let stop = stopper.clone();
        std::thread::Builder::new().name("remote server".into()).spawn(move || {
            if let Err(error) = runtime.block_on(run(listener, context)) {
                note!("remote: the server has stopped: {error}");
            }
            stop.stop(HAS_QUIT);
        })?;
        Ok(Self { port, token, stopper, events })
    }

    pub fn url(&self) -> String {
        format!("http://127.0.0.1:{}/?token={}", self.port, self.token.reveal())
    }

    pub fn stopper(&self) -> Stopper {
        self.stopper.clone()
    }

    pub fn announce(&self) {
        let url = self.url();
        note!("{url}\n");
        if let Some(code) = crate::qr::code(&url) {
            let coloured = std::io::stderr().is_terminal();
            for line in code.render::<Dense1x2>().build().lines() {
                if coloured {
                    note!("\x1b[38;5;16;48;5;231m{line}\x1b[0m");
                } else {
                    note!("{line}");
                }
            }
            note!("");
        }
    }
}

async fn run(listener: std::net::TcpListener, context: Arc<Context>) -> std::io::Result<()> {
    let listener = tokio::net::TcpListener::from_std(listener)?;
    tokio::spawn(stop_on_signal(context.events.clone()));
    let places = Arc::new(Semaphore::new(MOST_CONNECTIONS));
    while let Ok(place) = places.clone().acquire_owned().await {
        match listener.accept().await {
            Ok((connection, _)) => {
                connection.set_nodelay(true).ok();
                tokio::spawn(serve_connection(connection, context.clone(), place));
            }
            Err(_) => sleep(PAUSE_WITHOUT_FILES).await,
        }
    }
    Ok(())
}

async fn serve_connection(connection: TcpStream, context: Arc<Context>, _place: OwnedSemaphorePermit) {
    let connection = Watched::new(connection, context.limits.stall);
    let written = connection.written();
    let service = service_fn(move |request: Request<Incoming>| {
        let (context, written) = (context.clone(), written.clone());
        async move { Ok::<_, Infallible>(answer(context, request.map(Body::new), written).await) }
    });
    http1::Builder::new()
        .timer(TokioTimer::new())
        .header_read_timeout(LONGEST_HEAD)
        .max_buf_size(LARGEST_HEAD)
        .serve_connection(TokioIo::new(connection), service)
        .with_upgrades()
        .await
        .ok();
}

async fn stop_on_signal(events: async_channel::Sender<Event>) {
    let (Ok(mut interrupt), Ok(mut terminate)) = (signal(SignalKind::interrupt()), signal(SignalKind::terminate()))
    else {
        return;
    };
    let mut asked = async || {
        tokio::select! {
            _ = interrupt.recv() => {}
            _ = terminate.recv() => {}
        }
    };
    asked().await;
    tokio::select! {
        _ = events.send(Event::Stop { reason: HAS_QUIT }) => asked().await,
        _ = asked() => {}
    }
    std::process::exit(1);
}

async fn answer(context: Arc<Context>, request: Request, written: Written) -> Response {
    let mut response = respond(context, request, written).await;
    let headers = response.headers_mut();
    for (name, value) in [
        (header::CACHE_CONTROL, "no-store"),
        (header::REFERRER_POLICY, "no-referrer"),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        (header::X_FRAME_OPTIONS, "DENY"),
        (
            header::CONTENT_SECURITY_POLICY,
            "frame-ancestors 'none'; object-src 'none'; base-uri 'none'; form-action 'none'",
        ),
    ] {
        headers.insert(name, HeaderValue::from_static(value));
    }
    headers.insert("cross-origin-resource-policy", HeaderValue::from_static("same-origin"));
    response
}

fn refuse(status: StatusCode) -> Response {
    (status, status.canonical_reason().unwrap_or_default()).into_response()
}

async fn respond(context: Arc<Context>, request: Request, written: Written) -> Response {
    if !guard::host_is_local(request.headers(), request.uri()) {
        return refuse(StatusCode::FORBIDDEN);
    }
    let path = request.uri().path();
    let is_debug = context.shots.is_some() && matches!(path, "/debug/shot" | "/debug/result");
    let is_challenge = path == "/challenge";
    if path != "/ws" && !is_challenge && !is_debug {
        return match context.files.get(path) {
            None => refuse(StatusCode::NOT_FOUND),
            Some(_) if !matches!(*request.method(), Method::GET | Method::HEAD) => {
                refuse(StatusCode::METHOD_NOT_ALLOWED)
            }
            Some(file) => match file.packed_for(request.headers()) {
                Some(packed) => {
                    ([(header::CONTENT_TYPE, file.kind), (header::CONTENT_ENCODING, "gzip")], packed.clone()).into_response()
                }
                None => ([(header::CONTENT_TYPE, file.kind)], file.bytes.clone()).into_response(),
            },
        };
    }
    if !guard::origin_is_local(request.headers()) {
        return refuse(StatusCode::FORBIDDEN);
    }
    if is_challenge {
        return prove(&context, &request);
    }
    if !context.challenges.accepts(request.uri(), Instant::now().into()) {
        return refuse(StatusCode::UNAUTHORIZED);
    }
    if is_debug { save_shot(&context, request).await } else { upgrade(context, request, written).await }
}

fn prove(context: &Context, request: &Request) -> Response {
    if request.method() != Method::POST {
        return refuse(StatusCode::METHOD_NOT_ALLOWED);
    }
    match context.challenges.answer(request.uri(), Instant::now().into()) {
        Some(Challenge { nonce, proof }) => {
            let answer = format!(r#"{{"nonce":"{nonce}","proof":"{proof}"}}"#);
            ([(header::CONTENT_TYPE, "application/json")], answer).into_response()
        }
        None => refuse(StatusCode::BAD_REQUEST),
    }
}

async fn save_shot(context: &Context, request: Request) -> Response {
    let Some(shots) = &context.shots else { return refuse(StatusCode::NOT_FOUND) };
    if request.method() != Method::POST {
        return refuse(StatusCode::METHOD_NOT_ALLOWED);
    }
    let is_picture = request.uri().path() == "/debug/shot";
    let Ok(bytes) = axum::body::to_bytes(request.into_body(), LARGEST_MESSAGE).await else {
        return refuse(StatusCode::PAYLOAD_TOO_LARGE);
    };
    let number = shots.count.fetch_add(1, Ordering::Relaxed) + 1;
    let name = if is_picture { format!("shot-{number}.png") } else { format!("result-{number}.json") };
    match std::fs::write(shots.folder.join(&name), &bytes) {
        Ok(()) => {
            note!("remote: {name} saved, {} bytes", bytes.len());
            (StatusCode::CREATED, Body::from(name)).into_response()
        }
        Err(error) => {
            note!("remote: {name} was not saved: {error}");
            refuse(StatusCode::INTERNAL_SERVER_ERROR)
        }
    }
}

async fn upgrade(context: Arc<Context>, request: Request, written: Written) -> Response {
    let (mut parts, _) = request.into_parts();
    match WebSocketUpgrade::from_request_parts(&mut parts, &()).await {
        Ok(upgrade) => upgrade
            .max_message_size(LARGEST_MESSAGE)
            .max_frame_size(LARGEST_MESSAGE)
            .on_upgrade(move |socket| serve_browser(socket, context, written)),
        Err(rejection) => rejection.into_response(),
    }
}

async fn serve_browser(socket: WebSocket, context: Arc<Context>, written: Written) {
    let id = context.connections.fetch_add(1, Ordering::Relaxed) + 1;
    let (sender, queue) = unbounded_channel();
    if context.events.send(Event::Connected { id, sink: SocketSink(sender) }).await.is_err() {
        return;
    }
    let (mut outgoing, mut incoming) = socket.split();
    let mut alive = Instant::now();
    let mut counted = written.bytes();
    let is_leaving = {
        let writing = write_all(&mut outgoing, queue, context.limits.ping_every);
        tokio::pin!(writing);
        loop {
            tokio::select! {
                finished = &mut writing => break finished,
                _ = sleep_until(alive + context.limits.silence) => {
                    let total = written.bytes();
                    if total - counted < LEAST_PROGRESS {
                        break false;
                    }
                    (alive, counted) = (Instant::now(), total);
                }
                message = incoming.next() => {
                    (alive, counted) = (Instant::now(), written.bytes());
                    match message {
                        Some(Ok(message)) => read_message(id, message, &context.events).await,
                        _ => break false,
                    }
                }
            }
        }
    };
    if is_leaving {
        timeout(LONGEST_FAREWELL, async { while let Some(Ok(_)) = incoming.next().await {} }).await.ok();
    }
    context.events.send(Event::Disconnected { id }).await.ok();
}

async fn read_message(id: u64, message: Message, events: &async_channel::Sender<Event>) {
    match message {
        Message::Text(text) => match ClientMessage::from_json(&text) {
            Ok(message) => {
                events.send(Event::Message { id, message }).await.ok();
            }
            Err(_) => note!("remote: a message of {} bytes could not be understood", text.len()),
        },
        Message::Binary(bytes) => note!("remote: a binary message of {} bytes is ignored", bytes.len()),
        Message::Ping(_) | Message::Pong(_) | Message::Close(_) => {}
    }
}

async fn write_all(
    outgoing: &mut (impl futures::Sink<Message> + Unpin),
    mut queue: UnboundedReceiver<Outgoing>,
    ping_every: Duration,
) -> bool {
    let mut ping = interval_at(Instant::now() + ping_every, ping_every);
    loop {
        let message = tokio::select! {
            message = queue.recv() => message,
            _ = ping.tick() => {
                if outgoing.send(Message::Ping(Bytes::new())).await.is_err() {
                    return false;
                }
                continue;
            }
        };
        let message = match message {
            Some(Outgoing::Binary(bytes)) => Message::Binary(bytes.into()),
            Some(Outgoing::Text(message)) => Message::Text(message.to_json().into()),
            Some(Outgoing::Close) | None => {
                let farewell = CloseFrame { code: close_code::NORMAL, reason: Default::default() };
                return outgoing.send(Message::Close(Some(farewell))).await.is_ok();
            }
        };
        if outgoing.send(message).await.is_err() {
            return false;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};

    use fk_remote_protocol::page_proof;

    use super::*;

    const LARGE: usize = 24 * 1024 * 1024;
    const PATIENCE: Duration = Duration::from_secs(20);
    const SHORT: Limits = Limits {
        ping_every: Duration::from_millis(100),
        silence: Duration::from_millis(600),
        stall: Duration::from_millis(500),
    };

    fn page(name: &str) -> PathBuf {
        let client = std::env::temp_dir().join(format!("fk-remote-server-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&client).unwrap();
        std::fs::write(client.join("index.html"), "<!doctype html>").unwrap();
        client
    }

    fn start(name: &str) -> Server {
        let client = page(name);
        std::fs::write(client.join("large.bin"), vec![0; LARGE]).unwrap();
        let server = Server::start_with(Options { port: 0, client: client.clone(), shots: None }, SHORT).unwrap();
        std::fs::remove_dir_all(client).unwrap();
        server
    }

    fn request(server: &Server, line: &str, headers: &str) -> std::net::TcpStream {
        let port = server.port;
        let mut stream = std::net::TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
        stream.set_read_timeout(Some(PATIENCE)).unwrap();
        let head = format!("{line} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: http://127.0.0.1:{port}\r\n{headers}\r\n");
        stream.write_all(head.as_bytes()).unwrap();
        stream
    }

    fn connect(server: &Server) -> std::net::TcpStream {
        let mut answer = String::new();
        let target = format!("POST /challenge?page={}", "0".repeat(64));
        request(server, &target, "Content-Length: 0\r\nConnection: close\r\n").read_to_string(&mut answer).unwrap();
        let nonce = answer.split("\"nonce\":\"").nth(1).unwrap().split('"').next().unwrap();
        let proof = page_proof(server.token.reveal(), "/ws", nonce);
        let headers = "Connection: Upgrade\r\nUpgrade: websocket\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n";
        let mut stream = request(server, &format!("GET /ws?nonce={nonce}&proof={proof}"), headers);
        let mut head = Vec::new();
        while !head.ends_with(b"\r\n\r\n") {
            let mut byte = [0];
            stream.read_exact(&mut byte).unwrap();
            head.push(byte[0]);
        }
        assert!(head.starts_with(b"HTTP/1.1 101"), "{}", String::from_utf8_lossy(&head));
        stream
    }

    #[test]
    fn a_taken_port_and_a_missing_page_are_told_apart() {
        let client = page("refused");
        let other = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = other.local_addr().unwrap().port();
        let refused = |client: &PathBuf| Server::start(Options { port, client: client.clone(), shots: None }).err().unwrap();
        let taken = refused(&client);
        assert!(matches!(taken, StartError::PortTaken(_)), "{taken:?}");
        assert_eq!(taken.to_string(), format!("cannot listen on 127.0.0.1:{port}: another program answers there"));
        std::fs::remove_file(client.join("index.html")).unwrap();
        assert!(matches!(refused(&client), StartError::PageMissing(_)));
        std::fs::remove_dir_all(&client).unwrap();
        assert!(matches!(refused(&client), StartError::PageMissing(_)));
    }

    #[test]
    fn a_stop_from_outside_carries_its_reason() {
        let server = start("stopped");
        server.stopper().stop("enough");
        assert!(matches!(server.events.recv_blocking(), Ok(Event::Stop { reason: "enough" })));
    }

    #[test]
    fn answers_that_nobody_reads_do_not_keep_their_places() {
        let server = start("unread");
        let unread: Vec<_> = (0..2 * MOST_CONNECTIONS).map(|_| request(&server, "GET /large.bin", "")).collect();
        let mut answer = String::new();
        request(&server, "GET /", "Connection: close\r\n").read_to_string(&mut answer).unwrap();
        assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
        drop(unread);
    }

    #[test]
    fn a_large_message_arrives_whole_over_a_slow_link() {
        let server = start("large");
        let mut stream = connect(&server);
        let Ok(Event::Connected { sink, .. }) = server.events.recv_blocking() else { panic!("no connection") };
        sink.send(Outgoing::Binary(vec![1; LARGE]));
        let started = Instant::now();
        let (mut part, mut arrived) = (vec![0; 64 * 1024], 0);
        while arrived < LARGE {
            let count = stream.read(&mut part).unwrap();
            assert!(count > 0, "the connection ended after {arrived} bytes and {:?}", started.elapsed());
            arrived += part[..count].iter().filter(|byte| **byte == 1).count();
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(started.elapsed() > 2 * SHORT.silence, "the link was not slow: {:?}", started.elapsed());
    }

    #[test]
    fn a_browser_that_says_nothing_is_let_go() {
        let server = start("silent");
        let mut stream = connect(&server);
        let started = Instant::now();
        assert!(matches!(server.events.recv_blocking(), Ok(Event::Connected { id: 1, .. })));
        assert!(matches!(server.events.recv_blocking(), Ok(Event::Disconnected { id: 1 })));
        let waited = started.elapsed();
        assert!(waited >= SHORT.silence.mul_f32(0.9) && waited < 4 * SHORT.silence, "{waited:?}");
        stream.read_to_end(&mut Vec::new()).unwrap();
    }

    #[test]
    fn a_browser_that_reads_nothing_is_let_go() {
        let server = start("stuck");
        let _stream = connect(&server);
        let Ok(Event::Connected { sink, .. }) = server.events.recv_blocking() else { panic!("no connection") };
        sink.send(Outgoing::Binary(vec![1; LARGE]));
        assert!(matches!(server.events.recv_blocking(), Ok(Event::Disconnected { id: 1 })));
    }
}
