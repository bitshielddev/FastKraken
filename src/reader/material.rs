use super::{
    At, Base, Change, Local, Message, Problem, Resolved, Scope,
    article::{Anchor, Kind, print},
    limits::{Limits, tokens},
    local::Found,
    manifest::{self, Manifest, Origin},
    markdown, page,
    places::{Place, Side},
    secrets,
};
use crate::{
    diff_doc::{Blank, PatchState},
    repository::ChangedFile,
};
use std::{
    ops::Range,
    path::{Path, PathBuf},
    sync::{
        Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};

const READERS: usize = 8;
const FOUND: usize = 20;
const PEOPLE: &[&str] = &[
    "signed-off-by", "co-authored-by", "reviewed-by", "acked-by", "tested-by", "reported-by", "helped-by", "suggested-by", "requested-by", "cc",
];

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
    Long,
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
    pub(crate) commits: usize,
    pub(crate) parts: Vec<Part>,
    pub(crate) left: Vec<Left>,
    pub(crate) manifest: Manifest,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Refused {
    Commits(usize),
    Files(usize),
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
            Self::Long => "Too long for a whole request".to_owned(),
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
    note: Option<String>,
    print: u64,
}

enum Raw {
    Message { oid: String, message: Message },
    File { at: Option<String>, change: Change, file: ChangedFile, read: Result<Patch, Why> },
}

pub(crate) fn plural(count: usize, one: &str) -> String {
    if count == 1 { format!("1 {one}") } else { format!("{count} {one}s") }
}

pub(crate) fn safe(text: &str) -> String {
    let drawn = |c: char| match c {
        '\t' => '\t',
        '\u{7f}' => '\u{2421}',
        '\u{2028}' | '\u{2029}' | '\u{85}' => '\u{2424}',
        c if (c as u32) < 0x20 => char::from_u32(0x2400 + c as u32).unwrap_or('\u{fffd}'),
        c if c.is_control() => '\u{fffd}',
        c => c,
    };
    text.chars().map(drawn).collect()
}

fn named(path: &Path) -> String {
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
        Scope::Pushed { place, .. } => safe(&format!("pushed to {place}")),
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
            Some(b' ') if held => Mark::Same,
            _ => continue,
        };
        hunk.push(Line { mark, old, new, text: line[1..].to_owned() });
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

fn patch(local: &Local, change: &Change, file: &ChangedFile, limits: &Limits) -> Result<Patch, Why> {
    let (doc, text) = page::patched(local, change, file, false).map_err(|problem| Why::Unread(problem.text()))?;
    let head = text.split("\n@@ ").next().unwrap_or_default();
    let mode = |mode: &str| head.lines().skip(1).any(|line| line.ends_with(mode) && !line.starts_with(['+', '-']));
    if mode(" 160000") {
        return Err(Why::Module);
    }
    if mode(" 120000") || file.status == "Type changed" {
        return Err(Why::Link);
    }
    let note = match doc.state {
        PatchState::Binary { .. } => return Err(Why::Binary),
        PatchState::Lfs { .. } => return Err(Why::Pointer),
        PatchState::Truncated => return Err(Why::Long),
        PatchState::Unreadable(error) => return Err(Why::Unread(error)),
        PatchState::ModeOnly { old, new } => Some(format!("only the file mode changed, from {old:o} to {new:o}")),
        PatchState::Empty(Blank::Renamed) => Some("its contents did not change".to_owned()),
        PatchState::Empty(Blank::EmptyFile | Blank::EmptyDeleted) => Some("the file is empty".to_owned()),
        PatchState::Empty(Blank::Nothing) | PatchState::Loading => Some("no lines changed".to_owned()),
        PatchState::Text => None,
    };
    if text.len() > limits.request {
        return Err(Why::Long);
    }
    let hunks = hunks(&text);
    let blocks = passages(local, change, file, &hunks);
    let body = text.find("\n@@ ").map_or("", |at| &text[at..]);
    Ok(Patch { blocks, note, print: print(body), hunks })
}

pub(crate) fn spans(lines: &[Range<u32>]) -> String {
    let one = |lines: &Range<u32>| if lines.end - lines.start == 1 { lines.start.to_string() } else { format!("{}-{}", lines.start, lines.end - 1) };
    let whole = lines.iter().map(one).collect::<Vec<_>>().join(", ");
    if matches!(lines, [only] if only.end - only.start == 1) { format!("line {whole}") } else { format!("lines {whole}") }
}

fn names_people(line: &str) -> bool {
    let Some((label, rest)) = line.split_once(':') else { return false };
    PEOPLE.contains(&label.trim().to_ascii_lowercase().as_str()) && !rest.trim().is_empty()
}

fn said(message: &Message) -> (Vec<(u32, String)>, usize) {
    let lines: Vec<&str> = message.raw.trim_start_matches(['\n', '\r']).lines().collect();
    let ending = lines.iter().rposition(|line| line.trim().is_empty()).map_or(lines.len(), |at| at + 1);
    let mut people = 0;
    let mut kept = Vec::new();
    for (at, line) in lines.into_iter().enumerate() {
        if at >= ending && names_people(line) {
            people += 1;
        } else {
            kept.push((at as u32 + 1, safe(line)));
        }
    }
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

fn looked<'a>(lines: impl Iterator<Item = (Place, &'a str)>) -> Vec<Finding> {
    let found = lines.filter_map(|(place, text)| Some(Finding { what: secrets::written(text)?, spot: Spot::Line(place) }));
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
        let title = super::state::subject(&message.subject).to_owned();
        let (key, tokens, useful) = (Key::Message(oid), tokens(&text), !lines.is_empty());
        Part { key, nth, title, file: None, findings, people, ids, text, tokens, useful, print: print(&message.raw) }
    }

    fn file(&mut self, nth: usize, at: Option<String>, file: ChangedFile, patch: &Patch) -> Part {
        let mut text = format!("file {}, {}", named(&file.path), change_of(&file));
        patch.note.iter().for_each(|note| text.push_str(&format!(", {note}")));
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
        findings.extend(looked(patch.hunks.iter().flatten().filter_map(|line| {
            let place = match line.mark {
                Mark::Old => Place { side: Side::Old, line: line.old, beside: line.new },
                Mark::Same | Mark::New => Place::at(line.new, false),
                Mark::Note => return None,
            };
            Some((place, line.text.as_str()))
        })));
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
        return Err(Problem::Git("Reading stopped.".to_owned()));
    }
    found.sort_by_key(|(at, _)| *at);
    Ok(found.into_iter().map(|(_, read)| read).collect())
}

