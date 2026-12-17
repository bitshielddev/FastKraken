use super::{
    article::Anchor,
    brief::Format,
    flow::{self, Flow},
    chapters::Chapters,
    galley::Galley,
    look::Look,
    mark::Mark,
    page::{Page, View},
    pieces::{Marker, Prose, Role},
    places::{self, Place},
    proposal::LEAVE,
    prose::{self, Press},
    state::{Open, State},
    trail::Mode,
    walkthrough::Walkthrough,
};
use crate::{
    commands::Availability,
    diff_doc::DiffDoc,
    diff_text::Face,
    navigate::Action as Key,
    theme::{px, unzoomed, whole_px},
    view::{self, Ui},
};
use gpui::{Pixels, Point, ScrollHandle, Window, point};
use std::{
    cell::Cell,
    collections::HashMap,
    ops::Range,
    rc::Rc,
    sync::atomic::{AtomicU64, Ordering},
};

pub(super) const COLUMN: f32 = 280.;
pub(super) const TITLES: f32 = 520.;
pub(super) const SIDE: f32 = 28.;
pub(super) const BAR: f32 = 44.;
pub(super) const ABOUT: f32 = 24.;
pub(super) const END: f32 = 96.;
pub(super) const REST: f32 = 84.;
const ROOM: f32 = 960.;
const CELLS: f32 = 100.;
const ARTICLE: f32 = 84.;
const LARGER: f32 = 1.;
const TOLD: f32 = 35.;
const BESIDE: f32 = 15.5;
const APART: f32 = 2.4;
const FIGURE: f32 = 230.;
const SLIDE: f32 = 0.6;
const WIDEST: f32 = 160.;
const MARGIN: f32 = 16.;
const NUMBER: f32 = 14.;
const STEP: f32 = 3.;
static SERIAL: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Landing {
    Top,
    First,
    Change(usize),
    Place { place: Place, y: f32, mark: Mark },
    Row { row: usize, at: usize },
    Heading(u64),
    Block { anchor: Anchor, into: u32, place: Place, y: f32, mark: Mark },
    Back { top: f32, spot: Option<Spot> },
}

impl Landing {
    pub(super) fn at(place: Place, y: f32) -> Self {
        Self::Place { place, y, mark: Mark::default() }
    }

    pub(super) fn settled(self, page: &Page) -> Self {
        let Ok(doc) = page.text.as_ref().map(|sheet| &sheet.doc) else { return self };
        let moved = |place: Place, mark: Mark| {
            let place = mark.moved(doc, place);
            (place, Mark::of(doc, place))
        };
        match self {
            Self::Place { place, y, mark } => {
                let (place, mark) = moved(place, mark);
                Self::Place { place, y, mark }
            }
            Self::Block { anchor, into, place, y, mark } => {
                let (place, mark) = moved(place, mark);
                Self::Block { anchor, into, place, y, mark }
            }
            _ => self,
        }
    }
}

pub(super) type Spot = (Place, f32);
pub(super) type Rest = (u64, View, i32);

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Frame {
    pub(super) roomy: bool,
    pub(super) docked: bool,
    pub(super) width: f32,
    pub(super) number: f32,
    pub(super) gutter: f32,
    pub(super) cell: f32,
    pub(super) cells: Option<usize>,
    pub(super) measure: f32,
    pub(super) margin: f32,
    pub(super) larger: f32,
    pub(super) beyond: f32,
}

impl Frame {
    pub(super) fn fitting(window: f32, look: &Look, quiet: bool, cell: f32, face: &Face, lines: usize) -> Self {
        let roomy = window >= ROOM;
        let docked = roomy && look.column && !quiet;
        let free = window - if docked { COLUMN } else { 0. } - SIDE * 2.;
        let digits = lines.max(999).ilog10() as f32 + 1.;
        let number = if look.numbers { (digits * cell + NUMBER).round() } else { 0. };
        let gutter = number + face.marker();
        let width = free.min(gutter + MARGIN + cell * if look.wrap { CELLS } else { WIDEST }).floor().max(1.);
        let cells = look.wrap.then(|| ((width - gutter - MARGIN) / cell).floor().max(8.) as usize);
        Self { roomy, docked, width, number, gutter, cell, cells, measure: look.measure(), ..Self::default() }
    }

    fn article(window: f32, look: &Look, cell: f32) -> Self {
        let measure = look.message_measure();
        let width = (window - SIDE * 2.).min(measure.max(cell * ARTICLE) + MARGIN).floor().max(1.);
        Self { roomy: window >= ROOM, width, cell, measure, ..Self::default() }
    }

