use super::{
    Action, Empty, Problem, Remedy, Resolved, Scope,
    bases,
    state::{At, List, Open, Page, subject},
};
use crate::{
    diff_doc, kit,
    notice::{commits, short},
    theme::*,
    view::{self, Desk, Ui},
};
use crate::theme::px;
use gpui::{
    AnyElement, Context, Div, FontWeight, ListHorizontalSizingBehavior, SharedString, Window, div, prelude::*, relative, rgb,
    uniform_list,
};
use std::ops::Range;

const TOGETHER: &str = "All changes together";
const LISTS: f32 = 320.;
const TITLE_LINE: f32 = 18.;

pub(super) fn selected(count: usize, hidden: usize) -> String {
    match hidden {
        0 => format!("{count} selected commits"),
        _ => format!("{count} selected commits, {hidden} hidden by the filter"),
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

    fn unread(&self) -> Option<String> {
        if let Some(problem) = &self.leaf_problem {
            let At::Commit(oid) = &self.at else { return Some(problem.text()) };
            return Some(format!("Could not list the files of commit {}. {}", short(oid), problem.text()));
        }
        let problem = self.page_problem.as_ref()?;
        let path = self.file.as_ref().map(|path| path.display().to_string()).unwrap_or_default();
        Some(format!("Could not show {path}. {}", problem.text()))
    }

    fn notes(&self) -> Vec<String> {
        if self.problem.is_some() {
            return Vec::new();
        }
        let scope = self.resolved.iter().flat_map(|found| found.notes.iter());
        let leaf = self.leaf.iter().flat_map(|leaf| leaf.notes.iter());
        let mut texts: Vec<String> = Vec::new();
        for note in scope.chain(leaf) {
            let text = note.text();
            if !texts.contains(&text) {
                texts.push(text);
            }
        }
        texts.extend(self.lost.as_ref().map(|path| format!("{} is no longer part of these changes.", path.display())));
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
        open.problem.as_ref().map(Problem::text).or_else(|| open.unread())
    }

    pub(crate) fn blank(&self) -> Option<String> {
        let open = self.open.as_ref()?;
        let found = open.resolved.as_ref()?;
        match found.empty() {
            Some(Empty::Commits) => Some(Empty::Commits.text().to_owned()),
            _ if open.leaf.is_some() && open.files().is_empty() => Some(Empty::Files.text().to_owned()),
            _ => open.page.as_ref().and_then(words),
        }
    }
}

fn words(page: &Page) -> Option<String> {
    view::state_text(&page.doc, None, page.file.from.is_some())
}

pub(crate) fn toolbar<T: Desk>(bar: Div, app: &T, cx: &mut Context<T>) -> Div {
    let ui = app.ui();
    let Some(open) = ui.reader.open.as_ref() else { return bar };
    let choosing = super::choosing(ui);
    let branch = matches!(open.scope, Scope::Branch { .. });
    let (repo, size, clipped) = (crate::repos::shown(ui, cx), open.size(), kit::Clipped::default());
    let whole = size.as_ref().map_or_else(|| open.title(), |size| format!("{} · {size}", open.title()));
    let rule = || div().w(px(1.)).h(px(18.)).mx_1().flex_shrink_0().bg(rgb(palette().line_strong));
    bar.child(kit::icon("book").ml(px(6.)).size(px(15.)).flex_shrink_0().text_color(rgb(palette().accent)))
        .child(
            div()
                .id("reader-repository")
                .flex_shrink_0()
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

fn centred(children: impl IntoIterator<Item = AnyElement>) -> Div {
    div().flex_1().min_h_0().min_w_0().p_4().flex().flex_col().items_center().justify_center().gap_3().children(children)
}

fn loading(id: &'static str, text: &'static str) -> Div {
    centred([div().flex().items_center().gap_2().child(kit::spinner(id)).child(kit::muted(text)).into_any_element()])
}

fn sentence(text: String) -> AnyElement {
    div()
        .max_w(px(460.))
        .text_center()
        .text_size(px(TEXT_BASE))
        .text_color(rgb(palette().text_2))
        .child(text)
        .into_any_element()
}

fn failed<T: Desk>(open: &Open, problem: &Problem, cx: &Context<T>) -> Div {
    let remedy = open.scope.remedy(problem);
    let buttons = div()
        .flex()
        .flex_wrap()
        .justify_center()
        .gap_2()
        .when(remedy == Some(Remedy::ChooseBase), |d| {
            d.child(
                kit::btn("reader-choose-base", "Choose what to compare with…")
                    .primary()
                    .on(view::Action::Reader(Action::ToggleBases), cx),
            )
        })
        .when(remedy != Some(Remedy::ChooseCommits), |d| {
            d.child(kit::btn("reader-retry", "Try again").on(view::Action::Reader(Action::Retry), cx))
        })
        .when(remedy == Some(Remedy::ChooseCommits), |d| {
            d.child(kit::btn("reader-choose-commits", "Back to the graph").primary().on(view::Action::Reader(Action::Close), cx))
        });
    centred([
        kit::icon("alert").size(px(20.)).text_color(rgb(palette().modified)).into_any_element(),
        sentence(problem.text()),
        buttons.into_any_element(),
    ])
}

fn interrupted<T: Desk>(open: &Open, text: String, cx: &Context<T>) -> Div {
    let buttons = div()
        .flex()
        .flex_wrap()
        .justify_center()
        .gap_2()
        .when(open.together() && open.at != At::Together, |d| {
            d.child(kit::btn("reader-all-together", TOGETHER).primary().on(view::Action::Reader(Action::Together), cx))
        })
        .child(kit::btn("reader-read-again", "Try again").on(view::Action::Reader(Action::Retry), cx));
    centred([
        kit::icon("alert").size(px(20.)).text_color(rgb(palette().modified)).into_any_element(),
        sentence(text),
        buttons.into_any_element(),
    ])
}

fn nothing<T: Desk>(open: &Open, found: &Resolved, cx: &Context<T>) -> Div {
    let branch = matches!(open.scope, Scope::Branch { .. });
    centred([
        sentence(Empty::Commits.text().to_owned()),
        div().children(open.scope.settled_by(found).map(kit::muted)).into_any_element(),
        div()
            .flex()
            .gap_2()
            .when(branch, |d| {
                d.child(
                    kit::btn("reader-other-base", "Choose what to compare with…").on(view::Action::Reader(Action::ToggleBases), cx),
                )
            })
            .child(kit::btn("reader-leave", "Back to the graph").on(view::Action::Reader(Action::Close), cx))
            .into_any_element(),
    ])
}

pub(crate) fn render<T: Desk>(app: &T, _: &mut Window, cx: &mut Context<T>) -> Div {
    let ui = app.ui();
    let shell = div().flex_1().min_h_0().min_w_0().flex().flex_col().overflow_hidden();
    let Some(open) = ui.reader.open.as_ref() else { return shell };
    let shell = shell.children(open.notes().into_iter().map(strip));
    if let Some(problem) = &open.problem {
        return shell.child(failed(open, problem, cx));
    }
    let Some(found) = &open.resolved else {
        return shell.child(loading("reader-loading", "Finding the commits…"));
    };
    if found.empty() == Some(Empty::Commits) {
        return shell.child(nothing(open, found, cx));
    }
    shell.child(
        div()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .flex()
            .child(
                div()
                    .w(px(LISTS))
                    .max_w(relative(0.4))
                    .flex_shrink_0()
                    .flex()
                    .flex_col()
                    .overflow_hidden()
                    .bg(rgb(palette().panel))
                    .border_r_1()
                    .border_color(rgb(palette().line))
                    .child(commit_list(open, cx))
                    .child(file_list(open, cx)),
            )
            .child(reading(ui, open, cx)),
    )
}

fn heading(text: String) -> Div {
    div().h(px(28.)).flex_shrink_0().px_3().flex().items_center().child(kit::label(text))
}

fn commit_list<T: Desk>(open: &Open, cx: &mut Context<T>) -> Div {
    let listed = open.resolved.as_ref().map_or(0, |found| found.commits.len());
    let count = open.commit_lines();
    let height = pitch(ROW) * count.min(8) as f32;
    let list = uniform_list(
        "reader-commits",
        count,
        cx.processor(|app, range: Range<usize>, _, cx| {
            let Some(open) = app.ui().reader.open.as_ref() else { return Vec::new() };
            range.map(|index| commit_row(open, index, cx)).collect()
        }),
    )
    .track_scroll(open.commit_scroll.clone())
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

fn commit_row<T: Desk>(open: &Open, index: usize, cx: &mut Context<T>) -> AnyElement {
    let together = usize::from(open.together());
    let active = open.list == List::Commits;
    let line = |chosen: bool| {
        kit::cursor(kit::row(("reader-commit", index), chosen && active), chosen && !active).h(whole_px(ROW)).pl(px(10.)).pr_2().gap_2()
    };
    if index < together {
        return line(open.at == At::Together)
            .child(kit::fit(TOGETHER).size(12.5).weight(FontWeight::MEDIUM).grow())
            .on_click(cx.listener(|app, _, w, cx| app.dispatch(view::Action::Reader(Action::Together), w, cx)))
            .into_any_element();
    }
    let Some(row) = open.rows.get(index - together) else {
        let left = open.resolved.as_ref().map_or(0, |found| found.commits.len()).saturating_sub(open.rows.len());
        return line(false)
            .when(open.paging, |d| d.child(kit::spinner("reader-more-spinner")))
            .child(kit::fit(format!("Show more ({left} not listed yet)")).size(12.5).color(palette().accent).grow())
            .on_click(cx.listener(|app, _, w, cx| app.dispatch(view::Action::Reader(Action::MoreCommits), w, cx)))
            .into_any_element();
    };
    let (oid, named, clipped) = (row.oid.clone(), subject(&row.subject).to_owned(), kit::Clipped::default());
    line(open.at == At::Commit(oid.clone()))
        .child(kit::fit(named.clone()).size(12.5).clipped(&clipped).grow())
        .tooltip(kit::tip_when_clipped(named, &clipped))
        .child(kit::fit(short(&row.oid).to_owned()).mono().size(TEXT_TINY).color(palette().text_3))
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
                            .on_click(cx.listener(move |app, _, w, cx| {
                                app.dispatch(view::Action::Reader(Action::File(path.clone())), w, cx)
                            })),
                    )
                })
                .collect()
        }),
    )
    .track_scroll(open.file_scroll.clone())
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

