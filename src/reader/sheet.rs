use super::{
    Action, Choice, Empty,
    flow::Flow,
    page::{Page, View},
    screen::{ALL, centred, sentence},
    state::{At, Open, subject},
    steer::{BAR, SIDE},
};
use crate::{
    diff_doc::{DiffDoc, Kind, Line},
    diff_select::{self, Column},
    diff_text::Face,
    file_view, kit,
    notice::{commits, short},
    scrollbar::Mark,
    theme::*,
    view::{self, Desk, Ui},
};
use crate::theme::px;
use gpui::{AnyElement, Animation, AnimationExt, Context, Div, FontWeight, Stateful, div, prelude::*, rgb};
use std::{ops::Range, time::Duration};

const SPARE: usize = 12;
const LISTED: usize = 8;
const WAIT: Duration = Duration::from_millis(600);
const END: f32 = 96.;
const PICTURE: f32 = 420.;

fn remark(text: String) -> Div {
    div()
        .flex()
        .items_start()
        .gap_2()
        .child(div().pt(px(2.)).child(kit::icon("alert").size(px(12.)).text_color(rgb(palette().text_3))))
        .child(div().flex_1().min_w_0().text_size(px(TEXT_SMALL)).text_color(rgb(palette().text_2)).child(text))
}

fn lane(open: &Open, inner: Div) -> Div {
    div().w_full().flex().flex_shrink_0().justify_center().child(inner.w(px(open.text.frame.width)).flex_shrink_0())
}

fn step(id: &'static str, label: &'static str, tip: &'static str, icon: &'static str, forward: bool, next: bool) -> kit::Btn {
    let button = kit::btn(id, label).small().tip(tip);
    let button = if next { button } else { button.ghost() };
    if forward { button.trailing(icon) } else { button.icon(icon) }
}

pub(super) fn heading(hunk: &str) -> String {
    let mut parts = hunk.splitn(3, "@@");
    let (_, ranges, place) = (parts.next(), parts.next().unwrap_or_default(), parts.next().unwrap_or_default().trim());
    let start = |sign: char| {
        let range = ranges.split_whitespace().find_map(|range| range.strip_prefix(sign))?;
        let mut numbers = range.split(',');
        let first: u32 = numbers.next()?.parse().ok()?;
        (numbers.next() != Some("0")).then_some(first)
    };
    let line = start('+').or_else(|| start('-')).map_or_else(|| "Changes".to_owned(), |line| format!("Line {line}"));
    if place.is_empty() { line } else { format!("{line} · {place}") }
}

pub(super) fn touched_by(count: usize, latest: bool) -> String {
    match (count, latest) {
        (1, _) => "The one commit here that changes this file".to_owned(),
        (count, true) => format!("Latest of {count} commits that change this file"),
        (count, false) => format!("{count} commits here change this file, oldest first"),
    }
}

fn message<T: Desk>(ui: &Ui, open: &Open, cx: &mut Context<T>) -> Option<Div> {
    let words = &ui.reader.message;
    let look = ui.reader.look;
    let written = !words.body.read(cx).text().is_empty();
    let unfolded = ui.reader.unfolded();
    let (label, about) = match &open.at {
        At::Together => {
            let (oid, _) = open.page.as_ref()?.latest.as_ref()?;
            let row = open.rows.iter().find(|row| row.oid == *oid);
            (Some(touched_by(open.touches().len(), true)), row.map_or_else(|| short(oid).to_owned(), said_by))
        }
        At::Commit(_) => (None, said_by(open.commit.as_ref()?)),
    };
    Some(
        div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .max_w(px(look.measure()))
            .children(label.map(|label| kit::label(label).mb(px(2.))))
            .child(words.subject.clone())
            .child(div().text_size(px(look.size as f32 - 1.)).text_color(rgb(palette().text_3)).child(about))
            .when(written && unfolded, |d| d.child(div().pt(px(8.)).child(words.body.clone())))
            .when(written, |d| {
                let label = if unfolded { "Fold the message" } else { "Read the whole message" };
                let fold = view::Action::Reader(Action::Set(Choice::Body, !unfolded));
                d.child(div().flex().child(kit::link("reader-fold", label, fold, cx)))
            }),
    )
}