    fn telling(window: f32, look: &Look, cell: f32, designed: bool) -> Self {
        let body = look.body().size + LARGER;
        let measure = (body * TOLD).round();
        let free = (window - SIDE * 2. - MARGIN).max(1.);
        let sides = (measure + body * (BESIDE + APART)).round();
        let margin = if designed && free >= sides { (body * BESIDE).round() } else { 0. };
        let wide = if margin > 0. { sides } else { free.min(measure * if designed { 1.3 } else { 1.15 }) };
        let width = (wide + MARGIN).floor();
        let beyond = if designed { ((window - SIDE * 2. - width) / 2.).min(cell * FIGURE - wide).max(0.).floor() } else { 0. };
        Self { roomy: window >= ROOM, width, cell, measure: measure.min(wide), margin, larger: LARGER, beyond, ..Self::default() }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Laid {
    serial: u64,
    view: View,
    written: bool,
    cells: Option<usize>,
    tab: usize,
    line: f32,
}

#[derive(Clone, Copy, Debug)]
struct Crossing {
    from: View,
    top: f32,
    landed: f32,
}

#[derive(Default)]
pub(super) struct Reading {
    pub(super) frame: Frame,
    pub(super) scroll: ScrollHandle,
    pub(super) pan: ScrollHandle,
    pub(super) head: Rc<Cell<f32>>,
    pub(super) steered: Rc<Cell<bool>>,
    pub(super) flow: Flow,
    pub(super) widest: usize,
    pub(super) stops: Vec<usize>,
    pub(super) landing: Option<Landing>,
    pub(super) sight: flow::View,
    pub(super) galley: Galley,
    pub(super) origin: Rc<Cell<Point<Pixels>>>,
    pub(super) link: Option<(usize, usize)>,
    pub(super) slides: HashMap<usize, ScrollHandle>,
    pace: f32,
    rows: usize,
    stacked: Option<u64>,
    serial: u64,
    laid: Option<Laid>,
    jumped: Option<usize>,
    drawn: bool,
    crossed: Option<Crossing>,
}

impl Reading {
    pub(super) fn renew(&mut self, landing: Landing) {
        self.serial = SERIAL.fetch_add(1, Ordering::Relaxed);
        self.jumped = None;
        self.crossed = None;
        self.link = None;
        self.pan = ScrollHandle::new();
        self.slides.clear();
        self.aim(landing);
    }

    pub(super) fn aim(&mut self, landing: Landing) {
        self.steered.set(false);
        self.drawn = false;
        self.landing = Some(landing);
    }

    pub(super) fn top(&self) -> f32 {
        -f32::from(self.scroll.offset().y)
    }

    pub(super) fn set_top(&self, top: f32) {
        self.scroll.set_offset(point(Pixels::ZERO, Pixels::from(-top)));
    }

    pub(super) fn rest(&self) -> Option<Rest> {
        self.laid.filter(|_| self.landing.is_none()).map(|laid| (laid.serial, laid.view, self.top() as i32))
    }

    pub(super) fn rows(&self) -> usize {
        self.rows
    }

    pub(super) fn seen(&self) -> Range<usize> {
        self.sight.seen(self.rows)
    }

    pub(super) fn change(&self) -> Option<usize> {
        flow::current(&self.stops, self.jumped, &self.seen())
    }

    pub(super) fn step(&self, forward: bool) -> Option<usize> {
        flow::step(&self.stops, self.change(), &self.seen(), forward)
    }

    pub(super) fn slide(&self, prose: &Prose, piece: usize) -> f32 {
        let handle = self.galley.slid(prose, piece).and_then(|(grid, _)| self.slides.get(&grid));
        handle.map_or(0., |handle| f32::from(handle.offset().x))
    }

    fn slide_to(&mut self, prose: &Prose, unit: usize) {
        let Some(piece) = prose.units.get(unit).map(|unit| unit.piece) else { return };
        let Some(((grid, room), laid)) = self.galley.slid(prose, piece).zip(self.galley.laid(piece)) else { return };
        let Some(column) = laid.columns.get(unit - prose.pieces[piece].units.start) else { return };
        let handle = self.slides.entry(grid).or_default();
        let (start, end) = (column.x - laid.left, column.x - laid.left + column.width);
        let seen = -f32::from(handle.offset().x);
        if start < seen || end > seen + room {
            let wanted = (start - (room - column.width).max(0.) / 2.).clamp(0., laid.width - room);
            handle.set_offset(point(Pixels::from(-wanted), Pixels::ZERO));
        }
    }

    fn land(&mut self, doc: Option<&DiffDoc>, named: Option<Place>, landing: Landing) -> f32 {
        let sight = self.sight;
        let placed = |visual: Option<usize>, y: f32| visual.map_or(0., |visual| sight.placed(visual, y));
        match landing {
            Landing::Top => 0.,
            Landing::Back { top, .. } => top,
            Landing::Row { row, at } => {
                self.jumped = None;
                self.flow.visual(row, at).map_or(0., |visual| sight.centred(visual))
            }
            Landing::First => {
                self.jumped = (!self.stops.is_empty()).then_some(0);
                self.stops.first().map_or(0., |&stop| sight.centred(stop))
            }
            Landing::Change(index) => {
                self.jumped = Some(index);
                self.stops.get(index).map_or(0., |&stop| sight.centred(stop))
            }
            Landing::Place { place, y, .. } | Landing::Block { place, y, .. } => {
                let row = doc.and_then(|doc| places::row_of(doc, place));
                placed(row.and_then(|row| self.flow.first(row)), y)
            }
            Landing::Heading(_) => {
                let row = doc.zip(named).and_then(|(doc, place)| places::row_of(doc, place));
                placed(row.and_then(|row| self.flow.first(row)), under_bar())
            }
        }
    }

    fn alight(&mut self, cast: &Cast, landing: Landing) -> f32 {
        let (sight, prose) = (self.sight, cast.prose);
        let line_of = |place: Place| cast.doc.map_or(Some(place.line), |doc| places::row_of(doc, place).map(|row| row as u32 + 1));
        let changed = |index: usize| cast.changes.get(index).and_then(|change| places::start_of(cast.doc?, *change)).map(|row| row as u32 + 1);
        let mut reach = |line: Option<u32>| {
            let piece = prose.piece_at(line?)?;
            self.galley.around(prose, piece, sight.height, &cast.press);
            self.galley.line_y(prose, line?).map(|y| y as usize)
        };
        match landing {
            Landing::Top => 0.,
            Landing::Back { top, .. } => top,
            Landing::First => {
                let y = reach(changed(0));
                self.jumped = y.map(|_| 0);
                y.map_or(0., |y| sight.centred(y))
            }
            Landing::Change(index) => {
                let y = reach(changed(index));
                self.jumped = Some(index);
                y.map_or(0., |y| sight.centred(y))
            }
            Landing::Place { place, y, .. } => reach(line_of(place)).map_or(0., |line| sight.placed(line, y)),
            Landing::Block { anchor, into, place, y, .. } => {
                reach(prose.line_of(anchor, into).or_else(|| line_of(place))).map_or(0., |line| sight.placed(line, y))
            }
            Landing::Heading(print) => {
                let line = prose.named(print).map(|piece| prose.pieces[piece].lines.start);
                reach(line).map_or(0., |line| sight.placed(line, under_bar()))
            }
            Landing::Row { row, at } => {
                self.jumped = None;
                let Some(unit) = prose.units.get(row) else { return 0. };
                self.galley.around(prose, unit.piece, sight.height, &cast.press);
                self.slide_to(prose, row);
                self.galley.place(prose, row, at).map_or(0., |(y, _)| sight.centred(y as usize))
            }
        }
    }

    fn cast(&mut self, cast: &Cast, scale: super::galley::Scale, reading: bool) -> Option<f32> {
        let y = self.top() - self.sight.head;
        let resized = self.galley.holds(self.serial) && self.galley.scale() != scale;
        let seen = |piece: &usize| (y..y + self.sight.height).contains(&self.galley.top(*piece));
        let held = (resized && reading).then(|| match cast.claim.filter(seen) {
            Some(piece) => (piece, 0., y - self.galley.top(piece)),
            None => {
                let piece = self.galley.at(cast.prose, y);
                (piece, (y - self.galley.top(piece)) / self.galley.tall(piece).max(1.), 0.)
            }
        });
        self.galley.renew(cast.prose, self.serial, scale);
        if let (true, Some(Landing::Back { spot: Some((place, y)), .. })) = (resized, self.landing) {
            self.landing = Some(Landing::at(place, y));
        }
        let (piece, part, rest) = held?;
        self.galley.around(cast.prose, piece, self.sight.height.max(1.), &cast.press);
        Some(self.galley.top(piece) + part * self.galley.tall(piece) + rest)
    }

    fn spread(&mut self, cast: &Cast, top: f32, ended: bool) -> f32 {
        let (sight, before) = (self.sight, self.galley.height());
        let over = |galley: &mut Galley, top: f32| top + galley.show(cast.prose, top - sight.head - prose::SPARE, sight.height + prose::SPARE * 2., &cast.press);
        let mut now = over(&mut self.galley, top);
        let mut whole = before;
        while ended && self.galley.height() != whole {
            whole = self.galley.height();
            now = (sight.head + whole + cast.after - sight.height).max(0.);
            over(&mut self.galley, now);
        }
        if self.stacked != Some(self.galley.turns()) {
            self.stops.clear();
            for row in cast.doc.map(|doc| places::starts(doc, cast.changes)).unwrap_or_default() {
                let y = self.galley.line_y(cast.prose, row as u32 + 1).unwrap_or(0.) as usize;
                self.stops.push(y.max(self.stops.last().copied().unwrap_or(0)));
            }
            self.stacked = Some(self.galley.turns());
        }
        self.rows = self.galley.height() as usize;
        let seen = now - sight.head;
        for piece in self.galley.within(seen - prose::SPARE, seen + sight.height + prose::SPARE) {
            if let Some((grid, _)) = self.galley.slid(cast.prose, piece) {
                self.slides.entry(grid).or_default();
            }
        }
        now
    }
}

struct Cast<'a> {
    prose: &'a Prose,
    press: Press<'a>,
    doc: Option<&'a DiffDoc>,
    changes: &'a [Place],
    after: f32,
    claim: Option<usize>,
}

fn headed(page: &Page, print: u64) -> Option<Place> {
    let prose = page.prose.as_ref()?;
    Some(Place::at(prose.pieces[prose.named(print)?].lines.start, page.file.status == "Deleted"))
}

pub(super) fn under_bar() -> f32 {
    f32::from(px(BAR + ABOUT + 8.))
}

fn doc(page: &Page, view: View) -> Option<&DiffDoc> {
    let sheet = page.sheet(view).ok()?;
    (matches!(view, View::File | View::Diff) && sheet.said.is_none() && sheet.image.is_none() && !sheet.doc.lines.is_empty()).then_some(&sheet.doc)
}

fn document<'a>(
    exact: Option<&'a Prose>,
    mode: Mode,
    page: Option<&'a Page>,
    chapters: (&'a Chapters, Option<&'a Prose>),
    shown: View,
) -> Option<(&'a Prose, Option<&'a DiffDoc>)> {
    match mode {
        _ if exact.is_some() => Some((exact?, None)),
        Mode::Files => page.and_then(|page| Some((page.prose(shown)?, Some(&page.text.as_ref().ok()?.doc)))),
        Mode::Chapters if chapters.1.is_some() => Some((chapters.1?, None)),
        Mode::Chapters => chapters.0.held.as_ref().map(|chapter| (&chapter.prose, None)),
    }
}

