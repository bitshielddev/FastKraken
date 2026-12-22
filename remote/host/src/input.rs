use std::collections::HashMap;

use fk_remote_protocol::{self as protocol, ClientMessage};
use gpui::{
    Capslock, KeyDownEvent, KeyUpEvent, Keystroke, Modifiers, ModifiersChangedEvent, MouseButton,
    MouseDownEvent, MouseExitEvent, MouseMoveEvent, MouseUpEvent, Pixels, PlatformInput, Point,
    ScrollDelta, ScrollEvent, ScrollSource, TouchEvent, TouchId, TouchPhase, point, px,
};

const OUTSIDE: Point<Pixels> = Point { x: px(-1.), y: px(-1.) };
const FARTHEST: f32 = 100_000.;

#[derive(Default)]
pub struct Held {
    position: Point<Pixels>,
    pressed: Option<MouseButton>,
    modifiers: Modifiers,
    touches: HashMap<u64, (TouchId, Point<Pixels>)>,
    next_touch: u64,
}

pub fn modifiers(mods: protocol::Modifiers) -> Modifiers {
    Modifiers { control: mods.control, alt: mods.alt, shift: mods.shift, platform: mods.platform, function: false }
}

fn button(button: protocol::MouseButton) -> MouseButton {
    match button {
        protocol::MouseButton::Left => MouseButton::Left,
        protocol::MouseButton::Right => MouseButton::Right,
        protocol::MouseButton::Middle => MouseButton::Middle,
    }
}

pub fn is_sound(message: &ClientMessage) -> bool {
    let numbers = match message {
        ClientMessage::MouseMove { x, y, .. }
        | ClientMessage::MouseDown { x, y, .. }
        | ClientMessage::MouseUp { x, y, .. }
        | ClientMessage::Touch { x, y, .. } => [*x, *y, 0., 0.],
        ClientMessage::Scroll { x, y, dx, dy, .. } => [*x, *y, *dx, *dy],
        _ => return true,
    };
    numbers.iter().all(|number| number.abs() <= FARTHEST)
}

pub fn typed_text(mods: protocol::Modifiers, key_char: Option<&str>, mac: bool) -> Option<String> {
    let inserts = if mac {
        !mods.platform && !mods.control
    } else {
        !(mods.control || mods.alt || mods.platform) || (mods.control && mods.alt)
    };
    key_char.filter(|text| inserts && !text.is_empty()).map(str::to_owned)
}

pub fn paste_shortcut() -> [PlatformInput; 2] {
    let keystroke = Keystroke { modifiers: Modifiers::command(), key: "v".into(), key_char: None };
    [
        PlatformInput::KeyDown(KeyDownEvent {
            keystroke: keystroke.clone(),
            is_held: false,
            prefer_character_input: false,
        }),
        PlatformInput::KeyUp(KeyUpEvent { keystroke }),
    ]
}

