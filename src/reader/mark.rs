use super::{
    article::print,
    places::{self, Place},
};
use crate::diff_doc::DiffDoc;
use serde::{Deserialize, Serialize};
use std::cmp::Reverse;

const OFFSETS: [i32; 27] = [
    0, -1, 1, -2, 2, -3, 3, -4, 4, -5, 5, -6, 6, -7, 7, -8, 8, -16, 16, -32, 32, -64, 64, -128, 128, -256, 256,
];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "Vec<u32>", into = "Vec<u32>")]
pub(crate) struct Mark([u32; OFFSETS.len()]);

impl From<Vec<u32>> for Mark {
    fn from(held: Vec<u32>) -> Self {
        Self(held.try_into().unwrap_or_default())
    }
}

impl From<Mark> for Vec<u32> {
    fn from(mark: Mark) -> Self {
        mark.0.to_vec()
    }
}

fn hashed(code: &str) -> u32 {
    if code.trim().is_empty() {
        return 0;
    }
    let whole = print(code);
    ((whole >> 32) as u32 ^ whole as u32).max(1)
}

fn beside(row: usize, offset: i32) -> Option<usize> {
    row.checked_add_signed(offset as isize)
}

impl Mark {
    pub(super) fn of(doc: &DiffDoc, place: Place) -> Self {
        let Some(row) = places::file_row(doc, place) else { return Self::default() };
        Self(OFFSETS.map(|offset| beside(row, offset).and_then(|row| doc.lines.get(row)).map_or(0, |line| hashed(doc.code(line)))))
    }

    fn found(&self, doc: &DiffDoc, near: usize) -> Option<usize> {
        let held: Vec<u32> = doc.lines.iter().map(|line| hashed(doc.code(line))).collect();
        let agreed = |row: usize, side: &dyn Fn(i32) -> bool| {
            let pairs = self.0.iter().zip(OFFSETS).filter(|(wanted, offset)| **wanted != 0 && side(*offset));
            pairs.filter(|(wanted, offset)| beside(row, *offset).and_then(|row| held.get(row)) == Some(*wanted)).count()
        };
        for (wanted, offset) in self.0.iter().zip(OFFSETS).filter(|(wanted, _)| **wanted != 0) {
            let rows = held.iter().enumerate().filter(|(_, hash)| *hash == wanted).map(|(row, _)| row);
            let scored = rows.map(|row| (beside(row, -offset).map_or(1, |base| agreed(base, &|_| true)), Reverse(row.abs_diff(near)), row));
            let (mut best, mut count) = (None, 0);
            for found in scored {
                count += 1;
                best = best.max(Some(found));
            }
            let Some((score, _, row)) = best.filter(|(score, ..)| *score > 1 || count == 1) else { continue };
            let base = beside(row, -offset).filter(|base| *base < held.len() && score > 1);
            let between = base.filter(|&base| agreed(base, &|offset| offset < 0) > 0 && agreed(base, &|offset| offset > 0) > 0);
            return Some(between.unwrap_or(row));
        }
        None
    }

    pub(super) fn moved(&self, doc: &DiffDoc, place: Place) -> Place {
        let Some(row) = places::file_row(doc, place).filter(|_| self.0 != [0; OFFSETS.len()]) else { return place };
        let found = self.found(doc, row).map_or(0, |found| found as i64 - row as i64);
        places::shifted(doc, place, found)
    }
}
