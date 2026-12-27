use super::asking::Outgoing;
use crate::{
    diff_text::expanded,
    kit,
    navigate::Action as Keyed,
    theme::{px, *},
    view::{Desk, Ui, wide},
};
use gpui::{Context, Div, FontWeight, Pixels, UniformListScrollHandle, Window, div, point, prelude::*, rgb, uniform_list};
use std::{cell::RefCell, ops::Range, rc::Rc};

const LINE: f32 = 18.;
const EDGE: f32 = 20.;
const LEAST: usize = 24;
const TITLES: [&str; 3] = ["Instruction", "Material", "The form of the answer"];

#[derive(Clone, Debug, PartialEq, Eq)]
enum Row {
    Title(&'static str),
    Text(Range<usize>),
}

#[derive(Default)]
struct Laid {
    columns: usize,
    rows: Rc<Vec<Row>>,
}

pub(super) struct Exact {
    whole: String,
    shown: Rc<str>,
    starts: [usize; 3],
    laid: RefCell<Laid>,
    scroll: UniformListScrollHandle,
}

fn folded(shown: &str, starts: &[usize; 3], columns: usize) -> Vec<Row> {
    let mut rows = Vec::new();
    let mut at = 0;
    for line in shown.split_inclusive('\n') {
        if let Some(part) = starts.iter().position(|start| *start == at) {
            rows.push(Row::Title(TITLES[part]));
        }
        let text = line.strip_suffix('\n').unwrap_or(line);
        let (mut from, mut used, mut gap) = (0, 0, None);
        for (index, c) in text.char_indices() {
            let width = if wide(c) { 2 } else { 1 };
            if used + width > columns {
                let (cut, rest) = gap.take().filter(|(_, before)| *before * 2 > columns).map_or((index, 0), |(cut, before)| (cut, used - before));
                rows.push(Row::Text(at + from..at + cut));
                (from, used) = (cut, rest);
            }
            used += width;
            if c == ' ' {
                gap = Some((index + 1, used));
            }
        }
        rows.push(Row::Text(at + from..at + text.len()));
        at += line.len();
    }
    rows
}

impl Exact {
    pub(super) fn new(outgoing: &Outgoing) -> Self {
        let parts = [outgoing.instruction.as_str(), outgoing.input.as_str(), outgoing.form].map(|part| expanded(part, 4));
        let starts = [0, parts[0].len() + 1, parts[0].len() + parts[1].len() + 2];
        let shown = Rc::from(parts.iter().filter(|part| !part.is_empty()).map(|part| format!("{part}\n")).collect::<String>());
        Self { whole: outgoing.whole(), shown, starts, laid: RefCell::default(), scroll: UniformListScrollHandle::new() }
    }

    pub(super) fn text(&self) -> &str {
        &self.whole
    }

    fn rows(&self, columns: usize) -> Rc<Vec<Row>> {
        let mut laid = self.laid.borrow_mut();
        if laid.columns != columns {
            *laid = Laid { columns, rows: Rc::new(folded(&self.shown, &self.starts, columns)) };
        }
        laid.rows.clone()
    }

    pub(super) fn key(&self, action: Keyed) {
        let state = self.scroll.0.borrow();
        let list = &state.base_handle;
        let (top, height, most) = (-f32::from(list.offset().y), f32::from(list.bounds().size.height), f32::from(list.max_offset().y));
        let wanted = match action {
            Keyed::Step(by) => top + by as f32 * f32::from(whole_px(LINE)) * 3.,
            Keyed::Page(by) => top + by as f32 * height * 0.9,
            Keyed::Home | Keyed::First => 0.,
            Keyed::End | Keyed::Last => most,
            _ => return,
        };
        list.set_offset(point(list.offset().x, Pixels::from(-wanted.clamp(0., most))));
    }

    pub(super) fn render<T: Desk>(&self, ui: &Ui, window: &Window, cx: &Context<T>) -> Div {
        let (_, room, _) = ui.columns_drawn(unzoomed(window.viewport_size().width));
        let cell = crate::find::cell(ui, cx).map_or(8., f32::from).max(1.);
        let columns = ((f32::from(px(room - EDGE * 2.)) / cell) as usize).max(LEAST);
        let (rows, shown) = (self.rows(columns), self.shown.clone());
        let face = ui.diff_text.face.clone();
        let list = uniform_list("split-exact-lines", rows.len(), move |range, _, _| {
            range
                .map(|at| {
                    let line = div().w_full().h(whole_px(LINE)).px(px(EDGE)).flex().items_center().whitespace_nowrap();
                    match &rows[at] {
                        Row::Title(title) => {
                            line.bg(rgb(palette().raised)).text_size(px(TEXT_SMALL)).font_weight(FontWeight::SEMIBOLD).text_color(rgb(palette().text_2)).child(*title)
                        }
                        Row::Text(range) => {
                            line.font_family(face.family.clone()).text_size(face.text()).text_color(rgb(palette().text)).child(shown[range.clone()].to_owned())
                        }
                    }
                })
                .collect::<Vec<_>>()
        })
        .track_scroll(&self.scroll)
        .flex_1()
        .min_h_0();
        div().flex_1().min_h_0().relative().flex().flex_col().child(list).child(kit::scrollbar("split-exact-scrollbar", &self.scroll))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(shown: &str, columns: usize) -> Vec<String> {
        let whole = format!("{shown}\nmaterial\nform\n");
        let starts = [0, shown.len() + 1, shown.len() + 10];
        let each = folded(&whole, &starts, columns).into_iter().map(|row| match row {
            Row::Title(title) => format!("# {title}"),
            Row::Text(range) => whole[range].to_owned(),
        });
        each.collect()
    }

    #[test]
    fn the_exact_text_is_folded_without_losing_or_adding_a_character() {
        assert_eq!(read("one two\n\nthree", 5), ["# Instruction", "one ", "two", "", "three", "# Material", "mater", "ial", "# The form of the answer", "form"]);
        assert_eq!(read("日本語x", 4)[1..3], ["日本", "語x"]);
    }
}
