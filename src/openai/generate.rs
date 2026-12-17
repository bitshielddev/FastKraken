use super::{
    stream::{End, Events, Writing},
    trouble::{Kind, Said, Trouble, clean, code},
    wire::{self, LATER, Service, reason},
};
use crate::reader::{Flight, Means, Model};
use serde_json::{Value, json};
use std::{
    io::{self, Read},
    sync::Mutex,
    time::Duration,
};
use ureq::{Agent, Body, SendBody, Timeout, http::Response};

pub(super) const RESPONSES: &str = "/v1/responses";
pub(super) const MOST: u64 = 64_000;
const DENIED: &[&str] = &[
    "subscription_sharing_user_not_eligible",
    "subscription_sharing_route_not_supported",
    "chatpass_v2_scope_not_authorized",
    "chatpass_v2_invalid_authorization_context",
];
const REPLY: u64 = 64 * 1024;
const COUNTED: &str = "What OpenAI had already written may count toward your usage.";
const UNSURE: &str = "FastKraken cannot tell whether OpenAI had begun, so it may count toward your usage.";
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

fn unreached(error: &ureq::Error, began: bool, gone: bool) -> Trouble {
    let shut = match error {
        ureq::Error::Io(error) => error.kind() == io::ErrorKind::BrokenPipe || (!gone && error.kind() == io::ErrorKind::ConnectionReset),
        _ => false,
    };
    if began && shut {
        let what = "OpenAI closed the connection before the whole request had arrived, so nothing was written. It may have turned the request down, but FastKraken could not read the reason.";
        return Trouble::new(Kind::Cut, what, "Try again. If it keeps happening, send less, or choose Check in Preferences, under OpenAI, to see whether the connection still works.");
    }
    if !began {
        return Trouble::new(Kind::Unreachable, format!("FastKraken could not send the request to OpenAI at api.openai.com. {}", reason(error)), "Check your internet connection, then try again.");
    }
    if !gone {
        let what = format!("FastKraken could not send the whole request to OpenAI at api.openai.com. {}", reason(error));
        return Trouble::new(Kind::Unreachable, what, "Part of the changes may have arrived there. Check your internet connection, then try again.");
    }
    Trouble::new(Kind::Cut, format!("The request was sent, but no answer came back. {}", reason(error)), format!("{UNSURE} {ONCE}"))
}

fn cut(error: &io::Error, patience: &Patience) -> Trouble {
    let inner = error.get_ref().and_then(|error| error.downcast_ref::<ureq::Error>());
    let why = match inner {
        Some(ureq::Error::Timeout(Timeout::Global)) => format!("It was still being written after {}, which is as long as FastKraken waits.", minutes(patience.overall)),
        Some(ureq::Error::Timeout(_)) => format!("OpenAI sent nothing more for {}.", minutes(patience.idle)),
        Some(error) => reason(error),
        None => format!("The connection failed ({}).", error.kind()),
    };
    interrupted(&why)
}

pub(super) fn interrupted(why: &str) -> Trouble {
    Trouble::new(Kind::Cut, format!("The article stopped before its end, so it is not shown. {why}"), format!("{COUNTED} {ONCE}"))
}

fn garbled() -> Trouble {
    Trouble::new(Kind::Cut, "OpenAI's answer was not in the form FastKraken expects, so no article can be shown.", format!("{COUNTED} If it keeps happening, this version of FastKraken may no longer match OpenAI's service."))
}

fn traced(mut trouble: Trouble, request: Option<&str>) -> Trouble {
    if let Some(request) = request.filter(|request| trouble.kind != Kind::Cancelled && !trouble.text().contains(*request)) {
        let parts = [trouble.answer.take(), Some(format!("OpenAI's ID for the request is {request}."))];
        trouble.answer = Some(parts.into_iter().flatten().collect::<Vec<_>>().join(" "));
    }
    trouble
}

