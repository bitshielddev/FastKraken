use std::cell::RefCell;
use std::collections::HashMap;
use std::mem::{offset_of, size_of};
use std::rc::Rc;
use std::time::Instant;

use fk_remote_host::platform::RemotePlatform;
use fk_remote_host::session::{Session, TICK};
use fk_remote_host::sink::{Outgoing, Sink};
use fk_remote_protocol::{
    Batch, BatchKind, Binary, ClientMessage, Frame, Modifiers, MouseButton, TextureKind, decode,
    unpack,
};
use gpui::{App, Application, AtlasTile, MonochromeSprite, PolychromeSprite, Quad, Shadow, Underline};

use crate::view;

const TICKS: usize = 30;
const EXPECTED_FRAMES: usize = 5;
const FIRST_SIZE: (f32, f32, f32) = (view::WIDTH, view::HEIGHT, 2.);
const SECOND_SIZE: (f32, f32, f32) = (1000., 700., 1.);

#[derive(Default)]
struct Collected(RefCell<Vec<Vec<u8>>>);

impl Sink for Collected {
    fn send(&self, message: Outgoing) {
        if let Outgoing::Binary(bytes) = message
            && let Ok(message) = unpack(&bytes)
        {
            self.0.borrow_mut().push(message.into_owned());
        }
    }
}

impl Collected {
    fn last_frame(&self) -> Option<u32> {
        match decode(self.0.borrow().last()?) {
            Ok(Binary::Frame(frame)) => Some(frame.header.number),
            _ => None,
        }
    }
}

pub fn run() {
    let collected = Rc::new(Collected::default());
    let platform = Rc::new(RemotePlatform::new());
    let session = platform.session();
    Application::with_platform(platform).run(move |cx: &mut App| {
        let opened = view::open(cx, Default::default());
        let timer = cx.background_executor().clone();
        cx.foreground_executor()
            .spawn(async move {
                opened.await;
                if session.window().is_none() {
                    println!("FAIL: the remote window was not opened");
                    std::process::exit(1);
                }
                session.connect(0, collected.clone());
                session.receive(0, crate::first_size(), Instant::now());
                for tick in 1..=TICKS {
                    timer.timer(TICK).await;
                    if tick == 20 {
                        session.force();
                    }
                    session.tick(Instant::now());
                    if let Some(frame) = collected.last_frame() {
                        session.receive(0, ClientMessage::Ack { frame }, Instant::now());
                    }
                    act(&session, tick);
                }
                let result = check(&collected.0.borrow());
                match &result {
                    Ok(summary) => println!("{summary}\nPASS"),
                    Err(problem) => println!("FAIL: {problem}"),
                }
                std::process::exit(result.is_err() as i32);
            })
            .detach();
    });
}

fn act(session: &Session, tick: usize) {
    let (x, y) = view::TARGET_PLACE.center();
    let mods = Modifiers::default();
    let button = MouseButton::Left;
    let send = |message| session.receive(0, message, Instant::now());
    match tick {
        5 => {
            send(ClientMessage::MouseMove { seq: 1, x, y, pressed: None, mods });
            send(ClientMessage::MouseDown { seq: 2, x, y, button, clicks: 1, mods });
            send(ClientMessage::MouseUp { seq: 3, x, y, button, clicks: 1, mods });
        }
        10 => {
            send(ClientMessage::KeyDown { seq: 4, key: "a".into(), key_char: Some("a".into()), held: false, mods });
        }
        15 => send(ClientMessage::Resize { width: SECOND_SIZE.0, height: SECOND_SIZE.1, scale: SECOND_SIZE.2 }),
        _ => {}
    }
}

