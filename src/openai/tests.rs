mod endpoint;
mod planning;
mod writing;

use super::{
    callback::{self, Door},
    courier::Connected,
    grant::{Grant, SCOPE},
    identity,
    office::{self, Choice, Connection, Health, Office, key_problem},
    signin::{Attempt, Heard, Outcome, Who, begin, begin_for},
    trouble::{Kind, Said, Trouble, clean},
    wire::{self, Asking, Exchange, Model, RESOURCE, Service},
};
use crate::{
    acceptance::openai_mock::{Bearer, Consent, Fake, LENA, OMAR, Spoil, browse, claims, fetched, header, listed_keys, request, sent_back, token},
    auth::secret::{self, Locked},
    reader::{Courier, Flight, Means, Order, request_for},
    repository::bundled_command,
    storage::tests::Folder,
};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs,
    io::Write,
    net::TcpStream,
    path::{Path, PathBuf},
    sync::{
        Arc, Barrier,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};
use url::Url;

const KEY: &str = "sk-proj-cedar0123456789ABCDEFG4c7e";
const OTHER_KEY: &str = "sk-proj-willow9876543210ZYXWVU9f1a";

fn new() -> Who {
    Who::New { client: None }
}

struct Desk {
    folder: Folder,
    fake: Fake,
    office: Arc<Office>,
}

impl Desk {
    fn new() -> Self {
        let (folder, fake) = (Folder::new(), Fake::start().unwrap());
        let office = Arc::new(Office::open(Some(folder.0.clone()), Service::for_test(&fake.base())));
        Self { folder, fake, office }
    }

    fn reopened(&self) -> Arc<Office> {
        Arc::new(Office::open(Some(self.folder.0.clone()), Service::for_test(&self.fake.base())))
    }

    fn sign_in(&self, who: Who) -> Outcome {
        self.through(who, |url| drop(browse(url)))
    }

    fn through(&self, who: Who, browser: impl FnOnce(&str)) -> Outcome {
        let (_attempt, heard) = begin(self.office.clone(), who);
        ended(&heard, browser)
    }

    fn connected(&self) -> Connection {
        self.sign_in(new()).ended.map_err(|trouble| trouble.text()).unwrap().0
    }

    fn file(&self) -> String {
        fs::read_to_string(self.folder.0.join("openai.json")).unwrap()
    }

    fn repository(&self, name: &str) -> PathBuf {
        self.folder.0.join(name).join(".git")
    }
}

fn ended(heard: &async_channel::Receiver<Heard>, browser: impl FnOnce(&str)) -> Outcome {
    let mut browser = Some(browser);
    loop {
        match heard.recv_blocking().unwrap() {
            Heard::Open(url) => browser.take().unwrap()(&url),
            Heard::Answered => {}
            Heard::Done(outcome) => return *outcome,
        }
    }
}

fn failed(outcome: Outcome) -> (Trouble, Who) {
    (outcome.ended.err().expect("a sign-in that fails"), outcome.again)
}

fn kept(connection: &Connection) -> Option<Vec<u8>> {
    let (subject, service) = connection.kept();
    secret::get_named(subject, service, &connection.id).unwrap()
}

fn put(connection: &Connection, bytes: &[u8]) {
    let (subject, service) = connection.kept();
    secret::put_named(subject, service, &connection.id, bytes).unwrap();
}

fn closed(port: u16) -> bool {
    (0..600).any(|_| {
        let refused = TcpStream::connect(("127.0.0.1", port)).is_err();
        if !refused {
            thread::sleep(Duration::from_millis(50));
        }
        refused
    })
}

fn query(url: &str) -> BTreeMap<String, String> {
    Url::parse(url).unwrap().query_pairs().into_owned().collect()
}

#[test]
fn an_identity_is_believed_only_when_every_part_of_it_is_right() {
    let keys = listed_keys();
    let check = |header: &Value, claims: &Value| identity::verified(&token(header, claims), &keys, "oaiapp_ours", "nonce-1");
    let right = claims(LENA, "oaiapp_ours", "nonce-1");
    let found = check(&header(), &right).unwrap();
    assert_eq!((found.subject.as_str(), found.email.as_deref()), (LENA.subject, Some(LENA.email)));

    let now = office::now();
    let alter = |name: &str, value: Value| {
        let mut claims = right.clone();
        claims[name] = value;
        claims
    };
    let without = |name: &str| {
        let mut claims = right.clone();
        claims.as_object_mut().unwrap().remove(name);
        claims
    };
    assert!(check(&header(), &alter("exp", json!(now - 2))).is_ok());
    assert!(check(&header(), &alter("aud", json!(["oaiapp_ours"]))).is_ok());
    assert!(check(&header(), &alter("azp", json!("oaiapp_ours"))).is_ok());
    assert_eq!(check(&header(), &without("email")).unwrap().email, None);
    let refused = [
        (alter("iss", json!("https://auth.openai.com.example.invalid")), "did not come from OpenAI"),
        (alter("iss", json!("https://auth.openai.com/")), "did not come from OpenAI"),
        (alter("aud", json!("oaiapp_other")), "made for another app"),
        (alter("aud", json!(["oaiapp_ours", "oaiapp_other"])), "for another app as well"),
        (alter("azp", json!("oaiapp_other")), "for another app as well"),
        (alter("nonce", json!("nonce-2")), "belonged to another sign-in"),
        (alter("exp", json!(now - 30)), "already expired"),
        (alter("sub", json!("")), "named no account"),
        (alter("sub", json!(7)), "left out something"),
        (without("nonce"), "belonged to another sign-in"),
        (without("iat"), "did not say when"),
        (without("iss"), "left out something"),
        (without("aud"), "left out something"),
        (without("exp"), "left out something"),
        (without("sub"), "left out something"),
    ];
    for (claims, why) in refused {
        let trouble = check(&header(), &claims).unwrap_err();
        assert!(trouble.kind == Kind::Unsafe && trouble.what.contains(why), "{claims}: {}", trouble.what);
        assert!(trouble.what.contains("nothing was saved"));
    }
    let told = |claims: Value| check(&header(), &claims).unwrap_err().answer.unwrap();
    assert_eq!(told(alter("iss", json!("https://login.example.invalid"))), "It came from https://login.example.invalid. FastKraken expects https://auth.openai.com.");
    assert_eq!(told(alter("aud", json!("oaiapp_other"))), "It is for oaiapp_other. This registration is oaiapp_ours.");
    assert_eq!(told(alter("aud", json!(["oaiapp_ours", "oaiapp_other"]))), "It is for oaiapp_ours and oaiapp_other, and azp names nothing. This registration is oaiapp_ours.");
    assert!(told(alter("sub", json!(7))).contains("sub (number)") && !told(without("sub")).contains("sub ("));
    assert!(!told(without("nonce")).contains("nonce (") && told(alter("nonce", json!("nonce-2"))).contains("not the one FastKraken sent"));
    assert!(told(alter("exp", json!(now - 30))).contains("seconds ago"));
    assert!(!told(without("iat")).contains(LENA.email), "the claims are named without what they hold");
}

#[test]
fn an_address_that_looks_like_a_token_is_still_an_address() {
    let keys = listed_keys();
    let found = |email: &str| {
        let mut claims = claims(LENA, "oaiapp_ours", "nonce-1");
        claims["email"] = json!(email);
        identity::verified(&token(&header(), &claims), &keys, "oaiapp_ours", "nonce-1").unwrap().email
    };
    for email in ["sk-meyer@example.invalid", "at_home@example.invalid", "ac_dunn@example.invalid", "o'brien@example.invalid"] {
        assert_eq!(found(email).as_deref(), Some(email));
    }
    assert_eq!(found("le\u{202e}na@example.invalid\n").as_deref(), Some("lena@example.invalid"));
    assert_eq!(found("nobody"), None);
}

