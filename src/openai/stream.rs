use super::trouble::{Said, code};
use serde_json::Value;
use std::collections::{BTreeMap, HashSet};

const EVENT: usize = 8 * 1024 * 1024;
const WHOLE: usize = 64 * 1024 * 1024;
const BLANK: usize = 4 * 1024;
const MARK: &[u8] = b"\xef\xbb\xbf";
const FIELDS: [&[u8]; 4] = [b"event", b"data", b"id", b"retry"];

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum End {
    Whole(String),
    Declined(String),
    Failed(Box<Said>),
    Short(String),
    Long,
    Blank,
    Garbled(String),
}

fn unread(name: &str) -> End {
    End::Garbled(code(name).map_or_else(|| "One event in it could not be read.".to_owned(), |name| format!("The event {name} in it could not be read.")))
}

fn split(line: &[u8]) -> (&[u8], &[u8]) {
    let at = line.iter().position(|byte| *byte == b':').unwrap_or(line.len());
    (&line[..at], line.get(at + 1..).unwrap_or_default())
}

#[derive(Default)]
pub(super) struct Events {
    line: Vec<u8>,
    name: String,
    data: Vec<u8>,
    filled: bool,
    returned: bool,
    started: bool,
    foreign: bool,
    taken: usize,
}

impl Events {
    pub(super) fn take(&mut self, bytes: &[u8], mut heard: impl FnMut(&str, &str) -> Option<End>) -> Option<End> {
        self.taken += bytes.len();
        if self.taken > WHOLE {
            return Some(End::Garbled("It was longer than FastKraken reads.".to_owned()));
        }
        for &byte in bytes {
            let returned = std::mem::replace(&mut self.returned, byte == b'\r');
            if byte == b'\n' && returned {
                continue;
            }
            if byte != b'\n' && byte != b'\r' {
                self.line.push(byte);
                if self.line.len() + self.data.len() > EVENT {
                    return Some(End::Garbled("One event in it was longer than FastKraken reads.".to_owned()));
                }
                continue;
            }
            if let Some(end) = self.ended(&mut heard) {
                return Some(end);
            }
        }
        None
    }

    pub(super) fn foreign(&self) -> bool {
        self.foreign || !FIELDS.iter().any(|field| field.starts_with(split(&self.line).0))
    }

    fn ended(&mut self, heard: &mut impl FnMut(&str, &str) -> Option<End>) -> Option<End> {
        let mut line = std::mem::take(&mut self.line);
        if !std::mem::replace(&mut self.started, true) && line.starts_with(MARK) {
            line.drain(..MARK.len());
        }
        if line.is_empty() {
            let (name, data) = (std::mem::take(&mut self.name), std::mem::take(&mut self.data));
            if !std::mem::take(&mut self.filled) {
                return None;
            }
            let Ok(data) = std::str::from_utf8(&data) else { return Some(unread(&name)) };
            return heard(&name, data);
        }
        let (field, value) = split(&line);
        let value = value.strip_prefix(b" ").unwrap_or(value);
        match field {
            b"event" => self.name = String::from_utf8_lossy(value).into_owned(),
            b"data" => {
                if std::mem::replace(&mut self.filled, true) {
                    self.data.push(b'\n');
                }
                self.data.extend_from_slice(value);
            }
            b"" | b"id" | b"retry" => {}
            _ => self.foreign = true,
        }
        None
    }
}

pub(super) struct Writing<'a> {
    parts: BTreeMap<(u64, u64), String>,
    aside: HashSet<u64>,
    declined: String,
    longest: usize,
    words: usize,
    apart: bool,
    begun: bool,
    chat: bool,
    blank: Option<usize>,
    reason: Option<String>,
    secrets: &'a [&'a str],
}

fn written(item: &Value) -> bool {
    item["type"] == "message" && item["phase"] != "commentary"
}

fn spoken(output: &Value, kind: &str, field: &str) -> Vec<String> {
    let items = output.as_array().into_iter().flatten().filter(|item| written(item));
    let parts = items.flat_map(|item| item["content"].as_array().into_iter().flatten());
    parts.filter(|part| part["type"] == kind).filter_map(|part| part[field].as_str()).map(str::to_owned).collect()
}

