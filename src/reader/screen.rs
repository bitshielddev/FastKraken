use super::{
    Action, Choice, Empty, Problem, Remedy, Resolved, Scope, View, bases,
    commands::{CREATE_WALKTHROUGH, READ_WALKTHROUGH},
    look::{LARGEST, SMALLEST},
    proposal::{self, Step},
    proposal_page, sheet,
    state::{At, List, Open, listing, subject},
    steer::{COLUMN, TITLES},
    trail::Mode,
};
use crate::{
    kit,
    notice::{commits, short},
    theme::*,
    view::{self, Desk, Ui},
};
use crate::theme::px;
use gpui::{
    AnyElement, Context, Div, FontWeight, MouseButton, Stateful, Window, div, prelude::*, relative, rgb, uniform_list,
};
use std::ops::Range;

pub(super) const ALL: &str = "All changes";
const LISTED: usize = 7;
const TITLE_LINE: f32 = 18.;

pub(super) fn selected(count: usize, hidden: usize) -> String {
    match hidden {
        0 => format!("{count} selected commits"),
        _ => format!("{count} selected commits, {hidden} not shown in the graph"),
    }
}

fn files(count: usize) -> String {
    if count == 1 { "1 file".to_owned() } else { format!("{count} files") }
}

impl Open {
    pub(crate) fn title(&self) -> String {
        match &self.scope {
            Scope::Commits(picks) => selected(picks.len(), self.hidden),
            scope => match (self.resolved.as_ref().filter(|_| self.problem.is_none()), scope) {
                (Some(found), _) => found.title.clone(),
                (None, Scope::Branch { branch, base }) => {
                    let branch = branch.to_string_lossy();
                    base.place().map_or_else(|| branch.clone().into_owned(), |place| format!("{place} ← {branch}"))
                }
                (None, Scope::Pushed { place, .. }) => format!("Pushed to {place}"),
                (None, Scope::Commit(oid)) => format!("Commit {}", short(oid)),
                (None, Scope::Commits(_)) => String::new(),
            },
        }
    }

    fn size(&self) -> Option<String> {
        let found = self.resolved.as_ref().filter(|_| self.problem.is_none())?;
        let changed = found.net.as_ref().map(|net| files(net.files.len()));
        match self.scope {
            Scope::Commit(_) | Scope::Commits(_) => changed,
            _ => [Some(commits(found.commits.len())), changed].into_iter().flatten().reduce(|all, part| format!("{all} · {part}")),
        }
    }

    pub(super) fn unread(&self) -> Option<String> {
        if self.tells() {
            return None;
        }
        if self.mode == Mode::Chapters {
            return self.chapter_trouble();
        }
        if let Some(problem) = &self.leaf_problem {
            return Some(match &self.at {
                At::Commit(oid) => format!("Could not list the files of commit {}. {}", short(oid), problem.text()),
                At::Together => {
                    format!("Could not work out what these commits change together. {} Each commit can still be read on its own.", problem.text())
                }
            });
        }
        let page = self.page.as_ref()?;
        let problem = page.sheet(self.shown()).err()?;
        let path = page.file.path.display();
        Some(match self.shown() {
            View::Diff => format!("Could not show the diff of {path}. {}", problem.text()),
            View::File | View::Preview | View::Picture => format!("Could not show {path}. {}", problem.text()),
        })
    }

    fn notes(&self) -> Vec<String> {
        if self.problem.is_some() {
            return Vec::new();
        }
        let scope = self.resolved.iter().flat_map(|found| found.notes.iter());
        let leaf = self.leaf.iter().filter(|_| self.mode == Mode::Files).flat_map(|leaf| leaf.notes.iter());
        let mut texts: Vec<String> = Vec::new();
        for note in scope.chain(leaf) {
            let text = note.text();
            if !texts.contains(&text) {
                texts.push(text);
            }
        }
        texts.extend(match self.mode {
            Mode::Files => self.lost.as_ref().map(|path| format!("{} is no longer part of these changes.", path.display())),
            Mode::Chapters => self.chapters.lost.as_ref().map(|oid| format!("Commit {} is no longer part of these changes.", short(oid))),
        });
        texts
    }
}