fn place_at(doc: Option<&DiffDoc>, line: u32) -> Option<Place> {
    doc.map_or(Some(Place::at(line, false)), |doc| places::place_of(doc, line as usize - 1))
}

fn told(telling: bool, walkthrough: &Option<Box<Walkthrough>>) -> Option<&Prose> {
    walkthrough.as_ref().filter(|_| telling).map(|told| &told.prose)
}

impl Open {
    pub(super) fn lines(&self) -> Option<&DiffDoc> {
        self.beneath().filter(|_| self.proposing().is_none())
    }

    fn beneath(&self) -> Option<&DiffDoc> {
        doc(self.page.as_ref().filter(|_| self.mode == Mode::Files)?, self.shown())
    }

    pub(super) fn partial(&self) -> bool {
        let written = self.lines().is_some() || self.prose().is_some();
        written && self.proposing().is_none() && self.page.as_ref().and_then(|page| page.sheet(self.shown()).ok()).is_some_and(|sheet| sheet.partial)
    }

    fn document(&self) -> Option<(&Prose, Option<&DiffDoc>)> {
        let exact = self.proposing().and_then(|proposal| proposal.exact.as_ref());
        document(exact, self.mode, self.page.as_ref(), (&self.chapters, told(self.telling, &self.walkthrough)), self.shown())
    }

