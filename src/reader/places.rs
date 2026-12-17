use crate::{
    diff_doc::{DiffDoc, Kind, Run, runs},
    file_view::Version,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Side {
    Old,
    New,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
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

pub(crate) fn row_of(doc: &DiffDoc, place: Place) -> Option<usize> {
    let last = doc.lines.len().checked_sub(1)?;
    if let Some(version) = version(doc) {
        let line = match (version, place.side) {
            (Version::Before, Side::New) => return None,
            (Version::Before, Side::Old) | (_, Side::New) => place.line,
            (_, Side::Old) => place.beside,
        };
        return Some((line as usize).saturating_sub(1).min(last));
    }
    let number = |row: usize| {
        let line = &doc.lines[row];
        match place.side {
            Side::Old => line.old,
            Side::New => line.new,
        }
    };
    let rows = || (0..doc.lines.len()).filter(|&row| doc.lines[row].kind.is_code());
    let near = rows().filter_map(|row| Some((number(row)?.abs_diff(place.line), row))).min();
    near.map(|(_, row)| row).or_else(|| rows().next()).or(Some(0))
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

pub(crate) fn start_of(doc: &DiffDoc, change: Place) -> Option<usize> {
    if beyond(doc, change) {
        return None;
    }
    let row = row_of(doc, change)?;
    if doc.file.is_some() {
        return Some(row);
    }
    let changed = |row: usize| matches!(doc.lines[row].kind, Kind::Added | Kind::Deleted);
    Some((0..=row).rev().take_while(|&row| changed(row)).last().unwrap_or(row))
}
