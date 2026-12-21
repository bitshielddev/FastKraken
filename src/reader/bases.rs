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

const SHOWN: usize = 12;

pub(crate) struct Picker {
    open: bool,
    pub(super) filter: Entity<CommitInput>,
    pick: Option<(String, usize)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Choice {
    pub(crate) name: String,
    pub(crate) about: String,
    pub(crate) icon: &'static str,
    pub(crate) base: Base,
}

impl Picker {
    pub(super) fn new(cx: &mut Context<Tab>) -> Self {
        let filter = cx.new(|cx| CommitInput::with_placeholder(cx, "Find a branch, tag or commit"));
        cx.observe(&filter, |_, _, cx| cx.notify()).detach();
        Self { open: false, filter, pick: None }
    }

    pub(super) fn open(&self) -> bool {
        self.open
    }

    pub(super) fn close(&mut self) {
        self.open = false;
    }

    pub(super) fn start(&mut self, window: &mut Window, cx: &mut Context<Tab>) {
        self.open = true;
        self.pick = None;
        self.filter.update(cx, |field, cx| field.clear(cx));
        window.focus(&self.filter.focus_handle(cx), cx);
    }
}

pub(crate) fn field_focused(ui: &Ui, window: &Window, cx: &App) -> bool {
    let filtering = ui.reader.picker.filter.focus_handle(cx).is_focused(window);
    let hidden = !super::showing(ui) || !ui.reader.message_drawn();
    (filtering && !ui.reader.picker.open) || (hidden && ui.reader.message.focused(window, cx))
}

pub(crate) fn choices(ui: &Ui, query: &str) -> Vec<Choice> {
    let Some(Scope::Branch { branch, base }) = ui.reader.scope() else { return Vec::new() };
    let query = query.trim().to_lowercase();
    let mut found = Vec::new();
    if query.is_empty() && *base != Base::Suggested {
        let usual = Scope::Branch { branch: branch.clone(), base: Base::Suggested }.suggestion(Known::of(ui));
        if let Some(usual) = usual {
            let about = crate::guard::display(&usual);
            found.push(Choice { name: "Usual base".to_owned(), about, icon: "undo", base: Base::Suggested });
        }
    }
    let listed = |kind: Kind| ui.refs.items.iter().filter(move |item| item.kind == kind && item.oid.is_some());
    for (kind, root, icon) in [(Kind::Branch, "refs/heads/", "branch"), (Kind::Remote, "refs/remotes/", "cloud"), (Kind::Tag, "refs/tags/", "tag")] {
        for item in listed(kind) {
            let name = item.name.to_string_lossy().into_owned();
            if (kind == Kind::Branch && item.name == *branch) || !name.to_lowercase().contains(&query) {
                continue;
            }
            let mut full = OsString::from(root);
            full.push(&item.name);
            let about = item.oid.as_deref().map(short).unwrap_or_default().to_owned();
            found.push(Choice { name, about, icon, base: Base::Ref(full) });
        }
    }
    if query.is_empty() {
        return found;
    }
    for row in &ui.history {
        if row.oid.starts_with(&query) || row.subject.to_lowercase().contains(&query) {
            let base = Base::Commit(row.oid.clone());
            found.push(Choice { name: row.subject.clone(), about: short(&row.oid).to_owned(), icon: "commit", base });
        }
    }
    if validate_oid(&query).is_ok() && !found.iter().any(|choice| choice.base == Base::Commit(query.clone())) {
        let name = format!("Commit {}", short(&query));
        found.push(Choice { name, about: String::new(), icon: "commit", base: Base::Commit(query) });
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
            tab.dispatch(view::Action::Reader(Action::Base(choice.base.clone())), window, cx);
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
        Some(Scope::Branch { base, .. }) => Some(base.clone()),
        _ => None,
    };
    let more = found.len().saturating_sub(SHOWN);
    let rows = found.iter().take(SHOWN).enumerate().map(|(index, choice)| {
        let row = kit::item(("reader-base", index), choice.name.clone());
        let row = if current.as_ref() == Some(&choice.base) { row.check(true) } else { row.icon(choice.icon) };
        row.meta(choice.about.clone())
            .highlighted(at == Some(index))
            .on(view::Action::Reader(Action::Base(choice.base.clone())), cx)
    });
    kit::float()
        .w(px(360.))
        .flex()
        .flex_col()
        .child(
            div()
                .p_2()
                .border_b_1()
                .border_color(rgb(palette().line))
                .key_context("ReaderBases")
                .child(ui.reader.picker.filter.clone()),
        )
        .child(div().px_3().pt_2().child(kit::muted("Read what this branch adds to")))
        .when(found.is_empty(), |d| d.child(div().px_3().py_2().child(kit::muted("No branch, tag or commit matches."))))
        .child(div().py_1().flex().flex_col().children(rows))
        .when(more > 0, |d| {
            d.child(div().px_3().pb_2().child(kit::muted(format!("{more} more. Type to narrow the list."))))
        })
}
