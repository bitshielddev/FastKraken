use super::{
    Change, Empty, Group, Local, Message, Problem,
    article::{Article, Block, Kind, Link, Passage, To, Words},
    page::{self, View},
    pieces::Prose,
    places::{self, Place},
    state::subject,
};
use crate::{
    diff_doc::{self, DiffDoc},
    kit,
    notice::short,
    repository::{ChangedFile, Commit},
    syntax::{self, Spans},
};
use std::{
    collections::{BTreeSet, HashMap},
    path::Path,
    sync::{Arc, atomic::AtomicBool},
};

const OPENED: usize = 3;
const LINES: usize = 14;
const LISTED: usize = 2_000;
const ROOM: u32 = 64;
const LAST: u32 = 40;
const CHUNK: usize = 16 * 1024;
const BODY: u32 = 4;

pub(super) enum Excerpt {
    Lines { passage: Arc<Passage>, place: Option<Place>, more: usize, colours: Vec<Spans> },
    Said(String),
}

pub(super) struct Plain {
    file: usize,
    wanted: Vec<syntax::Request>,
    rows: Vec<usize>,
}

pub(super) struct Source {
    pub(super) oid: String,
    pub(super) file: ChangedFile,
    pub(super) place: Option<Place>,
    pub(super) view: View,
}

pub(super) struct Chapter {
    pub(super) commit: Commit,
    pub(super) message: Message,
    pub(super) group: Result<Group, Problem>,
    pub(super) unfolded: BTreeSet<usize>,
    pub(super) excerpts: HashMap<usize, Excerpt>,
    pub(super) prose: Prose,
    pub(super) sources: Vec<Source>,
}

impl Excerpt {
    pub(super) fn read(local: &Local, change: &Change, file: &ChangedFile, index: usize) -> (Self, Option<Plain>) {
        match page::difference(local, change, file) {
            Ok((doc, None)) => Self::of(doc, index),
            Ok((_, Some(said))) => (Self::Said(said), None),
            Err(problem) => (Self::Said(format!("Could not show what changed. {}", problem.text())), None),
        }
    }

    fn of(mut doc: DiffDoc, file: usize) -> (Self, Option<Plain>) {
        let wanted = syntax::requests(&doc, None);
        let wanted = syntax::from_cache(&mut doc, wanted);
        let code = || doc.lines.iter().enumerate().filter(|(_, line)| line.kind.is_code());
        let first = code().next().and_then(|(_, line)| line.hunk);
        let shown: Vec<_> = code().take_while(|(_, line)| line.hunk == first).take(LINES).collect();
        let changed = |kind: diff_doc::Kind| matches!(kind, diff_doc::Kind::Added | diff_doc::Kind::Deleted);
        let count = |lines: &mut dyn Iterator<Item = diff_doc::Kind>| lines.filter(|kind| changed(*kind)).count();
        let more = count(&mut code().map(|(_, line)| line.kind)) - count(&mut shown.iter().map(|(_, line)| line.kind));
        let text = shown.iter().map(|(_, line)| doc.code(line)).collect::<Vec<_>>().join("\n");
        let rows = shown.iter().map(|(_, line)| (line.kind, line.new.or(line.old))).collect();
        let excerpt = Self::Lines {
            passage: Arc::new(Passage { file, text: text.into(), rows }),
            place: places::changes(&doc).first().copied(),
            more,
            colours: shown.iter().map(|(_, line)| line.syntax.clone()).collect(),
        };
        let rows = shown.iter().map(|(row, _)| *row).collect();
        (excerpt, (!wanted.is_empty()).then_some(Plain { file, wanted, rows }))
    }
}

impl Plain {
    pub(super) fn colour(self, local: &Local, stop: &AtomicBool) -> (usize, Vec<Spans>) {
        let mut held: HashMap<usize, Spans> = syntax::colour(local.repository(), &self.wanted, stop).rows.into_iter().collect();
        (self.file, self.rows.iter().map(|row| held.remove(row).unwrap_or_default()).collect())
    }
}

pub(super) struct Written {
    pub(super) line: u32,
    pub(super) blanks: u32,
    pub(super) fixed: bool,
    pub(super) text: String,
}

fn spread(line: &str) -> bool {
    let text = line.trim();
    let text = match text.split_once(' ') {
        Some(("-" | "*" | "+" | "•", rest)) => rest.trim_start(),
        Some((first, rest)) if first.strip_suffix(['.', ')']).is_some_and(|number| number.bytes().all(|byte| byte.is_ascii_digit())) => rest.trim_start(),
        _ => text,
    };
    let after_a_sentence = |at: usize| text[..at].ends_with(['.', '!', '?', ':', ';', ',']) && !text[at..].starts_with("   ");
    text.match_indices("  ").any(|(at, _)| !after_a_sentence(at))
}

