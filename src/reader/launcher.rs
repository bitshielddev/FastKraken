use super::{Action, bases, commands::CURRENT, picked_offer, refusal};
use crate::{
    commands::{self, Entry, Group, Target},
    compare, kit,
    view::{self, Desk, Menu, Selection, Ui},
};
use gpui::{App, Context, Div, prelude::*};

fn item(id: &'static str, title: String, icon: &'static str, action: Result<view::Action, String>) -> Entry {
    let (action, disabled) = match action {
        Ok(action) => (Some(action), None),
        Err(why) => (None, Some(why)),
    };
    Entry {
        id, title, icon: Some(icon), group: Group::Reader, shortcut: None, danger: false, disabled, action,
        children: Vec::new(), mark: None, check: None, note: None,
    }
}

pub(crate) fn menu(ui: &Ui, cx: &App) -> Vec<Entry> {
    let repo = |id: &str| commands::entry(commands::find(id)?, ui, &Target::Repo, cx);
    let current = repo("branch.read").unwrap_or_else(|| {
        let why = if ui.detached { "No branch is checked out" } else { "The current branch has no commits available" };
        item("branch.read", CURRENT.into(), "book", Err(why.into()))
    });
    let mut rows = vec![Entry { group: Group::Reader, ..current }];
    if let Some(compare) = repo("reader.compare") {
        rows.push(Entry { title: "Compare branches…".into(), ..compare });
    }
    if compare::reader_scope(ui).is_some() {
        let title = match ui.selection {
            Some(Selection::Compare { since_fork: false, .. }) => "Read since divergence",
            _ => "Read this comparison",
        };
        let action = refusal(ui).map_or(Ok(view::Action::Compare(compare::Action::Read)), Err);
        rows.push(item("compare.read", title.into(), "branch", action));
    }
    if let Some(Selection::Commit(oid)) = &ui.selection {
        rows.extend(commands::listed(ui, &Target::Commit(oid.clone()), &["commit.read"], cx));
    }
    let (label, action) = match picked_offer(ui) {
        Some(offer) => (offer.label, offer.scope.map(|scope| view::Action::Reader(Action::Open(scope)))),
        None => ("Read selected commits".into(), Err("Click a commit, then Shift-click another to select a range".into())),
    };
    rows.push(Entry { group: Group::View, ..item("commits.read", label, "history", action) });
    for run in ui.reader.runs() {
        let action = view::Action::Reader(Action::See(run.scope, super::Due::Preview));
        rows.push(Entry { group: Group::Copy, ..item("reader.writing", format!("Writing: {}", run.covers), "pencil", Ok(action)) });
    }
    rows.extend(repo("reader.saved").map(|saved| Entry { group: Group::Copy, ..saved }));
    if let Some(help) = repo("app.reader-help") {
        rows.push(Entry { title: "Reader and AI walkthroughs".into(), ..help });
    }
    rows
}

pub(crate) fn launcher<T: Desk>(app: &T, icons: bool, cx: &mut Context<T>) -> Div {
    let ui = app.ui();
    let menu = matches!(ui.menu, Some(Menu::Reader));
    let choosing = ui.reader.picker.comparing();
    let button = kit::btn("reader-menu", "Reader")
        .icon("book")
        .trailing("chevron-down")
        .selected(menu || choosing)
        .tip("Read commits, compare branches or create an AI walkthrough")
        .bare(icons)
        .on(view::Action::Menu((!menu).then_some(Menu::Reader)), cx);
    view::held(button)
        .when(menu, |d| {
            let entries = commands::entries_of(ui, &Menu::Reader, cx);
            d.child(kit::popover(commands::surface(entries, 278., ui.menu_cursor, cx), true))
        })
        .when(choosing, |d| d.child(kit::popover(bases::surface(app, cx), true)))
}