    pub(super) fn goes_on(&self) -> bool {
        self.partial() || self.prose().is_some_and(|prose| prose.cut)
    }

    fn after(&self) -> f32 {
        f32::from(px(END + if self.goes_on() { REST } else { 0. }))
    }

    pub(super) fn marked(&self, look: &Look) -> Vec<f32> {
        if !look.marks && self.shown() != View::Diff {
            return Vec::new();
        }
        let sight = self.text.sight;
        let whole = (sight.head + self.text.rows() as f32 * sight.line + self.after()).max(1.);
        let gap = crate::diff_options::MARK_GAP * whole / sight.line.max(1.);
        flow::spaced(&self.text.stops, gap).into_iter().map(|stop| (sight.head + stop as f32 * sight.line) / whole).collect()
    }
}

fn lines_of(page: &Page) -> usize {
    let docs = [&page.text, &page.diff].into_iter().filter_map(|sheet| sheet.as_ref().ok());
    let numbers = docs.filter_map(|sheet| sheet.doc.lines.iter().rev().find_map(|line| line.new.max(line.old)));
    numbers.max().unwrap_or(0) as usize
}

pub(crate) fn arrange(ui: &mut Ui, window: &Window) {
    if !super::showing(ui) {
        return;
    }
    let State { open, look, quiet, contents, .. } = &mut ui.reader;
    let Some(open) = open.as_mut() else { return };
    let face = look.face(&ui.diff_text.face);
    let cell = unzoomed(view::diff_shaped(window, &face, "0").width).max(1.);
    let size = window.viewport_size();
    let lines = open.page.as_ref().map_or(0, lines_of);
    open.text.frame = match open.mode {
        _ if open.proposing().is_some() => Frame::article(unzoomed(size.width), look, cell),
        Mode::Files => Frame::fitting(unzoomed(size.width), look, *quiet, cell, &face, lines),
        Mode::Chapters if open.tells() => {
            let designed = open.walkthrough.as_ref().is_some_and(|told| told.format == Format::Html);
            Frame::telling(unzoomed(size.width), look, cell, designed)
        }
        Mode::Chapters => Frame::article(unzoomed(size.width), look, cell),
    };
    if open.text.frame.docked {
        *contents = false;
    }
    if open.proposing().is_some() && !open.exact() {
        return;
    }
    let (shown, after, waiting) = (open.shown(), open.after(), open.reading);
    let Open { page, text, mode, chapters, proposal, walkthrough, telling, .. } = open;
    let exact = proposal.as_ref().and_then(|proposal| proposal.exact.as_ref());
    let claim = walkthrough.as_ref().filter(|_| *telling && *mode == Mode::Chapters && exact.is_none()).and_then(|told| told.claim());
    let told = told(*telling, walkthrough);
    let page = page.as_ref().filter(|_| *mode == Mode::Files && exact.is_none());
    let there = exact.is_some() || page.is_some() || (*mode == Mode::Chapters && (told.is_some() || chapters.held.is_some()));
    let doc = page.and_then(|page| doc(page, shown));
    let changes = page.map_or(&[][..], |page| page.changes.as_slice());
    let cast = document(exact, *mode, page, (chapters, told), shown).map(|(prose, doc)| {
        let scale = prose::scale(look, &face, &text.frame, MARGIN);
        (Cast { prose, press: Press::new(window, &face, scale), doc, changes, after, claim }, scale)
    });
    text.pace = f32::from(if cast.is_some() { px(look.body().line) } else { whole_px(face.line()) });
    let line = if cast.is_some() { 1. } else { text.pace };
    let before = text.sight;
    let drawn = f32::from(text.scroll.bounds().size.height);
    let height = if drawn > 0. { drawn } else { f32::from(size.height - px(crate::theme::TOOLBAR * 2.)) };
    let head = text.head.get();
    let mut top = text.top();
    let laid = Laid { serial: text.serial, view: shown, written: doc.is_some() || cast.is_some(), cells: text.frame.cells, tab: face.tab, line };
    let reading = top > before.head && before.line > 0.;
    let stuck = before.line > 0. && top > before.head - f32::from(px(BAR));
    let mut anchor = None;
    if text.laid != Some(laid) {
        let same = text.laid.is_some_and(|was| was.serial == laid.serial && was.view == laid.view);
        if let Some(doc) = doc.filter(|_| same && reading) {
            let rows = (top - before.head) / before.line;
            anchor = text.flow.at(rows as usize).map(|(row, part)| (row, text.flow.piece(doc, row, part).start, rows.fract()));
        }
        text.flow = doc.map(|doc| Flow::new(doc, text.frame.cells, face.tab)).unwrap_or_default();
        let cells = |doc: &DiffDoc| {
            let code = doc.lines.iter().filter(|line| line.kind.is_code()).map(|line| doc.code(line));
            code.map(|code| view::diff_cells(code, face.tab)).max().unwrap_or(0)
        };
        text.widest = doc.filter(|_| text.frame.cells.is_none()).map_or(0, cells);
        let rows = doc.map(|doc| places::starts(doc, changes));
        text.stops = rows.unwrap_or_default().into_iter().filter_map(|row| text.flow.first(row)).collect();
        text.rows = text.flow.rows();
        text.stacked = None;
        text.laid = Some(laid);
    }
    let same = text.sight.line == line;
    let moved = cast.as_ref().and_then(|(cast, scale)| text.cast(cast, *scale, same && reading));
    text.sight = flow::View { top, head, line, height };
    let shift = head - before.head;
    if let Some((row, offset, rest)) = anchor {
        top = head + (text.flow.visual(row, offset).unwrap_or(0) as f32 + rest) * line;
        text.set_top(top);
    } else if let Some(y) = moved {
        top = head + y;
        text.set_top(top);
    } else if shift != 0. && stuck {
        top = (top + shift).max(0.);
        text.set_top(top);
    }
    if text.steered.take() {
        text.landing = None;
    }
    if let Some(landing) = text.landing {
        let landed = top;
        top = match (&cast, landing) {
            (Some((cast, _)), landing) => text.alight(cast, landing),
            (None, landing) => {
                let named = if let Landing::Heading(print) = landing { page.and_then(|page| headed(page, print)) } else { None };
                text.land(doc, named, landing)
            }
        };
        text.set_top(top);
        if !there && !waiting {
            text.landing = None;
            text.jumped = None;
        } else if there && text.drawn && head == before.head && height == before.height {
            text.landing = None;
            if let Some(crossed) = text.crossed.as_mut().filter(|crossed| crossed.landed.is_nan()) {
                crossed.landed = landed;
            }
        }
    }
    if let Some((cast, _)) = &cast {
        let most = f32::from(text.scroll.max_offset().height);
        let ended = text.landing.is_none() && top > 0. && most > 0. && top >= most - 1. && head == before.head;
        let now = text.spread(cast, top, ended);
        if now != top {
            top = now;
            text.set_top(top);
        }
    }
    text.drawn = there;
    text.sight.top = top;
}