fn columned(lines: &[&str]) -> bool {
    let indented = lines.iter().all(|line| line.starts_with("    ") || line.starts_with('\t'));
    indented || lines.iter().any(|line| line.contains('\t')) || lines.iter().filter(|line| spread(line)).nth(1).is_some()
}

fn rail(line: &str) -> Option<(char, usize, &str)> {
    let text = line.trim();
    let mark = text.chars().next().filter(|mark| ['`', '~'].contains(mark))?;
    let rest = text.trim_start_matches(mark);
    let length = text.len() - rest.len();
    (length >= 3 && (mark == '~' || !rest.contains(mark))).then_some((mark, length, rest))
}

fn fenced(lines: &[&str]) -> Vec<bool> {
    let (mut held, mut at) = (vec![false; lines.len()], 0);
    let mut unclosed = HashMap::new();
    while at < lines.len() {
        let (start, opening) = (at, rail(lines[at]));
        at += 1;
        let Some((mark, length, _)) = opening else { continue };
        if unclosed.get(&mark).is_some_and(|known| length >= *known) {
            continue;
        }
        let closing = |line: &&str| rail(line).is_some_and(|(held, count, rest)| held == mark && count >= length && rest.is_empty());
        match lines[at..].iter().position(closing) {
            Some(end) => {
                at += end + 1;
                held[start..at].fill(true);
            }
            None => {
                unclosed.insert(mark, length);
            }
        }
    }
    held
}

pub(super) fn paragraphs(body: &str) -> Vec<Written> {
    let lines: Vec<&str> = body.split('\n').collect();
    let fences = fenced(&lines);
    let (mut found, mut at, mut blanks) = (Vec::new(), 0, 1);
    while at < lines.len() {
        let length = lines[at..].iter().take_while(|line| !line.trim().is_empty()).count();
        if length == 0 {
            blanks += u32::from(!found.is_empty());
            at += 1;
            continue;
        }
        let last = at + length;
        while at < last {
            let end = at + fences[at..last].iter().take_while(|held| **held == fences[at]).count();
            let fixed = fences[at] || columned(&lines[at..end]);
            while at < end {
                let mut size = 0;
                let fits = lines[at..end].iter().take_while(|line| {
                    size += line.len() + 1;
                    size <= CHUNK
                });
                let taken = fits.count().max(1);
                found.push(Written { line: at as u32, blanks, fixed, text: lines[at..at + taken].join("\n") });
                (at, blanks) = (at + taken, 0);
            }
        }
    }
    found
}

pub(super) fn linked(parts: &[(&str, Option<To>)]) -> Words {
    let (mut text, mut links) = (String::new(), Vec::new());
    for (part, to) in parts {
        let start = text.len();
        text.push_str(part);
        links.extend(to.clone().map(|to| Link { range: start..text.len(), to, picture: false }));
    }
    Words { links, ..Words::plain(&text) }
}

fn counted(files: usize) -> String {
    match files {
        0 => Empty::Unchanged.text().to_owned(),
        1 => "1 file changed".to_owned(),
        files => format!("{files} files changed"),
    }
}

fn shown(path: &Path) -> String {
    path.to_string_lossy().replace('\n', " ")
}

impl Chapter {
    pub(super) fn read(local: &Local, oid: &str) -> Result<(Self, Vec<Plain>), Problem> {
        let commit = local.commits(&[oid.to_owned()])?.pop().ok_or_else(|| Problem::Missing { oid: oid.to_owned(), partial: false })?;
        let (message, group) = (local.message(oid)?, local.group(&commit));
        let files = group.as_ref().map_or(0, |group| group.files.len());
        let mut chapter = Self {
            commit,
            message,
            group,
            unfolded: (0..files.min(OPENED)).collect(),
            excerpts: HashMap::new(),
            prose: Prose::default(),
            sources: Vec::new(),
        };
        let mut plain = Vec::new();
        if let Ok(group) = &chapter.group {
            for &index in &chapter.unfolded {
                let (excerpt, left) = Excerpt::read(local, &group.change, &group.files[index], index);
                chapter.excerpts.insert(index, excerpt);
                plain.extend(left);
            }
        }
        Ok((chapter, plain))
    }

    pub(super) fn files(&self) -> &[ChangedFile] {
        self.group.as_ref().map_or(&[], |group| group.files.as_slice())
    }

    pub(super) fn whole(&self) -> &str {
        &self.message.raw
    }

    pub(super) fn fold_tip(&self, file: usize) -> String {
        if self.unfolded.contains(&file) { "Hide what changed here" } else { "Show what changed here" }.to_owned()
    }

    pub(super) fn source_tip(&self, source: usize) -> Option<String> {
        let source = self.sources.get(source)?;
        let (path, at) = (source.file.path.display(), short(&source.oid));
        Some(match (source.view, source.file.status) {
            (View::Diff, _) => format!("What commit {at} changed in {path}"),
            (_, "Deleted") => format!("{path} as it was before commit {at} deleted it"),
            _ => format!("{path} as commit {at} left it"),
        })
    }

