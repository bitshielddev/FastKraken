use std::collections::VecDeque;
use std::fmt;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow};
use axum::http::{HeaderMap, HeaderName, Uri, header};
use fk_remote_protocol::{host_proof, page_proof};
use parking_lot::Mutex;
use subtle::ConstantTimeEq;

const TOKEN_BYTES: usize = 32;
const TOKEN_DIGITS: usize = 2 * TOKEN_BYTES;
const TIME_DIGITS: usize = 16;
const LONGEST_CHALLENGE: Duration = Duration::from_secs(30);

fn random_digits() -> Result<String> {
    let mut bytes = [0; TOKEN_BYTES];
    getrandom::fill(&mut bytes).map_err(|error| anyhow!("no random numbers: {error}"))?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

fn are_digits(text: &str, count: usize) -> bool {
    text.len() == count && text.bytes().all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

pub struct Token(String);

impl Token {
    pub fn random() -> Result<Self> {
        random_digits().map(Self)
    }

    pub fn reveal(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Token {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("Token")
    }
}

fn is_local_authority(authority: &str) -> bool {
    let (name, port) = match authority.split_once(':') {
        Some((name, port)) => (name, Some(port)),
        None => (authority, None),
    };
    let port_is_valid = port.is_none_or(|port| port.parse::<u16>().is_ok() && port.bytes().all(|byte| byte.is_ascii_digit()));
    port_is_valid && (name == "127.0.0.1" || name.eq_ignore_ascii_case("localhost"))
}

fn only_value(headers: &HeaderMap, name: HeaderName) -> Option<&str> {
    let mut values = headers.get_all(name).iter();
    let value = values.next()?;
    if values.next().is_some() { None } else { value.to_str().ok() }
}

pub fn host_is_local(headers: &HeaderMap, uri: &Uri) -> bool {
    uri.authority().is_none_or(|authority| is_local_authority(authority.as_str()))
        && only_value(headers, header::HOST).is_some_and(is_local_authority)
}

pub fn origin_is_local(headers: &HeaderMap) -> bool {
    only_value(headers, header::ORIGIN)
        .and_then(|origin| origin.strip_prefix("http://"))
        .is_some_and(is_local_authority)
}

fn parameter<'a>(uri: &'a Uri, name: &str) -> Option<&'a str> {
    let mut given = uri.query()?.split('&').filter_map(|pair| pair.strip_prefix(name)?.strip_prefix('='));
    given.next().filter(|_| given.next().is_none())
}

pub struct Challenge {
    pub nonce: String,
    pub proof: String,
}

pub struct Challenges {
    token: Arc<Token>,
    began: Instant,
    used: Mutex<VecDeque<(Duration, String)>>,
}

impl Challenges {
    pub fn new(token: Arc<Token>, began: Instant) -> Self {
        Self { token, began, used: Mutex::default() }
    }

    pub fn answer(&self, uri: &Uri, now: Instant) -> Option<Challenge> {
        let page = parameter(uri, "page").filter(|page| are_digits(page, TOKEN_DIGITS))?;
        let time = now.saturating_duration_since(self.began).as_millis() as u64;
        let nonce = format!("{time:0TIME_DIGITS$x}{}", random_digits().ok()?);
        let proof = host_proof(self.token.reveal(), page, &nonce);
        Some(Challenge { nonce, proof })
    }

    pub fn accepts(&self, uri: &Uri, now: Instant) -> bool {
        let (Some(nonce), Some(proof)) = (parameter(uri, "nonce"), parameter(uri, "proof")) else { return false };
        if !are_digits(nonce, TIME_DIGITS + TOKEN_DIGITS) {
            return false;
        }
        let expected = page_proof(self.token.reveal(), uri.path(), nonce);
        if !bool::from(expected.as_bytes().ct_eq(proof.as_bytes())) {
            return false;
        }
        let now = now.saturating_duration_since(self.began);
        let issued = u64::from_str_radix(&nonce[..TIME_DIGITS], 16).map(Duration::from_millis).unwrap_or(Duration::MAX);
        if issued > now || now - issued > LONGEST_CHALLENGE {
            return false;
        }
        let mut used = self.used.lock();
        while used.pop_front_if(|(at, _)| now.saturating_sub(*at) > LONGEST_CHALLENGE).is_some() {}
        if used.iter().any(|(_, old)| old == nonce) {
            return false;
        }
        used.push_back((now, nonce.to_owned()));
        true
    }
}

pub fn is_web_link(url: &str) -> bool {
    let scheme = url.split_once("://").map(|(scheme, _)| scheme);
    scheme.is_some_and(|scheme| scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https"))
        && !url.contains(|character: char| character.is_control() || character.is_whitespace())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn headers(pairs: &[(HeaderName, &str)]) -> HeaderMap {
        let mut headers = HeaderMap::new();
        for (name, value) in pairs {
            headers.append(name, value.parse().unwrap());
        }
        headers
    }

    #[test]
    fn a_token_is_64_hex_digits_and_new_every_time() {
        let (first, second) = (Token::random().unwrap(), Token::random().unwrap());
        for token in [&first, &second] {
            assert_eq!(token.reveal().len(), 64);
            assert!(token.reveal().bytes().all(|byte| byte.is_ascii_hexdigit()));
            assert_eq!(format!("{token:?}"), "Token");
        }
        assert_ne!(first.reveal(), second.reveal());
    }

    #[test]
    fn only_this_machine_is_an_accepted_host() {
        let origin_form: Uri = "/ws".parse().unwrap();
        for host in ["127.0.0.1", "127.0.0.1:8137", "localhost", "LocalHost:9", "localhost:65535"] {
            assert!(host_is_local(&headers(&[(header::HOST, host)]), &origin_form), "{host}");
        }
        for host in [
            "",
            "example.com",
            "example.com:8137",
            "127.0.0.1.example.com",
            "localhost.example.com",
            "localhost.",
            "127.0.0.2",
            "0.0.0.0:8137",
            "192.168.0.10:8137",
            "[::1]:8137",
            "127.0.0.1:",
            "127.0.0.1:80:80",
            "127.0.0.1:+80",
            "127.0.0.1:65536",
            "user@127.0.0.1",
            "127.0.0.1@example.com",
            "127.0.0.1, example.com",
            " 127.0.0.1",
        ] {
            assert!(!host_is_local(&headers(&[(header::HOST, host)]), &origin_form), "{host}");
        }
        assert!(!host_is_local(&HeaderMap::new(), &origin_form));
        let twice = headers(&[(header::HOST, "127.0.0.1"), (header::HOST, "example.com")]);
        assert!(!host_is_local(&twice, &origin_form));
        let local = headers(&[(header::HOST, "127.0.0.1")]);
        assert!(host_is_local(&local, &"http://127.0.0.1:8137/ws".parse().unwrap()));
        assert!(!host_is_local(&local, &"http://example.com/ws".parse().unwrap()));
    }

    #[test]
    fn only_pages_of_this_machine_are_an_accepted_origin() {
        for origin in ["http://127.0.0.1:8137", "http://localhost:8137", "http://127.0.0.1"] {
            assert!(origin_is_local(&headers(&[(header::ORIGIN, origin)])), "{origin}");
        }
        for origin in [
            "",
            "null",
            "http://example.com",
            "http://127.0.0.1.example.com",
            "http://example.com/127.0.0.1",
            "http://127.0.0.1:8137/",
            "https://example.com",
            "file://127.0.0.1",
            "chrome-extension://localhost",
            "127.0.0.1:8137",
        ] {
            assert!(!origin_is_local(&headers(&[(header::ORIGIN, origin)])), "{origin}");
        }
        assert!(!origin_is_local(&HeaderMap::new()));
        let twice = headers(&[(header::ORIGIN, "http://127.0.0.1"), (header::ORIGIN, "http://example.com")]);
        assert!(!origin_is_local(&twice));
    }

    fn uri(text: String) -> Uri {
        text.parse().unwrap()
    }

    fn challenges() -> (Challenges, String, Instant) {
        let token = Arc::new(Token::random().unwrap());
        let (secret, now) = (token.reveal().to_owned(), Instant::now());
        (Challenges::new(token, now), secret, now)
    }

    #[test]
    fn the_host_proves_that_it_knows_the_token_without_naming_it() {
        let (challenges, token, now) = challenges();
        let page = "0a".repeat(32);
        let ask = |query: String| challenges.answer(&uri(format!("/challenge{query}")), now);
        let challenge = ask(format!("?page={page}")).unwrap();
        assert_eq!(challenge.proof, host_proof(&token, &page, &challenge.nonce));
        assert!(!challenge.nonce.contains(&token) && !challenge.proof.contains(&token));
        assert_ne!(ask(format!("?page={page}")).unwrap().nonce, challenge.nonce);
        for query in [
            String::new(),
            "?page=".into(),
            format!("?page={}", &page[1..]),
            format!("?page={page}0"),
            format!("?page={}", page.to_uppercase()),
            format!("?page={page}&page={page}"),
        ] {
            assert!(ask(query.clone()).is_none(), "{query}");
        }
    }

    #[test]
    fn a_page_gets_in_once_with_each_proof_and_only_where_it_was_meant_for() {
        let (challenges, token, now) = challenges();
        let nonce = || challenges.answer(&uri(format!("/challenge?page={}", "00".repeat(32))), now).unwrap().nonce;
        let accepts = |path: &str, query: String, at| challenges.accepts(&uri(format!("{path}?{query}")), at);
        let right = |nonce: &str| format!("nonce={nonce}&proof={}", page_proof(&token, "/ws", nonce));
        let (first, second, third) = (nonce(), nonce(), nonce());
        assert!(!accepts("/debug/shot", right(&first), now));
        assert!(accepts("/ws", right(&first), now));
        assert!(!accepts("/ws", right(&first), now));
        assert!(accepts("/ws", format!("stats=1&{}", right(&second)), now + LONGEST_CHALLENGE));
        assert!(!accepts("/ws", right(&third), now + LONGEST_CHALLENGE + Duration::from_millis(1)));
        let fourth = nonce();
        for query in [
            String::new(),
            format!("token={token}"),
            format!("nonce={fourth}"),
            format!("nonce={fourth}&proof="),
            format!("nonce={fourth}&proof={token}"),
            format!("nonce={fourth}&proof={}", host_proof(&token, "/ws", &fourth)),
            format!("nonce={fourth}&proof={}", page_proof("another", "/ws", &fourth)),
            format!("nonce={first}&proof={}", page_proof(&token, "/ws", &fourth)),
            format!("{}0", right(&fourth)),
            format!("{0}&{0}", right(&fourth)),
            right(""),
            right("0"),
            right(&"é".repeat(40)),
            right(&"f".repeat(TIME_DIGITS + TOKEN_DIGITS)),
        ] {
            let uri = format!("/ws?{query}").parse::<Uri>();
            assert!(uri.is_err() || !challenges.accepts(&uri.unwrap(), now), "{query}");
        }
        assert!(accepts("/ws", right(&fourth), now));
    }

    #[test]
    fn only_web_links_leave_the_host() {
        for url in ["http://example.com", "https://example.com/a?b=c#d", "HTTPS://example.com"] {
            assert!(is_web_link(url), "{url}");
        }
        for url in [
            "",
            "example.com",
            "file:///etc/passwd",
            "javascript:alert(1)",
            "javascript://example.com/%0aalert(1)",
            "data:text/html,hello",
            "ssh://example.com",
            "x-apple.systempreferences:com.apple.preference",
            " https://example.com",
            "https://example.com/\njavascript:alert(1)",
        ] {
            assert!(!is_web_link(url), "{url}");
        }
    }
}
