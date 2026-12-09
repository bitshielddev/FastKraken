use super::{
    Action, BUSY, GONE, Kind,
    table::{self, Layout, Shown},
};
use crate::{
    Tab, kit,
    overview::{self, Place, Record, State, Summary},
    repository::{Repository, unrecorded},
    theme::*,
    view::{self, Desk},
};
use crate::theme::px;
use gpui::{Context, Div, FontWeight, Stateful, div, prelude::*, rgb};
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

const FILES: usize = 200;
const INCOMING: usize = 10;
const MINE: usize = 5;
const SHOWN_FILES: usize = 12;
const DEADLINE: Duration = Duration::from_secs(15);

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Counted {
    pub(crate) path: String,
    pub(crate) added: Option<usize>,
    pub(crate) removed: Option<usize>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Commit {
    pub(crate) oid: String,
    pub(crate) short: String,
    pub(crate) author: String,
    pub(crate) time: i64,
    pub(crate) subject: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Read {
    pub(crate) staged: Vec<Counted>,
    pub(crate) unstaged: Vec<Counted>,
    pub(crate) incoming: Vec<Commit>,
    pub(crate) mine: Vec<(Commit, bool)>,
}

pub(crate) struct Detail {
    pub(crate) path: PathBuf,
    pub(crate) state: Option<State>,
    pub(crate) read: Result<Read, String>,
}

pub(crate) fn numstat(output: &[u8]) -> Vec<Counted> {
    let fields: Vec<&[u8]> = output.split(|&byte| byte == 0).collect();
    let mut counted = Vec::new();
    let mut at = 0;
    while at < fields.len() && counted.len() < FILES {
        let field = String::from_utf8_lossy(fields[at]).into_owned();
        at += 1;
        let mut parts = field.splitn(3, '\t');
        let (Some(added), Some(removed), Some(path)) = (parts.next(), parts.next(), parts.next()) else { continue };
        let path = if path.is_empty() {
            let renamed = fields.get(at + 1).map(|name| String::from_utf8_lossy(name).into_owned()).unwrap_or_default();
            at += 2;
            renamed
        } else {
            path.to_owned()
        };
        counted.push(Counted { path, added: added.parse().ok(), removed: removed.parse().ok() });
    }
    counted
}

pub(crate) fn commits(output: &[u8]) -> Vec<Commit> {
    let output = output.strip_suffix(&[0]).unwrap_or(output);
    if output.is_empty() {
        return Vec::new();
    }
    let fields: Vec<String> = output.split(|&byte| byte == 0).map(|field| String::from_utf8_lossy(field).trim_start_matches('\n').to_owned()).collect();
    fields
        .chunks_exact(5)
        .map(|record| Commit {
            oid: record[0].clone(),
            short: record[1].clone(),
            author: record[2].clone(),
            time: record[3].parse().unwrap_or(0),
            subject: record[4].clone(),
        })
        .collect()
}

fn log(repo: &Repository, count: usize, range: &[&str], deadline: Instant) -> Result<Vec<Commit>, String> {
    let mut command = repo.read_command();
    command.args(["log", &format!("--max-count={count}"), "--no-show-signature", "--no-color", "-z", "--format=%H%x00%h%x00%an%x00%at%x00%s"]);
    command.args(range).arg("--");
    Ok(commits(&unrecorded(&mut command, deadline)?))
}

pub(crate) fn read(path: &Path, summary: &Summary) -> Result<Read, String> {
    let deadline = Instant::now() + DEADLINE;
    let repo = super::opened_quietly(path, deadline)?;
    let diff = |cached: bool| -> Result<Vec<Counted>, String> {
        let mut command = repo.read_command();
        command.args(["diff", "--numstat", "-z", "--no-color", "--no-ext-diff", "--no-renames"]);
        if cached {
            command.arg("--cached");
        }
        Ok(numstat(&unrecorded(&mut command, deadline)?))
    };
    let born = summary.head.is_some();
    let staged = if born { diff(true)? } else { Vec::new() };
    let unstaged = diff(false)?;
    let tracking = summary.upstream.is_some() && summary.sync.is_some();
    let incoming = match summary.sync {
        Some((_, behind)) if tracking && behind > 0 => log(&repo, INCOMING, &["HEAD..@{upstream}"], deadline)?,
        _ => Vec::new(),
    };
    let mine = if born { log(&repo, MINE, &["HEAD"], deadline)? } else { Vec::new() };
    let unpushed: HashSet<String> = if born && (tracking || summary.unpublished) {
        let mut command = repo.read_command();
        command.args(["rev-list", &format!("--max-count={MINE}"), "HEAD", "--not", "--remotes"]);
        String::from_utf8_lossy(&unrecorded(&mut command, deadline)?).lines().map(str::to_owned).collect()
    } else {
        HashSet::new()
    };
    let mine = mine.into_iter().map(|commit| {
        let pending = unpushed.contains(&commit.oid);
        (commit, pending)
    });
    Ok(Read { staged, unstaged, incoming, mine: mine.collect() })
}

pub(crate) fn follow(tab: &mut Tab, cx: &mut Context<Tab>) {
    let Some(path) = tab.ui.repos.focus.clone().filter(|_| tab.ui.repos.open) else {
        tab.ui.repos.detail = None;
        tab.ui.repos.reading = None;
        return;
    };
    let model = overview::shared(cx);
    let state = model.as_ref().and_then(|model| model.read(cx).cache().record(&path)).and_then(|record| record.state.as_ref());
    let current = tab.ui.repos.detail.as_ref().is_some_and(|detail| detail.path == path && detail.state.as_ref() == state);
    let reading = tab.ui.repos.reading.as_ref().is_some_and(|(_, read, was)| *read == path && was.as_ref() == state);
    if current || reading {
        return;
    }
    let state_now = state.cloned();
    let Some(State::Ready(summary)) = state_now.clone() else {
        tab.ui.repos.reading = None;
        tab.ui.repos.detail = Some(Detail { path, state: state_now, read: Ok(Read::default()) });
        return;
    };
    let ticket = tab.ui.repos.ticket();
    tab.ui.repos.reading = Some((ticket, path.clone(), state_now.clone()));
    let reading = path.clone();
    Tab::work(
        cx,
        move || read(&reading, &summary),
        move |tab, read, cx| {
            if tab.ui.repos.reading.as_ref().map(|(ticket, ..)| *ticket) != Some(ticket) {
                return;
            }
            tab.ui.repos.reading = None;
            tab.ui.repos.detail = Some(Detail { path, state: state_now, read });
            cx.notify();
        },
    );
}

pub(crate) fn fetch_blocked(state: &super::State, record: Option<&Record>, missing: bool) -> Option<String> {
    if state.running() {
        return Some(BUSY.to_owned());
    }
    if missing {
        return Some(GONE.to_owned());
    }
    match record.and_then(|record| record.state.as_ref()) {
        None => Some("Wait for the first check of this repository".to_owned()),
        Some(State::Ready(_)) => None,
        Some(State::Missing) => Some(GONE.to_owned()),
        Some(State::Unanswered) => Some("Git is not answering here; wait for the next check".to_owned()),
        Some(State::Unopenable(_) | State::Failed(_)) => Some("FastKraken can't read this repository".to_owned()),
    }
}

fn branch_of(summary: &Summary) -> Option<&str> {
    match &summary.place {
        Place::Branch(name) => Some(name),
        _ => None,
    }
}

pub(crate) fn pull_blocked(summary: &Summary) -> Option<String> {
    if let Some(operation) = &summary.operation {
        return Some(format!("Finish or stop the {} in its tab first", operation.kind.noun()));
    }
    let Some(branch) = branch_of(summary) else {
        return Some(match summary.place {
            Place::Unborn(_) => "There are no commits here to pull into yet".to_owned(),
            _ => "HEAD is detached, so there is no branch to pull into".to_owned(),
        });
    };
    let Some(upstream) = summary.upstream.as_deref() else { return Some(format!("{branch} has no upstream to pull from")) };
    match summary.sync {
        None => Some(format!("{upstream} no longer exists")),
        Some((ahead, behind)) if ahead > 0 && behind > 0 => {
            Some(format!("{branch} and {upstream} have both moved on, so a fast-forward can't work; merge or rebase in its tab"))
        }
        _ => None,
    }
}

pub(crate) fn push_blocked(summary: &Summary) -> Option<String> {
    if let Some(operation) = &summary.operation {
        return Some(format!("Finish or stop the {} in its tab first", operation.kind.noun()));
    }
    let Some(branch) = branch_of(summary) else {
        return Some(match summary.place {
            Place::Unborn(_) => "There are no commits here to push yet".to_owned(),
            _ => "HEAD is detached, so there is no branch to push".to_owned(),
        });
    };
    let Some(upstream) = summary.upstream.as_deref() else {
        return Some(format!("{branch} is not published yet; push it from its tab to choose where it goes"));
    };
    match summary.sync {
        None => Some(format!("{upstream} no longer exists")),
        Some((0, _)) => Some(format!("{branch} has no commits that {upstream} lacks")),
        Some((_, behind)) if behind > 0 => Some(format!("Pull first: {upstream} has commits {branch} lacks, and FastKraken never forces a push")),
        Some(_) => None,
    }
}

fn section(title: impl Into<gpui::SharedString>, count: Option<usize>) -> Div {
    div()
        .pt_3()
        .pb_1()
        .flex()
        .items_center()
        .gap_2()
        .child(kit::label(title))
        .children(count.map(|count| div().text_size(px(TEXT_TINY)).text_color(rgb(palette().text_3)).child(count.to_string())))
}

fn file_line(file: &Counted) -> Div {
    let counted = match (file.added, file.removed) {
        (Some(added), Some(removed)) => div()
            .flex()
            .flex_shrink_0()
            .gap_1()
            .text_size(px(TEXT_TINY))
            .child(div().text_color(rgb(palette().added)).child(format!("+{added}")))
            .child(div().text_color(rgb(palette().deleted)).child(format!("−{removed}"))),
        _ => div().flex_shrink_0().text_size(px(TEXT_TINY)).text_color(rgb(palette().text_3)).child("binary"),
    };
    div()
        .h(px(22.))
        .flex()
        .items_center()
        .gap_2()
        .child(kit::fit(file.path.clone()).size(TEXT_SMALL).color(palette().text_2).cut(kit::Cut::Start).grow())
        .child(counted)
}

fn files(title: &str, list: &[Counted], extra: Option<String>) -> Div {
    let mut block = div().flex().flex_col().child(section(title.to_owned(), Some(list.len())));
    if list.is_empty() && extra.is_none() {
        block = block.child(kit::muted("None"));
    }
    for file in list.iter().take(SHOWN_FILES) {
        block = block.child(file_line(file));
    }
    if list.len() > SHOWN_FILES {
        let more = list.len() - SHOWN_FILES;
        let said = if list.len() >= FILES { format!("{more} more, or more still") } else { format!("{more} more") };
        block = block.child(kit::muted(said));
    }
    block.children(extra.map(kit::muted))
}

fn commit_line(commit: &Commit, unpushed: bool, now: i64) -> Div {
    div()
        .h(px(22.))
        .flex()
        .items_center()
        .gap_2()
        .child(kit::fit(commit.short.clone()).size(TEXT_TINY).color(palette().text_3).mono())
        .child(kit::fit(commit.subject.clone()).size(TEXT_SMALL).color(palette().text).grow())
        .when(unpushed, |d| d.child(kit::icon("arrow-up").size(px(11.)).flex_shrink_0().text_color(rgb(palette().accent))))
        .child(div().flex_shrink_0().text_size(px(TEXT_TINY)).text_color(rgb(palette().text_3)).child(overview::rank::short_age(now - commit.time)))
}

pub(crate) fn panel<T: Desk>(app: &T, shown: &Shown, layout: &Layout, cx: &mut Context<T>) -> Stateful<Div> {
    let ui = app.ui();
    let state = &ui.repos;
    let frame = div()
        .id("overview-panel")
        .w(px(layout.panel))
        .h_full()
        .flex_shrink_0()
        .flex()
        .flex_col()
        .px_3()
        .pt_3()
        .pb_3()
        .bg(rgb(palette().panel))
        .border_l_1()
        .border_color(rgb(palette().line))
        .overflow_y_scroll();
    let focused = state.focus.as_ref().and_then(|path| shown.all.iter().find(|row| row.row.path == *path));
    let Some(ranked) = focused else {
        return frame.child(div().pt_4().child(kit::muted("Choose a repository to see its changes, the commits waiting to come in and the latest on its branch.")));
    };
    let path = ranked.row.path.clone();
    let model = overview::model(cx);
    let overview = model.read(cx);
    let record = overview.cache().record(&path);
    let summary = record.and_then(Record::summary).filter(|_| !ranked.row.missing);
    let now = view::now();
    let header = div()
        .flex()
        .items_center()
        .gap_2()
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .child(div().h(px(20.)).flex().items_center().min_w_0().child(kit::fit(ranked.row.name.clone()).size(15.).weight(FontWeight::SEMIBOLD).grow()))
                .child(
                    div()
                        .h(px(16.))
                        .flex()
                        .items_center()
                        .min_w_0()
                        .child(kit::fit(ranked.row.parent.clone()).size(TEXT_TINY).color(palette().text_3).cut(kit::Cut::Start).grow()),
                ),
        )
        .child(
            kit::btn("overview-panel-open", "Open")
                .small()
                .icon("external")
                .hint("↩")
                .enabled(!ranked.row.missing)
                .tip(if ranked.row.missing { GONE } else { "Open in a tab (Return or double-click the row)" })
                .tracked(&state.panel, view::Action::Repos(Action::OpenRepository(path.clone())), cx),
        );
    let (reason, ink) = match &ranked.verdict {
        Some(verdict) => (verdict.reason.clone(), table::tint(verdict.condition.tint())),
        None => ("Checking…".to_owned(), palette().text_3),
    };
    let mut notes = Vec::new();
    if let Some(slow) = record.and_then(Record::slow) {
        notes.push(slow.to_owned());
    }
    match record.and_then(|record| record.state.as_ref()) {
        Some(State::Unanswered) => {
            notes.push(format!("Git did not answer within {} seconds, so the check was stopped. It is tried again later.", overview::DEADLINE.as_secs()))
        }
        Some(State::Failed(error) | State::Unopenable(error)) => notes.extend(error.lines().next().map(str::to_owned)),
        _ => {}
    }
    if ranked.muted {
        notes.push("Muted until it changes.".to_owned());
    }
    if ranked.kept {
        notes.push("Kept at the top of its section.".to_owned());
    }
    let callout = div()
        .mt_3()
        .px_3()
        .py_2()
        .flex()
        .flex_col()
        .gap_1()
        .rounded(px(RADIUS))
        .border_l_2()
        .border_color(rgb(ink))
        .bg(rgb(palette().canvas))
        .child(div().text_size(px(TEXT_SMALL)).font_weight(FontWeight::MEDIUM).text_color(rgb(ink)).child(reason))
        .children(summary.map(|summary| div().text_size(px(TEXT_TINY)).text_color(rgb(palette().text_2)).child(summary.tracking())))
        .children(notes.into_iter().map(|note| div().text_size(px(TEXT_TINY)).text_color(rgb(palette().text_3)).child(note)));
    let detail = state.detail.as_ref().filter(|detail| detail.path == path);
    let mut body = div().flex().flex_col();
    match (summary, detail.map(|detail| &detail.read)) {
        (None, _) => {}
        (Some(_), None) => body = body.child(div().pt_3().child(kit::muted("Reading changes and commits…"))),
        (Some(_), Some(Err(error))) => {
            body = body.child(div().pt_3().child(kit::muted(format!("Couldn't read the details: {}", error.lines().next().unwrap_or_default()))))
        }
        (Some(summary), Some(Ok(read))) => {
            let untracked = (summary.changes.untracked > 0).then(|| match summary.changes.untracked {
                1 => "1 untracked file or folder".to_owned(),
                count => format!("{count} untracked files or folders"),
            });
            body = body.child(files("Staged", &read.staged, None)).child(files("Unstaged", &read.unstaged, untracked));
            let behind = summary.sync.map_or(0, |(_, behind)| behind);
            let mut incoming = div().flex().flex_col().child(section("Incoming", Some(behind)));
            if read.incoming.is_empty() {
                let said = match (&summary.upstream, summary.sync) {
                    (None, _) => "No upstream to bring commits from".to_owned(),
                    (Some(upstream), None) => format!("{upstream} no longer exists"),
                    (Some(upstream), Some(_)) => format!("Nothing new on {upstream} since the last fetch"),
                };
                incoming = incoming.child(kit::muted(said));
            }
            for commit in &read.incoming {
                incoming = incoming.child(commit_line(commit, false, now));
            }
            if behind > read.incoming.len() && !read.incoming.is_empty() {
                incoming = incoming.child(kit::muted(format!("{} more", behind - read.incoming.len())));
            }
            let mut mine = div().flex().flex_col().child(section("On this branch", None));
            if read.mine.is_empty() {
                mine = mine.child(kit::muted("No commits yet"));
            }
            for (commit, unpushed) in &read.mine {
                mine = mine.child(commit_line(commit, *unpushed, now));
            }
            if read.mine.iter().any(|(_, unpushed)| *unpushed) {
                mine = mine.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .child(kit::icon("arrow-up").size(px(11.)).text_color(rgb(palette().accent)))
                        .child(kit::muted("not pushed yet")),
                );
            }
            body = body.child(incoming).child(mine);
        }
    }
    let request = div().flex().flex_col().child(section("Pull request", None)).child(kit::muted("Nothing known yet"));
    let blocked = fetch_blocked(state, record, ranked.row.missing);
    let pull = blocked.clone().or_else(|| summary.and_then(pull_blocked));
    let push = blocked.clone().or_else(|| summary.and_then(push_blocked));
    let one = |kind| view::Action::Repos(Action::RunOn(kind, vec![path.clone()]));
    let buttons = div()
        .pt_3()
        .flex()
        .flex_wrap()
        .gap_2()
        .child(
            kit::btn("overview-panel-fetch", "Fetch")
                .small()
                .icon("fetch")
                .enabled(blocked.is_none())
                .tip(blocked.clone().unwrap_or_else(|| "Fetch this repository from every remote".to_owned()))
                .on(one(Kind::Fetch), cx),
        )
        .child(
            kit::btn("overview-panel-pull", "Pull")
                .small()
                .icon("arrow-down")
                .enabled(pull.is_none())
                .tip(pull.clone().unwrap_or_else(|| "Fast-forward the branch from its upstream; nothing is merged or rebased".to_owned()))
                .on(one(Kind::Pull), cx),
        )
        .child(
            kit::btn("overview-panel-push", "Push")
                .small()
                .icon("arrow-up")
                .enabled(push.is_none())
                .tip(push.clone().unwrap_or_else(|| "Push the branch to its upstream; FastKraken never forces a push".to_owned()))
                .on(one(Kind::Push), cx),
        );
    frame.child(header).child(callout).child(buttons).child(body).child(request)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numstat_reads_counts_binary_files_and_names_with_tabs() {
        let output = b"3\t1\tsrc/main.rs\0-\t-\tlogo.png\x000\t2\tnotes\twith tab.txt\0";
        let counted = numstat(output);
        assert_eq!(
            counted,
            [
                Counted { path: "src/main.rs".into(), added: Some(3), removed: Some(1) },
                Counted { path: "logo.png".into(), added: None, removed: None },
                Counted { path: "notes\twith tab.txt".into(), added: Some(0), removed: Some(2) },
            ]
        );
        let renamed = numstat(b"1\t0\t\0old.txt\0new.txt\0");
        assert_eq!(renamed, [Counted { path: "new.txt".into(), added: Some(1), removed: Some(0) }]);
        assert!(numstat(b"").is_empty());
    }

    #[test]
    fn log_records_split_into_commits() {
        let output = b"aaaa\0aa\0Ash\x001700000000\0First\0\nbbbb\0bb\0Birch\x001700000100\0Second\0";
        let read = commits(output);
        assert_eq!(read.len(), 2);
        assert_eq!((read[1].oid.as_str(), read[1].short.as_str(), read[1].author.as_str(), read[1].time, read[1].subject.as_str()), ("bbbb", "bb", "Birch", 1_700_000_100, "Second"));
        assert!(commits(b"").is_empty());
    }
}
