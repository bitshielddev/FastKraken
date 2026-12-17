use super::{
    article::{Align, Passage, Words},
    flow::hung,
    pieces::{Form, Group, Inset, Panel, Piece, Prose, Role, Seat, Spread},
};
use crate::view;
use std::ops::Range;

const HEADINGS: [f32; 6] = [1.7, 1.4, 1.18, 1.04, 1., 0.95];
const QUOTE: f32 = 1.3;
const PAD: f32 = 12.;
const CELL: (f32, f32) = (12., 7.);
const BETWEEN: f32 = 2.2;
const BESIDE: f32 = 1.2;
const SIDES: f32 = 1.5;
const ICON: f32 = 26.;
const SAMPLE: usize = 200;
const WIDEST: usize = 24;
const THINNEST: f32 = 44.;
const READABLE: f32 = 200.;
const LONGEST: f32 = 0.6;
const LEAST: f32 = 120.;
const LONG: usize = 100;
pub(super) const RAIL: f32 = 12.;
pub(super) const SIGN: usize = 2;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Scale {
    pub(super) body: f32,
    pub(super) code: f32,
    pub(super) code_line: f32,
    pub(super) cell: f32,
    pub(super) tab: usize,
    pub(super) measure: f32,
    pub(super) wide: f32,
    pub(super) zoom: f32,
    pub(super) numbers: bool,
    pub(super) margin: f32,
    pub(super) beyond: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Placed {
    Main,
    Side(usize),
    Lane { group: usize, lane: usize, across: usize },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Room {
    pub(super) left: f32,
    pub(super) measure: f32,
    pub(super) wide: f32,
    full: bool,
}

impl Spread {
    fn least(self) -> f32 {
        match self {
            Self::Columns => 15.,
            Self::Facts => 9.,
            Self::Compared => 23.,
        }
    }

    fn between(self) -> f32 {
        if self == Self::Compared { BESIDE } else { BETWEEN }
    }
}

impl Scale {
    pub(super) fn digits(&self, passage: &Passage) -> usize {
        if self.numbers { passage.digits() } else { 0 }
    }

    pub(super) fn size(&self, role: Role) -> f32 {
        self.body
            * match role {
                Role::Heading(level) => HEADINGS[(level as usize).clamp(1, 6) - 1],
                Role::Title => 2.7,
                Role::Standfirst => 1.28,
                Role::Intro => 1.14,
                Role::Pull => 1.4,
                Role::Value => 1.3,
                Role::Body | Role::Caption | Role::Kicker => 1.,
                Role::Label | Role::Head | Role::Cell | Role::Aside | Role::Under => 13. / 14.,
                Role::Tag | Role::Name => 0.86,
                Role::Code | Role::Raw | Role::Fixed => return self.code,
            }
    }

    pub(super) fn line(&self, role: Role) -> f32 {
        let tall = match role {
            Role::Title => 1.16,
            Role::Heading(_) | Role::Pull => 1.35,
            Role::Standfirst | Role::Name | Role::Value => 1.45,
            Role::Code | Role::Raw | Role::Fixed => return self.code_line,
            Role::Head | Role::Cell => 1.5,
            _ => 1.6,
        };
        (self.size(role) * tall).round()
    }

    fn pad(&self) -> f32 {
        PAD * self.zoom
    }

    pub(super) fn inset(&self, inset: &Inset) -> f32 {
        match inset {
            Inset::Quote { .. } => (QUOTE * self.body).round(),
            Inset::List(width) | Inset::Panel(width) => (width * self.body).round(),
        }
    }

    fn right(&self, insets: &[Inset]) -> f32 {
        insets.iter().filter(|inset| matches!(inset, Inset::Panel(_))).map(|inset| self.inset(inset)).sum()
    }

    fn lane(&self, group: &Group, cells: usize) -> f32 {
        let gutter = group.needs.digits.map_or(0, |digits| if self.numbers { digits } else { 0 } + SIGN + 1);
        ((cells.min(LONG) + gutter + 1) as f32 * self.cell + self.pad() * 2.).ceil()
    }

    fn span(&self, group: &Group, insets: &[Inset]) -> (f32, f32) {
        let outside = &insets[..group.depth.min(insets.len())];
        let left = outside.iter().map(|inset| self.inset(inset)).sum::<f32>();
        let room = self.wide - left - self.right(outside);
        if group.spread != Spread::Compared || !outside.is_empty() {
            return (left, room);
        }
        let (_, longest) = group.needs.cells(self.tab);
        let wanted = (self.lane(group, longest) + group.spread.between() * self.body) * group.lanes as f32 - group.spread.between() * self.body;
        let more = (wanted - room).clamp(0., self.beyond * 2.);
        (left - if more > self.beyond { more / 2. } else { 0. }, room + more)
    }

    fn across(&self, group: &Group, insets: &[Inset]) -> usize {
        let (_, room) = self.span(group, insets);
        let (least, between) = (group.spread.least() * self.body, group.spread.between() * self.body);
        let least = if group.spread == Spread::Compared { least.max(self.lane(group, group.needs.cells(self.tab).0)) } else { least };
        let fit = (((room + between) / (least + between)).floor() as usize).clamp(1, group.lanes.max(1));
        match group.spread {
            _ if fit == group.lanes => fit,
            Spread::Facts if fit > 2 && group.lanes % fit == 1 => fit - 1,
            Spread::Facts => fit,
            Spread::Columns | Spread::Compared => 1,
        }
    }

    fn placed(&self, prose: &Prose, piece: &Piece) -> Placed {
        match piece.seat {
            Seat::Margin(nth) if self.margin > 0. => Placed::Side(nth),
            Seat::Lane { group, lane } => match self.across(&prose.groups[group], &piece.insets) {
                0 | 1 => Placed::Main,
                across => Placed::Lane { group, lane, across },
            },
            Seat::Main | Seat::Margin(_) => Placed::Main,
        }
    }

    fn bounds(&self, prose: &Prose, piece: &Piece, depth: usize) -> Room {
        let insets = &piece.insets[..depth.min(piece.insets.len())];
        let (held, room) = match self.placed(prose, piece) {
            Placed::Main => (0, Room { left: 0., measure: self.measure, wide: self.wide, full: piece.full }),
            Placed::Side(_) => (0, Room { left: self.wide - self.margin, measure: self.margin, wide: self.margin, full: true }),
            Placed::Lane { group, lane, across } => {
                let group = &prose.groups[group];
                let (left, room) = self.span(group, insets);
                let between = group.spread.between() * self.body;
                let width = ((room - between * (across - 1) as f32) / across as f32).floor();
                (group.depth, Room { left: left + (lane % across) as f32 * (width + between), measure: width, wide: width, full: true })
            }
        };
        let inner = insets.get(held..).unwrap_or_default();
        let left: f32 = inner.iter().map(|inset| self.inset(inset)).sum();
        let taken = left + self.right(inner);
        let least = LEAST * self.zoom;
        let wide = (room.wide - taken).max(least);
        Room { left: room.left + left, measure: (room.measure - taken).max(least).min(wide), wide, full: room.full }
    }

    pub(super) fn room(&self, prose: &Prose, piece: &Piece) -> Room {
        self.bounds(prose, piece, usize::MAX)
    }

    fn slim(&self, prose: &Prose, piece: &Piece) -> bool {
        let lane = match piece.form {
            Form::Code => 0,
            Form::Excerpt => prose.passages.get(&piece.units.start).map_or(1, |passage| self.digits(passage)) + SIGN + 1,
            _ => return false,
        };
        let room = self.room(prose, piece);
        let longest = prose.units.get(piece.units.start).and_then(|unit| unit.words.text.split('\n').map(|line| view::diff_cells(line, self.tab)).max()).unwrap_or(0);
        let apart = !room.full && !piece.insets.iter().any(|inset| matches!(inset, Inset::Panel(_)));
        apart && (longest + lane + 1) as f32 * self.cell + self.pad() * 2. <= room.measure
    }

    pub(super) fn start(&self, prose: &Prose, piece: &Piece, depth: usize) -> f32 {
        self.bounds(prose, piece, depth).left
    }

    pub(super) fn holds(&self, prose: &Prose, panel: &Panel) -> (f32, f32) {
        let room = self.bounds(prose, &prose.pieces[panel.pieces.start], panel.depth);
        (room.left, if panel.wide { room.wide } else { room.measure })
    }

    fn em(&self, part: f32) -> f32 {
        (part * self.body).round()
    }

    pub(super) fn lead(&self, piece: &Piece) -> f32 {
        self.em(piece.lead)
    }

    pub(super) fn tail(&self, piece: &Piece) -> f32 {
        self.em(piece.tail)
    }

    fn gap(&self, piece: &Piece) -> f32 {
        self.em(if self.margin > 0. { piece.near } else { piece.gap })
    }
}

pub(super) trait Setter {
    fn breaks(&self, words: &Words, role: Role, width: f32) -> Vec<usize>;
    fn widths(&self, words: &Words, role: Role) -> (f32, f32);
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Cut {
    pub(super) at: usize,
    pub(super) hang: f32,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Column {
    pub(super) x: f32,
    pub(super) y: f32,
    pub(super) width: f32,
    pub(super) line: f32,
    pub(super) align: Align,
    cuts: Vec<Cut>,
    firsts: Vec<usize>,
}

impl Column {
    pub(super) fn rows(&self) -> usize {
        self.cuts.len() + 1
    }

    pub(super) fn height(&self) -> f32 {
        self.rows() as f32 * self.line
    }

    pub(super) fn range(&self, text: &str, row: usize) -> Range<usize> {
        let start = row.checked_sub(1).map_or(0, |before| self.cuts[before].at);
        let end = self.cuts.get(row).map_or(text.len(), |cut| cut.at);
        let end = if end > start && self.cuts.get(row).is_some() && text.as_bytes().get(end - 1) == Some(&b'\n') { end - 1 } else { end };
        start..end
    }

    pub(super) fn hang(&self, row: usize) -> f32 {
        row.checked_sub(1).map_or(0., |before| self.cuts[before].hang)
    }

    pub(super) fn row_of(&self, at: usize) -> usize {
        self.cuts.partition_point(|cut| cut.at <= at)
    }

    pub(super) fn line_of(&self, row: usize) -> (usize, usize) {
        let nth = self.firsts.partition_point(|&first| first <= row).saturating_sub(1);
        (nth, self.firsts.get(nth).and_then(|first| first.checked_sub(1)).map_or(0, |before| self.cuts[before].at))
    }

    pub(super) fn row_at(&self, y: f32) -> usize {
        (((y - self.y) / self.line).floor().max(0.) as usize).min(self.cuts.len())
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Laid {
    pub(super) height: f32,
    pub(super) left: f32,
    pub(super) width: f32,
    pub(super) room: f32,
    pub(super) rail: f32,
    pub(super) columns: Vec<Column>,
}

#[derive(Debug, Default)]
pub(super) struct Galley {
    key: Option<(u64, Scale)>,
    laid: Vec<Option<Laid>>,
    heights: Vec<f32>,
    tops: Vec<f32>,
    ends: Vec<f32>,
    starts: Vec<f32>,
    grids: Vec<Option<Vec<f32>>>,
    turns: u64,
    height: f32,
}

fn set(words: &Words, role: Role, x: f32, y: f32, width: f32, scale: &Scale, setter: &dyn Setter) -> Column {
    let cuts = setter.breaks(words, role, width).into_iter().map(|at| Cut { at, hang: 0. }).collect();
    Column { x, y, width, line: scale.line(role), cuts, ..Column::default() }
}

fn lined(words: &Words, mut column: Column) -> Column {
    let starts = |row: &usize| row.checked_sub(1).is_none_or(|before| words.text.as_bytes().get(column.cuts[before].at - 1) == Some(&b'\n'));
    column.firsts = (0..column.rows()).filter(starts).collect();
    column
}

fn verbatim(words: &Words, role: Role, (room, lane, pad): (Room, f32, f32), scale: &Scale) -> Laid {
    let longest = words.text.split('\n').map(|line| view::diff_cells(line, scale.tab)).max().unwrap_or(0);
    let left = room.left;
    let most = (room.wide - lane - pad * 2.).max(if room.full { 1. } else { LEAST * scale.zoom });
    let least = if room.full { most } else { (room.measure - lane - pad * 2.).clamp(1., most) };
    let width = ((longest + 1) as f32 * scale.cell).clamp(least, most);
    let cells = ((width / scale.cell).floor() as usize).max(8);
    let (mut cuts, mut firsts, mut start) = (Vec::new(), Vec::new(), 0);
    for (nth, line) in words.text.split('\n').enumerate() {
        if nth > 0 {
            cuts.push(Cut { at: start, hang: 0. });
        }
        firsts.push(cuts.len());
        let (inner, hang) = hung(line, cells, scale.tab);
        cuts.extend(inner.into_iter().map(|at| Cut { at: start + at, hang: hang as f32 * scale.cell }));
        start += line.len() + 1;
    }
    let column = Column { x: left + pad + lane, y: pad, width, line: scale.line(role), cuts, firsts, align: Align::Left };
    let width = width + lane + pad * 2.;
    Laid { height: column.height() + pad * 2., left, width, room: width, columns: vec![column], ..Laid::default() }
}

pub(super) fn shared(natural: &[f32], words: &[f32], room: f32, zoom: f32) -> Vec<f32> {
    if natural.iter().sum::<f32>() <= room {
        return natural.to_vec();
    }
    let held = |least: f32| move |(whole, word): (&f32, &f32)| word.min(room * LONGEST).max(least * zoom).min(*whole);
    let least: Vec<f32> = natural.iter().zip(words).map(held(THINNEST)).collect();
    if least.iter().sum::<f32>() > room {
        return natural.iter().zip(words).map(held(READABLE)).collect();
    }
    let level = |level: f32| natural.iter().zip(&least).map(move |(whole, least)| level.clamp(*least, *whole));
    let (mut low, mut high) = (0., room);
    for _ in 0..32 {
        let middle = (low + high) / 2.;
        if level(middle).sum::<f32>() > room { high = middle } else { low = middle }
    }
    level(low + 0.01).zip(&least).map(|(width, least)| width.floor().max(*least)).collect()
}

fn reckoned(text: &str) -> (f32, f32) {
    let (mut whole, mut word, mut line, mut piece) = (0_f32, 0_f32, 0_f32, 0_f32);
    for c in text.chars() {
        let wide = match c {
            '\n' => {
                (line, piece) = (0., 0.);
                continue;
            }
            'i' | 'j' | 'l' | 'I' | 't' | 'f' | 'r' | '.' | ',' | ':' | ';' | '\'' | '!' | '|' | '(' | ')' | '[' | ']' | ' ' => 0.33,
            'm' | 'w' | 'M' | 'W' | '@' => 0.9,
            'A'..='Z' | '0'..='9' | '_' => 0.66,
            '\u{1100}'.. => 1.,
            _ => 0.56,
        };
        line += wide;
        piece = if c.is_whitespace() { 0. } else { piece + wide };
        (whole, word) = (whole.max(line), word.max(piece));
    }
    (whole, word)
}

fn widest(prose: &Prose, rows: Range<usize>, column: usize) -> Vec<&Words> {
    let cells = rows.filter_map(|row| {
        let units = &prose.pieces[row].units;
        units.clone().nth(column).map(|unit| &prose.units[unit].words)
    });
    let cells: Vec<&Words> = cells.collect();
    if cells.len() <= SAMPLE {
        return cells;
    }
    let mut guessed: Vec<((f32, f32), &Words)> = cells.into_iter().map(|words| (reckoned(&words.text), words)).collect();
    let mut found = Vec::with_capacity(WIDEST * 2);
    guessed.sort_by(|(a, _), (b, _)| b.0.total_cmp(&a.0));
    found.extend(guessed.iter().take(WIDEST).map(|(_, words)| *words));
    guessed.sort_by(|(a, _), (b, _)| b.1.total_cmp(&a.1));
    found.extend(guessed.iter().take(WIDEST).map(|(_, words)| *words));
    found
}

impl Galley {
    pub(super) fn renew(&mut self, prose: &Prose, serial: u64, scale: Scale) {
        if self.key == Some((serial, scale)) {
            return;
        }
        let guess = |piece: &Piece| {
            let room = scale.room(prose, piece);
            match piece.form {
                Form::Rule => scale.zoom,
                Form::Opener => 3. * scale.zoom,
                Form::Fact => scale.line(Role::Name) + scale.line(Role::Value),
                Form::Code | Form::Excerpt | Form::Fixed => {
                    let lines = prose.text(piece.units.start).map_or(1, |text| text.matches('\n').count() + 1);
                    lines as f32 * scale.code_line + if piece.form == Form::Fixed { 0. } else { scale.pad() * 2. }
                }
                Form::Row { .. } => scale.line(Role::Cell) + CELL.1 * scale.zoom * 2.,
                Form::Text | Form::Lines | Form::Picture => {
                    let Some(unit) = prose.units.get(piece.units.start) else { return 0. };
                    let (length, size) = (unit.words.text.len() as f32, scale.size(unit.role));
                    (length * size * 0.48 / room.measure).ceil().max(if piece.form == Form::Lines { piece.lines.len() as f32 } else { 1. }) * scale.line(unit.role)
                }
            }
        };
        *self = Self {
            key: Some((serial, scale)),
            laid: vec![None; prose.pieces.len()],
            heights: prose.pieces.iter().map(guess).collect(),
            tops: Vec::new(),
            ends: Vec::new(),
            starts: Vec::new(),
            grids: vec![None; prose.grids.len()],
            turns: self.turns,
            height: 0.,
        };
        self.stack(prose);
    }

    pub(super) fn scale(&self) -> Scale {
        self.key.map(|(_, scale)| scale).unwrap_or_default()
    }

    pub(super) fn turns(&self) -> u64 {
        self.turns
    }

    pub(super) fn holds(&self, serial: u64) -> bool {
        self.key.is_some_and(|(held, _)| held == serial)
    }

    fn stack(&mut self, prose: &Prose) {
        let scale = self.scale();
        self.turns += 1;
        self.tops.clear();
        let (mut main, mut side, mut beside) = (0_f32, 0_f32, 0_f32);
        let (mut last, mut origin, mut cursor) = (Placed::Main, 0_f32, 0_f32);
        for (piece, height) in prose.pieces.iter().zip(&self.heights) {
            let (gap, lead, tail) = (scale.gap(piece), scale.lead(piece), scale.tail(piece));
            let placed = scale.placed(prose, piece);
            let top = match placed {
                Placed::Main => {
                    let held = piece.clear && side > main && !scale.slim(prose, piece);
                    let top = if held { side.max(main + gap) + scale.em(SIDES).min(gap) } else { main + gap } + lead;
                    (main, beside) = (top + height + tail, top);
                    top
                }
                Placed::Side(_) => {
                    let top = if placed == last { side + gap } else { beside.max(if side > 0. { side + scale.em(SIDES) } else { 0. }) } + lead;
                    side = top + height + tail;
                    top
                }
                Placed::Lane { group, lane, across } => {
                    let within = matches!(last, Placed::Lane { group: held, .. } if held == group);
                    if !within {
                        (origin, cursor) = (main.max(side) + gap, 0.);
                        main = origin;
                    } else if placed != last && lane % across == 0 {
                        (origin, cursor) = (main + scale.em(BESIDE), 0.);
                    }
                    let top = if placed == last { cursor + gap } else { origin } + lead;
                    cursor = top + height + tail;
                    main = main.max(cursor);
                    top
                }
            };
            last = placed;
            self.tops.push(top);
        }
        let mut reached = 0_f32;
        let bottoms = self.tops.iter().zip(&self.heights).map(|(top, height)| top + height);
        self.ends = bottoms.map(|bottom| { reached = reached.max(bottom); reached }).collect();
        let mut least = f32::MAX;
        self.starts = self.tops.iter().rev().map(|top| { least = least.min(*top); least }).collect();
        self.starts.reverse();
        self.height = main.max(side);
    }

    pub(super) fn height(&self) -> f32 {
        self.height
    }

    pub(super) fn top(&self, piece: usize) -> f32 {
        self.tops.get(piece).copied().unwrap_or(0.)
    }

    pub(super) fn tall(&self, piece: usize) -> f32 {
        self.heights.get(piece).copied().unwrap_or(0.)
    }

    pub(super) fn laid(&self, piece: usize) -> Option<&Laid> {
        self.laid.get(piece)?.as_ref()
    }

    pub(super) fn slid(&self, prose: &Prose, piece: usize) -> Option<(usize, f32)> {
        let Form::Row { grid, .. } = prose.pieces.get(piece)?.form else { return None };
        let laid = self.laid(piece)?;
        (laid.width > laid.room + 0.5).then_some((grid, laid.room))
    }

    fn beyond(&self, prose: &Prose, index: usize) -> bool {
        self.scale().margin > 0. && matches!(prose.pieces[index].seat, Seat::Margin(_))
    }

    pub(super) fn at(&self, prose: &Prose, y: f32) -> usize {
        let from = self.ends.partition_point(|&end| end <= y);
        let to = self.starts.partition_point(|&start| start <= y);
        let flowing = |index: &usize| !self.beyond(prose, *index);
        let inside = (from..to).filter(flowing).find(|&index| self.tops[index] <= y && y < self.tops[index] + self.heights[index]);
        let next = || (from..self.tops.len()).filter(flowing).find(|&index| self.tops[index] > y);
        inside.or_else(next).unwrap_or(self.tops.len().saturating_sub(1))
    }

    pub(super) fn under(&self, x: f32, y: f32) -> Option<usize> {
        let from = self.ends.partition_point(|&end| end <= y);
        let to = self.starts.partition_point(|&start| start <= y);
        let off = |index: usize| {
            let laid = self.laid(index).filter(|_| self.tops[index] <= y && y < self.tops[index] + self.heights[index])?;
            Some((laid.left - x).max(x - laid.left - laid.width).max(0.))
        };
        let near = (from..to).filter_map(|index| off(index).map(|off| (off, index)));
        near.min_by(|(a, _), (b, _)| a.total_cmp(b)).map(|(_, index)| index)
    }

    pub(super) fn within(&self, from: f32, to: f32) -> Range<usize> {
        if self.tops.is_empty() || to <= 0. || from >= self.height() {
            return 0..0;
        }
        let start = self.ends.partition_point(|&end| end <= from).min(self.tops.len() - 1);
        start..self.starts.partition_point(|&start| start < to).max(start)
    }

    fn lay(&mut self, prose: &Prose, index: usize, setter: &dyn Setter) {
        let scale = self.scale();
        let piece = &prose.pieces[index];
        let room = scale.room(prose, piece);
        let (left, width) = (room.left, room.measure);
        let units = &prose.units[piece.units.clone()];
        let width = if units.first().is_some_and(|unit| unit.role == Role::Title) { room.wide } else { width };
        let laid = match (piece.form, units.first()) {
            (Form::Opener, _) => Laid { height: 3. * scale.zoom, left, width: room.wide, room: room.wide, ..Laid::default() },
            (Form::Rule, _) | (_, None) => Laid { height: scale.zoom, left, width, room: width, ..Laid::default() },
            (Form::Code, Some(unit)) => verbatim(&unit.words, unit.role, (room, 0., scale.pad()), &scale),
            (Form::Fixed, Some(unit)) => verbatim(&unit.words, unit.role, (room, 0., 0.), &scale),
            (Form::Excerpt, Some(unit)) => {
                let digits = prose.passages.get(&piece.units.start).map_or(1, |passage| scale.digits(passage));
                verbatim(&unit.words, unit.role, (room, (digits + SIGN + 1) as f32 * scale.cell, scale.pad()), &scale)
            }
            (Form::Text | Form::Lines, Some(unit)) => {
                let column = set(&unit.words, unit.role, left, 0., width, &scale, setter);
                let column = if piece.form == Form::Lines { lined(&unit.words, column) } else { column };
                Laid { height: column.height(), left, width, room: width, columns: vec![column], ..Laid::default() }
            }
            (Form::Fact, Some(_)) => {
                let mut y = 0.;
                let columns = units.iter().map(|unit| {
                    let column = set(&unit.words, unit.role, left, y, width, &scale, setter);
                    y += column.height();
                    column
                });
                let columns: Vec<Column> = columns.collect();
                Laid { height: y, left, width, room: width, columns, ..Laid::default() }
            }
            (Form::Picture, Some(unit)) => {
                let (pad, icon) = (scale.pad(), ICON * scale.zoom);
                let column = set(&unit.words, unit.role, left + pad + icon, pad, width - pad * 2. - icon, &scale, setter);
                Laid { height: column.height() + pad * 2., left, width, room: width, columns: vec![column], ..Laid::default() }
            }
            (Form::Row { grid, .. }, Some(_)) => self.row(prose, index, grid, room, setter),
        };
        self.heights[index] = laid.height;
        self.laid[index] = Some(laid);
    }

    fn row(&mut self, prose: &Prose, index: usize, grid: usize, within: Room, setter: &dyn Setter) -> Laid {
        let scale = self.scale();
        let (across, down) = (CELL.0 * scale.zoom, CELL.1 * scale.zoom);
        let aligned = &prose.grids[grid].aligned;
        let (left, room) = (within.left, within.wide);
        let widths = self.grids[grid].get_or_insert_with(|| {
            let rows = &prose.grids[grid].pieces;
            let head = &prose.units[prose.pieces[rows.start].units.clone()];
            let needs = (0..aligned.len()).map(|column| {
                let cells = widest(prose, rows.start + 1..rows.end, column).into_iter().map(|words| (words, Role::Cell));
                let cells = cells.chain(head.get(column).map(|unit| (&unit.words, unit.role)));
                let measured = cells.map(|(words, role)| setter.widths(words, role));
                let (whole, word) = measured.fold((0_f32, 0_f32), |most, held| (most.0.max(held.0), most.1.max(held.1)));
                (whole.ceil() + 1. + across * 2., word.ceil() + 1. + across * 2.)
            });
            let (natural, words): (Vec<f32>, Vec<f32>) = needs.unzip();
            shared(&natural, &words, room, scale.zoom)
        });
        let mut x = left;
        let mut columns = Vec::with_capacity(aligned.len());
        for ((unit, width), align) in prose.units[prose.pieces[index].units.clone()].iter().zip(widths.iter()).zip(aligned) {
            let inner = (width - across * 2.).max(1.);
            columns.push(Column { align: *align, ..set(&unit.words, unit.role, x + across, down, inner, &scale, setter) });
            x += width;
        }
        let tallest = columns.iter().map(Column::height).fold(0., f32::max);
        let overflows = index + 1 == prose.grids[grid].pieces.end && x - left > room + 0.5;
        let rail = if overflows { RAIL * scale.zoom } else { 0. };
        Laid { height: tallest + down * 2. + rail, left, width: x - left, room: room.min(x - left), rail, columns }
    }

    fn settle(&mut self, prose: &Prose, index: usize, setter: &dyn Setter) -> f32 {
        if self.laid[index].is_none() {
            self.lay(prose, index, setter);
        }
        self.heights[index]
    }

    pub(super) fn show(&mut self, prose: &Prose, from: f32, height: f32, setter: &dyn Setter) -> f32 {
        let mut shift = 0.;
        loop {
            let seen = self.within(from + shift, from + shift + height);
            if seen.clone().all(|index| self.laid[index].is_some()) {
                return shift;
            }
            let held = seen.clone().find(|&index| self.laid[index].is_some()).unwrap_or(seen.start);
            let before = self.tops[held];
            for index in seen {
                self.settle(prose, index, setter);
            }
            self.stack(prose);
            shift += self.tops[held] - before;
        }
    }

    fn part(&self, prose: &Prose, index: usize) -> f32 {
        match self.scale().placed(prose, &prose.pieces[index]) {
            Placed::Main => 1.,
            Placed::Side(_) => 0.,
            Placed::Lane { across, .. } => 1. / across as f32,
        }
    }

    pub(super) fn around(&mut self, prose: &Prose, piece: usize, height: f32, setter: &dyn Setter) {
        let last = prose.pieces.len();
        let (mut above, mut start) = (0., piece.min(last));
        while start > 0 && above < height {
            start -= 1;
            above += self.settle(prose, start, setter) * self.part(prose, start);
        }
        let (mut below, mut end) = (0., piece);
        while end < last && below < height {
            below += self.settle(prose, end, setter) * self.part(prose, end);
            end += 1;
        }
        self.stack(prose);
    }

    pub(super) fn line_y(&self, prose: &Prose, line: u32) -> Option<f32> {
        let index = prose.piece_at(line)?;
        Some(self.top(index) + self.inside(&prose.pieces[index], index, line))
    }

    pub(super) fn inside(&self, piece: &Piece, index: usize, line: u32) -> f32 {
        let Some(column) = self.laid(index).and_then(|laid| laid.columns.first()) else { return 0. };
        if matches!(piece.form, Form::Row { .. }) || line <= piece.lines.start {
            return 0.;
        }
        if piece.form.lined() {
            let nth = line.saturating_sub(piece.from) as usize;
            let row = column.firsts.get(nth).copied().unwrap_or(column.rows() - 1);
            return column.y + row as f32 * column.line;
        }
        let nth = (line - piece.lines.start) as usize;
        column.y + (nth * column.rows() / piece.lines.len().max(1)).min(column.rows() - 1) as f32 * column.line
    }

    pub(super) fn line_at(&self, prose: &Prose, y: f32) -> Option<u32> {
        let index = self.at(prose, y);
        let piece = prose.pieces.get(index)?;
        let Some(column) = self.laid(index).and_then(|laid| laid.columns.first()) else { return Some(piece.lines.start) };
        if matches!(piece.form, Form::Row { .. }) || y < self.top(index) + column.y {
            return Some(piece.lines.start);
        }
        let row = column.row_at(y - self.top(index));
        if piece.form.lined() {
            let (nth, _) = column.line_of(row);
            return Some((piece.from + nth as u32).min(piece.lines.end - 1));
        }
        Some(piece.lines.start + (row * piece.lines.len()).div_ceil(column.rows()).min(piece.lines.len() - 1) as u32)
    }

    pub(super) fn place(&self, prose: &Prose, unit: usize, at: usize) -> Option<(f32, f32)> {
        let piece = prose.units.get(unit)?.piece;
        let column = self.laid(piece)?.columns.get(unit - prose.pieces[piece].units.start)?;
        Some((self.top(piece) + column.y + column.row_of(at) as f32 * column.line, column.line))
    }
}
