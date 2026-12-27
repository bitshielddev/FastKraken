use super::{
    grant::{Grant, SCOPE},
    trouble::{Kind, Said, Trouble, clean, held, shape},
};
pub(crate) use crate::reader::Model;
use crate::reader::Means;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex, OnceLock},
    time::Duration,
};
use ureq::{
    Agent, Body,
    config::ConfigBuilder,
    http::Response,
    tls::{RootCerts, TlsConfig},
    typestate::AgentScope,
};
use url::Url;

pub(super) const SIGN_IN: &str = "https://auth.openai.com";
pub(super) const API: &str = "https://api.openai.com/v1";
pub(super) const ISSUER: &str = "https://auth.openai.com";
pub(super) const RESOURCE: &str = "https://api.openai.com/v1";
pub(crate) const FIRST_CLIENT: &str = "dynamic_agent_client";
const APP: &str = "FastKraken";
pub(super) const AUTHORIZE: &str = "/api/accounts/authorize";
pub(super) const TOKEN: &str = "/api/accounts/oauth/token";
pub(super) const KEYS: &str = "/.well-known/jwks.json";
pub(super) const DISCOVERY: &str = "/.well-known/openid-configuration";
pub(super) const MODELS: &str = "/models";
const NAME: &str = "OpenAI";
const ENDPOINT: usize = 300;
const TAILS: [&str; 3] = ["/chat/completions", "/responses", "/models"];
const UNREAD: &str = "This does not look like an endpoint. Paste its whole address, such as https://example.com/v1.";
const PLAIN: &str = "Use an endpoint that starts with https://, so that the key and the changes travel safely.";
const CONNECT: Duration = Duration::from_secs(10);
const OVERALL: Duration = Duration::from_secs(30);
const PAUSES: [Duration; 2] = [Duration::from_millis(500), Duration::from_secs(2)];
const REPLY: u64 = 2 * 1024 * 1024;

static REPLAYED: OnceLock<String> = OnceLock::new();

fn loopback(base: &str) -> Result<String, String> {
    let url = Url::parse(base).map_err(|error| error.to_string())?;
    if url.scheme() != "http" || url.host_str() != Some("127.0.0.1") || url.port().is_none() || url.path() != "/" {
        return Err("A replay serves OpenAI only from 127.0.0.1.".into());
    }
    Ok(url.origin().ascii_serialization())
}

pub(crate) fn serve_replay_from(base: &str) -> Result<(), String> {
    if !crate::acceptance::replaying() {
        return Err("Only an acceptance replay can stand in for OpenAI.".into());
    }
    let origin = loopback(base)?;
    if *REPLAYED.get_or_init(|| origin.clone()) != origin {
        return Err("The replay already stands in for OpenAI at another address.".into());
    }
    Ok(())
}

pub(super) struct Exchange<'a> {
    pub(super) client: &'a str,
    pub(super) code: &'a str,
    pub(super) verifier: &'a str,
    pub(super) redirect: &'a str,
}

pub(super) struct Asking<'a> {
    pub(super) client: Option<&'a str>,
    pub(super) host: &'a str,
    pub(super) email: Option<&'a str>,
    pub(super) consent: bool,
    pub(super) redirect: &'a str,
    pub(super) state: &'a str,
    pub(super) nonce: &'a str,
    pub(super) challenge: &'a str,
}

struct Reply {
    status: u16,
    body: Value,
    request: Option<String>,
    own: Option<String>,
}

impl Reply {
    fn said(&self, secrets: &[&str]) -> Said {
        Said::read(self.status, &self.body, self.request.clone(), secrets).by(self.own.as_deref())
    }

    fn traced(&self, trouble: Trouble) -> Trouble {
        trouble.traced_at(self.own.as_deref(), self.request.as_deref())
    }
}

