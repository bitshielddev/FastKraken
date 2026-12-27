use base64::{
    Engine,
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
};
use ring::{
    digest,
    rand::{SecureRandom, SystemRandom},
    rsa::PublicKeyComponents,
    signature::{KeyPair, RSA_PKCS1_SHA256, RsaKeyPair},
};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    io::{self, Read, Write},
    net::{SocketAddr, TcpListener, TcpStream},
    process::Command,
    sync::{
        Arc, Mutex, MutexGuard, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use url::Url;

const SIGNING: &str = "replay-signing-key";
const RESOURCE: &str = "https://api.openai.com/v1";
const FULL: &str = "openid profile email offline_access resource.invoke chatgpt.tokens.use.direct";
pub(crate) const LENA: Person = Person { subject: "user-lena", email: "lena@example.invalid" };
pub(crate) const OMAR: Person = Person { subject: "user-omar", email: "omar@example.invalid" };

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Person {
    pub(crate) subject: &'static str,
    pub(crate) email: &'static str,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Spoil {
    State,
    Nonce,
    Audience,
    TwoAudiences,
    Issuer,
    Signature,
    Expired,
    UnknownKey,
    Unsigned,
    NoIdentity,
    NoClient,
    OtherClient,
    TwoCodes,
    NoCode,
    CodeRefused,
}

impl Spoil {
    pub(crate) const FIRST: [Self; 14] = [
        Self::State,
        Self::Nonce,
        Self::Audience,
        Self::TwoAudiences,
        Self::Issuer,
        Self::Signature,
        Self::Expired,
        Self::UnknownKey,
        Self::Unsigned,
        Self::NoIdentity,
        Self::NoClient,
        Self::TwoCodes,
        Self::NoCode,
        Self::CodeRefused,
    ];
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Consent {
    #[default]
    Given,
    Refused,
    WithoutPlan,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) enum Unshaped {
    Named,
    Told,
    Listed,
    Plan,
}

impl Unshaped {
    fn answer(self, chat: bool) -> (u16, Value) {
        let (setting, inner) = if chat { ("response_format", "json_schema") } else { ("text", "format") };
        match self {
            Self::Named => (400, json!({"error": {"code": null, "type": "invalid_request_error", "param": if chat { "response_format" } else { "text.format" }, "message": "This value is not supported with this model."}})),
            Self::Told => (400, json!({"error": {"message": format!("This model does not take a {} of type json_schema.", if chat { "response_format" } else { "text.format" }), "type": "BadRequestError", "param": null, "code": 400}})),
            Self::Listed => (422, json!({"detail": [{"type": "extra_forbidden", "loc": ["body", setting, inner], "msg": "Extra inputs are not permitted"}]})),
            Self::Plan => (400, json!({"error": {"code": "subscription_sharing_unsupported_capability", "type": "invalid_request_error", "message": "This capability is not supported."}})),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Bearer {
    None,
    Plan,
    Key,
    Unknown,
}

#[derive(Clone, Debug)]
pub(crate) struct Seen {
    pub(crate) method: String,
    pub(crate) path: String,
    pub(crate) bearer: Bearer,
    pub(crate) fields: BTreeMap<String, String>,
    pub(crate) status: u16,
}

#[derive(Clone, Debug)]
pub(crate) enum Act {
    Say(Vec<u8>),
    Wait(Duration),
    Hold,
    Cut,
}

#[derive(Clone, Debug)]
pub(crate) struct Script {
    pub(crate) status: u16,
    pub(crate) kind: &'static str,
    pub(crate) heads: Vec<(&'static str, String)>,
    pub(crate) acts: Vec<Act>,
}

impl Script {
    pub(crate) fn streamed(acts: Vec<Act>) -> Self {
        Self { status: 200, kind: "text/event-stream; charset=utf-8", heads: Vec::new(), acts }
    }

    pub(crate) fn refused(status: u16, body: &Value) -> Self {
        Self { status, kind: "application/json", heads: Vec::new(), acts: vec![Act::Say(body.to_string().into_bytes())] }
    }

    pub(crate) fn article(text: &str) -> Self {
        let mut acts = started(text);
        acts.push(Act::Say(event(&json!({"type": "response.completed", "response": {"status": "completed", "output": []}}))));
        Self::streamed(acts)
    }

    pub(crate) fn chat(text: &str) -> Self {
        let mut bytes = chunk(&json!({"object": "chat.completion.chunk", "choices": [{"index": 0, "delta": {"role": "assistant", "content": ""}, "finish_reason": null}]}));
        let letters: Vec<char> = text.chars().collect();
        for part in letters.chunks(37) {
            let part: String = part.iter().collect();
            bytes.extend(chunk(&json!({"object": "chat.completion.chunk", "choices": [{"index": 0, "delta": {"content": part}, "finish_reason": null}]})));
        }
        bytes.extend(chunk(&json!({"object": "chat.completion.chunk", "choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}]})));
        bytes.extend(b"data: [DONE]\n\n");
        Self::streamed(bytes.chunks(1_301).map(|part| Act::Say(part.to_vec())).collect())
    }
}

pub(crate) fn chunk(body: &Value) -> Vec<u8> {
    format!("data: {body}\n\n").into_bytes()
}

pub(crate) fn event(body: &Value) -> Vec<u8> {
    format!("event: {}\ndata: {body}\n\n", body["type"].as_str().unwrap_or("error")).into_bytes()
}

pub(crate) fn started(text: &str) -> Vec<Act> {
    let mut bytes = event(&json!({"type": "response.created", "response": {"status": "in_progress"}}));
    bytes.extend(event(&json!({"type": "response.output_item.added", "output_index": 0, "item": {"type": "message", "phase": "final_answer"}})));
    let letters: Vec<char> = text.chars().collect();
    for part in letters.chunks(37) {
        let part: String = part.iter().collect();
        bytes.extend(event(&json!({"type": "response.output_text.delta", "output_index": 0, "content_index": 0, "delta": part})));
    }
    bytes.chunks(1_301).map(|part| Act::Say(part.to_vec())).collect()
}

#[derive(Clone, Debug)]
pub(crate) struct Generation {
    pub(crate) bearer: Bearer,
    pub(crate) body: Value,
    pub(crate) text: String,
    pub(crate) status: u16,
    pub(crate) hung_up: bool,
}

#[derive(Clone)]
struct Session {
    client: String,
    person: Person,
    plan: bool,
}

struct Pending {
    session: Session,
    redirect: String,
    challenge: String,
    nonce: String,
}

pub(crate) struct Stage {
    pub(crate) person: Person,
    pub(crate) consent: Consent,
    pub(crate) spoil: Option<Spoil>,
    pub(crate) lasts: u64,
    pub(crate) models: Option<(u16, Value)>,
    pub(crate) renewal: Option<(u16, Value)>,
    pub(crate) revocation: Option<u16>,
    pub(crate) discovery: Option<String>,
    pub(crate) keys: BTreeSet<String>,
    pub(crate) held: bool,
    pub(crate) lingering: bool,
    pub(crate) paused: bool,
    pub(crate) scripts: VecDeque<Script>,
    pub(crate) article: String,
    pub(crate) generations: Vec<Generation>,
    pub(crate) chat_only: bool,
    pub(crate) unshaped: Option<Unshaped>,
    clients: BTreeMap<String, String>,
    codes: BTreeMap<String, Pending>,
    refresh: BTreeMap<String, Session>,
    access: BTreeMap<String, Session>,
    given: Vec<String>,
    seen: Vec<Seen>,
}

pub(crate) struct Fake {
    address: SocketAddr,
    stage: Arc<Mutex<Stage>>,
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |since| since.as_secs())
}

fn invented(kind: &str) -> String {
    let mut bytes = [0; 24];
    let _ = SystemRandom::new().fill(&mut bytes);
    format!("{kind}_{}", URL_SAFE_NO_PAD.encode(bytes))
}

fn made() -> Result<RsaKeyPair, String> {
    let output = Command::new("/usr/bin/openssl").args(["genrsa", "2048"]).output().map_err(|error| format!("Run openssl: {error}"))?;
    let pem = String::from_utf8(output.stdout).map_err(|error| error.to_string())?;
    let body: String = pem.lines().filter(|line| !line.starts_with("-----")).collect();
    let der = STANDARD.decode(body).map_err(|error| error.to_string())?;
    let read = if pem.contains("BEGIN RSA PRIVATE KEY") { RsaKeyPair::from_der(&der) } else { RsaKeyPair::from_pkcs8(&der) };
    read.map_err(|error| error.to_string())
}

fn signer() -> &'static RsaKeyPair {
    static KEY: OnceLock<RsaKeyPair> = OnceLock::new();
    KEY.get_or_init(|| made().expect("openssl makes a key for the replay"))
}

pub(crate) fn listed_keys() -> Value {
    let public = PublicKeyComponents::<Vec<u8>>::from(signer().public_key());
    let (n, e) = (URL_SAFE_NO_PAD.encode(public.n), URL_SAFE_NO_PAD.encode(public.e));
    json!({"keys": [{"kty": "RSA", "use": "sig", "alg": "RS256", "kid": SIGNING, "n": n, "e": e}]})
}

pub(crate) fn token(header: &Value, claims: &Value) -> String {
    let part = |value: &Value| URL_SAFE_NO_PAD.encode(value.to_string());
    let body = format!("{}.{}", part(header), part(claims));
    let key = signer();
    let mut signed = vec![0; key.public().modulus_len()];
    key.sign(&RSA_PKCS1_SHA256, &SystemRandom::new(), body.as_bytes(), &mut signed).expect("the replay signs");
    format!("{body}.{}", URL_SAFE_NO_PAD.encode(signed))
}

pub(crate) fn header() -> Value {
    json!({"alg": "RS256", "typ": "JWT", "kid": SIGNING})
}

pub(crate) fn claims(person: Person, client: &str, nonce: &str) -> Value {
    let now = now();
    json!({"iss": "https://auth.openai.com", "aud": client, "sub": person.subject, "email": person.email, "iat": now, "exp": now + 3600, "nonce": nonce})
}

fn identity(session: &Session, nonce: &str, spoil: Option<Spoil>) -> Option<String> {
    let (mut header, mut claims) = (header(), claims(session.person, &session.client, nonce));
    match spoil {
        Some(Spoil::NoIdentity) => return None,
        Some(Spoil::Nonce) => claims["nonce"] = json!("another-nonce"),
        Some(Spoil::Audience) => claims["aud"] = json!("oaiapp_another"),
        Some(Spoil::TwoAudiences) => claims["aud"] = json!([session.client, "oaiapp_another"]),
        Some(Spoil::Issuer) => claims["iss"] = json!("https://auth.example.invalid"),
        Some(Spoil::Expired) => claims["exp"] = json!(now() - 600),
        Some(Spoil::UnknownKey) => header["kid"] = json!("another-key"),
        Some(Spoil::Unsigned) => header["alg"] = json!("none"),
        _ => {}
    }
    let mut token = token(&header, &claims);
    if spoil == Some(Spoil::Signature) {
        let at = token.rfind('.').unwrap_or_default() + 9;
        let other = if token.as_bytes()[at] == b'A' { "B" } else { "A" };
        token.replace_range(at..=at, other);
    }
    Some(token)
}

impl Stage {
    fn new() -> Self {
        Self {
            person: LENA,
            consent: Consent::Given,
            spoil: None,
            lasts: 3600,
            models: None,
            renewal: None,
            revocation: None,
            discovery: None,
            keys: BTreeSet::new(),
            held: false,
            lingering: false,
            paused: false,
            scripts: VecDeque::new(),
            article: String::new(),
            generations: Vec::new(),
            chat_only: false,
            unshaped: None,
            clients: BTreeMap::new(),
            codes: BTreeMap::new(),
            refresh: BTreeMap::new(),
            access: BTreeMap::new(),
            given: Vec::new(),
            seen: Vec::new(),
        }
    }

    pub(crate) fn live(&self) -> usize {
        self.refresh.len()
    }

    pub(crate) fn end_access(&mut self) {
        self.access.clear();
    }

    pub(crate) fn end_sessions(&mut self) {
        self.refresh.clear();
        self.access.clear();
    }

    fn secret(&mut self, kind: &str) -> String {
        let secret = invented(kind);
        self.given.push(secret.clone());
        secret
    }

    fn tokens(&mut self, session: &Session) -> Value {
        let (access, refresh) = (self.secret("at"), self.secret("rt"));
        self.access.insert(access.clone(), session.clone());
        self.refresh.insert(refresh.clone(), session.clone());
        let scope = if session.plan { FULL } else { "openid profile email offline_access" };
        json!({"access_token": access, "refresh_token": refresh, "token_type": "Bearer", "expires_in": self.lasts, "scope": scope})
    }

    fn authorize(&mut self, fields: &BTreeMap<String, String>) -> Result<String, String> {
        let field = |name: &str| fields.get(name).filter(|value| !value.is_empty()).cloned().ok_or_else(|| format!("{name} is missing"));
        for (name, wanted) in [("response_type", "code"), ("resource", RESOURCE), ("code_challenge_method", "S256"), ("scope", FULL)] {
            let found = field(name)?;
            if found != wanted {
                return Err(format!("{name} is {found}"));
            }
        }
        let (redirect, host, state) = (field("redirect_uri")?, field("ext_agent_host_id")?, field("state")?);
        let back = Url::parse(&redirect).map_err(|error| error.to_string())?;
        if back.scheme() != "http" || back.host_str() != Some("127.0.0.1") || back.port().is_none() || back.path() != "/auth/callback" || back.query().is_some() {
            return Err(format!("redirect_uri is {redirect}"));
        }
        let asked = field("client_id")?;
        let first = asked == "dynamic_agent_client";
        if first != fields.contains_key("agent_name_hint") {
            return Err("agent_name_hint belongs to the first registration".into());
        }
        let client = if first { invented("oaiapp") } else { asked };
        if first {
            self.clients.insert(client.clone(), host);
        } else if self.clients.get(&client) != Some(&host) {
            return Err("this registration belongs to another host".into());
        }
        let spoil = self.spoil;
        let mut back = back;
        {
            let mut query = back.query_pairs_mut();
            query.append_pair("state", if spoil == Some(Spoil::State) { "another-state" } else { &state });
            query.append_pair("iss", "https://auth.openai.com");
            if self.consent == Consent::Refused {
                query.append_pair("error", "access_denied").append_pair("error_description", "The user denied the request");
            } else {
                let session = Session { client: client.clone(), person: self.person, plan: self.consent == Consent::Given };
                let code = self.secret("ac");
                self.codes.insert(code.clone(), Pending { session, redirect, challenge: field("code_challenge")?, nonce: field("nonce")? });
                if spoil != Some(Spoil::NoCode) {
                    query.append_pair("code", &code);
                }
                if spoil == Some(Spoil::TwoCodes) {
                    query.append_pair("code", "another-code");
                }
                match spoil {
                    Some(Spoil::OtherClient) => drop(query.append_pair("client_id", "oaiapp_another")),
                    Some(Spoil::NoClient) => {}
                    _ if first => drop(query.append_pair("client_id", &client)),
                    _ => {}
                }
            }
        }
        Ok(back.into())
    }

    fn exchange(&mut self, fields: &BTreeMap<String, String>) -> (u16, Value) {
        let empty = String::new();
        let field = |name: &str| fields.get(name).unwrap_or(&empty);
        let refused = |why: &str| (400, json!({"error": "invalid_grant", "error_description": why}));
        if field("resource") != RESOURCE {
            return refused("The resource is wrong");
        }
        if field("grant_type") == "refresh_token" {
            if let Some((status, body)) = &self.renewal {
                return (*status, body.clone());
            }
            return match self.refresh.remove(field("refresh_token")) {
                Some(session) if session.client == *field("client_id") => (200, self.tokens(&session)),
                _ => (400, json!({"error": {"code": "refresh_token_reused", "message": "This refresh token was already used."}})),
            };
        }
        let Some(pending) = self.codes.remove(field("code")) else { return refused("The code is unknown or was used") };
        let challenge = URL_SAFE_NO_PAD.encode(digest::digest(&digest::SHA256, field("code_verifier").as_bytes()));
        if self.spoil == Some(Spoil::CodeRefused) || pending.session.client != *field("client_id") || pending.redirect != *field("redirect_uri") || pending.challenge != challenge {
            return refused("The code does not belong to this sign-in");
        }
        let mut body = self.tokens(&pending.session);
        if let Some(token) = identity(&pending.session, &pending.nonce, self.spoil) {
            body["id_token"] = json!(token);
        }
        (200, body)
    }

    fn carried(&self, authorization: Option<&str>) -> Bearer {
        match authorization.map(|value| value.trim_start_matches("Bearer ")) {
            None => Bearer::None,
            Some(token) if self.access.contains_key(token) => Bearer::Plan,
            Some(token) if token.starts_with("sk-") => Bearer::Key,
            Some(_) => Bearer::Unknown,
        }
    }

    fn offered(&self, bearer: Bearer, token: Option<&str>) -> (u16, Value) {
        if let Some((status, body)) = &self.models {
            return (*status, body.clone());
        }
        let known = token.is_some_and(|token| self.keys.contains(token.trim_start_matches("Bearer ")));
        match bearer {
            Bearer::Plan => (
                200,
                json!({"models": [
                    {"slug": "gpt-plan", "display_name": "GPT Plan", "visibility": "list"},
                    {"slug": "gpt-hidden", "display_name": "GPT Hidden", "visibility": "hide"},
                ]}),
            ),
            Bearer::Key if known => (200, json!({"object": "list", "data": [{"id": "gpt-api", "object": "model"}, {"id": "gpt-api-small", "object": "model"}]})),
            Bearer::Key => (401, json!({"error": {"code": "invalid_api_key", "type": "invalid_request_error", "message": format!("Incorrect API key provided: {}.", token.unwrap_or_default().trim_start_matches("Bearer "))}})),
            _ => (401, json!({"error": {"code": "subscription_sharing_invalid_user", "message": "The user could not be found."}})),
        }
    }

    fn probed(&self, bearer: Bearer, token: Option<&str>) -> (u16, Value) {
        let known = self.offered(bearer, token);
        if known.0 == 401 {
            return known;
        }
        (400, json!({"error": {"code": "missing_required_parameter", "type": "invalid_request_error", "param": "model", "message": "Missing required parameter: 'model'."}}))
    }
}

fn closed(schema: &Value) -> bool {
    match schema["type"].as_str() {
        Some("object") => {
            let (Some(held), Some(wanted)) = (schema["properties"].as_object(), schema["required"].as_array()) else { return false };
            schema["additionalProperties"] == false && held.len() == wanted.len() && held.keys().all(|name| wanted.contains(&json!(name))) && held.values().all(closed)
        }
        Some("array") => closed(&schema["items"]),
        Some("string") => true,
        _ => false,
    }
}

fn shaped(setting: &Value) -> bool {
    let named = setting["name"].as_str().is_some_and(|name| (1..=64).contains(&name.len()) && name.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"_-".contains(&byte)));
    named && setting["strict"] == true && setting["schema"]["type"] == "object" && closed(&setting["schema"])
}

fn holds(value: &Value, names: &[&str]) -> bool {
    value.as_object().is_some_and(|held| held.len() == names.len() && names.iter().all(|name| held.contains_key(*name)))
}

fn asked_in_text(body: &Value) -> bool {
    let format = &body["text"]["format"];
    holds(&body["text"], &["format"]) && holds(format, &["type", "name", "strict", "schema"]) && format["type"] == "json_schema" && shaped(format)
}

fn asked_in_chat(body: &Value) -> bool {
    let format = &body["response_format"];
    holds(format, &["type", "json_schema"]) && format["type"] == "json_schema" && holds(&format["json_schema"], &["name", "strict", "schema"]) && shaped(&format["json_schema"])
}

fn unchatty(body: &Value) -> Option<(u16, Value)> {
    let wrong = |param: &str| Some((400, json!({"error": {"code": "invalid_value", "type": "invalid_request_error", "param": param, "message": format!("Unsupported parameter: {param}")}})));
    let Some(fields) = body.as_object() else { return wrong("body") };
    let known = ["max_completion_tokens", "messages", "model", "response_format", "store", "stream"];
    if let Some(name) = fields.keys().find(|name| !known.contains(&name.as_str())) {
        return wrong(name);
    }
    let said = |at: usize, role: &str| body["messages"][at]["role"] == role && body["messages"][at]["content"].as_str().is_some_and(|text| !text.is_empty());
    let checks = [
        ("messages", body["messages"].as_array().is_some_and(|messages| messages.len() == 2) && said(0, "system") && said(1, "user")),
        ("store", body["store"] == false),
        ("stream", body["stream"] == true),
        ("response_format", body["response_format"].is_null() || asked_in_chat(body)),
        ("max_completion_tokens", body["max_completion_tokens"].as_u64().is_some_and(|most| most >= 1_000)),
    ];
    checks.iter().find(|(_, right)| !right).and_then(|(name, _)| wrong(name))
}

fn malformed(body: &Value, plan: bool) -> Option<(u16, Value)> {
    let wrong = |param: &str| {
        let code = if plan { "subscription_sharing_unsupported_capability" } else { "invalid_value" };
        Some((400, json!({"error": {"code": code, "type": "invalid_request_error", "param": param, "message": format!("Unsupported parameter: {param}")}})))
    };
    let Some(fields) = body.as_object() else { return wrong("body") };
    let mut known = vec!["input", "instructions", "model", "store", "stream", "text"];
    if !plan {
        known.push("max_output_tokens");
    }
    if let Some(name) = fields.keys().find(|name| !known.contains(&name.as_str())) {
        return wrong(name);
    }
    let input = body["input"].as_array().is_some_and(|input| input.len() == 1 && input[0]["role"] == "user" && input[0]["content"].as_str().is_some_and(|text| !text.is_empty()));
    let checks = [
        ("input", input),
        ("instructions", body["instructions"].as_str().is_some_and(|text| !text.is_empty())),
        ("store", body["store"] == false),
        ("stream", body["stream"] == true),
        ("text", body["text"].is_null() || asked_in_text(body)),
        ("max_output_tokens", plan || body["max_output_tokens"].as_u64().is_some_and(|most| most >= 1_000)),
    ];
    checks.iter().find(|(_, right)| !right).and_then(|(name, _)| wrong(name))
}

fn perform(stream: &mut TcpStream, script: &Script, plan: bool, stage: &Mutex<Stage>, stop: &AtomicBool) -> io::Result<()> {
    let own = script.heads.iter().any(|(name, _)| name.ends_with("request-id"));
    let id = (!own).then(|| ("x-request-id", "req_written".to_owned()));
    let heads: String = script.heads.iter().chain(&id).map(|(name, value)| format!("{name}: {value}\r\n")).collect();
    let unnamed = script.kind.is_empty() || (plan && script.kind.starts_with("text/event-stream"));
    let kind = if unnamed { String::new() } else { format!("Content-Type: {}\r\n", script.kind) };
    write!(stream, "HTTP/1.1 {} Replay\r\n{heads}{kind}Transfer-Encoding: chunked\r\nConnection: close\r\n\r\n", script.status)?;
    for act in &script.acts {
        match act {
            Act::Say(bytes) => {
                write!(stream, "{:x}\r\n", bytes.len())?;
                stream.write_all(bytes)?;
                stream.write_all(b"\r\n")?;
                stream.flush()?;
            }
            Act::Wait(time) => attend(stream, *time, || stop.load(Ordering::Acquire))?,
            Act::Hold => attend(stream, Duration::from_secs(60), || stop.load(Ordering::Acquire) || !lock(stage).paused)?,
            Act::Cut => return Ok(()),
        }
    }
    stream.write_all(b"0\r\n\r\n")?;
    stream.flush()
}

fn attend(stream: &mut TcpStream, time: Duration, over: impl Fn() -> bool) -> io::Result<()> {
    let until = Instant::now() + time;
    stream.set_read_timeout(Some(Duration::from_millis(5)))?;
    while Instant::now() < until && !over() {
        match stream.read(&mut [0; 16]) {
            Ok(0) => return Err(io::ErrorKind::ConnectionAborted.into()),
            Err(error) if !matches!(error.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) => return Err(error),
            _ => {}
        }
    }
    Ok(())
}

fn generate(mut stream: TcpStream, asked: &Asked, stage: &Mutex<Stage>, stop: &AtomicBool, chat: bool) -> io::Result<()> {
    let body: Value = serde_json::from_str(&asked.body).unwrap_or(Value::Null);
    let (script, plan, at) = {
        let mut stage = lock(stage);
        let token = asked.authorization.as_deref();
        let bearer = stage.carried(token);
        let known = stage.offered(bearer, token);
        let listed = |list: &str, name: &str| known.1[list].as_array().into_iter().flatten().any(|model| model[name] == body["model"]);
        let refusal = match bearer {
            Bearer::Plan => malformed(&body, true),
            Bearer::Key if known.0 == 401 => Some(known.clone()),
            Bearer::Key if chat => unchatty(&body),
            Bearer::Key => malformed(&body, false),
            _ => Some((401, json!({"detail": "The access token is not valid."}))),
        };
        let missing = || (404, json!({"error": {"code": "model_not_found", "type": "invalid_request_error", "param": "model", "message": "The model does not exist or you do not have access to it."}}));
        let refusal = refusal.or_else(|| (known.0 == 200 && !listed("models", "slug") && !listed("data", "id")).then(missing));
        let form = !body["text"].is_null() || !body["response_format"].is_null();
        let refusal = refusal.or_else(|| stage.unshaped.filter(|_| form).map(|unshaped| unshaped.answer(chat)));
        let script = match refusal {
            Some((status, told)) => Script::refused(status, &told),
            None => stage.scripts.pop_front().unwrap_or_else(|| if chat { Script::chat(&stage.article) } else { Script::article(&stage.article) }),
        };
        stage.generations.push(Generation { bearer, body, text: asked.body.clone(), status: script.status, hung_up: false });
        (script, bearer == Bearer::Plan, stage.generations.len() - 1)
    };
    let performed = perform(&mut stream, &script, plan, stage, stop);
    if performed.is_err() {
        lock(stage).generations[at].hung_up = true;
    }
    performed
}

struct Asked {
    method: String,
    target: String,
    authorization: Option<String>,
    body: String,
}

fn heard(stream: &mut TcpStream) -> io::Result<Asked> {
    let mut bytes = Vec::new();
    let mut part = [0; 4096];
    let end = loop {
        if let Some(at) = bytes.windows(4).position(|part| part == b"\r\n\r\n") {
            break at;
        }
        let count = stream.read(&mut part)?;
        if count == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        bytes.extend_from_slice(&part[..count]);
    };
    let head = String::from_utf8_lossy(&bytes[..end]).into_owned();
    let mut body = bytes[end + 4..].to_vec();
    let value = |wanted: &str| head.lines().skip(1).filter_map(|line| line.split_once(':')).find(|(name, _)| name.eq_ignore_ascii_case(wanted)).map(|(_, value)| value.trim().to_owned());
    let long = value("content-length").and_then(|value| value.parse::<usize>().ok()).unwrap_or(0);
    while body.len() < long {
        let count = stream.read(&mut part)?;
        if count == 0 {
            break;
        }
        body.extend_from_slice(&part[..count]);
    }
    let mut first = head.lines().next().unwrap_or_default().split(' ').map(str::to_owned);
    Ok(Asked {
        method: first.next().unwrap_or_default(),
        target: first.next().unwrap_or_default(),
        authorization: value("authorization"),
        body: String::from_utf8_lossy(&body).into_owned(),
    })
}

fn handle(mut stream: TcpStream, stage: &Mutex<Stage>, stop: &AtomicBool) -> io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    stream.set_write_timeout(Some(Duration::from_secs(5)))?;
    let asked = heard(&mut stream)?;
    let url = Url::parse(&format!("http://{}{}", stream.local_addr()?, asked.target)).map_err(io::Error::other)?;
    let gateway = url.path().strip_prefix("/gateway");
    let path = gateway.unwrap_or(url.path()).to_owned();
    let (probe, chat_only) = (asked.body.trim() == "{}", gateway.is_some() && lock(stage).chat_only);
    match (asked.method.as_str(), path.as_str()) {
        ("POST", "/v1/responses") if !probe && !chat_only => return generate(stream, &asked, stage, stop, false),
        ("POST", "/v1/chat/completions") if gateway.is_some() => return generate(stream, &asked, stage, stop, true),
        _ => {}
    }
    let mut fields: BTreeMap<String, String> = url.query_pairs().into_owned().collect();
    fields.extend(url::form_urlencoded::parse(asked.body.as_bytes()).into_owned());
    while url.path().ends_with("/token") && lock(stage).held && !stop.load(Ordering::Acquire) {
        thread::sleep(Duration::from_millis(5));
    }
    while url.path().ends_with("/revoke") && lock(stage).lingering && !stop.load(Ordering::Acquire) {
        thread::sleep(Duration::from_millis(5));
    }
    let mut stage = lock(stage);
    let bearer = stage.carried(asked.authorization.as_deref());
    let mut place = None;
    let (status, body) = match (asked.method.as_str(), path.as_str()) {
        ("GET", "/api/accounts/authorize") => match stage.authorize(&fields) {
            Ok(back) => {
                place = Some(back);
                (302, Value::Null)
            }
            Err(why) => (400, json!({"error": "invalid_request", "error_description": why})),
        },
        ("POST", "/api/accounts/oauth/token") => stage.exchange(&fields),
        ("GET", "/.well-known/jwks.json") => (200, listed_keys()),
        ("GET", "/.well-known/openid-configuration") => {
            let revocation = stage.discovery.clone().unwrap_or_else(|| format!("{}/api/accounts/oauth/revoke", url.origin().ascii_serialization()));
            (200, json!({"issuer": "https://auth.openai.com", "revocation_endpoint": revocation}))
        }
        ("POST", "/api/accounts/oauth/revoke") => match stage.revocation {
            Some(status) => (status, json!({"error": "server_error"})),
            None => {
                if let Some(session) = fields.get("token").and_then(|token| stage.refresh.remove(token)) {
                    stage.access.retain(|_, held| held.client != session.client || held.person != session.person);
                }
                (200, Value::Null)
            }
        },
        ("GET", "/v1/models") => stage.offered(bearer, asked.authorization.as_deref()),
        ("POST", "/v1/responses") if !chat_only => stage.probed(bearer, asked.authorization.as_deref()),
        _ => (404, json!({"error": {"message": "There is nothing here"}})),
    };
    stage.seen.push(Seen { method: asked.method, path: url.path().to_owned(), bearer, fields, status });
    drop(stage);
    let body = if body.is_null() { String::new() } else { body.to_string() };
    let place = place.map(|place| format!("Location: {place}\r\n")).unwrap_or_default();
    write!(stream, "HTTP/1.1 {status} Replay\r\n{place}Content-Type: application/json\r\nx-request-id: req_replay\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len())?;
    stream.flush()
}

fn lock(stage: &Mutex<Stage>) -> MutexGuard<'_, Stage> {
    stage.lock().unwrap_or_else(|held| held.into_inner())
}

impl Fake {
    pub(crate) fn start() -> io::Result<Self> {
        signer();
        let listener = TcpListener::bind(("127.0.0.1", 0))?;
        let address = listener.local_addr()?;
        let (stage, stop) = (Arc::new(Mutex::new(Stage::new())), Arc::new(AtomicBool::new(false)));
        let (seen, over) = (stage.clone(), stop.clone());
        let worker = thread::Builder::new().name("openai-replay".into()).spawn(move || {
            for stream in listener.incoming() {
                if over.load(Ordering::Acquire) {
                    break;
                }
                let Ok(stream) = stream else { break };
                let (seen, over) = (seen.clone(), over.clone());
                thread::spawn(move || handle(stream, &seen, &over));
            }
        })?;
        Ok(Self { address, stage, stop, worker: Some(worker) })
    }

    pub(crate) fn base(&self) -> String {
        format!("http://{}/", self.address)
    }

    pub(crate) fn set<R>(&self, set: impl FnOnce(&mut Stage) -> R) -> R {
        set(&mut lock(&self.stage))
    }

    pub(crate) fn seen(&self) -> Vec<Seen> {
        self.set(|stage| stage.seen.clone())
    }

    pub(crate) fn generations(&self) -> Vec<Generation> {
        self.set(|stage| stage.generations.clone())
    }

    pub(crate) fn answer(&self, script: Script) {
        self.set(|stage| stage.scripts.push_back(script));
    }

    pub(crate) fn asked(&self, path: &str) -> usize {
        self.seen().iter().filter(|seen| seen.path.ends_with(path)).count()
    }

    pub(crate) fn secrets(&self) -> Vec<String> {
        self.set(|stage| stage.given.iter().chain(&stage.keys).cloned().collect())
    }
}

impl Drop for Fake {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        let _ = TcpStream::connect(self.address);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

pub(crate) fn fetched(url: &str) -> Result<(u16, String, String), String> {
    let url = Url::parse(url).map_err(|error| error.to_string())?;
    let (host, port) = (url.host_str().ok_or("no host")?, url.port().ok_or("no port")?);
    let target = &url[url::Position::BeforePath..];
    request(host, port, &format!("GET {target} HTTP/1.1\r\nHost: {host}:{port}\r\nConnection: close\r\n\r\n"))
}

pub(crate) fn request(host: &str, port: u16, text: &str) -> Result<(u16, String, String), String> {
    let say = |error: io::Error| error.to_string();
    let mut stream = TcpStream::connect((host, port)).map_err(say)?;
    stream.set_read_timeout(Some(Duration::from_secs(5))).map_err(say)?;
    stream.write_all(text.as_bytes()).map_err(say)?;
    let mut answer = String::new();
    stream.read_to_string(&mut answer).map_err(say)?;
    let (head, body) = answer.split_once("\r\n\r\n").ok_or("The answer has no end to its head")?;
    let status = head.split(' ').nth(1).and_then(|status| status.parse().ok()).unwrap_or(0);
    Ok((status, head.to_owned(), body.to_owned()))
}

pub(crate) fn sent_back(url: &str) -> Result<String, String> {
    let (status, head, body) = fetched(url)?;
    let back = head.lines().find_map(|line| line.strip_prefix("Location: "));
    back.filter(|_| status == 302).map(str::to_owned).ok_or_else(|| format!("The sign-in page answered {status}: {body}"))
}

pub(crate) fn browse(url: &str) -> Result<String, String> {
    let (status, _, page) = fetched(&sent_back(url)?)?;
    if status == 200 { Ok(page) } else { Err(format!("The way back answered {status}")) }
}