#[test]
fn an_identity_signed_any_other_way_is_refused() {
    let keys = listed_keys();
    let others = claims(OMAR, "oaiapp_ours", "nonce-1");
    let claims = claims(LENA, "oaiapp_ours", "nonce-1");
    let check = |token: &str, keys: &Value| identity::verified(token, keys, "oaiapp_ours", "nonce-1").map_err(|trouble| trouble.what);
    let good = token(&header(), &claims);
    assert!(check(&good, &keys).is_ok());
    for (name, value) in [("alg", json!("none")), ("alg", json!("HS256")), ("alg", json!("RS512")), ("alg", json!("PS256")), ("kid", json!("other")), ("kid", json!("")), ("kid", Value::Null)] {
        let mut header = header();
        header[name] = value.clone();
        assert!(check(&token(&header, &claims), &keys).is_err(), "{name} {value}");
        let told = identity::verified(&token(&header, &claims), &keys, "oaiapp_ours", "nonce-1").unwrap_err().answer.unwrap();
        let wanted = if name == "alg" || value == "other" { value.as_str().unwrap() } else { "alg (text)" };
        assert!(told.contains(wanted), "{name} {value}: {told}");
    }
    let parts: Vec<&str> = good.split('.').collect();
    let body = token(&header(), &others);
    let swapped = format!("{}.{}.{}", parts[0], body.split('.').nth(1).unwrap(), parts[2]);
    assert!(check(&swapped, &keys).unwrap_err().contains("signature was wrong"));
    assert!(check(&format!("{}.{}.", parts[0], parts[1]), &keys).is_err());
    assert!(check("", &keys).is_err());
    assert!(check(&"a".repeat(70_000), &keys).unwrap_err().contains("too long"));
    assert!(check(&good, &json!({"keys": []})).is_err());
    assert!(check(&good, &json!({})).is_err());
    for (name, value) in [("kty", "oct"), ("use", "enc"), ("alg", "RS512"), ("n", "AQAB")] {
        let mut other = keys.clone();
        other["keys"][0][name] = json!(value);
        assert!(check(&good, &other).is_err(), "{name} {value}");
    }
}

#[test]
fn the_answer_from_the_browser_is_read_strictly() {
    let at = |query: &str| callback::said(&format!("http://127.0.0.1:9/auth/callback?{query}"), "right");
    let answer = at("code=abc&state=right&client_id=oaiapp_1").map_err(|trouble| trouble.text()).unwrap();
    assert_eq!((answer.code.as_str(), answer.client.as_deref()), ("abc", Some("oaiapp_1")));
    assert_eq!(at("code=abc&state=right").map_err(|trouble| trouble.text()).unwrap().client, None);
    let issued = |issuer: &str| at(&format!("code=abc&state=right&iss={issuer}"));
    assert_eq!(issued("https%3A%2F%2Fauth.openai.com").map_err(|trouble| trouble.text()).unwrap().code, "abc");
    for issuer in ["https%3A%2F%2Fauth.example.invalid", "https%3A%2F%2Fauth.openai.com%2F", "", "https%3A%2F%2Fauth.openai.com&iss=https%3A%2F%2Fauth.example.invalid"] {
        let trouble = issued(issuer).err().unwrap_or_else(|| panic!("{issuer} was believed"));
        assert!(trouble.kind == Kind::Unsafe && trouble.what.contains("not from OpenAI's sign-in") && !trouble.text().contains("abc"), "{}", trouble.text());
    }
    assert_eq!(at("error=access_denied&state=right&iss=https%3A%2F%2Fauth.example.invalid").err().unwrap().kind, Kind::Unsafe);
    assert_eq!(at("error=access_denied&state=right&iss=https%3A%2F%2Fauth.openai.com").err().unwrap().kind, Kind::Declined);
    let refused = [
        ("code=abc", Kind::Unsafe, "did not belong to this sign-in"),
        ("code=abc&state=wrong", Kind::Unsafe, "did not belong to this sign-in"),
        ("error=access_denied&state=wrong", Kind::Unsafe, "did not belong to this sign-in"),
        ("code=abc&state=right&state=right", Kind::Unsafe, "same thing twice"),
        ("code=abc&code=abd&state=right", Kind::Unsafe, "same thing twice"),
        ("code=abc&state=right&client_id=a&client_id=b", Kind::Unsafe, "same thing twice"),
        ("state=right&surprise=1", Kind::Refused, "held no sign-in code"),
        ("error=access_denied&state=right", Kind::Declined, "turned down on OpenAI's page"),
        ("error=server_error&error_description=Broken+here&state=right&code=abc", Kind::Refused, "could not finish"),
    ];
    for (query, kind, words) in refused {
        let trouble = at(query).err().unwrap_or_else(|| panic!("{query} was believed"));
        assert!(trouble.kind == kind && trouble.what.contains(words), "{query}: {trouble:?}");
    }
    let told = at("error=server_error&error_description=Broken+here&state=right").err().unwrap().text();
    assert!(told.contains("server_error") && told.contains("Broken here"), "{told}");
    let names = at("state=right&surprise=1").err().unwrap().text();
    assert!(names.contains("state, surprise") && !names.contains("right"), "{names}");
    let strange = at("error=invalid_scope&error_description=Unknown+scope").err().unwrap();
    assert_eq!(strange.answer.as_deref(), Some("It held no state. It held only: error, error_description. OpenAI's page answered invalid_scope: “Unknown scope”."));
    let other = at("code=ac_0123456789&state=wrong").err().unwrap().text();
    assert!(other.contains("was not the one FastKraken sent. It held only: code, state.") && !other.contains("ac_0"), "{other}");
    assert!(at("code=abc&code=abd&state=right").err().unwrap().text().contains("It held code more than once."));
}

fn port(redirect: &str) -> u16 {
    Url::parse(redirect).unwrap().port().unwrap()
}

#[test]
fn only_the_one_way_back_is_listened_to_and_only_once() {
    let door = Door::open().map_err(|trouble| trouble.text()).unwrap();
    let redirect = door.redirect();
    let port = port(&redirect);
    assert_eq!(redirect, format!("http://127.0.0.1:{port}/auth/callback"));
    let waiting = thread::spawn(move || door.wait("right", &AtomicBool::new(false), Duration::from_secs(20)).map(|answer| answer.code).map_err(|trouble| trouble.text()));
    let mut slow = TcpStream::connect(("127.0.0.1", port)).unwrap();
    slow.write_all(b"GET /auth/callback?code=slow").unwrap();
    let _idle: Vec<TcpStream> = (0..8).map(|_| TcpStream::connect(("127.0.0.1", port)).unwrap()).collect();
    let here = format!("127.0.0.1:{port}");
    let cookies = "cookie=1234; ".repeat(4_000);
    let ask = |method: &str, target: &str, host: &str| request("127.0.0.1", port, &format!("{method} {target} HTTP/1.1\r\nHost: {host}\r\n\r\n")).unwrap().0;
    assert_eq!(ask("GET", "/favicon.ico", &here), 404);
    assert_eq!(ask("GET", "/auth/callback/more?code=a&state=right", &here), 404);
    assert_eq!(ask("GET", "/auth/callback?code=a&state=right", "openai.example.invalid"), 404);
    assert_eq!(ask("GET", "/auth/callback?code=a&state=right", &format!("localhost:{port}")), 404);
    assert_eq!(ask("POST", "/auth/callback?code=a&state=right", &here), 404);
    let (status, head, page) = request("127.0.0.1", port, &format!("GET /auth/callback?code=kept&state=right HTTP/1.1\r\nHost: {here}\r\nCookie: {cookies}\r\n\r\n")).unwrap();
    assert_eq!(status, 200);
    for wanted in ["Cache-Control: no-store", "Referrer-Policy: no-referrer", "default-src 'none'"] {
        assert!(head.contains(wanted), "{head}");
    }
    assert!(page.contains("Go back to it") && !page.contains("kept"), "{page}");
    assert_eq!(waiting.join().unwrap(), Ok("kept".to_owned()));
    assert!(closed(port), "the port is closed after the first answer");
}

