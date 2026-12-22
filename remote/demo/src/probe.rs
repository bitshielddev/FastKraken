use std::io::{BufRead, BufReader};
use std::net::{IpAddr, SocketAddr, UdpSocket};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use fk_remote_host::atlas::RemoteAtlas;
use fk_remote_host::platform::RemotePlatform;
use fk_remote_host::server::{self, SHOTS_VARIABLE, Server};
use fk_remote_protocol::{
    ClientMessage, HostMessage, Modifiers, MouseButton, PROTOCOL, SIZES, TouchPhase, host_proof, page_proof,
};
use gpui::{App, Application};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::time::{Instant, sleep, timeout};
use tokio_tungstenite::tungstenite::Message;

use crate::browser::{Browser, COMMAND, PAGE, PAGE_NUMBER, PATIENCE, PLAIN, Page, admission, ask, challenge};
use crate::view::{
    self, FIELD_PLACE, GOODBYE, HOVER_COLOR, LINK, LINK_PLACE, LIST_PLACE, ROW_HEIGHT, Seen, TARGET_PLACE, TITLE, Watch,
};

type Outcome = Result<String, String>;

const MOMENT: Duration = Duration::from_millis(300);
const EMPTY_PLACE: (f32, f32) = (300., 560.);
const FAST_INPUTS: u32 = 40_000;
const MOST_UNANSWERED: usize = 4;
const UNFINISHED: usize = 80;
const UNFINISHED_BYTES: usize = 64 * 1024;
const UNFINISHED_PATIENCE: Duration = Duration::from_secs(25);
const TYPED_MARK: &str = "typed-mark-5309";
const PASTED_MARK: &str = "pasted-mark-5309";
const REFUSED_MARK: &str = "refused-mark-5309";

macro_rules! ensure {
    ($condition:expr, $($problem:tt)+) => {
        if !$condition {
            return Err(format!($($problem)+));
        }
    };
}

struct Probe {
    port: u16,
    token: String,
    dist: PathBuf,
    shots: PathBuf,
    watch: Watch,
    atlas: Arc<RemoteAtlas>,
    links: async_channel::Sender<String>,
    failures: usize,
}

fn copy_folder(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let target = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_folder(&entry.path(), &target)?;
        } else {
            std::fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}

fn prepare(scratch: &Path, client: Option<&Path>) -> std::io::Result<(PathBuf, PathBuf)> {
    let (dist, shots) = (scratch.join("dist"), scratch.join("shots"));
    std::fs::create_dir_all(&shots)?;
    match client {
        Some(client) => copy_folder(client, &dist)?,
        None => {
            std::fs::create_dir_all(dist.join("pkg"))?;
            std::fs::write(dist.join("index.html"), "<!doctype html><title>Probe</title>")?;
            std::fs::write(dist.join("pkg/client.js"), "export {};")?;
        }
    }
    std::fs::write(scratch.join("Cargo.toml"), "outside")?;
    std::os::unix::fs::symlink(scratch.join("Cargo.toml"), dist.join("link.toml"))?;
    Ok((dist, shots))
}

pub fn run(port: u16, client: Option<PathBuf>) {
    let scratch = std::env::temp_dir().join(format!("fk-remote-probe-{}", std::process::id()));
    let started = prepare(&scratch, client.as_deref()).map_err(anyhow_text).and_then(|(dist, shots)| {
        let options = server::Options { port, client: dist.clone(), shots: Some(shots.clone()) };
        Server::start(options).map(|server| (server, dist, shots)).map_err(|error| format!("{error:#}"))
    });
    let (server, dist, shots) = started.unwrap_or_else(|problem| {
        println!("FAIL the server starts: {problem}");
        std::process::exit(1);
    });
    let token = server.url().split_once("token=").map(|(_, token)| token.to_owned()).unwrap_or_default();
    let platform = Rc::new(RemotePlatform::serving(server));
    let session = platform.session();
    Application::with_platform(platform).run(move |cx: &mut App| {
        let watch = Watch::default();
        let opened = view::open(cx, watch.clone());
        let (links, asked) = async_channel::unbounded::<String>();
        cx.spawn(async move |cx| {
            opened.await;
            let Some(window) = session.window() else {
                println!("FAIL the remote window opens");
                std::process::exit(1);
            };
            let mut probe =
                Probe { port, token, dist, shots, watch, atlas: window.atlas.clone(), links, failures: 0 };
            std::thread::spawn(move || {
                let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build();
                match runtime {
                    Ok(runtime) => runtime.block_on(probe.check_everything()),
                    Err(error) => probe.report("the probe starts", Err(error.to_string())),
                }
                std::fs::remove_dir_all(&scratch).ok();
                println!("{}", if probe.failures == 0 { "PASS" } else { "FAIL" });
                std::process::exit((probe.failures > 0) as i32);
            });
            while let Ok(url) = asked.recv().await {
                cx.update(|cx| cx.open_url(&url));
            }
        })
        .detach();
    });
}

fn anyhow_text(error: std::io::Error) -> String {
    error.to_string()
}

fn address_on_the_network() -> Option<IpAddr> {
    let socket = UdpSocket::bind(("0.0.0.0", 0)).ok()?;
    socket.connect(("192.0.2.1", 9)).ok()?;
    socket.local_addr().ok().map(|address| address.ip()).filter(|address| !address.is_loopback())
}

fn listening_addresses(process: u32) -> Result<Vec<String>, String> {
    let output = Command::new("/usr/sbin/lsof")
        .args(["-nP", "-a", "-p", &process.to_string(), "-iTCP", "-sTCP:LISTEN", "-Fn"])
        .output()
        .map_err(|error| error.to_string())?;
    let lines = String::from_utf8_lossy(&output.stdout);
    Ok(lines.lines().filter_map(|line| line.strip_prefix('n')).map(str::to_owned).collect())
}

fn request(method: &str, target: &str, headers: &[(&str, &str)], body: &str) -> String {
    let mut request = format!("{method} {target} HTTP/1.1\r\nConnection: close\r\nContent-Length: {}\r\n", body.len());
    for (name, value) in headers {
        request.push_str(&format!("{name}: {value}\r\n"));
    }
    request + "\r\n" + body
}

fn socket_request(target: &str, headers: &[(&str, &str)]) -> String {
    let mut request = format!(
        "GET {target} HTTP/1.1\r\nConnection: Upgrade\r\nUpgrade: websocket\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n"
    );
    for (name, value) in headers {
        request.push_str(&format!("{name}: {value}\r\n"));
    }
    request + "\r\n"
}

async fn written_token(log: &Path) -> Result<String, String> {
    let started = Instant::now();
    while started.elapsed() < PATIENCE {
        let written = std::fs::read_to_string(log).map_err(anyhow_text)?;
        if let Some((line, _)) = written.split_once('\n') {
            let token = line.split_once("token=").map(|(_, token)| token.to_owned());
            return token.ok_or("its first line has no token".into());
        }
        sleep(Duration::from_millis(20)).await;
    }
    Err("it did not start".into())
}

async fn ending(process: &mut Child) -> Result<ExitStatus, String> {
    let waited = Instant::now();
    while waited.elapsed() < PATIENCE {
        if let Some(status) = process.try_wait().map_err(anyhow_text)? {
            return Ok(status);
        }
        sleep(Duration::from_millis(20)).await;
    }
    process.kill().ok();
    process.wait().ok();
    Err("it did not stop when asked to".into())
}

