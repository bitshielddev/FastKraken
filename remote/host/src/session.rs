use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

use fk_remote_protocol::{ClientMessage, FrameHeader, HostMessage, PROTOCOL, TouchPhase, pack_frame};
use gpui::{Bounds, ClipboardItem, CursorStyle, Scene, point, px, size};

use crate::encode::{encode_frame, sizes};
use crate::guard::is_web_link;
use crate::input::{self, Held};
use crate::notes::note;
use crate::pacing::Pacing;
use crate::sink::{Outgoing, Sink};
use crate::window::Shared;

pub const TICK: Duration = Duration::from_micros(16_667);
const UNATTENDED_TICK: Duration = Duration::from_millis(250);
const LEAST_BETWEEN_FRAMES: Duration = Duration::from_millis(8);
const LONGEST_WITHOUT_ASKING: Duration = Duration::from_secs(1);

const LONGEST_SIDE: f32 = 16384.;
const SCALES: std::ops::RangeInclusive<f32> = 0.2..=8.;

struct Link {
    id: u64,
    sink: Rc<dyn Sink>,
    mac: Option<bool>,
    pacing: Pacing,
    needs_every_tile: bool,
    text_input: Option<HostMessage>,
}

impl Link {
    fn send(&self, message: HostMessage) {
        self.sink.send(Outgoing::Text(message));
    }

    fn draw(&self, frame: &[u8]) {
        self.sink.send(Outgoing::Binary(pack_frame(frame)));
    }

    fn close(&self, reason: &str) {
        self.send(HostMessage::Bye { reason: reason.into() });
        self.sink.send(Outgoing::Close);
    }
}

#[derive(Default)]
pub struct Session {
    window: RefCell<Option<Rc<Shared>>>,
    link: RefCell<Option<Link>>,
    held: RefCell<Held>,
    clipboard: RefCell<Option<ClipboardItem>>,
    cursor: Cell<Option<&'static str>>,
    title: RefCell<Option<String>>,
    skipped: RefCell<Vec<&'static str>>,
    text_input_may_have_changed: Cell<bool>,
    asked_at: Cell<Option<Instant>>,
    drawn_at: Cell<Option<Instant>>,
    still: Cell<bool>,
}

pub fn cursor_name(style: CursorStyle) -> &'static str {
    match style {
        CursorStyle::IBeam => "text",
        CursorStyle::PointingHand => "pointer",
        CursorStyle::OpenHand => "grab",
        CursorStyle::ClosedHand => "grabbing",
        CursorStyle::Crosshair => "crosshair",
        CursorStyle::ResizeLeftRight => "ew-resize",
        CursorStyle::ResizeUpDown => "ns-resize",
        CursorStyle::ResizeColumn => "col-resize",
        CursorStyle::ResizeRow => "row-resize",
        CursorStyle::OperationNotAllowed => "not-allowed",
        _ => "default",
    }
}

fn since(moment: &Cell<Option<Instant>>, now: Instant) -> Duration {
    moment.get().map_or(Duration::MAX, |moment| now.saturating_duration_since(moment))
}

fn is_usable(width: f32, height: f32, scale: f32) -> bool {
    let fits = |side: f32| side >= 1. && side * scale <= LONGEST_SIDE;
    SCALES.contains(&scale) && fits(width) && fits(height)
}

impl Session {
    pub fn open(&self, window: Rc<Shared>) {
        *self.window.borrow_mut() = Some(window);
    }

    pub fn window(&self) -> Option<Rc<Shared>> {
        self.window.borrow().clone()
    }

    pub fn is_attended(&self) -> bool {
        self.link.borrow().as_ref().is_some_and(|link| link.mac.is_some())
    }

    pub fn connect(&self, id: u64, sink: Rc<dyn Sink>) {
        self.release_input();
        let link = Link { id, sink, mac: None, pacing: Pacing::default(), needs_every_tile: true, text_input: None };
        link.send(HostMessage::Hello { protocol: PROTOCOL, gpui: fk_remote_protocol::GPUI.into(), sizes: sizes() });
        if let Some(replaced) = self.link.replace(Some(link)) {
            replaced.close("Another browser window has connected.");
        }
    }

    pub fn disconnect(&self, id: u64) {
        if self.is_current(id) {
            self.link.take();
            self.release_input();
            if let Some(window) = self.window() {
                window.set_active(false);
            }
        }
    }

    pub fn leave(&self, reason: &str) {
        if let Some(link) = self.link.take() {
            link.close(reason);
        }
    }

    pub fn force(&self) {
        if let Some(link) = &mut *self.link.borrow_mut() {
            link.pacing.force();
        }
    }

    fn is_current(&self, id: u64) -> bool {
        self.link.borrow().as_ref().is_some_and(|link| link.id == id)
    }