pub(super) fn spot(reader: &State) -> Option<Spot> {
    let open = reader.open.as_ref()?;
    let text = &open.text;
    let written = open.document();
    let doc = match written {
        Some((_, doc)) => doc,
        None => Some(open.beneath()?),
    };
    let start = |piece: usize| Some(written?.0.pieces.get(piece)?.lines.start);
    let changed = |index: usize| Some((*open.page.as_ref()?.changes.get(index)?, (text.sight.height - text.sight.line).max(0.) / 2.));
    match text.landing {
        Some(Landing::Place { place, y, .. } | Landing::Block { place, y, .. }) => return Some((place, y)),
        Some(Landing::Heading(print)) => {
            return Some((headed(open.page.as_ref()?, print)?, under_bar()));
        }
        Some(Landing::Row { row, .. }) if written.is_some() => {
            return Some((place_at(doc, start(written?.0.units.get(row)?.piece)?)?, text.sight.height / 2.));
        }
        Some(Landing::Back { spot, .. }) => return spot,
        Some(Landing::Row { row, .. }) => return Some((places::place_of(doc?, row)?, text.sight.height / 2.)),
        Some(Landing::Top) => return None,
        Some(Landing::First) => return changed(0),
        Some(Landing::Change(index)) => return changed(index),
        None => {}
    }
    let current = text.laid.is_some_and(|laid| laid.serial == text.serial && laid.view == open.shown());
    if !current || (text.top() <= 0. && text.jumped.is_none()) {
        return None;
    }
    let sight = flow::View { top: text.top(), ..text.sight };
    let seen = sight.seen(text.rows());
    if let Some((prose, doc)) = written {
        return passage(open, prose, doc, &seen, &sight);
    }
    let jumped = text.jumped.and_then(|index| text.stops.get(index)).filter(|stop| seen.contains(stop));
    let within = text.stops.iter().find(|stop| seen.contains(stop));
    let visual = *jumped.or(within).unwrap_or(&(seen.start + seen.len() * 2 / 5));
    let (row, _) = text.flow.at(visual.min(text.flow.rows().checked_sub(1)?))?;
    Some((places::place_of(doc?, row)?, sight.y(text.flow.first(row)?)))
}