impl Probe {
    fn report(&mut self, name: &str, outcome: Outcome) {
        match outcome {
            Ok(detail) if detail.is_empty() => println!("PASS {name}"),
            Ok(detail) => println!("PASS {name}: {detail}"),
            Err(problem) => {
                self.failures += 1;
                println!("FAIL {name}: {problem}");
            }
        }
    }

    async fn check_everything(&mut self) {
        macro_rules! check {
            ($($name:literal => $method:ident),+ $(,)?) => {
                $(
                    let outcome = self.$method().await;
                    self.report($name, outcome);
                )+
            };
        }
        check! {
            "the only listening address is 127.0.0.1" => listening_address,
            "other addresses of this computer refuse connections" => other_addresses,
            "the page is served" => page,
            "another Host is refused with 403" => hosts,
            "another Origin is refused with 403" => origins,
            "a challenge is answered with a proof and never with the token" => challenges,
            "whoever does not prove to know the token is refused with 401" => tokens,
            "paths outside the client are refused with 404" => paths,
            "requests that are never finished do not pile up" => unfinished_requests,
            "the debug endpoints save what they are sent" => debug_endpoints,
            "the right token brings hello, tiles and one frame" => first_picture,
            "nothing is sent while nothing happens" => silence,
            "a click brings a new frame" => click,
            "the cursor and the title follow the demo" => cursor_and_title,
            "keys type into the text field" => typing,
            "shortcuts do not type" => shortcuts,
            "whole texts are inserted at the caret" => whole_texts,
            "copied text goes to the browser" => copying,
            "pasted text goes through the paste shortcut" => pasting,
            "keys outside the field reach the key listener" => keys_elsewhere,
            "the wheel scrolls the list" => scrolling,
            "a right click is received" => right_click,
            "only web links are sent" => links,
            "a tap clicks" => tap,
            "a drag scrolls and its momentum lasts" => drag,
            "a tap stops a list that moves and clicks once it stands still" => tap_after_flick,
            "a held finger opens the context menu" => long_press,
            "a tap in the field asks for the keyboard at once" => tap_in_field,
            "a new size and scale give a new picture" => resizing,
            "a second hello brings the whole picture again" => second_hello,
            "unusable messages change nothing" => unusable_messages,
            "a browser that does not answer gets no queue and then the newest picture" => pacing,
            "fast input does not hold the picture back" => fast_input,
            "an unchanged picture is not sent again" => repeats,
            "a new connection replaces the old one" => replacement,
            "ten connections each get a whole picture" => ten_connections,
            "a lost connection releases what was held" => released_input,
            "the window is active while a browser is connected" => activity,
            "another start has another token and keeps secrets out of its output" => second_process,
            "the application's own quit finishes its work" => own_quit,
            "the application outlives its standard error" => closed_output,
        }
    }

    fn seen(&self) -> Seen {
        self.watch.lock().clone()
    }

    async fn open(&self) -> Result<Browser, String> {
        Browser::open(self.port, &self.token, PAGE).await
    }

    async fn until(&self, browser: &mut Browser, what: &str, done: impl Fn(&Seen) -> bool) -> Result<(), String> {
        browser.wait(what, |_| done(&self.watch.lock())).await.map_err(|problem| format!("{problem}: {:?}", self.seen()))
    }

    async fn status(&self, request: String) -> Result<u16, String> {
        ask(self.port, &request).await.map(|(status, _)| status)
    }

    fn local(&self) -> (String, String) {
        (format!("127.0.0.1:{}", self.port), format!("http://127.0.0.1:{}", self.port))
    }

    async fn listening_address(&mut self) -> Outcome {
        let found = listening_addresses(std::process::id())?;
        ensure!(found == [format!("127.0.0.1:{}", self.port)], "lsof shows {found:?}");
        Ok(found[0].clone())
    }

    async fn other_addresses(&mut self) -> Outcome {
        let network = address_on_the_network();
        let mut addresses: Vec<IpAddr> = network.into_iter().collect();
        addresses.push(std::net::Ipv6Addr::LOCALHOST.into());
        for address in &addresses {
            let attempt = timeout(PATIENCE, TcpStream::connect(SocketAddr::new(*address, self.port))).await;
            match attempt {
                Ok(Err(error)) if error.kind() == std::io::ErrorKind::ConnectionRefused => {}
                Ok(Ok(_)) => return Err(format!("{address} accepted a connection")),
                other => return Err(format!("{address} did not refuse: {other:?}")),
            }
        }
        let tried = if network.is_some() { "the network address and ::1" } else { "only ::1, there is no network" };
        Ok(tried.into())
    }

    async fn page(&mut self) -> Outcome {
        let (host, _) = self.local();
        let (status, answer) = ask(self.port, &request("GET", "/", &[("Host", &host)], "")).await?;
        let head = answer.split("\r\n\r\n").next().unwrap_or_default().to_lowercase();
        ensure!(status == 200, "HTTP {status}");
        for header in [
            "content-type: text/html",
            "referrer-policy: no-referrer",
            "x-frame-options: deny",
            "cache-control: no-store",
            "x-content-type-options: nosniff",
        ] {
            ensure!(head.contains(header), "the answer has no {header}");
        }
        ensure!(self.status(request("POST", "/", &[("Host", &host)], "")).await? == 405, "POST was accepted");
        Ok(String::new())
    }

    async fn hosts(&mut self) -> Outcome {
        let (own, origin) = self.local();
        let port = self.port;
        let socket = format!("/ws?{}", admission(port, &self.token, "/ws").await?);
        let result = format!("/debug/result?{}", admission(port, &self.token, "/debug/result").await?);
        let refused = [
            "example.com".to_owned(),
            format!("example.com:{port}"),
            format!("127.0.0.1.example.com:{port}"),
            format!("0.0.0.0:{port}"),
        ];
        for host in &refused {
            let headers = [("Host", host.as_str()), ("Origin", origin.as_str())];
            for request in [
                request("GET", "/", &headers, ""),
                request("POST", &format!("/challenge?page={PAGE_NUMBER}"), &headers, ""),
                socket_request(&socket, &headers),
                request("POST", &result, &headers, "{}"),
            ] {
                let status = self.status(request).await?;
                ensure!(status == 403, "HTTP {status} for {host}");
            }
        }
        let status = self.status(request("GET", "/", &[], "")).await?;
        ensure!(status == 403, "HTTP {status} without a Host");
        for host in [format!("127.0.0.1:{port}"), format!("localhost:{port}"), "localhost:9999".into()] {
            let status = self.status(request("GET", "/", &[("Host", &host)], "")).await?;
            ensure!(status == 200, "HTTP {status} for {host}");
        }
        let headers = [("Host", own.as_str()), ("Origin", origin.as_str())];
        let status = self.status(socket_request(&socket, &headers)).await?;
        ensure!(status == 101, "HTTP {status} for the right Host and the same proof");
        Ok(String::new())
    }