fn said_by(commit: &crate::repository::Commit) -> String {
    format!("{} · {} · {}", commit.author, view::when(commit.time, &commit.date, view::now()), short(&commit.oid))
}

fn back<T: Desk>(open: &Open, cx: &mut Context<T>) -> Option<Div> {
    if open.at == At::Together || !open.together() {
        return None;
    }
    let oid = open.commit.as_ref().map(|commit| commit.oid.as_str());
    let found = open.resolved.as_ref()?;
    let at = found.commits.iter().position(|commit| Some(commit.as_str()) == oid);
    Some(
        div()
            .flex()
            .items_center()
            .gap_2()
            .ml(px(-8.))
            .mb(px(10.))
            .child(
                kit::btn("reader-all", format!("Back to {}", ALL.to_lowercase()))
                    .small()
                    .ghost()
                    .icon("chevron-left")
                    .tip("Read what all these commits change together (A)")
                    .on(view::Action::Reader(Action::Together), cx),
            )
            .children(at.map(|at| kit::muted(format!("Commit {} of {}", at + 1, found.commits.len())))),
    )
}

fn revisions<T: Desk>(open: &Open, cx: &mut Context<T>) -> Option<Div> {
    if let Some(Err(_)) = &open.touched {
        return open.page.is_some().then(|| kit::muted("The commits that change this file could not be listed."));
    }
    let touches = open.touches();
    if touches.len() < 2 {
        return None;
    }
    let more = touches.len().saturating_sub(LISTED);
    let rows = touches.iter().enumerate().skip(more).map(|(index, touch)| {
        let named = open.rows.iter().find(|row| row.oid == touch.oid).map_or("Not listed yet", |row| subject(&row.subject)).to_owned();
        let here = open.at == At::Commit(touch.oid.clone());
        let clipped = kit::Clipped::default();
        kit::row(("reader-revision", index), here)
            .h(px(TARGET))
            .px(px(8.))
            .gap_2()
            .rounded(px(RADIUS_CHIP))
            .child(div().w(px(18.)).flex_shrink_0().text_size(px(TEXT_SMALL)).text_color(rgb(palette().text_3)).child((index + 1).to_string()))
            .child(kit::fit(named.clone()).size(TEXT_BASE).clipped(&clipped).grow())
            .tooltip(kit::tip_when_clipped(named, &clipped))
            .child(kit::fit(short(&touch.oid).to_owned()).mono().size(TEXT_TINY).color(palette().text_3))
            .on_click({
                let touch = touch.clone();
                cx.listener(move |app, _, w, cx| app.dispatch(view::Action::Reader(Action::Revision(touch.clone())), w, cx))
            })
            .into_any_element()
    });
    Some(
        div()
            .flex()
            .flex_col()
            .max_w(px(620.))
            .ml(px(-8.))
            .child(div().px(px(8.)).pb(px(4.)).child(kit::label(touched_by(touches.len(), false))))
            .when(more > 0, |d| d.child(div().px(px(8.)).child(kit::muted(format!("{} before these, in the list of commits", commits(more))))))
            .children(rows),
    )
}

fn switch<T: Desk>(open: &Open, page: &Page, stuck: bool, cx: &mut Context<T>) -> Div {
    let shown = open.shown();
    let id = |name: &'static str| (name, usize::from(stuck));
    let segment = |name, label, view, tip: &'static str, cx: &mut Context<T>| {
        kit::segment(id(name), label, None, shown == view, view::Action::Reader(Action::Show(view)), cx).tooltip(kit::tip(tip))
    };
    let file = if page.file.status == "Deleted" { "Before" } else { "File" };
    let tip = if page.file.status == "Deleted" { "The file before it was deleted (V)" } else { "The file as it is after these changes (V)" };
    kit::segmented()
        .child(segment("reader-file", file, View::File, tip, cx))
        .when(page.picture.is_some(), |d| d.child(segment("reader-picture", "Picture", View::Picture, "The picture this file draws", cx)))
        .child(segment("reader-diff", "Diff", View::Diff, "Only what changed, old beside new (V)", cx))
}