#[test]
fn waiting_for_the_browser_ends_when_cancelled_or_after_its_time() {
    let stop = Arc::new(AtomicBool::new(false));
    let door = Door::open().map_err(|trouble| trouble.text()).unwrap();
    let port = port(&door.redirect());
    let seen = stop.clone();
    let waiting = thread::spawn(move || door.wait("right", &seen, Duration::from_secs(60)).err());
    stop.store(true, Ordering::Relaxed);
    let asked = Instant::now();
    assert_eq!(waiting.join().unwrap().unwrap().kind, Kind::Cancelled);
    assert!(asked.elapsed() < Duration::from_secs(5));
    assert!(closed(port));
    let late = Door::open().map_err(|trouble| trouble.text()).unwrap().wait("right", &AtomicBool::new(false), Duration::from_millis(30)).err().unwrap();
    assert!(late.what.contains("No answer came from the browser"), "{}", late.what);
}

#[test]
fn the_sign_in_page_is_asked_for_exactly_what_is_documented() {
    let service = Service::for_test("http://127.0.0.1:9/");
    let first = Asking { client: None, host: "urn:uuid:1", email: None, consent: false, redirect: "http://127.0.0.1:5/auth/callback", state: "s", nonce: "n", challenge: "c" };
    let url = service.authorize(&first).unwrap();
    assert!(url.starts_with("http://127.0.0.1:9/api/accounts/authorize?"), "{url}");
    let common = [
        ("ext_agent_host_id", "urn:uuid:1"),
        ("response_type", "code"),
        ("redirect_uri", "http://127.0.0.1:5/auth/callback"),
        ("scope", SCOPE),
        ("resource", RESOURCE),
        ("state", "s"),
        ("nonce", "n"),
        ("code_challenge_method", "S256"),
        ("code_challenge", "c"),
    ];
    let wanted = |more: &[(&str, &str)]| common.iter().chain(more).map(|(name, value)| (name.to_string(), value.to_string())).collect::<BTreeMap<_, _>>();
    assert_eq!(query(&url), wanted(&[("client_id", "dynamic_agent_client"), ("agent_name_hint", "FastKraken")]));
    let again = Asking { client: Some("oaiapp_1"), email: Some("lena@example.invalid"), ..first };
    assert_eq!(query(&service.authorize(&again).unwrap()), wanted(&[("client_id", "oaiapp_1"), ("login_hint", "lena@example.invalid")]));
    let consent = Asking { consent: true, ..again };
    assert_eq!(query(&service.authorize(&consent).unwrap())["prompt"], "consent");
}

#[test]
fn nothing_but_a_test_can_lead_away_from_the_fixed_addresses() {
    assert!(super::serve_replay_from("http://127.0.0.1:9/").is_err());
    let refused = Service::current().signing_keys().unwrap_err();
    assert_eq!(refused.what, "Tests and replays never contact OpenAI.");
    let url = Service::current().authorize(&Asking { client: None, host: "h", email: None, consent: false, redirect: "r", state: "s", nonce: "n", challenge: "c" });
    assert!(url.is_err());
}

#[test]
fn what_openai_says_is_shown_without_secrets() {
    let secret = "at_0123456789abcdefghijklmnop";
    let told = clean(&format!("Bad token {secret} for sk-proj-abcdefghij: try\u{202e} again\u{0007}\nnow"), &[secret]);
    assert_eq!(told, "Bad token [hidden] for [hidden]: try again now");
    assert!(!clean("state=QWERTYUIOPASDFGHJKLZXCVBNMqwertyuiopasdfghjklzxcvbnm", &[]).contains("QWERTY"));
    assert!(clean(&"word ".repeat(200), &[]).chars().count() <= 301);
    let verify = "Your organization must be verified to stream this model. Please go to: https://platform.openai.com/settings/organization/general and click on Verify Organization.";
    assert_eq!(clean(verify, &[]), verify);
    let quota = "You exceeded your current quota. Read the docs: https://platform.openai.com/docs/guides/error-codes/api-errors";
    assert_eq!(clean(&format!("{quota}?token={secret}#here."), &[]), format!("{quota}."));
    let long = "abcdefghijklmnopqrstuvwxyz0123456789ABCDEFGHIJKLMNOPQRS";
    assert_eq!(clean(&format!("See https://chatgpt.com/invite/{long} now"), &[]), "See https://chatgpt.com/[hidden] now");
    assert_eq!(clean("Open https://platform.openai.com/sk-proj-abcdefghij.", &[]), "Open https://platform.openai.com/[hidden].");
    for elsewhere in ["https://platform.openai.com.example.net/", "https://notopenai.com/", "https://lena@openai.com/"] {
        assert!(!clean(&format!("{elsewhere}{long}"), &[]).contains(long), "{elsewhere}");
    }
    assert_eq!(clean(&format!("https://openai.com/a {secret}"), &[secret]), "https://openai.com/a [hidden]");
    let shapes = [
        (json!({"error": {"code": "model_gone", "message": "No such model", "param": "model"}}), "OpenAI answered 400, model_gone: “No such model” (request req_7)."),
        (json!({"error": "invalid_grant", "error_description": "Used before"}), "OpenAI answered 400, invalid_grant: “Used before” (request req_7)."),
        (json!({"detail": "Not here"}), "OpenAI answered 400: “Not here” (request req_7)."),
        (json!({"error": {"code": null, "type": "odd_error", "message": ""}}), "OpenAI answered 400, odd_error (request req_7)."),
        (Value::Null, "OpenAI answered 400 and gave no reason (request req_7)."),
    ];
    for (body, wanted) in shapes {
        assert_eq!(Said::read(400, &body, Some("req_7".into()), &[]).text(), wanted);
    }
}

#[test]
fn a_grant_needs_its_parts_and_keeps_the_ones_a_renewal_leaves_out() {
    let whole = json!({"access_token": "at_1", "refresh_token": "rt_1", "token_type": "bearer", "expires_in": 3600, "scope": SCOPE});
    let grant = Grant::read(&whole, None, 1_000).unwrap();
    assert!(grant.plan() && !grant.stale(1_000) && !grant.stale(4_479) && grant.stale(4_480));
    let without = |name: &str| {
        let mut body = whole.clone();
        body.as_object_mut().unwrap().remove(name);
        body
    };
    for name in ["access_token", "refresh_token", "token_type", "expires_in"] {
        let trouble = Grant::read(&without(name), None, 1_000).unwrap_err().text();
        assert!(!trouble.contains("at_1") && !trouble.contains("rt_1"), "{trouble}");
    }
    assert!(!Grant::read(&without("scope"), None, 0).unwrap().plan(), "a plan nobody confirmed is not used");
    let renewed = Grant::read(&json!({"access_token": "at_2", "token_type": "Bearer", "expires_in": 60}), Some(&grant), 0).unwrap();
    assert_eq!((renewed.refresh.as_str(), renewed.plan()), ("rt_1", true));
    assert!(!Grant::read(&json!({"access_token": "at_2", "token_type": "Bearer", "expires_in": 60, "scope": "openid"}), Some(&grant), 0).unwrap().plan());
    let shown = format!("{grant:?}");
    assert!(!shown.contains("at_1") && !shown.contains("rt_1"), "{shown}");
}

