use super::{
    Action, Choice, Empty, Scope,
    flow::Flow,
    look::Look,
    page::{Page, UNCHANGED, View},
    prose,
    screen::{ALL, centred, sentence},
    shelf::Keeping,
    state::{At, Open, subject},
    steer::{ABOUT, BAR, END, REST, SIDE},
    telling::Cited,
    trail::Mode,
};
use crate::{
    diff_doc::{DiffDoc, Kind, Line},
    diff_select::{self, Column},
    diff_text::Face,
    file_view,
    find::{self, Pane, Surface},
    kit,
    notice::{commits, short},
    scrollbar::Mark,
    theme::*,
    view::{self, Desk, Ui},
};
use crate::theme::px;
use gpui::{AnyElement, Animation, AnimationExt, Context, Div, FontWeight, Stateful, Window, div, prelude::*, rgb};
use std::{ops::Range, time::Duration};

const SPARE: usize = 12;
const LISTED: usize = 8;
const WAIT: Duration = Duration::from_millis(600);
const PICTURE: f32 = 420.;
const TINT: u8 = 0x2e;
const WRITTEN: &str = "AI walkthrough";
const PROOF: &str = "A numbered reference opens what a claim rests on. It shows where to look and does not prove the claim.";
const KEPT: &str = "The article is saved on this computer.";
const UNKEPT: &str = "The article is not saved. It is gone once this tab closes.";
const OUTDATED: &str = "Changes updated";
const UNREADABLE: &str = "Changes not available";
const BEFORE: &str = "The article is about the commits as they were, and its sources cannot be opened from here.";
const SINCE: &str = "The commits changed after this was written, so it may no longer describe them, and its sources cannot be opened from here.";
const EARLIER: &str = "The file as this commit left it. Later commits here may change it again.";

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

pub(super) fn earlier(count: usize) -> String {
    if count == 1 { "1 earlier commit".to_owned() } else { format!("{count} earlier commits, oldest first") }
}

pub(super) fn further(count: usize) -> String {
    match count {
        1 => "1 change is further down, past the part shown here.".to_owned(),
        _ => format!("{count} changes are further down, past the part shown here."),
    }
}

impl Open {
    pub(super) fn about(&self) -> String {
        let said = |oid: &str, words: &str| [short(oid), subject(words)].join(" ");
        match &self.at {
            At::Together => match self.page.as_ref().and_then(|page| page.latest.as_ref()) {
                Some((oid, message)) => format!("{ALL} · latest {}", said(oid, &message.subject)),
                None => ALL.to_owned(),
            },
            At::Commit(oid) => {
                let listed = self.resolved.as_ref().map_or(&[][..], |found| found.commits.as_slice());
                let at = listed.iter().position(|commit| commit == oid).filter(|_| listed.len() > 1);
                let row = self.commit.as_ref().or_else(|| self.rows.iter().find(|row| row.oid == *oid));
                let parts = [
                    Some(format!("Commit {}", short(oid))),
                    at.map(|at| format!("{} of {}", at + 1, listed.len())),
                    row.map(|row| subject(&row.subject).to_owned()),
                ];
                parts.into_iter().flatten().collect::<Vec<_>>().join(" · ")
            }
        }
    }

    pub(super) fn copied(&self) -> &'static str {
        if self.mode == Mode::Chapters && !self.tells() { "Copy the whole message (⇧⌘C)" } else { "Copy section (⇧⌘C)" }
    }

    fn before_the_tip(&self) -> bool {
        let At::Commit(oid) = &self.at else { return false };
        let branch = matches!(self.scope, Scope::Branch { .. } | Scope::Pushed { .. });
        branch && self.resolved.as_ref().and_then(|found| found.commits.last()).is_some_and(|last| last != oid)
    }

    pub(super) fn hidden(&self) -> usize {
        self.page.as_ref().map_or(0, |page| page.hidden(self.shown()))
    }

    pub(super) fn counted(&self) -> String {
        let (count, hidden) = (self.text.stops.len(), self.hidden());
        let here = match (count, self.text.change()) {
            (0, _) if hidden > 0 => "No changes in this part".to_owned(),
            (0, _) => "No changes marked".to_owned(),
            (count, Some(at)) => format!("Change {} of {count}", at + 1),
            (1, None) => "1 change".to_owned(),
            (count, None) => format!("{count} changes"),
        };
        if hidden > 0 && count > 0 { format!("{here}, {hidden} further down") } else { here }
    }
}