fn bar<T: Desk>(open: &Open, stuck: bool, cx: &mut Context<T>) -> Option<Stateful<Div>> {
    let index = open.file_index()?;
    let file = open.files().get(index)?;
    let path = file.path.to_string_lossy().into_owned();
    let clipped = kit::Clipped::default();
    Some(
        div()
            .id(("reader-bar", usize::from(stuck)))
            .h(px(BAR))
            .flex_shrink_0()
            .flex()
            .items_center()
            .gap_2()
            .bg(rgb(palette().canvas))
            .border_b_1()
            .border_color(rgb(palette().line))
            .child(div().w(px(open.text.frame.gutter - 8.)).flex().flex_shrink_0().justify_end().pr(px(2.)).child(kit::badge(file.status)))
            .child(
                div()
                    .id(("reader-path", usize::from(stuck)))
                    .min_w_0()
                    .flex()
                    .child(kit::fit(path.clone()).size(13.5).weight(FontWeight::SEMIBOLD).cut(kit::Cut::Start).clipped(&clipped))
                    .tooltip(kit::tip_when_clipped(path, &clipped)),
            )
            .when_some(file.from.as_ref(), |d, from| {
                d.child(kit::fit(kit::moved_from(file.status, from)).size(TEXT_SMALL).color(palette().text_3).cut(kit::Cut::Start))
            })
            .when(file.from.is_none() && matches!(file.status, "Added" | "Deleted" | "Type changed"), |d| {
                d.child(kit::muted(match file.status {
                    "Added" => "New file",
                    "Deleted" => "Deleted",
                    _ => "Changed kind",
                }))
            })
            .children(open.page.as_ref().and_then(|page| page.kind).map(|kind| kit::chip(kit::Chip::Plain, kind)))
            .child(kit::grow())
            .children(open.page.as_ref().map(|page| switch(open, page, stuck, cx))),
    )
}

pub(super) struct Drawn<'a> {
    pub(super) face: Face,
    pub(super) doc: &'a DiffDoc,
    pub(super) flow: &'a Flow,
    pub(super) marks: bool,
    pub(super) number: f32,
}

fn ground(drawn: &Drawn, line: &Line) -> Option<u32> {
    match line.kind {
        Kind::Hunk | Kind::File => Some(palette().panel),
        kind if drawn.doc.file.is_none() => view::diff_background(kind),
        _ => None,
    }
}

fn numbered(drawn: &Drawn, row: usize, part: usize) -> Option<Div> {
    let line = drawn.doc.lines.get(row)?;
    let (face, first) = (&drawn.face, part == 0);
    let number = line.new.or(line.old).filter(|_| first && line.kind.is_code());
    let mark = match drawn.doc.file.as_deref() {
        Some(shown) => file_view::gutter_mark(shown.mark(row).filter(|_| drawn.marks), first, face.marker()),
        None => view::diff_marker(face, if first { line.kind } else { Kind::Context }),
    };
    Some(
        div()
            .h(whole_px(face.line()))
            .flex()
            .flex_shrink_0()
            .items_center()
            .when_some(ground(drawn, line), |d, ground| d.bg(rgb(ground)))
            .when(drawn.number > 0., |d| {
                d.child(
                    div()
                        .w(px(drawn.number))
                        .flex_shrink_0()
                        .pr(px(6.))
                        .flex()
                        .justify_end()
                        .font_family(face.family.clone())
                        .text_size(face.small())
                        .text_color(rgb(palette().text_off))
                        .when_some(number, |d, number| d.child(number.to_string())),
                )
            })
            .child(mark),
    )
}