    async fn origins(&mut self) -> Outcome {
        let (host, own) = self.local();
        let mut targets = Vec::new();
        for path in ["/ws", "/debug/shot", "/debug/result"] {
            targets.push(format!("{path}?{}", admission(self.port, &self.token, path).await?));
        }
        for origin in ["http://example.com", "http://127.0.0.1.example.com", "null", ""] {
            let headers = [("Host", host.as_str()), ("Origin", origin)];
            let headers = if origin.is_empty() { &headers[..1] } else { &headers[..] };
            for request in [
                request("POST", &format!("/challenge?page={PAGE_NUMBER}"), headers, ""),
                socket_request(&targets[0], headers),
                request("POST", &targets[1], headers, "picture"),
                request("POST", &targets[2], headers, "{}"),
            ] {
                let status = self.status(request).await?;
                ensure!(status == 403, "HTTP {status} for {origin:?}");
            }
        }
        let headers = [("Host", host.as_str()), ("Origin", own.as_str())];
        let status = self.status(socket_request(&targets[0], &headers)).await?;
        ensure!(status == 101, "HTTP {status} for the page's own origin");
        Ok(String::new())
    }

    async fn challenges(&mut self) -> Outcome {
        let (host, origin) = self.local();
        let headers = [("Host", host.as_str()), ("Origin", origin.as_str())];
        for page in [
            String::new(),
            "?page=".into(),
            format!("?page={}", &PAGE_NUMBER[1..]),
            format!("?page={PAGE_NUMBER}0"),
            format!("?page={}", PAGE_NUMBER.to_uppercase()),
            format!("?page={PAGE_NUMBER}&page={PAGE_NUMBER}"),
        ] {
            let status = self.status(request("POST", &format!("/challenge{page}"), &headers, "")).await?;
            ensure!(status == 400, "HTTP {status} for a page number of {} characters", page.len().saturating_sub(6));
        }
        let target = format!("/challenge?page={PAGE_NUMBER}");
        let status = self.status(request("GET", &target, &headers, "")).await?;
        ensure!(status == 405, "HTTP {status} for GET");
        let (status, answer) = ask(self.port, &request("POST", &target, &headers, "")).await?;
        ensure!(status == 200 && !answer.contains(&self.token), "HTTP {status}, or the token is in the answer");
        let (first, second) = (challenge(self.port).await?, challenge(self.port).await?);
        ensure!(first.0 != second.0, "two challenges have the same number");
        ensure!(first.1 == host_proof(&self.token, PAGE_NUMBER, &first.0), "the proof is wrong");
        Ok(String::new())
    }

    async fn tokens(&mut self) -> Outcome {
        let (host, origin) = self.local();
        let headers = [("Host", host.as_str()), ("Origin", origin.as_str())];
        ensure!(self.token.len() == 64 && self.token.bytes().all(|byte| byte.is_ascii_hexdigit()), "not 64 hex digits");
        for (path, method) in [("/ws", "GET"), ("/ws", "POST"), ("/debug/shot", "POST"), ("/debug/result", "POST")] {
            let (nonce, proof) = challenge(self.port).await?;
            let right = page_proof(&self.token, path, &nonce);
            let nearly = format!("{}{}", &right[..63], if right.ends_with('0') { '1' } else { '0' });
            let elsewhere = page_proof(&self.token, if path == "/ws" { "/debug/shot" } else { "/ws" }, &nonce);
            let send = |query: &str| {
                let target = format!("{path}?{query}");
                self.status(match method {
                    "GET" => socket_request(&target, &headers),
                    _ => request(method, &target, &headers, "{}"),
                })
            };
            for (what, query) in [
                ("nothing", String::new()),
                ("the token itself", format!("token={}", self.token)),
                ("no proof", format!("nonce={nonce}")),
                ("no number", format!("proof={right}")),
                ("an empty proof", format!("nonce={nonce}&proof=")),
                ("a proof with one wrong digit", format!("nonce={nonce}&proof={nearly}")),
                ("a short proof", format!("nonce={nonce}&proof={}", &right[..63])),
                ("a long proof", format!("nonce={nonce}&proof={right}0")),
                ("the host's own proof", format!("nonce={nonce}&proof={proof}")),
                ("the token as proof", format!("nonce={nonce}&proof={}", self.token)),
                ("a proof for another path", format!("nonce={nonce}&proof={elsewhere}")),
                ("a proof with another token", format!("nonce={nonce}&proof={}", page_proof(&"0".repeat(64), path, &nonce))),
                ("a proof for another number", format!("nonce={}&proof={right}", challenge(self.port).await?.0)),
                ("two proofs", format!("nonce={nonce}&proof={right}&proof={right}")),
            ] {
                let status = send(&query).await?;
                ensure!(status == 401, "HTTP {status} for {what} at {method} {path}");
            }
            let query = format!("nonce={nonce}&proof={right}");
            let expected = match (path, method) {
                ("/ws", "GET") => 101,
                ("/ws", _) => 405,
                _ => 201,
            };
            let status = send(&query).await?;
            ensure!(status == expected, "HTTP {status} for the right proof at {method} {path}");
            let status = send(&query).await?;
            ensure!(status == 401, "HTTP {status} for a proof used twice at {method} {path}");
        }
        Ok(String::new())
    }

    async fn paths(&mut self) -> Outcome {
        let (host, _) = self.local();
        let headers = [("Host", host.as_str())];
        std::fs::write(self.dist.join("late.html"), "late").map_err(anyhow_text)?;
        let absolute = self.dist.join("index.html").display().to_string();
        for path in [
            "/../Cargo.toml",
            "/pkg/../../Cargo.toml",
            "/%2e%2e/Cargo.toml",
            "/..%2fCargo.toml",
            "/link.toml",
            "/late.html",
            "/nothing.html",
            "/pkg",
            "//etc/passwd",
            "/etc/passwd",
            absolute.as_str(),
        ] {
            let status = self.status(request("GET", path, &headers, "")).await?;
            ensure!(status == 404, "HTTP {status} for {path}");
        }
        Ok(String::new())
    }

    async fn unfinished_requests(&mut self) -> Outcome {
        let (host, _) = self.local();
        let started = Instant::now();
        let mut unfinished = Vec::new();
        for _ in 0..UNFINISHED {
            let connecting = TcpStream::connect(("127.0.0.1", self.port)).await;
            let mut connection = connecting.map_err(anyhow_text)?;
            let half = format!("GET / HTTP/1.1\r\nHost: {host}\r\n");
            connection.write_all(half.as_bytes()).await.map_err(anyhow_text)?;
            unfinished.push(connection);
        }
        let mut answered = None;
        while answered.is_none() && started.elapsed() < UNFINISHED_PATIENCE {
            answered = self.status(request("GET", "/", &[("Host", &host)], "")).await.ok();
        }
        ensure!(answered == Some(200), "a whole request was not answered");
        let waited = started.elapsed();
        for mut connection in unfinished {
            let left = UNFINISHED_PATIENCE.saturating_sub(started.elapsed());
            let ended = timeout(left, connection.read_to_end(&mut Vec::new())).await;
            ensure!(ended.is_ok(), "an unfinished request was still open after {UNFINISHED_PATIENCE:?}");
        }
        let ended = started.elapsed().as_secs_f32();
        let mut long = TcpStream::connect(("127.0.0.1", self.port)).await.map_err(anyhow_text)?;
        let head = format!("GET / HTTP/1.1\r\nHost: {host}\r\nX-Long: {}", "a".repeat(UNFINISHED_BYTES));
        long.write_all(head.as_bytes()).await.ok();
        let mut answer = Vec::new();
        timeout(PATIENCE, long.read_to_end(&mut answer)).await.map_err(|_| "a head without end was read on")?.ok();
        Ok(format!("{UNFINISHED} ended after {ended:.0} s, a whole one was answered after {:.1} s", waited.as_secs_f32()))
    }