impl Open {
    pub(super) fn since(&self) -> Option<(&'static str, String)> {
        let empty = self.resolved.as_ref().is_some_and(|found| found.commits.is_empty());
        match &self.problem {
            _ if !self.outdated() => None,
            Some(problem) => Some((UNREADABLE, format!("{} {BEFORE}", problem.text()))),
            None if empty => Some((OUTDATED, format!("There are no commits left to read here, as after a push or a merge. {BEFORE}"))),
            None => Some((OUTDATED, SINCE.to_owned())),
        }
    }
}

impl super::State {
    pub(crate) fn since(&self) -> Option<String> {
        self.open.as_ref()?.since().map(|(_, why)| why)
    }

    pub(crate) fn about(&self) -> Option<String> {
        self.open.as_ref().map(Open::about)
    }

    pub(crate) fn counted(&self) -> Option<String> {
        self.open.as_ref().map(Open::counted)
    }

    pub(crate) fn before_the_tip(&self) -> bool {
        self.open.as_ref().is_some_and(Open::before_the_tip)
    }

    pub(crate) fn back_to(&self) -> Option<&'static str> {
        self.open.as_ref()?.back_to().map(|(label, _)| label)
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
            .max_w(px(look.message_measure()))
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

pub(super) fn said_by(commit: &crate::repository::Commit) -> String {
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
    let introduced = open.at == At::Together && open.page.as_ref().is_some_and(|page| page.latest.is_some());
    let listed = touches.len() - usize::from(introduced);
    let more = listed.saturating_sub(LISTED);
    let heading = if introduced { earlier(listed) } else { touched_by(listed, false) };
    let rows = touches[..listed].iter().enumerate().skip(more).map(|(index, touch)| {
        let named = open.rows.iter().find(|row| row.oid == touch.oid).map_or("Not listed yet", |row| subject(&row.subject)).to_owned();
        let here = open.at == At::Commit(touch.oid.clone());
        let clipped = kit::Clipped::default();
        let action = view::Action::Reader(Action::Revision(touch.clone()));
        kit::pressable(kit::row(("reader-revision", index), here).focusable().focus(kit::ring_clear), action, cx)
            .h(px(TARGET))
            .px(px(8.))
            .gap_2()
            .rounded(px(RADIUS_CHIP))
            .child(div().w(px(18.)).flex_shrink_0().text_size(px(TEXT_SMALL)).text_color(rgb(palette().text_3)).child((index + 1).to_string()))
            .child(kit::fit(named.clone()).size(TEXT_BASE).clipped(&clipped).grow())
            .tooltip(kit::tip_when_clipped(named, &clipped))
            .child(kit::fit(short(&touch.oid).to_owned()).mono().size(TEXT_TINY).color(palette().text_3))
            .into_any_element()
    });
    Some(
        div()
            .flex()
            .flex_col()
            .max_w(px(620.))
            .ml(px(-8.))
            .child(div().px(px(8.)).pb(px(4.)).child(kit::label(heading)))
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
    let (written, deleted) = (page.prose.is_some(), page.file.status == "Deleted");
    let file = if written { "Source" } else if deleted { "Before" } else { "File" };
    let tip = match (written, deleted) {
        (true, true) => "The text as it was written before it was deleted (P)",
        (true, false) => "The text as it is written after these changes (P)",
        (false, true) => "The file before it was deleted (V)",
        (false, false) => "The file as it is after these changes (V)",
    };
    let laid = if deleted { "The document before it was deleted (P)" } else { "The document laid out for reading (P)" };
    kit::segmented()
        .when(written, |d| d.child(segment("reader-preview", "Preview", View::Preview, laid, cx)))
        .child(segment("reader-file", file, View::File, tip, cx))
        .when(page.picture.is_some(), |d| d.child(segment("reader-picture", "Picture", View::Picture, "The picture this file draws", cx)))
        .child(segment("reader-diff", "Diff", View::Diff, "Only what changed, old beside new (V)", cx))
}

fn about<T: Desk>(open: &Open, stuck: bool, quiet: bool, cx: &mut Context<T>) -> Div {
    let id = |name: &'static str| (name, usize::from(stuck));
    let (words, clipped) = (open.about(), kit::Clipped::default());
    let tip = if quiet { "Leave Focus and go to the message" } else { "Go to the message" };
    let tip = move |whole: String| format!("{whole}\n{tip}");
    div()
        .h(px(ABOUT))
        .flex_shrink_0()
        .flex()
        .items_start()
        .gap_3()
        .pl(px(open.text.frame.gutter))
        .child(
            kit::pressable(
                div()
                    .id(id("reader-about"))
                    .min_w_0()
                    .flex()
                    .cursor_pointer()
                    .rounded(px(RADIUS_CHIP))
                    .focusable()
                    .focus(kit::ring_clear)
                    .child(kit::fit(words.clone()).size(TEXT_SMALL).color(palette().text_2).clipped(&clipped))
                    .tooltip(kit::tip(tip(words))),
                view::Action::Reader(Action::Message),
                cx,
            ),
        )
        .when(open.at != At::Together && open.together(), |d| {
            let all = view::Action::Reader(Action::Together);
            d.child(kit::link(id("reader-about-all"), format!("Back to {}", ALL.to_lowercase()), all, cx).min_h_0())
        })
}

fn bar<T: Desk>(open: &Open, stuck: bool, quiet: bool, cx: &mut Context<T>) -> Option<Stateful<Div>> {
    let file = open.current()?;
    let path = file.path.to_string_lossy().into_owned();
    let clipped = kit::Clipped::default();
    let told = (stuck || quiet).then(|| about(open, stuck, quiet, cx));
    let named = div()
        .h(px(BAR))
        .flex_shrink_0()
        .flex()
        .items_center()
        .gap_2()
        .child(div().w(px(open.text.frame.gutter - 8.)).flex().flex_shrink_0().justify_end().pr(px(2.)).map(|d| match file.status {
            UNCHANGED => d.child(kit::icon("file").text_color(rgb(palette().text_3))),
            status => d.child(kit::badge(status)),
        }))
        .child(
            div()
                .id(("reader-path", usize::from(stuck)))
                .min_w_0()
                .flex()
                .child(kit::fit(path.clone()).size(13.5).weight(FontWeight::SEMIBOLD).cut(kit::Cut::Start).clipped(&clipped))
                .tooltip(kit::tip_when_clipped(path, &clipped)),
        )
        .when_some(file.from.as_ref(), |d, from| {
            d.child(kit::muted(kit::moved(file.status)).flex_shrink_0().whitespace_nowrap())
                .child(kit::fit(from.to_string_lossy().into_owned()).size(TEXT_SMALL).color(palette().text_3).cut(kit::Cut::Start))
        })
        .when(file.from.is_none() && matches!(file.status, "Added" | "Deleted" | "Type changed"), |d| {
            d.child(kit::muted(match file.status {
                "Added" => "New file",
                "Deleted" => "Deleted",
                _ => "Changed kind",
            }))
        })
        .when(open.guest.is_some(), |d| d.child(kit::muted("Not changed here").flex_shrink_0().whitespace_nowrap()))
        .when(open.before_the_tip(), |d| {
            let chip = kit::chip(kit::Chip::Plain, "Before the tip").id(("reader-earlier", usize::from(stuck)));
            d.child(chip.tooltip(kit::tip(EARLIER)))
        })
        .children(open.page.as_ref().and_then(|page| page.kind).map(|kind| kit::chip(kit::Chip::Plain, kind)))
        .when(open.partial(), |d| d.child(kit::chip(kit::Chip::Plain, "First 1 MiB only")))
        .child(kit::grow())
        .children(open.back_to().map(|(label, tip)| {
            kit::btn(("reader-home", usize::from(stuck)), label)
                .small()
                .ghost()
                .icon("chevron-left")
                .tip(tip)
                .on(view::Action::Reader(Action::Return), cx)
        }))
        .children(open.page.as_ref().map(|page| switch(open, page, stuck, cx)));
    Some(
        div()
            .id(("reader-bar", usize::from(stuck)))
            .flex_shrink_0()
            .flex()
            .flex_col()
            .bg(rgb(palette().canvas))
            .border_b_1()
            .border_color(rgb(palette().line))
            .child(named)
            .children(told),
    )
}

pub(super) struct Drawn<'a> {
    pub(super) face: Face,
    pub(super) doc: &'a DiffDoc,
    pub(super) flow: &'a Flow,
    pub(super) marks: bool,
    pub(super) number: f32,
    pub(super) cell: f32,
    pub(super) cited: Option<&'a Cited>,
}

fn ground(drawn: &Drawn, row: usize, line: &Line) -> Option<u32> {
    let ground = match line.kind {
        Kind::Hunk | Kind::File => Some(palette().panel),
        kind if drawn.doc.file.is_none() => view::diff_background(kind),
        _ => None,
    };
    if drawn.cited.is_some_and(|cited| cited.holds(drawn.doc, row)) { Some(tinted(ground)) } else { ground }
}

pub(super) fn tinted(ground: Option<u32>) -> u32 {
    blend(ground.unwrap_or(palette().canvas), palette().accent, TINT)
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
            .when_some(ground(drawn, row, line), |d, ground| d.bg(rgb(ground)))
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
    let shell = div().h(whole_px(face.line())).w_full().flex().items_center().when_some(ground(drawn, row, line), |d, ground| d.bg(rgb(ground)));
    let quiet = |text: String| kit::fit(text).size(TEXT_SMALL).color(palette().text_3);
    Some(match line.kind {
        Kind::Hunk => shell.child(quiet(heading(doc.text(line)))),
        Kind::File => shell.child(quiet(diff_select::header_path(doc.text(line)).map_or_else(String::new, |path| path.display().to_string()))),
        Kind::Note | Kind::NoNewline => shell.child(quiet(doc.text(line).trim_start_matches("\\ ").to_owned())),
        Kind::Context | Kind::Added | Kind::Deleted => {
            let chosen: Vec<Range<usize>> = diff_select::span(ui, row, Column::Reader).into_iter().collect();
            let changed = if line.kind == Kind::Added { palette().added_hi } else { palette().deleted_hi };
            let (found, focus) = find::marks_on(ui, Surface::Reader, Pane::Diff, row);
            let marks = view::DiffMarks { chosen: &chosen, found: &found, focus: &focus, words: &line.words, changed, syntax: &line.syntax };
            let piece = drawn.flow.piece(doc, row, part);
            let text = doc.code(line).get(piece.clone()).unwrap_or_default();
            let hang = drawn.flow.hang(row, part) as f32 * drawn.cell;
            let code = view::diff_drawn(face, text, view::diff_clipped(marks.runs(), &piece)).when(hang > 0., |d| d.pl(px(hang)));
            shell.child(diff_select::cell(ui, row, part, Column::Reader, code, cx))
        }
    })
}

fn code<T: Desk>(ui: &Ui, open: &Open, doc: &DiffDoc, cx: &mut Context<T>) -> Div {
    let text = &open.text;
    let drawn = Drawn { face: super::face(ui), doc, flow: &text.flow, marks: ui.reader.look.marks, number: text.frame.number, cell: text.frame.cell, cited: open.cited() };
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

pub(super) fn told(children: impl IntoIterator<Item = AnyElement>) -> Div {
    centred(children).min_h(px(260.)).flex_none().flex_basis(gpui::auto())
}

fn past<T: Desk>(count: usize, id: &'static str, cx: &Context<T>) -> Div {
    let diff = kit::link(id, "Show the diff", view::Action::Reader(Action::Show(View::Diff)), cx);
    div().pl(px(20.)).flex().items_center().gap_2().child(kit::muted(further(count))).child(diff)
}

fn rest<T: Desk>(open: &Open, cx: &Context<T>) -> Div {
    let hidden = open.hidden();
    let name = if open.shown() == View::Diff { "diff" } else { "file" };
    let long = !open.partial();
    let said = match long {
        true => "This document is too long to lay out whole. The rest of it is in Source.".to_owned(),
        false => format!("The {name} goes on from here. Only its first 1 MiB is shown."),
    };
    div()
        .h(px(REST))
        .flex_shrink_0()
        .overflow_hidden()
        .pl(px(open.text.frame.gutter))
        .pt(px(14.))
        .flex()
        .flex_col()
        .child(remark(said))
        .when(long, |d| d.child(div().pl(px(20.)).flex().child(kit::link("reader-rest-source", "Show the source", view::Action::Reader(Action::Show(View::File)), cx))))
        .when(hidden > 0, |d| d.child(past(hidden, "reader-rest-diff", cx)))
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

fn body<T: Desk>(ui: &Ui, open: &Open, window: &Window, cx: &mut Context<T>) -> Div {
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
        let text = code(ui, open, doc, cx);
        return div().flex().flex_col().child(text.flex_shrink_0()).when(open.partial(), |d| d.child(rest(open, cx)));
    }
    if let Some(prose) = open.prose() {
        let text = prose::body(ui, open, prose, window, cx);
        return div().flex().flex_col().child(text.flex_shrink_0()).when(open.goes_on(), |d| d.child(rest(open, cx)));
    }
    let held = ui.images.reader.as_ref().filter(|held| page.image(open.shown()) == Some(&held.request));
    if page.image(open.shown()).is_some() {
        return div().h(px(PICTURE)).flex().children(held.map(crate::image_diff::view));
    }
    let said = page.sheet(open.shown()).ok().and_then(|sheet| sheet.said.clone());
    told([sentence(said.unwrap_or_default())])
}

fn marks(open: &Open, look: &Look) -> Vec<Mark> {
    open.marked(look).into_iter().map(|at| Mark { at, color: palette().modified }).collect()
}

fn unread<T: Desk>(open: &Open, text: String, cx: &Context<T>) -> Div {
    told([
        kit::icon("alert").size(px(20.)).text_color(rgb(palette().modified)).into_any_element(),
        sentence(text),
        div()
            .flex()
            .flex_wrap()
            .justify_center()
            .gap_2()
            .children(open.chapter_beside(true).map(|_| {
                kit::btn("reader-chapter-after", "Next chapter").on(view::Action::Reader(Action::NextFile(true)), cx)
            }))
            .child(kit::btn("reader-read-again", "Try again").on(view::Action::Reader(Action::Retry), cx))
            .into_any_element(),
    ])
}

fn ended<T: Desk>(open: &Open, cx: &Context<T>) -> Option<Div> {
    let failed = open.chapter()?.group.is_err();
    let next = open.chapter_beside(true);
    if next.is_none() && !failed {
        return None;
    }
    let named = next.map(|oid| open.rows.iter().find(|row| row.oid == *oid).map_or("Next chapter", |row| subject(&row.subject)).to_owned());
    Some(
        div()
            .mt(px(36.))
            .pt(px(16.))
            .border_t_1()
            .border_color(rgb(palette().line))
            .flex()
            .flex_col()
            .items_start()
            .gap_2()
            .when(failed, |d| d.child(kit::btn("reader-read-again", "Try again").on(view::Action::Reader(Action::Retry), cx)))
            .children(named.map(|named| {
                let next = view::Action::Reader(Action::NextFile(true));
                div().flex().flex_col().items_start().child(kit::label("Next chapter")).child(kit::link("reader-onwards", named, next, cx))
            })),
    )
}

fn chapter<T: Desk>(ui: &Ui, open: &Open, window: &Window, cx: &mut Context<T>) -> Div {
    if let Some(text) = open.chapter_trouble() {
        return unread(open, text, cx);
    }
    let Some(prose) = open.prose() else { return told([waiting()]) };
    let text = prose::body(ui, open, prose, window, cx);
    let last = if open.tells() { closing(open) } else { ended(open, cx) };
    div().flex().flex_col().child(text.flex_shrink_0()).children(last)
}

fn closing(open: &Open) -> Option<Div> {
    let told = open.telling()?;
    let cut = told.cut.then(|| remark("The article was too long to lay out whole, so part of it is left out.".to_owned()).mt(px(24.)));
    let record = told.record.as_ref().map(|record| {
        let row = |(name, lines): (&'static str, Vec<String>)| {
            let lines = lines.into_iter().map(|line| div().text_size(px(TEXT_SMALL)).line_height(px(18.)).text_color(rgb(palette().text_2)).child(line));
            div()
                .flex()
                .items_start()
                .gap_3()
                .child(div().w(px(84.)).flex_shrink_0().text_size(px(TEXT_SMALL)).line_height(px(18.)).text_color(rgb(palette().text_3)).child(name))
                .child(div().flex_1().min_w_0().flex().flex_col().gap(px(2.)).children(lines))
        };
        let title = div().text_size(px(TEXT_BASE)).font_weight(FontWeight::SEMIBOLD).child("How this was written");
        let rows = div().flex().flex_col().gap_2().children(record.told().into_iter().map(row));
        div().mt(px(40.)).pt(px(16.)).border_t_1().border_color(rgb(palette().line)).flex().flex_col().gap(px(10.)).child(title).child(rows)
    });
    (cut.is_some() || record.is_some()).then(|| div().children(cut).children(record))
}

fn kinds<T: Desk>(open: &Open, cx: &mut Context<T>) -> Option<Div> {
    open.walkthrough.as_ref()?;
    let tells = open.tells();
    let kind = |id, label, on: bool, tip: &'static str, cx: &mut Context<T>| {
        kit::segment(id, label, None, tells == on, view::Action::Reader(Action::Tell(on)), cx).tooltip(kit::tip(tip))
    };
    let kinds = kit::segmented()
        .child(kind("reader-original", "Original commits", false, "One chapter for each commit, as it was written", cx))
        .child(kind("reader-told", "AI walkthrough", true, "The article written from these changes", cx));
    Some(div().flex().child(kinds))
}

fn credited<T: Desk>(ui: &Ui, open: &Open, cx: &mut Context<T>) -> Option<Div> {
    let told = open.telling()?;
    let small = |text: String, ink: u32| div().text_size(px(TEXT_SMALL)).text_color(rgb(ink)).child(text);
    let label = div()
        .flex()
        .items_center()
        .gap(px(6.))
        .flex_shrink_0()
        .child(kit::icon("pencil").size(px(12.)).text_color(rgb(palette().accent)))
        .child(small(WRITTEN.to_owned(), palette().text).font_weight(FontWeight::SEMIBOLD));
    let offered = super::proposal::offered(open).is_none();
    let again = if offered {
        Some(kit::btn("reader-told-again", "Generate again").small().on(view::Action::Reader(Action::Propose(super::Step::Open)), cx))
    } else {
        open.problem.as_ref().map(|_| kit::btn("reader-told-retry", "Try again").small().on(view::Action::Reader(Action::Retry), cx))
    };
    let saved = matches!(told.kept, Keeping::Here(_));
    let shelf = view::Action::Reader(Action::Shelf(super::Shelve::Open));
    let kept = div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_x_2()
        .child(small(if saved { KEPT } else { UNKEPT }.to_owned(), palette().text_3))
        .when(saved, |d| d.child(kit::link("reader-saved", "Saved walkthroughs…", shelf, cx)));
    Some(
        div()
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(div().flex().flex_wrap().gap_x_3().child(label).child(small(told.covered(), palette().text_2)))
            .when(!ui.reader.quiet, |d| d.child(small(PROOF.to_owned(), palette().text_3)).child(kept))
            .when_some(open.since(), |d, (label, why)| {
                let dot = again.is_some().then(|| small("·".to_owned(), palette().text_3));
                let line = div().flex().items_center().gap_2().child(small(label.to_owned(), palette().modified).font_weight(FontWeight::SEMIBOLD)).children(dot).children(again);
                d.child(div().pt(px(6.)).flex().flex_col().gap_1().child(line).child(remark(why)))
            }),
    )
}

fn opening<T: Desk>(ui: &Ui, open: &Open, cx: &mut Context<T>) -> Div {
    let kinds = if ui.reader.quiet { None } else { kinds(open, cx) };
    let credited = credited(ui, open, cx);
    if kinds.is_none() && credited.is_none() {
        return div().flex_shrink_0().h(px(36.));
    }
    let below = if credited.is_some() { 34. } else { 22. };
    let head = div().pt(px(16.)).pb(px(below)).flex().flex_col().gap(px(18.)).children(kinds).children(credited);
    div().flex_shrink_0().child(lane(open, head))
}

pub(super) fn render<T: Desk>(app: &T, open: &Open, window: &Window, cx: &mut Context<T>) -> Div {
    let ui = app.ui();
    if open.mode == Mode::Chapters {
        let body = chapter(ui, open, window, cx);
        let head = opening(ui, open, cx);
        return page(ui, open, head, None, body, cx);
    }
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
        .children(bar(open, false, quiet, cx).map(|bar| lane(open, div().child(bar))))
        .children((!warnings.is_empty()).then(|| {
            let past = (open.hidden() > 0).then(|| past(open.hidden(), "reader-further-diff", cx));
            let told = div().py(px(8.)).flex().flex_col().gap_1().children(warnings.into_iter().map(remark)).children(past);
            lane(open, aside(told))
        }))
        .child(div().h(px(8.)));
    let stuck = (text.sight.head > 0. && top > text.sight.head - f32::from(px(if quiet { BAR + ABOUT } else { BAR })) && open.page.is_some())
        .then(|| bar(open, true, quiet, cx))
        .flatten();
    let body = body(ui, open, window, cx);
    page(ui, open, head, stuck, body, cx)
}

pub(super) fn whole<T: Desk>(ui: &Ui, open: &Open, prose: &super::pieces::Prose, window: &Window, cx: &mut Context<T>) -> Div {
    let text = prose::body(ui, open, prose, window, cx);
    page(ui, open, div().flex_shrink_0().h(px(20.)), None, div().child(text.flex_shrink_0()), cx)
}

fn page<T: Desk>(ui: &Ui, open: &Open, head: Div, stuck: Option<Stateful<Div>>, body: Div, cx: &mut Context<T>) -> Div {
    let text = &open.text;
    let (measured, pending, desk) = (text.head.clone(), text.landing.is_some(), cx.entity().downgrade());
    let (wheel, press) = (text.steered.clone(), text.steered.clone());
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
                .on_scroll(move |_, _, _| wheel.set(true))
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
        .child(kit::scrollbar("reader-scrollbar", &text.scroll).marks(marks(open, &ui.reader.look)))
        .children(pan)
}

fn footing() -> Div {
    div().h(px(40.)).flex_shrink_0().px_3().flex().items_center().gap_1().bg(rgb(palette().panel)).border_t_1().border_color(rgb(palette().line))
}

fn turning<T: Desk>(open: &Open, cx: &mut Context<T>) -> Div {
    let there = |forward| open.onwards(forward);
    let tells = open.tells();
    let label = |chapter: &'static str, section: &'static str| if tells { section } else { chapter };
    let action = |forward| view::Action::Reader(Action::NextFile(forward));
    footing()
        .child(
            step("reader-previous-chapter", label("Previous chapter", "Previous section"), label("Previous chapter (⌥←)", "Previous section (⌥←)"), "chevron-left", false, false)
                .enabled(there(false))
                .on(action(false), cx),
        )
        .child(kit::grow())
        .child(kit::muted(open.placed()))
        .child(kit::grow())
        .child(step("reader-next-chapter", label("Next chapter", "Next section"), label("Next chapter (⌥→)", "Next section (⌥→)"), "chevron-right", true, true).enabled(there(true)).on(action(true), cx))
}

pub(super) fn foot<T: Desk>(open: &Open, cx: &mut Context<T>) -> Div {
    if open.mode == Mode::Chapters {
        return turning(open, cx);
    }
    let text = &open.text;
    let offer = |forward| text.step(forward).is_some();
    let place = open.counted();
    let (count, at) = (open.files().len(), open.file_index());
    let files = at.map_or_else(|| "No files".to_owned(), |at| format!("File {} of {count}", at + 1));
    let (forward, beyond) = (offer(true), open.beside(true).is_some());
    let wide = text.frame.roomy;
    let action = |action| view::Action::Reader(action);
    let label = |full: &'static str, brief: &'static str| if wide { full } else { brief };
    let next_change = step("reader-next-change", label("Next change", "Next"), "Next change (⌥↓)", "chevron-down", true, forward);
    let next_file = step("reader-next-file", label("Next file", "Next"), "Next file (⌥→)", "chevron-right", true, beyond && !forward);
    let said = |text: String| div().min_w(px(86.)).flex().justify_center().child(kit::muted(text));
    footing()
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

