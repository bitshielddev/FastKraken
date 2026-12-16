use super::{Action, Base, Problem, Scope, push::LOCALLY, refusal};
use crate::{
    commands::{Availability, Command, Group, Target},
    compare, kit,
    pull_request::branch_of,
    repository::validate_oid,
    view::{self, Desk, Selection, Ui},
};
use gpui::{Context, Div, Stateful};
use std::ffi::OsStr;

fn picks(ui: &Ui, target: &Target) -> Option<(Result<Scope, Problem>, usize)> {
    if let Some(held) = compare::held(ui) {
        let about = match target {
            Target::Commit(oid) => {
                held.keys.iter().any(|rev| rev.oid() == Some(oid)) || ui.selection == Some(Selection::Commit(oid.clone()))
            }
            Target::Commits(oids) => oids == compare::picked_commits(ui),
            Target::Repo => Target::current(ui) == Target::Repo,
            _ => false,
        };
        let oids: Vec<String> = held.keys.iter().filter_map(|rev| rev.oid().map(str::to_owned)).collect();
        let hidden = compare::out_of_sight(ui, oids.iter().map(String::as_str));
        return about.then(|| (Scope::picked(held, &oids), hidden));
    }
    let picked = ui.compare.picked.as_ref().filter(|picked| picked.len() > 1)?;
    match target {
        Target::Commits(oids) if oids == compare::picked_commits(ui) => Some((Scope::picked(picked, oids), 0)),
        _ => None,
    }
}

fn name(ui: &Ui, target: &Target) -> String {
    match picks(ui, target) {
        Some((Ok(Scope::Commits(oids)), hidden)) if hidden > 0 => {
            format!("Read {}", super::screen::selected(oids.len(), hidden))
        }
        _ => "Read selected commits".to_owned(),
    }
}

fn listed(ui: &Ui, branch: &OsStr) -> bool {
    let current = ui.checked_out_branch().is_some_and(|name| OsStr::new(name) == branch);
    ui.refs.local(branch).is_some_and(|item| item.oid.is_some()) || (current && ui.reader.unlisted())
}

fn readable(ui: &Ui, scope: &Result<Scope, Problem>) -> Availability {
    Availability::unless(scope.as_ref().err().map(Problem::text).or_else(|| refusal(ui)))
}

pub(crate) const COMMANDS: &[Command] = &[
    Command::new(
        "branch.read",
        Group::Sync,
        |_, _| LOCALLY.into(),
        |ui, target, _| match branch_of(ui, target) {
            Some(branch) if listed(ui, branch) => Availability::unless(refusal(ui)),
            _ => Availability::Hidden,
        },
        |ui, target| {
            let branch = branch_of(ui, target)?.to_owned();
            Some(view::Action::Reader(Action::Open(Scope::Branch { branch, base: Base::Suggested })))
        },
    )
    .words(&["reader", "read changes", "read branch", "review changes", "unpushed commits"])
    .icon("book"),
    Command::new(
        "commit.read",
        Group::View,
        |_, _| "Read commit".into(),
        |ui, target, _| match target {
            Target::Commit(oid) if validate_oid(oid).is_ok() => Availability::unless(refusal(ui)),
            _ => Availability::Hidden,
        },
        |_, target| match target {
            Target::Commit(oid) => Some(view::Action::Reader(Action::Open(Scope::Commit(oid.clone())))),
            _ => None,
        },
    )
    .words(&["reader", "read changes", "read message", "review commit"])
    .icon("book"),
    Command::new(
        "commits.read",
        Group::View,
        name,
        |ui, target, _| match picks(ui, target) {
            Some((scope, _)) => readable(ui, &scope),
            None => Availability::Hidden,
        },
        |ui, target| Some(view::Action::Reader(Action::Open(picks(ui, target)?.0.ok()?))),
    )
    .words(&["reader", "read changes", "review commits"])
    .icon("book"),
];

pub(crate) struct Offer {
    pub(crate) label: String,
    pub(crate) tip: String,
    pub(crate) scope: Result<Scope, String>,
}

fn button<T: Desk>(id: &'static str, offer: Offer, cx: &Context<T>) -> Stateful<Div> {
    let enabled = offer.scope.is_ok();
    let action = offer.scope.map_or(view::Action::Dismiss, |scope| view::Action::Reader(Action::Open(scope)));
    kit::btn(id, offer.label).small().icon("book").enabled(enabled).tip(offer.tip).on(action, cx)
}

pub(crate) fn commit_offer(ui: &Ui, oid: &str) -> Offer {
    let scope = refusal(ui).map_or_else(|| Ok(Scope::Commit(oid.to_owned())), Err);
    let tip = scope.as_ref().err().cloned().unwrap_or_else(|| "Read this commit's message and changes in Reader".to_owned());
    Offer { label: "Read commit".to_owned(), tip, scope }
}

pub(crate) fn picked_offer(ui: &Ui) -> Option<Offer> {
    let target = match &ui.selection {
        Some(Selection::Commit(oid)) => Target::Commit(oid.clone()),
        Some(Selection::Compare { .. } | Selection::Commits) => Target::Commits(compare::picked_commits(ui).to_vec()),
        _ => return None,
    };
    let (scope, hidden) = picks(ui, &target)?;
    let full = name(ui, &target);
    let label = match &scope {
        Ok(Scope::Commits(oids)) if hidden > 0 => format!("Read {} commits, {hidden} hidden", oids.len()),
        _ => full.clone(),
    };
    let scope = scope.map_err(|problem| problem.text()).and_then(|scope| refusal(ui).map_or(Ok(scope), Err));
    let tip = scope.as_ref().err().cloned().unwrap_or_else(|| match hidden {
        0 => "Read the messages and changes of these commits in Reader".to_owned(),
        _ => full,
    });
    Some(Offer { label, tip, scope })
}

pub(crate) fn commit_button<T: Desk>(ui: &Ui, oid: &str, cx: &Context<T>) -> Stateful<Div> {
    button("read-commit", commit_offer(ui, oid), cx)
}

pub(crate) fn picked_button<T: Desk>(ui: &Ui, cx: &Context<T>) -> Option<Stateful<Div>> {
    Some(button("read-picked", picked_offer(ui)?, cx))
}