fn ended(asked: &Asked, end: End, request: Option<&str>) -> Result<String, Trouble> {
    match end {
        End::Whole(text) => Ok(text),
        End::Declined(words) => {
            let what = "OpenAI's model declined to write about these changes.";
            let words = clean(&words, &[asked.bearer]);
            Err(Trouble::new(Kind::Content, what, "Untick what may have caused it, or choose another model.").answered(format!("It said: “{words}”")))
        }
        End::Failed(said) => {
            let said = Said { request: request.map(str::to_owned), ..*said };
            let mut trouble = refused(asked, &said, None);
            trouble.what = format!("{} The article was not finished.", trouble.what);
            trouble.next = format!("{} {COUNTED}", trouble.next);
            if trouble.kind == Kind::Doubted {
                trouble.kind = Kind::Refused;
            }
            Err(trouble)
        }
        End::Short(reason) => Err(match reason.as_str() {
            "max_output_tokens" => Trouble::new(Kind::Cut, "The article was cut off, because the answer reached the longest one allowed. It is not shown.", format!("Write about fewer commits, or untick some of it. {COUNTED}")),
            "content_filter" => Trouble::new(Kind::Content, "OpenAI's content filter stopped the article before its end.", format!("Untick what may have caused it, or choose another model. {COUNTED}")),
            other => {
                let why = code(other).map_or_else(|| "OpenAI gave no reason.".to_owned(), |code| format!("OpenAI gave the reason {code}."));
                interrupted(&why)
            }
        }),
        End::Long => Err(Trouble::new(
            Kind::Cut,
            format!("The article grew past {}, the longest FastKraken shows, so it was stopped there.", crate::conflict::size(asked.longest as u64)),
            format!("Another model may keep to the length it is asked for. {COUNTED}"),
        )),
        End::Garbled => Err(garbled()),
    }
}

