use super::{
    stream::{End, Events, Writing},
    trouble::{Kind, Said, Trouble, clean, code, traced},
    wire::{self, LATER, Route, Service, reason},
};
use crate::reader::{Flight, Means, Model};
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
const ONCE: &str = "Nothing was asked again by itself. Generate walkthrough asks for a new one.";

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

fn counted(who: &str) -> String {
    format!("What {who} had already written may count toward your usage.")
}

fn whom(own: Option<&str>) -> String {
    own.map_or_else(|| "OpenAI at api.openai.com".to_owned(), str::to_owned)
}

pub(super) fn cancelled() -> Trouble {
    Trouble::new(Kind::Cancelled, "The walkthrough was cancelled.", "")
}

fn minutes(time: Duration) -> String {
    match time.as_secs() {
        0..=1 => "a moment".to_owned(),
        seconds @ 2..120 => format!("{seconds} seconds"),
        seconds => format!("{} minutes", seconds.div_ceil(60)),
    }
}

fn unreached(error: &ureq::Error, began: bool, gone: bool, own: Option<&str>) -> Trouble {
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
    Trouble::new(Kind::Cut, format!("The request was sent, but no answer came back. {}", reason(error)), format!("{unsure} {ONCE}"))
}

fn cut(error: &io::Error, patience: &Patience, who: &str) -> Trouble {
    let inner = error.get_ref().and_then(|error| error.downcast_ref::<ureq::Error>());
    let why = match inner {
        Some(ureq::Error::Timeout(Timeout::Global)) => format!("It was still being written after {}, which is as long as FastKraken waits.", minutes(patience.overall)),
        Some(ureq::Error::Timeout(_)) => format!("{who} sent nothing more for {}.", minutes(patience.idle)),
        Some(error) => reason(error),
        None => format!("The connection failed ({}).", error.kind()),
    };
    interrupted(&why, who)
}

pub(super) fn interrupted(why: &str, who: &str) -> Trouble {
    Trouble::new(Kind::Cut, format!("The article stopped before its end, so it is not shown. {why}"), format!("{} {ONCE}", counted(who)))
}

fn garbled(who: &str) -> Trouble {
    let what = format!("{who}'s answer was not in the form FastKraken expects, so no article can be shown.");
    Trouble::new(Kind::Cut, what, format!("{} If it keeps happening, this version of FastKraken may no longer match {who}'s service.", counted(who)))
}

fn ended(asked: &Asked, end: End, request: Option<&str>, own: Option<&str>) -> Result<String, Trouble> {
    let who = own.unwrap_or("OpenAI");
    match end {
        End::Whole(text) => Ok(text),
        End::Declined(words) => {
            let what = format!("{who}'s model declined to write about these changes.");
            let words = clean(&words, &[asked.bearer]);
            Err(Trouble::new(Kind::Content, what, "Untick what may have caused it, or choose another model.").answered(format!("It said: “{words}”")))
        }
        End::Failed(said) => {
            let said = Said { request: request.map(str::to_owned), who: own.map(str::to_owned), ..*said };
            let mut trouble = refused(asked, &said, None);
            trouble.what = format!("{} The article was not finished.", trouble.what);
            trouble.next = format!("{} {}", trouble.next, counted(who));
            if trouble.kind == Kind::Doubted {
                trouble.kind = Kind::Refused;
            }
            Err(trouble)
        }
        End::Short(reason) => Err(match reason.as_str() {
            "max_output_tokens" => Trouble::new(Kind::Cut, "The article was cut off, because the answer reached the longest one allowed. It is not shown.", format!("Write about fewer commits, or untick some of it. {}", counted(who))),
            "content_filter" => Trouble::new(Kind::Content, format!("{who}'s content filter stopped the article before its end."), format!("Untick what may have caused it, or choose another model. {}", counted(who))),
            other => {
                let why = code(other).map_or_else(|| format!("{who} gave no reason."), |code| format!("{who} gave the reason {code}."));
                interrupted(&why, who)
            }
        }),
        End::Long => Err(Trouble::new(
            Kind::Cut,
            format!("The article grew past {}, the longest FastKraken shows, so it was stopped there.", crate::conflict::size(asked.longest as u64)),
            format!("Another model may keep to the length it is asked for. {}", counted(who)),
        )),
        End::Garbled => Err(garbled(who)),
    }
}

