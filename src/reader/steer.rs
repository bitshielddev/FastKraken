use super::{
    flow::{self, Flow},
    look::Look,
    page::{Page, View},
    places::{self, Place},
    state::{Open, State},
};
use crate::{
    commands::Availability,
    diff_doc::DiffDoc,
    diff_text::Face,
    navigate::Action as Key,
    theme::{px, unzoomed, whole_px},
    view::{self, Ui},
};
use gpui::{Pixels, ScrollHandle, Window, point};
use std::{
    cell::Cell,
    ops::Range,
    rc::Rc,
    sync::atomic::{AtomicU64, Ordering},
};

pub(super) const COLUMN: f32 = 280.;
pub(super) const SIDE: f32 = 28.;
pub(super) const BAR: f32 = 44.;
pub(super) const ABOUT: f32 = 24.;
pub(super) const END: f32 = 96.;
pub(super) const REST: f32 = 84.;
const ROOM: f32 = 960.;
const CELLS: f32 = 100.;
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
    Place { place: Place, y: f32 },
    Row { row: usize, at: usize },
    Back { top: f32, spot: Option<Spot> },
}

pub(super) type Spot = (Place, f32);

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Frame {
    pub(super) roomy: bool,
    pub(super) docked: bool,
    pub(super) width: f32,
    pub(super) number: f32,
    pub(super) gutter: f32,
    pub(super) cell: f32,
    pub(super) cells: Option<usize>,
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
        Self { roomy, docked, width, number, gutter, cell, cells }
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
        self.pan = ScrollHandle::new();
        self.aim(landing);
    }

    pub(super) fn aim(&mut self, landing: Landing) {
        self.steered.set(false);
        self.drawn = false;
        self.landing = Some(landing);
    }

    fn top(&self) -> f32 {
        -f32::from(self.scroll.offset().y)
    }

    fn set_top(&self, top: f32) {
        self.scroll.set_offset(point(Pixels::ZERO, Pixels::from(-top)));
    }

    pub(super) fn seen(&self) -> Range<usize> {
        self.sight.seen(self.flow.rows())
    }

    pub(super) fn change(&self) -> Option<usize> {
        flow::current(&self.stops, self.jumped, &self.seen())
    }

    pub(super) fn step(&self, forward: bool) -> Option<usize> {
        flow::step(&self.stops, self.change(), &self.seen(), forward)
    }

    fn land(&mut self, doc: Option<&DiffDoc>, landing: Landing) -> f32 {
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
            Landing::Place { place, y } => {
                let row = doc.and_then(|doc| places::row_of(doc, place));
                placed(row.and_then(|row| self.flow.first(row)), y)
            }
        }
    }
}

fn doc(page: &Page, view: View) -> Option<&DiffDoc> {
    let sheet = page.sheet(view).ok()?;
    (view != View::Picture && sheet.said.is_none() && sheet.image.is_none() && !sheet.doc.lines.is_empty()).then_some(&sheet.doc)
}

impl Open {
    pub(super) fn lines(&self) -> Option<&DiffDoc> {
        doc(self.page.as_ref()?, self.shown())
    }

    pub(super) fn partial(&self) -> bool {
        self.lines().is_some() && self.page.as_ref().and_then(|page| page.sheet(self.shown()).ok()).is_some_and(|sheet| sheet.partial)
    }

    pub(super) fn marked(&self, look: &Look) -> Vec<f32> {
        if !look.marks && self.shown() == View::File {
            return Vec::new();
        }
        let sight = self.text.sight;
        let rest = if self.partial() { REST } else { 0. };
        let whole = (sight.head + self.text.flow.rows() as f32 * sight.line + f32::from(px(END + rest))).max(1.);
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
    open.text.frame = Frame::fitting(unzoomed(size.width), look, *quiet, cell, &face, lines);
    if open.text.frame.docked {
        *contents = false;
    }
    let shown = open.shown();
    let Open { page, text, .. } = open;
    let doc = page.as_ref().and_then(|page| doc(page, shown));
    let line = f32::from(whole_px(face.line()));
    let before = text.sight;
    let drawn = f32::from(text.scroll.bounds().size.height);
    let height = if drawn > 0. { drawn } else { f32::from(size.height - px(crate::theme::TOOLBAR * 2.)) };
    let head = text.head.get();
    let mut top = text.top();
    let laid = Laid { serial: text.serial, view: shown, written: doc.is_some(), cells: text.frame.cells, tab: face.tab, line };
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
        let changes = page.as_ref().map_or(&[][..], |page| page.changes.as_slice());
        let rows = doc.map(|doc| changes.iter().filter_map(|change| places::start_of(doc, *change)).collect::<Vec<_>>());
        text.stops = rows.unwrap_or_default().into_iter().filter_map(|row| text.flow.first(row)).collect();
        text.laid = Some(laid);
    }
    text.sight = flow::View { top, head, line, height };
    let shift = head - before.head;
    if let Some((row, offset, rest)) = anchor {
        top = head + (text.flow.visual(row, offset).unwrap_or(0) as f32 + rest) * line;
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
        top = text.land(doc, landing);
        text.set_top(top);
        if page.is_none() {
            text.landing = None;
            text.jumped = None;
        } else if text.drawn && head == before.head && height == before.height {
            text.landing = None;
            if let Some(crossed) = text.crossed.as_mut().filter(|crossed| crossed.landed.is_nan()) {
                crossed.landed = landed;
            }
        }
    }
    text.drawn = page.is_some();
    text.sight.top = top;
}