impl super::State {
    pub(crate) fn title(&self) -> Option<String> {
        self.open.as_ref().map(Open::title)
    }

    pub(crate) fn notes(&self) -> Vec<String> {
        self.open.as_ref().map(Open::notes).unwrap_or_default()
    }

    pub(crate) fn trouble(&self) -> Option<String> {
        let open = self.open.as_ref()?;
        open.problem.as_ref().filter(|_| !open.outlives()).map(Problem::text).or_else(|| open.unread())
    }

    pub(crate) fn blank(&self) -> Option<String> {
        let open = self.open.as_ref()?;
        let found = open.resolved.as_ref()?;
        match found.empty() {
            Some(Empty::Commits) => (!open.outlives()).then(|| Empty::Commits.text().to_owned()),
            _ if open.mode == Mode::Chapters => None,
            _ if open.leaf.is_some() && open.files().is_empty() => {
                let empty = if open.at == At::Together { Empty::Files } else { Empty::Unchanged };
                Some(empty.text().to_owned())
            }
            _ => open.page.as_ref()?.sheet(open.shown()).ok()?.said.clone(),
        }
    }
}

fn aa<T: Desk>(ui: &Ui, cx: &Context<T>) -> Div {
    let look = ui.reader.look();
    let size = |by| view::Action::Reader(Action::Size(by));
    let row = |id: &'static str, label: &'static str, choice: Choice, cx: &Context<T>| {
        let action = Action::Set(choice, !look.on(choice));
        kit::item(id, label).check(look.on(choice)).enabled(ui.reader.applies(choice)).on(view::Action::Reader(action), cx)
    };
    let roomy = ui.reader.open.as_ref().is_some_and(|open| open.text.frame.roomy);
    let chapters = ui.reader.mode() == Some(Mode::Chapters);
    let column = match roomy {
        _ if chapters => kit::item("reader-lists", "Contents").check(ui.reader.contents).on(view::Action::Reader(Action::ToggleContents), cx),
        true => row("reader-column", "Column of commits and files", Choice::Column, cx),
        false => kit::item("reader-lists", "Commits and files").check(ui.reader.contents).on(view::Action::Reader(Action::ToggleContents), cx),
    };
    kit::float()
        .w(px(272.))
        .py_1()
        .flex()
        .flex_col()
        .child(
            div()
                .h(px(40.))
                .px_3()
                .flex()
                .items_center()
                .child(div().text_size(px(TEXT_BASE)).child("Type size"))
                .child(kit::grow())
                .child(kit::stepper(
                    "reader-size",
                    look.size.to_string(),
                    (look.size > SMALLEST).then(|| size(-1)),
                    (look.size < LARGEST).then(|| size(1)),
                    cx,
                )),
        )
        .child(kit::separator())
        .when(!chapters, |d| d.child(row("reader-wrap", "Wrap long lines", Choice::Wrap, cx)))
        .child(row("reader-numbers", "Line numbers", Choice::Numbers, cx))
        .when(!chapters, |d| {
            d.child(row("reader-marks", "Change marks beside the file", Choice::Marks, cx))
                .child(row("reader-whole", "Whole file in Diff", Choice::Whole, cx))
        })
        .child(kit::separator())
        .when(!chapters, |d| d.child(row("reader-body", "Whole commit message", Choice::Body, cx)))
        .child(column)
}

pub(crate) fn walkthrough_offer(ui: &Ui) -> Option<Result<(), &'static str>> {
    let open = ui.reader.open.as_ref().filter(|open| !ui.reader.quiet && open.proposing().is_none())?;
    Some(proposal::offered(open).map_or(Ok(()), Err))
}

