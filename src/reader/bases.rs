use super::{Action, Base, Scope};
use crate::{
    Tab, kit,
    navigate::{self, Action as Key},
    notice::short,
    pull_request::Known,
    refs::Kind,
    repository::validate_oid,
    theme::*,
    view::{self, CommitInput, Desk, Ui},
};
use crate::theme::px;
use gpui::{App, Context, Div, Entity, Focusable, Window, div, prelude::*, rgb};
use std::ffi::OsString;

const SHOWN: usize = 10;
const FIND_BASE: &str = "Find a branch, tag or commit";

pub(super) enum Picking {
    Base,
    Source,
    Against(OsString),
}

pub(crate) struct Picker {
    picking: Option<Picking>,
    pub(super) filter: Entity<CommitInput>,
    pick: Option<(String, usize)>,
}

struct Choice {
    name: String,
    about: String,
    icon: &'static str,
    action: Action,
}

impl Picker {
    pub(super) fn new(cx: &mut Context<Tab>) -> Self {
        let filter = cx.new(|cx| CommitInput::with_placeholder(cx, FIND_BASE));
        cx.observe(&filter, |_, _, cx| cx.notify()).detach();
        Self { picking: None, filter, pick: None }
    }

    pub(super) fn open(&self) -> bool {
        self.picking.is_some()
    }

    pub(super) fn comparing(&self) -> bool {
        matches!(self.picking, Some(Picking::Source | Picking::Against(_)))
    }

    pub(super) fn close(&mut self) {
        self.picking = None;
    }

    pub(super) fn start(&mut self, picking: Picking, window: &mut Window, cx: &mut Context<Tab>) {
        let hint = if matches!(picking, Picking::Source) { "Find a local branch" } else { FIND_BASE };
        self.picking = Some(picking);
        self.pick = None;
        self.filter.update(cx, |field, cx| {
            field.clear(cx);
            field.set_placeholder(hint, cx);
        });
        window.focus(&self.filter.focus_handle(cx), cx);
    }

    pub(super) fn against(&self) -> Option<&OsString> {
        match &self.picking {
            Some(Picking::Against(branch)) => Some(branch),
            _ => None,
        }
    }
}

pub(crate) fn field_focused(ui: &Ui, window: &Window, cx: &App) -> bool {
    let filtering = ui.reader.picker.filter.focus_handle(cx).is_focused(window);
    let hidden = !super::showing(ui) || !ui.reader.message_drawn();
    (filtering && !ui.reader.picker.open()) || (hidden && ui.reader.message.focused(window, cx))
}

fn choices(ui: &Ui, query: &str) -> Vec<Choice> {
    let query = query.trim();
    let mut found = matching(ui, query.to_lowercase());
    // An exact ref must stay reachable even when more than SHOWN names contain it.
    if !query.is_empty() {
        found.sort_by_key(|choice| {
            let name = match &choice.action {
                Action::Base(Base::Commit(oid)) => oid,
                _ => &choice.name,
            };
            (name != query, !name.eq_ignore_ascii_case(query))
        });
    }
    found
}

fn matching(ui: &Ui, query: String) -> Vec<Choice> {
    let listed = |kind: Kind| ui.refs.items.iter().filter(move |item| item.kind == kind && item.oid.is_some());
    let (branch, base) = match &ui.reader.picker.picking {
        Some(Picking::Source) => {
            return listed(Kind::Branch).filter_map(|item| {
                let name = item.name.to_string_lossy();
                name.to_lowercase().contains(&query).then(|| Choice {
                    name: name.into_owned(),
                    about: item.oid.as_deref().map(short).unwrap_or_default().to_owned(),
                    icon: "branch",
                    action: Action::Compare(Some(item.name.clone())),
                })
            }).collect();
        }
        Some(Picking::Against(branch)) => (branch, &Base::Suggested),
        _ => match ui.reader.scope() {
            Some(Scope::Branch { branch, base }) => (branch, base),
            _ => return Vec::new(),
        },
    };
    let mut found = Vec::new();
    if query.is_empty() && *base != Base::Suggested {
        let usual = Scope::Branch { branch: branch.clone(), base: Base::Suggested }.suggestion(Known::of(ui));
        if let Some(usual) = usual {
            let about = crate::guard::display(&usual);
            found.push(Choice { name: "Usual base".to_owned(), about, icon: "undo", action: Action::Base(Base::Suggested) });
        }
    }
    for (kind, root, icon) in [(Kind::Branch, "refs/heads/", "branch"), (Kind::Remote, "refs/remotes/", "cloud"), (Kind::Tag, "refs/tags/", "tag")] {
        for item in listed(kind) {
            let name = item.name.to_string_lossy().into_owned();
            if (kind == Kind::Branch && item.name == *branch) || !name.to_lowercase().contains(&query) {
                continue;
            }
            let mut full = OsString::from(root);
            full.push(&item.name);
            let about = item.oid.as_deref().map(short).unwrap_or_default().to_owned();
            found.push(Choice { name, about, icon, action: Action::Base(Base::Ref(full)) });
        }
    }
    if query.is_empty() {
        return found;
    }
    for row in &ui.history {
        if row.oid.starts_with(&query) || row.subject.to_lowercase().contains(&query) {
            let base = Base::Commit(row.oid.clone());
            found.push(Choice { name: row.subject.clone(), about: short(&row.oid).to_owned(), icon: "commit", action: Action::Base(base) });
        }
    }
    if validate_oid(&query).is_ok() && !found.iter().any(|choice| matches!(&choice.action, Action::Base(Base::Commit(id)) if *id == query)) {
        let name = format!("Commit {}", short(&query));
        found.push(Choice { name, about: String::new(), icon: "commit", action: Action::Base(Base::Commit(query)) });
    }
    found
}