fn written<T: Desk>(ui: &Ui, drawn: &Drawn, row: usize, part: usize, cx: &Context<T>) -> Option<Div> {
    let (doc, face) = (drawn.doc, &drawn.face);
    let line = doc.lines.get(row)?;
    let shell = div().h(whole_px(face.line())).w_full().flex().items_center().when_some(ground(drawn, line), |d, ground| d.bg(rgb(ground)));
    let quiet = |text: String| kit::fit(text).size(TEXT_SMALL).color(palette().text_3);
    Some(match line.kind {
        Kind::Hunk => shell.child(quiet(heading(doc.text(line)))),
        Kind::File => shell.child(quiet(diff_select::header_path(doc.text(line)).map_or_else(String::new, |path| path.display().to_string()))),
        Kind::Note | Kind::NoNewline => shell.child(quiet(doc.text(line).trim_start_matches("\\ ").to_owned())),
        Kind::Context | Kind::Added | Kind::Deleted => {
            let chosen: Vec<Range<usize>> = diff_select::span(ui, row, Column::Reader).into_iter().collect();
            let changed = if line.kind == Kind::Added { palette().added_hi } else { palette().deleted_hi };
            let marks = view::DiffMarks { chosen: &chosen, found: &[], focus: &[], words: &line.words, changed, syntax: &line.syntax };
            let piece = drawn.flow.piece(doc, row, part);
            let text = doc.code(line).get(piece.clone()).unwrap_or_default();
            let code = view::diff_drawn(face, text, view::diff_clipped(marks.runs(), &piece));
            shell.child(diff_select::cell(ui, row, part, Column::Reader, code, cx))
        }
    })
}

fn code<T: Desk>(ui: &Ui, open: &Open, doc: &DiffDoc, cx: &mut Context<T>) -> Div {
    let text = &open.text;
    let drawn = Drawn { face: super::face(ui), doc, flow: &text.flow, marks: ui.reader.look.marks, number: text.frame.number };
    let line = whole_px(drawn.face.line());
    let rows = text.flow.rows();
    let seen = text.seen();
    let shown = seen.start.saturating_sub(SPARE)..(seen.end + SPARE).min(rows);
    let parts: Vec<(usize, usize)> = shown.clone().filter_map(|visual| text.flow.at(visual)).collect();
    let numbers = parts.iter().filter_map(|&(row, part)| numbered(&drawn, row, part)).collect::<Vec<_>>();
    let lines = parts.iter().filter_map(|&(row, part)| written(ui, &drawn, row, part, &*cx)).collect::<Vec<_>>();
    let lines = div().flex().flex_col().min_w_full().children(lines);
    let column = if ui.reader.look.wrap {
        div().flex_1().min_w_0().overflow_hidden().child(lines).into_any_element()
    } else {
        let mut pan = div()
            .id("reader-pan")
            .flex_1()
            .min_w_0()
            .overflow_x_scroll()
            .track_scroll(&text.pan)
            .child(lines.w(px((text.widest + 2) as f32 * text.frame.cell)));
        pan.style().restrict_scroll_to_axis = Some(true);
        pan.into_any_element()
    };
    div().relative().h(line * rows as f32).child(
        div()
            .absolute()
            .top(line * shown.start as f32)
            .left_0()
            .right_0()
            .flex()
            .child(div().w(px(text.frame.gutter)).flex_shrink_0().flex().flex_col().children(numbers))
            .child(column),
    )
}

fn told(children: impl IntoIterator<Item = AnyElement>) -> Div {
    centred(children).min_h(px(260.)).flex_none()
}

fn waiting() -> AnyElement {
    let late = |part: f32| if part < 0.5 { 0. } else { part * 2. - 1. };
    div()
        .child(kit::muted("Reading the changes…"))
        .with_animation("reader-waiting", Animation::new(WAIT), move |d, part| d.opacity(late(part)))
        .into_any_element()
}