impl Held {
    pub fn translate(&mut self, message: ClientMessage) -> Option<PlatformInput> {
        Some(match message {
            ClientMessage::MouseMove { x, y, pressed, mods, .. } => {
                self.position = point(px(x), px(y));
                self.pressed = pressed.map(button);
                PlatformInput::MouseMove(MouseMoveEvent {
                    position: self.position,
                    pressed_button: self.pressed,
                    modifiers: modifiers(mods),
                })
            }
            ClientMessage::MouseDown { x, y, button: pressed, clicks, mods, .. } => {
                self.position = point(px(x), px(y));
                self.pressed = Some(button(pressed));
                PlatformInput::MouseDown(MouseDownEvent {
                    button: button(pressed),
                    position: self.position,
                    modifiers: modifiers(mods),
                    click_count: clicks.max(1) as usize,
                    first_mouse: false,
                })
            }
            ClientMessage::MouseUp { x, y, button: released, clicks, mods, .. } => {
                self.position = point(px(x), px(y));
                self.pressed = None;
                PlatformInput::MouseUp(MouseUpEvent {
                    button: button(released),
                    position: self.position,
                    modifiers: modifiers(mods),
                    click_count: clicks.max(1) as usize,
                })
            }
            ClientMessage::MouseLeave { .. } => PlatformInput::MouseExited(MouseExitEvent {
                position: self.position,
                pressed_button: self.pressed,
                modifiers: self.modifiers,
            }),
            ClientMessage::Scroll { x, y, dx, dy, lines, mods, .. } => {
                self.position = point(px(x), px(y));
                PlatformInput::Scroll(ScrollEvent {
                    position: self.position,
                    delta: if lines { ScrollDelta::Lines(point(dx, dy)) } else { ScrollDelta::Pixels(point(px(dx), px(dy))) },
                    modifiers: modifiers(mods),
                    touch_phase: TouchPhase::Moved,
                    source: ScrollSource::Pointer,
                })
            }
            ClientMessage::KeyDown { key, key_char, held, mods, .. } => PlatformInput::KeyDown(KeyDownEvent {
                keystroke: Keystroke { modifiers: modifiers(mods), key, key_char },
                is_held: held,
                prefer_character_input: false,
            }),
            ClientMessage::KeyUp { key, mods, .. } => PlatformInput::KeyUp(KeyUpEvent {
                keystroke: Keystroke { modifiers: modifiers(mods), key, key_char: None },
            }),
            ClientMessage::Modifiers { mods, .. } => {
                self.modifiers = modifiers(mods);
                PlatformInput::ModifiersChanged(ModifiersChangedEvent {
                    modifiers: self.modifiers,
                    capslock: Capslock::default(),
                })
            }
            ClientMessage::Touch { id, phase, x, y, .. } => self.touch(id, phase, point(px(x), px(y)))?,
            ClientMessage::Hello { .. }
            | ClientMessage::Resize { .. }
            | ClientMessage::Ack { .. }
            | ClientMessage::Text { .. }
            | ClientMessage::Paste { .. } => return None,
        })
    }

    fn touch(&mut self, id: u64, phase: protocol::TouchPhase, position: Point<Pixels>) -> Option<PlatformInput> {
        let (touch, phase) = match phase {
            protocol::TouchPhase::Started if self.touches.contains_key(&id) => return None,
            protocol::TouchPhase::Started => {
                self.next_touch += 1;
                let touch = TouchId(self.next_touch);
                self.touches.insert(id, (touch, position));
                (touch, TouchPhase::Started)
            }
            protocol::TouchPhase::Moved => {
                let held = self.touches.get_mut(&id)?;
                held.1 = position;
                (held.0, TouchPhase::Moved)
            }
            protocol::TouchPhase::Ended => (self.touches.remove(&id)?.0, TouchPhase::Ended),
            protocol::TouchPhase::Cancelled => (self.touches.remove(&id)?.0, TouchPhase::Cancelled),
        };
        self.position = position;
        Some(touch_event(touch, phase, position))
    }

    pub fn stop_momentum(&mut self) -> [PlatformInput; 2] {
        self.next_touch += 1;
        [TouchPhase::Started, TouchPhase::Cancelled].map(|phase| touch_event(TouchId(self.next_touch), phase, OUTSIDE))
    }

    pub fn release(&mut self) -> Vec<PlatformInput> {
        let mut events: Vec<_> = self
            .touches
            .drain()
            .map(|(_, (touch, position))| touch_event(touch, TouchPhase::Cancelled, position))
            .collect();
        if let Some(button) = self.pressed.take() {
            events.push(PlatformInput::MouseUp(MouseUpEvent {
                button,
                position: OUTSIDE,
                modifiers: Modifiers::default(),
                click_count: 1,
            }));
        }
        self.modifiers = Modifiers::default();
        self.position = OUTSIDE;
        events.push(PlatformInput::MouseMove(MouseMoveEvent {
            position: OUTSIDE,
            pressed_button: None,
            modifiers: self.modifiers,
        }));
        events.push(PlatformInput::ModifiersChanged(ModifiersChangedEvent {
            modifiers: self.modifiers,
            capslock: Capslock::default(),
        }));
        events.push(PlatformInput::MouseExited(MouseExitEvent {
            position: OUTSIDE,
            pressed_button: None,
            modifiers: self.modifiers,
        }));
        events
    }
}

fn touch_event(id: TouchId, phase: TouchPhase, position: Point<Pixels>) -> PlatformInput {
    PlatformInput::Touch(TouchEvent { id, phase, position, predicted_position: None, force: None })
}

#[cfg(test)]
mod tests {
    use super::*;