fn message(ui: &Ui, open: &Open) -> Option<Div> {
    let commit = open.commit.as_ref()?;
    let words = &ui.reader.message;
    let about = format!("{} · {} · {}", commit.author, view::when(commit.time, &commit.date, view::now()), short(&commit.oid));
    Some(
        div()
            .flex_shrink_0()
            .max_h(relative(0.5))
            .flex()
            .flex_col()
            .border_b_1()
            .border_color(rgb(palette().line))
            .child(
                div()
                    .id("reader-message")
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&open.message_scroll)
                    .px_4()
                    .py_3()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(div().flex_shrink_0().child(words.subject.clone()))
                    .child(div().flex_shrink_0().child(kit::muted(about)))
                    .child(div().flex_shrink_0().child(words.body.clone())),
            )
            .child(kit::scrollbar("reader-message-scrollbar", &open.message_scroll)),
    )
}

fn reading<T: Desk>(ui: &Ui, open: &Open, cx: &mut Context<T>) -> Div {
    let shell = div().flex_1().min_w_0().min_h_0().flex().flex_col().overflow_hidden().children(message(ui, open));
    if let Some(text) = open.unread() {
        return shell.child(interrupted(open, text, cx));
    }
    if open.leaf.is_some() && open.files().is_empty() {
        return shell.child(centred([sentence(Empty::Files.text().to_owned())]));
    }
    let Some(page) = &open.page else {
        return shell.child(loading("reader-reading", "Reading the changes…"));
    };
    let name = div()
        .min_h(px(34.))
        .flex_shrink_0()
        .px_3()
        .flex()
        .items_center()
        .gap_2()
        .bg(rgb(palette().panel))
        .border_b_1()
        .border_color(rgb(palette().line))
        .child(kit::fit(page.file.path.to_string_lossy().into_owned()).size(12.5).weight(FontWeight::SEMIBOLD).cut(kit::Cut::Start))
        .when_some(page.file.from.as_ref(), |d, from| {
            d.child(kit::fit(format!("from {}", from.display())).size(11.5).color(palette().text_3).cut(kit::Cut::Start))
        });
    let shell = shell.child(name);
    let shell = shell
        .when(page.doc.state == diff_doc::PatchState::Truncated || page.doc.state == diff_doc::PatchState::Text, |d| {
            d.children(shortened(page).map(|text| strip(text.to_owned())))
        });
    if let Some(text) = words(page) {
        return shell.child(centred([sentence(text)]));
    }
    let widest = page.layout.widest();
    let lines = uniform_list(
        SharedString::from(format!("reader-page-{}", page.file.path.display())),
        page.doc.lines.len(),
        cx.processor(|app, range: Range<usize>, _, _| {
            let ui = app.ui();
            let Some(page) = ui.reader.open.as_ref().and_then(|open| open.page.as_ref()) else { return Vec::new() };
            range.filter_map(|index| view::plain_row(&ui.diff_text.face, &page.doc, index)).collect()
        }),
    )
    .track_scroll(open.page_scroll.clone())
    .flex_1()
    .min_h_0()
    .with_width_from_item(widest)
    .with_horizontal_sizing_behavior(ListHorizontalSizingBehavior::Unconstrained);
    shell
        .child(div().flex_1().min_h_0().flex().flex_col().child(lines))
        .child(kit::scrollbar("reader-page-scrollbar", &open.page_scroll))
        .child(kit::scrollbar("reader-page-pan", &open.page_scroll).horizontal())
}

fn shortened(page: &Page) -> Option<&'static str> {
    if page.doc.state == diff_doc::PatchState::Truncated {
        return Some(diff_doc::truncated_text(false));
    }
    page.doc.shortened.then(|| diff_doc::shortened_text(false))
}
