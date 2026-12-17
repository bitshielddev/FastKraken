use crate::{
    diff_doc::{DiffDoc, Kind, Run, runs},
    file_view::Version,
};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum Side {
    Old,
    New,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Place {
    pub(crate) side: Side,
    pub(crate) line: u32,
    pub(crate) beside: u32,
}

impl Place {
    pub(crate) fn at(line: u32, gone: bool) -> Self {
        Self { side: if gone { Side::Old } else { Side::New }, line, beside: line }
    }
}

fn version(doc: &DiffDoc) -> Option<Version> {
    doc.file.as_ref().map(|shown| shown.version)
}

pub(crate) fn place_of(doc: &DiffDoc, row: usize) -> Option<Place> {
    if let Some(version) = version(doc) {
        let line = u32::try_from(row.min(doc.lines.len().checked_sub(1)?) + 1).ok()?;
        let side = if version == Version::Before { Side::Old } else { Side::New };
        return Some(Place { side, line, beside: line });
    }
    let at = |row: usize| {
        let line = doc.lines.get(row)?;
        match (line.kind, line.old, line.new) {
            (Kind::Deleted, Some(old), _) => Some(Place { side: Side::Old, line: old, beside: line.at }),
            (Kind::Added | Kind::Context, _, Some(new)) => Some(Place { side: Side::New, line: new, beside: new }),
            _ => None,
        }
    };
    (row..doc.lines.len()).find_map(at).or_else(|| (0..row.min(doc.lines.len())).rev().find_map(at))
}

pub(super) fn file_row(doc: &DiffDoc, place: Place) -> Option<usize> {
    let line = match (version(doc)?, place.side) {
        (Version::Before, Side::New) => return None,
        (Version::Before, Side::Old) | (_, Side::New) => place.line,
        (_, Side::Old) => place.beside,
    };
    Some((line as usize).saturating_sub(1))
}

pub(super) fn shifted(doc: &DiffDoc, place: Place, by: i64) -> Place {
    let by = |line: u32| u32::try_from(i64::from(line) + by).unwrap_or(1).max(1);
    let line = if place.side == Side::Old && version(doc) != Some(Version::Before) { place.line } else { by(place.line) };
    Place { line, beside: by(place.beside), ..place }
}

struct Numbers {
    old: Vec<(u32, usize)>,
    new: Vec<(u32, usize)>,
    first: usize,
}

impl Numbers {
    fn of(doc: &DiffDoc) -> Self {
        let rows = || doc.lines.iter().enumerate().filter(|(_, line)| line.kind.is_code());
        Self {
            old: rows().filter_map(|(row, line)| Some((line.old?, row))).collect(),
            new: rows().filter_map(|(row, line)| Some((line.new?, row))).collect(),
            first: rows().next().map_or(0, |(row, _)| row),
        }
    }

    fn nearest(&self, place: Place) -> usize {
        let held = if place.side == Side::Old { &self.old } else { &self.new };
        let after = held.partition_point(|(line, _)| *line < place.line);
        let beside = held[after.saturating_sub(1)..].iter().take(2);
        beside.min_by_key(|(line, row)| (line.abs_diff(place.line), *row)).map_or(self.first, |(_, row)| *row)
    }
}

pub(crate) fn row_of(doc: &DiffDoc, place: Place) -> Option<usize> {
    let last = doc.lines.len().checked_sub(1)?;
    if doc.file.is_some() {
        return file_row(doc, place).map(|row| row.min(last));
    }
    Some(Numbers::of(doc).nearest(place))
}

pub(crate) fn changes(doc: &DiffDoc) -> Vec<Place> {
    let mut found = Vec::new();
    runs(&doc.lines, |run| {
        let Run::Change { deleted, added, .. } = run else { return };
        let first = added.first().or(deleted.first());
        found.extend(first.and_then(|&row| place_of(doc, row)));
    });
    found
}

pub(crate) fn beyond(doc: &DiffDoc, place: Place) -> bool {
    let line = if place.side == Side::Old && version(doc) != Some(Version::Before) { place.beside } else { place.line };
    doc.file.as_ref().is_some_and(|shown| shown.cut) && line as usize > doc.lines.len()
}

fn start(doc: &DiffDoc, row: usize) -> usize {
    let changed = |row: usize| matches!(doc.lines[row].kind, Kind::Added | Kind::Deleted);
    (0..=row).rev().take_while(|&row| changed(row)).last().unwrap_or(row)
}

pub(crate) fn start_of(doc: &DiffDoc, change: Place) -> Option<usize> {
    if beyond(doc, change) {
        return None;
    }
    let row = row_of(doc, change)?;
    Some(if doc.file.is_some() { row } else { start(doc, row) })
}

pub(crate) fn starts(doc: &DiffDoc, changes: &[Place]) -> Vec<usize> {
    if doc.file.is_some() || doc.lines.is_empty() {
        return changes.iter().filter_map(|change| start_of(doc, *change)).collect();
    }
    let numbers = Numbers::of(doc);
    changes.iter().map(|change| start(doc, numbers.nearest(*change))).collect()
}
