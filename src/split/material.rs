use super::{
    Source,
    units::{Change, Cut, File, Id, Kind, Lines, Text},
};
use crate::{
    lfs,
    reader::{
        Place, Side,
        material::{Finding, Spot, Why, kind_of, looked, named, safe, without_people},
        secrets, tokens,
    },
};
use std::{ops::Range, path::PathBuf};

const AROUND: usize = 3;
const FOUND: usize = 20;
const STRANGE: usize = 3;
const POINTER: usize = 1024;
const ABSENT: &str = "000000";
const LINK: &str = "120000";
const MODULE: &str = "160000";
const EMPTY: [&str; 2] = ["e69de29bb2d1d6434b8b29ae775ad8c2e48c5391", "473a0f4c3be8a93681a267e3b1e9a7dcda1185436fe141f7749120a303721813"];
const NO_END: &str = "  \\ no newline at the end\n";
const LEFT_OUT: &str = "  ...\n";
pub(super) const TOO_LONG: &str = "too long to show";

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Bar {
    Kept(Why),
    Deleted,
    Lineless,
}

impl Bar {
    pub(crate) fn text(&self) -> String {
        match self {
            Self::Kept(why) => why.text(),
            Self::Deleted => "Deleted, so there are no new lines to show".to_owned(),
            Self::Lineless => "No lines changed".to_owned(),
        }
    }

