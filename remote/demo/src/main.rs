mod options;
mod self_test;
mod view;

use std::cell::Cell;
use std::rc::Rc;

use fk_remote_host::platform::{Frames, RemotePlatform};
use fk_remote_host::sink::{Outgoing, Sink};
use fk_remote_protocol::{Binary, decode};
use gpui::{App, Application, QuitMode};
use options::{Mode, USAGE};

#[derive(Default)]
struct Printer {
    tiles: Cell<usize>,
    removed: Cell<usize>,
}

impl Sink for Printer {
    fn send(&self, message: Outgoing) {
        let Outgoing::Binary(bytes) = message else { return };
        match decode(&bytes) {
            Ok(Binary::Tile(_)) => self.tiles.set(self.tiles.get() + 1),
            Ok(Binary::RemoveTile(_)) => self.removed.set(self.removed.get() + 1),
            Ok(Binary::Frame(frame)) => println!(
                "frame {}: {} batches in {} bytes, {} new tiles, {} removed",
                frame.header.number,
                frame.batches.len(),
                bytes.len(),
                self.tiles.take(),
                self.removed.take()
            ),
            Err(error) => eprintln!("invalid message: {error}"),
        }
    }
}

fn main() {
    let options = options::parse(std::env::args().skip(1)).unwrap_or_else(|problem| {
        eprintln!("{problem}\n{USAGE}");
        std::process::exit(2);
    });
    match options.mode {
        Mode::Help => println!("{USAGE}"),
        Mode::Print => {
            let platform = Rc::new(RemotePlatform::new(Rc::new(Printer::default()), Frames::Ticking));
            Application::with_platform(platform).run(|cx: &mut App| view::open(cx).detach());
        }
        Mode::SelfTest => self_test::run(),
        Mode::Native => gpui_platform::application()
            .with_quit_mode(QuitMode::LastWindowClosed)
            .run(|cx: &mut App| {
                view::open(cx).detach();
                cx.activate(true);
            }),
        Mode::Probe | Mode::Serve => {
            let client = options.client.map(|folder| folder.display().to_string()).unwrap_or_default();
            eprintln!("Not built yet: port {} and client folder {client:?} are ignored.", options.port);
            std::process::exit(1);
        }
    }
}
