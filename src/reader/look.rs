use crate::diff_text::Face;
use serde::{Deserialize, Serialize};

pub(crate) const SMALLEST: u32 = 11;
pub(crate) const LARGEST: u32 = 22;
const SIZE: u32 = 13;
const LETTERS: f32 = 37.;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Choice {
    Wrap,
    Numbers,
    Marks,
    Body,
    Column,
    Whole,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Look {
    pub(crate) size: u32,
    pub(crate) wrap: bool,
    pub(crate) numbers: bool,
    pub(crate) marks: bool,
    pub(crate) body: bool,
    pub(crate) column: bool,
    pub(crate) whole: bool,
}

impl Default for Look {
    fn default() -> Self {
        Self { size: SIZE, wrap: true, numbers: true, marks: true, body: true, column: true, whole: false }
    }
}

impl Look {
    pub(crate) fn sanitized(self) -> Self {
        Self { size: self.size.clamp(SMALLEST, LARGEST), ..self }
    }

    pub(crate) fn on(&self, choice: Choice) -> bool {
        match choice {
            Choice::Wrap => self.wrap,
            Choice::Numbers => self.numbers,
            Choice::Marks => self.marks,
            Choice::Body => self.body,
            Choice::Column => self.column,
            Choice::Whole => self.whole,
        }
    }

    pub(super) fn set(&mut self, choice: Choice, on: bool) {
        match choice {
            Choice::Wrap => self.wrap = on,
            Choice::Numbers => self.numbers = on,
            Choice::Marks => self.marks = on,
            Choice::Body => self.body = on,
            Choice::Column => self.column = on,
            Choice::Whole => self.whole = on,
        }
    }

    pub(super) fn resized(&self, by: i32) -> Option<u32> {
        let size = self.size.saturating_add_signed(by).clamp(SMALLEST, LARGEST);
        (size != self.size).then_some(size)
    }

    pub(super) fn face(&self, chosen: &Face) -> Face {
        Face { family: chosen.family.clone(), size: self.size, tab: chosen.tab, numbers: self.numbers }
    }

    pub(super) fn subject(&self) -> crate::view::commit_input::Look {
        let size = self.size as f32 + 6.;
        crate::view::commit_input::Look { size, line: (size * 1.4).round(), weight: gpui::FontWeight::SEMIBOLD, secondary: false }
    }

    pub(super) fn body(&self) -> crate::view::commit_input::Look {
        let size = self.size as f32 + 1.;
        crate::view::commit_input::Look { size, line: (size * 1.6).round(), weight: gpui::FontWeight::NORMAL, secondary: false }
    }

    pub(crate) fn measure(&self) -> f32 {
        ((self.size as f32 + 1.) * 33.).round()
    }

    pub(super) fn message_measure(&self) -> f32 {
        (self.body().size * LETTERS).round()
    }
}
