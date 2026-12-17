use super::article::{self, Align, Anchor, Article, Block, Kind, Note, Passage, Words};
use crate::{file_view::Touch, syntax::Spans};
use std::{
    collections::HashMap,
    ops::Range,
    sync::Arc,
};

const TEXT: f32 = 0.85;
const TIGHT: f32 = 0.3;
const APART: f32 = 1.1;
const UNDER_HEADING: f32 = 0.5;
const OVER_HEADING: [f32; 6] = [2.2, 2., 1.7, 1.4, 1.3, 1.3];
const BULLET: f32 = 1.6;
const DIGIT: f32 = 0.6;
const ENTRY: f32 = 3.2;
const BLANK: f32 = 1.6;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Role {
    Heading(u8),
    Body,
    Caption,
    Label,
    Head,
    Cell,
    Code,
    Raw,
    Fixed,
    Aside,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Marker {
    Bullet,
    Number(u64),
    Done(bool),
    File { file: usize, status: &'static str, open: bool },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Inset {
    Quote { note: Option<Note>, nth: usize },
    List(f32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Form {
    Text,
    Lines,
    Fixed,
    Code,
    Excerpt,
    Picture,
    Rule,
    Row { grid: usize, row: usize },
}

impl Form {
    pub(super) fn lined(self) -> bool {
        matches!(self, Self::Lines | Self::Fixed | Self::Code | Self::Excerpt)
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Unit {
    pub(crate) role: Role,
    pub(crate) words: Words,
    pub(crate) piece: usize,
}

#[derive(Clone, Debug)]
pub(crate) struct Piece {
    pub(crate) anchor: Anchor,
    pub(crate) lines: Range<u32>,
    pub(crate) from: u32,
    pub(crate) form: Form,
    pub(crate) units: Range<usize>,
    pub(crate) insets: Vec<Inset>,
    pub(crate) joined: usize,
    pub(crate) markers: Vec<(usize, Marker)>,
    pub(crate) gap: f32,
    pub(crate) breaks: usize,
    pub(crate) mark: Option<Touch>,
}

#[derive(Clone, Debug)]
pub(crate) struct Grid {
    pub(crate) aligned: Vec<Align>,
    pub(crate) pieces: Range<usize>,
}

#[derive(Clone, Debug)]
struct Section {
    piece: usize,
    level: u8,
    line: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Fence {
    pub(crate) unit: usize,
    pub(crate) language: String,
    pub(crate) text: Arc<str>,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Prose {
    pub(crate) source: Arc<str>,
    pub(crate) pieces: Vec<Piece>,
    pub(crate) units: Vec<Unit>,
    pub(crate) grids: Vec<Grid>,
    pub(crate) fences: Vec<Fence>,
    pub(crate) colours: HashMap<usize, Vec<Spans>>,
    pub(crate) passages: HashMap<usize, Arc<Passage>>,
    pub(crate) cut: bool,
    sections: Vec<Section>,
    names: HashMap<u64, usize>,
}

fn touched(lines: &Range<u32>, marks: &[Option<Touch>]) -> Option<Touch> {
    let at = |line: u32| marks.get(line.checked_sub(1)? as usize).copied().flatten();
    let mut found = None;
    let mut all = true;
    for line in lines.clone() {
        let mark = at(line);
        all &= mark == Some(Touch::Added);
        found = match (found, mark) {
            (_, Some(Touch::Added | Touch::Changed)) => Some(Touch::Changed),
            (None, Some(Touch::Removed)) => Some(Touch::Removed),
            (found, _) => found,
        };
    }
    if all && found.is_some() { Some(Touch::Added) } else { found }
}

#[derive(Default)]
struct Composer<'a> {
    prose: Prose,
    marks: &'a [Option<Touch>],
    insets: Vec<Inset>,
    markers: Vec<(usize, Marker)>,
    slugs: HashMap<String, usize>,
    quotes: usize,
    below: f32,
    tight: bool,
}

impl Composer<'_> {
    fn add(&mut self, block: (Anchor, &Range<u32>), form: Form, units: Vec<(Role, Words)>, above: f32) -> usize {
        let (anchor, lines) = block;
        let (at, first) = (self.prose.pieces.len(), self.prose.units.len());
        self.prose.units.extend(units.into_iter().map(|(role, words)| Unit { role, words, piece: at }));
        let joined = |last: &Piece| last.insets.iter().zip(&self.insets).take_while(|(was, is)| was == is).count();
        let joined = self.prose.pieces.last().map_or(0, joined);
        let gap = match self.prose.pieces.last().map(|last| last.units.clone()) {
            None => 0.,
            Some(units) => match self.prose.units[units].first().map(|unit| unit.role) {
                Some(Role::Heading(_)) if form != Form::Rule => UNDER_HEADING.max(above / 2.),
                Some(Role::Label) => TIGHT,
                _ => above.max(self.below),
            },
        };
        self.below = match form {
            Form::Text | Form::Lines | Form::Fixed | Form::Row { .. } => 0.,
            Form::Code | Form::Excerpt | Form::Picture | Form::Rule => APART,
        };
        self.prose.pieces.push(Piece {
            anchor,
            mark: touched(lines, self.marks),
            from: lines.start,
            lines: lines.clone(),
            form,
            units: first..self.prose.units.len(),
            insets: self.insets.clone(),
            joined,
            markers: std::mem::take(&mut self.markers),
            gap,
            breaks: 1,
        });
        at
    }

    fn plain(&mut self, at: (Anchor, &Range<u32>), words: &Words, fixed: bool, blanks: u32) {
        let (form, role) = if fixed { (Form::Fixed, Role::Fixed) } else { (Form::Lines, Role::Body) };
        let above = if blanks == 0 { 0. } else { TEXT + (blanks - 1) as f32 * BLANK };
        let piece = self.add(at, form, vec![(role, words.clone())], above);
        self.prose.pieces[piece].breaks = blanks as usize + 1;
    }

    fn entry(&mut self, at: (Anchor, &Range<u32>), marker: Marker, words: &Words, blocks: &[Block]) {
        self.markers.push((self.insets.len(), marker));
        self.insets.push(Inset::List(ENTRY));
        let tight = std::mem::replace(&mut self.tight, true);
        self.add(at, Form::Text, vec![(Role::Body, words.clone())], TIGHT);
        self.blocks(blocks, false);
        self.tight = tight;
        self.insets.pop();
        self.below = if blocks.is_empty() { 0. } else { APART };
    }

    fn text(&mut self) -> f32 {
        if self.tight { TIGHT } else { TEXT }
    }

    fn blocks(&mut self, blocks: &[Block], outer: bool) {
        for block in blocks {
            self.block(block, outer);
        }
    }

    fn name(&mut self, heading: &str, piece: usize) {
        let slug = article::slug(heading);
        let nth = self.slugs.entry(slug.clone()).or_default();
        let named = if *nth == 0 { slug } else { format!("{slug}-{nth}") };
        *nth += 1;
        self.prose.names.entry(article::print(&named)).or_insert(piece);
    }

    fn block(&mut self, block: &Block, outer: bool) {
        let at = (block.anchor, &block.lines);
        match &block.kind {
            Kind::Heading { level, words } => {
                let level = (*level).clamp(1, 6);
                let piece = self.add(at, Form::Text, vec![(Role::Heading(level), words.clone())], OVER_HEADING[level as usize - 1]);
                self.name(&words.text, piece);
                if outer {
                    self.prose.sections.push(Section { piece, level, line: block.lines.start });
                }
            }
            Kind::Paragraph(words) => {
                let above = self.text();
                self.add(at, Form::Text, vec![(Role::Body, words.clone())], above);
            }
            Kind::Plain { words, fixed, blanks } => self.plain(at, words, *fixed, *blanks),
            Kind::Aside(words) => {
                let above = self.text();
                self.add(at, Form::Text, vec![(Role::Aside, words.clone())], above);
            }
            Kind::Label(words) => {
                self.add(at, Form::Text, vec![(Role::Label, words.clone())], OVER_HEADING[0]);
            }
            Kind::Entry { file, status, open, words, blocks } => {
                self.entry(at, Marker::File { file: *file, status, open: *open }, words, blocks);
            }
            Kind::Excerpt(passage) => {
                let unit = self.prose.units.len();
                self.add(at, Form::Excerpt, vec![(Role::Code, Words::plain(&passage.text))], TIGHT * 2.);
                self.prose.passages.insert(unit, passage.clone());
            }
            Kind::Picture(words) => {
                self.add(at, Form::Picture, vec![(Role::Caption, words.clone())], APART);
            }
            Kind::Rule => {
                self.add(at, Form::Rule, Vec::new(), APART * 1.6);
            }
            Kind::Source(text) => {
                let above = self.text();
                self.add(at, Form::Code, vec![(Role::Raw, Words::plain(text))], above);
            }
            Kind::Code { language, from, text } => {
                let unit = self.prose.units.len();
                let piece = self.add(at, Form::Code, vec![(Role::Code, Words::plain(text))], APART);
                self.prose.pieces[piece].from = *from;
                if let Some(language) = language {
                    self.prose.fences.push(Fence { unit, language: language.clone(), text: text.clone() });
                }
            }
            Kind::Quote { note, blocks } => {
                self.quotes += 1;
                self.insets.push(Inset::Quote { note: *note, nth: self.quotes });
                if let Some(note) = note {
                    let first = block.lines.start..block.lines.start + 1;
                    self.add((block.anchor, &first), Form::Text, vec![(Role::Label, Words::plain(note.title()))], APART);
                }
                let tight = std::mem::take(&mut self.tight);
                self.blocks(blocks, false);
                self.tight = tight;
                self.insets.pop();
                self.below = APART;
            }
            Kind::List { first, loose, items } => self.list(block, *first, *loose, items),
            Kind::Table { aligned, rows } => {
                let grid = self.prose.grids.len();
                let start = self.prose.pieces.len();
                for (row, cells) in rows.iter().enumerate() {
                    let role = if row == 0 { Role::Head } else { Role::Cell };
                    let units = cells.cells.iter().map(|words| (role, words.clone())).collect();
                    self.add((block.anchor, &cells.lines), Form::Row { grid, row }, units, if row == 0 { APART } else { 0. });
                }
                self.prose.grids.push(Grid { aligned: aligned.clone(), pieces: start..self.prose.pieces.len() });
                self.below = APART;
            }
        }
    }

    fn list(&mut self, block: &Block, first: Option<u64>, loose: bool, items: &[article::Item]) {
        let last = first.map_or(0, |first| first.saturating_add(items.len() as u64));
        let digits = first.map_or(0, |_| last.max(1).ilog10() + 1);
        let width = BULLET.max(digits as f32 * DIGIT + 1.);
        let outside = self.tight;
        for (index, item) in items.iter().enumerate() {
            let marker = match (item.done, first) {
                (Some(done), _) => Marker::Done(done),
                (None, Some(first)) => Marker::Number(first.saturating_add(index as u64)),
                (None, None) => Marker::Bullet,
            };
            self.markers.push((self.insets.len(), marker));
            self.insets.push(Inset::List(width));
            self.tight = if index == 0 { outside } else { !loose };
            if item.blocks.is_empty() {
                let above = self.text();
                self.add((block.anchor, &item.lines), Form::Text, vec![(Role::Body, Words::default())], above);
            }
            for (nth, inner) in item.blocks.iter().enumerate() {
                if nth > 0 {
                    self.tight = !loose;
                }
                self.block(inner, false);
            }
            self.insets.pop();
        }
        self.tight = outside;
    }
}

impl Prose {
    pub(crate) fn compose(article: &Article, source: &str, marks: &[Option<Touch>]) -> Self {
        let mut composer = Composer { marks, ..Composer::default() };
        composer.blocks(&article.blocks, true);
        Self { source: source.into(), cut: article.cut, ..composer.prose }
    }

    pub(crate) fn named(&self, print: u64) -> Option<usize> {
        self.names.get(&print).copied()
    }

    pub(crate) fn anchored(&self, anchor: Anchor) -> Option<usize> {
        let exact = self.pieces.iter().position(|piece| piece.anchor == anchor);
        exact.or_else(|| {
            let mut alike = self.pieces.iter().enumerate().filter(|(_, piece)| piece.anchor.print == anchor.print);
            let (first, piece) = alike.next()?;
            alike.all(|(_, other)| other.anchor == piece.anchor).then_some(first)
        })
    }

    pub(crate) fn anchor_at(&self, line: u32) -> Option<(Anchor, u32)> {
        let anchor = self.pieces[self.piece_at(line)?].anchor;
        let first = &self.pieces[self.anchored(anchor)?];
        Some((anchor, line.saturating_sub(first.lines.start)))
    }

    pub(crate) fn line_of(&self, anchor: Anchor, into: u32) -> Option<u32> {
        Some(self.pieces[self.anchored(anchor)?].lines.start + into)
    }

    pub(crate) fn piece_at(&self, line: u32) -> Option<usize> {
        let after = self.pieces.partition_point(|piece| piece.lines.start <= line);
        let Some(at) = after.checked_sub(1) else { return (!self.pieces.is_empty()).then_some(0) };
        let end = self.pieces[at].lines.end;
        match self.pieces.get(after) {
            Some(next) if line >= end && next.lines.start - line < line + 1 - end => Some(after),
            _ => Some(at),
        }
    }

    pub(crate) fn text(&self, unit: usize) -> Option<&str> {
        self.units.get(unit).map(|unit| &*unit.words.text)
    }

    pub(crate) fn run(&self, unit: usize) -> Range<usize> {
        let written = |unit: &&Unit| {
            let piece = &self.pieces[unit.piece];
            matches!(piece.form, Form::Lines | Form::Fixed) && piece.insets.is_empty()
        };
        if !self.units.get(unit).as_ref().is_some_and(written) {
            return unit..unit + 1;
        }
        let before = self.units[..unit].iter().rev().take_while(written).count();
        unit - before..unit + self.units[unit..].iter().take_while(written).count()
    }

    pub(crate) fn links(&self) -> impl Iterator<Item = (usize, usize)> {
        self.units.iter().enumerate().flat_map(|(unit, held)| (0..held.words.links.len()).map(move |link| (unit, link)))
    }

    fn section(&self, piece: usize) -> Range<u32> {
        let at = self.sections.partition_point(|section| section.piece <= piece).checked_sub(1);
        let level = at.map_or(u8::MAX, |at| self.sections[at].level);
        let rest = &self.sections[at.map_or(0, |at| at + 1)..];
        let next = rest.iter().find(|section| section.level <= level);
        at.map_or(1, |at| self.sections[at].line)..next.map_or(u32::MAX, |next| next.line)
    }

    pub(crate) fn heads(&self, piece: usize) -> bool {
        self.sections.binary_search_by_key(&piece, |section| section.piece).is_ok()
    }

    pub(crate) fn section_text(&self, piece: usize) -> &str {
        let lines = self.section(piece);
        let start = |line: u32| match line.checked_sub(2) {
            None => Some(0),
            Some(before) => self.source.match_indices('\n').nth(before as usize).map(|(at, _)| at + 1),
        };
        let from = start(lines.start).unwrap_or(self.source.len());
        let to = if lines.end == u32::MAX { None } else { start(lines.end) };
        self.source.get(from..to.unwrap_or(self.source.len())).unwrap_or_default().trim_end()
    }
}