impl<'a> Writing<'a> {
    pub(super) fn new(longest: usize, secrets: &'a [&'a str]) -> Self {
        Self { parts: BTreeMap::new(), aside: HashSet::new(), declined: String::new(), longest, words: 0, apart: true, begun: false, chat: false, blank: None, reason: None, secrets }
    }

    pub(super) fn chatting(self) -> Self {
        Self { chat: true, ..self }
    }

    pub(super) fn shaped(self) -> Self {
        Self { blank: Some(0), ..self }
    }

    pub(super) fn closed(&mut self) -> Option<End> {
        (self.chat && self.reason.is_some()).then(|| self.finished())
    }

    pub(super) fn words(&self) -> usize {
        self.words
    }

    pub(super) fn begun(&self) -> bool {
        self.begun
    }

    fn over(&self) -> Option<End> {
        if self.parts.values().map(String::len).sum::<usize>() > self.longest {
            return Some(End::Long);
        }
        self.blank.is_some_and(|run| run > BLANK).then_some(End::Blank)
    }

    fn count(&mut self, text: &str) {
        for c in text.chars() {
            let space = c.is_whitespace();
            self.words += usize::from(self.apart && !space);
            self.apart = space;
            self.blank = self.blank.map(|run| if space { run + 1 } else { 0 });
        }
    }

    pub(super) fn hear(&mut self, name: &str, data: &str) -> Option<End> {
        if self.chat {
            return self.chunk(data);
        }
        if matches!(data.trim(), "" | "[DONE]") {
            return None;
        }
        let Ok(event) = serde_json::from_str::<Value>(data) else { return Some(unread(name)) };
        let place = (event["output_index"].as_u64().unwrap_or(0), event["content_index"].as_u64().unwrap_or(0));
        let kind = event["type"].as_str().unwrap_or(name);
        self.begun |= kind.starts_with("response.");
        match kind {
            "response.output_item.added" | "response.output_item.done" if event["item"]["phase"] == "commentary" => {
                self.aside.insert(place.0);
                self.parts.retain(|at, _| at.0 != place.0);
            }
            "response.output_text.delta" if !self.aside.contains(&place.0) => {
                let Some(text) = event["delta"].as_str() else { return Some(unread(kind)) };
                self.parts.entry(place).or_default().push_str(text);
                self.count(text);
                return self.over();
            }
            "response.output_text.done" if !self.aside.contains(&place.0) => {
                let Some(text) = event["text"].as_str() else { return Some(unread(kind)) };
                self.parts.insert(place, text.to_owned());
                return self.over();
            }
            "response.refusal.delta" => self.declined.push_str(event["delta"].as_str().unwrap_or_default()),
            "response.refusal.done" => self.declined = event["refusal"].as_str().unwrap_or_default().to_owned(),
            "response.completed" => return Some(self.completed(&event["response"])),
            "response.incomplete" => return Some(End::Short(event["response"]["incomplete_details"]["reason"].as_str().unwrap_or_default().to_owned())),
            "response.failed" => return Some(self.failed(&event["response"])),
            "error" => return Some(self.failed(&event)),
            _ => {}
        }
        None
    }

    fn chunk(&mut self, data: &str) -> Option<End> {
        if data.trim().is_empty() {
            return None;
        }
        if data.trim() == "[DONE]" {
            return Some(self.finished());
        }
        let Ok(chunk) = serde_json::from_str::<Value>(data) else { return Some(unread("")) };
        if !chunk["error"].is_null() {
            return Some(self.failed(&chunk));
        }
        let Some(choices) = chunk["choices"].as_array() else { return Some(unread("")) };
        self.begun = true;
        for choice in choices.iter().filter(|choice| choice["index"].as_u64().unwrap_or(0) == 0) {
            let delta = &choice["delta"];
            if let Some(text) = delta["content"].as_str() {
                self.parts.entry((0, 0)).or_default().push_str(text);
                self.count(text);
            }
            if let Some(text) = delta["refusal"].as_str() {
                self.declined.push_str(text);
            }
            if let Some(reason) = choice["finish_reason"].as_str() {
                self.reason = Some(reason.to_owned());
            }
        }
        self.over()
    }

    fn finished(&mut self) -> End {
        match self.reason.as_deref() {
            None | Some("stop") => {}
            Some("length") => return End::Short("max_output_tokens".to_owned()),
            Some(other) => return End::Short(other.to_owned()),
        }
        let text: String = std::mem::take(&mut self.parts).into_values().collect();
        if text.len() > self.longest {
            End::Long
        } else if text.trim().is_empty() && !self.declined.trim().is_empty() {
            End::Declined(std::mem::take(&mut self.declined))
        } else {
            End::Whole(text)
        }
    }

    fn failed(&self, body: &Value) -> End {
        End::Failed(Box::new(Said::read(0, body, None, self.secrets)))
    }

    fn completed(&mut self, response: &Value) -> End {
        if let Some(status) = response["status"].as_str().filter(|status| *status != "completed") {
            let status = code(status).unwrap_or_else(|| "FastKraken does not know".to_owned());
            return End::Garbled(format!("It was called complete, with the status {status}."));
        }
        let told = spoken(&response["output"], "output_text", "text");
        let told = if told.iter().all(String::is_empty) { std::mem::take(&mut self.parts).into_values().collect() } else { told };
        let text = told.concat();
        if text.len() > self.longest {
            return End::Long;
        }
        let declined = spoken(&response["output"], "refusal", "refusal").concat();
        let declined = if declined.is_empty() { std::mem::take(&mut self.declined) } else { declined };
        if declined.trim().is_empty() || !text.trim().is_empty() { End::Whole(text) } else { End::Declined(declined) }
    }
}