fn highlighted(ui: &Ui, shown: usize, query: &str) -> Option<usize> {
    let last = shown.min(SHOWN).checked_sub(1)?;
    Some(match &ui.reader.picker.pick {
        Some((typed, row)) if typed == query => (*row).min(last),
        _ => 0,
    })
}

pub(super) fn key(tab: &mut Tab, action: Key, window: &mut Window, cx: &mut Context<Tab>) {
    let query = tab.ui.reader.picker.filter.read(cx).text().to_owned();
    let found = choices(&tab.ui, &query);
    let at = highlighted(&tab.ui, found.len(), &query);
    if action == Key::Choose {
        if let Some(choice) = at.and_then(|at| found.get(at)) {
            tab.dispatch(view::Action::Reader(choice.action.clone()), window, cx);
        }
        return;
    }
    let Some(step) = navigate::how(action, SHOWN) else { return };
    let Some(row) = navigate::moved(at, found.len().min(SHOWN), step) else { return };
    tab.ui.reader.picker.pick = Some((query, row));
    cx.notify();
}

pub(super) fn surface<T: Desk>(app: &T, cx: &mut Context<T>) -> Div {
    let ui = app.ui();
    let query = ui.reader.picker.filter.read(cx).text().to_owned();
    let found = choices(ui, &query);
    let at = highlighted(ui, found.len(), &query);
    let current = match ui.reader.scope() {
        Some(Scope::Branch { base, .. }) if !ui.reader.picker.comparing() => Some(base),
        _ => None,
    };
    let source = matches!(ui.reader.picker.picking, Some(Picking::Source));
    let empty = if source {
        "No local branch matches."
    } else if query.trim().is_empty() {
        "Type a commit message or SHA to find an earlier commit."
    } else {
        "No branch, tag or commit matches."
    };
    let more = found.len().saturating_sub(SHOWN);
    let rows = found.iter().take(SHOWN).enumerate().map(|(index, choice)| {
        let row = kit::item(("reader-base", index), choice.name.clone());
        let checked = matches!(&choice.action, Action::Base(base) if current == Some(base));
        let row = if checked { row.check(true) } else { row.icon(choice.icon) };
        row.meta(choice.about.clone())
            .highlighted(at == Some(index))
            .on(view::Action::Reader(choice.action.clone()), cx)
    });
    kit::float()
        .w(px(360.))
        .flex()
        .flex_col()
        .when_some(ui.reader.picker.against(), |d, branch| {
            let name = branch.to_string_lossy().into_owned();
            let clipped = kit::Clipped::default();
            d.child(
                div().px_3().pt_2().flex().items_center().gap_2()
                    .child(kit::muted("Read"))
                    .child(
                        div().id("reader-source-name").flex_1().min_w_0().flex()
                            .child(kit::fit(name.clone()).clipped(&clipped))
                            .tooltip(kit::tip_when_clipped(name, &clipped)),
                    )
                    .child(kit::link("reader-source", "Change branch…", view::Action::Reader(Action::Compare(None)), cx)),
            )
        })
        .child(
            div()
                .p_2()
                .border_b_1()
                .border_color(rgb(palette().line))
                .key_context("ReaderBases")
                .child(ui.reader.picker.filter.clone()),
        )
        .child(div().px_3().pt_2().child(kit::muted(if source { "Choose a local branch to read" } else { "Compare with" })))
        .when(found.is_empty(), |d| d.child(div().px_3().py_2().child(kit::muted(empty))))
        .child(div().py_1().flex().flex_col().children(rows))
        .when(more > 0, |d| {
            d.child(div().px_3().pb_2().child(kit::muted(format!("{more} more. Type to narrow the list."))))
        })
}