    fn release_input(&self) {
        let events = self.held.borrow_mut().release();
        if let Some(window) = self.window() {
            for event in events {
                window.input(event);
            }
        }
    }

    fn send(&self, message: HostMessage) {
        if let Some(link) = self.link.borrow().as_ref().filter(|link| link.mac.is_some()) {
            link.send(message);
        }
    }

    pub fn receive(&self, id: u64, message: ClientMessage, now: Instant) {
        if !self.is_current(id) {
            return;
        }
        let name = message.name();
        match message {
            ClientMessage::Hello { width, height, scale, mac, .. } => {
                if let Some(link) = &mut *self.link.borrow_mut() {
                    link.mac = Some(mac);
                    link.needs_every_tile = true;
                    link.text_input = None;
                }
                self.fit(name, width, height, scale);
                if let Some(window) = self.window() {
                    window.set_active(true);
                }
                self.text_input_may_have_changed.set(true);
                if let Some(style) = self.cursor.get() {
                    self.send(HostMessage::Cursor { style: style.into() });
                }
                if let Some(text) = self.title.borrow().clone() {
                    self.send(HostMessage::Title { text });
                }
            }
            _ if !self.is_attended() => note!("remote: {name} came before hello and is ignored"),
            ClientMessage::Resize { width, height, scale } => self.fit(name, width, height, scale),
            ClientMessage::Ack { frame } => {
                if let Some(link) = &mut *self.link.borrow_mut()
                    && let Some(frame) = link.pacing.acknowledge(frame, now)
                {
                    link.draw(&frame);
                }
            }
            message if input::is_sound(&message) => {
                let seq = message.seq();
                self.pass_on(message);
                self.text_input_may_have_changed.set(true);
                if let (Some(link), Some(seq)) = (&mut *self.link.borrow_mut(), seq) {
                    link.pacing.handled(seq);
                }
            }
            _ => note!("remote: {name} has an unusable number and is ignored"),
        }
    }

    fn fit(&self, name: &str, width: f32, height: f32, scale: f32) {
        self.force();
        if !is_usable(width, height, scale) {
            note!("remote: {name} has an unusable size and the window keeps its own");
        } else if let Some(window) = self.window() {
            window.resize(size(px(width), px(height)), scale);
        }
    }

    fn pass_on(&self, message: ClientMessage) {
        let Some(window) = self.window() else { return };
        let mut typed = None;
        match &message {
            ClientMessage::Text { text, .. } => window.insert(text),
            ClientMessage::Paste { text, .. } => {
                *self.clipboard.borrow_mut() = Some(ClipboardItem::new_string(text.clone()));
                for event in input::paste_shortcut() {
                    window.input(event);
                }
            }
            ClientMessage::KeyDown { mods, key_char, .. } => {
                let mac = self.link.borrow().as_ref().and_then(|link| link.mac).unwrap_or(true);
                typed = input::typed_text(*mods, key_char.as_deref(), mac);
            }
            _ => {}
        }
        if self.still.get() && matches!(message, ClientMessage::Touch { phase: TouchPhase::Started, .. }) {
            let events = self.held.borrow_mut().stop_momentum();
            for event in events {
                window.input(event);
            }
        }
        let event = self.held.borrow_mut().translate(message);
        let result = event.and_then(|event| window.input(event));
        if let Some(text) = typed
            && result.is_some_and(|result| result.propagate)
        {
            window.insert(&text);
        }
    }

    pub fn tick(&self, now: Instant) {
        let mut force = false;
        if let Some(link) = &mut *self.link.borrow_mut()
            && link.mac.is_some()
        {
            if let Some(frame) = link.pacing.release(now) {
                link.draw(&frame);
            }
            if !link.pacing.is_clear() && since(&self.asked_at, now) < LONGEST_WITHOUT_ASKING {
                return;
            }
            force = link.pacing.is_forced();
        }
        self.asked_at.set(Some(now));
        let Some(window) = self.window() else { return };
        self.still.set(true);
        window.request_frame(force);
        if let Some(link) = &mut *self.link.borrow_mut() {
            link.pacing.settle();
        }
        self.report_text_input(&window, true);
    }

    pub fn next_tick_in(&self, now: Instant) -> Duration {
        let link = self.link.borrow();
        let asked = since(&self.asked_at, now);
        let Some(link) = link.as_ref().filter(|link| link.mac.is_some()) else {
            return UNATTENDED_TICK.saturating_sub(asked);
        };
        if !link.pacing.is_clear() {
            return LONGEST_WITHOUT_ASKING.saturating_sub(asked);
        }
        let idle = TICK.saturating_sub(asked);
        if link.pacing.is_urgent() {
            idle.min(LEAST_BETWEEN_FRAMES.saturating_sub(since(&self.drawn_at, now)))
        } else {
            idle
        }
    }