pub(super) fn refused(asked: &Asked, said: &Said, wait: Option<u64>) -> Trouble {
    let model = &asked.model.name;
    let plan = asked.means == Means::Plan;
    let own = said.own().filter(|_| !plan);
    let who = own.unwrap_or("OpenAI");
    let ask = |about: &str| own.map(|own| format!("Ask whoever runs {own} {about}, or change the connection."));
    let too_much = said.message.as_deref().is_some_and(|text| text.to_ascii_lowercase().contains("request too large"));
    let about = said.param.as_deref().unwrap_or_default();
    let another = "Choose another model, then Generate walkthrough.";
    let soon = wait.filter(|wait| (1..=3600).contains(wait)).map(|wait| format!("Wait {wait} seconds, then try again."));
    let later = || soon.clone().unwrap_or_else(|| "Try again in a while.".to_owned());
    let unverified = said.message.as_deref().is_some_and(|text| text.to_ascii_lowercase().contains("must be verified"));
    let unrouted = own.is_some() && matches!(said.status, 404 | 405) && !said.coded(&["model_not_found"]) && about != "model";
    let (kind, what, next) = if plan && said.coded(DENIED) {
        return wire::denied(asked.means, said);
    } else if unverified {
        let next = match own {
            Some(own) => format!("Ask whoever runs {own} about it, or choose another model."),
            None => "Verify the organization at platform.openai.com, in Settings under General. It can take a while to count. Then choose Generate walkthrough again, or choose another model.".to_owned(),
        };
        (Kind::Model, format!("{who} lets only verified organizations use {model} this way, and the one behind this connection is not verified."), next)
    } else if said.coded(&["subscription_sharing_usage_limit_exceeded"]) {
        let what = "A usage limit was reached, so no walkthrough was written. It may be the limit of your ChatGPT plan, or one set for FastKraken.";
        (Kind::Limit, what.to_owned(), "Choose Manage usage to see which limit it was.".to_owned())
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
        (Kind::Large, what, "Untick some of it, read fewer commits, or choose another model.".to_owned())
    } else if said.status == 413 || said.coded(&["context_length_exceeded", "string_above_max_length"]) {
        (Kind::Large, format!("This is more than {model} can read at once."), "Untick some of it, read fewer commits, or choose another model.".to_owned())
    } else if unrouted {
        (Kind::Refused, format!("{who} has nothing at this endpoint that can write a walkthrough."), "Check the endpoint. It is usually the address that ends in /v1.".to_owned())
    } else if said.coded(&["model_not_found"]) || about == "model" || said.status == 404 {
        (Kind::Model, format!("{who} does not offer {model} to this connection."), another.to_owned())
    } else if said.coded(&["subscription_sharing_unsupported_capability"]) && about.is_empty() {
        (Kind::Model, format!("OpenAI does not let {model} write this with a ChatGPT plan."), another.to_owned())
    } else if said.coded(&["invalid_prompt", "bio_policy", "misalignment_policy_violation"]) {
        (Kind::Content, format!("{who}'s safety check turned this request down."), "Untick what may have caused it, or choose another model.".to_owned())
    } else if said.status == 400 && !about.is_empty() {
        let what = format!("{who} did not accept one setting of the request, {about}, for {model}.");
        (Kind::Model, what, another.to_owned())
    } else if said.status == 429 || said.coded(&["rate_limit_exceeded", "slow_down"]) {
        (Kind::Busy, format!("{who} is limiting requests for now."), soon.unwrap_or_else(|| "Wait a while, then try again.".to_owned()))
    } else if said.status >= 500 || said.coded(&["server_error", "server_is_overloaded"]) {
        (Kind::Busy, format!("{who} could not write the walkthrough just now."), format!("Nothing is lost here. {}", later()))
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
        (Kind::Refused, "This API key, or its project, may not ask for a walkthrough.".to_owned(), next)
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
        if flight.stopped() {
            return Err(cancelled());
        }
        let (own, who) = (self.own.as_deref(), self.name());
        let (path, body) = match route {
            Route::Responses => (RESPONSES, body(asked)),
            Route::Chat => (CHAT, chat(asked)),
        };
        let body = body.to_string();
        let agent = self.writer(patience);
        let line = agent.clone();
        flight.on_stop(move || line.shutdown());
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
            return Err(cancelled());
        }
        let mut response = answer.map_err(|error| unreached(&error, began, gone, own))?;
        let status = response.status().as_u16();
        let header = |name: &str| response.headers().get(name).and_then(|value| value.to_str().ok()).map(str::to_owned);
        let (request, kind) = (header("x-request-id").as_deref().and_then(code), header("content-type").unwrap_or_default());
        if status != 200 {
            let wait = wait(&response);
            let bytes = response.body_mut().with_config().limit(REPLY).read_to_vec().unwrap_or_default();
            let told = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
            return Err(refused(asked, &Said::read(status, &told, request, &[asked.bearer]).by(own), wait));
        }
        if !kind.split(';').next().is_some_and(|kind| kind.trim().eq_ignore_ascii_case("text/event-stream")) {
            return Err(garbled(who).traced_at(own, request.as_deref()));
        }
        if let Some(request) = &request {
            flight.trace(traced(own, request));
        }
        let end = listen(asked, response, patience, flight, route, who);
        end.and_then(|end| ended(asked, end, request.as_deref(), own)).map_err(|trouble| trouble.traced_at(own, request.as_deref()))
    }
}

fn listen(asked: &Asked, mut response: Response<Body>, patience: &Patience, flight: &Flight, route: Route, who: &str) -> Result<End, Trouble> {
    let secrets = [asked.bearer];
    let writing = Writing::new(asked.longest, &secrets);
    let (mut events, mut writing) = (Events::default(), if route == Route::Chat { writing.chatting() } else { writing });
    let mut reader = response.body_mut().as_reader();
    let mut part = [0; 16 * 1024];
    loop {
        let read = reader.read(&mut part);
        if flight.stopped() {
            return Err(cancelled());
        }
        match read {
            Ok(0) => return writing.closed().ok_or_else(|| interrupted("The connection ended early.", who)),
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
            Err(error) => return Err(cut(&error, patience, who)),
        }
    }
}
