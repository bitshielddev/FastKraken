use std::collections::HashMap;
use std::time::Duration;

use fk_remote_protocol::{
    BatchKind, Binary, ClientMessage, FrameHeader, HostMessage, LARGEST_MESSAGE, Modifiers, MouseButton, TextureKind,
    TouchPhase, decode, frame_seq, host_proof, page_proof, unpack,
};
use futures::{SinkExt, StreamExt};
use gpui::{Hsla, rgb};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::time::{Instant, timeout, timeout_at};
use tokio_tungstenite::tungstenite::http::Request;
use tokio_tungstenite::tungstenite::{Error, Message, protocol::WebSocketConfig};
use tokio_tungstenite::{WebSocketStream, client_async_with_config};

use crate::self_test::check_batch;
use crate::view::{HOVER_COLOR, Place};

pub const PATIENCE: Duration = Duration::from_secs(5);

pub const PAGE_NUMBER: &str = "00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff";

const GLANCE: Duration = Duration::from_millis(10);

pub const PLAIN: Modifiers = Modifiers { control: false, alt: false, shift: false, platform: false };
pub const COMMAND: Modifiers = Modifiers { platform: true, ..PLAIN };

#[derive(Clone, Debug)]
pub struct Picture {
    pub header: FrameHeader,
    pub at: Instant,
    pub bytes: usize,
    pub glyphs: u32,
    pub paths: u32,
    pub shows_hover: bool,
}

#[derive(Clone, Copy)]
pub struct Page {
    pub width: f32,
    pub height: f32,
    pub scale: f32,
    pub mac: bool,
}

pub const PAGE: Page = Page { width: 1000., height: 700., scale: 2., mac: true };

pub struct Browser {
    socket: WebSocketStream<TcpStream>,
    seq: u32,
    pub tiles: HashMap<u32, TextureKind>,
    pub tiles_announced: usize,
    pub tiles_removed: usize,
    pub tile_bytes: usize,
    pub pictures: Vec<Picture>,
    pub messages: Vec<HostMessage>,
    pub acknowledges: bool,
    pub closed: bool,
    pub problem: Option<String>,
}

fn is_complete(answer: &str) -> bool {
    let Some((head, body)) = answer.split_once("\r\n\r\n") else { return false };
    let length = head.to_lowercase().split("content-length: ").nth(1).and_then(|rest| rest.lines().next()?.parse().ok());
    head.starts_with("HTTP/1.1 101") || length.is_some_and(|length: usize| body.len() >= length)
}

pub async fn ask(port: u16, request: &str) -> Result<(u16, String), String> {
    let exchange = async {
        let mut connection = TcpStream::connect(("127.0.0.1", port)).await?;
        connection.write_all(request.as_bytes()).await?;
        let mut answer = Vec::new();
        let mut part = [0; 4096];
        loop {
            let count = connection.read(&mut part).await?;
            answer.extend_from_slice(&part[..count]);
            if count == 0 || is_complete(&String::from_utf8_lossy(&answer)) {
                return std::io::Result::Ok(String::from_utf8_lossy(&answer).into_owned());
            }
        }
    };
    let answer = match timeout(PATIENCE, exchange).await {
        Err(_) => return Err("no answer".into()),
        Ok(answer) => answer.map_err(|error| error.to_string())?,
    };
    let status = answer.split(' ').nth(1).and_then(|status| status.parse().ok());
    Ok((status.ok_or("the answer is not HTTP")?, answer))
}

pub async fn challenge(port: u16) -> Result<(String, String), String> {
    let request = format!(
        "POST /challenge?page={PAGE_NUMBER} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: http://127.0.0.1:{port}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
    );
    let (status, answer) = ask(port, &request).await?;
    let words: Vec<&str> = answer.split_once("\r\n\r\n").map(|(_, body)| body.split('"').collect()).unwrap_or_default();
    match words[..] {
        [_, "nonce", _, nonce, _, "proof", _, proof, _] => Ok((nonce.into(), proof.into())),
        _ => Err(format!("HTTP {status} for a challenge")),
    }
}

pub async fn admission(port: u16, token: &str, path: &str) -> Result<String, String> {
    let (nonce, proof) = challenge(port).await?;
    if proof != host_proof(token, PAGE_NUMBER, &nonce) {
        return Err("the host does not know the token".into());
    }
    Ok(format!("nonce={nonce}&proof={}", page_proof(token, path, &nonce)))
}