pub(crate) fn toolbar<T: Desk>(bar: Div, app: &T, cx: &mut Context<T>) -> Div {
    let ui = app.ui();
    let Some(open) = ui.reader.open.as_ref() else { return bar };
    let (choosing, looking, quiet) = (super::choosing(ui), super::looking(ui), ui.reader.quiet);
    let branch = !quiet && matches!(open.scope, Scope::Branch { .. });
    let roomy = open.text.frame.roomy;
    let listed = listing(&ui.reader);
    let (repo, size, clipped) = (crate::repos::shown(ui, cx), open.size(), kit::Clipped::default());
    let whole = size.as_ref().map_or_else(|| open.title(), |size| format!("{} · {size}", open.title()));
    let rule = || div().w(px(1.)).h(px(18.)).mx_1().flex_shrink_0().bg(rgb(palette().line_strong));
    let reader = |action| view::Action::Reader(action);
    let chapters = open.mode == Mode::Chapters;
    let mode = |id: &'static str, label: &'static str, mode: Mode, tip: &'static str, cx: &mut Context<T>| {
        kit::segment(id, label, None, open.mode == mode, reader(Action::Read(mode)), cx).tooltip(kit::tip(tip))
    };
    let proposing = open.proposing().is_some();
    let (branch, plain) = (branch && !proposing, !quiet && !proposing);
    bar.when(plain, |d| {
        let tip = match (chapters, listed) {
            (true, false) if open.tells() => "Contents: the sections of the walkthrough (C)",
            (true, false) => "Contents: every chapter here (C)",
            (true, true) => "Hide the contents (C)",
            (false, true) => "Hide the commits and files (C)",
            (false, false) => "Show the commits and files (C)",
        };
        d.child(kit::btn("reader-contents", "").ghost().icon("list").selected(listed).tip(tip).on(reader(Action::ToggleContents), cx))
    })
    .child(kit::icon("book").ml(px(6.)).size(px(15.)).flex_shrink_0().text_color(rgb(palette().accent)))
        .child(
            div()
                .id("reader-repository")
                .min_w_0()
                .max_w(relative(0.25))
                .flex()
                .child(kit::fit(repo.clone()).size(12.5).color(palette().text_2).clipped(&clipped))
                .tooltip(kit::tip_when_clipped(repo, &clipped)),
        )
        .child(rule())
        .child(
            div()
                .id("reader-scope")
                .min_w_0()
                .h(px(TITLE_LINE))
                .flex()
                .flex_wrap()
                .items_center()
                .gap_x_2()
                .overflow_hidden()
                .child(kit::fit(open.title()).size(TEXT_BASE).weight(FontWeight::SEMIBOLD))
                .when_some(size, |d, size| d.child(kit::fit(size).size(TEXT_SMALL).color(palette().text_3)))
                .tooltip(kit::tip(whole)),
        )
        .when(open.resolving, |d| d.child(kit::spinner("reader-resolving")))
        .child(kit::grow())
        .when(plain && open.resolved.as_ref().is_some_and(|found| !found.commits.is_empty()), |d| {
            d.child(
                kit::segmented()
                    .flex_shrink_0()
                    .mr_1()
                    .child(mode("reader-files", "Files", Mode::Files, "Read file by file (B)", cx))
                    .child(mode("reader-chapters", "Chapters", Mode::Chapters, "Read the commits in order, one chapter each (B)", cx)),
            )
        })
        .when(branch, |d| {
            d.child(
                view::held(
                    kit::btn("reader-base", "Compare with…")
                        .ghost()
                        .trailing("chevron-down")
                        .selected(choosing)
                        .tip("Choose the branch, tag or commit these changes are compared with")
                        .on(view::Action::Reader(Action::ToggleBases), cx),
                )
                .when(choosing, |d| d.child(kit::popover(bases::surface(app, cx), true))),
            )
        })
        .children(walkthrough_offer(ui).map(|offer| {
            let writing = ui.reader.writing();
            if ui.reader.untold() && !writing {
                let read = kit::btn("reader-walkthrough", if roomy { READ_WALKTHROUGH } else { "AI walkthrough" }).tip("Read the AI walkthrough written about these changes");
                let read = if roomy { read.icon("pencil") } else { read };
                return view::held(read.on(reader(Action::Tell(true)), cx));
            }
            let label = match (writing, roomy) {
                (false, true) => CREATE_WALKTHROUGH,
                (false, false) => "AI walkthrough…",
                (true, true) => "Writing AI walkthrough…",
                (true, false) => "Writing…",
            };
            let tip = if writing {
                "Check progress or cancel the AI walkthrough"
            } else {
                offer.err().unwrap_or("Review the messages and changes before sending them to an AI model")
            };
            let create = kit::btn("reader-walkthrough", label).selected(writing).enabled(offer.is_ok()).tip(tip);
            let create = if roomy { create.icon("pencil") } else { create };
            view::held(create.on(reader(Action::Propose(Step::Open)), cx))
        }))
        .when(plain, |d| {
            d.child(
                view::held(
                    kit::btn("reader-look", "Aa")
                        .ghost()
                        .selected(looking)
                        .tip("Type size and what is shown")
                        .on(reader(Action::ToggleLook), cx),
                )
                .when(looking, |d| d.child(kit::popover(aa(ui, cx), true))),
            )
        })
        .when(!proposing, |d| d.child(view::held(
            kit::btn("reader-focus", if quiet { "Leave Focus" } else { "Focus" })
                .ghost()
                .icon(if quiet { "eye-off" } else { "eye" })
                .selected(quiet)
                .tip(if quiet { "Bring back the lists, messages and controls (F)" } else { "Hide everything but the text (F)" })
                .bare(!roomy && !quiet)
                .on(reader(Action::ToggleFocus), cx),
        )))
        .child(view::held(
            kit::btn("reader-close", "Close").icon("x").tip("Back to where you were (Esc)").on(view::Action::Reader(Action::Close), cx),
        ))
}