fn check(messages: &[Vec<u8>]) -> Result<String, String> {
    let mut live = HashMap::new();
    let mut last_tile = 0;
    let mut announced = 0;
    let mut removed_after_first_size = 0;
    let mut frames = Vec::new();
    for (index, message) in messages.iter().enumerate() {
        match decode(message).map_err(|error| format!("message {index}: {error}"))? {
            Binary::Tile(tile) => {
                if tile.id <= last_tile {
                    return Err(format!("tile {} came after tile {last_tile}", tile.id));
                }
                last_tile = tile.id;
                announced += 1;
                live.insert(tile.id, tile.kind);
            }
            Binary::RemoveTile(id) => {
                live.remove(&id).ok_or_else(|| format!("tile {id} was removed but is not known"))?;
                if frames.len() == 3 {
                    removed_after_first_size += 1;
                }
            }
            Binary::Frame(frame) => {
                check_frame(&frame, frames.len(), &live)?;
                frames.push(count(&frame));
            }
        }
    }
    if frames.len() != EXPECTED_FRAMES {
        return Err(format!("{} frames instead of {EXPECTED_FRAMES}", frames.len()));
    }
    if removed_after_first_size == 0 {
        return Err("no tile was removed after the scale changed".into());
    }
    let glyphs = |frame: usize| frames[frame].get(&BatchKind::MonochromeSprite).copied().unwrap_or(0);
    if glyphs(2) != glyphs(1) + 1 {
        return Err(format!("the typed letter is missing: {} glyphs, then {}", glyphs(1), glyphs(2)));
    }
    let bytes: usize = messages.iter().map(Vec::len).sum();
    Ok(format!(
        "{} frames, {announced} tiles announced, {removed_after_first_size} removed after the scale changed, {} live, {bytes} bytes",
        frames.len(),
        live.len()
    ))
}

fn check_frame(frame: &Frame, before: usize, live: &HashMap<u32, TextureKind>) -> Result<(), String> {
    let number = frame.header.number;
    if number as usize != before + 1 {
        return Err(format!("frame {number} came after {before} frames"));
    }
    let size = (frame.header.width, frame.header.height, frame.header.scale);
    let expected = if before < 3 { FIRST_SIZE } else { SECOND_SIZE };
    if size != expected {
        return Err(format!("frame {number} is {size:?} instead of {expected:?}"));
    }
    for batch in &frame.batches {
        check_batch(batch, live).map_err(|problem| format!("frame {number}: {problem}"))?;
    }
    let counts = count(frame);
    for kind in [
        BatchKind::Shadow,
        BatchKind::Quad,
        BatchKind::Path,
        BatchKind::Underline,
        BatchKind::MonochromeSprite,
        BatchKind::PolychromeSprite,
    ] {
        if !counts.contains_key(&kind) {
            return Err(format!("frame {number} has no {kind:?}"));
        }
    }
    Ok(())
}

pub fn check_batch(batch: &Batch, live: &HashMap<u32, TextureKind>) -> Result<(), String> {
    let (size, sprite) = match batch.kind {
        BatchKind::Shadow => (size_of::<Shadow>(), None),
        BatchKind::Quad => (size_of::<Quad>(), None),
        BatchKind::Underline => (size_of::<Underline>(), None),
        BatchKind::MonochromeSprite => (
            size_of::<MonochromeSprite>(),
            Some((offset_of!(MonochromeSprite, tile), TextureKind::Monochrome)),
        ),
        BatchKind::PolychromeSprite => (
            size_of::<PolychromeSprite>(),
            Some((offset_of!(PolychromeSprite, tile), TextureKind::Polychrome)),
        ),
        BatchKind::Path => {
            let paths = batch.paths().map_err(|error| error.to_string())?;
            let empty = paths.iter().any(|path| path.curve_count == 0);
            return if empty { Err("a path has no curves".into()) } else { Ok(()) };
        }
    };
    if batch.payload.len() != batch.count as usize * size {
        return Err(format!("{} {:?} in {} bytes", batch.count, batch.kind, batch.payload.len()));
    }
    let Some((tile_at, kind)) = sprite else { return Ok(()) };
    let id_at = tile_at + offset_of!(AtlasTile, tile_id);
    for sprite in batch.payload.chunks_exact(size) {
        let id = u32::from_le_bytes([sprite[id_at], sprite[id_at + 1], sprite[id_at + 2], sprite[id_at + 3]]);
        match live.get(&id) {
            None => return Err(format!("a sprite uses tile {id}, which the browser would not have")),
            Some(found) if *found != kind => return Err(format!("a {kind:?} sprite uses {found:?} tile {id}")),
            Some(_) => {}
        }
    }
    Ok(())
}

fn count(frame: &Frame) -> HashMap<BatchKind, u32> {
    let mut counts = HashMap::new();
    for batch in &frame.batches {
        *counts.entry(batch.kind).or_default() += batch.count;
    }
    counts
}

