use super::{
    Change,
    article::{Anchor, print},
    places::Side,
};
use crate::repository::ChangedFile;
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    ops::{Range, RangeInclusive},
    os::unix::ffi::OsStrExt,
    path::Path,
};

const LETTERS: &[u8; 19] = b"bcdfghjkmnpqrstvwxz";
const DIGITS: &[u8; 8] = b"23456789";
const BODIES: u64 = 19 * 8 * 19 * 8;
const WEIGHTS: [usize; 4] = [1, 3, 2, 5];

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum Origin {
    Message { oid: String },
    File { change: Change, file: ChangedFile, side: Side, block: Option<Anchor> },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Source {
    pub(crate) id: String,
    pub(crate) origin: Origin,
    pub(crate) lines: Vec<Range<u32>>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Manifest {
    sources: Vec<Source>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Cited<'a> {
    pub(crate) source: &'a Source,
    pub(crate) lines: Option<RangeInclusive<u32>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum Mistake {
    Misspelled,
    Unknown,
    Beyond,
}

impl Origin {
    pub(crate) fn revision(&self) -> &str {
        match self {
            Self::Message { oid } => oid,
            Self::File { change, side: Side::Old, .. } => &change.from,
            Self::File { change, side: Side::New, .. } => &change.to,
        }
    }

    pub(crate) fn path(&self) -> Option<&Path> {
        match self {
            Self::Message { .. } => None,
            Self::File { file: ChangedFile { from: Some(from), .. }, side: Side::Old, .. } => Some(from),
            Self::File { file, .. } => Some(&file.path),
        }
    }

    pub(crate) fn side(&self) -> Option<Side> {
        if let Self::File { side, .. } = self { Some(*side) } else { None }
    }

    fn seed(&self) -> u64 {
        let path = self.path().map(|path| path.as_os_str().as_bytes().iter().map(|byte| format!("{byte:02x}")).collect::<String>());
        let block = if let Self::File { block: Some(block), .. } = self { format!("{block:?}") } else { String::new() };
        print(&format!("{} {:?} {} {block}", self.revision(), self.side(), path.unwrap_or_default()))
    }
}

impl Source {
    pub(super) fn passage(&self) -> Option<RangeInclusive<u32>> {
        let Origin::File { block: Some(_), .. } = self.origin else { return None };
        let (first, last) = (self.lines.first()?, self.lines.last()?);
        Some(first.start..=last.end.checked_sub(1)?.max(first.start))
    }

    pub(crate) fn holds(&self, lines: &RangeInclusive<u32>) -> bool {
        lines.start() <= lines.end() && self.lines.iter().any(|held| held.contains(lines.start()) && held.contains(lines.end()))
    }
}

fn check(body: [usize; 4]) -> usize {
    body.iter().zip(WEIGHTS).map(|(value, weight)| value * weight).sum::<usize>() % LETTERS.len()
}

fn spelled(number: u64) -> String {
    let number = number as usize;
    let body = [number / (8 * 19 * 8), number / (19 * 8) % 8, number / 8 % 19, number % 8];
    let letters = [LETTERS[body[0]], DIGITS[body[1]], LETTERS[body[2]], DIGITS[body[3]], LETTERS[check(body)]];
    letters.into_iter().map(char::from).collect()
}

fn well_formed(id: &str) -> bool {
    let &[a, b, c, d, last] = id.as_bytes() else { return false };
    let letter = |byte: u8| LETTERS.iter().position(|held| *held == byte);
    let digit = |byte: u8| DIGITS.iter().position(|held| *held == byte);
    let (Some(a), Some(b), Some(c), Some(d)) = (letter(a), digit(b), letter(c), digit(d)) else { return false };
    LETTERS[check([a, b, c, d])] == last
}

impl Manifest {
    pub(crate) fn number(origins: Vec<(Origin, Vec<Range<u32>>)>, room: usize) -> Result<Self, usize> {
        // The ID space is finite. Check before probing for an unused spelling.
        if origins.len() > room.min(BODIES as usize) {
            return Err(origins.len());
        }
        let mut taken = HashSet::new();
        let sources = origins.into_iter().map(|(origin, lines)| {
            let mut number = origin.seed() % BODIES;
            while !taken.insert(number) {
                number = (number + 1) % BODIES;
            }
            Source { id: spelled(number), origin, lines }
        });
        Ok(Self { sources: sources.collect() })
    }

    pub(crate) fn sources(&self) -> &[Source] {
        &self.sources
    }

    pub(crate) fn only(&self, wanted: &HashSet<&str>) -> Self {
        Self { sources: self.sources.iter().filter(|source| wanted.contains(source.id.as_str())).cloned().collect() }
    }

    pub(crate) fn cite(&self, id: &str, lines: Option<RangeInclusive<u32>>) -> Result<Cited<'_>, Mistake> {
        if !well_formed(id) {
            return Err(Mistake::Misspelled);
        }
        let source = self.sources.iter().find(|source| source.id == id).ok_or(Mistake::Unknown)?;
        match &lines {
            Some(lines) if !source.holds(lines) => Err(Mistake::Beyond),
            _ => Ok(Cited { source, lines }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn file(path: &str, from: Option<&str>) -> ChangedFile {
        ChangedFile { path: path.into(), status: "Modified", from: from.map(PathBuf::from), submodule: None }
    }

    fn change() -> Change {
        Change { from: "a".repeat(40), to: "b".repeat(40) }
    }

    fn sided(path: &str, side: Side) -> Origin {
        Origin::File { change: change(), file: file(path, None), side, block: None }
    }

    #[test]
    fn every_spelling_is_different_and_a_slip_of_one_character_is_never_another_one() {
        let all: HashSet<String> = (0..BODIES).map(spelled).collect();
        assert_eq!(all.len() as u64, BODIES);
        assert!(all.iter().all(|id| well_formed(id)));
        for number in (0..BODIES).step_by(97) {
            let id = spelled(number);
            for at in 0..id.len() {
                for other in LETTERS.iter().chain(DIGITS).filter(|other| **other != id.as_bytes()[at]) {
                    let mut slip = id.clone().into_bytes();
                    slip[at] = *other;
                    let slip = String::from_utf8(slip).unwrap();
                    assert!(!well_formed(&slip), "{id} and {slip}");
                }
            }
            let swapped = |a: usize, b: usize| {
                let mut bytes = id.clone().into_bytes();
                bytes.swap(a, b);
                String::from_utf8(bytes).unwrap()
            };
            for (a, b) in [(0, 2), (1, 3), (0, 1), (3, 4)] {
                assert!(swapped(a, b) == id || !well_formed(&swapped(a, b)), "{id} with {a} and {b} exchanged");
            }
        }
        for id in ["", "b4k7", "b4k7mm", "B4K7M", "bakes", "0o1l5"] {
            assert!(!well_formed(id), "{id}");
        }
    }

    #[test]
    fn names_stay_unique_when_a_request_is_as_large_as_it_can_be() {
        let origins = |count| (0..count).map(|at| (sided(&format!("src/part-{at}.rs"), Side::New), vec![1..5])).collect();
        const ROOM: usize = 22_000;
        let manifest = Manifest::number(origins(ROOM), ROOM).unwrap();
        let ids: HashSet<&str> = manifest.sources().iter().map(|source| source.id.as_str()).collect();
        assert_eq!(ids.len(), ROOM);
        assert_eq!(manifest, Manifest::number(origins(ROOM), ROOM).unwrap());
        assert_eq!(Manifest::number(origins(ROOM + 1), ROOM), Err(ROOM + 1));
    }

    #[test]
    fn a_name_says_nothing_about_where_it_leads() {
        let manifest = Manifest::number(vec![
            (Origin::Message { oid: "c".repeat(40) }, vec![1..4]),
            (sided("src/contour.rs", Side::Old), vec![3..9]),
            (sided("src/contour.rs", Side::New), vec![3..12, 30..40]),
        ], 3).unwrap();
        let ids: Vec<&str> = manifest.sources().iter().map(|source| source.id.as_str()).collect();
        assert!(ids.iter().all(|id| id.len() == 5 && well_formed(id)));
        assert_eq!(ids.iter().collect::<HashSet<_>>().len(), 3);
    }

    #[test]
    fn a_citation_leads_only_to_lines_that_were_supplied() {
        let renamed = Origin::File { change: change(), file: file("docs/new.md", Some("docs/old.md")), side: Side::Old, block: None };
        let manifest = Manifest::number(vec![(sided("src/contour.rs", Side::New), vec![3..12, 30..40]), (renamed, vec![1..2])], 2).unwrap();
        let [first, second] = manifest.sources() else { panic!("two sources") };
        let cited = manifest.cite(&first.id, Some(5..=11)).unwrap();
        assert_eq!((cited.source.origin.revision(), cited.source.origin.path()), ("b".repeat(40).as_str(), Some(Path::new("src/contour.rs"))));
        assert_eq!(cited.source.origin.side(), Some(Side::New));
        assert!(manifest.cite(&first.id, None).is_ok());
        for beyond in [1..=3, 5..=12, 11..=30, 40..=41, 0..=0] {
            assert_eq!(manifest.cite(&first.id, Some(beyond.clone())), Err(Mistake::Beyond), "{beyond:?}");
        }
        assert_eq!(manifest.cite(&first.id, Some(RangeInclusive::new(9, 5))), Err(Mistake::Beyond));
        let old = manifest.cite(&second.id, Some(1..=1)).unwrap().source;
        assert_eq!((old.origin.revision(), old.origin.path()), ("a".repeat(40).as_str(), Some(Path::new("docs/old.md"))));
        assert_eq!(manifest.cite("src/contour.rs", None), Err(Mistake::Misspelled));
        let kept = manifest.only(&HashSet::from([second.id.as_str()]));
        assert_eq!(kept.cite(&first.id, None), Err(Mistake::Unknown));
        assert!(kept.cite(&second.id, None).is_ok());
    }
}