#[test]
fn a_first_sign_in_registers_once_and_survives_a_relaunch() {
    let desk = Desk::new();
    let outcome = desk.sign_in(new());
    let (connection, told) = outcome.ended.map_err(|trouble| trouble.text()).unwrap();
    assert_eq!((connection.name.as_str(), connection.means, connection.health, told), (LENA.email, Means::Plan, Health::Ready, None));
    let seen = desk.fake.seen();
    let paths: Vec<&str> = seen.iter().map(|seen| seen.path.as_str()).collect();
    assert_eq!(paths, ["/api/accounts/authorize", "/api/accounts/oauth/token", "/.well-known/jwks.json", "/v1/models"]);
    assert_eq!(seen.iter().map(|seen| seen.bearer).collect::<Vec<_>>(), [Bearer::None, Bearer::None, Bearer::None, Bearer::Plan]);
    let exchange: Vec<&str> = seen[1].fields.keys().map(String::as_str).collect();
    assert_eq!(exchange, ["client_id", "code", "code_verifier", "grant_type", "redirect_uri", "resource"]);
    let file = desk.file();
    for secret in desk.fake.secrets() {
        assert!(!file.contains(&secret), "the settings hold a secret");
    }
    assert!(kept(&connection).is_some());

    let reopened = desk.reopened();
    assert_eq!(reopened.connections(), std::slice::from_ref(&connection));
    assert_eq!(reopened.lend(&connection.id).map_err(|trouble| trouble.text()).unwrap().means, Means::Plan);
    assert_eq!(desk.fake.asked("/token"), 1, "a fresh session is not renewed");

    let who = Who::Saved { id: connection.id.clone(), consent: false };
    let again = desk.through(who, |url| {
        let asked = query(url);
        assert_eq!(Some(&asked["client_id"]), connection.client.as_ref());
        assert_eq!(asked["login_hint"], LENA.email);
        assert!(!asked.contains_key("agent_name_hint") && !asked.contains_key("prompt"));
        assert_eq!(asked["ext_agent_host_id"], seen[0].fields["ext_agent_host_id"]);
        browse(url).unwrap();
    });
    assert_eq!(again.ended.map_err(|trouble| trouble.text()).unwrap().0.id, connection.id);
    assert_eq!(desk.office.connections().len(), 1);
}

#[test]
fn a_sign_in_that_was_tampered_with_saves_nothing() {
    for spoil in Spoil::FIRST {
        let desk = Desk::new();
        desk.fake.set(|stage| stage.spoil = Some(spoil));
        let (trouble, _) = failed(desk.sign_in(new()));
        assert!(matches!(trouble.kind, Kind::Unsafe | Kind::Refused), "{spoil:?}: {trouble:?}");
        assert!(!trouble.what.is_empty() && !trouble.next.is_empty(), "{spoil:?}: {trouble:?}");
        assert!(desk.office.connections().is_empty(), "{spoil:?}");
        assert_eq!(desk.fake.asked("/v1/models"), 0, "{spoil:?}");
        for secret in desk.fake.secrets() {
            assert!(!trouble.text().contains(&secret), "{spoil:?}");
        }
        if matches!(spoil, Spoil::State | Spoil::NoClient | Spoil::TwoCodes | Spoil::NoCode) {
            assert_eq!(desk.fake.asked("/token"), 0, "{spoil:?}: no code is exchanged");
        }
        assert_eq!(desk.fake.set(|stage| stage.live()), 0, "{spoil:?}: a session nobody uses is given back");
    }
}

#[test]
fn a_failed_exchange_keeps_the_registration_for_the_next_try() {
    let desk = Desk::new();
    desk.fake.set(|stage| stage.spoil = Some(Spoil::CodeRefused));
    let (trouble, again) = failed(desk.sign_in(new()));
    assert!(trouble.text().contains("invalid_grant") && trouble.text().contains("The code does not belong to this sign-in"), "{}", trouble.text());
    let Who::New { client: Some(client) } = &again else { panic!("{again:?}") };
    desk.fake.set(|stage| stage.spoil = None);
    let (connection, _) = desk.sign_in(again.clone()).ended.map_err(|trouble| trouble.text()).unwrap();
    assert_eq!(connection.client.as_ref(), Some(client));
}

#[test]
fn an_answer_for_another_registration_is_refused() {
    let desk = Desk::new();
    let connection = desk.connected();
    let before = kept(&connection);
    desk.fake.set(|stage| stage.spoil = Some(Spoil::OtherClient));
    let (trouble, _) = failed(desk.sign_in(Who::Saved { id: connection.id.clone(), consent: false }));
    assert!(trouble.what.contains("another registration"), "{}", trouble.what);
    assert_eq!((kept(&connection), desk.office.find(&connection.id)), (before, Some(connection)));
}

#[test]
fn turning_it_down_or_cancelling_leaves_no_connection() {
    let desk = Desk::new();
    desk.fake.set(|stage| stage.consent = Consent::Refused);
    let (trouble, _) = failed(desk.sign_in(new()));
    assert!(trouble.kind == Kind::Declined && trouble.text().contains("access_denied"), "{}", trouble.text());
    assert_eq!(desk.fake.asked("/token"), 0);

    desk.fake.set(|stage| (stage.consent, stage.held) = (Consent::Given, true));
    let (attempt, heard) = begin(desk.office.clone(), new());
    let outcome = {
        let mut attempt: Option<Attempt> = Some(attempt);
        loop {
            match heard.recv_blocking().unwrap() {
                Heard::Open(url) => drop(browse(&url).unwrap()),
                Heard::Answered => {
                    attempt.take();
                    desk.fake.set(|stage| stage.held = false);
                }
                Heard::Done(outcome) => break *outcome,
            }
        }
    };
    assert_eq!(failed(outcome).0.kind, Kind::Cancelled);
    assert!(desk.office.connections().is_empty());
    assert_eq!(desk.fake.set(|stage| stage.live()), 0);

    let (attempt, heard) = begin_for(desk.office.clone(), new(), Duration::from_secs(60));
    let Heard::Open(url) = heard.recv_blocking().unwrap() else { panic!("no page to open") };
    drop(attempt);
    assert_eq!(failed(ended(&heard, |_| {})).0.kind, Kind::Cancelled);
    let back = query(&url)["redirect_uri"].clone();
    assert!(fetched(&back).is_err(), "the way back is closed");
    let (_attempt, heard) = begin_for(desk.office.clone(), new(), Duration::from_millis(40));
    assert!(failed(ended(&heard, |_| {})).0.what.contains("No answer came"));
}

#[test]
fn a_sign_in_without_the_plan_is_kept_but_never_used() {
    let desk = Desk::new();
    desk.fake.set(|stage| stage.consent = Consent::WithoutPlan);
    let (trouble, again) = failed(desk.sign_in(new()));
    assert_eq!(trouble.kind, Kind::NoPlan);
    assert!(trouble.text().contains("OpenAI allowed only: openid, profile, email, offline_access. FastKraken needs chatgpt.tokens.use.direct."), "{}", trouble.text());
    let saved = desk.office.connections().remove(0);
    assert_eq!((saved.health, &again), (Health::NoPlan, &Who::Saved { id: saved.id.clone(), consent: true }));
    assert_eq!(desk.office.lend(&saved.id).err().unwrap().kind, Kind::NoPlan);
    assert_eq!(desk.fake.asked("/v1/models"), 0);
    desk.fake.set(|stage| stage.consent = Consent::Given);
    let allowed = desk.through(again, |url| {
        assert_eq!(query(url)["prompt"], "consent");
        browse(url).unwrap();
    });
    let (connection, _) = allowed.ended.map_err(|trouble| trouble.text()).unwrap();
    assert_eq!((connection.id, connection.health), (saved.id, Health::Ready));
}

#[test]
fn an_account_that_may_not_share_its_plan_is_told_so_without_signing_in_again() {
    let desk = Desk::new();
    desk.fake.set(|stage| stage.models = Some((403, json!({"error": {"code": "subscription_sharing_user_not_eligible", "message": "Not eligible"}}))));
    let (trouble, _) = failed(desk.sign_in(new()));
    assert!(trouble.kind == Kind::NotEligible && trouble.text().contains("Signing in again will not change that"), "{}", trouble.text());
    let saved = desk.office.connections().remove(0);
    assert_eq!(saved.health, Health::Barred);
    let before = desk.fake.asked("/authorize");
    assert_eq!(desk.office.models(&saved.id).unwrap_err().kind, Kind::NotEligible);
    desk.fake.set(|stage| stage.models = None);
    let models = desk.office.models(&saved.id).unwrap();
    assert_eq!(models.iter().map(|model| (model.slug.as_str(), model.name.as_str())).collect::<Vec<_>>(), [("gpt-plan", "GPT Plan")]);
    assert_eq!(desk.office.find(&saved.id).unwrap().health, Health::Ready);
    assert_eq!(desk.fake.asked("/authorize"), before);
}