    fn told(&mut self, index: usize, at: u32) -> Vec<Block> {
        let (Some(excerpt), Ok(group)) = (self.excerpts.get(&index), &self.group) else { return Vec::new() };
        let file = &group.files[index];
        let mut blocks = Vec::new();
        let (mut place, mut rest) = (None, String::new());
        match excerpt {
            Excerpt::Lines { passage, place: first, more, .. } => {
                blocks.push(Block::new(at + 1..at + 1 + passage.rows.len() as u32, Kind::Excerpt(passage.clone())));
                place = *first;
                rest = match more {
                    0 => String::new(),
                    1 => " · 1 more changed line".to_owned(),
                    more => format!(" · {more} more changed lines"),
                };
            }
            Excerpt::Said(said) => blocks.push(Block::new(at + 1..at + 2, Kind::Plain { words: Words::plain(said), fixed: false, blanks: 0 })),
        }
        let (first, label) = (self.sources.len(), if file.status == "Deleted" { "Read the file as it was" } else { "Read the file" });
        self.sources.extend([View::File, View::Diff].map(|view| Source { oid: self.commit.oid.clone(), file: file.clone(), place, view }));
        let words = linked(&[(label, Some(To::Source(first))), (" · ", None), ("Read the diff", Some(To::Source(first + 1))), (&rest, None)]);
        blocks.push(Block::new(at + LAST..at + LAST + 1, Kind::Aside(words)));
        blocks
    }

    pub(super) fn compose(&mut self, byline: &str) {
        let mut blocks = vec![
            Block::new(1..2, Kind::Heading { level: 1, words: Words::plain(subject(&self.message.subject)) }),
            Block::new(2..3, Kind::Aside(Words::plain(byline))),
        ];
        let mut at = BODY;
        for Written { line, blanks, fixed, text } in paragraphs(&self.message.body) {
            let lines = BODY + line..BODY + line + text.split('\n').count() as u32;
            at = lines.end + 1;
            blocks.push(Block::new(lines, Kind::Plain { words: Words::plain(&text), fixed, blanks }));
        }
        let said = match &self.group {
            Ok(group) => group.notes.iter().map(super::Note::text).collect(),
            Err(problem) => vec![format!("Could not list the files of this commit. {}", problem.text())],
        };
        for text in said {
            blocks.push(Block::new(at..at + 1, Kind::Aside(Words::plain(&text))));
            at += 2;
        }
        self.sources.clear();
        if self.group.is_ok() {
            blocks.push(Block::new(at..at + 1, Kind::Label(Words::plain(&counted(self.files().len())))));
        }
        at += 2;
        for index in 0..self.files().len().min(LISTED) {
            let (open, start) = (self.unfolded.contains(&index), at + index as u32 * ROOM);
            let inner = if open { self.told(index, start) } else { Vec::new() };
            let file = &self.files()[index];
            let (path, from) = (shown(&file.path), file.from.as_deref());
            let moved = from.map_or_else(String::new, |from| format!(" · {} {}", kit::moved(file.status), shown(from)));
            let words = linked(&[(&path, Some(To::Fold(index))), (&moved, None)]);
            blocks.push(Block::new(start..start + 1, Kind::Entry { file: index, status: file.status, open, words, blocks: inner }));
        }
        let past = self.files().len().saturating_sub(LISTED);
        if past > 0 {
            let start = at + LISTED as u32 * ROOM;
            blocks.push(Block::new(start..start + 1, Kind::Aside(Words::plain(&format!("{past} more are listed in Files.")))));
        }
        self.prose = Prose::compose(&Article::new(blocks, false), self.whole(), &[]);
        self.paint();
    }

    pub(super) fn paint(&mut self) {
        let coloured = self.prose.passages.iter().filter_map(|(unit, passage)| match self.excerpts.get(&passage.file)? {
            Excerpt::Lines { colours, .. } => Some((*unit, colours.clone())),
            Excerpt::Said(_) => None,
        });
        self.prose.colours = coloured.collect();
    }

    pub(super) fn clear(&mut self) {
        for excerpt in self.excerpts.values_mut() {
            if let Excerpt::Lines { colours, .. } = excerpt {
                colours.iter_mut().for_each(Vec::clear);
            }
        }
        self.prose.colours.clear();
    }

    pub(super) fn coloured(&mut self, file: usize, rows: Vec<Spans>) {
        if let Some(Excerpt::Lines { colours, .. }) = self.excerpts.get_mut(&file) {
            for (held, row) in colours.iter_mut().zip(rows).filter(|(_, row)| !row.is_empty()) {
                *held = row;
            }
        }
    }
}