    async fn debug_endpoints(&mut self) -> Outcome {
        let (host, origin) = self.local();
        let headers = [("Host", host.as_str()), ("Origin", origin.as_str())];
        let before = std::fs::read_dir(&self.shots).map_err(anyhow_text)?.count();
        ensure!(before == 2, "{before} files came from two accepted requests");
        for (path, body, name) in [("shot", "a picture", "shot-3.png"), ("result", r#"{"a":1}"#, "result-4.json")] {
            let path = format!("/debug/{path}");
            let target = format!("{path}?{}", admission(self.port, &self.token, &path).await?);
            let (status, answer) = ask(self.port, &request("POST", &target, &headers, body)).await?;
            ensure!(status == 201 && answer.ends_with(name), "HTTP {status} for {path}");
            let saved = std::fs::read_to_string(self.shots.join(name)).map_err(anyhow_text)?;
            ensure!(saved == body, "{name} holds something else");
            let target = format!("{path}?{}", admission(self.port, &self.token, &path).await?);
            let status = self.status(request("GET", &target, &headers, "")).await?;
            ensure!(status == 405, "HTTP {status} for GET");
        }
        Ok(String::new())
    }

    async fn first_picture(&mut self) -> Outcome {
        let mut browser = Browser::join(self.port, &self.token).await?;
        browser.watch(MOMENT).await;
        ensure!(browser.pictures.is_empty() && browser.tiles.is_empty(), "a picture came before the size was known");
        browser.greet(PAGE).await;
        browser.wait("a first frame", |browser| !browser.pictures.is_empty()).await?;
        browser.watch(MOMENT).await;
        ensure!(
            matches!(browser.messages.first(), Some(HostMessage::Hello { protocol: PROTOCOL, gpui, sizes })
                if gpui == "0.3.0" && *sizes == SIZES),
            "the first message is not hello"
        );
        let header = browser.pictures[0].header;
        ensure!((header.width, header.height, header.scale) == (1000., 700., 2.), "the frame has another size");
        ensure!(browser.pictures.len() == 1, "{} frames came", browser.pictures.len());
        ensure!(browser.tiles.len() > 20, "only {} tiles came", browser.tiles.len());
        ensure!(browser.pictures[0].paths == 1, "the curve is missing");
        let inputs = browser.messages.iter().filter(|message| matches!(message, HostMessage::TextInput { .. })).count();
        ensure!(inputs == 1 && browser.caret().is_none(), "text_input came {inputs} times");
        ensure!(browser.title() == Some(TITLE), "the title is {:?}", browser.title());
        Ok(format!("{} tiles, {} bytes; frame of {} bytes", browser.tiles.len(), browser.tile_bytes, browser.pictures[0].bytes))
    }

    async fn silence(&mut self) -> Outcome {
        let mut browser = self.open().await?;
        browser.watch(MOMENT).await;
        let (frames, messages) = (browser.pictures.len(), browser.messages.len());
        browser.watch(Duration::from_secs(2)).await;
        ensure!(browser.pictures.len() == frames, "{} more frames", browser.pictures.len() - frames);
        ensure!(browser.messages.len() == messages, "{} more messages", browser.messages.len() - messages);
        Ok(String::new())
    }

    async fn click(&mut self) -> Outcome {
        let mut browser = self.open().await?;
        let before = self.seen().clicks;
        ensure!(!browser.pictures.iter().any(|picture| picture.shows_hover), "the hover colour shows already");
        browser.click(TARGET_PLACE, MouseButton::Left).await;
        self.until(&mut browser, "the click", |seen| seen.clicks == before + 1 && seen.hovered).await?;
        let last = browser.last_seq();
        browser.wait("the frame of the click", |browser| {
            browser.pictures.iter().any(|picture| picture.header.seq == last)
        }).await?;
        browser.wait("the hover colour", |browser| browser.picture().is_some_and(|picture| picture.shows_hover)).await?;
        browser.move_to(EMPTY_PLACE, None).await;
        browser.wait("the plain colour", |browser| browser.picture().is_some_and(|picture| !picture.shows_hover)).await?;
        browser.move_to(TARGET_PLACE.center(), None).await;
        self.until(&mut browser, "the pointer again", |seen| seen.hovered).await?;
        browser.leave().await;
        self.until(&mut browser, "the end of hovering", |seen| !seen.hovered).await?;
        ensure!(self.seen().clicks == before + 1, "{} clicks", self.seen().clicks - before);
        Ok(format!("{} frames, background #{HOVER_COLOR:06x} under the pointer", browser.pictures.len()))
    }

    async fn cursor_and_title(&mut self) -> Outcome {
        let mut browser = self.open().await?;
        for (place, cursor) in [
            (FIELD_PLACE.center(), "text"),
            (EMPTY_PLACE, "default"),
            (LINK_PLACE.center(), "pointer"),
            (TARGET_PLACE.center(), "default"),
        ] {
            browser.move_to(place, None).await;
            browser.wait(&format!("cursor {cursor}"), |browser| browser.cursor() == Some(cursor)).await?;
        }
        let title = format!("{TITLE}, clicks {}", self.seen().clicks + 1);
        browser.click(TARGET_PLACE, MouseButton::Left).await;
        browser.wait("the new title", |browser| browser.title() == Some(&title)).await?;
        browser.move_to(FIELD_PLACE.center(), None).await;
        browser.wait("cursor text", |browser| browser.cursor() == Some("text")).await?;
        let mut second = self.open().await?;
        second.wait("the title again", |browser| browser.title() == Some(&title)).await?;
        Ok(String::new())
    }

    async fn empty_field(&self, browser: &mut Browser) -> Result<(), String> {
        browser.click(FIELD_PLACE, MouseButton::Left).await;
        browser.wait("the caret", |browser| browser.caret().is_some()).await?;
        browser.key("a", None, COMMAND).await;
        browser.key("backspace", None, PLAIN).await;
        self.until(browser, "an empty field", |seen| seen.text.is_empty()).await
    }

    async fn typing(&mut self) -> Outcome {
        let mut browser = self.open().await?;
        self.empty_field(&mut browser).await?;
        browser.wait("the caret at the start", |browser| {
            browser.caret().is_some_and(|caret| {
                caret.x >= FIELD_PLACE.x
                    && caret.x < FIELD_PLACE.x + 20.
                    && caret.y >= FIELD_PLACE.y
                    && caret.y + caret.height <= FIELD_PLACE.y + FIELD_PLACE.height
                    && caret.height > 10.
            })
        }).await?;
        browser.watch(MOMENT).await;
        let start = browser.caret().map_or(0., |caret| caret.x);
        let shift = Modifiers { shift: true, ..PLAIN };
        browser.key("h", Some("h"), PLAIN).await;
        browser.key("i", Some("i"), PLAIN).await;
        browser.key("!", Some("!"), shift).await;
        self.until(&mut browser, "hi!", |seen| seen.text == "hi!").await?;
        browser.wait("a moved caret", |browser| browser.caret().is_some_and(|caret| caret.x > start + 10.)).await?;
        browser.watch(MOMENT).await;
        let wide = browser.caret().map_or(0., |caret| caret.x);
        browser.key("backspace", None, PLAIN).await;
        self.until(&mut browser, "hi", |seen| seen.text == "hi").await?;
        browser.wait("the caret back", |browser| browser.caret().is_some_and(|caret| caret.x < wide)).await?;
        browser.key("enter", None, PLAIN).await;
        let enters = self.seen().enters;
        self.until(&mut browser, "enter", |seen| seen.enters == enters + 1 && seen.text == "hi").await?;
        browser.click(TARGET_PLACE, MouseButton::Left).await;
        browser.wait("the end of text input", |browser| browser.caret().is_none()).await?;
        Ok(format!("the caret moved from {start:.1} to {wide:.1}"))
    }

    async fn shortcuts(&mut self) -> Outcome {
        let control = Modifiers { control: true, ..PLAIN };
        let option = Modifiers { alt: true, ..PLAIN };
        let alt_graph = Modifiers { control: true, ..option };
        for (mac, mods, expected) in [
            (true, control, "|"),
            (true, COMMAND, "|"),
            (true, option, "x|"),
            (false, control, "|"),
            (false, COMMAND, "|"),
            (false, option, "|"),
            (false, alt_graph, "x|"),
        ] {
            let mut browser = Browser::open(self.port, &self.token, Page { mac, ..PAGE }).await?;
            self.empty_field(&mut browser).await?;
            browser.key("x", Some("x"), mods).await;
            browser.key("|", Some("|"), PLAIN).await;
            self.until(&mut browser, "the last key", |seen| seen.text.ends_with('|')).await?;
            let text = self.seen().text;
            ensure!(text == expected, "{text:?} instead of {expected:?} with {mods:?}, mac {mac}");
        }
        Ok(String::new())
    }

    async fn whole_texts(&mut self) -> Outcome {
        let mut browser = self.open().await?;
        self.empty_field(&mut browser).await?;
        browser.text("hey").await;
        for _ in 0..3 {
            browser.key("backspace", None, PLAIN).await;
        }
        browser.text("hello é🙂 ").await;
        browser.key("backspace", None, PLAIN).await;
        self.until(&mut browser, "the text", |seen| seen.text == "hello é🙂").await?;
        browser.key("left", None, PLAIN).await;
        browser.key("left", None, PLAIN).await;
        browser.text("ab").await;
        self.until(&mut browser, "the text in the middle", |seen| seen.text == "hello abé🙂").await?;
        browser.key("end", None, PLAIN).await;
        browser.text("👍🏽").await;
        self.until(&mut browser, "an emoji of two parts", |seen| seen.text == "hello abé🙂👍🏽").await?;
        browser.key("backspace", None, PLAIN).await;
        self.until(&mut browser, "the whole emoji deleted", |seen| seen.text == "hello abé🙂").await?;
        browser.text("\r\none\ntwo").await;
        self.until(&mut browser, "one line", |seen| seen.text == "hello abé🙂 one two").await?;
        Ok(String::new())
    }

    async fn copying(&mut self) -> Outcome {
        let mut browser = self.open().await?;
        self.empty_field(&mut browser).await?;
        browser.text("copy é me").await;
        browser.key("a", None, COMMAND).await;
        browser.key("c", None, COMMAND).await;
        browser.wait("the copied text", |browser| browser.copied() == Some("copy é me")).await?;
        self.until(&mut browser, "the text", |seen| seen.text == "copy é me").await?;
        browser.key("x", None, COMMAND).await;
        self.until(&mut browser, "a cut", |seen| seen.text.is_empty()).await?;
        let copies = browser.messages.iter().filter(|message| matches!(message, HostMessage::Clipboard { .. })).count();
        browser.wait("the cut text", |_| copies <= 2).await?;
        Ok(String::new())
    }

    async fn pasting(&mut self) -> Outcome {
        let mut browser = self.open().await?;
        self.empty_field(&mut browser).await?;
        browser.text("old").await;
        browser.key("a", None, COMMAND).await;
        browser.paste("pasted é").await;
        self.until(&mut browser, "the pasted text", |seen| seen.text == "pasted é").await?;
        browser.key("a", None, COMMAND).await;
        browser.paste("").await;
        browser.text(".").await;
        self.until(&mut browser, "an empty paste", |seen| seen.text == ".").await?;
        browser.watch(MOMENT).await;
        ensure!(browser.copied().is_none(), "a paste came back as a copy");
        Ok(String::new())
    }

    async fn keys_elsewhere(&mut self) -> Outcome {
        let mut browser = self.open().await?;
        browser.click(TARGET_PLACE, MouseButton::Left).await;
        let (keys, text) = (self.seen().keys, self.seen().text);
        browser.key("q", Some("q"), PLAIN).await;
        browser.key("left", None, PLAIN).await;
        let expected = keys + "qleft";
        self.until(&mut browser, "the keys", |seen| seen.keys == expected).await?;
        browser.text("lost").await;
        browser.watch(MOMENT).await;
        ensure!(self.seen().text == text, "text went into a field without focus");
        Ok(String::new())
    }

    async fn scrolling(&mut self) -> Outcome {
        let mut browser = self.open().await?;
        ensure!(self.seen().scrolled == 0., "the list starts at {}", self.seen().scrolled);
        for _ in 0..3 {
            browser.scroll(LIST_PLACE, -40., false).await;
        }
        self.until(&mut browser, "120 pixels", |seen| seen.scrolled == 120.).await?;
        ensure!(120. > ROW_HEIGHT, "row 0 is still visible");
        browser.scroll(LIST_PLACE, -2., true).await;
        self.until(&mut browser, "two lines", |seen| seen.scrolled > 140.).await?;
        let lines = self.seen().scrolled - 120.;
        browser.scroll(LIST_PLACE, 9999., false).await;
        self.until(&mut browser, "the top", |seen| seen.scrolled == 0.).await?;
        Ok(format!("two lines are {lines} pixels"))
    }

    async fn right_click(&mut self) -> Outcome {
        let mut browser = self.open().await?;
        let before = self.seen();
        browser.click(TARGET_PLACE, MouseButton::Right).await;
        self.until(&mut browser, "the right click", |seen| seen.right_clicks == before.right_clicks + 1).await?;
        ensure!(self.seen().clicks == before.clicks, "it was also a click");
        Ok(String::new())
    }

    async fn links(&mut self) -> Outcome {
        let mut browser = self.open().await?;
        for url in ["file:///etc/passwd", "javascript:alert(1)", "ssh://example.com", "https://example.com/second"] {
            self.links.send(url.into()).await.map_err(|error| error.to_string())?;
        }
        browser.wait("the second link", |browser| !browser.links().is_empty()).await?;
        browser.click(LINK_PLACE, MouseButton::Left).await;
        browser.wait("the link", |browser| browser.links().contains(&LINK)).await?;
        ensure!(browser.links() == ["https://example.com/second", LINK], "{:?}", browser.links());
        Ok(String::new())
    }

    async fn tap(&mut self) -> Outcome {
        let mut browser = self.open().await?;
        let before = self.seen();
        browser.touch(1, TouchPhase::Started, TARGET_PLACE.center()).await;
        sleep(Duration::from_millis(60)).await;
        browser.touch(1, TouchPhase::Ended, TARGET_PLACE.center()).await;
        self.until(&mut browser, "the tap", |seen| seen.clicks == before.clicks + 1).await?;
        browser.watch(MOMENT).await;
        ensure!(self.seen().right_clicks == before.right_clicks, "it was also a right click");
        ensure!(self.seen().clicks == before.clicks + 1, "it was more than one click");
        Ok(String::new())
    }

    async fn drag(&mut self) -> Outcome {
        let mut browser = self.open().await?;
        let start = self.seen();
        ensure!(start.scrolled == 0., "the list starts at {}", start.scrolled);
        let (x, y) = LIST_PLACE.center();
        let (steps, step) = (12, 12.);
        browser.touch(1, TouchPhase::Started, (x, y)).await;
        for moved in 1..=steps {
            browser.watch(Duration::from_millis(16)).await;
            browser.touch(1, TouchPhase::Moved, (x, y - moved as f32 * step)).await;
        }
        browser.touch(1, TouchPhase::Ended, (x, y - steps as f32 * step)).await;
        let lifted = Instant::now();
        let finger = steps as f32 * step;
        browser.watch(Duration::from_secs(4)).await;
        let end = self.seen().scrolled;
        ensure!(end > finger + 50., "the list moved {end} and the finger {finger}");
        let after: Vec<_> = browser.pictures.iter().filter(|picture| picture.at > lifted).collect();
        let lasted = after.last().map_or(Duration::ZERO, |picture| picture.at - lifted);
        ensure!(after.len() > 20, "only {} frames came after the finger lifted", after.len());
        ensure!(lasted < Duration::from_millis(3900), "the momentum does not end");
        ensure!(self.seen().clicks == start.clicks, "the drag was also a click");
        let frames = after.len();
        browser.scroll(LIST_PLACE, 9999., false).await;
        self.until(&mut browser, "the top", |seen| seen.scrolled == 0.).await?;
        Ok(format!("finger {finger}, list {end:.0} pixels; {frames} frames in {:.1} s after it lifted", lasted.as_secs_f32()))
    }

    async fn flick_and_tap(&mut self, browser: &mut Browser) {
        let (x, y) = LIST_PLACE.center();
        browser.touch(1, TouchPhase::Started, (x, y)).await;
        for moved in 1..=8 {
            browser.watch(Duration::from_millis(16)).await;
            browser.touch(1, TouchPhase::Moved, (x, y - moved as f32 * 20.)).await;
        }
        browser.touch(1, TouchPhase::Ended, (x, y - 160.)).await;
        browser.watch(Duration::from_millis(400)).await;
        browser.touch(2, TouchPhase::Started, TARGET_PLACE.center()).await;
        browser.watch(Duration::from_millis(60)).await;
        browser.touch(2, TouchPhase::Ended, TARGET_PLACE.center()).await;
    }

    async fn tap_after_flick(&mut self) -> Outcome {
        let mut browser = self.open().await?;
        let before = self.seen();
        self.flick_and_tap(&mut browser).await;
        browser.watch(MOMENT).await;
        let stopped = self.seen();
        ensure!(stopped.scrolled > 160., "the list moved only {}", stopped.scrolled);
        ensure!(stopped.clicks == before.clicks, "the tap that stops the list was also a click");
        browser.watch(MOMENT).await;
        ensure!(self.seen().scrolled == stopped.scrolled, "the tap did not stop the list");
        browser.scroll(LIST_PLACE, -99999., false).await;
        self.until(&mut browser, "the end of the list", |seen| seen.scrolled > 5000.).await?;
        self.flick_and_tap(&mut browser).await;
        self.until(&mut browser, "the tap at the end of the list", |seen| seen.clicks == before.clicks + 1).await?;
        browser.scroll(LIST_PLACE, 99999., false).await;
        self.until(&mut browser, "the top", |seen| seen.scrolled == 0.).await?;
        Ok(String::new())
    }

    async fn long_press(&mut self) -> Outcome {
        let mut browser = self.open().await?;
        let before = self.seen();
        browser.touch(7, TouchPhase::Started, TARGET_PLACE.center()).await;
        browser.watch(Duration::from_millis(500)).await;
        browser.touch(7, TouchPhase::Cancelled, TARGET_PLACE.center()).await;
        browser.click(TARGET_PLACE, MouseButton::Right).await;
        self.until(&mut browser, "the right click", |seen| seen.right_clicks == before.right_clicks + 1).await?;
        browser.touch(7, TouchPhase::Moved, TARGET_PLACE.center()).await;
        browser.touch(7, TouchPhase::Ended, TARGET_PLACE.center()).await;
        browser.watch(MOMENT).await;
        ensure!(self.seen().clicks == before.clicks, "it was also a click");
        Ok(String::new())
    }

    async fn tap_in_field(&mut self) -> Outcome {
        let mut browser = self.open().await?;
        browser.click(TARGET_PLACE, MouseButton::Left).await;
        browser.watch(MOMENT).await;
        ensure!(browser.caret().is_none(), "text input is on already");
        browser.acknowledges = false;
        browser.key("z", Some("z"), PLAIN).await;
        browser.watch(Duration::from_millis(100)).await;
        browser.touch(1, TouchPhase::Started, FIELD_PLACE.center()).await;
        browser.touch(1, TouchPhase::Ended, FIELD_PLACE.center()).await;
        let asked = Instant::now();
        browser.wait("text_input", |browser| browser.caret().is_some()).await?;
        let delay = asked.elapsed();
        ensure!(delay < Duration::from_millis(200), "text_input took {delay:?} while a frame was on its way");
        Ok(format!("after {:.1} ms", delay.as_secs_f32() * 1000.))
    }

    async fn resizing(&mut self) -> Outcome {
        let mut browser = self.open().await?;
        let (tiles, glyphs) = (browser.tiles.len(), browser.pictures[0].glyphs);
        browser.send(ClientMessage::Resize { width: 1200., height: 800., scale: 1. }).await;
        browser.wait("the new size", |browser| {
            browser.picture().is_some_and(|picture| {
                (picture.header.width, picture.header.height, picture.header.scale) == (1200., 800., 1.)
            })
        }).await?;
        ensure!(browser.tiles_removed >= tiles / 2, "only {} tiles were removed", browser.tiles_removed);
        let shown = browser.pictures[browser.pictures.len() - 1].glyphs;
        ensure!(shown == glyphs, "{shown} glyphs instead of {glyphs}");
        let frames = browser.pictures.len();
        browser.send(ClientMessage::Resize { width: 1200., height: 800., scale: 1. }).await;
        browser.wait("a forced frame", |browser| browser.pictures.len() == frames + 1).await?;
        Ok(format!("{} tiles removed, {} live", browser.tiles_removed, browser.tiles.len()))
    }

    async fn second_hello(&mut self) -> Outcome {
        let mut browser = self.open().await?;
        browser.watch(MOMENT).await;
        let (tiles, frames) = (browser.tiles.len(), browser.pictures.len());
        browser.tiles.clear();
        browser.messages.clear();
        browser.greet(PAGE).await;
        browser.wait("another frame", |browser| browser.pictures.len() == frames + 1).await?;
        browser.watch(MOMENT).await;
        ensure!(browser.tiles.len() == tiles, "{} of {tiles} tiles came again", browser.tiles.len());
        ensure!(browser.title().is_some(), "the title did not come again");
        ensure!(
            browser.messages.iter().any(|message| matches!(message, HostMessage::TextInput { .. })),
            "text_input did not come again"
        );
        Ok(String::new())
    }

    async fn unusable_messages(&mut self) -> Outcome {
        let mut browser = self.open().await?;
        let before = self.seen();
        for text in [
            "",
            "nonsense",
            "[]",
            r#"{"type":"nothing"}"#,
            r#"{"type":"text","seq":1}"#,
            r#"{"type":"mouse_move","seq":1,"x":1e300,"y":1,"pressed":null,"mods":{"control":false,"alt":false,"shift":false,"platform":false}}"#,
            r#"{"type":"resize","width":0,"height":0,"scale":1}"#,
            r#"{"type":"resize","width":1e300,"height":100,"scale":1}"#,
            r#"{"type":"resize","width":100,"height":100,"scale":-1}"#,
            r#"{"type":"resize","width":100000,"height":100000,"scale":8}"#,
            r#"{"type":"ack","frame":4000000000}"#,
        ] {
            browser.send_raw(Message::text(text)).await;
        }
        browser.send_raw(Message::binary(vec![3; 100])).await;
        browser.watch(MOMENT).await;
        let header = browser.pictures[browser.pictures.len() - 1].header;
        ensure!((header.width, header.height, header.scale) == (1000., 700., 2.), "the size changed");
        browser.click(TARGET_PLACE, MouseButton::Left).await;
        self.until(&mut browser, "a click after them", |seen| seen.clicks == before.clicks + 1).await?;
        ensure!(!browser.closed, "the connection was closed");
        let mut silent = Browser::join(self.port, &self.token).await?;
        silent.click(TARGET_PLACE, MouseButton::Left).await;
        silent.watch(MOMENT).await;
        ensure!(self.seen().clicks == before.clicks + 1, "a click before hello counted");
        ensure!(silent.pictures.is_empty(), "a frame came before hello");
        Ok(String::new())
    }

    async fn pacing(&mut self) -> Outcome {
        let mut mute = Browser::join(self.port, &self.token).await?;
        mute.acknowledges = false;
        mute.greet(PAGE).await;
        mute.watch(MOMENT).await;
        mute.click(TARGET_PLACE, MouseButton::Left).await;
        mute.watch(Duration::from_millis(1500)).await;
        ensure!(mute.pictures.len() == 1, "{} frames came before the first answer", mute.pictures.len());
        let mut browser = self.open().await?;
        browser.click(TARGET_PLACE, MouseButton::Left).await;
        for _ in 0..30 {
            browser.key("j", Some("j"), PLAIN).await;
            browser.watch(Duration::from_millis(20)).await;
        }
        browser.watch(MOMENT).await;
        browser.acknowledges = false;
        let (frames, keys) = (browser.pictures.len(), self.seen().keys);
        for _ in 0..50 {
            browser.key("k", Some("k"), PLAIN).await;
            browser.watch(Duration::from_millis(50)).await;
        }
        let unanswered = browser.pictures.len() - frames;
        ensure!((1..=MOST_UNANSWERED).contains(&unanswered), "{unanswered} frames were sent without an acknowledgement");
        let last = browser.last_seq();
        ensure!(browser.picture().is_some_and(|picture| picture.header.seq < last), "every input was drawn");
        browser.acknowledges = true;
        let frame = browser.pictures[browser.pictures.len() - 1].header.number;
        browser.send(ClientMessage::Ack { frame }).await;
        browser.wait("the newest picture", |browser| {
            browser.picture().is_some_and(|picture| picture.header.seq == last)
        }).await?;
        let more = browser.pictures.len() - frames - unanswered;
        ensure!(more == 1, "{more} frames came for the newest picture");
        ensure!(self.seen().keys == keys + &"k".repeat(50), "keys were lost");
        Ok(format!("{unanswered} frames without an acknowledgement in 2.5 s"))
    }

    async fn fast_input(&mut self) -> Outcome {
        let mut browser = self.open().await?;
        browser.click(TARGET_PLACE, MouseButton::Left).await;
        browser.watch(MOMENT).await;
        let frames = browser.pictures.len();
        browser.flood(LIST_PLACE, FAST_INPUTS).await;
        let drawn = browser.pictures.len() - frames;
        ensure!(drawn >= 2, "{drawn} frames while {FAST_INPUTS} inputs arrived");
        browser.click(TARGET_PLACE, MouseButton::Left).await;
        let last = browser.last_seq();
        browser.wait("the last input", |browser| browser.picture().is_some_and(|picture| picture.header.seq == last)).await?;
        Ok(format!("{drawn} frames while {FAST_INPUTS} inputs arrived"))
    }

    async fn repeats(&mut self) -> Outcome {
        let mut browser = self.open().await?;
        let (x, y) = TARGET_PLACE.center();
        browser.move_to((x, y), None).await;
        browser.wait("the hover colour", |browser| browser.picture().is_some_and(|picture| picture.shows_hover)).await?;
        browser.watch(MOMENT).await;
        let frames = browser.pictures.len();
        for step in 0..100 {
            browser.move_to((x + (step % 10) as f32, y), None).await;
            browser.watch(Duration::from_millis(4)).await;
        }
        browser.watch(MOMENT).await;
        ensure!(browser.pictures.len() == frames, "{} equal frames were sent", browser.pictures.len() - frames);
        browser.send(ClientMessage::Resize { width: 1000., height: 700., scale: 2. }).await;
        browser.wait("a forced frame", |browser| browser.pictures.len() == frames + 1).await?;
        let seq = browser.pictures[frames].header.seq;
        ensure!(seq == 0, "the forced frame names input {seq}, which changed nothing");
        Ok("100 moves without a visible change".into())
    }

    async fn replacement(&mut self) -> Outcome {
        let mut first = self.open().await?;
        let mut second = self.open().await?;
        first.wait("the end of the first connection", |browser| browser.closed).await?;
        let reason = first.farewell().ok_or("the first connection got no bye")?.to_owned();
        let clicks = self.seen().clicks;
        second.watch(MOMENT).await;
        ensure!(!second.closed && second.farewell().is_none(), "the second connection was closed too");
        second.click(TARGET_PLACE, MouseButton::Left).await;
        self.until(&mut second, "a click in the second", |seen| seen.clicks == clicks + 1).await?;
        Ok(reason)
    }

    async fn ten_connections(&mut self) -> Outcome {
        let mut counts = Vec::new();
        let mut slowest = Duration::ZERO;
        for connection in 1..=10 {
            let started = Instant::now();
            let mut browser = self.open().await?;
            slowest = slowest.max(started.elapsed());
            browser.watch(Duration::from_millis(50)).await;
            let picture = browser.pictures[0].clone();
            let live = self.atlas.tile_count();
            ensure!(browser.tiles.len() == live, "connection {connection} got {} of {live} tiles", browser.tiles.len());
            counts.push((live, picture.glyphs, picture.paths, picture.bytes));
            if connection % 2 == 0 {
                browser.close().await;
            }
        }
        ensure!(counts.iter().all(|count| *count == counts[0]), "they differ: {counts:?}");
        Ok(format!("{} live tiles each time; the slowest took {} ms", counts[0].0, slowest.as_millis()))
    }

    async fn released_input(&mut self) -> Outcome {
        let before = self.seen();
        let mut browser = self.open().await?;
        browser.move_to(TARGET_PLACE.center(), None).await;
        browser.press(TARGET_PLACE.center(), MouseButton::Left).await;
        self.until(&mut browser, "the pointer", |seen| seen.hovered).await?;
        browser.close().await;
        let mut browser = self.open().await?;
        self.until(&mut browser, "the end of hovering", |seen| !seen.hovered).await?;
        browser.move_to(TARGET_PLACE.center(), None).await;
        self.until(&mut browser, "the pointer again", |seen| seen.hovered).await?;
        let mut browser = self.open().await?;
        self.until(&mut browser, "the end of hovering after a replacement", |seen| !seen.hovered).await?;
        browser.release(TARGET_PLACE.center(), MouseButton::Left).await;
        browser.watch(MOMENT).await;
        ensure!(self.seen().clicks == before.clicks, "a press from the lost connection became a click");
        browser.click(TARGET_PLACE, MouseButton::Left).await;
        self.until(&mut browser, "a new click", |seen| seen.clicks == before.clicks + 1).await?;
        Ok(String::new())
    }

    async fn activity(&mut self) -> Outcome {
        for _ in 0..2 {
            let mut browser = self.open().await?;
            self.until(&mut browser, "an active window", |seen| seen.active).await?;
            browser.close().await;
            let closed = Instant::now();
            while self.seen().active {
                ensure!(closed.elapsed() < PATIENCE, "the window stays active without a browser");
                sleep(Duration::from_millis(10)).await;
            }
        }
        Ok(String::new())
    }

    fn start_second(&self, log: &Path) -> Result<Child, String> {
        let output = std::fs::File::create(log).map_err(anyhow_text)?;
        self.start_another(output.try_clone().map_err(anyhow_text)?.into(), output.into())
    }

    fn start_another(&self, output: Stdio, errors: Stdio) -> Result<Child, String> {
        let program = std::env::current_exe().map_err(anyhow_text)?;
        Command::new(program)
            .args(["--serve", "--port", &(self.port + 1).to_string(), "--client"])
            .arg(&self.dist)
            .env_remove(SHOTS_VARIABLE)
            .stdin(Stdio::null())
            .stdout(output)
            .stderr(errors)
            .spawn()
            .map_err(anyhow_text)
    }

    async fn closed_output(&mut self) -> Outcome {
        let mut process = self.start_another(Stdio::null(), Stdio::piped())?;
        let mut line = String::new();
        if let Some(errors) = process.stderr.take() {
            BufReader::new(errors).read_line(&mut line).map_err(anyhow_text)?;
        }
        let used = async {
            let (_, token) = line.trim_end().split_once("token=").ok_or("its first line has no token")?;
            let mut browser = Browser::open(self.port + 1, token, PAGE).await?;
            for _ in 0..2 {
                let frames = browser.pictures.len();
                browser.send_raw(Message::text("nonsense")).await;
                browser.send(ClientMessage::Resize { width: 0., height: 0., scale: 1. }).await;
                browser.wait("a frame after a warning", |browser| browser.pictures.len() > frames).await?;
            }
            Ok::<_, String>(browser)
        };
        let used = used.await;
        Command::new("/bin/kill").args(["-TERM", &process.id().to_string()]).status().map_err(anyhow_text)?;
        let status = ending(&mut process).await?;
        used?;
        ensure!(status.success(), "it ended with {status}");
        Ok(String::new())
    }

    async fn own_quit(&mut self) -> Outcome {
        let log = self.shots.join("own-quit.txt");
        let mut process = self.start_second(&log)?;
        let used = async {
            let token = written_token(&log).await?;
            let mut browser = Browser::open(self.port + 1, &token, PAGE).await?;
            browser.key("q", None, COMMAND).await;
            browser.wait("the end", |browser| browser.closed).await?;
            browser.farewell().map(str::to_owned).ok_or("the browser got no bye".to_owned())
        };
        let used = used.await;
        let status = ending(&mut process).await?;
        let reason = used?;
        ensure!(status.success(), "it ended with {status}");
        let written = std::fs::read_to_string(&log).map_err(anyhow_text)?;
        ensure!(written.matches(GOODBYE).count() == 1, "its quit handlers did not run once");
        Ok(format!("it ended with {reason:?}"))
    }

    async fn second_process(&mut self) -> Outcome {
        let log = self.shots.join("second-process.txt");
        let mut process = self.start_second(&log)?;
        let used = self.use_second_process(self.port + 1, &log).await;
        let asked = Command::new("/bin/kill").args(["-TERM", &process.id().to_string()]).status();
        let status = ending(&mut process).await?;
        let (mut browser, token) = used?;
        browser.wait("the end", |browser| browser.closed).await?;
        let reason = browser.farewell().ok_or("the browser got no bye")?;
        ensure!(asked.is_ok_and(|status| status.success()), "it could not be asked to stop");
        ensure!(status.success(), "it ended with {status}");
        let written = std::fs::read_to_string(&log).map_err(anyhow_text)?;
        ensure!(written.matches(GOODBYE).count() == 1, "its quit handlers did not run once");
        ensure!(written.matches(&token).count() == 1, "the token was written more than once");
        ensure!(token != self.token, "the two starts have the same token");
        for mark in [TYPED_MARK, PASTED_MARK, REFUSED_MARK] {
            ensure!(!written.contains(mark), "its output has {mark}");
        }
        ensure!(written.matches("could not be understood").count() == 2, "it did not log the unusable messages");
        Ok(format!("it ended with {reason:?}"))
    }

    async fn use_second_process(&self, port: u16, log: &Path) -> Result<(Browser, String), String> {
        let token = written_token(log).await?;
        let (host, origin) = (format!("127.0.0.1:{port}"), format!("http://127.0.0.1:{port}"));
        let headers = [("Host", host.as_str()), ("Origin", origin.as_str())];
        for path in ["/debug/shot", "/debug/result"] {
            let target = format!("{path}?{}", admission(port, &token, path).await?);
            let (status, _) = ask(port, &request("POST", &target, &headers, "{}")).await?;
            ensure!(status == 404, "HTTP {status} for {path} without {SHOTS_VARIABLE}");
        }
        let elsewhere = admission(self.port, &self.token, "/ws").await?;
        let (nonce, _) = challenge(port).await?;
        let first = page_proof(&self.token, "/ws", &nonce);
        for (what, query) in [
            ("a proof for the first process", elsewhere),
            ("a proof with the token of the first process", format!("nonce={nonce}&proof={first}")),
            ("a made-up proof", format!("nonce={nonce}&proof={REFUSED_MARK}")),
        ] {
            let (status, _) = ask(port, &socket_request(&format!("/ws?{query}"), &headers)).await?;
            ensure!(status == 401, "HTTP {status} for {what}");
        }
        let mut browser = Browser::open(port, &token, PAGE).await?;
        browser.click(FIELD_PLACE, MouseButton::Left).await;
        browser.wait("the caret", |browser| browser.caret().is_some()).await?;
        browser.text(TYPED_MARK).await;
        for character in TYPED_MARK.chars() {
            browser.key(&character.to_string(), Some(&character.to_string()), PLAIN).await;
        }
        browser.paste(PASTED_MARK).await;
        browser.key("a", None, COMMAND).await;
        browser.key("c", None, COMMAND).await;
        let expected = format!("{TYPED_MARK}{TYPED_MARK}{PASTED_MARK}");
        browser.wait("the copied text", |browser| browser.copied() == Some(&expected)).await?;
        browser.send_raw(Message::text(format!(r#"{{"type":"text","seq":"{REFUSED_MARK}","text":"{TYPED_MARK}"}}"#))).await;
        browser.send_raw(Message::text(format!(r#"{{"type":"{REFUSED_MARK}"}}"#))).await;
        browser.watch(MOMENT).await;
        Ok((browser, token))
    }
}
