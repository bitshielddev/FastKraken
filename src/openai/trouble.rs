use serde_json::Value;

const LONGEST: usize = 300;
const OPAQUE: usize = 48;
pub(crate) const SETTINGS: &str = "https://chatgpt.com/settings/usage";
pub(crate) const BILLING: &str = "https://platform.openai.com/settings/organization/billing";
pub(crate) const LIMITS: &str = "https://platform.openai.com/settings/organization/limits";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Cancelled,
    Declined,
    NoPlan,
    Mismatch,
    Ended,
    NotEligible,
    Registration,
    Doubted,
    Limit,
    Unreachable,
    Busy,
    KeyRefused,
    Refused,
    Model,
    Large,
    Funds,
    Spend,
    Content,
    Cut,
    Other,
    Unsafe,
    Store,
    Local,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Trouble {
    pub(crate) kind: Kind,
    pub(crate) what: String,
    pub(crate) answer: Option<String>,
    pub(crate) next: String,
}

impl Trouble {
    pub(crate) fn new(kind: Kind, what: impl Into<String>, next: impl Into<String>) -> Self {
        Self { kind, what: what.into(), answer: None, next: next.into() }
    }

    pub(crate) fn answered(mut self, answer: impl Into<String>) -> Self {
        self.answer = Some(answer.into());
        self
    }

    pub(super) fn traced(self, request: Option<&str>) -> Self {
        self.traced_at(None, request)
    }

    pub(super) fn traced_at(mut self, own: Option<&str>, request: Option<&str>) -> Self {
        let request = request.and_then(code).filter(|request| self.kind != Kind::Cancelled && !self.text().contains(request));
        if let Some(request) = request {
            let parts = [self.answer.take(), Some(traced(own, &request))];
            self.answer = Some(parts.into_iter().flatten().collect::<Vec<_>>().join(" "));
        }
        self
    }

    pub(crate) fn text(&self) -> String {
        let parts = [Some(self.what.as_str()), self.answer.as_deref(), Some(self.next.as_str())];
        parts.into_iter().flatten().filter(|part| !part.is_empty()).collect::<Vec<_>>().join(" ")
    }
}

pub(super) fn traced(own: Option<&str>, request: &str) -> String {
    match own {
        Some(own) => format!("{own} gave the request the ID {request}."),
        None => format!("OpenAI's ID for the request is {request}."),
    }
}

pub(super) fn stored(error: String) -> Trouble {
    let next = if cfg!(target_os = "macos") { "Unlock your login keychain in Keychain Access, then try again." } else { "Unlock your keyring, then try again." };
    Trouble::new(Kind::Store, format!("{} FastKraken never keeps it anywhere else.", sentence(&error)), next)
}

pub(super) fn local(error: String) -> Trouble {
    Trouble::new(Kind::Local, sentence(&error), "Check that FastKraken can write to its settings folder, then try again.")
}

fn sentence(text: &str) -> String {
    let text = text.trim();
    if text.ends_with(['.', '!', '?']) { text.to_owned() } else { format!("{text}.") }
}

fn opaque(word: &str) -> bool {
    let secretive = ["sk-", "eyJ", "rt_", "at_", "ac_"].iter().any(|start| word.starts_with(start) && word.len() > start.len() + 4);
    secretive || (word.len() >= OPAQUE && word.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"-_.~+/=*".contains(&byte)))
}

pub(super) fn plain(text: &str) -> String {
    text.chars().filter(|c| !crate::reader::unseen(*c)).map(|c| if c.is_control() || c == '\u{2028}' || c == '\u{2029}' { ' ' } else { c }).collect()
}

fn address(text: &str) -> Option<(usize, String)> {
    let end = text.find(|c: char| c.is_whitespace() || "\"'`,;()[]{}<>“”‘’".contains(c)).unwrap_or(text.len());
    let run = text[..end].trim_end_matches(['.', ':', '!', '?']);
    let shown = &run[..run.find(['?', '#']).unwrap_or(run.len())];
    let rest = shown.strip_prefix("https://")?;
    let (host, path) = rest.split_once('/').unwrap_or((rest, ""));
    let known = ["openai.com", "chatgpt.com"].iter().any(|home| host.strip_suffix(home).is_some_and(|under| under.is_empty() || under.ends_with('.')));
    let simple = |part: &str| part.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"-_.".contains(&byte)) && !opaque(part);
    let safe = path.split('/').all(simple);
    (known && simple(host)).then(|| (run.len(), if safe { shown.to_owned() } else { format!("https://{host}/[hidden]") }))
}

pub(super) fn clean(text: &str, secrets: &[&str]) -> String {
    cleaned(text, secrets, LONGEST)
}