pub(super) enum Renewed {
    Fresh(Grant),
    Over(Said),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Route {
    Responses,
    Chat,
}

#[derive(Clone)]
pub(crate) struct Service {
    http: Agent,
    sign_in: String,
    pub(super) api: String,
    pub(super) own: Option<String>,
    routes: Arc<Mutex<BTreeMap<String, Route>>>,
    unshaped: Arc<Mutex<Vec<(String, Route, Means, String)>>>,
}

pub(crate) fn endpoint(typed: &str) -> Result<Option<String>, &'static str> {
    let typed = typed.trim();
    if typed.is_empty() {
        return Ok(None);
    }
    if typed.chars().any(char::is_whitespace) || typed.len() > ENDPOINT {
        return Err(UNREAD);
    }
    let full = if typed.contains("://") { typed.to_owned() } else { format!("https://{typed}") };
    let url = Url::parse(&full).map_err(|_| UNREAD)?;
    let near = url.host_str() == Some("127.0.0.1") && (cfg!(test) || crate::acceptance::replaying());
    if url.scheme() != "https" && !(url.scheme() == "http" && near) {
        return Err(PLAIN);
    }
    if url.host_str().is_none_or(str::is_empty) || !url.username().is_empty() || url.password().is_some() || url.query().is_some() || url.fragment().is_some() {
        return Err(UNREAD);
    }
    let mut base = url.as_str().trim_end_matches('/').to_owned();
    if let Some(cut) = TAILS.iter().find_map(|tail| base.strip_suffix(tail)) {
        base = cut.to_owned();
    }
    Ok((base != API).then_some(base))
}

pub(crate) fn named(base: &str) -> String {
    let url = Url::parse(base).ok();
    let host = url.as_ref().and_then(|url| Some((url.host_str()?.to_owned(), url.port())));
    match host {
        Some((host, Some(port))) => format!("{host}:{port}"),
        Some((host, None)) => host,
        None => base.to_owned(),
    }
}

pub(super) fn safe(loopback: bool) -> ConfigBuilder<AgentScope> {
    let builder = Agent::config_builder()
        .tls_config(TlsConfig::builder().root_certs(RootCerts::PlatformVerifier).build())
        .https_only(!loopback)
        .max_redirects(0)
        .http_status_as_error(false)
        .user_agent(concat!("FastKraken/", env!("CARGO_PKG_VERSION")));
    if loopback { builder.proxy(None) } else { builder }
}

fn agent(loopback: bool) -> Agent {
    safe(loopback).timeout_connect(Some(CONNECT)).timeout_global(Some(OVERALL)).build().into()
}

impl Service {
    pub(crate) fn current() -> Self {
        match REPLAYED.get().filter(|_| crate::acceptance::replaying()) {
            Some(origin) => Self::at(agent(true), origin.clone()),
            None => Self { http: agent(false), sign_in: SIGN_IN.into(), api: API.into(), own: None, routes: Arc::default(), unshaped: Arc::default() },
        }
    }

    fn at(http: Agent, origin: String) -> Self {
        Self { http, api: format!("{origin}/v1"), sign_in: origin, own: None, routes: Arc::default(), unshaped: Arc::default() }
    }

    #[cfg(test)]
    pub(crate) fn for_test(base: &str) -> Self {
        Self::at(agent(true), loopback(base).expect("a loopback address"))
    }

    pub(super) fn through(&self, endpoint: Option<&str>) -> Result<Self, Trouble> {
        let Some(endpoint) = endpoint else { return Ok(Self { own: None, ..self.clone() }) };
        match self::endpoint(endpoint) {
            Ok(Some(base)) if base == endpoint => Ok(Self { own: Some(named(&base)), api: base, ..self.clone() }),
            _ => Err(Trouble::new(Kind::Unsafe, "The endpoint saved for this API key cannot be used, so nothing was sent.", "Choose Replace key in Preferences, under OpenAI, and give the endpoint again.")),
        }
    }

    pub(super) fn name(&self) -> &str {
        self.own.as_deref().unwrap_or(NAME)
    }

    pub(super) fn route(&self) -> Option<Route> {
        self.own.as_ref()?;
        self.routes.lock().unwrap_or_else(|held| held.into_inner()).get(&self.api).copied()
    }

    pub(super) fn found(&self, route: Route) {
        self.routes.lock().unwrap_or_else(|held| held.into_inner()).insert(self.api.clone(), route);
    }

    pub(super) fn shapes(&self, route: Route, means: Means, model: &str) -> bool {
        let unshaped = self.unshaped.lock().unwrap_or_else(|held| held.into_inner());
        !unshaped.iter().any(|(api, at, by, slug)| *api == self.api && *at == route && *by == means && slug == model)
    }