type Wanted = (usize, Option<String>, Change, ChangedFile);

fn wanted(local: &Local, scope: &Scope, resolved: &Resolved) -> Result<Vec<Wanted>, Problem> {
    if !matches!(scope, Scope::Commit(_) | Scope::Commits(_)) {
        let net = match (&resolved.net, &resolved.lost) {
            (Some(net), _) => net,
            (None, Some(problem)) => return Err(problem.clone()),
            (None, None) => return Ok(Vec::new()),
        };
        return Ok(net.files.iter().map(|file| (0, None, net.change.clone(), file.clone())).collect());
    }
    let commits = local.commits(&resolved.commits)?;
    let groups = each(local, &commits, |commit| local.group(commit))?;
    let mut found = Vec::new();
    for (at, group) in groups.into_iter().enumerate() {
        let group = group?;
        found.extend(group.files.into_iter().map(|file| (at + 1, Some(group.commit.oid.clone()), group.change.clone(), file)));
    }
    Ok(found)
}

impl Material {
    pub(crate) fn read(local: &Local, scope: &Scope, resolved: &Resolved, limits: &Limits) -> Result<Self, Refused> {
        let commits = resolved.commits.len();
        if commits > limits.commits {
            return Err(Refused::Commits(commits));
        }
        let wanted = wanted(local, scope, resolved)?;
        if wanted.len() > limits.files {
            return Err(Refused::Files(wanted.len()));
        }
        let messages = each(local, &resolved.commits, |oid| local.message(oid))?;
        let mut raw = Vec::new();
        for (at, (oid, message)) in resolved.commits.iter().zip(messages).enumerate() {
            raw.push((at + 1, Raw::Message { oid: oid.clone(), message: message? }));
        }
        let patches = each(local, &wanted, |(_, _, change, file)| patch(local, change, file, limits))?;
        for ((nth, at, change, file), read) in wanted.into_iter().zip(patches) {
            raw.push((nth, Raw::File { at, change, file, read }));
        }
        let mut room = manifest::ROOM.saturating_sub(raw.len() * 2);
        for (_, raw) in &mut raw {
            if let Raw::File { read: Ok(patch), .. } = raw {
                patch.blocks.truncate(room);
                room -= patch.blocks.len();
            }
        }
        let manifest = Manifest::number(origins(&raw));
        let ids = manifest.sources().iter().map(|source| source.id.clone()).collect::<Vec<_>>();
        let mut writer = Writer { ids: ids.into_iter(), commits };
        let (mut parts, mut left) = (Vec::new(), Vec::new());
        for (nth, raw) in raw {
            match raw {
                Raw::Message { oid, message } => parts.push(writer.message(nth, oid, &message)),
                Raw::File { at, file, read: Ok(patch), .. } => parts.push(writer.file(nth, at, file, &patch)),
                Raw::File { at, file, read: Err(why), .. } => left.push(Left { key: Key::File { at, path: file.path.clone() }, nth, file, why }),
            }
        }
        Ok(Self { about: about(scope, resolved), picked: matches!(scope, Scope::Commits(_)), commits, parts, left, manifest })
    }

    pub(crate) fn part(&self, key: &Key) -> Option<&Part> {
        self.parts.iter().find(|part| part.key == *key)
    }
}