#[test]
fn a_limit_or_an_outage_leaves_the_connection_as_it_is() {
    let desk = Desk::new();
    let limited = json!({"error": {"code": "subscription_sharing_usage_limit_exceeded", "message": "Limit reached"}});
    desk.fake.set(|stage| stage.models = Some((429, limited)));
    let (connection, told) = desk.sign_in(new()).ended.map_err(|trouble| trouble.text()).unwrap();
    let told = told.unwrap();
    assert!(told.kind == Kind::Limit && told.text().contains("Manage usage"), "{}", told.text());
    for (status, kind) in [(503, Kind::Busy), (429, Kind::Busy), (500, Kind::Busy), (401, Kind::Doubted), (403, Kind::Refused), (404, Kind::Refused)] {
        desk.fake.set(|stage| stage.models = Some((status, Value::Null)));
        assert_eq!(desk.office.models(&connection.id).unwrap_err().kind, kind, "{status}");
        assert_eq!(desk.office.find(&connection.id).unwrap().health, Health::Ready, "{status}");
    }
}

#[test]
fn signing_in_as_someone_else_changes_nothing() {
    let desk = Desk::new();
    let connection = desk.connected();
    let before = kept(&connection);
    desk.fake.set(|stage| stage.person = OMAR);
    let (trouble, _) = failed(desk.sign_in(Who::Saved { id: connection.id.clone(), consent: false }));
    assert!(trouble.kind == Kind::Mismatch && trouble.text().contains(LENA.email) && trouble.text().contains(OMAR.email), "{}", trouble.text());
    assert_eq!((kept(&connection), desk.office.connections()), (before, vec![connection.clone()]));
    assert_eq!(desk.fake.set(|stage| stage.live()), 1);
    let (other, _) = desk.sign_in(new()).ended.map_err(|trouble| trouble.text()).unwrap();
    assert_eq!((other.name.as_str(), desk.office.connections().len()), (OMAR.email, 2));
}

#[test]
fn a_second_workspace_of_the_same_person_is_a_connection_of_its_own() {
    let desk = Desk::new();
    let (atlas, orchard) = (desk.repository("atlas"), desk.repository("orchard"));
    let personal = desk.connected();
    desk.office.assign(&atlas, Some(&personal.id)).unwrap();
    let (before, lent) = (kept(&personal), desk.office.lend(&personal.id).map_err(|trouble| trouble.text()).unwrap().bearer().to_owned());
    let work = desk.connected();
    desk.office.assign(&orchard, Some(&work.id)).unwrap();
    assert!(work.subject == personal.subject && work.client != personal.client && work.id != personal.id);
    assert_eq!((personal.name.as_str(), work.name.as_str()), (LENA.email, "lena@example.invalid (2)"));
    assert_eq!((kept(&personal), desk.office.connections()), (before, vec![personal.clone(), work.clone()]));
    assert_eq!((desk.fake.asked("/revoke"), desk.fake.set(|stage| stage.live())), (0, 2), "no session is taken from the first");
    assert_eq!(desk.office.lend(&personal.id).map_err(|trouble| trouble.text()).unwrap().bearer(), lent);
    let paid = |directory: &Path| Connected { office: desk.office.clone(), directory: directory.to_owned() }.account().unwrap();
    assert_eq!((paid(&atlas).name, paid(&orchard).name), (personal.name.clone(), work.name.clone()));

    assert_eq!((desk.office.twin(&work), desk.office.twin(&personal)), (Some(personal.clone()), Some(work.clone())));

    let (again, _) = desk.sign_in(Who::Saved { id: work.id.clone(), consent: false }).ended.map_err(|trouble| trouble.text()).unwrap();
    assert_eq!(again, work);
    assert_eq!((desk.office.lend(&personal.id).map_err(|trouble| trouble.text()).unwrap().bearer(), desk.office.connections().len()), (lent.as_str(), 2));
}

#[test]
fn every_fixed_address_and_code_is_the_one_openai_publishes() {
    let fixed = [wire::SIGN_IN, wire::API, wire::ISSUER, wire::RESOURCE, wire::AUTHORIZE, wire::TOKEN, wire::KEYS, wire::DISCOVERY, wire::MODELS, wire::FIRST_CLIENT, super::SETTINGS, super::BILLING, super::LIMITS, super::generate::RESPONSES, super::generate::CHAT, SCOPE];
    let published = [
        "https://auth.openai.com",
        "https://api.openai.com/v1",
        "https://auth.openai.com",
        "https://api.openai.com/v1",
        "/api/accounts/authorize",
        "/api/accounts/oauth/token",
        "/.well-known/jwks.json",
        "/.well-known/openid-configuration",
        "/models",
        "dynamic_agent_client",
        "https://chatgpt.com/settings/usage",
        "https://platform.openai.com/settings/organization/billing",
        "https://platform.openai.com/settings/organization/limits",
        "/responses",
        "/chat/completions",
        "openid profile email offline_access resource.invoke chatgpt.tokens.use.direct",
    ];
    assert_eq!(fixed, published);
    assert_eq!(wire::OVER, ["invalid_grant", "invalid_refresh_token", "token_expired", "refresh_token_expired", "refresh_token_invalidated", "refresh_token_reused"]);
}

#[test]
fn a_plan_that_could_not_be_checked_is_told_after_signing_in() {
    let usable = json!({"slug": "gpt-plan", "display_name": "GPT Plan", "visibility": "list"});
    let nameless = json!({"id": "gpt-plan", "visibility": "list"});
    let answers = [
        (403, json!({"detail": "This region is not served"}), Kind::Refused, "This region is not served"),
        (404, Value::Null, Kind::Refused, "404"),
        (200, json!({"data": [usable]}), Kind::Refused, "The answer held only: data."),
        (200, json!({"models": []}), Kind::Refused, "The list was empty."),
        (200, json!({"models": [nameless, usable.as_str()]}), Kind::Refused, "It listed 2. The first held id (text), visibility (text)."),
        (403, json!({"error": {"code": "chatpass_v2_scope_not_authorized", "message": "No"}}), Kind::Registration, "The fault is not in your account"),
        (403, json!({"error": {"code": "chatpass_v2_invalid_authorization_context", "message": "No"}}), Kind::Registration, "chatpass_v2_invalid_authorization_context"),
    ];
    for (status, body, kind, words) in answers {
        let desk = Desk::new();
        desk.fake.set(|stage| stage.models = Some((status, body.clone())));
        let (connection, told) = desk.sign_in(new()).ended.map_err(|trouble| trouble.text()).unwrap();
        let told = told.unwrap_or_else(|| panic!("{status} {body} passed for a plan that works"));
        assert!(told.kind == kind && told.text().contains(words), "{status} {body}: {}", told.text());
        assert!(told.text().contains("req_replay"), "{}", told.text());
        assert!(!told.text().contains("Allow plan use"), "{}", told.text());
        assert_eq!(desk.office.find(&connection.id).unwrap().health, Health::Ready);
    }
}