    const NONE: protocol::Modifiers =
        protocol::Modifiers { control: false, alt: false, shift: false, platform: false };
    const SHIFT: protocol::Modifiers = protocol::Modifiers { shift: true, ..NONE };
    const ALT: protocol::Modifiers = protocol::Modifiers { alt: true, ..NONE };
    const CONTROL: protocol::Modifiers = protocol::Modifiers { control: true, ..NONE };
    const PLATFORM: protocol::Modifiers = protocol::Modifiers { platform: true, ..NONE };
    const ALT_GRAPH: protocol::Modifiers = protocol::Modifiers { control: true, ..ALT };

    #[test]
    fn keys_type_text_as_they_do_on_the_browsers_own_system() {
        for (mods, mac, other) in [
            (NONE, true, true),
            (SHIFT, true, true),
            (ALT, true, false),
            (CONTROL, false, false),
            (PLATFORM, false, false),
            (ALT_GRAPH, false, true),
        ] {
            assert_eq!(typed_text(mods, Some("x"), true).is_some(), mac, "{mods:?}");
            assert_eq!(typed_text(mods, Some("x"), false).is_some(), other, "{mods:?}");
        }
        assert_eq!(typed_text(NONE, None, true), None);
        assert_eq!(typed_text(SHIFT, Some("É"), false).as_deref(), Some("É"));
    }