impl Browser {
    pub async fn join(port: u16, token: &str) -> Result<Self, String> {
        let address = format!("127.0.0.1:{port}");
        let admission = admission(port, token, "/ws").await?;
        let request = Request::builder()
            .uri(format!("ws://{address}/ws?{admission}"))
            .header("Host", &address)
            .header("Origin", format!("http://{address}"))
            .header("Connection", "Upgrade")
            .header("Upgrade", "websocket")
            .header("Sec-WebSocket-Version", "13")
            .header("Sec-WebSocket-Key", "dGhlIHNhbXBsZSBub25jZQ==")
            .body(())
            .map_err(|error| error.to_string())?;
        let stream = TcpStream::connect(&address).await.map_err(|error| error.to_string())?;
        stream.set_nodelay(true).ok();
        let config = WebSocketConfig::default()
            .max_message_size(Some(LARGEST_MESSAGE))
            .max_frame_size(Some(LARGEST_MESSAGE));
        match timeout(PATIENCE, client_async_with_config(request, stream, Some(config))).await {
            Ok(Ok((socket, _))) => Ok(Self {
                socket,
                seq: 0,
                tiles: HashMap::new(),
                tiles_announced: 0,
                tiles_removed: 0,
                tile_bytes: 0,
                pictures: Vec::new(),
                messages: Vec::new(),
                acknowledges: true,
                closed: false,
                problem: None,
            }),
            Ok(Err(Error::Http(answer))) => Err(format!("HTTP {}", answer.status())),
            Ok(Err(error)) => Err(error.to_string()),
            Err(_) => Err("no answer to the WebSocket request".into()),
        }
    }

    pub async fn open(port: u16, token: &str, page: Page) -> Result<Self, String> {
        let mut browser = Self::join(port, token).await?;
        browser.greet(page).await;
        browser.wait("a first frame", |browser| !browser.pictures.is_empty()).await?;
        Ok(browser)
    }

    pub async fn greet(&mut self, page: Page) {
        let Page { width, height, scale, mac } = page;
        self.send(ClientMessage::Hello { width, height, scale, mac, touch: false }).await;
    }

    pub async fn send(&mut self, message: ClientMessage) {
        self.send_raw(Message::text(message.to_json())).await;
    }

    pub async fn send_raw(&mut self, message: Message) {
        if self.socket.send(message).await.is_err() {
            self.closed = true;
        }
    }

    pub async fn close(mut self) {
        self.socket.close(None).await.ok();
    }

    pub fn last_seq(&self) -> u32 {
        self.seq
    }

    fn next_seq(&mut self) -> u32 {
        self.seq += 1;
        self.seq
    }

    pub async fn move_to(&mut self, (x, y): (f32, f32), pressed: Option<MouseButton>) {
        let seq = self.next_seq();
        self.send(ClientMessage::MouseMove { seq, x, y, pressed, mods: PLAIN }).await;
    }

    pub async fn press(&mut self, (x, y): (f32, f32), button: MouseButton) {
        let seq = self.next_seq();
        self.send(ClientMessage::MouseDown { seq, x, y, button, clicks: 1, mods: PLAIN }).await;
    }

    pub async fn release(&mut self, (x, y): (f32, f32), button: MouseButton) {
        let seq = self.next_seq();
        self.send(ClientMessage::MouseUp { seq, x, y, button, clicks: 1, mods: PLAIN }).await;
    }

    pub async fn click(&mut self, place: Place, button: MouseButton) {
        self.move_to(place.center(), None).await;
        self.press(place.center(), button).await;
        self.release(place.center(), button).await;
    }

    pub async fn leave(&mut self) {
        let seq = self.next_seq();
        self.send(ClientMessage::MouseLeave { seq }).await;
    }

    pub async fn key(&mut self, key: &str, key_char: Option<&str>, mods: Modifiers) {
        let seq = self.next_seq();
        let key_char = key_char.map(str::to_owned);
        self.send(ClientMessage::KeyDown { seq, key: key.into(), key_char, held: false, mods }).await;
        let seq = self.next_seq();
        self.send(ClientMessage::KeyUp { seq, key: key.into(), mods }).await;
    }

    pub async fn scroll(&mut self, place: Place, dy: f32, lines: bool) {
        let seq = self.next_seq();
        let (x, y) = place.center();
        self.send(ClientMessage::Scroll { seq, x, y, dx: 0., dy, lines, mods: PLAIN }).await;
    }

    pub async fn flood(&mut self, place: Place, count: u32) {
        let (x, y) = place.center();
        for turn in 0..count {
            self.seq += 1;
            let dy = if turn % 400 < 200 { -30. } else { 30. };
            let message = ClientMessage::Scroll { seq: self.seq, x, y, dx: 0., dy, lines: false, mods: PLAIN };
            if self.socket.feed(Message::text(message.to_json())).await.is_err() {
                self.closed = true;
            }
            if turn % 200 == 0 {
                self.watch(Duration::ZERO).await;
            }
        }
        self.socket.flush().await.ok();
    }

    pub async fn touch(&mut self, id: u64, phase: TouchPhase, (x, y): (f32, f32)) {
        let seq = self.next_seq();
        self.send(ClientMessage::Touch { seq, id, phase, x, y }).await;
    }

    pub async fn text(&mut self, text: &str) {
        let seq = self.next_seq();
        self.send(ClientMessage::Text { seq, text: text.into() }).await;
    }

    pub async fn paste(&mut self, text: &str) {
        let seq = self.next_seq();
        self.send(ClientMessage::Paste { seq, text: text.into() }).await;
    }