fn passage(open: &Open, prose: &Prose, doc: Option<&DiffDoc>, seen: &Range<usize>, sight: &flow::View) -> Option<Spot> {
    let text = &open.text;
    let jumped = text.jumped.filter(|&index| text.stops.get(index).is_some_and(|stop| seen.contains(stop)));
    let within = text.stops.partition_point(|stop| *stop < seen.start);
    let within = Some(within).filter(|&index| text.stops.get(index).is_some_and(|stop| seen.contains(stop)));
    if let Some(index) = jumped.or(within) {
        return Some((*open.page.as_ref()?.changes.get(index)?, sight.y(text.stops[index])));
    }
    let line = text.galley.line_at(prose, (seen.start + seen.len() * 2 / 5) as f32)?;
    let y = text.galley.line_y(prose, line)?;
    Some((place_at(doc, line)?, sight.y(y as usize)))
}

fn anchored(open: &Open, (place, y): Spot) -> Landing {
    let text = open.page.as_ref().filter(|_| open.mode == Mode::Files && !open.exact()).and_then(|page| page.text.as_ref().ok()).map(|sheet| &sheet.doc);
    let mark = text.map(|doc| Mark::of(doc, place)).unwrap_or_default();
    let block = || {
        let (prose, doc) = open.document()?;
        let line = doc.map_or(Some(place.line), |doc| places::row_of(doc, place).map(|row| row as u32 + 1))?;
        prose.anchor_at(line)
    };
    match block() {
        Some((anchor, into)) => Landing::Block { anchor, into, place, y, mark },
        None => Landing::Place { place, y, mark },
    }
}

pub(super) fn kept(reader: &State) -> Landing {
    let Some(open) = reader.open.as_ref() else { return Landing::Top };
    match (open.text.landing, spot(reader)) {
        (Some(landing), _) => landing,
        (None, Some(spot)) => anchored(open, spot),
        (None, None) => Landing::Back { top: open.text.top(), spot: None },
    }
}

pub(super) fn promised(reader: &State) -> Landing {
    let landing = kept(reader);
    match (landing, reader.open.as_ref(), spot(reader)) {
        (Landing::First | Landing::Change(_) | Landing::Row { .. } | Landing::Heading(_), Some(open), Some(spot)) => anchored(open, spot),
        _ => landing,
    }
}

pub(super) fn entry(open: &Open, file: usize) -> Option<Landing> {
    let prose = open.prose()?;
    let owns = |piece: &super::pieces::Piece| piece.markers.iter().any(|(_, marker)| matches!(marker, Marker::File { file: held, .. } if *held == file));
    stay(open, prose.pieces.iter().position(owns)?)
}

pub(super) fn headed_by(piece: &super::pieces::Piece) -> Landing {
    let place = Place::at(piece.lines.start, false);
    Landing::Block { anchor: piece.anchor, into: 0, place, y: under_bar(), mark: Mark::default() }
}

pub(super) fn stay(open: &Open, index: usize) -> Option<Landing> {
    let prose = open.prose()?;
    let y = open.text.sight.head + open.text.galley.top(index).trunc() - open.text.top();
    Some(anchored(open, (Place::at(prose.pieces[index].lines.start, false), y)))
}

pub(super) fn cross(ui: &mut Ui, view: View) {
    let spot = spot(&ui.reader);
    let Some(open) = ui.reader.open.as_mut().filter(|open| open.mode == Mode::Files) else { return };
    let from = open.shown();
    open.choose(view);
    let view = open.shown();
    if from == view {
        return;
    }
    let text = &mut open.text;
    let top = text.top();
    text.pan = ScrollHandle::new();
    let leaving = match text.landing {
        None => Some(top),
        Some(Landing::Back { top, .. }) => Some(top),
        Some(_) => None,
    };
    let back = text.crossed.filter(|crossed| {
        crossed.from == view && if text.landing.is_some() { crossed.landed.is_nan() } else { (crossed.landed - top).abs() < 1. }
    });
    text.aim(match (text.landing, back, spot) {
        (Some(landing @ (Landing::First | Landing::Change(_) | Landing::Heading(_) | Landing::Block { .. })), ..) => landing,
        (_, Some(crossed), _) => Landing::Back { top: crossed.top, spot },
        (_, _, Some((place, y))) => Landing::at(place, y),
        (_, _, None) => Landing::Top,
    });
    text.crossed = leaving.map(|top| Crossing { from, top, landed: f32::NAN });
}