fn again<T: Desk>(open: &Open, text: String, cx: &Context<T>) -> Div {
    let offer = |id, label: String, action| kit::btn(id, label).on(view::Action::Reader(action), cx);
    let lost = open.at == At::Together && open.leaf_problem.is_some();
    let other = open.page.as_ref().filter(|_| open.leaf_problem.is_none()).and_then(|page| {
        let other = if open.shown() == View::Diff { View::File } else { View::Diff };
        page.sheet(other).is_ok().then_some(other)
    });
    told([
        kit::icon("alert").size(px(20.)).text_color(rgb(palette().modified)).into_any_element(),
        sentence(text),
        div()
            .flex()
            .flex_wrap()
            .justify_center()
            .gap_2()
            .when(lost, |d| {
                d.child(kit::btn("reader-first", "Read the first commit").primary().on(view::Action::Reader(Action::ReadFirst), cx))
            })
            .children(other.map(|other| {
                let label = if other == View::Diff { "Show the diff" } else { "Show the file" };
                offer("reader-other-view", label.to_owned(), Action::Show(other))
            }))
            .child(offer("reader-read-again", "Try again".to_owned(), Action::Retry))
            .into_any_element(),
    ])
}

fn nothing_left<T: Desk>(open: &Open, cx: &Context<T>) -> Div {
    let together = open.at == At::Together;
    let (text, about) = match together {
        true => (Empty::Files.text(), "These commits cancel each other out, so nothing differs at the end. Each one can still be read on its own."),
        false => (Empty::Unchanged.text(), "Its message is above. There is nothing else to read in it."),
    };
    told([
        sentence(text.to_owned()),
        kit::muted(about).text_center().max_w(px(420.)).into_any_element(),
        div()
            .when(together, |d| {
                d.child(kit::btn("reader-first", "Read the first commit").primary().on(view::Action::Reader(Action::ReadFirst), cx))
            })
            .into_any_element(),
    ])
}

fn body<T: Desk>(ui: &Ui, open: &Open, cx: &mut Context<T>) -> Div {
    if let Some(text) = open.unread() {
        return again(open, text, cx);
    }
    if open.leaf.is_some() && open.files().is_empty() {
        return nothing_left(open, cx);
    }
    let Some(page) = &open.page else {
        return told([waiting()]);
    };
    if let Some(doc) = open.lines() {
        return code(ui, open, doc, cx);
    }
    let held = ui.images.reader.as_ref().filter(|held| page.image(open.shown()) == Some(&held.request));
    if page.image(open.shown()).is_some() {
        return div().h(px(PICTURE)).flex().children(held.map(crate::image_diff::view));
    }
    let said = page.sheet(open.shown()).ok().and_then(|sheet| sheet.said.clone());
    told([sentence(said.unwrap_or_default())])
}

fn marks(open: &Open) -> Vec<Mark> {
    let text = &open.text;
    let whole = text.sight.head + text.flow.rows() as f32 * text.sight.line + f32::from(px(END));
    let at = |stop: &usize| (text.sight.head + *stop as f32 * text.sight.line) / whole.max(1.);
    text.stops.iter().map(|stop| Mark { at: at(stop), color: palette().modified }).collect()
}

