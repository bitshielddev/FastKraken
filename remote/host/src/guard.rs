use std::fmt;

use anyhow::{Result, anyhow};
use axum::http::{HeaderMap, HeaderName, Uri, header};
use subtle::ConstantTimeEq;

const TOKEN_BYTES: usize = 32;

pub struct Token(String);

impl Token {
    pub fn random() -> Result<Self> {
        let mut bytes = [0; TOKEN_BYTES];
        getrandom::fill(&mut bytes).map_err(|error| anyhow!("no random numbers for the token: {error}"))?;
        Ok(Self(bytes.iter().map(|byte| format!("{byte:02x}")).collect()))
    }

    pub fn matches(&self, given: &str) -> bool {
        self.0.as_bytes().ct_eq(given.as_bytes()).into()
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

pub fn has_token(uri: &Uri, token: &Token) -> bool {
    let mut given = uri.query().unwrap_or_default().split('&').filter_map(|pair| pair.strip_prefix("token="));
    let first = given.next();
    given.next().is_none() && first.is_some_and(|value| token.matches(value))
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
        assert!(first.matches(first.reveal()));
        assert!(!first.matches(second.reveal()));
        assert!(!first.matches(""));
        assert!(!first.matches(&first.reveal()[1..]));
        assert!(!first.matches(&format!("{}0", first.reveal())));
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

    #[test]
    fn the_token_must_be_given_exactly_once() {
        let token = Token::random().unwrap();
        let right = token.reveal();
        let accepted = |query: String| has_token(&format!("/ws?{query}").parse().unwrap(), &token);
        assert!(accepted(format!("token={right}")));
        assert!(accepted(format!("stats=1&token={right}&shot=1")));
        assert!(!accepted(String::new()));
        assert!(!accepted("token=".into()));
        assert!(!accepted("token=0".into()));
        assert!(!accepted(format!("Token={right}")));
        assert!(!accepted(format!("token={right}&token=0")));
        assert!(!accepted(format!("token=0&token={right}")));
        assert!(!has_token(&"/ws".parse().unwrap(), &token));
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