#[test]
fn access_taken_away_is_found_out_by_one_renewal() {
    let desk = Desk::new();
    let connection = desk.connected();
    let before = desk.office.lend(&connection.id).map_err(|trouble| trouble.text()).unwrap().bearer().to_owned();
    desk.fake.set(|stage| stage.end_access());
    assert_eq!(desk.office.models(&connection.id).map_err(|trouble| trouble.text()).unwrap(), [Model { slug: "gpt-plan".into(), name: "GPT Plan".into() }]);
    assert_ne!(desk.office.lend(&connection.id).map_err(|trouble| trouble.text()).unwrap().bearer(), before, "a token OpenAI refused is not lent again");

    let exchanges = desk.fake.asked("/token");
    desk.fake.set(|stage| stage.end_sessions());
    let trouble = desk.office.models(&connection.id).unwrap_err();
    assert!(trouble.kind == Kind::Ended && trouble.text().contains("Sign in again"), "{}", trouble.text());
    assert_eq!((desk.office.find(&connection.id).unwrap().health, kept(&connection), desk.fake.asked("/token")), (Health::Over, None, exchanges + 1));
    assert_eq!(desk.office.lend(&connection.id).err().unwrap().kind, Kind::Ended);
}

#[test]
fn a_renewed_session_the_keychain_refuses_is_told_and_never_put_over_a_newer_one() {
    let desk = Desk::new();
    let connection = desk.stale();
    desk.fake.set(|stage| stage.lasts = 3600);
    let spent = kept(&connection);
    secret::lock(&connection.id, Some(Locked::Saving));
    let lend = |office: &Office| office.lend(&connection.id).map(|loan| loan.bearer().to_owned()).map_err(|trouble| trouble.text()).unwrap();
    let renewed = lend(&desk.office);
    let told = desk.office.unkept().expect("a word about the session that was not saved").text();
    assert!(told.contains("could not be saved") && told.contains("sign in again") && !told.contains(&renewed), "{told}");
    assert_eq!((lend(&desk.office), desk.office.unkept(), kept(&connection) == spent), (renewed.clone(), None, true));
    secret::lock(&connection.id, None);
    assert_eq!(lend(&desk.office), renewed);
    assert_eq!(lend(&desk.reopened()), renewed, "what was held is saved as soon as it can be");

    let desk = Desk::new();
    let connection = desk.stale();
    desk.fake.set(|stage| stage.lasts = 3600);
    secret::lock(&connection.id, Some(Locked::Saving));
    desk.office.lend(&connection.id).map_err(|trouble| trouble.text()).unwrap();
    secret::lock(&connection.id, None);
    let other = desk.reopened();
    let (_attempt, heard) = begin(other.clone(), Who::Saved { id: connection.id.clone(), consent: false });
    ended(&heard, |url| drop(browse(url))).ended.map_err(|trouble| trouble.text()).unwrap();
    let newest = kept(&connection);
    let lent = desk.office.lend(&connection.id).map_err(|trouble| trouble.text()).unwrap();
    assert_eq!(kept(&connection), newest, "a session from another window is not overwritten");
    assert!(String::from_utf8(newest.unwrap()).unwrap().contains(lent.bearer()));
}

#[test]
fn a_disconnect_the_keychain_stopped_can_be_done_again() {
    let desk = Desk::new();
    let connection = desk.connected();
    let health = || desk.office.find(&connection.id).unwrap().health;
    let live = || desk.fake.set(|stage| stage.live());
    secret::lock(&connection.id, Some(Locked::Everything));
    assert_eq!(desk.office.disconnect(&connection.id).unwrap_err().kind, Kind::Store);
    assert_eq!((health(), live(), desk.fake.asked("/revoke")), (Health::Leaving, 1, 0));
    assert!(desk.office.lend(&connection.id).err().unwrap().text().contains("not deleted"));
    assert_eq!(failed(desk.sign_in(Who::Saved { id: connection.id.clone(), consent: false })).0.kind, Kind::Store);
    assert!(desk.office.remove(&connection.id).is_err() && desk.office.find(&connection.id).is_some(), "nothing is forgotten while its sign-in is kept");
    secret::lock(&connection.id, None);
    assert_eq!(desk.office.disconnect(&connection.id).unwrap(), None);
    assert_eq!((health(), live(), kept(&connection)), (Health::SignedOut, 0, None));

    let who = Who::Saved { id: connection.id.clone(), consent: false };
    for (revocation, left, sessions) in [(None, false, 1), (Some(500), true, 2)] {
        desk.sign_in(who.clone()).ended.map_err(|trouble| trouble.text()).unwrap();
        secret::lock(&connection.id, Some(Locked::Everything));
        assert!(desk.office.disconnect(&connection.id).is_err());
        secret::lock(&connection.id, None);
        desk.fake.set(|stage| stage.revocation = revocation);
        let outcome = desk.sign_in(who.clone());
        assert_eq!((outcome.left.is_some(), live()), (left, sessions), "the session left behind is ended first, or told");
        assert_eq!(outcome.ended.map_err(|trouble| trouble.text()).unwrap().0.health, Health::Ready);
        desk.fake.set(|stage| stage.revocation = None);
        desk.office.disconnect(&connection.id).unwrap();
    }
}

#[test]
fn an_approval_for_one_key_never_sends_another() {
    let desk = Desk::new();
    let atlas = desk.repository("atlas");
    let work = with_key(&desk, "Work", KEY);
    desk.office.assign(&atlas, Some(&work.id)).unwrap();
    let courier = Connected { office: desk.office.clone(), directory: atlas.clone() };
    let send = |courier: &Connected, request| courier.send(Order::Walkthrough(request), &Flight::new()).unwrap_err().text;
    courier.find_models().unwrap();
    let request = request_for(&courier.account().unwrap());
    desk.office.keep_key(Some(&work.id), "", OTHER_KEY, None).unwrap();
    let told = send(&courier, &request);
    assert!(told.contains("changed") && told.contains("Nothing was sent."), "{told}");
    let elsewhere = desk.reopened();
    let courier = Connected { office: elsewhere.clone(), directory: atlas };
    desk.fake.set(|stage| stage.keys.insert(OTHER_KEY.to_owned()));
    courier.find_models().unwrap();
    desk.office.keep_key(Some(&work.id), "", KEY, None).unwrap();
    let request = request_for(&courier.account().unwrap());
    assert_eq!(elsewhere.find(&work.id).unwrap().ending.as_deref(), Some("9f1a"));
    assert!(send(&courier, &request).contains("changed"), "the key read while lending is compared too");
    assert_eq!(desk.fake.generations().len(), 0);
}

#[test]
fn reading_the_settings_again_never_brings_back_an_older_choice() {
    let desk = Desk::new();
    let atlas = desk.repository("atlas");
    let keys = [with_key(&desk, "Work", KEY), with_key(&desk, "Home", OTHER_KEY)];
    let stop = Arc::new(AtomicBool::new(false));
    let readers: Vec<_> = (0..3)
        .map(|_| {
            let (office, stop) = (desk.office.clone(), stop.clone());
            thread::spawn(move || {
                while !stop.load(Ordering::Relaxed) {
                    office.look_again();
                }
            })
        })
        .collect();
    let mut older = 0;
    for at in 0..300 {
        let key = &keys[at % 2];
        desk.office.assign(&atlas, Some(&key.id)).unwrap();
        let until = Instant::now() + Duration::from_micros(500);
        let mut brought_back = false;
        while Instant::now() < until {
            brought_back |= desk.office.chosen(&atlas) != Choice::One(key.clone());
        }
        older += usize::from(brought_back);
    }
    stop.store(true, Ordering::Relaxed);
    readers.into_iter().for_each(|reader| reader.join().unwrap());
    assert_eq!(older, 0);
}