    pub async fn watch(&mut self, time: Duration) {
        let end = Instant::now() + time;
        while !self.closed && self.read(end).await {}
        if self.closed {
            tokio::time::sleep_until(end).await;
        }
    }

    pub async fn wait(&mut self, what: &str, done: impl Fn(&Self) -> bool) -> Result<(), String> {
        let end = Instant::now() + PATIENCE;
        while !done(self) {
            if let Some(problem) = &self.problem {
                return Err(problem.clone());
            }
            if Instant::now() >= end {
                return Err(format!("{what} did not come"));
            }
            if self.closed {
                tokio::time::sleep(GLANCE).await;
            } else {
                self.read(Instant::now() + GLANCE).await;
            }
        }
        self.problem.clone().map_or(Ok(()), Err)
    }

    async fn read(&mut self, end: Instant) -> bool {
        match timeout_at(end, self.socket.next()).await {
            Err(_) => return false,
            Ok(None | Some(Err(_))) => self.closed = true,
            Ok(Some(Ok(Message::Binary(bytes)))) => {
                if let Err(problem) = self.accept(&bytes) {
                    self.problem.get_or_insert(problem);
                }
                if let (true, Some(_), Some(picture)) = (self.acknowledges, frame_seq(&bytes), self.pictures.last()) {
                    let frame = picture.header.number;
                    self.send(ClientMessage::Ack { frame }).await;
                }
            }
            Ok(Some(Ok(Message::Text(text)))) => match HostMessage::from_json(&text) {
                Ok(message) => self.messages.push(message),
                Err(error) => {
                    self.problem.get_or_insert(format!("a message from the host is not understood: {error}"));
                }
            },
            Ok(Some(Ok(_))) => {}
        }
        true
    }

    fn accept(&mut self, bytes: &[u8]) -> Result<(), String> {
        let message = unpack(bytes).map_err(|error| error.to_string())?;
        match decode(&message).map_err(|error| error.to_string())? {
            Binary::Tile(tile) => {
                self.tiles_announced += 1;
                self.tile_bytes += bytes.len();
                if self.tiles.insert(tile.id, tile.kind).is_some() {
                    return Err(format!("tile {} was sent twice", tile.id));
                }
            }
            Binary::RemoveTile(id) => {
                self.tiles_removed += 1;
                self.tiles.remove(&id).ok_or_else(|| format!("tile {id} was removed but never sent"))?;
            }
            Binary::Frame(frame) => {
                let expected = self.pictures.last().map_or(1, |picture| picture.header.number + 1);
                if frame.header.number != expected {
                    return Err(format!("frame {} came instead of frame {expected}", frame.header.number));
                }
                let count = |kind: BatchKind| {
                    frame.batches.iter().filter(|batch| batch.kind == kind).map(|batch| batch.count).sum()
                };
                let hover = Hsla::from(rgb(HOVER_COLOR));
                let hover: Vec<u8> = [hover.h, hover.s, hover.l, hover.a].map(f32::to_le_bytes).concat();
                self.pictures.push(Picture {
                    header: frame.header,
                    at: Instant::now(),
                    bytes: bytes.len(),
                    glyphs: count(BatchKind::MonochromeSprite),
                    paths: count(BatchKind::Path),
                    shows_hover: frame.batches.iter().any(|batch| {
                        batch.kind == BatchKind::Quad && batch.payload.windows(hover.len()).any(|bytes| bytes == hover)
                    }),
                });
                for batch in &frame.batches {
                    check_batch(batch, &self.tiles)?;
                }
            }
        }
        Ok(())
    }

    pub fn picture(&self) -> Option<&Picture> {
        self.pictures.last()
    }

    pub fn cursor(&self) -> Option<&str> {
        self.messages.iter().rev().find_map(|message| match message {
            HostMessage::Cursor { style } => Some(style.as_str()),
            _ => None,
        })
    }

    pub fn title(&self) -> Option<&str> {
        self.messages.iter().rev().find_map(|message| match message {
            HostMessage::Title { text } => Some(text.as_str()),
            _ => None,
        })
    }

    pub fn copied(&self) -> Option<&str> {
        self.messages.iter().rev().find_map(|message| match message {
            HostMessage::Clipboard { text } => Some(text.as_str()),
            _ => None,
        })
    }

    pub fn links(&self) -> Vec<&str> {
        let link = |message| match message {
            &HostMessage::OpenUrl { ref url } => Some(url.as_str()),
            _ => None,
        };
        self.messages.iter().filter_map(link).collect()
    }

    pub fn caret(&self) -> Option<Place> {
        let last = self.messages.iter().rev().find(|message| matches!(message, HostMessage::TextInput { .. }));
        match last {
            Some(&HostMessage::TextInput { active: true, x, y, width, height }) => Some(Place { x, y, width, height }),
            _ => None,
        }
    }

    pub fn farewell(&self) -> Option<&str> {
        match self.messages.last() {
            Some(HostMessage::Bye { reason }) => Some(reason),
            _ => None,
        }
    }
}