pub(super) fn render<T: Desk>(app: &T, open: &Open, cx: &mut Context<T>) -> Div {
    let ui = app.ui();
    let (quiet, text) = (ui.reader.quiet, &open.text);
    let warnings = open.page.as_ref().and_then(|page| page.sheet(open.shown()).ok()).map(|sheet| sheet.warnings.clone()).unwrap_or_default();
    let gutter = text.frame.gutter;
    let top = text.sight.top;
    let aside = |inner: Div| div().pl(px(gutter)).child(inner);
    let introduction = if quiet { None } else { message(ui, open, cx) };
    let back = if quiet { None } else { back(open, cx) };
    let revisions = if quiet { None } else { revisions(open, cx) };
    let spoken = introduction.is_some() || revisions.is_some() || back.is_some();
    let head = div()
        .flex_shrink_0()
        .flex()
        .flex_col()
        .pt(px(if spoken { 24. } else { 6. }))
        .children(back.map(|back| lane(open, aside(back))))
        .children(introduction.map(|message| lane(open, aside(message.pb(px(18.))))))
        .children(revisions.map(|revisions| lane(open, aside(revisions.pb(px(18.))))))
        .children(bar(open, false, cx).map(|bar| lane(open, div().child(bar))))
        .children((!warnings.is_empty()).then(|| {
            lane(open, aside(div().py(px(8.)).flex().flex_col().gap_1().children(warnings.into_iter().map(remark))))
        }))
        .child(div().h(px(8.)));
    let stuck = (text.sight.head > 0. && top > text.sight.head - f32::from(px(BAR)) && open.page.is_some())
        .then(|| bar(open, true, cx))
        .flatten();
    let (measured, pending, desk) = (text.head.clone(), text.landing.is_some(), cx.entity().downgrade());
    let (wheel, press) = (text.steered.clone(), text.steered.clone());
    let body = body(ui, open, cx);
    let pan = (!ui.reader.look.wrap && open.lines().is_some()).then(|| kit::scrollbar("reader-sideways", &text.pan).within(&text.scroll).horizontal());
    div()
        .flex_1()
        .min_w_0()
        .min_h_0()
        .relative()
        .flex()
        .flex_col()
        .overflow_hidden()
        .capture_any_mouse_down(move |_, _, _| press.set(true))
        .child(
            div()
                .id("reader-sheet")
                .flex_1()
                .min_h_0()
                .px(px(SIDE))
                .overflow_y_scroll()
                .track_scroll(&text.scroll)
                .on_scroll_wheel(move |_, _, _| wheel.set(true))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .on_children_prepainted(move |bounds, _, cx| {
                            let Some(height) = bounds.first().map(|bounds| f32::from(bounds.size.height)) else { return };
                            if height != measured.replace(height) || pending {
                                let _ = desk.update(cx, |_, cx| cx.notify());
                            }
                        })
                        .child(head)
                        .child(lane(open, body))
                        .child(div().h(px(END)).flex_shrink_0()),
                ),
        )
        .children(stuck.map(|bar| div().absolute().top_0().left_0().right_0().block_mouse_except_scroll().px(px(SIDE)).bg(rgb(palette().canvas)).child(lane(open, div().child(bar)))))
        .child(kit::scrollbar("reader-scrollbar", &text.scroll).marks(if ui.reader.look.marks { marks(open) } else { Vec::new() }))
        .children(pan)
}

pub(super) fn foot<T: Desk>(open: &Open, cx: &mut Context<T>) -> Div {
    let text = &open.text;
    let offer = |forward| text.step(forward).is_some();
    let place = match (text.stops.len(), text.change()) {
        (0, _) => "No changes marked".to_owned(),
        (count, Some(at)) => format!("Change {} of {count}", at + 1),
        (1, None) => "1 change".to_owned(),
        (count, None) => format!("{count} changes"),
    };
    let (count, at) = (open.files().len(), open.file_index());
    let files = at.map_or_else(|| "No files".to_owned(), |at| format!("File {} of {count}", at + 1));
    let (forward, beyond) = (offer(true), open.beside(true).is_some());
    let wide = text.frame.roomy;
    let action = |action| view::Action::Reader(action);
    let label = |full: &'static str, brief: &'static str| if wide { full } else { brief };
    let next_change = step("reader-next-change", label("Next change", "Next"), "Next change (⌥↓)", "chevron-down", true, forward);
    let next_file = step("reader-next-file", label("Next file", "Next"), "Next file (⌥→)", "chevron-right", true, beyond && !forward);
    let said = |text: String| div().min_w(px(86.)).flex().justify_center().child(kit::muted(text));
    div()
        .h(px(40.))
        .flex_shrink_0()
        .px_3()
        .flex()
        .items_center()
        .gap_1()
        .bg(rgb(palette().panel))
        .border_t_1()
        .border_color(rgb(palette().line))
        .child(
            step("reader-previous-change", label("Previous change", "Previous"), "Previous change (⌥↑)", "chevron-up", false, false)
                .enabled(offer(false))
                .on(action(Action::NextChange(false)), cx),
        )
        .child(said(place))
        .child(next_change.enabled(forward).on(action(Action::NextChange(true)), cx))
        .child(kit::grow())
        .child(
            step("reader-previous-file", label("Previous file", "Previous"), "Previous file (⌥←)", "chevron-left", false, false)
                .enabled(open.beside(false).is_some())
                .on(action(Action::NextFile(false)), cx),
        )
        .child(said(files))
        .child(next_file.enabled(beyond).on(action(Action::NextFile(true)), cx))
}