    pub(super) fn unshape(&self, route: Route, means: Means, model: &str) {
        if self.shapes(route, means, model) {
            self.unshaped.lock().unwrap_or_else(|held| held.into_inner()).push((self.api.clone(), route, means, model.to_owned()));
        }
    }

    pub(super) fn local(&self) -> bool {
        [&self.sign_in, &self.api].iter().all(|origin| origin.starts_with("http://127.0.0.1:"))
    }

    pub(super) fn allowed(&self) -> Result<(), Trouble> {
        if (cfg!(test) || crate::acceptance::replaying()) && !self.local() {
            return Err(Trouble::new(Kind::Local, "Tests and replays never contact OpenAI.", ""));
        }
        Ok(())
    }

    pub(super) fn authorize(&self, asking: &Asking) -> Result<String, Trouble> {
        self.allowed()?;
        let mut url = Url::parse(&format!("{}{AUTHORIZE}", self.sign_in)).map_err(|error| super::trouble::local(error.to_string()))?;
        {
            let mut query = url.query_pairs_mut();
            query.append_pair("client_id", asking.client.unwrap_or(FIRST_CLIENT));
            if asking.client.is_none() {
                query.append_pair("agent_name_hint", APP);
            }
            query.append_pair("ext_agent_host_id", asking.host);
            if let Some(email) = asking.email {
                query.append_pair("login_hint", email);
            }
            if asking.consent {
                query.append_pair("prompt", "consent");
            }
            for (name, value) in [
                ("response_type", "code"),
                ("redirect_uri", asking.redirect),
                ("scope", SCOPE),
                ("resource", RESOURCE),
                ("state", asking.state),
                ("nonce", asking.nonce),
                ("code_challenge_method", "S256"),
                ("code_challenge", asking.challenge),
            ] {
                query.append_pair(name, value);
            }
        }
        Ok(url.into())
    }

    fn read(&self, raw: Result<Response<Body>, ureq::Error>, place: &str) -> Result<Reply, Trouble> {
        let whom = self.own.clone().unwrap_or_else(|| format!("OpenAI at {}", host(place)));
        let next = if self.own.is_some() { "Check your internet connection and the endpoint, then try again." } else { "Check your internet connection, then try again." };
        let lost = |why: String| Trouble::new(Kind::Unreachable, format!("FastKraken could not reach {whom}. {why}"), next);
        let mut response = raw.map_err(|error| lost(reason(&error)))?;
        let status = response.status().as_u16();
        let request = response.headers().get("x-request-id").and_then(|id| id.to_str().ok()).map(str::to_owned);
        let kind = response.headers().get("content-type").and_then(|kind| kind.to_str().ok()).and_then(|kind| kind.split(';').next()).unwrap_or("no type").to_owned();
        let bytes = response.body_mut().with_config().limit(REPLY).read_to_vec().map_err(|error| lost(reason(&error)))?;
        let body = match serde_json::from_slice(&bytes) {
            Ok(body) => body,
            Err(_) if bytes.is_empty() => Value::Null,
            Err(_) if !(200..300).contains(&status) => json!({"detail": format!("a page ({kind}) instead of data")}),
            Err(_) => {
                let what = match &self.own {
                    Some(own) => format!("{own} answered {status}, but not with the data FastKraken expects."),
                    None => format!("OpenAI answered {status} at {}, but not with the data FastKraken expects.", host(place)),
                };
                return Err(Trouble::new(Kind::Refused, what, LATER).traced_at(self.own.as_deref(), request.as_deref()));
            }
        };
        Ok(Reply { status, body, request, own: self.own.clone() })
    }

    fn form(&self, place: &str, fields: &[(&str, &str)]) -> Result<Reply, Trouble> {
        self.allowed()?;
        self.read(self.http.post(place).header("Accept", "application/json").send_form(fields.iter().copied()), place)
    }

    pub(super) fn probe(&self, place: &str, bearer: &str) -> Result<(u16, Said), Trouble> {
        self.allowed()?;
        let request = self.http.post(place).header("Authorization", format!("Bearer {bearer}")).header("Content-Type", "application/json").header("Accept", "application/json");
        let reply = self.read(request.send("{}"), place)?;
        Ok((reply.status, reply.said(&[bearer])))
    }

