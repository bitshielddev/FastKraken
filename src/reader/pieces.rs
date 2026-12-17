use super::article::{self, Align, Anchor, Article, Block, Cutout, Fact, Kind, Note, Passage, Setting, Style, Words};
use crate::{diff_text::WIDEST_TAB, file_view::Touch, syntax::Spans, view};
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
const OVER_SECTION: f32 = 3.2;
const STEP: f32 = 2.5;
const PAD: f32 = 1.2;
const LEADING: f32 = 1.6;
const PULLED: f32 = 1.1;
const ASIDE: usize = 420;
const ACROSS: f32 = 64.;
const NARROW: f32 = 26.;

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
    Title,
    Standfirst,
    Intro,
    Kicker,
    Under,
    Tag,
    Pull,
    Name,
    Value,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Marker {
    Bullet,
    Number(u64),
    Step(u64),
    Done(bool),
    File { file: usize, status: &'static str, open: bool },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Inset {
    Quote { note: Option<Note>, nth: usize },
    List(f32),
    Panel(f32),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Seat {
    #[default]
    Main,
    Margin(usize),
    Lane { group: usize, lane: usize },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Holder {
    Cutout(Cutout),
    Evidence,
}

#[derive(Clone, Debug)]
pub(crate) struct Panel {
    pub(crate) holder: Holder,
    pub(crate) pieces: Range<usize>,
    pub(crate) depth: usize,
    pub(crate) wide: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Spread {
    Columns,
    Facts,
    Compared,
}

#[derive(Clone, Debug)]
pub(crate) struct Group {
    pub(crate) spread: Spread,
    pub(crate) lanes: usize,
    pub(crate) depth: usize,
    pub(crate) pieces: Range<usize>,
    pub(crate) needs: Needs,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Needs {
    pub(super) digits: Option<usize>,
    cells: [(usize, usize); WIDEST_TAB as usize],
}

impl Needs {
    fn of(lanes: &[Vec<Block>]) -> Self {
        let mut needs = Self::default();
        let mut texts: Vec<&str> = Vec::new();
        for block in lanes.iter().flatten() {
            match &block.kind {
                Kind::Excerpt(passage) => {
                    needs.digits = needs.digits.max(Some(passage.digits()));
                    texts.push(&passage.text);
                }
                Kind::Code { text, .. } => texts.push(text),
                _ => {}
            }
        }
        for (tab, cells) in needs.cells.iter_mut().enumerate() {
            let lines = texts.iter().flat_map(|text| text.lines()).filter(|line| !line.trim().is_empty());
            let mut lengths: Vec<usize> = lines.map(|line| view::diff_cells(line, tab + 1)).collect();
            lengths.sort_unstable();
            let most = (lengths.len() * 3).div_ceil(4).checked_sub(1).and_then(|at| lengths.get(at));
            *cells = (most.copied().unwrap_or(0), lengths.last().copied().unwrap_or(0));
        }
        needs
    }

    pub(super) fn cells(&self, tab: usize) -> (usize, usize) {
        self.cells[tab.clamp(1, self.cells.len()) - 1]
    }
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
    Opener,
    Fact,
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
    pub(crate) seat: Seat,
    pub(crate) near: f32,
    pub(crate) lead: f32,
    pub(crate) tail: f32,
    pub(crate) clear: bool,
    pub(crate) full: bool,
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
    pub(crate) panels: Vec<Panel>,
    pub(crate) groups: Vec<Group>,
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
    seat: Seat,
    lead: f32,
    full: bool,
    within: bool,
    pulled: bool,
    margins: usize,
    before: Option<(Option<Role>, f32)>,
    owed: f32,
    last: f32,
}

fn brief(blocks: &[Block]) -> Option<usize> {
    let lengths = blocks.iter().map(|block| match &block.kind {
        Kind::Paragraph(words) | Kind::Aside(words) => Some(words.text.len()),
        Kind::List { items, .. } => items.iter().map(|item| brief(&item.blocks)).sum(),
        _ => None,
    });
    lengths.sum()
}

fn broad(blocks: &[Block]) -> bool {
    blocks.iter().any(|block| match &block.kind {
        Kind::Code { .. } | Kind::Excerpt(_) | Kind::Table { .. } | Kind::Columns(_) => true,
        Kind::List { items, .. } | Kind::Steps(items) => items.iter().any(|item| broad(&item.blocks)),
        _ => false,
    })
}

fn compared(lanes: &[Vec<Block>]) -> bool {
    lanes.iter().all(|lane| lane.iter().any(|block| matches!(block.kind, Kind::Code { .. } | Kind::Excerpt(_))))
}

fn over(role: Option<Role>, form: Form, above: f32, below: f32) -> f32 {
    match role {
        Some(Role::Heading(_)) if form != Form::Rule => UNDER_HEADING.max(above / 2.),
        Some(Role::Title) => above.max(TEXT),
        Some(Role::Kicker) => TIGHT / 2.,
        Some(Role::Label | Role::Tag) => TIGHT,
        _ => above.max(below),
    }
}

impl Composer<'_> {
    fn add(&mut self, block: (Anchor, &Range<u32>), form: Form, units: Vec<(Role, Words)>, above: f32) -> usize {
        let (anchor, lines) = block;
        let (at, first) = (self.prose.pieces.len(), self.prose.units.len());
        self.prose.units.extend(units.into_iter().map(|(role, words)| Unit { role, words, piece: at }));
        let joined = |last: &Piece| last.insets.iter().zip(&self.insets).take_while(|(was, is)| was == is).count();
        let joined = self.prose.pieces.last().map_or(0, joined);
        let last = self.prose.pieces.last().map(|last| last.units.clone());
        let role = last.clone().and_then(|units| self.prose.units[units].first()).map(|unit| unit.role);
        let gap = if last.is_none() { 0. } else { over(role, form, above, self.below) };
        let near = match self.before.take_if(|_| !matches!(self.seat, Seat::Margin(_))) {
            Some((role, below)) => over(role, form, above, below),
            None => gap,
        };
        self.below = match form {
            Form::Text | Form::Lines | Form::Fixed | Form::Row { .. } | Form::Fact => 0.,
            Form::Opener => TEXT,
            Form::Code | Form::Excerpt | Form::Picture | Form::Rule => APART,
        };
        let length = self.prose.units.get(first).map_or(0, |unit| unit.words.text.len()) as f32;
        let heads = matches!(self.prose.units.get(first).map(|unit| unit.role), Some(Role::Heading(1 | 2)));
        let clear = heads || self.full || matches!(form, Form::Opener | Form::Code | Form::Excerpt | Form::Row { .. });
        match self.seat {
            Seat::Main if !clear => {
                self.last = (length / ACROSS).ceil() + above / LEADING;
                self.owed = (self.owed - self.last).max(0.);
            }
            Seat::Margin(_) => self.owed += (length / NARROW).ceil() + above / LEADING,
            Seat::Main | Seat::Lane { .. } => self.owed = 0.,
        }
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
            near,
            breaks: 1,
            seat: self.seat,
            lead: std::mem::take(&mut self.lead),
            tail: 0.,
            clear,
            full: self.full,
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
                let role = if self.pulled { Role::Pull } else { Role::Body };
                self.add(at, Form::Text, vec![(role, words.clone())], above);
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
            Kind::Set(setting, words) => self.set(block, *setting, words),
            Kind::Opener => {
                self.add(at, Form::Opener, Vec::new(), OVER_SECTION);
            }
            Kind::Facts(facts) => self.facts(block, facts),
            Kind::Columns(lanes) if self.seat != Seat::Main || lanes.len() < 2 => lanes.iter().for_each(|lane| self.blocks(lane, false)),
            Kind::Columns(lanes) => self.columns(lanes),
            Kind::Cutout(_, blocks) if self.within => self.blocks(blocks, false),
            Kind::Cutout(cutout, blocks) => self.cutout(block, *cutout, blocks, outer),
            Kind::Steps(items) => self.steps(block, items),
            Kind::Terms(terms) => {
                for term in terms {
                    let name = Words { styles: vec![(0..term.name.text.len(), Style { strong: true, ..Style::default() })], ..term.name.clone() };
                    self.add((block.anchor, &term.lines), Form::Text, vec![(Role::Body, name)], TEXT);
                    self.insets.push(Inset::List(BULLET));
                    let tight = std::mem::replace(&mut self.tight, true);
                    self.blocks(&term.blocks, false);
                    self.tight = tight;
                    self.insets.pop();
                }
            }
            Kind::Quoted(_) => {}
            Kind::Evidence(blocks) => {
                let held = (std::mem::take(&mut self.seat), std::mem::take(&mut self.pulled));
                self.panel(Holder::Evidence, true, 0.9, APART, |composer| composer.blocks(blocks, false));
                (self.seat, self.pulled) = held;
            }
        }
    }

    fn set(&mut self, block: &Block, setting: Setting, words: &Words) {
        let (role, above) = match setting {
            Setting::Title => (Role::Title, OVER_HEADING[0]),
            Setting::Standfirst => (Role::Standfirst, TEXT),
            Setting::Intro => (Role::Intro, TEXT),
            Setting::Kicker => (Role::Kicker, TEXT),
            Setting::Caption => (Role::Under, UNDER_HEADING),
            Setting::Source => (Role::Label, TEXT),
        };
        if setting == Setting::Caption {
            self.below = 0.;
        }
        let piece = self.add((block.anchor, &block.lines), Form::Text, vec![(role, words.clone())], above);
        match setting {
            Setting::Title => {
                self.name(&words.text, piece);
                self.prose.sections.push(Section { piece, level: 0, line: block.lines.start });
            }
            Setting::Caption => self.below = APART,
            _ => {}
        }
    }

    fn lanes(&mut self, spread: Spread, count: usize, needs: Needs, mut each: impl FnMut(&mut Self, usize)) {
        let (group, start, depth) = (self.prose.groups.len(), self.prose.pieces.len(), self.insets.len());
        self.prose.groups.push(Group { spread, lanes: count, depth, pieces: start..start, needs });
        for lane in 0..count {
            self.seat = Seat::Lane { group, lane };
            each(self, lane);
        }
        self.seat = Seat::Main;
        self.prose.groups[group].pieces.end = self.prose.pieces.len();
        self.below = APART * 1.2;
    }

    fn facts(&mut self, block: &Block, facts: &[Fact]) {
        let lone = self.seat == Seat::Main;
        let each = |composer: &mut Self, at: usize| {
            let fact = &facts[at];
            let units = vec![(Role::Name, fact.name.clone()), (Role::Value, fact.value.clone())];
            let above = if at == 0 { APART * 2. } else { TEXT };
            composer.add((block.anchor, &(block.lines.start + at as u32..block.lines.start + at as u32 + 1)), Form::Fact, units, above);
        };
        if lone {
            return self.lanes(Spread::Facts, facts.len(), Needs::default(), each);
        }
        (0..facts.len()).for_each(|at| each(self, at));
    }

    fn columns(&mut self, lanes: &[Vec<Block>]) {
        let spread = if compared(lanes) { Spread::Compared } else { Spread::Columns };
        let full = std::mem::replace(&mut self.full, spread == Spread::Compared);
        let needs = if spread == Spread::Compared { Needs::of(lanes) } else { Needs::default() };
        self.lanes(spread, lanes.len(), needs, |composer, lane| {
            composer.below = APART;
            composer.blocks(&lanes[lane], false);
        });
        self.full = full;
    }

    fn panel(&mut self, holder: Holder, wide: bool, pad: f32, apart: f32, fill: impl FnOnce(&mut Self)) {
        let (start, depth, full) = (self.prose.pieces.len(), self.insets.len(), self.full);
        (self.lead, self.full, self.below) = (pad, wide, self.below.max(apart));
        self.insets.push(Inset::Panel(pad));
        let tight = std::mem::take(&mut self.tight);
        fill(self);
        (self.tight, self.full, self.lead) = (tight, full, 0.);
        self.insets.pop();
        let end = self.prose.pieces.len();
        if let Some(last) = self.prose.pieces[start..].last_mut() {
            last.tail = pad;
            self.prose.panels.push(Panel { holder, pieces: start..end, depth, wide });
        }
        self.below = apart;
    }

    fn cutout(&mut self, block: &Block, cutout: Cutout, blocks: &[Block], outer: bool) {
        let room = self.owed < 1.;
        let aside = outer && room && cutout != Cutout::Example && brief(blocks).is_some_and(|length| length <= ASIDE);
        let sits = self.prose.pieces.last().is_some_and(|last| matches!(last.form, Form::Text) && last.seat == Seat::Main && last.tail == 0.);
        let sits = sits && self.prose.units.last().is_some_and(|unit| matches!(unit.role, Role::Body | Role::Intro));
        if aside && sits {
            let role = self.prose.units.last().map(|unit| unit.role);
            self.before = Some((role, self.below));
            self.seat = Seat::Margin(self.margins);
            self.margins += 1;
            self.owed = PAD * 2. / LEADING - self.last;
        }
        self.within = true;
        self.pulled = cutout == Cutout::Pull;
        let pad = if self.pulled { PULLED } else { PAD };
        self.panel(Holder::Cutout(cutout), broad(blocks), pad, APART * 1.2, |composer| {
            if let Some(title) = cutout.title() {
                let first = block.lines.start..block.lines.start + 1;
                composer.add((block.anchor, &first), Form::Text, vec![(Role::Tag, Words::plain(title))], TEXT);
            }
            composer.blocks(blocks, false);
        });
        (self.within, self.pulled) = (false, false);
        if matches!(self.seat, Seat::Margin(_)) {
            self.seat = Seat::Main;
        }
    }

    fn steps(&mut self, block: &Block, items: &[article::Item]) {
        let outside = std::mem::take(&mut self.tight);
        for (index, item) in items.iter().enumerate() {
            self.markers.push((self.insets.len(), Marker::Step(index as u64 + 1)));
            self.insets.push(Inset::List(STEP));
            if item.blocks.is_empty() {
                self.add((block.anchor, &item.lines), Form::Text, vec![(Role::Body, Words::default())], TEXT);
            }
            self.blocks(&item.blocks, false);
            self.insets.pop();
        }
        self.tight = outside;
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

    pub(super) fn outline(&self, level: u8) -> impl Iterator<Item = (usize, &str)> {
        let held = self.sections.iter().filter(move |section| section.level == level);
        held.filter_map(|section| Some((section.piece, self.text(self.pieces[section.piece].units.start)?)))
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