fn strip(text: String) -> Div {
    div()
        .flex_shrink_0()
        .px_3()
        .py(px(6.))
        .flex()
        .items_start()
        .gap_2()
        .bg(rgb(palette().raised))
        .border_b_1()
        .border_color(rgb(palette().line))
        .child(div().pt(px(2.)).child(kit::icon("alert").size(px(12.)).text_color(rgb(palette().text_3))))
        .child(div().flex_1().min_w_0().text_size(px(TEXT_SMALL)).text_color(rgb(palette().text_2)).child(text))
}

pub(super) fn centred(children: impl IntoIterator<Item = AnyElement>) -> Div {
    div().flex_1().min_h_0().min_w_0().p_4().flex().flex_col().items_center().justify_center().gap_3().children(children)
}

fn loading(id: &'static str, text: &'static str) -> Div {
    centred([div().flex().items_center().gap_2().child(kit::spinner(id)).child(kit::muted(text)).into_any_element()])
}

pub(super) fn sentence(text: String) -> AnyElement {
    div()
        .max_w(px(460.))
        .text_center()
        .text_size(px(TEXT_BASE))
        .text_color(rgb(palette().text_2))
        .child(text)
        .into_any_element()
}

fn written<T: Desk>(open: &Open, cx: &Context<T>) -> Option<Div> {
    open.walkthrough.as_ref()?;
    let read = kit::btn("reader-read-written", "Read the walkthrough").primary().on(view::Action::Reader(Action::Tell(true)), cx);
    Some(div().flex().flex_col().items_center().gap_2().child(kit::muted("The walkthrough written before is still here.")).child(read))
}

fn failed<T: Desk>(open: &Open, problem: &Problem, cx: &Context<T>) -> Div {
    let (remedy, leading) = (open.scope.remedy(problem), open.walkthrough.is_none());
    let lead = |button: kit::Btn| if leading { button.primary() } else { button };
    let buttons = div()
        .flex()
        .flex_wrap()
        .justify_center()
        .gap_2()
        .when(remedy == Some(Remedy::ChooseBase), |d| {
            d.child(
                lead(kit::btn("reader-choose-base", "Choose what to compare with…"))
                    .on(view::Action::Reader(Action::ToggleBases), cx),
            )
        })
        .when(remedy != Some(Remedy::ChooseCommits), |d| {
            d.child(kit::btn("reader-retry", "Try again").on(view::Action::Reader(Action::Retry), cx))
        })
        .when(remedy == Some(Remedy::ChooseCommits), |d| {
            d.child(lead(kit::btn("reader-choose-commits", "Back to the graph")).on(view::Action::Reader(Action::Close), cx))
        });
    centred([
        kit::icon("alert").size(px(20.)).text_color(rgb(palette().modified)).into_any_element(),
        sentence(problem.text()),
        div().children(written(open, cx)).into_any_element(),
        buttons.into_any_element(),
    ])
}

