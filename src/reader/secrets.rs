use std::path::Path;

const NAMES: &[&str] = &[
    ".netrc", "_netrc", ".npmrc", ".pypirc", ".htpasswd", ".git-credentials", ".pgpass", ".dockercfg", "id_rsa", "id_dsa", "id_ecdsa",
    "id_ed25519", "credentials", "credentials.json", "master.key", "kubeconfig",
];
const ENDINGS: &[&str] = &["pem", "key", "p12", "pfx", "jks", "keystore", "kdbx", "ppk", "tfstate", "tfvars", "env", "envrc"];
const LONGEST: usize = 512;
const ENCODED: usize = 40;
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

fn key_begins(line: &str) -> bool {
    line.contains("-----BEGIN ") && line.contains("PRIVATE KEY")
}

fn key_ends(line: &str) -> bool {
    line.contains("-----END ") && line.contains("PRIVATE KEY")
}

pub(crate) fn covered(lines: &[&str]) -> Vec<bool> {
    let mut hidden: Vec<bool> = lines.iter().map(|line| written(line).is_some()).collect();
    for (at, _) in lines.iter().enumerate().filter(|(_, line)| key_begins(line) && !key_ends(line)) {
        let near = &lines[at + 1..];
        let body = |end: &usize| near[..*end].iter().filter(|line| encoded(line)).count() * 2 + 4 >= *end;
        let ends = near.iter().position(|line| key_ends(line) || key_begins(line)).filter(|end| key_ends(near[*end])).filter(body);
        let length = ends.unwrap_or_else(|| near.iter().take_while(|line| keyed(line)).count());
        hidden[at + 1..at + 1 + length].fill(true);
    }
    hidden
}

fn keyed(line: &str) -> bool {
    let marks = |c: char| c.is_whitespace() || matches!(c, '"' | '\'' | ',' | '+' | '\\' | '`' | '#' | '*' | '.' | ';' | '(' | ')');
    let line = line.trim_matches(marks).trim_end_matches("\\n").trim_end_matches("\\r");
    line.bytes().all(packed) || encoded(line) || ["Proc-Type:", "DEK-Info:", "Comment:", "Version:"].iter().any(|head| line.starts_with(head))
}

fn packed(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'=')
}

pub(crate) fn encoded(line: &str) -> bool {
    line.as_bytes().split(|b| !packed(*b)).any(|run| {
        let has = |kind: fn(&u8) -> bool| run.iter().any(kind);
        run.len() >= ENCODED && has(u8::is_ascii_uppercase) && has(u8::is_ascii_lowercase) && has(u8::is_ascii_digit)
    })
}

pub(crate) fn written(line: &str) -> Option<&'static str> {
    if key_begins(line) || key_ends(line) {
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
    fn a_key_is_hidden_to_its_end_and_code_that_only_names_one_is_not() {
        let (begins, ends) = (joined(&["-----BEGIN ", "PRIVATE KEY-----"]), joined(&["-----END ", "PRIVATE KEY-----"]));
        let body = "Qm9h7K".repeat(10);
        for (before, after) in [("", ""), ("    \"", "\\n\" \\"), ("b\"", "\\n\""), ("key += '", "';"), ("sb.append(\"", "\\n\");"), ("  - ", ""), ("-- ", ""), ("/// ", ""), ("> ", ""), ("-", ""), ("# ", "\r")] {
            let key: Vec<String> = [&*begins, "Proc-Type: 4,ENCRYPTED", "", &body, &body, "dHM=", &ends].iter().map(|line| format!("{before}{line}{after}")).chain(["let after = 1;".to_owned()]).collect();
            let key: Vec<&str> = key.iter().map(String::as_str).collect();
            assert_eq!(covered(&key), [true, true, true, true, true, true, true, false], "{before}");
            assert!(encoded(key[3]) && !encoded(key[7]), "{before}");
        }
        assert_eq!(covered(&[&format!("k = \"{begins}\\n{body}\\n{ends}\""), "let after = 1;"]), [true, false]);
        assert_eq!(covered(&[&begins, &body, "dHM=", "let after = 1;"]), [true, true, true, false], "a key without its end is hidden as far as it goes");
        let long: Vec<&str> = std::iter::once(&*begins).chain(std::iter::repeat_n(&*body, 300)).chain([&*ends, "let after = 1;"]).collect();
        assert_eq!(covered(&long).iter().filter(|hidden| !**hidden).count(), 1, "several keys in one block are hidden to the last line");
        let twice = [&*begins, &body, "let between = 1;", &begins, &body, &ends];
        assert_eq!(covered(&twice), [true, true, false, true, true, true]);
        let check = [format!("if !text.contains(\"{begins}\") {{"), "    return Err(Missing);".to_owned(), "}".to_owned()];
        let between = (0..8).map(|at| format!("    let step_{at} = text.lines().nth({at});"));
        let code: Vec<String> = check.into_iter().chain(between).chain([format!("text.contains(\"{ends}\")")]).collect();
        let hidden = covered(&code.iter().map(String::as_str).collect::<Vec<_>>());
        assert_eq!(hidden.iter().filter(|hidden| **hidden).count(), 2, "only the lines that name it");
        assert!(written(&format!("  {ends}")) == Some("a private key"), "a change below a key shows its end");
        for plain in ["9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08", "use crate::reader::errand::shared_between_many_readers_at_once;", "src/components/reader/walkthrough/proposal/page/heading"] {
            assert!(!encoded(plain), "{plain}");
        }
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
