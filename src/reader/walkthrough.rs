use super::{
    At, Change, Local, Resolved, View,
    article::{Article, Block, Item, Kind, Passage, Row, Setting, To, Words},
    brief::Format,
    citing::{self, Reference},
    courier::{Help, Told},
    errand::Record,
    html,
    manifest::{Manifest, Mistake, Origin, Source},
    markdown, material,
    page,
    pieces::Prose,
    places::{Place, Side},
    rendition,
    request::Basis,
    shelf::{Keeping, colours},
    vocabulary,
};
use crate::{
    diff_doc::{self, DiffDoc, Line},
    notice::short,
    repository::ChangedFile,
    syntax::{self, Spans},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    ops::{Range, RangeInclusive},
    path::{Path, PathBuf},
    sync::{Arc, atomic::AtomicBool},
};

pub(super) const LINES: usize = 24;
const UNDIVIDED: usize = 400;
const REMARK: usize = 400;
const QUOTED: usize = 200;
const SPENT: &str = "It counts toward your usage all the same. Nothing was asked again by itself. Generate walkthrough asks for a new one. The other format below, or another model, may do better.";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Fault {
    Empty,
    Wrong(Format),
    Cut,
    Large,
    Shapeless,
    Ungrounded(usize),
}

impl Fault {
    pub(crate) fn text(self) -> String {
        let why = match self {
            Self::Empty => "The answer was empty.".to_owned(),
            Self::Wrong(format) => format!("The answer is not written in {}, the format that was asked for.", format.name()),
            Self::Cut => "The answer stops before its end.".to_owned(),
            Self::Large => "The answer is longer than FastKraken shows.".to_owned(),
            Self::Shapeless => "The answer has no sections to read it by.".to_owned(),
            Self::Ungrounded(0) => "Nothing in the answer points to what was sent, so it could not be checked.".to_owned(),
            Self::Ungrounded(1) => "The answer has 1 reference, and it does not match anything that was sent, so it could not be checked.".to_owned(),
            Self::Ungrounded(count) => format!("The answer has {count} references, and none of them matches anything that was sent, so it could not be checked."),
        };
        format!("No article can be shown. {why}")
    }