#[test]
fn many_tabs_share_one_renewal_and_keep_its_new_token() {
    let desk = Desk::new();
    desk.fake.set(|stage| stage.lasts = 60);
    let connection = desk.connected();
    let before = desk.fake.asked("/token");
    desk.fake.set(|stage| stage.lasts = 3600);
    let start = Arc::new(Barrier::new(6));
    let tabs: Vec<_> = (0..6)
        .map(|at| {
            let (office, start, id) = (if at % 2 == 0 { desk.office.clone() } else { desk.reopened() }, start.clone(), connection.id.clone());
            thread::spawn(move || {
                start.wait();
                office.lend(&id).map(|loan| loan.bearer().to_owned()).map_err(|trouble| trouble.text()).unwrap()
            })
        })
        .collect();
    let mut lent: Vec<String> = tabs.into_iter().map(|tab| tab.join().unwrap()).collect();
    lent.dedup();
    assert_eq!(lent.len(), 1);
    assert_eq!(desk.fake.asked("/token"), before + 1);
    assert!(String::from_utf8(kept(&connection).unwrap()).unwrap().contains(&lent[0]));
    assert!(!desk.seen_fields("refresh_token").contains(&"scope".to_owned()));
}

impl Desk {
    fn seen_fields(&self, grant: &str) -> Vec<String> {
        let seen = self.fake.seen();
        seen.iter().filter(|seen| seen.fields.get("grant_type").is_some_and(|kind| kind == grant)).flat_map(|seen| seen.fields.keys().cloned()).collect()
    }

    fn stale(&self) -> Connection {
        self.fake.set(|stage| stage.lasts = 60);
        self.connected()
    }
}

#[test]
fn a_renewal_that_fails_for_now_keeps_the_session_and_one_that_is_over_clears_it() {
    let desk = Desk::new();
    let connection = desk.stale();
    let before = kept(&connection);
    for answer in [(503, json!({"error": "server_error"})), (400, json!({"error": "invalid_client"})), (429, Value::Null), (403, json!({"error": "odd"}))] {
        desk.fake.set(|stage| stage.renewal = Some(answer.clone()));
        let trouble = desk.office.lend(&connection.id).err().unwrap();
        assert!(matches!(trouble.kind, Kind::Busy | Kind::Refused), "{trouble:?}");
        assert_eq!((kept(&connection), desk.office.find(&connection.id).unwrap().health), (before.clone(), Health::Ready), "{answer:?}");
    }
    for code in super::wire::OVER {
        put(&connection, before.as_ref().unwrap());
        desk.office.alter(&connection.id, |connection| connection.health = Health::Ready).unwrap();
        desk.fake.set(|stage| stage.renewal = Some((400, json!({"error": {"code": code, "message": "Over"}}))));
        let trouble = desk.office.lend(&connection.id).err().unwrap();
        assert!(trouble.kind == Kind::Ended && trouble.text().contains(code) && trouble.text().contains("Sign in again"), "{}", trouble.text());
        assert_eq!((kept(&connection), desk.office.find(&connection.id).unwrap().health), (None, Health::Over));
    }
    let asked = desk.fake.seen().len();
    assert_eq!(desk.office.lend(&connection.id).err().unwrap().kind, Kind::Ended);
    assert_eq!(desk.fake.seen().len(), asked, "an ended session asks OpenAI nothing");
    assert!(desk.office.find(&connection.id).unwrap().client.is_some(), "the registration is kept for the next sign-in");
}

#[test]
fn an_unreachable_service_keeps_the_session() {
    let desk = Desk::new();
    let connection = desk.stale();
    let before = kept(&connection);
    let closed = {
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        format!("http://{}/", listener.local_addr().unwrap())
    };
    let away = Office::open(Some(desk.folder.0.clone()), Service::for_test(&closed));
    let trouble = away.lend(&connection.id).err().unwrap();
    assert!(trouble.kind == Kind::Unreachable && trouble.text().contains("internet connection"), "{}", trouble.text());
    assert_eq!(kept(&connection), before);
    let told = away.disconnect(&connection.id).unwrap().expect("an unconfirmed sign-out");
    assert!(told.text().contains("OpenAI did not confirm it") && told.text().contains("disconnect FastKraken there"), "{}", told.text());
    assert_eq!((kept(&connection), away.find(&connection.id).unwrap().health), (None, Health::SignedOut));
}

#[test]
fn disconnecting_ends_the_session_at_openai_and_here() {
    let desk = Desk::new();
    let connection = desk.connected();
    assert_eq!(desk.office.disconnect(&connection.id).unwrap(), None);
    let seen = desk.fake.seen();
    let revoked = seen.iter().find(|seen| seen.path.ends_with("/revoke")).unwrap();
    assert_eq!((revoked.fields["token_type_hint"].as_str(), Some(&revoked.fields["client_id"])), ("refresh_token", connection.client.as_ref()));
    assert_eq!((kept(&connection), desk.fake.set(|stage| stage.live())), (None, 0));
    assert!(desk.office.lend(&connection.id).err().unwrap().text().contains("signed out"));
    let (again, _) = desk.sign_in(Who::Saved { id: connection.id.clone(), consent: false }).ended.map_err(|trouble| trouble.text()).unwrap();
    assert_eq!((again.id, again.client), (connection.id.clone(), connection.client.clone()));
    for (status, discovery) in [(Some(500), None), (Some(400), None), (None, Some("https://evil.example.invalid/revoke".to_owned())), (None, Some(String::new()))] {
        desk.fake.set(|stage| (stage.revocation, stage.discovery) = (status, discovery.clone()));
        let told = desk.office.disconnect(&connection.id).unwrap().unwrap_or_else(|| panic!("{status:?} {discovery:?} was confirmed"));
        assert_eq!(told.text().matches("did not confirm").count(), 1, "{}", told.text());
        if let Some(led) = discovery.filter(|led| !led.is_empty()) {
            assert!(led.starts_with("https://evil.example.invalid") && told.text().contains("It led to https://evil.example.invalid."), "{}", told.text());
        }
        assert_eq!(kept(&connection), None);
        desk.fake.set(|stage| (stage.revocation, stage.discovery) = (None, None));
        desk.sign_in(Who::Saved { id: connection.id.clone(), consent: false }).ended.map_err(|trouble| trouble.text()).unwrap();
    }
}

#[test]
fn a_renewal_that_comes_back_after_a_sign_out_is_not_used() {
    let desk = Desk::new();
    let connection = desk.stale();
    desk.fake.set(|stage| stage.held = true);
    let (office, id) = (desk.office.clone(), connection.id.clone());
    let lending = thread::spawn(move || office.lend(&id).map(|_| ()));
    let (office, id) = (desk.office.clone(), connection.id.clone());
    thread::sleep(Duration::from_millis(80));
    let leaving = thread::spawn(move || office.disconnect(&id));
    let patience = Instant::now() + Duration::from_secs(10);
    while desk.office.find(&connection.id).unwrap().health != Health::Leaving && Instant::now() < patience {
        thread::sleep(Duration::from_millis(2));
    }
    desk.fake.set(|stage| stage.held = false);
    assert_eq!(lending.join().unwrap().unwrap_err().kind, Kind::Ended);
    assert_eq!(leaving.join().unwrap().unwrap(), None);
    assert_eq!((kept(&connection), desk.fake.set(|stage| stage.live())), (None, 0), "the renewed session is the one that ends");
}

fn with_key(desk: &Desk, name: &str, key: &str) -> Connection {
    desk.fake.set(|stage| stage.keys.insert(key.to_owned()));
    assert_eq!(desk.office.try_key(key, None).unwrap(), None);
    desk.office.keep_key(None, name, key, None).unwrap()
}

