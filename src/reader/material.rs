use super::{
    At, Base, Change, Local, Message, Note, Problem, Resolved, Scope,
    article::{Anchor, Kind, print},
    limits::{Limits, tokens},
    local::Found,
    manifest::{Manifest, Origin},
    markdown, page,
    places::{Place, Side},
    secrets, unseen,
};
use crate::{
    compare::NO_COMBINED_CHANGE,
    diff_doc::{Blank, PatchState},
    repository::{ChangedFile, Diff, DiffOptions},
};
use std::{
    borrow::Cow,
    collections::BTreeMap,
    ops::Range,
    path::{Path, PathBuf},
    sync::{
        Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};

const READERS: usize = 8;
const FOUND: usize = 20;
const INNER: usize = 3;
const PEOPLE: &[&str] = &[
    "signed-off-by", "co-authored-by", "co-developed-by", "authored-by", "committed-by", "reviewed-by", "approved-by", "merged-by", "acked-by", "tested-by",
    "reported-by", "reported-and-tested-by", "helped-by", "suggested-by", "requested-by", "on-behalf-of", "cc",
];
const SENDERS: &[&str] = &["author", "commit", "committer", "from", "to", "bcc", "reply-to", "sender"];
const MODES: &[&str] = &["old mode ", "new mode ", "deleted file mode ", "new file mode "];

#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) enum Key {
    Message(String),
    File { at: Option<String>, path: PathBuf },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Spot {
    Name,
    Line(Place),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Finding {
    pub(crate) what: &'static str,
    pub(crate) spot: Spot,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Part {
    pub(crate) key: Key,
    pub(crate) nth: usize,
    pub(crate) title: String,
    pub(crate) file: Option<ChangedFile>,
    pub(crate) findings: Vec<Finding>,
    pub(crate) people: usize,
    pub(crate) ids: Vec<String>,
    pub(crate) text: String,
    pub(crate) tokens: usize,
    pub(crate) useful: bool,
    pub(crate) print: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Why {
    Binary,
    Pointer,
    Module,
    Link,
    Turned(&'static str, &'static str),
    Long,
    Vast,
    Crowded,
    Unread(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Left {
    pub(crate) key: Key,
    pub(crate) nth: usize,
    pub(crate) file: ChangedFile,
    pub(crate) why: Why,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Material {
    pub(crate) about: String,
    pub(crate) picked: bool,
    pub(crate) merges: bool,
    pub(crate) notes: Vec<String>,
    pub(crate) commits: usize,
    pub(crate) parts: Vec<Part>,
    pub(crate) left: Vec<Left>,
    pub(crate) manifest: Manifest,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Refused {
    Commits(usize),
    Files(usize),
    Sources(usize),
    Failed(Problem),
}

impl From<Problem> for Refused {
    fn from(problem: Problem) -> Self {
        Self::Failed(problem)
    }
}

impl Why {
    pub(crate) fn text(&self) -> String {
        match self {
            Self::Binary => "Binary file".to_owned(),
            Self::Pointer => "Kept in Git LFS".to_owned(),
            Self::Module => "Submodule".to_owned(),
            Self::Link => "Symbolic link".to_owned(),
            Self::Turned(was, is) => format!("Changed from {was} to {is}"),
            Self::Long => "Too long for a whole request".to_owned(),
            Self::Vast => "Over 1 MB of changes in one file".to_owned(),
            Self::Crowded => "Too long beside all the other files".to_owned(),
            Self::Unread(error) => format!("Could not be read. {error}"),
        }
    }
}

impl Key {
    pub(crate) fn at(&self) -> At {
        match self {
            Self::Message(oid) | Self::File { at: Some(oid), .. } => At::Commit(oid.clone()),
            Self::File { at: None, .. } => At::Together,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mark {
    Same,
    Old,
    New,
    Note,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Line {
    mark: Mark,
    old: u32,
    new: u32,
    text: String,
}

#[derive(Debug, Default)]
struct Patch {
    hunks: Vec<Vec<Line>>,
    blocks: Vec<(Anchor, &'static str, Vec<Range<u32>>)>,
    notes: Vec<String>,
    keys: Vec<Place>,
    print: u64,
}

struct Room {
    most: usize,
    held: usize,
    diffs: BTreeMap<(usize, usize), Diff>,
}

enum Raw {
    Message { oid: String, message: Message },
    File { at: Option<String>, change: Change, file: ChangedFile, read: Result<Patch, Why> },
}

pub(crate) fn plural(count: usize, one: &str) -> String {
    if count == 1 { format!("1 {one}") } else { format!("{count} {one}s") }
}

pub(crate) fn listed(parts: &[String]) -> String {
    match parts {
        [] => String::new(),
        [one] => one.clone(),
        [first @ .., last] => format!("{} and {last}", first.join(", ")),
    }
}

pub(crate) fn safe(text: &str) -> String {
    let mut drawn = String::with_capacity(text.len());
    let mut hidden = unseen::hidden(text).into_iter().peekable();
    for (at, c) in text.char_indices() {
        match c {
            '\t' => drawn.push('\t'),
            '\u{7f}' => drawn.push('\u{2421}'),
            '\u{2028}' | '\u{2029}' | '\u{85}' => drawn.push('\u{2424}'),
            c if (c as u32) < 0x20 => drawn.push(char::from_u32(0x2400 + c as u32).unwrap_or('\u{fffd}')),
            c if c.is_control() => drawn.push('\u{fffd}'),
            c if hidden.next_if(|held| held.start == at).is_some() => drawn.push_str(&format!("<U+{:04X}>", c as u32)),
            c => drawn.push(c),
        }
    }
    drawn
}

pub(crate) fn bare(text: &str) -> Cow<'_, str> {
    if !text.contains("<U+") {
        return Cow::Borrowed(text);
    }
    let mut kept = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find("<U+") {
        kept.push_str(&rest[..at]);
        let digits = rest[at + 3..].bytes().take_while(u8::is_ascii_hexdigit).count();
        let end = at + 3 + digits;
        let marks = digits >= 4 && rest[end..].starts_with('>');
        if !marks {
            kept.push_str(&rest[at..end]);
        }
        rest = &rest[end + usize::from(marks)..];
    }
    kept.push_str(rest);
    Cow::Owned(kept)
}

pub(crate) fn named(path: &Path) -> String {
    safe(&path.to_string_lossy())
}

fn about(scope: &Scope, resolved: &Resolved) -> String {
    match scope {
        Scope::Branch { branch, base } => {
            let onto = match (base, &resolved.onto) {
                (Base::Commit(_), _) | (_, None) => "a chosen commit".to_owned(),
                (_, Some(onto)) => onto.clone(),
            };
            safe(&format!("branch {} compared with {onto}", branch.to_string_lossy()))
        }
        Scope::Pushed { place, .. } => safe(&format!("the commits pushed to {place}")),
        Scope::Commit(_) => "one commit".to_owned(),
        Scope::Commits(picks) => format!("{} picked one by one", plural(picks.len(), "commit")),
    }
}

fn range(text: &str) -> Option<(u32, u32)> {
    let mut numbers = text.split(',');
    let first = numbers.next()?.parse().ok()?;
    Some((first, numbers.next().map_or(Some(1), |count| count.parse().ok())?))
}

fn hunks(text: &str) -> Vec<Vec<Line>> {
    let mut found: Vec<Vec<Line>> = Vec::new();
    let (mut old, mut new, mut olds, mut news) = (0, 0, 0, 0);
    for line in text.split('\n') {
        let held = olds > 0 || news > 0;
        if let Some(ranges) = line.strip_prefix("@@ -").filter(|_| !held) {
            let mut ranges = ranges.split(' ');
            let before = ranges.next().and_then(range);
            let after = ranges.next().and_then(|after| after.strip_prefix('+')).and_then(range);
            if let (Some(before), Some(after)) = (before, after) {
                ((old, olds), (new, news)) = (before, after);
                found.push(Vec::new());
            }
            continue;
        }
        let Some(hunk) = found.last_mut() else { continue };
        let mark = match line.as_bytes().first() {
            Some(b'\\') => Mark::Note,
            Some(b'-') if held => Mark::Old,
            Some(b'+') if held => Mark::New,
            Some(b' ') | None if held => Mark::Same,
            _ => continue,
        };
        hunk.push(Line { mark, old, new, text: line.get(1..).unwrap_or_default().to_owned() });
        if matches!(mark, Mark::Same | Mark::Old) {
            (old, olds) = (old + 1, olds.saturating_sub(1));
        }
        if matches!(mark, Mark::Same | Mark::New) {
            (new, news) = (new + 1, news.saturating_sub(1));
        }
    }
    tidy(&mut found);
    found
}

fn tidy(hunks: &mut [Vec<Line>]) {
    let code = || hunks.iter().flatten().filter(|line| line.mark != Mark::Note);
    let returned = code().count() > 0 && code().all(|line| line.text.ends_with('\r'));
    for line in hunks.iter_mut().flatten() {
        let text = if returned { line.text.strip_suffix('\r').unwrap_or(&line.text) } else { &line.text };
        line.text = safe(text);
    }
}

fn supplied(hunks: &[Vec<Line>], side: Side) -> Vec<Range<u32>> {
    let mut ranges: Vec<Range<u32>> = Vec::new();
    for line in hunks.iter().flatten() {
        let number = match (side, line.mark) {
            (Side::Old, Mark::Same | Mark::Old) => line.old,
            (Side::New, Mark::Same | Mark::New) => line.new,
            _ => continue,
        };
        match ranges.last_mut() {
            Some(last) if last.end == number => last.end += 1,
            _ => ranges.push(number..number + 1),
        }
    }
    ranges
}

fn within(lines: &Range<u32>, held: &[Range<u32>]) -> Vec<Range<u32>> {
    let shared = held.iter().map(|held| held.start.max(lines.start)..held.end.min(lines.end));
    shared.filter(|lines| lines.start < lines.end).collect()
}

fn called(kind: &Kind) -> Option<&'static str> {
    Some(match kind {
        Kind::Heading { .. } => "heading",
        Kind::Paragraph(_) => "paragraph",
        Kind::List { .. } => "list",
        Kind::Quote { .. } => "quote",
        Kind::Code { .. } | Kind::Source(_) => "code",
        Kind::Table { .. } => "table",
        Kind::Picture(_) => "picture",
        _ => return None,
    })
}

fn passages(local: &Local, change: &Change, file: &ChangedFile, hunks: &[Vec<Line>]) -> Vec<(Anchor, &'static str, Vec<Range<u32>>)> {
    if !markdown::written_in(&file.path) || file.status == "Deleted" {
        return Vec::new();
    }
    let Ok(Found::File { contents, .. }) = local.file(&change.to, &file.path) else { return Vec::new() };
    let added: Vec<u32> = hunks.iter().flatten().filter(|line| line.mark == Mark::New).map(|line| line.new).collect();
    let held = supplied(hunks, Side::New);
    let article = markdown::read(&String::from_utf8_lossy(&contents.bytes));
    let touched = article.blocks.iter().filter(|block| added.iter().any(|line| block.lines.contains(line)));
    touched.filter_map(|block| Some((block.anchor, called(&block.kind)?, within(&block.lines, &held)))).collect()
}

impl Room {
    fn keep(&mut self, at: usize, diff: Diff) {
        self.held += diff.text.len();
        self.diffs.insert((diff.text.len(), at), diff);
        while self.held > self.most {
            let Some(((size, _), _)) = self.diffs.pop_last() else { return };
            self.held -= size;
        }
    }
}

fn mode<'a>(text: &'a str, head: &str) -> Option<&'a str> {
    text.lines().find_map(|line| line.strip_prefix(head))
}

pub(crate) fn kind_of(mode: Option<&str>) -> &'static str {
    match mode {
        Some("120000") => "a symbolic link",
        Some("160000") => "a submodule",
        Some(_) => "a file",
        None => "something else",
    }
}

fn differences(local: &Local, change: &Change, file: &ChangedFile, limits: &Limits) -> Result<Diff, Why> {
    let diff = local.patch(change, Some(file), DiffOptions::default()).map_err(|problem| Why::Unread(problem.text()))?;
    let text = &diff.text;
    if file.status == "Type changed" {
        return Err(Why::Turned(kind_of(mode(text, "deleted file mode ")), kind_of(mode(text, "new file mode "))));
    }
    let kept = || text.lines().filter_map(|line| Some(line.strip_prefix("index ")?.split_once(' ')?.1));
    let is = |wanted: &str| MODES.iter().any(|head| mode(text, head) == Some(wanted)) || kept().any(|mode| mode == wanted);
    if is("160000") {
        return Err(Why::Module);
    }
    if is("120000") {
        return Err(Why::Link);
    }
    match diff.truncated {
        true if limits.request == usize::MAX => Err(Why::Vast),
        truncated if truncated || text.len() > limits.request => Err(Why::Long),
        _ => Ok(diff),
    }
}

fn patch(local: &Local, change: &Change, file: &ChangedFile, diff: &Diff) -> Result<Patch, Why> {
    let text = &diff.text;
    let mut notes = match page::built(local, change, diff).state {
        PatchState::Binary { .. } => return Err(Why::Binary),
        PatchState::Lfs { .. } => return Err(Why::Pointer),
        PatchState::Truncated => return Err(Why::Long),
        PatchState::Unreadable(error) => return Err(Why::Unread(error)),
        PatchState::ModeOnly { old, new } => vec![format!("only the file mode changed, from {old:o} to {new:o}")],
        PatchState::Empty(Blank::Renamed) => vec!["its contents did not change".to_owned()],
        PatchState::Empty(Blank::EmptyFile | Blank::EmptyDeleted) => vec!["the file is empty".to_owned()],
        PatchState::Empty(Blank::Nothing) | PatchState::Loading => vec!["no lines changed".to_owned()],
        PatchState::Text => match (mode(text, "old mode "), mode(text, "new mode ")) {
            (Some(was), Some(is)) => vec![format!("the file mode changed from {was} to {is}")],
            _ => Vec::new(),
        },
    };
    let hunks = hunks(text);
    if diff.replaced() && hunks.iter().flatten().any(|line| line.text.contains('\u{fffd}')) {
        notes.push("\u{fffd} stands for bytes that are not UTF-8 text".to_owned());
    }
    let blocks = passages(local, change, file, &hunks);
    let body = text.find("\n@@ ").map_or("", |at| &text[at..]);
    Ok(Patch { blocks, notes, keys: keys(local, change, file, &hunks), print: print(body), hunks })
}

fn place(line: &Line) -> Option<Place> {
    match line.mark {
        Mark::Old => Some(Place { side: Side::Old, line: line.old, beside: line.new }),
        Mark::Same | Mark::New => Some(Place::at(line.new, false)),
        Mark::Note => None,
    }
}

fn keys(local: &Local, change: &Change, file: &ChangedFile, hunks: &[Vec<Line>]) -> Vec<Place> {
    let sides = [(Side::Old, Mark::New, &change.from, file.from.as_ref().unwrap_or(&file.path)), (Side::New, Mark::Old, &change.to, &file.path)];
    let mut found = Vec::new();
    for (side, other, commit, path) in sides {
        let shown = || hunks.iter().map(|hunk| hunk.iter().filter(|line| line.mark != Mark::Note && line.mark != other).collect::<Vec<_>>());
        if !shown().any(|lines| lines.windows(INNER).any(|lines| lines.iter().all(|line| secrets::encoded(&line.text)))) {
            continue;
        }
        let Ok(Found::File { contents, .. }) = local.file(commit, path) else { continue };
        let text = String::from_utf8_lossy(&contents.bytes);
        let covered = secrets::covered(&text.lines().collect::<Vec<_>>());
        let number = |line: &Line| if side == Side::Old { line.old } else { line.new } as usize;
        for place in shown().flatten().filter(|line| covered.get(number(line).wrapping_sub(1)) == Some(&true)).filter_map(place).take(FOUND) {
            if !found.contains(&place) {
                found.push(place);
            }
        }
    }
    found
}

pub(crate) fn spans(lines: &[Range<u32>]) -> String {
    let one = |lines: &Range<u32>| if lines.end - lines.start == 1 { lines.start.to_string() } else { format!("{}-{}", lines.start, lines.end - 1) };
    let whole = lines.iter().map(one).collect::<Vec<_>>().join(", ");
    if matches!(lines, [only] if only.end - only.start == 1) { format!("line {whole}") } else { format!("lines {whole}") }
}

fn address(text: &str) -> bool {
    text.match_indices('@').any(|(at, _)| {
        let before = text[..at].chars().next_back().is_some_and(|c| c.is_alphanumeric() || matches!(c, '.' | '_' | '+' | '-'));
        before && text[at + 1..].chars().next().is_some_and(char::is_alphanumeric)
    })
}

fn headed(line: &str) -> Option<(String, &str)> {
    let (label, rest) = line.split_once(':')?;
    let label = label.trim();
    let whole = !label.is_empty() && label.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-');
    whole.then(|| (label.to_ascii_lowercase(), rest))
}

fn labelled(line: &str) -> Option<(String, &str)> {
    headed(line).filter(|(_, rest)| !rest.trim().is_empty())
}

fn margin(line: &str) -> usize {
    line.len() - line.trim_start().len()
}

fn folded(lines: &[&str], at: usize) -> usize {
    lines[at + 1..].iter().take_while(|line| !line.trim().is_empty() && margin(line) > margin(lines[at])).count()
}

fn person_below(lines: &[&str], at: usize) -> bool {
    folded(lines, at) > 0 && headed(lines[at]).is_some_and(|(label, rest)| rest.trim().is_empty() && PEOPLE.contains(&label.as_str()))
}

fn names_people(lines: &[&str], at: usize, closing: bool) -> bool {
    let Some((label, rest)) = headed(lines[at]).filter(|(_, rest)| !rest.trim().is_empty() || folded(lines, at) > 0) else { return false };
    let known = PEOPLE.contains(&label.as_str());
    let more = &lines[at + 1..at + 1 + folded(lines, at)];
    let addressed = || address(rest) || more.iter().any(|line| address(line));
    (closing && known) || ((known || label.ends_with("-by") || SENDERS.contains(&label.as_str())) && addressed())
}

pub(crate) fn closing(lines: &[&str]) -> usize {
    let blank = |line: &&str| line.trim().is_empty();
    let label = |start: usize, at: usize, line: &str| {
        labelled(line).is_some() || (at > 0 && margin(line) > 0) || person_below(lines, start + at) || line.starts_with("(cherry picked from commit ")
    };
    let mut from = lines.len();
    loop {
        let end = lines[..from].iter().rposition(|line| !blank(line)).map_or(0, |at| at + 1);
        let start = lines[..end].iter().rposition(blank).map_or(0, |at| at + 1);
        let labels = lines[start..end].iter().enumerate().all(|(at, line)| label(start, at, line));
        if start == 0 || (from < lines.len() && !labels) {
            return from;
        }
        from = start;
        if !labels {
            return from;
        }
    }
}

pub(crate) fn people(lines: &[&str]) -> Vec<Range<usize>> {
    let closing = closing(lines);
    let (mut found, mut at) = (Vec::new(), 0);
    while at < lines.len() {
        let gone = if names_people(lines, at, at >= closing) { 1 + folded(lines, at) } else { 0 };
        if gone > 0 {
            found.push(at..at + gone);
        }
        at += gone.max(1);
    }
    found
}

fn said(message: &Message) -> (Vec<(u32, String)>, usize) {
    without_people(&message.raw)
}

pub(crate) fn without_people(raw: &str) -> (Vec<(u32, String)>, usize) {
    let lines: Vec<&str> = raw.trim_start_matches(['\n', '\r']).lines().collect();
    let named = people(&lines);
    let people = named.iter().map(Range::len).sum();
    let numbered = lines.iter().enumerate().filter(|(at, _)| !named.iter().any(|gone| gone.contains(at)));
    let mut kept: Vec<(u32, String)> = numbered.map(|(at, line)| (at as u32 + 1, safe(line))).collect();
    while kept.last().is_some_and(|(_, line)| line.trim().is_empty()) {
        kept.pop();
    }
    (kept, people)
}

fn joined(numbers: impl Iterator<Item = u32>) -> Vec<Range<u32>> {
    let mut ranges: Vec<Range<u32>> = Vec::new();
    for number in numbers {
        match ranges.last_mut() {
            Some(last) if last.end == number => last.end += 1,
            _ => ranges.push(number..number + 1),
        }
    }
    ranges
}

pub(crate) fn looked<'a>(lines: impl Iterator<Item = (Place, &'a str)>) -> Vec<Finding> {
    let found = lines.filter_map(|(place, text)| Some(Finding { what: secrets::written(&bare(text))?, spot: Spot::Line(place) }));
    found.take(FOUND).collect()
}

fn change_of(file: &ChangedFile) -> String {
    match &file.from {
        Some(from) => format!("{} from {}", file.status.to_lowercase(), named(from)),
        None => file.status.to_lowercase(),
    }
}

struct Writer {
    ids: std::vec::IntoIter<String>,
    commits: usize,
}

impl Writer {
    fn source(&mut self, text: &mut String, ids: &mut Vec<String>, what: &str, lines: &[Range<u32>]) {
        let id = self.ids.next().unwrap_or_default();
        text.push_str(&format!("[{id}] {what}: {}\n", spans(lines)));
        ids.push(id);
    }

    fn message(&mut self, nth: usize, oid: String, message: &Message) -> Part {
        let (lines, people) = said(message);
        let (mut text, mut ids) = (String::new(), Vec::new());
        let whose = format!("message of commit {nth} of {}", self.commits);
        if lines.is_empty() {
            text.push_str(&format!("{whose}: empty\n"));
        } else {
            self.source(&mut text, &mut ids, &whose, &joined(lines.iter().map(|(number, _)| *number)));
        }
        lines.iter().for_each(|(number, line)| text.push_str(&format!("{number}|{line}\n")));
        let findings = looked(lines.iter().map(|(number, line)| (Place::at(*number, false), line.as_str())));
        let title = safe(super::state::subject(&message.subject));
        let (key, tokens, useful) = (Key::Message(oid), tokens(&text), !lines.is_empty());
        Part { key, nth, title, file: None, findings, people, ids, text, tokens, useful, print: print(&message.raw) }
    }

    fn file(&mut self, nth: usize, at: Option<String>, file: ChangedFile, patch: &Patch) -> Part {
        let mut text = format!("file {}, {}", named(&file.path), change_of(&file));
        patch.notes.iter().for_each(|note| text.push_str(&format!(", {note}")));
        text.push('\n');
        let mut ids = Vec::new();
        for (side, what) in sides(&patch.hunks) {
            self.source(&mut text, &mut ids, what, &supplied(&patch.hunks, side));
        }
        for (_, what, lines) in &patch.blocks {
            self.source(&mut text, &mut ids, &format!("{what}, after"), lines);
        }
        for (index, hunk) in patch.hunks.iter().enumerate() {
            if index > 0 {
                text.push_str("...\n");
            }
            for Line { mark, old, new, text: line } in hunk {
                text.push_str(&match mark {
                    Mark::Same => format!(" {old} {new}|{line}\n"),
                    Mark::Old => format!("-{old}|{line}\n"),
                    Mark::New => format!("+{new}|{line}\n"),
                    Mark::Note => format!("\\{line}\n"),
                });
            }
        }
        let mut findings = Vec::new();
        if [Some(&file.path), file.from.as_ref()].into_iter().flatten().any(|path| secrets::named(path)) {
            findings.push(Finding { what: "a file that holds credentials", spot: Spot::Name });
        }
        findings.extend(looked(patch.hunks.iter().flatten().filter_map(|line| Some((place(line)?, line.text.as_str())))));
        let inside: Vec<Finding> = patch.keys.iter().map(|place| Finding { what: "a private key", spot: Spot::Line(*place) }).filter(|inside| findings.iter().all(|held| held.spot != inside.spot)).collect();
        findings.extend(inside.into_iter().take(FOUND.saturating_sub(findings.len())));
        let (title, key) = (named(&file.path), Key::File { at, path: file.path.clone() });
        let (tokens, useful) = (tokens(&text), !patch.hunks.is_empty());
        Part { key, nth, title, file: Some(file), findings, people: 0, ids, text, tokens, useful, print: patch.print }
    }
}

fn sides(hunks: &[Vec<Line>]) -> Vec<(Side, &'static str)> {
    let (before, after) = (supplied(hunks, Side::Old), supplied(hunks, Side::New));
    let gone = hunks.iter().flatten().any(|line| line.mark == Mark::Old);
    let after = (!after.is_empty()).then_some((Side::New, "after"));
    after.into_iter().chain((gone && !before.is_empty()).then_some((Side::Old, "before"))).collect()
}

fn origins(raw: &[(usize, Raw)]) -> Vec<(Origin, Vec<Range<u32>>)> {
    let mut found = Vec::new();
    for (_, raw) in raw {
        match raw {
            Raw::Message { oid, message } => {
                let lines = joined(said(message).0.iter().map(|(number, _)| *number));
                if !lines.is_empty() {
                    found.push((Origin::Message { oid: oid.clone() }, lines));
                }
            }
            Raw::File { change, file, read: Ok(patch), .. } => {
                let origin = |side, block| Origin::File { change: change.clone(), file: file.clone(), side, block };
                found.extend(sides(&patch.hunks).into_iter().map(|(side, _)| (origin(side, None), supplied(&patch.hunks, side))));
                found.extend(patch.blocks.iter().map(|(anchor, _, lines)| (origin(Side::New, Some(*anchor)), lines.clone())));
            }
            Raw::File { .. } => {}
        }
    }
    found
}

fn stopped() -> Problem {
    Problem::Git("Reading stopped.".to_owned())
}

fn each<T: Sync, R: Send>(local: &Local, items: &[T], read: impl Fn(&T) -> R + Sync) -> Result<Vec<R>, Problem> {
    let (next, found) = (AtomicUsize::new(0), Mutex::new(Vec::with_capacity(items.len())));
    std::thread::scope(|scope| {
        for _ in 0..items.len().min(READERS) {
            scope.spawn(|| {
                while !local.stop().load(Ordering::Relaxed) {
                    let at = next.fetch_add(1, Ordering::Relaxed);
                    let Some(item) = items.get(at) else { return };
                    let read = read(item);
                    found.lock().unwrap_or_else(|held| held.into_inner()).push((at, read));
                }
            });
        }
    });
    let mut found = found.into_inner().unwrap_or_else(|held| held.into_inner());
    if found.len() < items.len() {
        return Err(stopped());
    }
    found.sort_by_key(|(at, _)| *at);
    Ok(found.into_iter().map(|(_, read)| read).collect())
}

fn remarks(notes: &[(usize, Note)], commits: usize) -> Vec<String> {
    let merges: Vec<String> = notes.iter().filter(|(_, note)| matches!(note, Note::FirstParent(_))).map(|(nth, _)| nth.to_string()).collect();
    let mut told = Vec::new();
    let mut tell = |text: String| {
        if !told.contains(&text) {
            told.push(text);
        }
    };
    for (nth, note) in notes {
        match note {
            Note::SeveralBases => tell("These histories have merged into each other, so they split in more than one place. The first one Git names is used.".to_owned()),
            Note::Replaced(count) => tell(format!("This push replaced {} that the branch had before. What they held is not told here.", plural(*count, "commit"))),
            Note::HistoryCut(_) => {
                tell("This clone holds only part of the history. Some commits may be missing here, and some may already be in what this is compared with.".to_owned());
            }
            Note::RenamesUnseen => tell(note.text()),
            Note::NotOneLine => tell(NO_COMBINED_CHANGE.to_owned()),
            Note::EarlierMissing(_) if commits > 1 => {
                tell(format!("This clone holds no history before commit {nth} of {commits}, so every file in that commit is listed as added."));
            }
            Note::EarlierMissing(_) => tell("This clone holds no history before this commit, so every file in it is listed as added.".to_owned()),
            Note::FirstParent(_) if commits > 1 => tell(match merges.as_slice() {
                [one] => format!("Commit {one} of {commits} is a merge. Its changes are everything it brought in, compared with its first parent."),
                many => format!("Commits {} of {commits} are merges. The changes of each are everything it brought in, compared with its first parent.", listed(many)),
            }),
            Note::FirstParent(_) => tell("This commit is a merge. Its changes are everything it brought in, compared with its first parent.".to_owned()),
        }
    }
    told
}

type Wanted = (usize, Option<String>, Change, ChangedFile);

fn wanted(local: &Local, scope: &Scope, resolved: &Resolved) -> Result<(Vec<Wanted>, Vec<(usize, Note)>), Problem> {
    if !matches!(scope, Scope::Commit(_) | Scope::Commits(_)) {
        let net = match (&resolved.net, &resolved.lost) {
            (Some(net), _) => net,
            (None, Some(problem)) => return Err(problem.clone()),
            (None, None) => return Ok(Default::default()),
        };
        let files = net.files.iter().map(|file| (0, None, net.change.clone(), file.clone()));
        return Ok((files.collect(), resolved.notes.iter().map(|note| (0, note.clone())).collect()));
    }
    let commits = local.commits(&resolved.commits)?;
    let groups = each(local, &commits, |commit| local.group(commit))?;
    let mut found = Vec::new();
    let mut notes: Vec<(usize, Note)> = resolved.notes.iter().filter(|note| **note == Note::NotOneLine).map(|note| (0, note.clone())).collect();
    for (at, group) in groups.into_iter().enumerate() {
        let group = group?;
        notes.extend(group.notes.into_iter().map(|note| (at + 1, note)));
        found.extend(group.files.into_iter().map(|file| (at + 1, Some(group.commit.oid.clone()), group.change.clone(), file)));
    }
    Ok((found, notes))
}

impl Material {
    pub(crate) fn read(local: &Local, scope: &Scope, resolved: &Resolved, limits: &Limits) -> Result<Self, Refused> {
        let commits = resolved.commits.len();
        if commits > limits.commits {
            return Err(Refused::Commits(commits));
        }
        let (wanted, notes) = wanted(local, scope, resolved)?;
        if wanted.len() > limits.files {
            return Err(Refused::Files(wanted.len()));
        }
        let messages = each(local, &resolved.commits, |oid| local.message(oid))?;
        let mut raw = Vec::new();
        for (at, (oid, message)) in resolved.commits.iter().zip(messages).enumerate() {
            raw.push((at + 1, Raw::Message { oid: oid.clone(), message: message? }));
        }
        let room = Mutex::new(Room { most: limits.listed, held: 0, diffs: BTreeMap::new() });
        let places: Vec<usize> = (0..wanted.len()).collect();
        let refused = each(local, &places, |&place| {
            let (_, _, change, file) = &wanted[place];
            let diff = match differences(local, change, file, limits) {
                Ok(diff) => diff,
                Err(why) => return Some(why),
            };
            room.lock().unwrap_or_else(|held| held.into_inner()).keep(place, diff);
            None
        })?;
        let room = room.into_inner().unwrap_or_else(|held| held.into_inner());
        let diffs: BTreeMap<usize, Diff> = room.diffs.into_iter().map(|((_, place), diff)| (place, diff)).collect();
        let patches = each(local, &places, |&place| {
            let (_, _, change, file) = &wanted[place];
            let diff = diffs.get(&place).ok_or_else(|| refused[place].clone().unwrap_or(Why::Crowded))?;
            patch(local, change, file, diff)
        })?;
        drop(diffs);
        for ((nth, at, change, file), read) in wanted.into_iter().zip(patches) {
            raw.push((nth, Raw::File { at, change, file, read }));
        }
        let mut room = limits.sources.saturating_sub(raw.len() * 2);
        for (_, raw) in &mut raw {
            if let Raw::File { read: Ok(patch), .. } = raw {
                patch.blocks.truncate(room);
                room -= patch.blocks.len();
            }
        }
        let manifest = Manifest::number(origins(&raw), limits.sources).map_err(Refused::Sources)?;
        let ids = manifest.sources().iter().map(|source| source.id.clone()).collect::<Vec<_>>();
        let mut writer = Writer { ids: ids.into_iter(), commits };
        let (mut parts, mut left) = (Vec::new(), Vec::new());
        for (nth, raw) in raw {
            if local.stop().load(Ordering::Relaxed) {
                return Err(stopped().into());
            }
            match raw {
                Raw::Message { oid, message } => parts.push(writer.message(nth, oid, &message)),
                Raw::File { at, file, read: Ok(patch), .. } => parts.push(writer.file(nth, at, file, &patch)),
                Raw::File { at, file, read: Err(why), .. } => left.push(Left { key: Key::File { at, path: file.path.clone() }, nth, file, why }),
            }
        }
        let picked = matches!(scope, Scope::Commits(_));
        let merges = picked && notes.iter().any(|(_, note)| matches!(note, Note::FirstParent(_)));
        Ok(Self { about: about(scope, resolved), picked, merges, notes: remarks(&notes, commits), commits, parts, left, manifest })
    }

    pub(super) fn file_count(&self) -> usize {
        self.parts.iter().filter(|part| part.file.is_some()).count() + self.left.len()
    }

    pub(crate) fn part(&self, key: &Key) -> Option<&Part> {
        self.parts.iter().find(|part| part.key == *key)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message(raw: &str) -> Message {
        Message { subject: raw.lines().next().unwrap_or_default().to_owned(), body: String::new(), raw: raw.to_owned() }
    }

    fn kept(raw: &str) -> (Vec<String>, usize) {
        let (lines, people) = said(&message(raw));
        (lines.into_iter().map(|(number, line)| format!("{number}|{line}")).collect(), people)
    }

    #[test]
    fn characters_that_cannot_be_seen_are_drawn_by_their_number() {
        assert_eq!(safe("Access is \u{202e}deined\u{202c} for guests."), "Access is <U+202E>deined<U+202C> for guests.");
        assert_eq!(safe("pass\u{200b}word\u{feff}\u{ad}"), "pass<U+200B>word<U+FEFF><U+00AD>");
        assert_eq!(safe("a\u{e0041}\u{fe0f}\u{2066}b\u{2069}"), "a<U+E0041><U+FE0F><U+2066>b<U+2069>");
        for plain in ["naïve 日本語 שלום 🙂\t-> <U+>", "e\u{301}"] {
            assert_eq!(safe(plain), plain);
        }
        assert_eq!(bare(&safe("pass\u{200b}word\u{e0041} <U+ <U+12> x")), "password <U+ <U+12> x");
    }

    #[test]
    fn an_empty_line_in_a_hunk_is_a_line_of_the_file() {
        let held = &hunks("diff --git a/a b/a\n--- a/a\n+++ b/a\n@@ -1,4 +1,5 @@\n one\n\n+new\n three\n\n\n@@ -9 +10 @@\n-x\n+y\n")[..];
        let lines: Vec<_> = held.iter().flatten().map(|line| (line.mark, line.old, line.new, line.text.as_str())).collect();
        assert_eq!(lines, [
            (Mark::Same, 1, 1, "one"),
            (Mark::Same, 2, 2, ""),
            (Mark::New, 3, 3, "new"),
            (Mark::Same, 3, 4, "three"),
            (Mark::Same, 4, 5, ""),
            (Mark::Old, 9, 10, "x"),
            (Mark::New, 10, 10, "y"),
        ]);
    }

    #[test]
    fn lines_that_name_people_go_wherever_they_stand() {
        assert_eq!(
            kept("Cap the cache\n\nCo-authored-by: Wren <wren@example.invalid>\n\nReviewed-by: Lena\n\nSigned-off-by: Wren Person\n <wren@example.invalid>\nFixes: 12"),
            (vec!["1|Cap the cache".into(), "2|".into(), "4|".into(), "6|".into(), "9|Fixes: 12".into()], 4)
        );
        assert_eq!(kept("Cap the cache\nSigned-off-by: Wren <wren@example.invalid>"), (vec!["1|Cap the cache".into()], 1));
        let squashed = "Squashed commit of the following:\n\ncommit 0123\nAuthor: Wren Person <wren@example.invalid>\nDate:   Mon Jan 1\n\n    Cap it\n    \n    Signed-off-by: Wren <wren@example.invalid>\n    Keep it";
        let (lines, people) = kept(squashed);
        assert_eq!((lines.len(), people), (8, 2));
        assert!(!lines.concat().contains("wren@") && lines.contains(&"10|    Keep it".to_owned()), "{lines:?}");
        for label in ["Authored-by", "Co-developed-by", "On-behalf-of", "Reported-and-tested-by"] {
            assert_eq!(kept(&format!("Cap it\n\n{label}: Wren\n\nRefs: 3")).1, 1, "{label}");
        }
        assert_eq!(kept("Cap it\n\nAsk wren@example.invalid first.\nReviewed-by: nobody yet, so wait.\n\nIt is small.").1, 0);
        assert_eq!(kept("Revert \"Cap it\"\n\nThis reverts commit 0123456789.").0[2], "3|This reverts commit 0123456789.");
        assert_eq!(kept("").0.len() + kept("\n\n").0.len(), 0);
    }

    #[test]
    fn what_to_bear_in_mind_names_commits_by_number() {
        let oid = "0123456789abcdef0123456789abcdef01234567".to_owned();
        let first = |nth| (nth, Note::FirstParent(oid.clone()));
        let told = remarks(&[first(2), first(4), first(5), (1, Note::EarlierMissing(oid.clone())), (3, Note::RenamesUnseen), (4, Note::RenamesUnseen)], 5);
        assert_eq!(told.len(), 3, "{told:?}");
        assert!(told[0].starts_with("Commits 2, 4 and 5 of 5 are merges.") && told[1].contains("before commit 1 of 5"), "{told:?}");
        let rest = remarks(&[(0, Note::SeveralBases), (0, Note::HistoryCut("0123456".into())), (0, Note::Replaced(2)), (0, Note::NotOneLine), first(1), (1, Note::EarlierMissing(oid.clone()))], 1);
        assert_eq!(rest.len(), 6);
        assert!(told.iter().chain(&rest).all(|text| !text.contains("0123456")));
    }
}
