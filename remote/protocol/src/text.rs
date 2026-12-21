use serde::{Deserialize, Serialize};

pub const PROTOCOL: u32 = 1;

pub const SIZES: Sizes = Sizes {
    quad: 160,
    shadow: 112,
    underline: 64,
    mono: 112,
    poly: 96,
    path_curve: 40,
    path_paint: 112,
};

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Sizes {
    pub quad: u32,
    pub shadow: u32,
    pub underline: u32,
    pub mono: u32,
    pub poly: u32,
    pub path_curve: u32,
    pub path_paint: u32,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum HostMessage {
    Hello { protocol: u32, gpui: String, sizes: Sizes },
    Cursor { style: String },
    Title { text: String },
    Clipboard { text: String },
    OpenUrl { url: String },
    TextInput { active: bool, x: f32, y: f32, width: f32, height: f32 },
    Bye { reason: String },
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct Modifiers {
    pub control: bool,
    pub alt: bool,
    pub shift: bool,
    pub platform: bool,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MouseButton {
    Left,
    Right,
    Middle,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TouchPhase {
    Started,
    Moved,
    Ended,
    Cancelled,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ClientMessage {
    Hello { width: f32, height: f32, scale: f32, mac: bool, touch: bool },
    Resize { width: f32, height: f32, scale: f32 },
    Ack { frame: u32 },
    MouseMove { seq: u32, x: f32, y: f32, pressed: Option<MouseButton>, mods: Modifiers },
    MouseDown { seq: u32, x: f32, y: f32, button: MouseButton, clicks: u32, mods: Modifiers },
    MouseUp { seq: u32, x: f32, y: f32, button: MouseButton, clicks: u32, mods: Modifiers },
    MouseLeave { seq: u32 },
    Scroll { seq: u32, x: f32, y: f32, dx: f32, dy: f32, lines: bool, mods: Modifiers },
    KeyDown { seq: u32, key: String, key_char: Option<String>, held: bool, mods: Modifiers },
    KeyUp { seq: u32, key: String, mods: Modifiers },
    Modifiers { seq: u32, mods: Modifiers },
    Touch { seq: u32, id: u64, phase: TouchPhase, x: f32, y: f32 },
    Text { seq: u32, text: String },
    Paste { seq: u32, text: String },
}

impl HostMessage {
    pub fn to_json(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }

    pub fn from_json(json: &str) -> serde_json::Result<Self> {
        serde_json::from_str(json)
    }
}

impl ClientMessage {
    pub fn to_json(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }

    pub fn from_json(json: &str) -> serde_json::Result<Self> {
        serde_json::from_str(json)
    }

    pub fn name(&self) -> &'static str {
        match self {
            Self::Hello { .. } => "hello",
            Self::Resize { .. } => "resize",
            Self::Ack { .. } => "ack",
            Self::MouseMove { .. } => "mouse_move",
            Self::MouseDown { .. } => "mouse_down",
            Self::MouseUp { .. } => "mouse_up",
            Self::MouseLeave { .. } => "mouse_leave",
            Self::Scroll { .. } => "scroll",
            Self::KeyDown { .. } => "key_down",
            Self::KeyUp { .. } => "key_up",
            Self::Modifiers { .. } => "modifiers",
            Self::Touch { .. } => "touch",
            Self::Text { .. } => "text",
            Self::Paste { .. } => "paste",
        }
    }

    pub fn seq(&self) -> Option<u32> {
        match self {
            Self::Hello { .. } | Self::Resize { .. } | Self::Ack { .. } => None,
            Self::MouseMove { seq, .. }
            | Self::MouseDown { seq, .. }
            | Self::MouseUp { seq, .. }
            | Self::MouseLeave { seq }
            | Self::Scroll { seq, .. }
            | Self::KeyDown { seq, .. }
            | Self::KeyUp { seq, .. }
            | Self::Modifiers { seq, .. }
            | Self::Touch { seq, .. }
            | Self::Text { seq, .. }
            | Self::Paste { seq, .. } => Some(*seq),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MODS: Modifiers = Modifiers { control: false, alt: false, shift: true, platform: false };
    const MODS_JSON: &str = r#"{"control":false,"alt":false,"shift":true,"platform":false}"#;

    fn host(message: HostMessage, json: &str) {
        assert_eq!(message.to_json(), json);
        assert_eq!(HostMessage::from_json(json).unwrap(), message);
    }

    fn client(message: ClientMessage, seq: Option<u32>, json: &str) {
        let json = json.replace("MODS", MODS_JSON);
        assert_eq!(message.to_json(), json);
        assert_eq!(ClientMessage::from_json(&json).unwrap(), message);
        assert!(json.starts_with(&format!(r#"{{"type":"{}""#, message.name())), "{json}");
        assert_eq!(message.seq(), seq);
        assert_eq!(json.contains(r#""seq":"#), seq.is_some());
    }

    #[test]
    fn host_messages_have_the_agreed_form() {
        host(
            HostMessage::Hello { protocol: PROTOCOL, gpui: crate::GPUI.into(), sizes: SIZES },
            r#"{"type":"hello","protocol":1,"gpui":"0.3.0","sizes":{"quad":160,"shadow":112,"underline":64,"mono":112,"poly":96,"path_curve":40,"path_paint":112}}"#,
        );
        host(HostMessage::Cursor { style: "text".into() }, r#"{"type":"cursor","style":"text"}"#);
        host(HostMessage::Title { text: "a \"b\" é".into() }, r#"{"type":"title","text":"a \"b\" é"}"#);
        host(HostMessage::Clipboard { text: "one\ntwo".into() }, r#"{"type":"clipboard","text":"one\ntwo"}"#);
        host(
            HostMessage::OpenUrl { url: "https://example.com/".into() },
            r#"{"type":"open_url","url":"https://example.com/"}"#,
        );
        host(
            HostMessage::TextInput { active: true, x: 10.5, y: 20.25, width: 1.5, height: 18.5 },
            r#"{"type":"text_input","active":true,"x":10.5,"y":20.25,"width":1.5,"height":18.5}"#,
        );
        host(HostMessage::Bye { reason: "replaced".into() }, r#"{"type":"bye","reason":"replaced"}"#);
    }

    #[test]
    fn client_messages_have_the_agreed_form() {
        client(
            ClientMessage::Hello { width: 1440.5, height: 860.5, scale: 2.625, mac: true, touch: false },
            None,
            r#"{"type":"hello","width":1440.5,"height":860.5,"scale":2.625,"mac":true,"touch":false}"#,
        );
        client(
            ClientMessage::Resize { width: 1000.5, height: 700.5, scale: 1.5 },
            None,
            r#"{"type":"resize","width":1000.5,"height":700.5,"scale":1.5}"#,
        );
        client(ClientMessage::Ack { frame: 17 }, None, r#"{"type":"ack","frame":17}"#);
        client(
            ClientMessage::MouseMove { seq: 1, x: 1.5, y: -2.5, pressed: Some(MouseButton::Left), mods: MODS },
            Some(1),
            r#"{"type":"mouse_move","seq":1,"x":1.5,"y":-2.5,"pressed":"left","mods":MODS}"#,
        );
        client(
            ClientMessage::MouseMove { seq: 2, x: 1.5, y: 2.5, pressed: None, mods: MODS },
            Some(2),
            r#"{"type":"mouse_move","seq":2,"x":1.5,"y":2.5,"pressed":null,"mods":MODS}"#,
        );
        client(
            ClientMessage::MouseDown { seq: 3, x: 1.5, y: 2.5, button: MouseButton::Right, clicks: 2, mods: MODS },
            Some(3),
            r#"{"type":"mouse_down","seq":3,"x":1.5,"y":2.5,"button":"right","clicks":2,"mods":MODS}"#,
        );
        client(
            ClientMessage::MouseUp { seq: 4, x: 1.5, y: 2.5, button: MouseButton::Middle, clicks: 1, mods: MODS },
            Some(4),
            r#"{"type":"mouse_up","seq":4,"x":1.5,"y":2.5,"button":"middle","clicks":1,"mods":MODS}"#,
        );
        client(ClientMessage::MouseLeave { seq: 5 }, Some(5), r#"{"type":"mouse_leave","seq":5}"#);
        client(
            ClientMessage::Scroll { seq: 6, x: 1.5, y: 2.5, dx: -0.5, dy: 12.5, lines: false, mods: MODS },
            Some(6),
            r#"{"type":"scroll","seq":6,"x":1.5,"y":2.5,"dx":-0.5,"dy":12.5,"lines":false,"mods":MODS}"#,
        );
        client(
            ClientMessage::KeyDown { seq: 7, key: "1".into(), key_char: Some("!".into()), held: false, mods: MODS },
            Some(7),
            r#"{"type":"key_down","seq":7,"key":"1","key_char":"!","held":false,"mods":MODS}"#,
        );
        client(
            ClientMessage::KeyDown { seq: 8, key: "left".into(), key_char: None, held: true, mods: MODS },
            Some(8),
            r#"{"type":"key_down","seq":8,"key":"left","key_char":null,"held":true,"mods":MODS}"#,
        );
        client(
            ClientMessage::KeyUp { seq: 9, key: "a".into(), mods: MODS },
            Some(9),
            r#"{"type":"key_up","seq":9,"key":"a","mods":MODS}"#,
        );
        client(
            ClientMessage::Modifiers { seq: 10, mods: MODS },
            Some(10),
            r#"{"type":"modifiers","seq":10,"mods":MODS}"#,
        );
        for (phase, name) in [
            (TouchPhase::Started, "started"),
            (TouchPhase::Moved, "moved"),
            (TouchPhase::Ended, "ended"),
            (TouchPhase::Cancelled, "cancelled"),
        ] {
            client(
                ClientMessage::Touch { seq: 11, id: 9007199254740991, phase, x: 1.5, y: 2.5 },
                Some(11),
                &format!(r#"{{"type":"touch","seq":11,"id":9007199254740991,"phase":"{name}","x":1.5,"y":2.5}}"#),
            );
        }
        client(
            ClientMessage::Text { seq: 12, text: "héllo 🙂".into() },
            Some(12),
            r#"{"type":"text","seq":12,"text":"héllo 🙂"}"#,
        );
        client(
            ClientMessage::Paste { seq: u32::MAX, text: "one\ntwo".into() },
            Some(u32::MAX),
            r#"{"type":"paste","seq":4294967295,"text":"one\ntwo"}"#,
        );
    }

    #[test]
    fn whole_numbers_and_any_field_order_are_accepted() {
        assert_eq!(
            ClientMessage::from_json(r#"{"height":860,"width":1440,"touch":true,"mac":false,"scale":2,"type":"hello"}"#).unwrap(),
            ClientMessage::Hello { width: 1440., height: 860., scale: 2., mac: false, touch: true }
        );
    }

    #[test]
    fn malformed_messages_are_errors() {
        for json in [
            "",
            "{}",
            "[]",
            "null",
            r#"{"type":"ack"}"#,
            r#"{"type":"ack","frame":-1}"#,
            r#"{"type":"ack","frame":1.5}"#,
            r#"{"type":"nothing"}"#,
            r#"{"type":"ack","frame":1"#,
            r#"{"type":"touch","seq":1,"id":1,"phase":"paused","x":1,"y":2}"#,
            r#"{"type":"mouse_down","seq":1,"x":1,"y":2,"button":"back","clicks":1,"mods":{"control":false,"alt":false,"shift":false,"platform":false}}"#,
            r#"{"type":"mouse_leave"}"#,
            r#"{"type":"text","seq":1,"text":null}"#,
        ] {
            assert!(ClientMessage::from_json(json).is_err(), "{json}");
        }
    }
}
