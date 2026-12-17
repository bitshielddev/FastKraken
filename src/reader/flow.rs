use crate::{diff_doc::DiffDoc, view};
use std::ops::Range;

const MARGIN_ROWS: usize = 4;
const HANG: usize = 2;

#[derive(Debug, Default)]
pub(super) struct Flow {
    breaks: Vec<Vec<usize>>,
    hangs: Vec<usize>,
    first: Vec<usize>,
    rows: usize,
}

pub(super) fn hung(code: &str, cells: usize, tab: usize) -> (Vec<usize>, usize) {
    let cuts = view::diff_breaks(code, cells, tab);
    let Some(&first) = cuts.first() else { return (cuts, 0) };
    let indent = code.len() - code.trim_start().len();
    let hang = (view::diff_cells(&code[..indent], tab) + HANG).min(cells / 2);
    let rest = view::diff_breaks(&code[first..], cells - hang, tab);
    (std::iter::once(first).chain(rest.into_iter().map(|cut| first + cut)).collect(), hang)
}

impl Flow {
    pub(super) fn new(doc: &DiffDoc, cells: Option<usize>, tab: usize) -> Self {
        let count = doc.lines.len();
        let mut flow = Self { breaks: Vec::with_capacity(count), hangs: Vec::with_capacity(count), first: Vec::with_capacity(count), rows: 0 };
        for line in &doc.lines {
            let (cuts, hang) = match cells {
                Some(cells) if line.kind.is_code() => hung(doc.code(line), cells, tab),
                _ => (Vec::new(), 0),
            };
            flow.first.push(flow.rows);
            flow.rows += cuts.len() + 1;
            flow.breaks.push(cuts);
            flow.hangs.push(hang);
        }
        flow
    }

    pub(super) fn hang(&self, row: usize, part: usize) -> usize {
        if part == 0 { 0 } else { self.hangs.get(row).copied().unwrap_or(0) }
    }

    pub(super) fn rows(&self) -> usize {
        self.rows
    }

    pub(super) fn first(&self, row: usize) -> Option<usize> {
        self.first.get(row).copied()
    }

    pub(super) fn at(&self, visual: usize) -> Option<(usize, usize)> {
        if visual >= self.rows {
            return None;
        }
        let row = self.first.partition_point(|&first| first <= visual).checked_sub(1)?;
        Some((row, visual - self.first[row]))
    }

    pub(super) fn visual(&self, row: usize, offset: usize) -> Option<usize> {
        Some(self.first(row)? + self.breaks.get(row)?.partition_point(|&cut| cut <= offset))
    }

    pub(super) fn piece(&self, doc: &DiffDoc, row: usize, part: usize) -> Range<usize> {
        let length = doc.lines.get(row).map_or(0, |line| doc.code(line).len());
        let Some(cuts) = self.breaks.get(row) else { return length..length };
        let start = part.checked_sub(1).map_or(0, |before| cuts.get(before).copied().unwrap_or(length));
        start..cuts.get(part).copied().unwrap_or(length).max(start)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct View {
    pub(super) top: f32,
    pub(super) head: f32,
    pub(super) line: f32,
    pub(super) height: f32,
}

impl View {
    pub(super) fn seen(&self, rows: usize) -> Range<usize> {
        if self.line <= 0. {
            return 0..0;
        }
        let start = ((self.top - self.head) / self.line).ceil().max(0.) as usize;
        let end = ((self.top + self.height - self.head) / self.line).floor().max(0.) as usize;
        start.min(rows)..end.min(rows).max(start.min(rows))
    }

    pub(super) fn y(&self, visual: usize) -> f32 {
        self.head + visual as f32 * self.line - self.top
    }

    pub(super) fn centred(&self, visual: usize) -> f32 {
        let below = (visual + MARGIN_ROWS) as f32 * self.line + self.head;
        if below <= self.height {
            return 0.;
        }
        self.placed(visual, (self.height - self.line) / 2.)
    }

    pub(super) fn placed(&self, visual: usize, y: f32) -> f32 {
        (self.head + visual as f32 * self.line - y).max(0.)
    }
}

pub(super) fn spaced(stops: &[usize], gap: f32) -> Vec<usize> {
    let mut kept = Vec::new();
    let mut next = 0;
    while let Some(&stop) = stops.get(next) {
        kept.push(stop);
        next += stops[next..].partition_point(|&later| ((later - stop) as f32) < gap).max(1);
    }
    kept
}

pub(super) fn current(stops: &[usize], jumped: Option<usize>, seen: &Range<usize>) -> Option<usize> {
    if seen.end == 0 {
        return None;
    }
    if let Some(jumped) = jumped.filter(|&jumped| stops.get(jumped).is_some_and(|stop| seen.contains(stop))) {
        return Some(jumped);
    }
    let middle = seen.start + seen.len() / 2;
    stops.partition_point(|&stop| stop <= middle).checked_sub(1)
}

pub(super) fn step(stops: &[usize], at: Option<usize>, seen: &Range<usize>, forward: bool) -> Option<usize> {
    if forward {
        return Some(at.map_or(0, |at| at + 1)).filter(|&next| next < stops.len());
    }
    let at = at?;
    if stops.get(at)? < &seen.start { Some(at) } else { at.checked_sub(1) }
}
