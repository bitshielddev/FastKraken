mod browser;
mod field;
mod options;
mod probe;
mod self_test;
mod view;

use std::cell::Cell;
use std::ffi::OsString;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Instant;

use fk_remote_host::platform::RemotePlatform;
use fk_remote_host::server::{self, SHOTS_VARIABLE, Server};
use fk_remote_host::session::TICK;
use fk_remote_host::sink::{Outgoing, Sink};
use fk_remote_protocol::{Binary, ClientMessage, decode, unpack};
use gpui::{App, Application, QuitMode};
use options::{Mode, USAGE};

#[derive(Default)]
struct Printer {
    tiles: Cell<usize>,
    removed: Cell<usize>,
    last: Cell<Option<u32>>,
}

impl Sink for Printer {
    fn send(&self, message: Outgoing) {
        let Outgoing::Binary(bytes) = message else { return };
        match decode(&unpack(&bytes).unwrap_or_default()) {
            Ok(Binary::Tile(_)) => self.tiles.set(self.tiles.get() + 1),
            Ok(Binary::RemoveTile(_)) => self.removed.set(self.removed.get() + 1),
            Ok(Binary::Frame(frame)) => {
                self.last.set(Some(frame.header.number));
                println!(
                    "frame {}: {} batches in {} bytes, {} new tiles, {} removed",
                    frame.header.number,
                    frame.batches.len(),
                    bytes.len(),
                    self.tiles.take(),
                    self.removed.take()
                );
            }
            Err(error) => eprintln!("invalid message: {error}"),
        }
    }
}

fn first_size() -> ClientMessage {
    ClientMessage::Hello { width: view::WIDTH, height: view::HEIGHT, scale: 2., mac: true, touch: false }
}

fn print_frames() {
    let platform = Rc::new(RemotePlatform::new());
    let session = platform.session();
    Application::with_platform(platform).run(move |cx: &mut App| {
        let opened = view::open(cx, Default::default());
        let timer = cx.background_executor().clone();
        cx.foreground_executor()
            .spawn(async move {
                opened.await;
                let printer = Rc::new(Printer::default());
                session.connect(0, printer.clone());
                session.receive(0, first_size(), Instant::now());
                loop {
                    session.tick(Instant::now());
                    if let Some(frame) = printer.last.take() {
                        session.receive(0, ClientMessage::Ack { frame }, Instant::now());
                    }
                    timer.timer(TICK).await;
                }
            })
            .detach();
    });
}

fn serve(port: u16, client: PathBuf, shots: Option<OsString>) {
    let options = server::Options { port, client, shots: shots.map(PathBuf::from) };
    let server = Server::start(options).unwrap_or_else(|error| {
        eprintln!("{error:#}");
        std::process::exit(1);
    });
    server.announce();
    Application::with_platform(Rc::new(RemotePlatform::serving(server)))
        .run(|cx: &mut App| view::open(cx, Default::default()).detach());
}

fn main() {
    let options = options::parse(std::env::args().skip(1)).unwrap_or_else(|problem| {
        eprintln!("{problem}\n{USAGE}");
        std::process::exit(2);
    });
    match options.mode {
        Mode::Help => println!("{USAGE}"),
        Mode::Print => print_frames(),
        Mode::SelfTest => self_test::run(),
        Mode::Native => gpui_platform::application()
            .with_quit_mode(QuitMode::LastWindowClosed)
            .run(|cx: &mut App| {
                view::open(cx, Default::default()).detach();
                cx.activate(true);
            }),
        Mode::Serve => serve(options.port, options.client.unwrap_or_default(), std::env::var_os(SHOTS_VARIABLE)),
        Mode::Probe => probe::run(options.port, options.client),
    }
}
