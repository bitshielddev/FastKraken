use super::{
    carried::{self, Carried},
    plan::{self, Draft, Mended, Plan},
    request::Request,
    units::Id,
};
use crate::reader::{Help, Told, hidden, material::people};
use serde::Deserialize;
use serde_json::error::Category;
use std::collections::{HashMap, HashSet};

const SUMMARY: usize = 300;
const BODY: usize = 20_000;
const WHY: usize = 1_000;
const NAMED: usize = 40;
const SPENT: &str = "It counts toward your usage all the same. Nothing more is sent until you choose Plan the split. Another model may do better.";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Reply {
    commits: Vec<Commit>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Commit {
    summary: String,
    body: String,
    why: String,
    units: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Answer {
    Split(Plan, Mended),
    Whole(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Fault {
    Empty,
    Prose,
    Cut,
    Form,
    Nothing,
    Unknown(String),
    Unplaced,
    Repeated,
    Stale,
}

impl Fault {
    pub(crate) fn text(&self) -> String {
        let why = match self {
            Self::Empty => "the answer was empty",
            Self::Prose => "the answer is not in the form that was asked for",
            Self::Cut => "the answer stops before its end",
            Self::Form => "a field of the answer is missing, unknown or of the wrong kind",
            Self::Nothing => "the answer holds no commits",
            Self::Unknown(name) => return format!("The plan cannot be used, because it names a change that was not sent: “{name}”."),
            Self::Unplaced => "it places none of the changes",
            Self::Repeated => "it places every change more than once",
            Self::Stale => "it no longer fits the commit",
        };
        format!("The plan cannot be used, because {why}.")
    }

    pub(crate) fn told(&self, answer: &str) -> Told {
        Told { answer: (!answer.trim().is_empty()).then(|| answer.into()), ..Told::helped(format!("{} {SPENT}", self.text()), Help::Model) }
    }
}

fn unfenced(text: &str) -> &str {
    let text = text.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}');
    let inner = || {
        let (info, rest) = text.strip_prefix("```")?.split_once('\n')?;
        let known = matches!(info.trim().to_ascii_lowercase().as_str(), "" | "json");
        Some(rest.strip_suffix("```").unwrap_or(rest)).filter(|_| known)
    };
    inner().unwrap_or(text)
}

fn plain(text: &str) -> String {
    let text = text.replace("\r\n", "\n");
    let mut unseen = hidden(&text).into_iter().peekable();
    let mut kept = String::with_capacity(text.len());
    for (at, c) in text.char_indices() {
        if unseen.next_if(|gone| gone.start == at).is_some() {
            continue;
        }
        match c {
            '\n' | '\t' => kept.push(c),
            '\r' | '\u{85}' | '\u{2028}' | '\u{2029}' => kept.push('\n'),
            c if c.is_control() || matches!(c, '\u{fdd0}'..='\u{fdef}') || c as u32 & 0xfffe == 0xfffe => {}
            c => kept.push(c),
        }
    }
    kept
}

fn capped(text: &str, most: usize) -> String {
    match text.char_indices().nth(most) {
        Some((at, _)) => format!("{}…", text[..at].trim_end()),
        None => text.to_owned(),
    }
}

fn line(text: &str, most: usize) -> String {
    capped(&plain(text).split_whitespace().collect::<Vec<_>>().join(" "), most)
}

fn message(carried: &Carried, summary: &str, body: &str) -> (String, String) {
    let summary = line(summary, SUMMARY);
    let body = carried.taken_from(&plain(body));
    let mut lines: Vec<&str> = [summary.as_str(), ""].into_iter().chain(body.lines().map(str::trim_end)).collect();
    loop {
        let gone: HashSet<usize> = people(&lines).into_iter().flatten().collect();
        let left = |at: usize| !gone.contains(&at) && !carried::settles(lines[at]);
        let first = if left(0) { lines[0] } else { "" };
        let rest = (2..lines.len()).filter(|at| left(*at)).map(|at| lines[at]);
        let kept: Vec<&str> = [first, ""].into_iter().chain(rest).collect();
        if kept == lines {
            return (first.to_owned(), capped(lines[2..].join("\n").trim(), BODY));
        }
        lines = kept;
    }
}

pub(crate) fn read(request: &Request, text: &str) -> Result<Answer, Fault> {
    let text = unfenced(text);
    if text.is_empty() {
        return Err(Fault::Empty);
    }
    let reply: Reply = serde_json::from_str(text).map_err(|error| match error.classify() {
        Category::Eof => Fault::Cut,
        Category::Data => Fault::Form,
        Category::Syntax | Category::Io => Fault::Prose,
    })?;
    if reply.commits.is_empty() {
        return Err(Fault::Nothing);
    }
    let known: HashMap<String, Id> = request.names.iter().enumerate().map(|(at, id)| (format!("u{}", at + 1), *id)).collect();
    let single = reply.commits.iter().filter(|commit| !commit.units.is_empty()).count() == 1;
    let mut drafts = Vec::with_capacity(reply.commits.len());
    for commit in reply.commits {
        let find = |name: &String| known.get(name).map(Id::to_string).ok_or_else(|| Fault::Unknown(crate::openai::excerpt(name, NAMED)));
        let units = commit.units.iter().map(find).collect::<Result<Vec<_>, _>>()?;
        let (summary, body) = message(&request.source.carried, &commit.summary, &commit.body);
        drafts.push(Draft { summary, body, reason: line(&commit.why, WHY), units });
    }
    if drafts.iter().all(|draft| draft.units.is_empty()) {
        return Err(Fault::Unplaced);
    }
    if single {
        let reason = drafts.into_iter().find(|draft| !draft.units.is_empty()).map(|draft| draft.reason);
        return Ok(Answer::Whole(reason.unwrap_or_default()));
    }
    let source = &request.source;
    let (plan, mut mended) = plan::check(&source.cut, &source.carried, drafts).map_err(|_| Fault::Stale)?;
    if plan.parts.is_empty() {
        return Err(Fault::Repeated);
    }
    let (unseen, missing) = std::mem::take(&mut mended.missing).into_iter().partition(|id| request.hidden.contains(id));
    (mended.hidden, mended.missing) = (unseen, missing);
    Ok(Answer::Split(plan, mended))
}