    #[test]
    fn numbers_that_are_not_finite_are_refused() {
        let read = |json: &str| ClientMessage::from_json(json).unwrap();
        assert!(is_sound(&read(r#"{"type":"touch","seq":1,"id":1,"phase":"moved","x":1,"y":2}"#)));
        assert!(!is_sound(&read(r#"{"type":"touch","seq":1,"id":1,"phase":"moved","x":1e300,"y":2}"#)));
        assert!(!is_sound(&read(r#"{"type":"touch","seq":1,"id":1,"phase":"moved","x":1,"y":-1e6}"#)));
        let scroll = r#"{"type":"scroll","seq":1,"x":1,"y":1,"dx":0,"dy":DY,"lines":false,"mods":{"control":false,"alt":false,"shift":false,"platform":false}}"#;
        assert!(is_sound(&read(&scroll.replace("DY", "-4.5"))));
        assert!(!is_sound(&read(&scroll.replace("DY", "-1e300"))));
    }

    fn touch(held: &mut Held, id: u64, phase: protocol::TouchPhase, y: f32) -> Option<(u64, TouchPhase, Point<Pixels>)> {
        match held.translate(ClientMessage::Touch { seq: 1, id, phase, x: 1., y }) {
            Some(PlatformInput::Touch(event)) => Some((event.id.0, event.phase, event.position)),
            None => None,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_touch_number_used_again_after_a_reload_is_a_new_touch() {
        let mut held = Held::default();
        let at = |y: f32| point(px(1.), px(y));
        assert_eq!(touch(&mut held, 1, protocol::TouchPhase::Moved, 5.), None);
        assert_eq!(touch(&mut held, 1, protocol::TouchPhase::Started, 5.), Some((1, TouchPhase::Started, at(5.))));
        assert_eq!(touch(&mut held, 1, protocol::TouchPhase::Moved, 6.), Some((1, TouchPhase::Moved, at(6.))));
        let released = held.release();
        assert!(matches!(&released[0], PlatformInput::Touch(event)
            if event.phase == TouchPhase::Cancelled && event.id == TouchId(1) && event.position == at(6.)));
        assert_eq!(touch(&mut held, 1, protocol::TouchPhase::Ended, 6.), None);
        assert_eq!(touch(&mut held, 1, protocol::TouchPhase::Started, 7.), Some((2, TouchPhase::Started, at(7.))));
        assert_eq!(touch(&mut held, 1, protocol::TouchPhase::Ended, 7.), Some((2, TouchPhase::Ended, at(7.))));
    }

    #[test]
    fn a_touch_starts_only_once() {
        let mut held = Held::default();
        let at = |y: f32| point(px(1.), px(y));
        assert_eq!(touch(&mut held, 1, protocol::TouchPhase::Started, 5.), Some((1, TouchPhase::Started, at(5.))));
        assert_eq!(touch(&mut held, 1, protocol::TouchPhase::Started, 9.), None);
        assert_eq!(touch(&mut held, 1, protocol::TouchPhase::Ended, 6.), Some((1, TouchPhase::Ended, at(6.))));
        assert_eq!(touch(&mut held, 1, protocol::TouchPhase::Started, 7.), Some((2, TouchPhase::Started, at(7.))));
    }

    #[test]
    fn every_input_keeps_its_details() {
        let mut held = Held::default();
        let mut translate = |json: &str| {
            let mods = r#""mods":{"control":false,"alt":true,"shift":false,"platform":true}"#;
            let message = ClientMessage::from_json(&json.replace("MODS", mods)).unwrap();
            held.translate(message)
        };
        let (at, mods) = (point(px(3.), px(4.)), Modifiers { alt: true, platform: true, ..Default::default() });
        assert!(matches!(
            translate(r#"{"type":"mouse_move","seq":1,"x":3,"y":4,"pressed":"middle",MODS}"#),
            Some(PlatformInput::MouseMove(event))
                if event.position == at && event.pressed_button == Some(MouseButton::Middle) && event.modifiers == mods
        ));
        assert!(matches!(
            translate(r#"{"type":"mouse_down","seq":1,"x":3,"y":4,"button":"right","clicks":2,MODS}"#),
            Some(PlatformInput::MouseDown(event))
                if event.position == at && event.button == MouseButton::Right && event.click_count == 2 && event.modifiers == mods
        ));
        assert!(matches!(
            translate(r#"{"type":"mouse_leave","seq":1}"#),
            Some(PlatformInput::MouseExited(event))
                if event.position == at && event.pressed_button == Some(MouseButton::Right)
        ));
        assert!(matches!(
            translate(r#"{"type":"mouse_up","seq":1,"x":3,"y":4,"button":"right","clicks":3,MODS}"#),
            Some(PlatformInput::MouseUp(event))
                if event.position == at && event.button == MouseButton::Right && event.click_count == 3 && event.modifiers == mods
        ));
        assert!(matches!(
            translate(r#"{"type":"scroll","seq":1,"x":3,"y":4,"dx":1,"dy":-2,"lines":false,MODS}"#),
            Some(PlatformInput::Scroll(ScrollEvent { position, delta: ScrollDelta::Pixels(delta), modifiers, .. }))
                if position == at && delta == point(px(1.), px(-2.)) && modifiers == mods
        ));
        assert!(matches!(
            translate(r#"{"type":"scroll","seq":1,"x":3,"y":4,"dx":1,"dy":-2,"lines":true,MODS}"#),
            Some(PlatformInput::Scroll(ScrollEvent { delta: ScrollDelta::Lines(delta), .. })) if delta == point(1., -2.)
        ));
        assert!(matches!(
            translate(r#"{"type":"key_down","seq":1,"key":"left","key_char":null,"held":true,MODS}"#),
            Some(PlatformInput::KeyDown(event))
                if event.is_held && event.keystroke == Keystroke { modifiers: mods, key: "left".into(), key_char: None }
        ));
        assert!(matches!(
            translate(r#"{"type":"key_up","seq":1,"key":"left",MODS}"#),
            Some(PlatformInput::KeyUp(event)) if event.keystroke.key == "left" && event.keystroke.modifiers == mods
        ));
        assert!(matches!(
            translate(r#"{"type":"modifiers","seq":1,MODS}"#),
            Some(PlatformInput::ModifiersChanged(event)) if event.modifiers == mods
        ));
        for json in [
            r#"{"type":"text","seq":1,"text":"a"}"#,
            r#"{"type":"paste","seq":1,"text":"a"}"#,
            r#"{"type":"ack","frame":1}"#,
        ] {
            assert!(translate(json).is_none(), "{json}");
        }
    }

    #[test]
    fn a_held_button_is_released_outside_the_window() {
        let mut held = Held::default();
        held.translate(ClientMessage::MouseDown {
            seq: 1,
            x: 10.,
            y: 10.,
            button: protocol::MouseButton::Left,
            clicks: 1,
            mods: SHIFT,
        });
        let released = held.release();
        assert!(matches!(&released[0], PlatformInput::MouseUp(event)
            if event.position == OUTSIDE && event.button == MouseButton::Left && event.modifiers == Modifiers::default()));
        assert!(!held.release().iter().any(|event| matches!(event, PlatformInput::MouseUp(_))));
    }
}