fn nothing<T: Desk>(open: &Open, found: &Resolved, cx: &Context<T>) -> Div {
    let branch = matches!(open.scope, Scope::Branch { .. });
    centred([
        sentence(Empty::Commits.text().to_owned()),
        div().children(open.scope.settled_by(found).map(|reason| {
            sentence(format!("{reason} To read earlier changes, compare with a tag or an older commit, or select commits in the graph."))
        })).into_any_element(),
        div().children(written(open, cx)).into_any_element(),
        div()
            .flex()
            .gap_2()
            .when(branch, |d| {
                d.child(
                    kit::btn("reader-other-base", "Compare with…").primary().on(view::Action::Reader(Action::ToggleBases), cx),
                )
            })
            .child(kit::btn("reader-leave", "Back to the graph").on(view::Action::Reader(Action::Close), cx))
            .into_any_element(),
    ])
}

pub(crate) fn render<T: Desk>(app: &T, window: &mut Window, cx: &mut Context<T>) -> Div {
    let ui = app.ui();
    let shell = div().flex_1().min_h_0().min_w_0().flex().flex_col().overflow_hidden();
    let Some(open) = ui.reader.open.as_ref() else { return shell };
    let quiet = ui.reader.quiet;
    let shell = shell.when(!quiet && open.proposing().is_none(), |d| d.children(open.notes().into_iter().map(strip)));
    if !open.outlives() {
        if let Some(problem) = &open.problem {
            return shell.child(failed(open, problem, cx));
        }
        let Some(found) = &open.resolved else {
            return shell.child(loading("reader-loading", "Finding the commits…"));
        };
        if found.empty() == Some(Empty::Commits) {
            return shell.child(nothing(open, found, cx));
        }
    }
    if let Some(proposal) = open.proposing() {
        return shell.child(proposal_page::render(app, open, proposal, window, cx));
    }
    let docked = open.text.frame.docked;
    shell
        .children(crate::find::bar(app, crate::find::Surface::Reader, cx))
        .child(
            div()
                .flex_1()
                .min_h_0()
                .min_w_0()
                .relative()
                .flex()
                .when(docked, |d| d.child(lists(open, cx).border_r_1().border_color(rgb(palette().line))))
                .child(sheet::render(app, open, window, cx))
                .when(ui.reader.contents && !docked && !quiet, |d| d.child(contents(open, cx))),
        )
        .when(!quiet, |d| d.child(sheet::foot(open, cx)))
}

fn lists<T: Desk>(open: &Open, cx: &mut Context<T>) -> Div {
    let width = if open.mode == Mode::Chapters { TITLES } else { COLUMN };
    let panel = div().w(px(width)).max_w(relative(0.8)).flex_shrink_0().flex().flex_col().overflow_hidden().bg(rgb(palette().panel));
    if let Some(told) = open.telling() {
        return panel.child(section_list(open, told.sections.len(), cx));
    }
    if open.mode == Mode::Chapters {
        return panel.child(chapter_list(open, cx));
    }
    panel
        .when(open.commit_lines() > 1, |d| d.child(commit_list(open, cx)))
        .child(file_list(open, cx))
}

fn contents<T: Desk>(open: &Open, cx: &mut Context<T>) -> Div {
    let close = cx.listener(|app, _: &gpui::MouseDownEvent, w, cx| app.dispatch(view::Action::Reader(Action::ToggleContents), w, cx));
    div()
        .absolute()
        .inset_0()
        .flex()
        .child(lists(open, cx).h_full().occlude().shadow_lg().border_r_1().border_color(rgb(palette().line_strong)))
        .child(div().id("reader-backdrop").flex_1().h_full().occlude().bg(soft(palette().canvas, 0x99)).on_mouse_down(MouseButton::Left, close))
}

fn heading(text: String) -> Div {
    div().h(px(28.)).flex_shrink_0().px_3().flex().items_center().child(kit::label(text))
}

