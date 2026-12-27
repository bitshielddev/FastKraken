use super::{
    stream::{End, Events, Writing},
    trouble::{Kind, Said, Trouble, clean, code, traced},
    wire::{self, LATER, Route, Service, reason},
    wording::{self, Wording},
};
use crate::reader::{Flight, Letter, Means, Model, Shape, Task};
use serde_json::{Value, json};
use std::{
    io::{self, Read},
    sync::Mutex,
    time::Duration,
};
use ureq::{Agent, Body, SendBody, Timeout, http::Response};

pub(super) const RESPONSES: &str = "/responses";
pub(super) const CHAT: &str = "/chat/completions";
pub(super) const MOST: u64 = 64_000;
const DENIED: &[&str] = &[
    "subscription_sharing_user_not_eligible",
    "subscription_sharing_route_not_supported",
    "chatpass_v2_scope_not_authorized",
    "chatpass_v2_invalid_authorization_context",
];
const REPLY: u64 = 64 * 1024;
const NAMED: [&str; 3] = ["x-request-id", "x-oai-request-id", "openai-request-id"];
pub(super) const SENDS: usize = 3;
const CAPABILITY: &str = "subscription_sharing_unsupported_capability";
const SHAPED: [&str; 4] = ["json_schema", "response_format", "text.format", "structured output"];
const UNRELATED: &[&str] = &["context_length_exceeded", "string_above_max_length", "model_not_found", "invalid_prompt", "bio_policy", "misalignment_policy_violation"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Patience {
    pub(crate) connect: Duration,
    pub(crate) idle: Duration,
    pub(crate) overall: Duration,
}

pub(super) const PATIENCE: Patience = Patience { connect: Duration::from_secs(15), idle: Duration::from_secs(5 * 60), overall: Duration::from_secs(20 * 60) };

static HURRIED: Mutex<Option<Patience>> = Mutex::new(None);

pub(crate) fn hurry_replay(patience: Option<Patience>) {
    if crate::acceptance::replaying() {
        *HURRIED.lock().unwrap_or_else(|held| held.into_inner()) = patience;
    }
}

pub(super) fn patience() -> Patience {
    let hurried = *HURRIED.lock().unwrap_or_else(|held| held.into_inner());
    hurried.filter(|_| crate::acceptance::replaying()).unwrap_or(PATIENCE)
}

pub(super) struct Asked<'a> {
    pub(super) means: Means,
    pub(super) bearer: &'a str,
    pub(super) model: &'a Model,
    pub(super) instruction: &'a str,
    pub(super) input: &'a str,
    pub(super) longest: usize,
    pub(super) task: Task,
    pub(super) shape: Shape<'a>,
}

impl<'a> Asked<'a> {
    pub(super) fn new(means: Means, bearer: &'a str, model: &'a Model, letter: &Letter<'a>) -> Self {
        let Letter { instruction, input, longest, task, shape, .. } = *letter;
        Self { means, bearer, model, instruction, input, longest, task, shape }
    }

    fn words(&self) -> &'static Wording {
        wording::of(self.task)
    }
}

enum Reply {
    Whole(String),
    Unshaped(Trouble),
}

struct Given<'a> {
    left: &'a [u8],
    flight: &'a Flight,
}

impl Read for Given<'_> {
    fn read(&mut self, into: &mut [u8]) -> io::Result<usize> {
        if self.flight.stopped() {
            return Err(io::ErrorKind::ConnectionAborted.into());
        }
        let count = self.left.read(into)?;
        if count > 0 {
            self.flight.sending();
        }
        if self.left.is_empty() {
            self.flight.sent();
        }
        Ok(count)
    }
}

pub(super) fn body(asked: &Asked) -> Value {
    let mut body = json!({
        "model": asked.model.slug,
        "instructions": asked.instruction,
        "input": [{"role": "user", "content": asked.input}],
        "store": false,
        "stream": true,
    });
    if asked.means == Means::Key {
        body["max_output_tokens"] = json!(MOST);
    }
    body
}