pub(crate) fn change_offered(ui: &Ui, forward: bool) -> Availability {
    let Some(open) = ui.reader.open.as_ref() else { return Availability::Hidden };
    let refused = match open.text.step(forward) {
        _ if open.proposing().is_some() => Some(LEAVE),
        _ if open.mode == Mode::Chapters => Some("Changes are stepped through in Files"),
        Some(_) => None,
        None if open.text.stops.is_empty() => Some("No changes are marked in this file"),
        None if forward => Some("This is the last change in this file"),
        None => Some("This is the first change in this file"),
    };
    Availability::unless(refused.map(str::to_owned))
}

pub(crate) fn step_change(ui: &mut Ui, forward: bool) {
    let Some(open) = ui.reader.open.as_mut() else { return };
    if let Some(index) = open.text.step(forward) {
        if open.text.landing.is_some() {
            open.text.crossed = None;
        }
        open.text.aim(Landing::Change(index));
    }
}

pub(super) fn scroll(open: &mut Open, action: Key) {
    let text = &mut open.text;
    text.landing = None;
    let (top, sight) = (text.top(), text.sight);
    let most = f32::from(text.scroll.max_offset().height);
    let wanted = match action {
        Key::Step(by) => top + by as f32 * STEP * text.pace,
        Key::Page(by) => top + by as f32 * (sight.height - f32::from(px(BAR + ABOUT)) - text.pace).max(text.pace),
        Key::Home | Key::First => 0.,
        _ => most,
    };
    text.set_top(wanted.clamp(0., most));
}

pub(crate) fn scroll_to(ui: &Ui, part: f32) {
    if let Some(text) = ui.reader.open.as_ref().map(|open| &open.text) {
        text.set_top(part * f32::from(text.scroll.max_offset().height));
    }
}

pub(crate) fn image(ui: &Ui) -> Option<crate::image_diff::Request> {
    let open = ui.reader.open.as_ref().filter(|open| super::showing(ui) && open.mode == Mode::Files && open.proposing().is_none())?;
    open.page.as_ref()?.image(open.shown()).cloned()
}

pub(crate) fn text_shown(ui: &Ui) -> bool {
    super::showing(ui) && (lines(ui).is_some() || prose(ui).is_some())
}

pub(crate) fn prose(ui: &Ui) -> Option<&Prose> {
    ui.reader.open.as_ref()?.prose()
}

pub(crate) fn code_at(ui: &Ui, unit: usize) -> Option<&str> {
    prose(ui)?.text(unit)
}

pub(crate) fn run(ui: &Ui, unit: usize) -> Range<usize> {
    prose(ui).map_or(unit..unit + 1, |prose| prose.run(unit))
}

pub(crate) fn verbatim(ui: &Ui, unit: usize) -> bool {
    prose(ui).and_then(|prose| prose.units.get(unit)).is_some_and(|unit| matches!(unit.role, Role::Code | Role::Raw | Role::Fixed))
}

pub(crate) fn breaks(ui: &Ui, unit: usize) -> usize {
    prose(ui).and_then(|prose| prose.pieces.get(prose.units.get(unit)?.piece)).map_or(1, |piece| piece.breaks)
}

fn table(open: &Open) -> Option<(usize, f32, f32)> {
    let (prose, text) = (open.prose()?, &open.text);
    let from = text.top() - text.sight.head;
    let held = text.link.and_then(|(unit, _)| prose.units.get(unit)).map(|unit| unit.piece);
    let mut seen = held.into_iter().chain(text.galley.within(from, from + text.sight.height));
    seen.find_map(|piece| {
        let (grid, room) = text.galley.slid(prose, piece)?;
        Some((grid, room, text.galley.laid(piece)?.width))
    })
}

pub(crate) fn slides(ui: &Ui) -> bool {
    let Some(open) = ui.reader.open.as_ref() else { return false };
    if open.lines().is_some() { open.text.frame.cells.is_none() && f32::from(open.text.pan.max_offset().width) > 0. } else { table(open).is_some() }
}

pub(crate) fn slide(ui: &mut Ui, right: bool) {
    let Some(open) = ui.reader.open.as_mut() else { return };
    let table = if open.lines().is_some() { None } else { table(open) };
    let (handle, room, most) = match table {
        Some((grid, room, width)) => (open.text.slides.entry(grid).or_default().clone(), room, width - room),
        None if open.lines().is_some() => {
            let pan = open.text.pan.clone();
            let (room, most) = (f32::from(pan.bounds().size.width), f32::from(pan.max_offset().width));
            (pan, room, most)
        }
        None => return,
    };
    let by = if right { room * SLIDE } else { -room * SLIDE };
    let wanted = (by - f32::from(handle.offset().x)).clamp(0., most.max(0.));
    handle.set_offset(point(Pixels::from(-wanted), handle.offset().y));
}

