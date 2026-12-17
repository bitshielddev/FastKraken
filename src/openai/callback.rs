use super::{
    trouble::{Kind, Trouble, clean, code, local},
    wire::ISSUER,
};
use std::{
    io::{ErrorKind, Read, Write},
    net::{Shutdown, TcpListener, TcpStream},
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, Instant},
};
use url::Url;

pub(super) const PATH: &str = "/auth/callback";
const BEAT: Duration = Duration::from_millis(15);
const SLOW: Duration = Duration::from_secs(10);
const HEAD: usize = 1024 * 1024;
const VISITORS: usize = 24;

const BACK: &str = "FastKraken has the answer. Go back to it to see how the sign-in went. You can close this page.";
const NOT_HERE: &str = "There is nothing to see here. FastKraken is waiting for OpenAI's answer at another address.";

pub(super) struct Answer {
    pub(super) code: String,
    pub(super) client: Option<String>,
    pub(super) held: String,
}

pub(super) struct Door {
    listener: TcpListener,
    port: u16,
}

struct Visitor {
    stream: TcpStream,
    head: Vec<u8>,
    since: Instant,
}

enum Heard {
    More,
    Gone,
    Asked(String),
}

impl Visitor {
    fn hear(&mut self) -> Heard {
        let mut part = [0; 4096];
        loop {
            match self.stream.read(&mut part) {
                Ok(0) => return Heard::Gone,
                Ok(count) => self.head.extend_from_slice(&part[..count]),
                Err(error) if error.kind() == ErrorKind::Interrupted => continue,
                Err(error) if error.kind() == ErrorKind::WouldBlock => break,
                Err(_) => return Heard::Gone,
            }
            if self.head.len() > HEAD {
                return Heard::Gone;
            }
        }
        if let Some(end) = self.head.windows(4).position(|part| part == b"\r\n\r\n") {
            return Heard::Asked(String::from_utf8_lossy(&self.head[..end]).into_owned());
        }
        if self.since.elapsed() > SLOW { Heard::Gone } else { Heard::More }
    }

    fn tell(mut self, status: &str, text: &str) {
        let page = format!(
            "<!DOCTYPE html><html lang=\"en\"><meta charset=\"utf-8\"><title>FastKraken</title><style>body{{font:17px/1.5 -apple-system,system-ui,sans-serif;max-width:32em;margin:18vh auto;padding:0 1em}}@media(prefers-color-scheme:dark){{body{{background:#16181d;color:#e8eaf0}}}}</style><h1>FastKraken</h1><p>{text}</p></html>"
        );
        let _ = self.stream.set_nonblocking(false);
        let _ = self.stream.set_write_timeout(Some(Duration::from_secs(2)));
        let _ = write!(
            self.stream,
            "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nX-Content-Type-Options: nosniff\r\nContent-Security-Policy: default-src 'none'; style-src 'unsafe-inline'; frame-ancestors 'none'\r\nConnection: close\r\n\r\n{page}",
            page.len()
        );
        let _ = self.stream.flush();
        let _ = self.stream.shutdown(Shutdown::Write);
    }
}

impl Door {
    pub(super) fn open() -> Result<Self, Trouble> {
        let opened = TcpListener::bind(("127.0.0.1", 0)).and_then(|listener| {
            listener.set_nonblocking(true)?;
            let port = listener.local_addr()?.port();
            Ok(Self { listener, port })
        });
        opened.map_err(|error| {
            let mut trouble = local(format!("FastKraken could not listen on this computer for OpenAI's answer ({})", error.kind()));
            trouble.next = "A firewall or security app may be in the way. Allow FastKraken to accept local connections, then try again.".to_owned();
            trouble
        })
    }

    pub(super) fn redirect(&self) -> String {
        format!("http://127.0.0.1:{}{PATH}", self.port)
    }

    pub(super) fn wait(self, state: &str, stop: &AtomicBool, patience: Duration) -> Result<Answer, Trouble> {
        let until = Instant::now() + patience;
        let mut visitors: Vec<Visitor> = Vec::new();
        loop {
            if stop.load(Ordering::Relaxed) {
                return Err(cancelled());
            }
            if Instant::now() >= until {
                let minutes = patience.as_secs().div_ceil(60);
                let what = format!("No answer came from the browser in {minutes} minutes, so FastKraken stopped waiting.");
                return Err(Trouble::new(Kind::Refused, what, "Try again, and finish the sign-in on OpenAI's page. If that page showed an error, its words say what went wrong."));
            }
            while let Ok((stream, _)) = self.listener.accept() {
                if visitors.len() >= VISITORS {
                    visitors.remove(0);
                }
                if stream.set_nonblocking(true).is_ok() {
                    visitors.push(Visitor { stream, head: Vec::new(), since: Instant::now() });
                }
            }
            let mut index = 0;
            while index < visitors.len() {
                match visitors[index].hear() {
                    Heard::More => index += 1,
                    Heard::Gone => drop(visitors.swap_remove(index)),
                    Heard::Asked(head) => {
                        let visitor = visitors.swap_remove(index);
                        match self.called(&head) {
                            Some(url) => {
                                drop(self.listener);
                                visitor.tell("200 OK", BACK);
                                return answered(&url, state);
                            }
                            None => visitor.tell("404 Not Found", NOT_HERE),
                        }
                    }
                }
            }
            thread::sleep(BEAT);
        }
    }

