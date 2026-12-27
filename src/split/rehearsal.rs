use super::{
    Source, open,
    plan::{self, Draft, Mended, Plan},
    units::Cut,
    view,
};
use crate::{
    Tab,
    guard::{Seen, display},
    notice::Notice,
    repository::Repository,
    view::Tone,
};
use gpui::Context;
use serde_json::Value;
use std::{path::Path, sync::Arc};

fn units(cut: &Cut, name: &str) -> Vec<String> {
    let (path, nth) = match name.rsplit_once('#') {
        Some((path, nth)) => (path, nth.parse::<usize>().ok()),
        None => (name, None),
    };
    let Some(file) = cut.files.iter().find(|file| file.path == Path::new(path)) else { return vec![name.to_owned()] };
    let ids = file.units().iter().map(|unit| unit.id.to_string());
    match nth {
        Some(nth) => ids.skip(nth.saturating_sub(1)).take(1).collect(),
        None => ids.collect(),
    }
}

fn drafts(cut: &Cut, script: &str) -> Result<Vec<Draft>, String> {
    let read: Value = serde_json::from_str(script).map_err(|error| error.to_string())?;
    let text = |value: &Value, key: &str| value[key].as_str().unwrap_or_default().to_owned();
    let commits = read.as_array().ok_or("A list of commits was expected.")?;
    let draft = |commit: &Value| Draft {
        summary: text(commit, "summary"),
        body: text(commit, "body"),
        reason: text(commit, "reason"),
        units: commit["units"].as_array().into_iter().flatten().filter_map(Value::as_str).flat_map(|name| units(cut, name)).collect(),
    };
    Ok(commits.iter().map(draft).collect())
}

fn read(repo: &Repository, commit: &str, seen: &Seen, script: &str) -> Result<(Source, Plan, Mended), String> {
    let branch = seen.head_ref.as_deref().map(display).unwrap_or_default();
    let source = open(repo, commit, &branch, seen)??;
    let drafts = drafts(&source.cut, script)?;
    let (plan, mended) = plan::check(&source.cut, &source.carried, drafts)?;
    Ok((source, plan, mended))
}

pub(crate) fn pose(tab: &mut Tab, commit: String, script: String, cx: &mut Context<Tab>) {
    let Some(repo) = tab.repo.clone() else { return };
    let seen = Seen::of(&tab.ui);
    let epoch = tab.epoch;
    Tab::work(
        cx,
        move || read(&repo, &commit, &seen, &script),
        move |tab, result, cx| {
            if tab.epoch != epoch {
                return;
            }
            match result {
                Ok((source, plan, mended)) => view::show(tab, Arc::new(source), plan, mended, cx),
                Err(error) => {
                    tab.ui.notices.show(Notice::new(Tone::Info, "This commit cannot be split", error));
                }
            }
            cx.notify();
        },
    );
}