pub(super) fn chat(asked: &Asked) -> Value {
    json!({
        "model": asked.model.slug,
        "messages": [{"role": "system", "content": asked.instruction}, {"role": "user", "content": asked.input}],
        "store": false,
        "stream": true,
        "max_completion_tokens": MOST,
    })
}

pub(super) fn written(asked: &Asked, route: Route, shaped: bool) -> String {
    let mut text = match route {
        Route::Responses => body(asked),
        Route::Chat => chat(asked),
    }
    .to_string();
    if let (true, Shape::Json { name, schema }) = (shaped, asked.shape) {
        let named = format!(r#""name":"{name}","strict":true,"schema":{schema}"#);
        text.pop();
        text.push_str(&match route {
            Route::Responses => format!(r#","text":{{"format":{{"type":"json_schema",{named}}}}}}}"#),
            Route::Chat => format!(r#","response_format":{{"type":"json_schema","json_schema":{{{named}}}}}}}"#),
        });
    }
    text
}

fn turns_down_shape(status: u16, told: &Value, said: &Said, means: Means) -> bool {
    if !matches!(status, 400 | 422) || said.coded(UNRELATED) {
        return false;
    }
    let setting = |name: &str| name == "text" || name.starts_with("text.") || name.starts_with("response_format");
    let about = [&told["error"]["param"], &told["param"]].into_iter().find_map(|param| param.as_str()).filter(|param| !param.is_empty());
    if let Some(about) = about.filter(|about| *about != "model") {
        return setting(about);
    }
    if about.is_none() && means == Means::Plan && said.coded(&[CAPABILITY]) {
        return true;
    }
    let names = |text: &str| {
        let text = text.to_ascii_lowercase();
        SHAPED.iter().any(|name| text.contains(name)) && !text.contains("context length")
    };
    let sentences = [&told["error"]["message"], &told["error"], &told["detail"], &told["message"]];
    let mut faults = told["detail"].as_array().into_iter().flatten();
    sentences.iter().any(|text| text.as_str().is_some_and(names))
        || faults.any(|fault| fault["loc"].as_array().into_iter().flatten().find(|part| *part != "body").and_then(Value::as_str).is_some_and(setting))
}

fn once(task: Task, sends: usize) -> String {
    let button = wording::of(task).button;
    match (task, sends) {
        (Task::Split, 2..) => {
            let (often, first) = if sends == 2 { ("twice", "the first was") } else { ("three times", "the first two were") };
            format!("The request was sent {often}, because {first} turned away. Nothing more is sent until you choose {button}.")
        }
        _ => format!("Nothing was asked again by itself. {button} asks for a new one."),
    }
}

fn counted(who: &str) -> String {
    format!("What {who} had already written may count toward your usage.")
}

fn whom(own: Option<&str>) -> String {
    own.map_or_else(|| "OpenAI at api.openai.com".to_owned(), str::to_owned)
}

pub(super) fn cancelled(task: Task) -> Trouble {
    Trouble::new(Kind::Cancelled, wording::of(task).cancelled, "")
}

fn minutes(time: Duration) -> String {
    match time.as_secs() {
        0..=1 => "a moment".to_owned(),
        seconds @ 2..120 => format!("{seconds} seconds"),
        seconds => format!("{} minutes", seconds.div_ceil(60)),
    }
}

fn unreached(task: Task, sends: usize, error: &ureq::Error, began: bool, gone: bool, own: Option<&str>) -> Trouble {
    let who = own.unwrap_or("OpenAI");
    let shut = match error {
        ureq::Error::Io(error) => error.kind() == io::ErrorKind::BrokenPipe || (!gone && error.kind() == io::ErrorKind::ConnectionReset),
        _ => false,
    };
    if began && shut {
        let what = format!("{who} closed the connection before the whole request had arrived, so nothing was written. It may have turned the request down, but FastKraken could not read the reason.");
        return Trouble::new(Kind::Cut, what, "Try again. If it keeps happening, send less, or choose Check in Preferences, under OpenAI, to see whether the connection still works.");
    }
    if !began {
        return Trouble::new(Kind::Unreachable, format!("FastKraken could not send the request to {}. {}", whom(own), reason(error)), "Check your internet connection, then try again.");
    }
    if !gone {
        let what = format!("FastKraken could not send the whole request to {}. {}", whom(own), reason(error));
        return Trouble::new(Kind::Unreachable, what, "Part of the changes may have arrived there. Check your internet connection, then try again.");
    }
    let unsure = format!("FastKraken cannot tell whether {who} had begun, so it may count toward your usage.");
    Trouble::new(Kind::Cut, format!("The request was sent, but no answer came back. {}", reason(error)), format!("{unsure} {}", once(task, sends)))
}

fn cut(task: Task, sends: usize, error: &io::Error, patience: &Patience, who: &str) -> Trouble {
    let inner = error.get_ref().and_then(|error| error.downcast_ref::<ureq::Error>());
    let why = match inner {
        Some(ureq::Error::Timeout(Timeout::Global)) => format!("It was still being written after {}, which is as long as FastKraken waits.", minutes(patience.overall)),
        Some(ureq::Error::Timeout(_)) => format!("{who} sent nothing more for {}.", minutes(patience.idle)),
        Some(error) => reason(error),
        None => format!("The connection failed ({}).", error.kind()),
    };
    interrupted(task, sends, &why, who)
}

pub(super) fn interrupted(task: Task, sends: usize, why: &str, who: &str) -> Trouble {
    Trouble::new(Kind::Cut, format!("{} {why}", wording::of(task).stopped), format!("{} {}", counted(who), once(task, sends)))
}

fn garbled(task: Task, who: &str, why: String) -> Trouble {
    let what = format!("{who}'s answer was not in the form FastKraken expects, {}.", wording::of(task).unread);
    Trouble::new(Kind::Cut, what, format!("{} If it keeps happening, this version of FastKraken may no longer match {who}'s service.", counted(who))).answered(why)
}

fn ended(asked: &Asked, sends: usize, end: End, request: Option<&str>, own: Option<&str>) -> Result<String, Trouble> {
    let who = own.unwrap_or("OpenAI");
    let words = asked.words();
    match end {
        End::Whole(text) => Ok(text),
        End::Declined(told) => {
            let what = format!("{who}'s model {}.", words.declined);
            let told = clean(&told, &[asked.bearer]);
            Err(Trouble::new(Kind::Content, what, format!("{}, or choose another model.", words.avoid)).answered(format!("It said: “{told}”")))
        }
        End::Failed(said) => {
            let said = Said { request: request.map(str::to_owned), who: own.map(str::to_owned), ..*said };
            let mut trouble = refused(asked, &said, None);
            trouble.what = format!("{} {}", trouble.what, words.unfinished);
            trouble.next = format!("{} {}", trouble.next, counted(who));
            if trouble.kind == Kind::Doubted {
                trouble.kind = Kind::Refused;
            }
            Err(trouble)
        }
        End::Short(reason) => Err(match reason.as_str() {
            "max_output_tokens" => Trouble::new(Kind::Cut, words.cut_off, format!("{} {}", words.shorter, counted(who))),
            "content_filter" => Trouble::new(Kind::Content, format!("{who}'s content filter {}.", words.filtered), format!("{}, or choose another model. {}", words.avoid, counted(who))),
            other => {
                let why = code(other).map_or_else(|| format!("{who} gave no reason."), |code| format!("{who} gave the reason {code}."));
                interrupted(asked.task, sends, &why, who)
            }
        }),
        End::Long => Err(Trouble::new(
            Kind::Cut,
            format!("{} {}, {}, so it was stopped there.", words.grew, crate::conflict::size(asked.longest as u64), words.longest),
            format!("{} {}", words.briefer, counted(who)),
        )),
        End::Blank => Err(Trouble::new(Kind::Cut, format!("{who} sent nothing but empty space for a long time, so the answer was stopped there."), format!("{} {}", counted(who), once(asked.task, sends)))),
        End::Garbled(why) => Err(garbled(asked.task, who, why)),
    }
}

pub(super) fn refused(asked: &Asked, said: &Said, wait: Option<u64>) -> Trouble {
    let (model, words) = (&asked.model.name, asked.words());
    let plan = asked.means == Means::Plan;
    let own = said.own().filter(|_| !plan);
    let who = own.unwrap_or("OpenAI");
    let ask = |about: &str| own.map(|own| format!("Ask whoever runs {own} {about}, or change the connection."));
    let too_much = said.message.as_deref().is_some_and(|text| text.to_ascii_lowercase().contains("request too large"));
    let about = said.param.as_deref().unwrap_or_default();
    let another = format!("Choose another model, then {}.", words.button);
    let soon = wait.filter(|wait| (1..=3600).contains(wait)).map(|wait| format!("Wait {wait} seconds, then try again."));
    let later = || soon.clone().unwrap_or_else(|| "Try again in a while.".to_owned());
    let unverified = said.message.as_deref().is_some_and(|text| text.to_ascii_lowercase().contains("must be verified"));
    let unrouted = own.is_some() && matches!(said.status, 404 | 405) && !said.coded(&["model_not_found"]) && about != "model";
    let (kind, what, next) = if plan && said.coded(DENIED) {
        return wire::denied(asked.means, said);
    } else if unverified {
        let next = match own {
            Some(own) => format!("Ask whoever runs {own} about it, or choose another model."),
            None => format!("Verify the organization at platform.openai.com, in Settings under General. It can take a while to count. Then choose {} again, or choose another model.", words.button),
        };
        (Kind::Model, format!("{who} lets only verified organizations use {model} this way, and the one behind this connection is not verified."), next)
    } else if said.coded(&["subscription_sharing_usage_limit_exceeded"]) {
        let what = format!("A usage limit was reached, {}. It may be the limit of your ChatGPT plan, or one set for FastKraken.", words.nothing);
        (Kind::Limit, what, "Choose Manage usage to see which limit it was.".to_owned())
    } else if said.coded(&["subscription_sharing_usage_unavailable", "subscription_sharing_user_unavailable"]) {
        (Kind::Busy, "OpenAI could not check the usage of your ChatGPT plan just now.".to_owned(), later())
    } else if said.coded(&["credit_balance_exhausted", "insufficient_quota"]) {
        let what = match own {
            Some(own) => format!("The account behind this API key at {own} has no credit left. A ChatGPT plan does not pay for API keys."),
            None => "The OpenAI account behind this API key has no credit left. A ChatGPT plan does not pay for API keys.".to_owned(),
        };
        (Kind::Funds, what, ask("for more").unwrap_or_else(|| "Choose Open billing to add credit, or change the connection.".to_owned()))
    } else if said.coded(&["organization_spend_limit_exceeded", "project_spend_limit_exceeded", "api_key_spend_limit_exceeded", "organization_usage_limit_exceeded"]) {
        let whose = match said.code.as_deref() {
            Some("project_spend_limit_exceeded") => "the project",
            Some("api_key_spend_limit_exceeded") => "this API key",
            _ => "the organization",
        };
        (Kind::Spend, format!("The spending limit set for {whose} at {who} was reached."), ask("about it").unwrap_or_else(|| "Choose Open limits to see it, or change the connection.".to_owned()))
    } else if too_much {
        let what = format!("This is more than your {who} account may send to this model in one minute.");
        (Kind::Large, what, words.lighten.to_owned())
    } else if said.status == 413 || said.coded(&["context_length_exceeded", "string_above_max_length"]) {
        (Kind::Large, format!("This is more than {model} can read at once."), words.lighten.to_owned())
    } else if unrouted {
        (Kind::Refused, format!("{who} has nothing at this endpoint that {}.", words.able), "Check the endpoint. It is usually the address that ends in /v1.".to_owned())
    } else if said.coded(&["model_not_found"]) || about == "model" || said.status == 404 {
        (Kind::Model, format!("{who} does not offer {model} to this connection."), another)
    } else if said.coded(&[CAPABILITY]) && about.is_empty() {
        (Kind::Model, format!("OpenAI does not let {model} {}.", words.with_plan), another)
    } else if said.coded(&["invalid_prompt", "bio_policy", "misalignment_policy_violation"]) {
        (Kind::Content, format!("{who}'s safety check turned this request down."), format!("{}, or choose another model.", words.avoid))
    } else if said.status == 400 && !about.is_empty() {
        let what = format!("{who} did not accept one setting of the request, {about}, for {model}.");
        (Kind::Model, what, another)
    } else if said.status == 429 || said.coded(&["rate_limit_exceeded", "slow_down"]) {
        (Kind::Busy, format!("{who} is limiting requests for now."), soon.unwrap_or_else(|| "Wait a while, then try again.".to_owned()))
    } else if said.status >= 500 || said.coded(&["server_error", "server_is_overloaded"]) {
        (Kind::Busy, format!("{who} could not {} just now.", words.doing), format!("Nothing is lost here. {}", later()))
    } else if plan && said.status == 401 {
        let next = "Disconnect this connection and sign in again. If it keeps happening, this version of FastKraken may no longer match OpenAI's service.";
        (Kind::Doubted, "OpenAI did not accept this ChatGPT sign-in, even after renewing it.".to_owned(), next.to_owned())
    } else if plan && said.status == 403 {
        return wire::denied(asked.means, said);
    } else if said.coded(&["invalid_api_key"]) {
        return wire::denied(asked.means, &Said { status: 401, ..said.clone() });
    } else if said.status == 401 {
        let next = match own {
            Some(own) => format!("Check the key with whoever runs {own}, or change the connection."),
            None => "Its organization or the network you are on may not be allowed. Check the key at platform.openai.com, or change the connection.".to_owned(),
        };
        (Kind::Refused, format!("{who} did not let this API key in."), next)
    } else if said.status == 403 {
        let next = ask("to let the key write model responses").unwrap_or_else(|| "At platform.openai.com, let the key write model responses, or change the connection.".to_owned());
        (Kind::Refused, format!("This API key, or its project, {}.", words.barred), next)
    } else {
        (Kind::Other, format!("{who} did not accept the request."), LATER.to_owned())
    };
    Trouble::new(kind, what, next).answered(said.text())
}

fn wait(response: &Response<Body>) -> Option<u64> {
    response.headers().get("retry-after")?.to_str().ok()?.trim().parse().ok()
}

impl Service {
    fn writer(&self, patience: &Patience) -> Agent {
        wire::safe(self.local())
            .timeout_connect(Some(patience.connect))
            .timeout_resolve(Some(patience.connect))
            .timeout_send_body(Some(patience.idle))
            .timeout_recv_response(Some(patience.idle))
            .timeout_per_read(Some(patience.idle))
            .timeout_global(Some(patience.overall))
            .build()
            .into()
    }

    fn way(&self, asked: &Asked) -> Result<Route, Trouble> {
        if self.own.is_none() || asked.means == Means::Plan {
            return Ok(Route::Responses);
        }
        if let Some(route) = self.route() {
            return Ok(route);
        }
        let (status, said) = match self.probe(&format!("{}{RESPONSES}", self.api), asked.bearer) {
            Ok(found) => found,
            Err(trouble) if trouble.kind == Kind::Unreachable => return Err(trouble),
            Err(_) => return Ok(Route::Responses),
        };
        if matches!(status, 401 | 403) {
            return Err(refused(asked, &said, None));
        }
        let missing = matches!(status, 404 | 405) && !said.coded(&["model_not_found"]) && said.param.as_deref() != Some("model");
        let route = if missing { Route::Chat } else { Route::Responses };
        if missing || matches!(status, 400 | 422) {
            self.found(route);
        }
        Ok(route)
    }

    pub(super) fn generate(&self, asked: &Asked, patience: &Patience, flight: &Flight) -> Result<String, Trouble> {
        self.allowed()?;
        let route = self.way(asked)?;
        let (means, model) = (asked.means, &asked.model.slug);
        let shaped = matches!(asked.shape, Shape::Json { .. }) && self.shapes(route, means, model);
        let trouble = match self.deliver(asked, route, shaped, patience, flight)? {
            Reply::Whole(text) => return Ok(text),
            Reply::Unshaped(trouble) => trouble,
        };
        self.unshape(route, means, model);
        if flight.sends() >= SENDS {
            return Err(trouble);
        }
        match self.deliver(asked, route, false, patience, flight)? {
            Reply::Whole(text) => Ok(text),
            Reply::Unshaped(trouble) => Err(trouble),
        }
    }

    fn deliver(&self, asked: &Asked, route: Route, shaped: bool, patience: &Patience, flight: &Flight) -> Result<Reply, Trouble> {
        if flight.stopped() {
            return Err(cancelled(asked.task));
        }
        let (own, who) = (self.own.as_deref(), self.name());
        let path = match route {
            Route::Responses => RESPONSES,
            Route::Chat => CHAT,
        };
        let body = written(asked, route, shaped);
        let agent = self.writer(patience);
        let line = agent.clone();
        flight.on_stop(move || line.shutdown());
        flight.leaves();
        let mut given = Given { left: body.as_bytes(), flight };
        let answer = agent
            .post(format!("{}{path}", self.api))
            .header("Authorization", format!("Bearer {}", asked.bearer))
            .header("Content-Type", "application/json")
            .header("Accept", "text/event-stream")
            .header("Content-Length", body.len().to_string())
            .send(SendBody::from_reader(&mut given));
        let (began, gone) = (given.left.len() < body.len(), given.left.is_empty());
        if flight.stopped() {
            return Err(cancelled(asked.task));
        }
        let mut response = answer.map_err(|error| unreached(asked.task, flight.sends(), &error, began, gone, own))?;
        let status = response.status().as_u16();
        let header = |name: &str| response.headers().get(name).and_then(|value| value.to_str().ok()).map(str::to_owned);
        let request = NAMED.iter().find_map(|name| header(name).as_deref().and_then(code));
        let kind = header("content-type").map(|kind| clean(kind.split(';').next().unwrap_or_default().trim(), &[asked.bearer]));
        if status != 200 {
            let wait = wait(&response);
            let bytes = response.body_mut().with_config().limit(REPLY).read_to_vec().unwrap_or_default();
            if flight.stopped() {
                return Err(cancelled(asked.task));
            }
            let told = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
            let said = Said::read(status, &told, request, &[asked.bearer]).by(own);
            let trouble = refused(asked, &said, wait);
            return if shaped && turns_down_shape(status, &told, &said, asked.means) { Ok(Reply::Unshaped(trouble)) } else { Err(trouble) };
        }
        if let Some(request) = &request {
            flight.trace(traced(own, request));
        }
        let end = listen(asked, response, patience, flight, route, who, kind.as_deref().filter(|kind| !kind.is_empty()));
        end.and_then(|end| ended(asked, flight.sends(), end, request.as_deref(), own)).map(Reply::Whole).map_err(|trouble| trouble.traced_at(own, request.as_deref()))
    }
}

fn listen(asked: &Asked, mut response: Response<Body>, patience: &Patience, flight: &Flight, route: Route, who: &str, kind: Option<&str>) -> Result<End, Trouble> {
    let secrets = [asked.bearer];
    let writing = Writing::new(asked.longest, &secrets);
    let writing = if asked.shape == Shape::Free { writing } else { writing.shaped() };
    let (mut events, mut writing) = (Events::default(), if route == Route::Chat { writing.chatting() } else { writing });
    let mut reader = response.body_mut().as_reader();
    let mut part = [0; 16 * 1024];
    loop {
        let read = reader.read(&mut part);
        if flight.stopped() {
            return Err(cancelled(asked.task));
        }
        match read {
            Ok(0) if !writing.begun() && events.foreign() => {
                let kind = kind.map(|kind| format!(", but {kind}")).unwrap_or_default();
                return Ok(End::Garbled(format!("It was not a stream of events{kind}.")));
            }
            Ok(0) => return writing.closed().ok_or_else(|| interrupted(asked.task, flight.sends(), "The connection ended early.", who)),
            Ok(count) => {
                let end = events.take(&part[..count], |name, data| writing.hear(name, data));
                if writing.begun() {
                    flight.accepted();
                }
                if writing.words() > 0 {
                    flight.wrote(writing.words());
                }
                if let Some(end) = end {
                    return Ok(end);
                }
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(cut(asked.task, flight.sends(), &error, patience, who)),
        }
    }
}
