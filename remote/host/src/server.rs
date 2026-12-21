use std::convert::Infallible;
use std::io::IsTerminal;
use std::net::{Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::time::Duration;

use anyhow::{Context as _, Result, ensure};
use axum::body::{Body, Bytes};
use axum::extract::ws::{CloseFrame, Message, WebSocket, WebSocketUpgrade, close_code};
use axum::extract::{FromRequestParts, Request};
use axum::http::{HeaderValue, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use fk_remote_protocol::ClientMessage;
use futures::{SinkExt, StreamExt};
use hyper::body::Incoming;
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper_util::rt::{TokioIo, TokioTimer};
use qrcode::render::unicode::Dense1x2;
use qrcode::{EcLevel, QrCode};
use tokio::net::TcpStream;
use tokio::signal::unix::{SignalKind, signal};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio::time::{Instant, interval_at, sleep, sleep_until, timeout};

use crate::files::StaticFiles;
use crate::guard::{self, Token};
use crate::sink::{Outgoing, Sink};

pub const DEFAULT_PORT: u16 = 8137;
pub const SHOTS_VARIABLE: &str = "FASTKRAKEN_REMOTE_SHOTS";

const MOST_CONNECTIONS: usize = 64;
const LARGEST_HEAD: usize = 16 * 1024;
const LONGEST_HEAD: Duration = Duration::from_secs(10);
const PAUSE_WITHOUT_FILES: Duration = Duration::from_millis(250);
const LARGEST_MESSAGE: usize = 32 * 1024 * 1024;
const QUEUED_EVENTS: usize = 1024;
const PING_EVERY: Duration = Duration::from_secs(10);
const LONGEST_SILENCE: Duration = Duration::from_secs(30);
const LONGEST_FAREWELL: Duration = Duration::from_secs(1);

pub struct Options {
    pub port: u16,
    pub client: PathBuf,
    pub shots: Option<PathBuf>,
}

pub enum Event {
    Connected { id: u64, sink: SocketSink },
    Message { id: u64, message: ClientMessage },
    Disconnected { id: u64 },
    Stop,
}

pub struct SocketSink(UnboundedSender<Outgoing>);

impl Sink for SocketSink {
    fn send(&self, message: Outgoing) {
        self.0.send(message).ok();
    }
}

struct Shots {
    folder: PathBuf,
    count: AtomicU32,
}

struct Context {
    token: Arc<Token>,
    files: StaticFiles,
    shots: Option<Shots>,
    events: async_channel::Sender<Event>,
    connections: AtomicU64,
}

pub struct Server {
    port: u16,
    token: Arc<Token>,
    pub(crate) events: async_channel::Receiver<Event>,
}

impl Server {
    pub fn start(options: Options) -> Result<Self> {
        let files = StaticFiles::read(&options.client)?;
        if let Some(folder) = &options.shots {
            ensure!(folder.is_dir(), "{SHOTS_VARIABLE} does not name a folder: {}", folder.display());
        }
        let address = SocketAddr::from((Ipv4Addr::LOCALHOST, options.port));
        let listener = std::net::TcpListener::bind(address).with_context(|| format!("cannot listen on {address}"))?;
        listener.set_nonblocking(true)?;
        let port = listener.local_addr()?.port();
        let token = Arc::new(Token::random()?);
        let (sender, events) = async_channel::bounded(QUEUED_EVENTS);
        let context = Arc::new(Context {
            token: token.clone(),
            files,
            shots: options.shots.map(|folder| Shots { folder, count: AtomicU32::new(0) }),
            events: sender,
            connections: AtomicU64::new(0),
        });
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
        let stop = context.events.clone();
        std::thread::Builder::new().name("remote server".into()).spawn(move || {
            if let Err(error) = runtime.block_on(run(listener, context)) {
                eprintln!("remote: the server has stopped: {error}");
            }
            stop.send_blocking(Event::Stop).ok();
        })?;
        Ok(Self { port, token, events })
    }

    pub fn url(&self) -> String {
        format!("http://127.0.0.1:{}/?token={}", self.port, self.token.reveal())
    }

    pub fn announce(&self) {
        let url = self.url();
        eprintln!("{url}\n");
        if let Ok(code) = QrCode::with_error_correction_level(&url, EcLevel::L) {
            let coloured = std::io::stderr().is_terminal();
            for line in code.render::<Dense1x2>().build().lines() {
                if coloured {
                    eprintln!("\x1b[38;5;16;48;5;231m{line}\x1b[0m");
                } else {
                    eprintln!("{line}");
                }
            }
            eprintln!();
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
    let service = service_fn(move |request: Request<Incoming>| {
        let context = context.clone();
        async move { Ok::<_, Infallible>(answer(context, request.map(Body::new)).await) }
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
        _ = events.send(Event::Stop) => asked().await,
        _ = asked() => {}
    }
    std::process::exit(1);
}

async fn answer(context: Arc<Context>, request: Request) -> Response {
    let mut response = respond(context, request).await;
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

async fn respond(context: Arc<Context>, request: Request) -> Response {
    if !guard::host_is_local(request.headers(), request.uri()) {
        return refuse(StatusCode::FORBIDDEN);
    }
    let path = request.uri().path();
    let is_debug = context.shots.is_some() && matches!(path, "/debug/shot" | "/debug/result");
    if path != "/ws" && !is_debug {
        return match context.files.get(path) {
            None => refuse(StatusCode::NOT_FOUND),
            Some(_) if !matches!(*request.method(), Method::GET | Method::HEAD) => {
                refuse(StatusCode::METHOD_NOT_ALLOWED)
            }
            Some(file) => ([(header::CONTENT_TYPE, file.kind)], file.bytes.clone()).into_response(),
        };
    }
    if !guard::origin_is_local(request.headers()) {
        return refuse(StatusCode::FORBIDDEN);
    }
    if !guard::has_token(request.uri(), &context.token) {
        return refuse(StatusCode::UNAUTHORIZED);
    }
    if is_debug { save_shot(&context, request).await } else { upgrade(context, request).await }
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
            eprintln!("remote: {name} saved, {} bytes", bytes.len());
            (StatusCode::CREATED, Body::from(name)).into_response()
        }
        Err(error) => {
            eprintln!("remote: {name} was not saved: {error}");
            refuse(StatusCode::INTERNAL_SERVER_ERROR)
        }
    }
}

async fn upgrade(context: Arc<Context>, request: Request) -> Response {
    let (mut parts, _) = request.into_parts();
    match WebSocketUpgrade::from_request_parts(&mut parts, &()).await {
        Ok(upgrade) => upgrade
            .max_message_size(LARGEST_MESSAGE)
            .max_frame_size(LARGEST_MESSAGE)
            .on_upgrade(move |socket| serve_browser(socket, context)),
        Err(rejection) => rejection.into_response(),
    }
}

async fn serve_browser(socket: WebSocket, context: Arc<Context>) {
    let id = context.connections.fetch_add(1, Ordering::Relaxed) + 1;
    let (sender, queue) = unbounded_channel();
    if context.events.send(Event::Connected { id, sink: SocketSink(sender) }).await.is_err() {
        return;
    }
    let (mut outgoing, mut incoming) = socket.split();
    let mut heard = Instant::now();
    let is_leaving = {
        let writing = write_all(&mut outgoing, queue);
        tokio::pin!(writing);
        loop {
            tokio::select! {
                finished = &mut writing => break finished,
                _ = sleep_until(heard + LONGEST_SILENCE) => break false,
                message = incoming.next() => {
                    heard = Instant::now();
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
            Err(_) => eprintln!("remote: a message of {} bytes could not be understood", text.len()),
        },
        Message::Binary(bytes) => eprintln!("remote: a binary message of {} bytes is ignored", bytes.len()),
        Message::Ping(_) | Message::Pong(_) | Message::Close(_) => {}
    }
}

async fn write_all(
    outgoing: &mut (impl futures::Sink<Message> + Unpin),
    mut queue: UnboundedReceiver<Outgoing>,
) -> bool {
    let mut ping = interval_at(Instant::now() + PING_EVERY, PING_EVERY);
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