    pub fn advance(&self, now: Instant) {
        if let Some(window) = self.window() {
            self.report_text_input(&window, false);
        }
        if self.next_tick_in(now).is_zero() {
            self.tick(now);
        }
    }

    pub fn present(&self, scene: &Scene, window: &Shared) {
        let mut link = self.link.borrow_mut();
        let Some(link) = link.as_mut().filter(|link| link.mac.is_some()) else {
            window.atlas.forget_changes();
            return;
        };
        let tiles = if std::mem::take(&mut link.needs_every_tile) {
            window.atlas.every_message()
        } else {
            window.atlas.take_messages()
        };
        for tile in tiles {
            link.sink.send(Outgoing::Binary(tile));
        }
        let (size, scale) = window.size();
        let header =
            FrameHeader { number: 0, seq: 0, width: size.width.into(), height: size.height.into(), scale };
        let encoded = encode_frame(scene, header);
        for (kind, count) in encoded.skipped {
            let mut skipped = self.skipped.borrow_mut();
            if !skipped.contains(&kind) {
                skipped.push(kind);
                note!("remote: {count} {kind} primitives cannot be sent and are left out");
            }
        }
        let now = Instant::now();
        self.drawn_at.set(Some(now));
        if link.pacing.changes(&encoded.bytes) {
            self.still.set(false);
        }
        if let Some(frame) = link.pacing.offer(encoded.bytes, now) {
            link.draw(&frame);
        }
        self.text_input_may_have_changed.set(true);
    }

    fn report_text_input(&self, window: &Shared, is_drawn: bool) {
        if !self.is_attended() || !self.text_input_may_have_changed.replace(false) {
            return;
        }
        let known = match self.link.borrow().as_ref().and_then(|link| link.text_input.as_ref()) {
            Some(&HostMessage::TextInput { active: true, x, y, width, height }) if !is_drawn => {
                Some(Bounds::new(point(px(x), px(y)), size(px(width), px(height))))
            }
            _ => None,
        };
        let caret = window.with_input_handler(|handler| {
            if !handler.query_accepts_focused_text_input() {
                return None;
            }
            let caret = handler.ime_candidate_bounds();
            if caret.is_none() && known.is_some() {
                self.text_input_may_have_changed.set(true);
            }
            Some(caret.or(known).or_else(|| handler.element_bounds()).unwrap_or_default())
        });
        let caret = caret.flatten();
        let Bounds { origin, size } = caret.unwrap_or_default();
        let message = HostMessage::TextInput {
            active: caret.is_some(),
            x: origin.x.into(),
            y: origin.y.into(),
            width: size.width.into(),
            height: size.height.into(),
        };
        let mut link = self.link.borrow_mut();
        if let Some(link) = link.as_mut().filter(|link| link.text_input.as_ref() != Some(&message)) {
            link.send(message.clone());
            link.text_input = Some(message);
        }
    }

    pub fn caret_may_have_moved(&self) {
        self.text_input_may_have_changed.set(true);
    }

    pub fn set_cursor(&self, style: CursorStyle) {
        let name = cursor_name(style);
        if self.cursor.replace(Some(name)) != Some(name) {
            self.send(HostMessage::Cursor { style: name.into() });
        }
    }

    pub fn set_title(&self, title: &str) {
        if self.title.replace(Some(title.to_owned())).as_deref() != Some(title) {
            self.send(HostMessage::Title { text: title.to_owned() });
        }
    }

    pub fn title(&self) -> String {
        self.title.borrow().clone().unwrap_or_default()
    }

    pub fn open_url(&self, url: &str) {
        if is_web_link(url) {
            self.send(HostMessage::OpenUrl { url: url.to_owned() });
        } else {
            note!("remote: a link that is not http or https was not opened");
        }
    }

    pub fn read_clipboard(&self) -> Option<ClipboardItem> {
        self.clipboard.borrow().clone()
    }

    pub fn write_clipboard(&self, item: ClipboardItem) {
        let text = item.text().filter(|text| !text.is_empty());
        *self.clipboard.borrow_mut() = Some(item);
        if let Some(text) = text {
            self.send(HostMessage::Clipboard { text });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unusable_sizes_are_refused() {
        assert!(is_usable(1440., 860., 2.));
        assert!(is_usable(860., 1910., 1.2576));
        assert!(is_usable(16384., 1., 1.));
        for (width, height, scale) in [
            (0., 860., 2.),
            (1440., 0., 2.),
            (-1., 860., 2.),
            (1440., 860., 0.),
            (1440., 860., -1.),
            (1440., 860., 9.),
            (f32::NAN, 860., 2.),
            (1440., f32::INFINITY, 2.),
            (1440., 860., f32::NAN),
            (10000., 860., 2.),
        ] {
            assert!(!is_usable(width, height, scale), "{width} x {height} at {scale}");
        }
    }
}