    fn told(&self) -> &'static str {
        match self {
            Self::Kept(Why::Binary) => "binary",
            Self::Kept(Why::Pointer) => "kept in Git LFS",
            Self::Kept(Why::Module) => "a submodule",
            Self::Kept(Why::Link) => "a symbolic link",
            Self::Kept(Why::Long | Why::Crowded) => TOO_LONG,
            Self::Kept(Why::Turned(..)) => "now another kind of file",
            Self::Kept(Why::Unread(_)) => "not readable as text",
            Self::Deleted => "deleted",
            Self::Lineless => "no lines changed",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Held {
    pub(super) text: String,
    pub(super) tokens: usize,
}

impl From<String> for Held {
    fn from(text: String) -> Self {
        Self { tokens: tokens(&text), text }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Piece {
    pub(super) id: Id,
    pub(super) turns: bool,
    pub(super) before: Held,
    pub(super) note: String,
    pub(super) after: Held,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Entry {
    pub(crate) path: PathBuf,
    pub(crate) from: Option<PathBuf>,
    pub(crate) change: Change,
    pub(crate) findings: Vec<Finding>,
    pub(crate) bar: Option<Bar>,
    pub(crate) bytes: usize,
    pub(super) print: [String; 2],
    pub(super) whole: Id,
    pub(super) head: String,
    pub(super) strange: bool,
    pub(super) mode: Option<String>,
    pub(super) pieces: Vec<Piece>,
    pub(super) end: Held,
}

impl Entry {
    pub(super) fn told(&self) -> &'static str {
        match &self.bar {
            Some(bar) => bar.told(),
            None if self.findings.is_empty() => "not shown",
            None => "withheld",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Said {
    pub(crate) findings: Vec<Finding>,
    pub(crate) people: usize,
    pub(crate) empty: bool,
    pub(super) lines: Held,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Material {
    pub(crate) message: Said,
    pub(crate) files: Vec<Entry>,
}

fn said(source: &Source) -> Said {
    let (lines, people) = without_people(&crate::rewrite::joined(&source.summary, &source.body));
    let findings = looked(lines.iter().map(|(number, line)| (Place::at(*number, false), line.as_str())));
    let text: String = lines.iter().map(|(_, line)| format!("  | {line}\n")).collect();
    Said { findings, people, empty: lines.is_empty(), lines: text.into() }
}

fn pointer(lines: &Lines) -> bool {
    let bytes = lines.part(0..lines.len());
    bytes.len() <= POINTER && std::str::from_utf8(bytes).is_ok_and(|text| lfs::parse(&text.lines().collect::<Vec<_>>()).is_some())
}

fn barred(file: &File) -> Option<Bar> {
    let modes = [&file.old_mode, &file.mode].map(String::as_str);
    if file.change == Change::Retyped {
        return Some(Bar::Kept(Why::Turned(kind_of(Some(modes[0])), kind_of(Some(modes[1])))));
    }
    if modes.contains(&MODULE) {
        return Some(Bar::Kept(Why::Module));
    }
    if modes.contains(&LINK) {
        return Some(Bar::Kept(Why::Link));
    }
    let Some(text) = &file.text else {
        let same = file.old_oid == file.oid || (file.change == Change::Added && EMPTY.contains(&file.oid.as_str()));
        return Some(match file.change {
            Change::Deleted => Bar::Deleted,
            _ if same => Bar::Lineless,
            _ => Bar::Kept(Why::Binary),
        });
    };
    let sides = [&text.old, &text.new];
    let mut sides = sides.into_iter().filter(|lines| lines.len() > 0).peekable();
    (sides.peek().is_some() && sides.all(pointer)).then_some(Bar::Kept(Why::Pointer))
}

fn head(file: &File) -> String {
    let change = match file.change {
        Change::Added => "new".to_owned(),
        Change::Deleted => "deleted".to_owned(),
        Change::Modified => "modified".to_owned(),
        Change::Renamed => format!("renamed from {}", named(&file.old)),
        Change::Retyped => format!("changed from {} to {}", kind_of(Some(&file.old_mode)), kind_of(Some(&file.mode))),
    };
    format!("file {}, {change}", named(&file.path))
}

fn mode(file: &File) -> Option<String> {
    let changed = file.old_mode != file.mode && file.change != Change::Retyped && ![&file.old_mode, &file.mode].iter().any(|mode| *mode == ABSENT);
    changed.then(|| format!("the file mode changes from {} to {}", file.old_mode, file.mode))
}

struct Drawing<'a> {
    text: &'a Text,
    returned: bool,
    room: usize,
    bytes: usize,
    letters: usize,
    strange: usize,
    findings: Vec<Finding>,
}

fn returned(text: &Text) -> bool {
    let mut lines = [&text.old, &text.new].into_iter().flat_map(|lines| (0..lines.len()).map(|at| lines.line(at))).filter(|line| line.ends_with(b"\n")).peekable();
    lines.peek().is_some() && lines.all(|line| line.ends_with(b"\r\n"))
}

impl Drawing<'_> {
    fn line(&mut self, out: &mut String, mark: &str, side: Side, at: usize, beside: usize) {
        let lines = if side == Side::Old { &self.text.old } else { &self.text.new };
        let bytes = lines.line(at);
        let ended = bytes.ends_with(b"\n");
        let bytes = bytes.strip_suffix(b"\n").unwrap_or(bytes);
        let bytes = if self.returned { bytes.strip_suffix(b"\r").unwrap_or(bytes) } else { bytes };
        self.bytes += mark.len() + bytes.len() + 1;
        if self.bytes > self.room {
            return;
        }
        let read = String::from_utf8_lossy(bytes);
        self.letters += read.chars().count();
        if matches!(read, std::borrow::Cow::Owned(_)) {
            self.strange += read.chars().filter(|c| *c == '\u{fffd}').count();
        }
        let shown = safe(&read);
        if self.findings.len() < FOUND {
            let place = match side {
                Side::Old => Place { side, line: at as u32 + 1, beside: beside as u32 + 1 },
                Side::New => Place::at(at as u32 + 1, false),
            };
            self.findings.extend(looked(std::iter::once((place, shown.as_str()))));
        }
        self.bytes += shown.len().saturating_sub(bytes.len());
        out.push_str(mark);
        out.push_str(&shown);
        out.push('\n');
        if !ended {
            self.bytes += NO_END.len();
            out.push_str(NO_END);
        }
    }

    fn same(&mut self, out: &mut String, new: Range<usize>) {
        new.for_each(|at| self.line(out, "    ", Side::New, at, at));
    }

    fn between(&mut self, came: usize, next: usize, first: bool) -> String {
        let mut out = String::new();
        let lead = if first { 0 } else { AROUND };
        if next - came <= lead + AROUND {
            self.same(&mut out, came..next);
        } else {
            self.same(&mut out, came..came + lead);
            out.push_str(LEFT_OUT);
            self.same(&mut out, next - AROUND..next);
        }
        out
    }

    fn after(&mut self, came: usize) -> String {
        let mut out = String::new();
        let all = self.text.new.len();
        self.same(&mut out, came..(came + AROUND).min(all));
        if came + AROUND < all {
            out.push_str(LEFT_OUT);
        }
        out
    }
}

fn drawn(file: &File, text: &Text, entry: &mut Entry, room: usize) {
    let mut drawing = Drawing { text, returned: returned(text), room, bytes: 0, letters: 0, strange: 0, findings: Vec::new() };
    let (mut pieces, mut came_to, mut first) = (Vec::new(), 0, true);
    for unit in text.pieces() {
        let turns = file.change != Change::Renamed || unit.kind == Kind::Rename;
        let (before, note, after) = match &unit.kind {
            Kind::Whole => continue,
            Kind::Rename => (String::new(), "the file is renamed".to_owned(), String::new()),
            Kind::Mode => (String::new(), entry.mode.clone().unwrap_or_default(), String::new()),
            Kind::Lines { gone, came } => {
                let before = drawing.between(came_to, came.start, std::mem::take(&mut first));
                let mut out = String::new();
                gone.clone().for_each(|at| drawing.line(&mut out, "  - ", Side::Old, at, came.start));
                came.clone().for_each(|at| drawing.line(&mut out, "  + ", Side::New, at, at));
                came_to = came.end;
                (before, String::new(), out)
            }
        };
        pieces.push(Piece { id: unit.id, turns, before: before.into(), note, after: after.into() });
        if drawing.bytes > room {
            entry.bar = Some(Bar::Kept(Why::Long));
            return;
        }
    }
    let end = drawing.after(came_to);
    if drawing.bytes > room {
        entry.bar = Some(Bar::Kept(Why::Long));
        return;
    }
    entry.findings.extend(drawing.findings);
    if drawing.strange * STRANGE > drawing.letters {
        entry.bar = Some(Bar::Kept(Why::Unread("It is not UTF-8 text.".to_owned())));
        return;
    }
    entry.strange = drawing.strange > 0;
    (entry.pieces, entry.end) = (pieces, end.into());
    entry.bytes = entry.pieces.iter().map(|piece| piece.before.text.len() + piece.after.text.len()).sum::<usize>() + entry.end.text.len();
}

fn entry(file: &File, room: usize) -> Entry {
    let from = (file.change == Change::Renamed).then(|| file.old.clone());
    let secretive = std::iter::once(&file.path).chain(&from).any(|path| secrets::named(path) || secrets::written(&path.to_string_lossy()).is_some());
    let findings = secretive.then_some(Finding { what: "a file that holds credentials", spot: Spot::Name });
    let mut entry = Entry {
        path: file.path.clone(),
        from,
        change: file.change,
        findings: findings.into_iter().collect(),
        bar: barred(file),
        bytes: 0,
        print: [file.old_oid.clone(), file.oid.clone()],
        whole: file.whole(),
        head: head(file),
        strange: false,
        mode: mode(file),
        pieces: Vec::new(),
        end: Held::default(),
    };
    if let (None, Some(text)) = (&entry.bar, &file.text) {
        drawn(file, text, &mut entry, room);
    }
    entry
}

impl Material {
    pub(crate) fn read(source: &Source, room: usize) -> Self {
        let cut: &Cut = &source.cut;
        Self { message: said(source), files: cut.files.iter().map(|file| entry(file, room)).collect() }
    }
}