pub(crate) fn units(ui: &Ui) -> usize {
    prose(ui).map_or(0, |prose| prose.units.len())
}

pub(crate) fn lines(ui: &Ui) -> Option<&DiffDoc> {
    ui.reader.open.as_ref()?.lines()
}

pub(crate) fn text_key(ui: &Ui) -> Option<u64> {
    let open = ui.reader.open.as_ref()?;
    let view = match open.prose() {
        Some(_) => 2,
        None => open.lines().map(|_| u64::from(open.shown() == View::Diff))?,
    };
    Some(open.text.serial * 3 + view)
}

pub(crate) fn line_at(ui: &Ui, visual: usize) -> Option<(usize, usize)> {
    ui.reader.open.as_ref()?.text.flow.at(visual)
}

pub(crate) fn piece(ui: &Ui, row: usize, part: usize) -> Range<usize> {
    match ui.reader.open.as_ref().and_then(|open| Some((open, open.lines()?))) {
        Some((open, doc)) => open.text.flow.piece(doc, row, part),
        None => 0..0,
    }
}

pub(crate) fn hang(ui: &Ui, row: usize, part: usize) -> Pixels {
    ui.reader.open.as_ref().map_or(Pixels::ZERO, |open| px(open.text.flow.hang(row, part) as f32 * open.text.frame.cell))
}

pub(super) fn reading_piece(open: &Open) -> usize {
    let (text, Some(prose)) = (&open.text, open.prose()) else { return 0 };
    text.galley.at(prose, (text.top() - text.sight.head).max(0.) + if text.top() > text.sight.head { under_bar() } else { 0. })
}

pub(super) fn seen_at(open: &Open, row: usize, at: usize) -> bool {
    let text = &open.text;
    let sight = flow::View { top: text.top(), ..text.sight };
    if let Some(prose) = open.prose() {
        let placed = text.galley.place(prose, row, at).map(|(y, line)| (sight.head + y - sight.top, line));
        return placed.is_some_and(|(y, line)| y >= f32::from(px(BAR + ABOUT)) && y + line <= sight.height);
    }
    let y = text.flow.visual(row, at).map(|visual| sight.y(visual));
    y.is_some_and(|y| y >= f32::from(px(BAR + ABOUT)) && y + sight.line <= sight.height)
}

pub(crate) fn in_view(ui: &Ui, row: usize, at: usize) -> bool {
    ui.reader.open.as_ref().is_some_and(|open| seen_at(open, row, at))
}

pub(crate) fn from_view(ui: &Ui, row: usize, at: usize) -> bool {
    let Some((open, text)) = ui.reader.open.as_ref().map(|open| (open, &open.text)) else { return false };
    if let Some(prose) = open.prose() {
        let top = prose.units.get(row).map(|unit| text.galley.top(unit.piece));
        let y = text.galley.place(prose, row, at).map(|(y, _)| y).or(top);
        return y.is_some_and(|y| y as usize >= text.seen().start);
    }
    text.flow.visual(row, at).is_some_and(|visual| visual >= text.seen().start)
}

pub(super) fn uncover(open: &mut Open, unit: usize) {
    let shown = open.shown();
    let Open { page, text, mode, chapters, proposal, walkthrough, telling, .. } = open;
    let exact = proposal.as_ref().and_then(|proposal| proposal.exact.as_ref());
    if let Some((prose, _)) = document(exact, *mode, page.as_ref(), (chapters, told(*telling, walkthrough)), shown) {
        text.slide_to(prose, unit);
    }
}

pub(crate) fn reveal(ui: &mut Ui, row: usize, range: Range<usize>) {
    let within = in_view(ui, row, range.start);
    let tab = face(ui).tab.max(1);
    let Some(open) = ui.reader.open.as_mut() else { return };
    if !within || open.text.landing.is_some() {
        open.text.aim(Landing::Row { row, at: range.start });
    }
    uncover(open, row);
    if open.text.frame.cells.is_some() {
        return;
    }
    let Some(code) = open.lines().and_then(|doc| Some(doc.code(doc.lines.get(row)?))) else { return };
    let across = |offset: usize| open.text.frame.cell * view::diff_cells(code.get(..offset).unwrap_or(code), tab) as f32;
    let (pan, offset) = (&open.text.pan, open.text.pan.offset());
    let width = unzoomed(pan.bounds().size.width);
    let wanted = crate::find::across(-unzoomed(offset.x), width, across(range.start), across(range.end));
    if let Some(wanted) = wanted.filter(|_| width > 0.) {
        pan.set_offset(point(px(-wanted), offset.y));
    }
}

pub(crate) fn track(ui: &Ui) -> Option<(ScrollHandle, Pixels, usize)> {
    let text = &ui.reader.open.as_ref()?.text;
    Some((text.scroll.clone(), Pixels::from(text.head.get()), text.flow.rows()))
}

pub(crate) fn face(ui: &Ui) -> Face {
    ui.reader.look.face(&ui.diff_text.face)
}
