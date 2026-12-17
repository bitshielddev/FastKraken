use std::path::Path;

const NAMES: &[&str] = &[
    ".netrc", "_netrc", ".npmrc", ".pypirc", ".htpasswd", ".git-credentials", ".pgpass", ".dockercfg", "id_rsa", "id_dsa", "id_ecdsa",
    "id_ed25519", "credentials", "credentials.json", "master.key", "kubeconfig",
];
const ENDINGS: &[&str] = &["pem", "key", "p12", "pfx", "jks", "keystore", "kdbx", "ppk", "tfstate", "tfvars", "env", "envrc"];
const LONGEST: usize = 512;
const SAMPLES: &[&str] = &["example", "sample", "template", "dist", "defaults"];

const TOKENS: &[(&str, &str, usize)] = &[
    ("AKIA", "an AWS access key", 16),
    ("ASIA", "an AWS access key", 16),
    ("ghp_", "a GitHub token", 30),
    ("gho_", "a GitHub token", 30),
    ("ghu_", "a GitHub token", 30),
    ("ghs_", "a GitHub token", 30),
    ("ghr_", "a GitHub token", 30),
    ("github_pat_", "a GitHub token", 30),
    ("glpat-", "a GitLab token", 16),
    ("xoxb-", "a Slack token", 16),
    ("xoxp-", "a Slack token", 16),
    ("xoxa-", "a Slack token", 16),
    ("xoxs-", "a Slack token", 16),
    ("AIza", "a Google API key", 30),
    ("sk_live_", "a Stripe key", 16),
    ("rk_live_", "a Stripe key", 16),
    ("npm_", "an npm token", 30),
    ("sk-", "an API key", 20),
];

const LABELS: &[&str] =
    &["password", "passwd", "passphrase", "secret", "token", "apikey", "accesskey", "privatekey", "secretkey", "clientsecret", "authtoken"];
const STAND_INS: &[&str] = &["example", "changeme", "change-me", "placeholder", "redacted", "your-", "your_", "xxxx", "dummy", "****", "...."];

pub(crate) fn named(path: &Path) -> bool {
    let Some(name) = path.file_name().map(|name| name.to_string_lossy().to_ascii_lowercase()) else { return false };
    if SAMPLES.iter().any(|sample| name.ends_with(&format!(".{sample}")) || name.contains(&format!(".{sample}."))) {
        return false;
    }
    let ending = name.rsplit_once('.').map(|(_, ending)| ending);
    NAMES.contains(&name.as_str())
        || name.starts_with(".env.")
        || ending.is_some_and(|ending| ENDINGS.contains(&ending))
        || (name.starts_with("secrets.") && !matches!(ending, Some("rs" | "py" | "js" | "ts" | "go" | "md" | "java" | "rb" | "swift" | "kt")))
        || ((name.starts_with("service-account") || name.starts_with("service_account")) && ending == Some("json"))
}

pub(crate) fn written(line: &str) -> Option<&'static str> {
    if line.contains("-----BEGIN ") && line.contains("PRIVATE KEY") {
        return Some("a private key");
    }
    token(line).or_else(|| jwt(line)).or_else(|| address(line)).or_else(|| assigned(line))
}

fn word(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '_' | '-')
}

fn near(text: &str) -> &str {
    &text[..text.floor_char_boundary(LONGEST)]
}

fn token(line: &str) -> Option<&'static str> {
    TOKENS.iter().find_map(|(start, what, least)| {
        let found = line.match_indices(start).any(|(at, _)| {
            if line[..at].chars().next_back().is_some_and(word) {
                return false;
            }
            let rest = near(&line[at + start.len()..]).split(|c| !word(c)).next().unwrap_or_default();
            rest.len() >= *least && rest.bytes().any(|b| b.is_ascii_digit()) && !stands_in(rest)
        });
        found.then_some(*what)
    })
}

fn jwt(line: &str) -> Option<&'static str> {
    let mut words = line.split(|c: char| !word(c) && c != '.');
    let found = words.any(|word| {
        let parts: Vec<&str> = word.split('.').collect();
        matches!(parts.as_slice(), [head, body, sign] if head.starts_with("eyJ") && body.starts_with("eyJ") && sign.len() >= 16)
    });
    found.then_some("a signed token")
}

fn address(line: &str) -> Option<&'static str> {
    let found = line.match_indices("://").any(|(at, _)| {
        let rest = line[at + 3..].split(|c: char| c.is_whitespace() || matches!(c, '/' | '"' | '\'' | '`' | '>' | ')')).next().unwrap_or_default();
        let Some((login, host)) = rest.rsplit_once('@') else { return false };
        let Some((user, password)) = login.split_once(':') else { return false };
        !user.is_empty() && !host.is_empty() && password.len() >= 4 && !open(password) && !stands_in(password)
    });
    found.then_some("a password in an address")
}

fn open(value: &str) -> bool {
    value.starts_with(['$', '{', '<', '%', '*', '[', '(', '&']) || value.contains("${") || value.contains("{{")
}

fn stands_in(value: &str) -> bool {
    let value = value.to_ascii_lowercase();
    STAND_INS.iter().any(|word| value.contains(word))
}

fn label(text: &str) -> bool {
    let text = text.trim_end().trim_end_matches(['"', '\'', ']']);
    let name: String = text.chars().rev().take_while(|c| word(*c)).filter(|c| c.is_ascii_alphanumeric()).collect();
    let name: String = name.chars().rev().collect::<String>().to_ascii_lowercase();
    LABELS.iter().any(|label| name.ends_with(label))
}

