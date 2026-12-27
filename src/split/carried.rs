use super::plan::Part;
use crate::{
    commit_options::{trailer_line, without_trailers},
    reader::material::{closing, people},
};
use std::collections::BTreeSet;

const SETTLING: [&str; 9] = ["close", "closes", "closed", "fix", "fixes", "fixed", "resolve", "resolves", "resolved"];

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Line {
    pub(crate) text: String,
    pub(crate) every: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Carried {
    pub(crate) lines: Vec<Line>,
}

fn issue(word: &str) -> Option<usize> {
    let at = word.find('#')?;
    let digits = word[at + 1..].bytes().take_while(u8::is_ascii_digit).count();
    let end = at + 1 + digits;
    let within = word[..at].bytes().all(|b| b.is_ascii_alphanumeric() || b"-_./".contains(&b));
    (digits > 0 && within && !word[end..].starts_with(char::is_alphanumeric)).then_some(end)
}

fn pointer(word: &str) -> Option<usize> {
    let bare = word.trim_end_matches(|c: char| !c.is_alphanumeric() && c != '/');
    let hash = bare.len() >= 7
        && bare.bytes().all(|b| b.is_ascii_hexdigit())
        && bare.bytes().any(|b| b.is_ascii_digit())
        && bare.bytes().any(|b| b.is_ascii_alphabetic());
    let address = ["https://", "http://"].iter().any(|scheme| bare.len() > scheme.len() && bare.starts_with(scheme));
    if hash || address { Some(bare.len()) } else { issue(word) }
}

fn pointed(text: &str) -> Option<usize> {
    let (mut end, mut at) = (None, 0);
    for piece in text.split_inclusive(char::is_whitespace) {
        let word = piece.trim_end();
        match pointer(word) {
            Some(length) => {
                end = Some(at + length);
                if !matches!(&word[length..], "" | ",") {
                    break;
                }
            }
            None if end.is_some() && matches!(word, "" | "and" | "&") => {}
            None => break,
        }
        at += piece.len();
    }
    end
}

fn references(line: &str) -> Vec<String> {
    let lower = line.to_ascii_lowercase();
    let mut found = Vec::new();
    for word in ["fixes", "closes"] {
        for (at, _) in lower.match_indices(word) {
            let rest = &line[at + word.len()..];
            let value = rest.trim_start_matches([':', ' ', '\t']);
            if value.len() == rest.len() || line[..at].ends_with(|c: char| c.is_alphanumeric() || c == '-' || c == '_') {
                continue;
            }
            if let Some(end) = pointed(value) {
                found.push((at, line[at..line.len() - value.len() + end].to_owned()));
            }
        }
    }
    found.sort();
    found.into_iter().map(|(_, text)| text).collect()
}

pub(super) fn settles(line: &str) -> bool {
    let line = line.trim_start_matches([' ', '\t', '-', '*', '•']);
    let (word, rest) = line.split_at(line.find(|c: char| !c.is_ascii_alphabetic() && c != '-').unwrap_or(line.len()));
    let (word, labelled) = (word.to_ascii_lowercase(), rest.trim_start().starts_with(':'));
    let value = rest.trim_start_matches([':', ' ', '\t']);
    if word == "change-id" {
        return labelled && !value.trim().is_empty();
    }
    SETTLING.contains(&word.as_str()) && pointed(value).is_some_and(|end| labelled || value[end..].trim_matches(['.', ')', ' ', '\t']).is_empty())
}

fn labelled(line: &str, whole: bool) -> bool {
    let Some((label, value)) = line.trim().split_once(':') else { return false };
    !value.trim().is_empty()
        && match label.to_ascii_lowercase().as_str() {
            "change-id" => true,
            "fixes" | "closes" => whole,
            _ => false,
        }
}

fn folded(lines: &[&str]) -> usize {
    lines.iter().take_while(|line| line.starts_with([' ', '\t']) && !line.trim().is_empty()).count()
}

impl Carried {
    pub(super) fn read(message: &str) -> Self {
        let lines: Vec<&str> = message.trim_start_matches(['\n', '\r']).lines().collect();
        let (named, closing) = (people(&lines), closing(&lines));
        let mut found = Self::default();
        let mut at = 0;
        let whole = |at: usize| {
            let after = lines.get(at + 1 + folded(&lines[at + 1..]));
            at >= closing && after.is_none_or(|line| line.trim().is_empty() || line.starts_with('(') || trailer_line(line))
        };
        while at < lines.len() {
            let person = named.iter().find(|named| named.start == at);
            let taken = match person {
                Some(named) => named.len(),
                None if at > 0 && labelled(lines[at], whole(at)) => 1 + folded(&lines[at + 1..]),
                None => 0,
            };
            let texts = match taken {
                0 => references(lines[at]),
                _ => vec![lines[at..at + taken].iter().map(|line| line.trim()).collect::<Vec<_>>().join("\n ")],
            };
            for text in texts {
                if !found.lines.iter().any(|line| line.text.eq_ignore_ascii_case(&text)) {
                    found.lines.push(Line { text, every: person.is_some() });
                }
            }
            at += taken.max(1);
        }
        found
    }

    pub(crate) fn on(&self, last: bool) -> impl Iterator<Item = &str> {
        self.lines.iter().filter(move |line| line.every || last).map(|line| line.text.as_str())
    }

    pub(super) fn taken_from(&self, body: &str) -> String {
        let carried: BTreeSet<&str> = self.lines.iter().flat_map(|line| line.text.lines()).map(str::trim).collect();
        let kept: Vec<&str> = body.lines().filter(|line| line.trim().is_empty() || !carried.contains(line.trim())).collect();
        kept.join("\n").trim().to_owned()
    }

    pub(crate) fn message(&self, part: &Part, last: bool) -> String {
        let body = part.body.replace("\r\n", "\n");
        let body = body.trim();
        let told: Vec<String> = part.summary.lines().chain(body.lines()).flat_map(references).collect();
        let (trailers, prose): (Vec<&str>, Vec<&str>) = self.on(last).partition(|text| trailer_line(text));
        let trailers = trailers.into_iter().filter(|text| !format!("\n{body}\n").contains(&format!("\n{text}\n")));
        let prose: Vec<&str> = prose.into_iter().filter(|text| !told.iter().any(|told| told.eq_ignore_ascii_case(text))).collect();
        let (body, ending) = without_trailers(body);
        let ending: Vec<&str> = Some(ending).filter(|ending| !ending.is_empty()).into_iter().chain(trailers).collect();
        let paragraphs = [body.to_owned(), prose.join("\n"), ending.join("\n")];
        let body = paragraphs.into_iter().filter(|paragraph| !paragraph.is_empty()).collect::<Vec<_>>().join("\n\n");
        crate::rewrite::joined(&part.summary, &body)
    }
}