    fn get(&self, place: &str, bearer: Option<&str>) -> Result<Reply, Trouble> {
        self.allowed()?;
        let mut request = self.http.get(place).header("Accept", "application/json");
        if let Some(bearer) = bearer {
            request = request.header("Authorization", format!("Bearer {bearer}"));
        }
        self.read(request.call(), place)
    }

    pub(super) fn exchange(&self, exchange: &Exchange, now: u64) -> Result<(Grant, Result<String, Trouble>), Trouble> {
        let secrets = [exchange.code, exchange.verifier];
        let reply = self.form(
            &format!("{}{TOKEN}", self.sign_in),
            &[
                ("grant_type", "authorization_code"),
                ("client_id", exchange.client),
                ("code", exchange.code),
                ("code_verifier", exchange.verifier),
                ("redirect_uri", exchange.redirect),
                ("resource", RESOURCE),
            ],
        )?;
        if reply.status != 200 || !reply.body["error"].is_null() {
            let said = reply.said(&secrets);
            return Err(refused(&said, "OpenAI did not complete the sign-in.", "Try again. The code from the browser works only once and for a short time."));
        }
        let grant = Grant::read(&reply.body, None, now).map_err(|trouble| reply.traced(trouble))?;
        let nameless = || Trouble::new(Kind::Refused, "OpenAI's answer to the sign-in was incomplete. It did not say who signed in, so nothing was saved.", LATER).answered(held(&reply.body)).traced(reply.request.as_deref());
        let identity = reply.body["id_token"].as_str().filter(|token| !token.is_empty()).map(str::to_owned).ok_or_else(nameless);
        Ok((grant, identity))
    }

    pub(super) fn signing_keys(&self) -> Result<Value, Trouble> {
        let reply = self.get(&format!("{}{KEYS}", self.sign_in), None)?;
        if reply.status != 200 {
            return Err(refused(&reply.said(&[]), "OpenAI's signing keys could not be read, so the sign-in could not be checked.", LATER));
        }
        Ok(reply.body)
    }

    pub(super) fn renew(&self, client: &str, grant: &Grant, now: u64) -> Result<Renewed, Trouble> {
        let reply = self.form(
            &format!("{}{TOKEN}", self.sign_in),
            &[("grant_type", "refresh_token"), ("client_id", client), ("refresh_token", &grant.refresh), ("resource", RESOURCE)],
        )?;
        if reply.status == 200 && reply.body["error"].is_null() {
            return Grant::read(&reply.body, Some(grant), now).map(Renewed::Fresh).map_err(|trouble| reply.traced(trouble));
        }
        let said = reply.said(&[&grant.refresh, &grant.access]);
        if said.coded(OVER) {
            return Ok(Renewed::Over(said));
        }
        let (what, next) = if said.coded(&["invalid_client"]) {
            ("OpenAI no longer knows this FastKraken's registration.", "Disconnect and remove this connection, then choose Continue with ChatGPT to register again.")
        } else {
            ("The ChatGPT sign-in could not be renewed. It is kept for another try.", LATER)
        };
        Err(refused(&said, what, next))
    }

    fn revocation(&self) -> Result<String, Trouble> {
        let reply = self.get(&format!("{}{DISCOVERY}", self.sign_in), None)?;
        if reply.status != 200 {
            return Err(refused(&reply.said(&[]), "OpenAI's sign-out address could not be read.", ""));
        }
        let place = reply.body["revocation_endpoint"].as_str().unwrap_or_default();
        let same = Url::parse(place).is_ok_and(|url| url.origin().ascii_serialization() == self.sign_in && url.username().is_empty() && url.password().is_none());
        if place.is_empty() {
            return Err(Trouble::new(Kind::Refused, "OpenAI did not name its sign-out address.", "").answered(held(&reply.body)).traced(reply.request.as_deref()));
        }
        if !same {
            let led = Url::parse(place).map_or_else(|_| "somewhere FastKraken cannot read".to_owned(), |url| clean(&url.origin().ascii_serialization(), &[]));
            return Err(Trouble::new(Kind::Unsafe, "OpenAI's sign-out address led somewhere else, so nothing was sent to it.", "").answered(format!("It led to {led}. FastKraken expects {}.", self.sign_in)).traced(reply.request.as_deref()));
        }
        Ok(place.to_owned())
    }