fn commit_list<T: Desk>(open: &Open, cx: &mut Context<T>) -> Div {
    let listed = open.resolved.as_ref().map_or(0, |found| found.commits.len());
    let count = open.commit_lines();
    let height = pitch(ROW) * count.min(LISTED) as f32;
    let list = uniform_list(
        "reader-commits",
        count,
        cx.processor(|app, range: Range<usize>, _, cx| {
            let Some(open) = app.ui().reader.open.as_ref() else { return Vec::new() };
            range.map(|index| commit_row(open, index, cx)).collect()
        }),
    )
    .track_scroll(&open.commit_scroll)
    .h(px(height))
    .min_h_0();
    div()
        .flex_shrink_0()
        .max_h(relative(0.5))
        .flex()
        .flex_col()
        .border_b_1()
        .border_color(rgb(palette().line))
        .child(heading(commits(listed)))
        .child(list)
        .child(kit::scrollbar("reader-commits-scrollbar", &open.commit_scroll))
}

fn read(seen: bool) -> Option<gpui::Svg> {
    seen.then(|| kit::icon("check").size(px(12.)).text_color(rgb(palette().text_off)))
}

fn chapter_list<T: Desk>(open: &Open, cx: &mut Context<T>) -> Div {
    let list = uniform_list(
        "reader-chapter-list",
        open.chapter_lines(),
        cx.processor(|app, range: Range<usize>, _, cx| {
            let Some(open) = app.ui().reader.open.as_ref() else { return Vec::new() };
            range.map(|index| chapter_row(open, index, cx)).collect()
        }),
    )
    .track_scroll(&open.commit_scroll)
    .flex_1()
    .min_h_0();
    div()
        .flex_1()
        .min_h_0()
        .flex()
        .flex_col()
        .child(heading("Contents".to_owned()))
        .child(list)
        .child(kit::scrollbar("reader-chapters-scrollbar", &open.commit_scroll))
}

fn section_row<T: Desk>(index: usize, title: &str, here: bool, cx: &mut Context<T>) -> AnyElement {
    let (named, clipped) = (title.to_owned(), kit::Clipped::default());
    kit::row(("reader-section-row", index), here)
        .h(whole_px(ROW))
        .pl(px(10.))
        .pr_2()
        .gap_2()
        .child(div().w(px(22.)).flex_shrink_0().text_size(px(TEXT_SMALL)).text_color(rgb(palette().text_3)).child((index + 1).to_string()))
        .child(kit::fit(named.clone()).size(12.5).clipped(&clipped).grow())
        .tooltip(kit::tip_when_clipped(named, &clipped))
        .on_click(cx.listener(move |app, _, w, cx| app.dispatch(view::Action::Reader(Action::Section(index)), w, cx)))
        .into_any_element()
}

fn section_list<T: Desk>(open: &Open, count: usize, cx: &mut Context<T>) -> Div {
    let list = uniform_list(
        "reader-section-list",
        count,
        cx.processor(|app, range: Range<usize>, _, cx| {
            let Some((open, told)) = app.ui().reader.open.as_ref().and_then(|open| Some((open, open.telling()?))) else { return Vec::new() };
            let here = open.section();
            range.filter_map(|index| Some(section_row(index, &told.sections.get(index)?.title, here == Some(index), cx))).collect()
        }),
    )
    .track_scroll(&open.section_scroll)
    .flex_1()
    .min_h_0();
    div()
        .flex_1()
        .min_h_0()
        .flex()
        .flex_col()
        .child(heading("Contents".to_owned()))
        .child(list)
        .child(kit::scrollbar("reader-sections-scrollbar", &open.section_scroll))
}

fn chapter_row<T: Desk>(open: &Open, index: usize, cx: &mut Context<T>) -> AnyElement {
    let line = |chosen: bool| kit::row(("reader-chapter", index), chosen).h(whole_px(ROW)).pl(px(10.)).pr_2().gap_2();
    let Some(row) = open.rows.get(index) else { return more(open, line(false), cx) };
    let (oid, named, clipped) = (row.oid.clone(), subject(&row.subject).to_owned(), kit::Clipped::default());
    let chosen = open.chapters.at.as_ref() == Some(&oid);
    line(chosen)
        .child(div().w(px(22.)).flex_shrink_0().text_size(px(TEXT_SMALL)).text_color(rgb(palette().text_3)).child((index + 1).to_string()))
        .child(kit::fit(named.clone()).size(12.5).clipped(&clipped).grow())
        .children(read(!chosen && open.seen_chapter(&oid)))
        .tooltip(kit::tip_when_clipped(named, &clipped))
        .on_click(cx.listener(move |app, _, w, cx| app.dispatch(view::Action::Reader(Action::Commit(oid.clone())), w, cx)))
        .into_any_element()
}