pub(super) fn spot(reader: &State) -> Option<Spot> {
    let open = reader.open.as_ref()?;
    let (text, doc) = (&open.text, open.lines()?);
    match text.landing {
        Some(Landing::Place { place, y }) => return Some((place, y)),
        Some(Landing::Back { spot, .. }) => return spot,
        Some(Landing::Row { row, .. }) => return Some((places::place_of(doc, row)?, text.sight.height / 2.)),
        Some(Landing::Top) => return None,
        Some(Landing::First | Landing::Change(_)) | None => {}
    }
    let current = text.laid.is_some_and(|laid| laid.serial == text.serial && laid.view == open.shown());
    if !current || (text.top() <= 0. && text.jumped.is_none()) {
        return None;
    }
    let sight = flow::View { top: text.top(), ..text.sight };
    let seen = sight.seen(text.flow.rows());
    let jumped = text.jumped.and_then(|index| text.stops.get(index)).filter(|stop| seen.contains(stop));
    let within = text.stops.iter().find(|stop| seen.contains(stop));
    let visual = *jumped.or(within).unwrap_or(&(seen.start + seen.len() * 2 / 5));
    let (row, _) = text.flow.at(visual.min(text.flow.rows().checked_sub(1)?))?;
    Some((places::place_of(doc, row)?, sight.y(text.flow.first(row)?)))
}

pub(super) fn kept(reader: &State) -> Landing {
    let Some(text) = reader.open.as_ref().map(|open| &open.text) else { return Landing::Top };
    match (text.landing, spot(reader)) {
        (Some(landing), _) => landing,
        (None, Some((place, y))) => Landing::Place { place, y },
        (None, None) => Landing::Back { top: text.top(), spot: None },
    }
}

pub(super) fn cross(ui: &mut Ui, view: View) {
    let spot = spot(&ui.reader);
    let Some(open) = ui.reader.open.as_mut() else { return };
    let from = open.shown();
    if from == view {
        return;
    }
    open.view = view;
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
        (Some(landing @ (Landing::First | Landing::Change(_))), ..) => landing,
        (_, Some(crossed), _) => Landing::Back { top: crossed.top, spot },
        (_, _, Some((place, y))) => Landing::Place { place, y },
        (_, _, None) => Landing::Top,
    });
    text.crossed = leaving.map(|top| Crossing { from, top, landed: f32::NAN });
}

pub(crate) fn change_offered(ui: &Ui, forward: bool) -> Availability {
    let Some(open) = ui.reader.open.as_ref() else { return Availability::Hidden };
    let refused = match open.text.step(forward) {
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
        Key::Step(by) => top + by as f32 * STEP * sight.line,
        Key::Page(by) => top + by as f32 * (sight.height - f32::from(px(BAR + ABOUT)) - sight.line).max(sight.line),
        Key::Home | Key::First => 0.,
        _ => most,
    };
    text.set_top(wanted.clamp(0., most));
}

pub(crate) fn image(ui: &Ui) -> Option<crate::image_diff::Request> {
    let open = ui.reader.open.as_ref().filter(|_| super::showing(ui))?;
    open.page.as_ref()?.image(open.shown()).cloned()
}

pub(crate) fn text_shown(ui: &Ui) -> bool {
    super::showing(ui) && lines(ui).is_some()
}

pub(crate) fn lines(ui: &Ui) -> Option<&DiffDoc> {
    ui.reader.open.as_ref()?.lines()
}

pub(crate) fn text_key(ui: &Ui) -> Option<u64> {
    let open = ui.reader.open.as_ref()?;
    open.lines()?;
    Some(open.text.serial * 2 + u64::from(open.shown() == View::Diff))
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

pub(crate) fn in_view(ui: &Ui, row: usize, at: usize) -> bool {
    let Some(text) = ui.reader.open.as_ref().map(|open| &open.text) else { return false };
    let sight = flow::View { top: text.top(), ..text.sight };
    let y = text.flow.visual(row, at).map(|visual| sight.y(visual));
    y.is_some_and(|y| y >= f32::from(px(BAR + ABOUT)) && y + sight.line <= sight.height)
}

pub(crate) fn from_view(ui: &Ui, row: usize, at: usize) -> bool {
    let Some(text) = ui.reader.open.as_ref().map(|open| &open.text) else { return false };
    text.flow.visual(row, at).is_some_and(|visual| visual >= text.seen().start)
}

pub(crate) fn reveal(ui: &mut Ui, row: usize, range: Range<usize>) {
    let within = in_view(ui, row, range.start);
    let tab = face(ui).tab.max(1);
    let Some(open) = ui.reader.open.as_mut() else { return };
    if !within || open.text.landing.is_some() {
        open.text.aim(Landing::Row { row, at: range.start });
    }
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