    fn revoke_once(&self, client: &str, refresh: &str) -> Result<(), Trouble> {
        let place = self.revocation()?;
        let reply = self.form(&place, &[("token", refresh), ("token_type_hint", "refresh_token"), ("client_id", client)])?;
        if reply.status == 200 {
            return Ok(());
        }
        Err(refused(&reply.said(&[refresh]), UNCONFIRMED, ""))
    }

    pub(super) fn revoke(&self, client: &str, refresh: &str) -> Result<(), Trouble> {
        let mut result = self.revoke_once(client, refresh);
        for pause in PAUSES {
            if !matches!(&result, Err(trouble) if matches!(trouble.kind, Kind::Unreachable | Kind::Busy)) {
                break;
            }
            std::thread::sleep(if cfg!(test) || crate::acceptance::replaying() { Duration::from_millis(5) } else { pause });
            result = self.revoke_once(client, refresh);
        }
        result
    }

    pub(super) fn models(&self, means: Means, bearer: &str) -> Result<Vec<Model>, Trouble> {
        let reply = self.get(&format!("{}{MODELS}", self.api), Some(bearer))?;
        if reply.status != 200 {
            return Err(denied(means, &reply.said(&[bearer])));
        }
        let (list, slug, name) = match means {
            Means::Plan => ("models", "slug", "display_name"),
            Means::Key => ("data", "id", "id"),
        };
        let listed = reply.body[list].as_array().ok_or_else(|| {
            let what = format!("{}'s list of models was not in the form FastKraken expects.", self.name());
            reply.traced(Trouble::new(Kind::Refused, what, LATER).answered(held(&reply.body)))
        })?;
        let shown = listed.iter().filter(|model| means == Means::Key || model["visibility"] == "list");
        let word = |value: &Value| value.as_str().map(|text| clean(text, &[])).filter(|text| !text.is_empty());
        let models: Vec<Model> = shown.filter_map(|model| Some(Model { slug: super::trouble::code(model[slug].as_str()?)?, name: word(&model[name])? })).collect();
        if models.is_empty() && means == Means::Plan {
            let told = match listed.first() {
                Some(first) => format!("It listed {}. {}", listed.len(), shape("The first", first)),
                None => "The list was empty.".to_owned(),
            };
            return Err(Trouble::new(Kind::Refused, "OpenAI's list of models held none that FastKraken can use.", LATER).answered(told).traced(reply.request.as_deref()));
        }
        Ok(models)
    }
}

pub(super) const UNCONFIRMED: &str = "OpenAI did not confirm the sign-out.";
pub(super) const LATER: &str = "Try again in a while. If it keeps happening, this version of FastKraken may no longer match OpenAI's service.";
pub(super) const OVER: &[&str] =
    &["invalid_grant", "invalid_refresh_token", "token_expired", "refresh_token_expired", "refresh_token_invalidated", "refresh_token_reused"];

fn host(place: &str) -> String {
    Url::parse(place).ok().and_then(|url| url.host_str().map(str::to_owned)).unwrap_or_default()
}

pub(super) fn reason(error: &ureq::Error) -> String {
    match error {
        ureq::Error::Timeout(_) => "It did not answer in time.".to_owned(),
        ureq::Error::HostNotFound => "The address could not be found.".to_owned(),
        ureq::Error::ConnectionFailed => "No connection could be made.".to_owned(),
        ureq::Error::Io(error) => format!("The connection failed ({}).", error.kind()),
        ureq::Error::Tls(_) | ureq::Error::Rustls(_) => "The connection was not secure, so nothing was sent.".to_owned(),
        ureq::Error::BodyExceedsLimit(_) => "The answer was too large.".to_owned(),
        _ => "The connection ended early.".to_owned(),
    }
}

pub(super) fn unusable(what: &str, body: &Value) -> Trouble {
    Trouble::new(Kind::Refused, format!("OpenAI's answer to the sign-in was incomplete. {what}"), LATER).answered(held(body))
}