fn more<T: Desk>(open: &Open, line: Stateful<Div>, cx: &mut Context<T>) -> AnyElement {
    let left = open.resolved.as_ref().map_or(0, |found| found.commits.len()).saturating_sub(open.rows.len());
    line.when(open.paging, |d| d.child(kit::spinner("reader-more-spinner")))
        .child(kit::fit(format!("Show more ({left} not listed yet)")).size(12.5).color(palette().accent).grow())
        .on_click(cx.listener(|app, _, w, cx| app.dispatch(view::Action::Reader(Action::MoreCommits), w, cx)))
        .into_any_element()
}

fn commit_row<T: Desk>(open: &Open, index: usize, cx: &mut Context<T>) -> AnyElement {
    let together = usize::from(open.together());
    let active = open.list == List::Commits;
    let line = |chosen: bool| {
        kit::cursor(kit::row(("reader-commit", index), chosen && active), chosen && !active).h(whole_px(ROW)).pl(px(10.)).pr_2().gap_2()
    };
    if index < together {
        return line(open.at == At::Together)
            .child(kit::fit(ALL).size(12.5).weight(FontWeight::MEDIUM).grow())
            .on_click(cx.listener(|app, _, w, cx| app.dispatch(view::Action::Reader(Action::Together), w, cx)))
            .into_any_element();
    }
    let Some(row) = open.rows.get(index - together) else { return more(open, line(false), cx) };
    let (oid, named, clipped) = (row.oid.clone(), subject(&row.subject).to_owned(), kit::Clipped::default());
    line(open.at == At::Commit(oid.clone()))
        .child(kit::fit(named.clone()).size(12.5).clipped(&clipped).grow())
        .tooltip(kit::tip_when_clipped(named, &clipped))
        .on_click(cx.listener(move |app, _, w, cx| app.dispatch(view::Action::Reader(Action::Commit(oid.clone())), w, cx)))
        .into_any_element()
}

fn file_list<T: Desk>(open: &Open, cx: &mut Context<T>) -> Div {
    let count = open.files().len();
    let named = match (&open.leaf, open.reading) {
        (None, true) => "Finding the files…".to_owned(),
        (None, false) => "Files".to_owned(),
        _ if count == 1 => "1 file changed".to_owned(),
        _ => format!("{count} files changed"),
    };
    let list = uniform_list(
        "reader-files",
        count,
        cx.processor(|app, range: Range<usize>, _, cx| {
            let Some(open) = app.ui().reader.open.as_ref() else { return Vec::new() };
            let active = open.list == List::Files;
            range
                .filter_map(|index| {
                    let file = open.files().get(index)?;
                    let chosen = open.file.as_ref() == Some(&file.path);
                    let path = file.path.clone();
                    Some(
                        kit::cursor(kit::row(("reader-file", index), chosen && active), chosen && !active)
                            .h(whole_px(FILE_ROW))
                            .pl(px(10.))
                            .pr_2()
                            .gap_2()
                            .child(kit::file_label(("reader-file-label", index), file.status, &file.path, file.from.as_deref()))
                            .children(read(!chosen && open.seen_file(index)))
                            .on_click(cx.listener(move |app, _, w, cx| {
                                app.dispatch(view::Action::Reader(Action::File(path.clone())), w, cx)
                            })),
                    )
                })
                .collect()
        }),
    )
    .track_scroll(&open.file_scroll)
    .flex_1()
    .min_h_0();
    div()
        .flex_1()
        .min_h_0()
        .flex()
        .flex_col()
        .child(heading(named))
        .child(list)
        .child(kit::scrollbar("reader-files-scrollbar", &open.file_scroll))
}