    pub(super) fn told(self, answer: &str) -> Told {
        let begins = crate::openai::excerpt(answer, QUOTED);
        let held = (!begins.is_empty()).then(|| answer.into());
        let begins = if held.is_some() { format!(" It begins: “{begins}”") } else { String::new() };
        Told { answer: held, ..Told::helped(format!("{}{begins} {SPENT}", self.text()), Help::Model) }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Errand {
    Read { cite: usize, at: At, file: Option<PathBuf>, view: View, place: Option<Place> },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Shown {
    passage: Arc<Passage>,
    #[serde(with = "colours")]
    colours: Vec<Spans>,
    left: Left,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Left {
    more: usize,
    others: usize,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Evidence {
    origin: Origin,
    lines: Option<RangeInclusive<u32>>,
    at: At,
    label: String,
    both: Option<Shown>,
    side: Option<Shown>,
    message: Vec<String>,
    unsaid: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
enum Cite {
    Held(usize),
    Lost(Mistake),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Claim {
    pub(super) said: String,
    pub(super) label: String,
    pub(super) lines: Vec<String>,
    pub(super) unshown: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Section {
    pub(super) title: String,
    pub(super) piece: usize,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Coverage {
    pub(crate) messages: usize,
    pub(crate) files: usize,
    pub(crate) omitted: usize,
}

#[derive(Serialize, Deserialize)]
pub(crate) struct Walkthrough {
    #[serde(skip)]
    pub(super) kept: Keeping,
    pub(super) resolved: Resolved,
    pub(super) format: Format,
    pub(super) writer: String,
    pub(super) coverage: Coverage,
    pub(super) cut: bool,
    pub(super) record: Option<Record>,
    #[serde(skip)]
    pub(super) prose: Prose,
    #[serde(skip)]
    pub(super) sections: Vec<Section>,
    blocks: Vec<Block>,
    cites: Vec<Cite>,
    strays: Vec<(String, Mistake)>,
    evidence: Vec<Evidence>,
    #[serde(skip)]
    opened: BTreeSet<usize>,
    #[serde(skip)]
    last: Option<usize>,
    #[serde(skip)]
    errands: Vec<Errand>,
    painted: BTreeMap<String, Painted>,
    #[serde(skip)]
    colour: bool,
}

#[derive(Clone, Serialize, Deserialize)]
struct Painted(#[serde(with = "colours")] Vec<Spans>);

fn unfenced(text: &str, format: Format) -> Result<&str, Fault> {
    let text = text.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}');
    let Some(rest) = text.strip_prefix("```") else { return Ok(text) };
    let (info, body) = rest.split_once('\n').unwrap_or((rest, ""));
    let named = match format {
        Format::Html => ["html", "xml", ""].contains(&info.trim().to_ascii_lowercase().as_str()),
        Format::Markdown => ["markdown", "md"].contains(&info.trim().to_ascii_lowercase().as_str()),
    };
    if !named {
        return Ok(text);
    }
    if let Some(article) = body.trim_end().strip_suffix("```") {
        return Ok(article.trim());
    }
    let closed = body.rmatch_indices("\n```").find(|(at, mark)| body[at + mark.len()..].lines().next().is_none_or(|rest| rest.trim().is_empty()));
    let closed = closed.filter(|(at, _)| body.len() - at <= REMARK);
    closed.map(|(at, _)| body[..at].trim()).ok_or(Fault::Cut)
}

fn tagged(text: &str, tag: &str) -> bool {
    let closes = |rest: &str| rest.starts_with(|c: char| c == '>' || c == '/' || c.is_whitespace());
    text.match_indices(tag).any(|(at, _)| closes(&text[at + tag.len()..]))
}

fn checked(text: &str, format: Format) -> Result<(), Fault> {
    let lower = text.to_ascii_lowercase();
    let marked = ["<article", "<section", "<header", "<h1", "<h2", "<p", "<div", "<ul"].iter().any(|tag| tagged(&lower, tag));
    match format {
        Format::Html if !marked => Err(Fault::Wrong(format)),
        Format::Html => {
            let open = text.rfind('<').is_some_and(|start| text[start..].find('>').is_none() && text[start + 1..].starts_with(|c: char| c.is_ascii_alphabetic() || c == '/' || c == '!'));
            let held = tagged(&lower, "<article") && !lower.contains("</article");
            if open || text.ends_with('<') || held { Err(Fault::Cut) } else { Ok(()) }
        }
        Format::Markdown => {
            let first = lower.split(['>', ' ', '\n']).next().unwrap_or_default();
            if ["<!doctype", "<html", "<body", "<article", "<section", "<header", "<h1", "<div", "<p", "<main"].contains(&first) {
                return Err(Fault::Wrong(format));
            }
            if markdown::unclosed(text) { Err(Fault::Cut) } else { Ok(()) }
        }
    }
}

struct Settler<'a> {
    local: &'a Local,
    manifest: &'a Manifest,
    resolved: &'a Resolved,
    single: bool,
    quiet: bool,
    cites: Vec<Cite>,
    strays: Vec<(String, Mistake)>,
    evidence: Vec<Evidence>,
    known: HashMap<(String, Option<RangeInclusive<u32>>), usize>,
    docs: HashMap<(String, String, PathBuf), Option<Arc<DiffDoc>>>,
    stop: &'a AtomicBool,
}

pub(super) fn number(line: &Line, side: Side) -> Option<u32> {
    match (line.kind, side) {
        (diff_doc::Kind::Context | diff_doc::Kind::Deleted, Side::Old) => line.old,
        (diff_doc::Kind::Context | diff_doc::Kind::Added, Side::New) => line.new,
        _ => None,
    }
}

fn shown(doc: &DiffDoc, side: Side, rows: Vec<usize>) -> Option<Shown> {
    let (long, whole) = (rows.len() > LINES, rows.len());
    let held: Vec<&Line> = rows.into_iter().filter_map(|row| doc.lines.get(row)).filter(|line| !long || number(line, side).is_some()).collect();
    let left = Left { more: held.len().saturating_sub(LINES), others: whole - held.len() };
    let lines = &held[..held.len().min(LINES)];
    let text = lines.iter().map(|line| doc.code(line)).collect::<Vec<_>>().join("\n");
    let numbered = |line: &Line| if side == Side::Old { line.old.or(line.new) } else { line.new.or(line.old) };
    let rows = lines.iter().map(|line| (line.kind, numbered(line))).collect();
    let passage = Arc::new(Passage { file: 0, text: text.into(), rows });
    (!lines.is_empty()).then(|| Shown { passage, colours: lines.iter().map(|line| line.syntax.clone()).collect(), left })
}

fn cut_from(doc: &DiffDoc, side: Side, lines: Option<&RangeInclusive<u32>>, both: bool) -> Option<Shown> {
    let code = || doc.lines.iter().enumerate().filter(|(_, line)| line.kind.is_code());
    let held: Range<usize> = match lines {
        Some(lines) => {
            let at = |wanted: u32| code().find(|(_, line)| number(line, side) == Some(wanted)).map(|(row, _)| row);
            at(*lines.start())?..at(*lines.end())? + 1
        }
        None => {
            let first = code().next().and_then(|(_, line)| line.hunk);
            let last = code().take_while(|(_, line)| line.hunk == first).last()?.0;
            code().next()?.0..last + 1
        }
    };
    shown(doc, side, code().filter(|(row, line)| held.contains(row) && (both || number(line, side).is_some())).map(|(row, _)| row).collect())
}

pub(super) fn spanned(lines: &RangeInclusive<u32>) -> String {
    if lines.start() == lines.end() { format!("line {}", lines.start()) } else { format!("lines {} to {}", lines.start(), lines.end()) }
}

impl Left {
    fn said(self, side: Option<Side>) -> Option<String> {
        let other = if side == Some(Side::Old) { "added line" } else { "removed line" };
        let parts = [(self.more, "more line"), (self.others, other)].into_iter().filter(|(count, _)| *count > 0);
        let parts: Vec<String> = parts.map(|(count, one)| material::plural(count, one)).collect();
        (!parts.is_empty()).then(|| format!("{} not shown here", parts.join(" and ")))
    }
}

impl Settler<'_> {
    fn doc(&mut self, change: &Change, file: &ChangedFile) -> Option<Arc<DiffDoc>> {
        let key = (change.from.clone(), change.to.clone(), file.path.clone());
        if let Some(held) = self.docs.get(&key) {
            return held.clone();
        }
        let read = page::difference(self.local, change, file).ok().map(|(mut doc, _)| {
            let wanted = syntax::requests(&doc, None);
            let wanted = syntax::from_cache(&mut doc, wanted);
            if !wanted.is_empty() {
                for (row, spans) in syntax::colour(self.local.repository(), &wanted, self.stop).rows {
                    if let Some(line) = doc.lines.get_mut(row) {
                        line.syntax = spans;
                    }
                }
            }
            Arc::new(doc)
        });
        self.docs.insert(key, read.clone());
        read
    }

    fn commit(&self, oid: &str) -> String {
        if !self.quiet {
            return short(oid).to_owned();
        }
        let commits = &self.resolved.commits;
        commits.iter().position(|held| held == oid).map_or_else(|| "that is not listed".to_owned(), |at| format!("{} of {}", at + 1, commits.len()))
    }

    fn evidence(&mut self, Source { origin, .. }: &Source, lines: Option<RangeInclusive<u32>>) -> Evidence {
        let told = lines.as_ref().map_or_else(String::new, |lines| format!(", {}", spanned(lines)));
        match origin {
            Origin::Message { oid } => {
                let held = self.local.message(oid).map(|message| message.raw).unwrap_or_default();
                let wanted: Vec<String> = material::without_people(&held).0.into_iter().filter(|(number, _)| lines.as_ref().is_none_or(|lines| lines.contains(number))).map(|(_, line)| line).collect();
                let unsaid = wanted.len().saturating_sub(LINES);
                let message = wanted.into_iter().take(LINES).collect();
                let label = format!("The message of commit {}{told}", self.commit(oid));
                Evidence { origin: origin.clone(), lines, at: At::Commit(oid.clone()), label, both: None, side: None, message, unsaid }
            }
            Origin::File { change, file, side, .. } => {
                let net = self.resolved.net.as_ref().is_some_and(|net| net.change == *change);
                let at = if net && !self.single { At::Together } else { At::Commit(change.to.clone()) };
                let when = match (&at, side) {
                    (At::Together, Side::New) => "after these changes".to_owned(),
                    (At::Together, Side::Old) => "before these changes".to_owned(),
                    (At::Commit(oid), Side::New) => format!("as commit {} left it", self.commit(oid)),
                    (At::Commit(oid), Side::Old) => format!("before commit {}", self.commit(oid)),
                };
                let path = origin.path().unwrap_or(&file.path).display();
                let label = format!("{path}{told}, {when}");
                let doc = self.doc(change, file);
                let cut = |both| cut_from(doc.as_ref()?, *side, lines.as_ref(), both);
                Evidence { origin: origin.clone(), at, label, both: cut(true), side: cut(false), message: Vec::new(), unsaid: 0, lines }
            }
        }
    }

    fn found(&mut self, written: &str) -> Cite {
        let Some(reference) = Reference::read(written).filter(|reference| reference.whole) else { return Cite::Lost(Mistake::Misspelled) };
        let cited = match self.manifest.cite(&reference.id, reference.lines) {
            Ok(cited) => cited,
            Err(mistake) => return Cite::Lost(mistake),
        };
        let lines = cited.lines.or_else(|| cited.source.passage());
        let key = (cited.source.id.clone(), lines.clone());
        if let Some(at) = self.known.get(&key) {
            return Cite::Held(*at);
        }
        let evidence = self.evidence(cited.source, lines);
        self.evidence.push(evidence);
        self.known.insert(key, self.evidence.len() - 1);
        Cite::Held(self.evidence.len() - 1)
    }

    fn cite(&mut self, written: &str) -> (usize, Option<usize>) {
        let cite = self.found(written);
        if let Cite::Lost(mistake) = cite {
            self.strays.push((written.to_owned(), mistake));
        }
        self.cites.push(cite);
        (self.cites.len() - 1, if let Cite::Held(at) = cite { Some(at + 1) } else { None })
    }

    fn words(&mut self, words: &mut Words) {
        *words = citing::marked(words, |written| self.cite(written));
    }

    fn quoted(&mut self, to: &str, caption: Option<Words>) -> Vec<Block> {
        let held = self.found(to);
        let (shown, label) = match held {
            Cite::Held(at) => (self.evidence[at].side.clone(), self.evidence[at].label.clone()),
            Cite::Lost(_) => (None, "This excerpt is not part of what was sent".to_owned()),
        };
        let left = if let Cite::Held(at) = held { self.evidence[at].left(shown.as_ref()) } else { None };
        let label = left.map_or_else(|| label.clone(), |left| format!("{label}. {left}"));
        let text = caption.map_or_else(String::new, |caption| format!("{} ", caption.text.trim_end())) + &label;
        let at = text.len();
        let link = super::article::Link { range: at..at, to: To::Written(to.to_owned()), picture: false };
        let mut words = Words { links: vec![link], ..Words::plain(&text) };
        self.words(&mut words);
        let mut blocks = Vec::new();
        match (shown, held) {
            (Some(shown), _) => blocks.push(Block::new(0..1, Kind::Excerpt(shown.passage))),
            (None, Cite::Held(at)) if !self.evidence[at].message.is_empty() => {
                let said = Words::plain(&self.evidence[at].message.join("\n"));
                blocks.push(Block::new(0..1, Kind::Quote { note: None, blocks: vec![Block::new(0..1, Kind::Paragraph(said))] }));
            }
            _ => {}
        }
        blocks.push(Block::new(0..1, Kind::Set(Setting::Caption, words)));
        blocks
    }

    fn items(&mut self, items: Vec<Item>) -> Vec<Item> {
        items.into_iter().map(|item| Item { blocks: self.settle(item.blocks), ..item }).collect()
    }

    fn settle(&mut self, blocks: Vec<Block>) -> Vec<Block> {
        let mut settled = Vec::with_capacity(blocks.len());
        let mut blocks = blocks.into_iter().peekable();
        while let Some(mut block) = blocks.next() {
            block.kind = match block.kind {
                Kind::Quoted(to) => {
                    let caption = blocks.next_if(|next| matches!(&next.kind, Kind::Set(Setting::Caption, words) if words.links.is_empty()));
                    let caption = caption.and_then(|block| if let Kind::Set(_, words) = block.kind { Some(words) } else { None });
                    settled.extend(self.quoted(&to, caption));
                    continue;
                }
                Kind::Heading { level, words } => Kind::Heading { level, words: citing::unlinked(&words) },
                Kind::Set(Setting::Title, words) => Kind::Set(Setting::Title, citing::unlinked(&words)),
                Kind::Set(setting, mut words) => {
                    self.words(&mut words);
                    Kind::Set(setting, words)
                }
                Kind::Paragraph(mut words) | Kind::Picture(mut words) => {
                    self.words(&mut words);
                    if words.text.trim().is_empty() {
                        continue;
                    }
                    Kind::Paragraph(words)
                }
                Kind::List { first, loose, items } => Kind::List { first, loose, items: self.items(items) },
                Kind::Steps(items) => Kind::Steps(self.items(items)),
                Kind::Quote { note, blocks } => Kind::Quote { note, blocks: self.settle(blocks) },
                Kind::Cutout(cutout, blocks) => Kind::Cutout(cutout, self.settle(blocks)),
                Kind::Columns(lanes) => Kind::Columns(lanes.into_iter().map(|lane| self.settle(lane)).collect()),
                Kind::Terms(mut terms) => {
                    for term in &mut terms {
                        self.words(&mut term.name);
                        term.blocks = self.settle(std::mem::take(&mut term.blocks));
                    }
                    Kind::Terms(terms)
                }
                Kind::Facts(mut facts) => {
                    for fact in &mut facts {
                        self.words(&mut fact.name);
                        self.words(&mut fact.value);
                    }
                    Kind::Facts(facts)
                }
                Kind::Table { aligned, mut rows } => {
                    rows.iter_mut().flat_map(|row: &mut Row| &mut row.cells).for_each(|cell| self.words(cell));
                    Kind::Table { aligned, rows }
                }
                Kind::Code { language, from, text } => Kind::Code { language, from, text: citing::unlinked(&Words::plain(&text)).text },
                Kind::Source(text) => Kind::Source(citing::unlinked(&Words::plain(&text)).text),
                kind => kind,
            };
            settled.push(block);
        }
        settled
    }
}

fn length(blocks: &[Block]) -> usize {
    blocks.iter().map(|block| match &block.kind {
        Kind::Paragraph(words) | Kind::Set(_, words) => words.text.split_whitespace().count(),
        Kind::List { items, .. } | Kind::Steps(items) => items.iter().map(|item| length(&item.blocks)).sum(),
        Kind::Cutout(_, blocks) | Kind::Quote { blocks, .. } => length(blocks),
        Kind::Columns(lanes) => lanes.iter().map(|lane| length(lane)).sum(),
        _ => 0,
    }).sum()
}

fn worded(block: &Block, hear: &mut impl FnMut(&Words)) {
    match &block.kind {
        Kind::Paragraph(held) | Kind::Set(_, held) | Kind::Aside(held) => hear(held),
        Kind::Facts(facts) => facts.iter().flat_map(|fact| [&fact.name, &fact.value]).for_each(hear),
        Kind::Table { rows, .. } => rows.iter().flat_map(|row| &row.cells).for_each(hear),
        Kind::Columns(lanes) => lanes.iter().flatten().for_each(|block| worded(block, hear)),
        Kind::Cutout(_, blocks) | Kind::Quote { blocks, .. } => blocks.iter().for_each(|block| worded(block, hear)),
        Kind::List { items, .. } | Kind::Steps(items) => items.iter().flat_map(|item| &item.blocks).for_each(|block| worded(block, hear)),
        Kind::Terms(terms) => terms.iter().for_each(|term| {
            hear(&term.name);
            term.blocks.iter().for_each(|block| worded(block, hear));
        }),
        _ => {}
    }
}

fn cites_in(block: &Block, found: &mut Vec<usize>) {
    worded(block, &mut |words| found.extend(words.links.iter().filter_map(|link| if let To::Cite(at) = link.to { Some(at) } else { None })));
}

impl Evidence {
    fn claim(&self, said: String) -> Claim {
        let rows = self.side.iter().flat_map(|shown| shown.passage.rows.iter().zip(shown.passage.text.split('\n')));
        let rows = rows.map(|((_, number), line)| number.map_or_else(|| line.to_owned(), |number| format!("{number}|{line}")));
        let (message, unshown) = (self.message.iter().cloned(), self.side.as_ref().map_or(self.unsaid, |shown| shown.left.more));
        Claim { said, label: self.label.clone(), lines: rows.chain(message).collect(), unshown }
    }

    fn left(&self, shown: Option<&Shown>) -> Option<String> {
        shown.map_or(Left { more: self.unsaid, others: 0 }, |shown| shown.left).said(self.origin.side())
    }

    fn place(&self) -> Option<Place> {
        let line = *self.lines.as_ref()?.start();
        Some(Place::at(line, self.origin.side()? == Side::Old))
    }

    fn gone(&self) -> bool {
        matches!(&self.origin, Origin::File { file, .. } if file.status == "Deleted")
    }

    fn written(&self) -> bool {
        self.origin.path().is_some_and(markdown::written_in)
    }

    fn links(&self, cite: usize, errands: &mut Vec<Errand>) -> Vec<(&'static str, To)> {
        let (file, place) = (self.file(), self.place());
        let mut links = Vec::new();
        let mut offer = |label, file: Option<PathBuf>, view| {
            errands.push(Errand::Read { cite, at: self.at.clone(), file, view, place });
            links.push((label, To::Source(errands.len() - 1)));
        };
        let Some(side) = self.origin.side() else {
            offer("Read the whole commit", None, View::File);
            return links;
        };
        if side == Side::New || self.gone() {
            let label = match (self.written(), self.gone()) {
                (true, false) => "Open the document",
                (true, true) => "Open the document as it was",
                (false, false) => "Read the file",
                (false, true) => "Read the file as it was",
            };
            offer(label, file.clone(), View::File);
        }
        offer("Read the diff", file, View::Diff);
        links
    }

    fn file(&self) -> Option<PathBuf> {
        if let Origin::File { file, .. } = &self.origin { Some(file.path.clone()) } else { None }
    }
}

impl Walkthrough {
    pub(super) fn read(local: &Local, text: &str, basis: &Basis, stop: &AtomicBool) -> Result<Self, Fault> {
        let format = basis.format;
        let text = unfenced(text, format)?;
        if text.is_empty() {
            return Err(Fault::Empty);
        }
        if text.len() > basis.longest {
            return Err(Fault::Large);
        }
        checked(text, format)?;
        let (blocks, cut) = match format {
            Format::Html => vocabulary::read(&html::read(text).map_err(|_| Fault::Large)?),
            Format::Markdown => {
                let article = markdown::read(text);
                (article.blocks, article.cut)
            }
        };
        let mut settler = Settler {
            local,
            manifest: &basis.manifest,
            resolved: &basis.resolved,
            single: basis.single,
            quiet: basis.quiet,
            cites: Vec::new(),
            strays: Vec::new(),
            evidence: Vec::new(),
            known: HashMap::new(),
            docs: HashMap::new(),
            stop,
        };
        let mut blocks = settler.settle(blocks);
        let (cites, evidence, strays) = (settler.cites, settler.evidence, settler.strays);
        if blocks.is_empty() {
            return Err(Fault::Empty);
        }
        if !cites.iter().any(|cite| matches!(cite, Cite::Held(_))) {
            return Err(Fault::Ungrounded(cites.len()));
        }
        blocks.shrink_to_fit();
        let coverage = Coverage::of(&basis.manifest, basis.omitted);
        let mut held = Self {
            kept: Keeping::default(),
            resolved: basis.resolved.clone(),
            format,
            writer: basis.writer.clone(),
            coverage,
            cut,
            record: None,
            prose: Prose::default(),
            sections: Vec::new(),
            blocks,
            cites,
            strays,
            evidence,
            opened: BTreeSet::new(),
            last: None,
            errands: Vec::new(),
            painted: BTreeMap::new(),
            colour: true,
        };
        held.compose();
        if held.sections.is_empty() && length(&held.blocks) > UNDIVIDED {
            return Err(Fault::Shapeless);
        }
        for fence in &held.prose.fences {
            if let Some(spans) = syntax::colour_fence(&fence.language, &fence.text, stop) {
                held.painted.insert(format!("{}\0{}", fence.language, fence.text), Painted(spans));
            }
        }
        held.paint();
        Ok(held)
    }

    pub(super) fn revived(mut self, kept: Keeping) -> Self {
        (self.kept, self.colour) = (kept, true);
        self.compose();
        self
    }

    pub(super) fn title(&self) -> Option<String> {
        let named = |block: &Block| match &block.kind {
            Kind::Set(Setting::Title, words) | Kind::Heading { level: 1, words } => Some(words.text.trim().to_owned()),
            _ => None,
        };
        self.blocks.iter().find_map(named).filter(|title| !title.is_empty())
    }

    pub(super) fn strays(&self) -> &[(String, Mistake)] {
        &self.strays
    }

    pub(super) fn length(&self) -> usize {
        length(&self.blocks)
    }

    pub(super) fn claims(&self) -> Vec<Claim> {
        let mut claims: Vec<Claim> = Vec::new();
        for block in &self.blocks {
            worded(block, &mut |words| {
                let mut from = 0;
                for link in &words.links {
                    let To::Cite(occurrence) = link.to else { continue };
                    let said = words.text[from..link.range.start].trim_matches(|c: char| c.is_whitespace() || c == '\u{a0}');
                    from = link.range.end;
                    let said = if said.is_empty() { claims.last().map(|claim| claim.said.clone()).unwrap_or_default() } else { said.to_owned() };
                    if let Some(Cite::Held(at)) = self.cites.get(occurrence) {
                        claims.push(self.evidence[*at].claim(said));
                    }
                }
            });
        }
        claims
    }

    fn named(&self, occurrence: usize) -> String {
        match self.cites.get(occurrence) {
            Some(Cite::Held(at)) => self.evidence[*at].label.clone(),
            _ => "source unavailable".to_owned(),
        }
    }

    fn excerpt(&self, occurrence: usize, errands: &mut Vec<Errand>) -> Option<Block> {
        let Some(Cite::Held(at)) = self.cites.get(occurrence) else { return None };
        let evidence = &self.evidence[*at];
        let mut blocks = vec![Block::new(0..1, Kind::Set(Setting::Source, Words::plain(&evidence.label)))];
        if let Some(shown) = &evidence.both {
            blocks.push(Block::new(0..1, Kind::Excerpt(shown.passage.clone())));
        } else if !evidence.message.is_empty() {
            let said = Words::plain(&evidence.message.join("\n"));
            blocks.push(Block::new(0..1, Kind::Quote { note: None, blocks: vec![Block::new(0..1, Kind::Paragraph(said))] }));
        } else {
            blocks.push(Block::new(0..1, Kind::Paragraph(Words::plain("There is no text to show from here."))));
        }
        let mut parts: Vec<(String, Option<To>)> = Vec::new();
        for (label, to) in evidence.links(occurrence, errands) {
            parts.extend([(label.to_owned(), Some(to)), (" · ".to_owned(), None)]);
        }
        parts.push(("Close".to_owned(), Some(To::Cite(occurrence))));
        parts.extend(evidence.left(evidence.both.as_ref()).map(|left| (format!(" · {left}"), None)));
        let parts: Vec<(&str, Option<To>)> = parts.iter().map(|(label, to)| (label.as_str(), to.clone())).collect();
        blocks.push(Block::new(0..1, Kind::Aside(super::chapter::linked(&parts))));
        Some(Block::new(0..1, Kind::Evidence(blocks)))
    }

    fn unfold(&self, blocks: &[Block], errands: &mut Vec<Errand>) -> Vec<Block> {
        let mut held = Vec::with_capacity(blocks.len());
        let mut waiting: Vec<usize> = Vec::new();
        let count = blocks.len();
        for (index, block) in blocks.iter().enumerate() {
            let mut block = block.clone();
            let items = |items: &mut Vec<Item>, errands: &mut Vec<Errand>| items.iter_mut().for_each(|item| item.blocks = self.unfold(&item.blocks, errands));
            match &mut block.kind {
                Kind::List { items: inner, .. } | Kind::Steps(inner) => items(inner, errands),
                Kind::Terms(terms) => terms.iter_mut().for_each(|term| term.blocks = self.unfold(&term.blocks, errands)),
                _ => cites_in(&block, &mut waiting),
            }
            held.push(block);
            let caption = blocks.get(index + 1).is_some_and(|next| matches!(next.kind, Kind::Set(Setting::Caption, _)));
            if !caption || index + 1 == count {
                for occurrence in waiting.drain(..).filter(|occurrence| self.opened.contains(occurrence)) {
                    held.extend(self.excerpt(occurrence, errands));
                }
            }
        }
        held
    }

    pub(super) fn compose(&mut self) {
        let mut errands = Vec::new();
        let mut blocks = self.unfold(&self.blocks, &mut errands);
        let source = rendition::write(&mut blocks, &|occurrence| self.named(occurrence));
        self.prose = Prose::compose(&Article::new(blocks, self.cut), &source, &[]);
        self.errands = errands;
        let levels = (1..=6).find(|level| self.prose.outline(*level).count() > usize::from(self.format == Format::Markdown && *level == 1));
        let sections = levels.map(|level| self.prose.outline(level).map(|(piece, title)| Section { title: title.to_owned(), piece }).collect());
        self.sections = sections.unwrap_or_default();
        self.paint();
    }

    fn paint(&mut self) {
        if !self.colour {
            return self.prose.colours.clear();
        }
        let shown = || self.evidence.iter().flat_map(|evidence| [&evidence.both, &evidence.side]).flatten();
        let passages = self.prose.passages.iter().filter_map(|(unit, passage)| {
            let held = shown().find(|held| Arc::ptr_eq(&held.passage, passage)).or_else(|| shown().find(|held| held.passage == *passage))?;
            Some((*unit, held.colours.clone()))
        });
        let fences = self.prose.fences.iter().filter_map(|fence| Some((fence.unit, self.painted.get(&format!("{}\0{}", fence.language, fence.text))?.0.clone())));
        let colours = passages.chain(fences).collect();
        self.prose.colours = colours;
    }

    pub(super) fn recolour(&mut self, on: bool) {
        self.colour = on;
        self.paint();
    }

    pub(super) fn toggle(&mut self, occurrence: usize) -> Option<bool> {
        let Some(Cite::Held(_)) = self.cites.get(occurrence) else { return None };
        let opened = !self.opened.remove(&occurrence);
        if opened {
            self.opened.insert(occurrence);
        }
        self.last = if opened { Some(occurrence) } else { self.last.filter(|last| *last != occurrence) };
        self.compose();
        Some(opened)
    }

    pub(super) fn opened(&self, occurrence: usize) -> bool {
        self.opened.contains(&occurrence)
    }

    pub(super) fn piece_of(&self, occurrence: usize) -> Option<usize> {
        self.spot_of(occurrence).map(|(unit, _)| self.prose.units[unit].piece)
    }

    pub(super) fn claim(&self) -> Option<usize> {
        self.piece_of(self.last?)
    }

    pub(super) fn cited(&self, occurrence: usize) -> Option<(Side, RangeInclusive<u32>)> {
        let Some(Cite::Held(at)) = self.cites.get(occurrence) else { return None };
        let evidence = &self.evidence[*at];
        Some((evidence.origin.side()?, evidence.lines.clone()?))
    }

    pub(super) fn errand(&self, at: usize) -> Option<&Errand> {
        self.errands.get(at)
    }

    pub(super) fn mistake(&self, occurrence: usize) -> Option<&'static str> {
        let Some(Cite::Lost(mistake)) = self.cites.get(occurrence) else { return None };
        Some(match mistake {
            Mistake::Misspelled => "The article names a source that was never handed out.",
            Mistake::Unknown => "The article names a source that was not part of what was sent.",
            Mistake::Beyond => "The article names lines that were not part of what was sent.",
        })
    }

    pub(super) fn tip(&self, to: &To) -> Option<String> {
        match to {
            To::Cite(occurrence) => Some(match self.cites.get(*occurrence)? {
                Cite::Held(at) if self.opened(*occurrence) => format!("Close {}", self.evidence[*at].label),
                Cite::Held(at) => self.evidence[*at].label.clone(),
                Cite::Lost(_) => format!("This source is unavailable. {}", self.mistake(*occurrence)?),
            }),
            To::Source(errand) => {
                let Errand::Read { file, view, .. } = self.errand(*errand)?;
                Some(match (file, view) {
                    (Some(path), View::Diff) => format!("What changed in {}", path.display()),
                    (Some(path), _) => path.display().to_string(),
                    (None, _) => "The commit this message belongs to".to_owned(),
                })
            }
            _ => None,
        }
    }

    pub(super) fn covered(&self) -> String {
        if let Some(record) = &self.record {
            return format!("Written by {}. {}", self.writer, record.covered());
        }
        let Coverage { messages, files, omitted } = self.coverage;
        let parts = [(messages, "message"), (files, "file")];
        let parts: Vec<String> = parts.into_iter().filter(|(count, _)| *count > 0).map(|(count, one)| material::plural(count, one)).collect();
        let left = if omitted == 0 { "Nothing was left out.".to_owned() } else { format!("{} left out.", if omitted == 1 { "1 was".to_owned() } else { format!("{omitted} were") }) };
        format!("Written by {} from {}. {left}", self.writer, parts.join(" and "))
    }

    pub(super) fn cite_at(&self, unit: usize, link: usize) -> Option<usize> {
        match self.prose.units.get(unit)?.words.links.get(link)?.to {
            To::Cite(occurrence) => Some(occurrence),
            _ => None,
        }
    }

    pub(super) fn spot_of(&self, occurrence: usize) -> Option<(usize, usize)> {
        self.prose.links().find(|(unit, link)| self.cite_at(*unit, *link) == Some(occurrence))
    }
}

impl Coverage {
    fn of(manifest: &Manifest, omitted: usize) -> Self {
        let mut files: HashSet<(&str, &str, &Path)> = HashSet::new();
        let mut messages = 0;
        for source in manifest.sources() {
            match &source.origin {
                Origin::Message { .. } => messages += 1,
                Origin::File { change, file, .. } => {
                    files.insert((&change.from, &change.to, &file.path));
                }
            }
        }
        Self { messages, files: files.len(), omitted }
    }
}