    fn called(&self, head: &str) -> Option<Url> {
        let mut lines = head.split("\r\n");
        let mut first = lines.next()?.split(' ');
        let (method, target, version) = (first.next()?, first.next()?, first.next()?);
        let here = format!("127.0.0.1:{}", self.port);
        let mut hosts = lines.filter_map(|line| line.split_once(':')).filter(|(name, _)| name.eq_ignore_ascii_case("host"));
        let host = hosts.next().is_some_and(|(_, host)| host.trim() == here) && hosts.next().is_none();
        if method != "GET" || !version.starts_with("HTTP/1.") || !target.starts_with('/') || !host {
            return None;
        }
        Url::parse(&format!("http://{here}{target}")).ok().filter(|url| url.path() == PATH)
    }
}

pub(super) fn cancelled() -> Trouble {
    Trouble::new(Kind::Cancelled, "The sign-in was cancelled.", "Nothing was changed.")
}

fn names(url: &Url) -> String {
    let names: Vec<String> = url.query_pairs().filter_map(|(name, _)| code(&name)).take(8).collect();
    if names.is_empty() { "It held nothing.".to_owned() } else { format!("It held only: {}.", names.join(", ")) }
}

fn answered(url: &Url, state: &str) -> Result<Answer, Trouble> {
    let one = |name: &'static str| {
        let mut values = url.query_pairs().filter(|(key, _)| key == name).map(|(_, value)| value.into_owned());
        let first = values.next();
        if values.next().is_some() { Err(name) } else { Ok(first.filter(|value| !value.is_empty())) }
    };
    let twice = |name: &str| Trouble::new(Kind::Unsafe, "The answer from the browser said the same thing twice, so FastKraken did not use it.", "Try again.").answered(format!("It held {name} more than once."));
    let held = names(url);
    let given = one("state").map_err(twice)?;
    let error = one("error").map_err(twice)?.map(|error| turned_down(&error, one("error_description").ok().flatten().as_deref()));
    if given.as_deref() != Some(state) {
        let fault = if given.is_some() { "Its state was not the one FastKraken sent." } else { "It held no state." };
        let said = error.and_then(|error| error.answer);
        let told: Vec<&str> = [Some(fault), Some(held.as_str()), said.as_deref()].into_iter().flatten().collect();
        let what = "The answer that came back did not belong to this sign-in, so FastKraken did not use it.";
        return Err(Trouble::new(Kind::Unsafe, what, "Try again, and use only the page that FastKraken opens.").answered(told.join(" ")));
    }
    if let Some((_, other)) = url.query_pairs().find(|(name, value)| name == "iss" && value != ISSUER) {
        let told = if other.is_empty() { "It did not say who sent it.".to_owned() } else { format!("It says it is from {}.", clean(&other, &[])) };
        let what = "The answer that came back was not from OpenAI's sign-in, so FastKraken did not use it.";
        return Err(Trouble::new(Kind::Unsafe, what, "Try again, and use only the page that FastKraken opens.").answered(format!("{told} FastKraken expects {ISSUER}.")));
    }
    if let Some(error) = error {
        return Err(error);
    }
    let code = one("code").map_err(twice)?.ok_or_else(|| Trouble::new(Kind::Refused, "The answer from the browser held no sign-in code.", "Try again.").answered(held.clone()))?;
    Ok(Answer { code, client: one("client_id").map_err(twice)?, held })
}

fn turned_down(error: &str, description: Option<&str>) -> Trouble {
    let told = description.map(|text| clean(text, &[])).filter(|text| !text.is_empty());
    let name = code(error).unwrap_or_else(|| "an unreadable error".to_owned());
    let said = match told {
        Some(told) => format!("OpenAI's page answered {name}: “{told}”."),
        None => format!("OpenAI's page answered {name}."),
    };
    if error == "access_denied" {
        let what = "The sign-in was turned down on OpenAI's page, so FastKraken is not connected.";
        return Trouble::new(Kind::Declined, what, "If that was not what you meant, try again and allow FastKraken to use your plan. An OpenAI API key works too.").answered(said);
    }
    Trouble::new(Kind::Refused, "OpenAI's page could not finish the sign-in.", "Try again in a while.").answered(said)
}

#[cfg(test)]
pub(super) fn said(url: &str, state: &str) -> Result<Answer, Trouble> {
    answered(&Url::parse(url).unwrap(), state)
}

