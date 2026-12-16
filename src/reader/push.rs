use super::{Action, Base, Local, Scope};
use crate::{
    notice::Outcome,
    pull_request::{Landscape, offered},
    remotes::Went,
    repository::{Repository, Revisions},
    view,
};
use gpui::SharedString;
use std::ffi::OsStr;

pub(crate) const LOCALLY: &str = "Read changes locally";

pub(crate) fn after_push(repo: &Repository, branch: &OsStr, sent: &[Went]) -> Option<Scope> {
    if sent.is_empty() {
        return None;
    }
    let whole = Scope::Branch { branch: branch.to_owned(), base: Base::Suggested };
    let onto = Landscape::read(repo).ok().and_then(|found| whole.suggestion(found.known()));
    let resolved = onto.and_then(|onto| Local::of(repo).resolve(&whole, Some(&onto)).ok());
    let empty = resolved.as_ref().is_some_and(|found| found.commits.is_empty());
    if resolved.is_some() && !empty {
        return Some(whole);
    }
    let mut widest: Option<(usize, Scope)> = None;
    for went in sent {
        let Some((old, new)) = &went.moved else { continue };
        let Some(scope) = Scope::pushed(&went.place, old, new) else { continue };
        let count = repo.count(&Revisions::reachable(new.as_str()).not(old.as_str())).unwrap_or(0);
        if count > widest.as_ref().map_or(0, |(most, _)| *most) {
            widest = Some((count, scope));
        }
    }
    let created = sent.iter().any(|went| went.moved.is_none());
    widest.map(|(_, scope)| scope).or_else(|| (created && !empty).then_some(whole))
}

pub(crate) fn offer(repo: &Repository, branch: &OsStr, sent: &[Went]) -> Option<(SharedString, view::Action)> {
    Some((LOCALLY.into(), view::Action::Reader(Action::Open(after_push(repo, branch, sent)?))))
}

pub(crate) fn told(outcome: Outcome, repo: &Repository, branch: &OsStr, sent: &[Went]) -> Outcome {
    offered(outcome, offer(repo, branch, sent))
}