#[cfg(test)]
mod tests {
    use fk_remote_protocol::{
        FrameEncoder, FrameHeader, SIZES, Tile, append_path, encode_remove_tile, encode_tile,
    };

    use super::*;

    fn tile(id: u32, kind: TextureKind) -> Vec<u8> {
        encode_tile(&Tile { id, kind, is_image: false, width: 1, height: 1, pixels: &[7; 4][..kind.bytes_per_pixel()] })
    }

    fn sprites(size: usize, tile_at: usize, ids: &[u32]) -> Vec<u8> {
        let mut bytes = vec![0; size * ids.len()];
        for (index, id) in ids.iter().enumerate() {
            let at = index * size + tile_at + offset_of!(AtlasTile, tile_id);
            bytes[at..at + 4].copy_from_slice(&id.to_le_bytes());
        }
        bytes
    }

    fn frame(number: u32, mono: &[u32], poly: u32) -> Vec<u8> {
        frame_with_path(number, mono, poly, 3)
    }

    fn frame_with_path(number: u32, mono: &[u32], poly: u32, curves: usize) -> Vec<u8> {
        let (width, height, scale) = if number <= 3 { FIRST_SIZE } else { SECOND_SIZE };
        let mut frame = FrameEncoder::new(FrameHeader { number, seq: 0, width, height, scale });
        frame.batch(BatchKind::Shadow, 1, &[0; size_of::<Shadow>()]);
        frame.batch(BatchKind::Quad, 1, &[0; size_of::<Quad>()]);
        frame.batch(BatchKind::Underline, 1, &[0; size_of::<Underline>()]);
        let mut path = Vec::new();
        append_path(&mut path, &[0; SIZES.path_paint as usize], &vec![0; SIZES.path_curve as usize * curves]);
        frame.batch(BatchKind::Path, 1, &path);
        let bytes = sprites(size_of::<MonochromeSprite>(), offset_of!(MonochromeSprite, tile), mono);
        frame.batch(BatchKind::MonochromeSprite, mono.len(), &bytes);
        let bytes = sprites(size_of::<PolychromeSprite>(), offset_of!(PolychromeSprite, tile), &[poly]);
        frame.batch(BatchKind::PolychromeSprite, 1, &bytes);
        frame.finish()
    }

    fn good() -> Vec<Vec<u8>> {
        vec![
            tile(1, TextureKind::Monochrome),
            tile(2, TextureKind::Polychrome),
            frame(1, &[1], 2),
            frame(2, &[1], 2),
            frame(3, &[1, 1], 2),
            encode_remove_tile(1),
            tile(3, TextureKind::Monochrome),
            frame(4, &[3, 3], 2),
            frame(5, &[3, 3], 2),
        ]
    }

    #[test]
    fn a_complete_series_passes() {
        assert_eq!(check(&good()).map(|_| ()), Ok(()));
    }

    #[test]
    fn incomplete_series_fail() {
        let failing = |change: &dyn Fn(&mut Vec<Vec<u8>>), expected: &str| {
            let mut messages = good();
            change(&mut messages);
            let problem = check(&messages).unwrap_err();
            assert!(problem.contains(expected), "{problem}");
        };
        failing(&|messages| drop(messages.remove(0)), "tile 1, which the browser would not have");
        failing(&|messages| messages[7] = frame(4, &[1, 1], 2), "tile 1, which the browser would not have");
        failing(&|messages| messages[1] = tile(2, TextureKind::Monochrome), "Polychrome sprite uses Monochrome");
        failing(&|messages| messages[1] = tile(1, TextureKind::Polychrome), "tile 1 came after tile 1");
        failing(&|messages| messages[5] = encode_remove_tile(9), "tile 9 was removed");
        failing(&|messages| drop(messages.remove(5)), "no tile was removed");
        failing(&|messages| drop(messages.remove(3)), "frame 3 came after 1 frames");
        failing(&|messages| drop(messages.pop()), "4 frames instead of 5");
        failing(&|messages| messages[4] = frame(3, &[1], 2), "the typed letter is missing");
        failing(&|messages| messages[8] = frame_with_path(5, &[3, 3], 2, 0), "a path has no curves");
        failing(&|messages| messages[2].truncate(60), "message 2");
    }
}