pub(super) fn refused(asked: &Asked, said: &Said, wait: Option<u64>) -> Trouble {
    let model = &asked.model.name;
    let plan = asked.means == Means::Plan;
    let too_much = said.message.as_deref().is_some_and(|text| text.to_ascii_lowercase().contains("request too large"));
    let about = said.param.as_deref().unwrap_or_default();
    let another = "Choose another model, then Generate walkthrough.";
    let soon = wait.filter(|wait| (1..=3600).contains(wait)).map(|wait| format!("Wait {wait} seconds, then try again."));
    let later = || soon.clone().unwrap_or_else(|| "Try again in a while.".to_owned());
    let unverified = said.message.as_deref().is_some_and(|text| text.to_ascii_lowercase().contains("must be verified"));
    let (kind, what, next) = if plan && said.coded(DENIED) {
        return wire::denied(asked.means, said);
    } else if unverified {
        let next = "Verify the organization at platform.openai.com, in Settings under General. It can take a while to count. Then choose Generate walkthrough again, or choose another model.";
        (Kind::Model, format!("OpenAI lets only verified organizations use {model} this way, and the one behind this connection is not verified."), next.to_owned())
    } else if said.coded(&["subscription_sharing_usage_limit_exceeded"]) {
        let what = "A usage limit was reached, so no walkthrough was written. It may be the limit of your ChatGPT plan, or one set for FastKraken.";
        (Kind::Limit, what.to_owned(), "Choose Manage usage to see which limit it was.".to_owned())
    } else if said.coded(&["subscription_sharing_usage_unavailable", "subscription_sharing_user_unavailable"]) {
        (Kind::Busy, "OpenAI could not check the usage of your ChatGPT plan just now.".to_owned(), later())
    } else if said.coded(&["credit_balance_exhausted", "insufficient_quota"]) {
        let what = "The OpenAI account behind this API key has no credit left. A ChatGPT plan does not pay for API keys.";
        (Kind::Funds, what.to_owned(), "Choose Open billing to add credit, or change the connection.".to_owned())
    } else if said.coded(&["organization_spend_limit_exceeded", "project_spend_limit_exceeded", "api_key_spend_limit_exceeded", "organization_usage_limit_exceeded"]) {
        let whose = match said.code.as_deref() {
            Some("project_spend_limit_exceeded") => "the project",
            Some("api_key_spend_limit_exceeded") => "this API key",
            _ => "the organization",
        };
        (Kind::Spend, format!("The spending limit set for {whose} at OpenAI was reached."), "Choose Open limits to see it, or change the connection.".to_owned())
    } else if too_much {
        let what = "This is more than your OpenAI account may send to this model in one minute.";
        (Kind::Large, what.to_owned(), "Untick some of it, read fewer commits, or choose another model.".to_owned())
    } else if said.status == 413 || said.coded(&["context_length_exceeded", "string_above_max_length"]) {
        (Kind::Large, format!("This is more than {model} can read at once."), "Untick some of it, read fewer commits, or choose another model.".to_owned())
    } else if said.coded(&["model_not_found"]) || about == "model" || said.status == 404 {
        (Kind::Model, format!("OpenAI does not offer {model} to this connection."), another.to_owned())
    } else if said.coded(&["subscription_sharing_unsupported_capability"]) && about.is_empty() {
        (Kind::Model, format!("OpenAI does not let {model} write this with a ChatGPT plan."), another.to_owned())
    } else if said.coded(&["invalid_prompt", "bio_policy", "misalignment_policy_violation"]) {
        (Kind::Content, "OpenAI's safety check turned this request down.".to_owned(), "Untick what may have caused it, or choose another model.".to_owned())
    } else if said.status == 400 && !about.is_empty() {
        let what = format!("OpenAI did not accept one setting of the request, {about}, for {model}.");
        (Kind::Model, what, another.to_owned())
    } else if said.status == 429 || said.coded(&["rate_limit_exceeded", "slow_down"]) {
        (Kind::Busy, "OpenAI is limiting requests for now.".to_owned(), soon.unwrap_or_else(|| "Wait a while, then try again.".to_owned()))
    } else if said.status >= 500 || said.coded(&["server_error", "server_is_overloaded"]) {
        (Kind::Busy, "OpenAI could not write the walkthrough just now.".to_owned(), format!("Nothing is lost here. {}", later()))
    } else if plan && said.status == 401 {
        let next = "Disconnect this connection and sign in again. If it keeps happening, this version of FastKraken may no longer match OpenAI's service.";
        (Kind::Doubted, "OpenAI did not accept this ChatGPT sign-in, even after renewing it.".to_owned(), next.to_owned())
    } else if plan && said.status == 403 {
        return wire::denied(asked.means, said);
    } else if said.coded(&["invalid_api_key"]) {
        return wire::denied(asked.means, &Said { status: 401, ..said.clone() });
    } else if said.status == 401 {
        (Kind::Refused, "OpenAI did not let this API key in.".to_owned(), "Its organization or the network you are on may not be allowed. Check the key at platform.openai.com, or change the connection.".to_owned())
    } else if said.status == 403 {
        (Kind::Refused, "This API key, or its project, may not ask for a walkthrough.".to_owned(), "At platform.openai.com, let the key write model responses, or change the connection.".to_owned())
    } else {
        (Kind::Other, "OpenAI did not accept the request.".to_owned(), LATER.to_owned())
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

    pub(super) fn generate(&self, asked: &Asked, patience: &Patience, flight: &Flight) -> Result<String, Trouble> {
        self.allowed()?;
        let body = body(asked).to_string();
        let agent = self.writer(patience);
        let line = agent.clone();
        flight.on_stop(move || line.shutdown());
        let mut given = Given { left: body.as_bytes(), flight };
        let answer = agent
            .post(format!("{}{RESPONSES}", self.api))
            .header("Authorization", format!("Bearer {}", asked.bearer))
            .header("Content-Type", "application/json")
            .header("Accept", "text/event-stream")
            .header("Content-Length", body.len().to_string())
            .send(SendBody::from_reader(&mut given));
        let (began, gone) = (given.left.len() < body.len(), given.left.is_empty());
        if flight.stopped() {
            return Err(cancelled());
        }
        let mut response = answer.map_err(|error| unreached(&error, began, gone))?;
        let status = response.status().as_u16();
        let header = |name: &str| response.headers().get(name).and_then(|value| value.to_str().ok()).map(str::to_owned);
        let (request, kind) = (header("x-request-id").as_deref().and_then(code), header("content-type").unwrap_or_default());
        if status != 200 {
            let wait = wait(&response);
            let bytes = response.body_mut().with_config().limit(REPLY).read_to_vec().unwrap_or_default();
            let told = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
            return Err(refused(asked, &Said::read(status, &told, request, &[asked.bearer]), wait));
        }
        if !kind.split(';').next().is_some_and(|kind| kind.trim().eq_ignore_ascii_case("text/event-stream")) {
            return Err(traced(garbled(), request.as_deref()));
        }
        let end = listen(asked, response, patience, flight);
        end.and_then(|end| ended(asked, end, request.as_deref())).map_err(|trouble| traced(trouble, request.as_deref()))
    }
}

fn listen(asked: &Asked, mut response: Response<Body>, patience: &Patience, flight: &Flight) -> Result<End, Trouble> {
    let secrets = [asked.bearer];
    let (mut events, mut writing) = (Events::default(), Writing::new(asked.longest, &secrets));
    let mut reader = response.body_mut().as_reader();
    let mut part = [0; 16 * 1024];
    loop {
        let read = reader.read(&mut part);
        if flight.stopped() {
            return Err(cancelled());
        }
        match read {
            Ok(0) => return Err(interrupted("The connection ended early.")),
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
            Err(error) => return Err(cut(&error, patience)),
        }
    }
}