pub(crate) fn excerpt(text: &str, most: usize) -> String {
    let near: String = text.chars().take(most * 10).collect();
    cleaned(&near, &[], most)
}

fn cleaned(text: &str, secrets: &[&str], most: usize) -> String {
    let mut text = plain(text);
    for secret in secrets.iter().filter(|secret| !secret.is_empty()) {
        text = text.replace(secret, "[hidden]");
    }
    let mut said = String::new();
    let mut left = text.as_str();
    while let Some(at) = left.find("https://") {
        let (before, rest) = left.split_at(at);
        said.push_str(&masked(before));
        let (end, shown) = address(rest).unwrap_or_else(|| {
            let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
            (end, masked(&rest[..end]))
        });
        said.push_str(&shown);
        left = &rest[end..];
    }
    said.push_str(&masked(left));
    let said = said.split_whitespace().collect::<Vec<_>>().join(" ");
    match said.char_indices().nth(most) {
        Some((at, _)) => format!("{}…", &said[..at]),
        None => said,
    }
}

fn masked(text: &str) -> String {
    let apart = |c: char| c.is_whitespace() || "\"'`,;:()[]{}<>&=?@".contains(c);
    let mut said = String::new();
    for piece in text.split_inclusive(apart) {
        let word = piece.trim_end_matches(apart);
        let bare = word.trim_end_matches('.');
        if opaque(bare) {
            said.push_str(&piece.replace(bare, "[hidden]"));
        } else {
            said.push_str(piece);
        }
    }
    said
}

pub(super) fn code(text: &str) -> Option<String> {
    let plain = !text.is_empty() && text.len() <= 80 && text.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"_-.".contains(&byte));
    (plain && !opaque(text)).then(|| text.to_owned())
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Said {
    pub(crate) status: u16,
    pub(crate) code: Option<String>,
    pub(crate) message: Option<String>,
    pub(crate) param: Option<String>,
    pub(crate) request: Option<String>,
    pub(crate) who: Option<String>,
}

impl Said {
    pub(super) fn read(status: u16, body: &Value, request: Option<String>, secrets: &[&str]) -> Self {
        let error = &body["error"];
        let named = [&error["code"], &error["type"], error, &body["code"]];
        let told = [&error["message"], &body["error_description"], &body["detail"], &body["message"]];
        Self {
            status,
            code: named.iter().find_map(|value| code(value.as_str()?)),
            message: told.iter().find_map(|value| value.as_str()).map(|text| clean(text, secrets)).filter(|text| !text.is_empty()),
            param: [&error["param"], &body["param"]].iter().find_map(|value| code(value.as_str()?)),
            request: request.as_deref().and_then(code),
            who: None,
        }
    }

    pub(super) fn by(mut self, own: Option<&str>) -> Self {
        self.who = own.map(str::to_owned);
        self
    }

    pub(super) fn own(&self) -> Option<&str> {
        self.who.as_deref()
    }

    pub(crate) fn text(&self) -> String {
        let who = self.who.as_deref().unwrap_or("OpenAI");
        let mut text = if self.status == 0 { format!("{who} stopped") } else { format!("{who} answered {}", self.status) };
        match (&self.code, &self.message) {
            (Some(code), Some(message)) => text.push_str(&format!(", {code}: “{message}”")),
            (Some(code), None) => text.push_str(&format!(", {code}")),
            (None, Some(message)) => text.push_str(&format!(": “{message}”")),
            (None, None) => text.push_str(" and gave no reason"),
        }
        if let Some(request) = &self.request {
            text.push_str(&format!(" (request {request})"));
        }
        text.push('.');
        text
    }

    pub(super) fn coded(&self, codes: &[&str]) -> bool {
        self.code.as_deref().is_some_and(|code| codes.contains(&code))
    }
}

pub(super) fn shape(what: &str, value: &Value) -> String {
    let kind = |value: &Value| match value {
        Value::Null => "nothing",
        Value::Bool(_) => "yes or no",
        Value::Number(_) => "number",
        Value::String(_) => "text",
        Value::Array(_) => "list",
        Value::Object(_) => "group",
    };
    let Some(object) = value.as_object() else { return format!("{what} could not be read.") };
    let named: Vec<String> = object.iter().filter_map(|(name, value)| Some(format!("{} ({})", code(name)?, kind(value)))).take(20).collect();
    if named.is_empty() { format!("{what} held nothing.") } else { format!("{what} held {}.", named.join(", ")) }
}

pub(super) fn held(body: &Value) -> String {
    let Some(object) = body.as_object() else { return "The answer was not in the expected form.".to_owned() };
    let names: Vec<String> = object.keys().filter_map(|name| code(name)).take(12).collect();
    if names.is_empty() { "The answer was empty.".to_owned() } else { format!("The answer held only: {}.", names.join(", ")) }
}