fn refused(said: &Said, what: &str, next: &str) -> Trouble {
    let kind = if said.status >= 500 || said.status == 429 { Kind::Busy } else { Kind::Refused };
    Trouble::new(kind, what, next).answered(said.text())
}

pub(crate) fn denied(means: Means, said: &Said) -> Trouble {
    if let (Means::Key, Some(own)) = (means, said.own()) {
        return denied_elsewhere(own, said);
    }
    let (kind, what, next) = match (means, said.status) {
        (Means::Plan, _) if said.coded(&["subscription_sharing_user_not_eligible"]) => {
            (Kind::NotEligible, "OpenAI says that this ChatGPT account cannot use its plan in other apps.", "Signing in again will not change that. Use another ChatGPT account, or an OpenAI API key.")
        }
        (Means::Plan, _) if said.coded(&["subscription_sharing_usage_limit_exceeded"]) => {
            (Kind::Limit, "A usage limit was reached. It may be the limit of your ChatGPT plan, or one set for FastKraken.", "Choose Manage usage to see which limit it was.")
        }
        (Means::Plan, _) if said.coded(&["chatpass_v2_scope_not_authorized", "chatpass_v2_invalid_authorization_context"]) => {
            (Kind::Registration, "OpenAI does not accept the way FastKraken is registered for using a ChatGPT plan.", "The fault is not in your account. Remove this connection and add it again to register anew, or use an OpenAI API key.")
        }
        (Means::Plan, _) if said.coded(&["subscription_sharing_route_not_supported"]) => {
            (Kind::Refused, "OpenAI does not take this kind of request with a ChatGPT plan.", "The fault is in FastKraken, not in your account. A newer version may put it right. Until then, use an OpenAI API key.")
        }
        (Means::Plan, 401) => (Kind::Doubted, "OpenAI did not accept this ChatGPT sign-in.", "Disconnect it and sign in again. If it keeps happening, this version of FastKraken may no longer match OpenAI's service."),
        (Means::Plan, 403) => (Kind::Refused, "OpenAI does not let this ChatGPT account in here. It may be a rule of the workspace or the country you are in.", "Use another account, or an OpenAI API key."),
        (Means::Key, 401) if said.coded(&["invalid_api_key"]) => {
            (Kind::KeyRefused, "OpenAI did not accept this API key.", "Copy the key again, or make a new one at platform.openai.com.")
        }
        (Means::Key, 401 | 403) => (Kind::Refused, "OpenAI did not let this key list its models. A key with few permissions can still be a good one.", "If a request fails later, check the key's permissions at platform.openai.com."),
        (_, 429) => (Kind::Busy, "OpenAI is limiting requests for now.", "Wait a while, then try again."),
        (_, 500..) => (Kind::Busy, "OpenAI could not answer just now.", "Nothing is lost here. Try again in a while."),
        _ => (Kind::Refused, "OpenAI did not give its list of models.", LATER),
    };
    Trouble::new(kind, what, next).answered(said.text())
}

fn denied_elsewhere(own: &str, said: &Said) -> Trouble {
    let (kind, what, next) = match said.status {
        401 if said.coded(&["invalid_api_key"]) => (Kind::KeyRefused, format!("{own} did not accept this API key."), format!("Copy the key again, or ask whoever runs {own} for a new one.")),
        401 | 403 => (
            Kind::Refused,
            format!("{own} did not let this key list its models. A key with few permissions can still be a good one."),
            format!("If a request fails later, ask whoever runs {own} what the key may do."),
        ),
        404 | 405 => (Kind::Refused, format!("{own} has no list of models at this endpoint."), "Check the endpoint. It is usually the address that ends in /v1.".to_owned()),
        429 => (Kind::Busy, format!("{own} is limiting requests for now."), "Wait a while, then try again.".to_owned()),
        500.. => (Kind::Busy, format!("{own} could not answer just now."), "Nothing is lost here. Try again in a while.".to_owned()),
        _ => (Kind::Refused, format!("{own} did not give its list of models."), "Try again in a while. If it keeps happening, check the endpoint.".to_owned()),
    };
    Trouble::new(kind, what, next).answered(said.text())
}