fn assigned(line: &str) -> Option<&'static str> {
    let found = line.match_indices(['=', ':']).any(|(at, _)| {
        if !label(&line[..at]) {
            return false;
        }
        let rest = near(&line[at + 1..]).trim_start_matches([':', '=', '>']).trim_start();
        let compared = line[at + 1..].starts_with(['=', '>']);
        let quoted = rest.chars().next().filter(|c| matches!(c, '"' | '\''));
        let value = match quoted {
            Some(quote) => rest[1..].split(quote).next().unwrap_or_default(),
            None => rest.split(|c: char| c.is_whitespace() || matches!(c, ',' | ';' | '#')).next().unwrap_or_default(),
        };
        let classes = [
            value.bytes().any(|b| b.is_ascii_digit()),
            value.bytes().any(|b| b.is_ascii_alphabetic()),
            value.bytes().any(|b| b.is_ascii_punctuation()),
        ];
        let mixed = classes.iter().filter(|held| **held).count() >= 2;
        let literal = |c: char| c.is_ascii_graphic() && (quoted.is_some() || !matches!(c, '(' | ')' | '<' | '>' | '{' | '}' | '[' | ']' | '&' | '|'));
        let whole = value.chars().all(literal) && (quoted.is_some() || (!compared && classes[0] && classes[1] && !value.contains("::")));
        value.len() >= 8 && mixed && whole && !open(value) && !stands_in(value)
    });
    found.then_some("a password or key")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn joined(parts: &[&str]) -> String {
        parts.concat()
    }

    #[test]
    fn files_that_usually_hold_credentials_are_known_by_name() {
        for path in [
            ".env", "deploy/.env.production", "keys/id_rsa", "keys/ID_ED25519", "server.pem", "tls/site.key", "store.p12", "app.keystore", ".npmrc",
            "home/.netrc", "aws/credentials", "secrets.yml", "ci/secrets.prod.json", "infra/main.tfstate", "service-account-prod.json", "vault.kdbx",
            "prod.env", ".envrc", "infra/terraform.tfvars",
        ] {
            assert!(named(Path::new(path)), "{path}");
        }
        for path in [
            ".env.example", ".env.sample", "deploy/.env.template.local", "src/environment.rs", "src/secrets.rs", "keys.rs", "id_rsa.pub", "keyboard.md",
            "docs/credentials.md", "monkey", "src/key.rs", "service-account.md", "README.md", "prod.env.example",
            "src/env.rs",
        ] {
            assert!(!named(Path::new(path)), "{path}");
        }
    }

    #[test]
    fn lines_that_look_like_credentials_are_named_by_kind() {
        let digits = "0123456789abcdefABCDEF0123456789abcd";
        let cases = [
            (joined(&["-----BEGIN RSA ", "PRIVATE KEY-----"]), "a private key"),
            (joined(&["key = AK", "IAQ2W3E4R5T6Y7U8I9"]), "an AWS access key"),
            (joined(&["export GH=gh", "p_", digits]), "a GitHub token"),
            (joined(&["\"github_", "pat_", digits, "\""]), "a GitHub token"),
            (joined(&["glpa", "t-", digits]), "a GitLab token"),
            (joined(&["hook: xox", "b-1234-5678-", digits]), "a Slack token"),
            (joined(&["AI", "za", digits]), "a Google API key"),
            (joined(&["sk_li", "ve_", digits]), "a Stripe key"),
            (joined(&["//registry/:_authToken=np", "m_", digits]), "an npm token"),
            (joined(&["OPENAI=s", "k-proj-", digits]), "an API key"),
            (joined(&["Bearer ey", "JhbGciOi.ey", "JzdWIiOi.", digits]), "a signed token"),
            (joined(&["url = https://lena:", "harbour7@tiles.example.com/x"]), "a password in an address"),
            (joined(&["db_pass", "word = \"harbour-7-lights\""]), "a password or key"),
            (joined(&["  \"client_sec", "ret\": \"a8f5f167f44f4964e6c998dee827110c\","]), "a password or key"),
            (joined(&["pass", "word := \"Tr0ub4dor&3(x)\""]), "a password or key"),
            (joined(&["API_KEY", "=a8f5f167f44f4964e6c9"]), "a password or key"),
            (joined(&["SECRET_TOK", "EN: q7w8e9r0t1"]), "a password or key"),
        ];
        for (line, what) in cases {
            assert_eq!(written(&line), Some(what), "{line}");
        }
    }

    #[test]
    fn a_very_long_line_is_read_in_passing() {
        let started = std::time::Instant::now();
        for text in ["sk-", "npm_", "password:", "password: \"", "://a:b", "eyJ."] {
            assert_eq!(written(&text.repeat(240_000 / text.len())), None, "{text}");
        }
        assert!(started.elapsed() < std::time::Duration::from_secs(3), "{:?}", started.elapsed());
        let late = format!("{} {}", "sk-".repeat(1_000), joined(&["AK", "IAQ2W3E4R5T6Y7U8I9"]));
        assert_eq!(written(&late), Some("an AWS access key"));
    }

    #[test]
    fn ordinary_code_and_placeholders_are_left_alone() {
        for line in [
            "let token = lexer.next_token();",
            "pub password: String,",
            "fn secret(&self) -> Option<SecretString> {",
            "password = \"${DB_PASSWORD}\"",
            "password: {{ vault_password }}",
            "token = \"<your token here>\"",
            "api_key = \"your-api-key-123\"",
            "secret = os.environ[\"SECRET_1\"]",
            "token: cancel_token,",
            "let secret = Secret::new(bytes32);",
            "https://example.com:8080/path@2x.png",
            "https://${USER}:${PASS}@example.com/",
            "the sk-learn package and task-1234567890-abcdefghij",
            "password = \"password\"",
            "if token == expected_token2 {",
            "",
        ] {
            assert_eq!(written(line), None, "{line}");
        }
    }
}