#[test]
fn a_key_is_checked_kept_apart_replaced_and_removed() {
    let desk = Desk::new();
    let refused = desk.office.try_key(KEY, None).unwrap_err();
    assert!(refused.kind == Kind::KeyRefused && refused.text().contains("invalid_api_key") && !refused.text().contains(KEY), "{}", refused.text());
    let work = with_key(&desk, "Work", KEY);
    assert_eq!((work.title().as_str(), work.means), ("Work, ending 4c7e", Means::Key));
    assert!(!desk.file().contains(KEY));
    let loan = desk.office.lend(&work.id).map_err(|trouble| trouble.text()).unwrap();
    assert_eq!((loan.means, loan.bearer()), (Means::Key, KEY));
    assert_eq!(desk.office.models(&work.id).unwrap().len(), 2);
    assert_eq!(desk.office.keep_key(None, "Work", OTHER_KEY, None).unwrap().name, "Work (2)");
    let replaced = desk.office.keep_key(Some(&work.id), "", OTHER_KEY, None).unwrap();
    assert_eq!((replaced.id.as_str(), replaced.title().as_str()), (work.id.as_str(), "Work, ending 9f1a"));
    assert_eq!(kept(&work).as_deref(), Some(OTHER_KEY.as_bytes()));
    assert_eq!(desk.office.remove(&work.id).unwrap(), None);
    assert_eq!((kept(&work), desk.office.connections().len()), (None, 1));
    assert_eq!(desk.fake.asked("/revoke") + desk.fake.asked("/token"), 0, "a key never signs in or out");
    desk.fake.set(|stage| stage.models = Some((403, json!({"error": {"code": "missing_scope", "message": "No models here"}}))));
    assert!(desk.office.try_key(KEY, None).unwrap().unwrap().text().contains("can still be a good one"));
    for typed in ["", "short", "two words in here are not a key", "sk-ключ0123456789abcdefgh", &"k".repeat(600)] {
        assert!(key_problem(typed).is_some(), "{typed}");
        assert!(desk.office.keep_key(None, "x", typed, None).is_err());
    }
}

#[test]
fn each_repository_keeps_its_own_connection_and_nothing_stands_in_for_a_lost_one() {
    let desk = Desk::new();
    let (atlas, orchard) = (desk.repository("atlas"), desk.repository("orchard"));
    let personal = desk.connected();
    let courier = |directory: &Path, office: &Arc<Office>| Connected { office: office.clone(), directory: directory.to_owned() };
    assert_eq!(desk.office.chosen(&atlas), Choice::None, "one connection alone is not chosen by itself");
    assert!(courier(&atlas, &desk.office).account().is_none());
    let work = with_key(&desk, "Work", KEY);
    desk.office.assign(&atlas, Some(&personal.id)).unwrap();
    desk.office.assign(&orchard, Some(&work.id)).unwrap();

    let office = desk.reopened();
    let paid = |directory: &Path| courier(directory, &office).account().map(|account| (account.id, account.means));
    assert_eq!((paid(&atlas), paid(&orchard)), (Some((personal.id.clone(), Means::Plan)), Some((work.id.clone(), Means::Key))));
    assert_eq!((office.users(&personal.id), office.users(&work.id)), (vec![atlas.clone()], vec![orchard.clone()]));

    let (subject, service) = work.kept();
    secret::remove_named(subject, service, &work.id).unwrap();
    let trouble = office.lend(&work.id).err().unwrap();
    assert!(trouble.text().contains("no longer in") && trouble.text().contains("does not switch"), "{}", trouble.text());
    assert_eq!((paid(&atlas).map(|paid| paid.0), paid(&orchard)), (Some(personal.id.clone()), None));
    assert!(courier(&orchard, &office).lacking().contains("Work, ending 4c7e is no longer in"));

    office.remove(&personal.id).unwrap();
    assert_eq!((office.chosen(&atlas), paid(&atlas)), (Choice::Gone, None));
    assert!(courier(&atlas, &office).lacking().contains("was removed"));
    let fresh = with_key(&desk, "Fresh", OTHER_KEY);
    office.look_again();
    assert_eq!((office.chosen(&atlas), paid(&atlas)), (Choice::Gone, None), "a new connection is not taken up by itself");
    assert!(office.assign(&atlas, Some("nobody")).is_err());
    office.assign(&atlas, Some(&fresh.id)).unwrap();
    office.assign(&atlas, None).unwrap();
    assert_eq!(office.chosen(&atlas), Choice::None);
}

#[test]
fn a_sign_in_missing_from_the_keychain_asks_for_it_again() {
    let desk = Desk::new();
    let connection = desk.connected();
    for damaged in [None, Some(b"not a session".as_slice())] {
        let (subject, service) = connection.kept();
        match damaged {
            Some(bytes) => secret::put_named(subject, service, &connection.id, bytes).unwrap(),
            None => secret::remove_named(subject, service, &connection.id).unwrap(),
        }
        desk.office.alter(&connection.id, |connection| connection.health = Health::Ready).unwrap();
        let asked = desk.fake.seen().len();
        let trouble = desk.office.lend(&connection.id).err().unwrap();
        assert!(trouble.text().contains("is no longer in") && trouble.text().contains("Sign in again"), "{}", trouble.text());
        assert_eq!((desk.office.find(&connection.id).unwrap().health, desk.fake.seen().len()), (Health::Missing, asked));
    }
}

#[test]
fn linked_worktrees_share_the_choice_of_their_repository() {
    let desk = Desk::new();
    let (root, linked) = (desk.folder.0.join("atlas"), desk.folder.0.join("atlas-linked"));
    fs::create_dir(&root).unwrap();
    let git = |args: &[&str]| assert!(bundled_command(&root).unwrap().args(args).output().unwrap().status.success(), "git {args:?}");
    git(&["init", "-q", "-b", "main"]);
    git(&["-c", "user.name=Lena", "-c", "user.email=lena@example.invalid", "commit", "-q", "--allow-empty", "-m", "Start"]);
    git(&["worktree", "add", "-q", "-b", "side", linked.to_str().unwrap()]);
    let work = with_key(&desk, "Work", KEY);
    let common = |path: &Path| crate::repository::Repository::open(path).unwrap().common_dir().to_owned();
    desk.office.assign(&common(&root), Some(&work.id)).unwrap();
    assert_eq!(desk.office.chosen(&common(&linked)), Choice::One(work));
}

#[test]
fn the_saved_file_forgives_what_it_cannot_read() {
    let folder = Folder::new();
    let service = || Service::for_test("http://127.0.0.1:9/");
    let text = json!({
        "host": "urn:uuid:1", "later": true,
        "connections": [{"id": "a", "means": "Key", "name": "Work", "health": "Ready", "ending": "4c7e"}, {"id": "b", "means": "Telepathy", "name": "?"}, 7],
        "repositories": [{"directory": [47, 255], "connection": "a"}, {"directory": "no"}]
    });
    fs::write(folder.0.join("openai.json"), text.to_string()).unwrap();
    let office = Office::open(Some(folder.0.clone()), service());
    assert_eq!((office.connections().len(), office.users("a").len(), office.problem()), (1, 1, None));
    fs::write(folder.0.join("openai.json"), "{broken").unwrap();
    let office = Office::open(Some(folder.0.clone()), service());
    assert!(office.connections().is_empty());
    assert!(office.problem().unwrap().contains("openai.json.broken"));
    assert_eq!(office.problem(), None);
    let host = office.host().unwrap();
    assert!(host.starts_with("urn:uuid:") && host.len() == 45 && host.as_bytes()[23] == b'4', "{host}");
    assert_eq!(Office::open(Some(folder.0.clone()), service()).host().unwrap(), host);
}

#[test]
fn a_code_is_exchanged_once_with_its_own_verifier() {
    let desk = Desk::new();
    let service = Service::for_test(&desk.fake.base());
    let asking = Asking { client: None, host: "urn:uuid:1", email: None, consent: false, redirect: "http://127.0.0.1:5/auth/callback", state: "s", nonce: "n", challenge: "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM" };
    let back = sent_back(&service.authorize(&asking).unwrap()).unwrap();
    let answer = query(&back);
    let exchange = |verifier: &str| service.exchange(&Exchange { client: &answer["client_id"], code: &answer["code"], verifier, redirect: asking.redirect }, 0);
    assert!(exchange("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk").is_ok());
    let trouble = exchange("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk").unwrap_err().text();
    assert!(trouble.contains("invalid_grant") && !trouble.contains(&answer["code"]), "{trouble}");
}
