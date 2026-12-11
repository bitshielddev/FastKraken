use super::{
    Action, BUSY, GONE, Kind,
    peek::{self, Peek},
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
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::atomic::Ordering,
    time::{Duration, Instant},
};

const FILES: usize = 200;
const INCOMING: usize = 10;
const MINE: usize = 5;
const SHOWN_FILES: usize = 12;
const DEADLINE: Duration = Duration::from_secs(15);
const PAUSE: Duration = Duration::from_millis(150);
const SUPERSEDED: &str = "Another repository was chosen";

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Counted {
    pub(crate) path: String,
    pub(crate) added: Option<usize>,
    pub(crate) removed: Option<usize>,
    status: Option<&'static str>,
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
    pub(crate) conflicted: Vec<String>,
    pub(crate) staged: Vec<Counted>,
    pub(crate) unstaged: Vec<Counted>,
    pub(crate) incoming: Vec<Commit>,
    pub(crate) mine: Vec<(Commit, bool)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Mark {
    pub(crate) path: PathBuf,
    pub(crate) state: Option<State>,
    pub(crate) probed: Option<Instant>,
}

pub(crate) struct Detail {
    pub(crate) path: PathBuf,
    pub(crate) mark: Mark,
    pub(crate) read: Result<Read, String>,
}

pub(crate) fn numstat(output: &[u8]) -> Vec<Counted> {
    let mut fields = output.split(|&byte| byte == 0).peekable();
    let mut statuses = HashMap::new();
    // With --raw and --numstat together, Git writes the raw entries first.
    while fields.peek().is_some_and(|header| header.starts_with(b":")) {
        let Some(code) = fields.next().and_then(|header| header.rsplit(|&byte| byte == b' ').next()) else { break };
        let old = fields.next();
        let path = if crate::repository::paired_status(code) { fields.next() } else { old };
        let Some(path) = path else { break };
        if statuses.len() < FILES && let Some(status) = crate::repository::changed_status(code) {
            statuses.insert(path, status);
        }
    }
    let mut counted = Vec::new();
    let count = |value| std::str::from_utf8(value).ok().and_then(|text| text.parse().ok());
    while counted.len() < FILES {
        let Some(field) = fields.next() else { break };
        let mut parts = field.splitn(3, |&byte| byte == b'\t');
        let (Some(added), Some(removed), Some(path)) = (parts.next(), parts.next(), parts.next()) else { continue };
        let Some(path) = (if path.is_empty() { fields.nth(1) } else { Some(path) }) else { break };
        counted.push(Counted {
            path: String::from_utf8_lossy(path).into_owned(),
            added: count(added),
            removed: count(removed),
            status: statuses.get(path).copied(),
        });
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

fn run(command: &mut std::process::Command, deadline: Instant, current: &dyn Fn() -> bool) -> Result<Vec<u8>, String> {
    if !current() {
        return Err(SUPERSEDED.to_owned());
    }
    unrecorded(command, deadline)
}

fn log(repo: &Repository, count: usize, range: &[&str], deadline: Instant, current: &dyn Fn() -> bool) -> Result<Vec<Commit>, String> {
    let mut command = repo.read_command();
    command.args(["log", &format!("--max-count={count}"), "--no-show-signature", "--no-color", "-z", "--format=%H%x00%h%x00%an%x00%at%x00%s"]);
    command.args(range).arg("--");
    Ok(commits(&run(&mut command, deadline, current)?))
}

pub(crate) fn read(repo: &Repository, summary: &Summary, current: &dyn Fn() -> bool) -> Result<Read, String> {
    let deadline = Instant::now() + DEADLINE;
    let conflicted: Vec<String> = if summary.changes.conflicted > 0 {
        let mut command = repo.read_command();
        command.args(["diff", "--name-only", "-z", "--no-color", "--diff-filter=U"]);
        let output = run(&mut command, deadline, current)?;
        output.split(|&byte| byte == 0).filter(|name| !name.is_empty()).map(|name| String::from_utf8_lossy(name).into_owned()).collect()
    } else {
        Vec::new()
    };
    let diff = |cached: bool| -> Result<Vec<Counted>, String> {
        let mut command = repo.read_command();
        command.args(["diff", "--raw", "--numstat", "-z", "--no-color", "--no-ext-diff", "--no-renames"]);
        if cached {
            command.arg("--cached");
        }
        let counted = numstat(&run(&mut command, deadline, current)?);
        Ok(counted.into_iter().filter(|file| !conflicted.contains(&file.path)).collect())
    };
    let born = summary.head.is_some();
    let staged = diff(true)?;
    let unstaged = diff(false)?;
    let tracking = summary.upstream.is_some() && summary.sync.is_some();
    let incoming = match summary.sync {
        Some((_, behind)) if tracking && behind > 0 => log(repo, INCOMING, &["HEAD..@{upstream}"], deadline, current)?,
        _ => Vec::new(),
    };
    let mine = if born { log(repo, MINE, &["HEAD"], deadline, current)? } else { Vec::new() };
    let unpushed: HashSet<String> = if born && (tracking || summary.unpublished) {
        let mut command = repo.read_command();
        command.args(["rev-list", &format!("--max-count={MINE}"), "HEAD", "--not", "--remotes"]);
        String::from_utf8_lossy(&run(&mut command, deadline, current)?).lines().map(str::to_owned).collect()
    } else {
        HashSet::new()
    };
    let mine = mine.into_iter().map(|commit| {
        let pending = unpushed.contains(&commit.oid);
        (commit, pending)
    });
    Ok(Read { conflicted, staged, unstaged, incoming, mine: mine.collect() })
}

fn mark(path: &Path, cx: &mut Context<Tab>) -> Mark {
    let model = overview::shared(cx);
    let record = model.as_ref().and_then(|model| model.read(cx).cache().record(path));
    Mark { path: path.to_owned(), state: record.and_then(|record| record.state.clone()), probed: record.and_then(Record::probed) }
}

pub(crate) fn cancel(state: &mut super::State) {
    state.reading = None;
    let next = state.ticket();
    state.latest.store(next, Ordering::SeqCst);
}

pub(crate) fn follow(tab: &mut Tab, cx: &mut Context<Tab>) {
    let focus = tab.ui.repos.focus.clone().filter(|_| tab.ui.repos.open);
    if tab.ui.repos.expanded.is_some() && tab.ui.repos.expanded != focus {
        tab.ui.repos.expanded = None;
    }
    if peek::held(&tab.ui) && peek::current(&tab.ui).is_none() {
        peek::close(tab);
    }
    let Some(path) = focus else {
        tab.ui.repos.detail = None;
        cancel(&mut tab.ui.repos);
        return;
    };
    let mark = mark(&path, cx);
    let current = tab.ui.repos.detail.as_ref().is_some_and(|detail| detail.mark == mark);
    let reading = tab.ui.repos.reading.as_ref().is_some_and(|(_, was)| *was == mark);
    if current || reading {
        return;
    }
    if !matches!(mark.state, Some(State::Ready(_))) {
        cancel(&mut tab.ui.repos);
        tab.ui.repos.detail = Some(Detail { path, mark, read: Ok(Read::default()) });
        return;
    }
    let ticket = tab.ui.repos.ticket();
    tab.ui.repos.latest.store(ticket, Ordering::SeqCst);
    tab.ui.repos.reading = Some((ticket, mark));
    cx.spawn(async move |tab, cx| {
        cx.background_executor().timer(PAUSE).await;
        let _ = tab.update(cx, |tab, cx| start(tab, ticket, cx));
    })
    .detach();
}

fn start(tab: &mut Tab, ticket: u64, cx: &mut Context<Tab>) {
    let Some((_, mark)) = tab.ui.repos.reading.clone().filter(|(reading, _)| *reading == ticket) else { return };
    let Some(State::Ready(summary)) = mark.state.clone() else { return };
    let model = overview::shared(cx);
    let known = model.as_ref().and_then(|model| model.read(cx).cache().record(&mark.path).and_then(Record::repository).cloned());
    let latest = tab.ui.repos.latest.clone();
    let path = mark.path.clone();
    Tab::work(
        cx,
        move || {
            let current = || latest.load(Ordering::SeqCst) == ticket;
            let repo = match known {
                Some(repo) => repo,
                None => super::opened_quietly(&path, Instant::now() + DEADLINE)?,
            };
            read(&repo, &summary, &current)
        },
        move |tab, read, cx| {
            if tab.ui.repos.reading.as_ref().map(|(ticket, _)| *ticket) != Some(ticket) {
                return;
            }
            tab.ui.repos.reading = None;
            tab.ui.repos.detail = Some(Detail { path: mark.path.clone(), mark, read });
            peek::refresh(tab, cx);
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
        Some((1, 0)) => Some("Nothing to pull. 1 commit here is not pushed yet".to_owned()),
        Some((ahead, 0)) if ahead > 1 => Some(format!("Nothing to pull. {ahead} commits here are not pushed yet")),
        _ => None,
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Offered {
    pub(crate) kind: Kind,
    pub(crate) blocked: Option<String>,
    pub(crate) tip: String,
}

pub(crate) fn offered(state: &super::State, record: Option<&Record>, missing: bool) -> [Offered; 3] {
    let summary = record.and_then(Record::summary).filter(|_| !missing);
    let blocked = fetch_blocked(state, record, missing);
    let pull = blocked.clone().or_else(|| summary.and_then(pull_blocked));
    let push = blocked.clone().or_else(|| summary.and_then(push_blocked));
    let made = |kind, blocked: Option<String>, ready: &str| Offered { kind, tip: blocked.clone().unwrap_or_else(|| ready.to_owned()), blocked };
    [
        made(Kind::Fetch, blocked.clone(), "Fetch this repository from every remote"),
        made(Kind::Pull, pull, "Fast-forward the branch from its upstream; nothing is merged or rebased"),
        made(Kind::Push, push, "Push the branch to its upstream; FastKraken never forces a push"),
    ]
}

pub(crate) fn focused_offers(ui: &view::Ui, cx: &gpui::App) -> Option<[Offered; 3]> {
    let path = ui.repos.focus.as_ref()?;
    let row = super::rows(ui, cx).into_iter().find(|row| row.path == *path)?;
    let model = overview::shared(cx)?;
    let overview = model.read(cx);
    Some(offered(&ui.repos, overview.cache().record(path), row.missing))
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

fn shown_files(state: &super::State, repository: &Path, count: usize) -> usize {
    if state.expanded.as_deref() == Some(repository) { count } else { count.min(SHOWN_FILES) }
}

pub(crate) fn listed(ui: &view::Ui) -> Vec<Peek> {
    let state = &ui.repos;
    let Some(detail) = state.detail.as_ref().filter(|detail| state.focus.as_ref() == Some(&detail.path)) else { return Vec::new() };
    let Ok(read) = &detail.read else { return Vec::new() };
    [(true, &read.staged), (false, &read.unstaged)]
        .into_iter()
        .flat_map(|(staged, list)| {
            list.iter().take(shown_files(state, &detail.path, list.len())).map(move |file| Peek {
                repository: detail.path.clone(),
                path: file.path.clone(),
                staged,
            })
        })
        .collect()
}

fn file_line<T: Desk>(file: &Counted, peek: Peek, open: bool, index: usize, cx: &Context<T>) -> Stateful<Div> {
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
    let id = (if peek.staged { "overview-staged-file" } else { "overview-unstaged-file" }, index);
    kit::row(id, open)
        .w_auto()
        .mx(px(-12.))
        .pl(px(10.))
        .pr_3()
        .h(px(22.))
        .gap_2()
        .children(file.status.map(kit::badge))
        .child(kit::fit(file.path.clone()).size(TEXT_SMALL).color(if open { palette().text } else { palette().text_2 }).cut(kit::Cut::Start).grow())
        .child(counted)
        .tooltip(kit::tip(file.path.clone()))
        .on_click(cx.listener(move |app, _, window, cx| app.dispatch(view::Action::Repos(Action::File(peek.clone())), window, cx)))
}

fn files<T: Desk>(title: &str, list: &[Counted], extra: Option<String>, repository: &Path, staged: bool, ui: &view::Ui, cx: &Context<T>) -> Div {
    let mut block = div().flex().flex_col().child(section(title.to_owned(), Some(list.len())));
    if list.is_empty() && extra.is_none() {
        block = block.child(kit::muted("None"));
    }
    let open = peek::current(ui);
    let shown = shown_files(&ui.repos, repository, list.len());
    for (index, file) in list.iter().take(shown).enumerate() {
        let peek = Peek { repository: repository.to_owned(), path: file.path.clone(), staged };
        let chosen = open == Some(&peek);
        block = block.child(file_line(file, peek, chosen, index, cx));
    }
    if list.len() > shown {
        let more = list.len() - shown;
        let id = if staged { "overview-staged-more" } else { "overview-unstaged-more" };
        let more = kit::link(id, format!("Show {more} more"), view::Action::Repos(Action::MoreFiles(repository.to_owned())), cx);
        block = block.child(div().h(px(22.)).flex().items_center().child(more));
    } else if list.len() >= FILES {
        block = block.child(kit::muted(format!("Only the first {FILES} are listed")));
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
        .bg(rgb(palette().panel))
        .border_l_1()
        .border_color(rgb(palette().line));
    if state.report
        && let Some(batch) = state.batch()
    {
        return super::bulk_view::panel(frame, ui, batch, cx);
    }
    let frame = frame.children(super::bulk_view::bar::<T>(ui, cx));
    let scroll = div().id("overview-panel-body").flex_1().min_h_0().flex().flex_col().px_3().pt_3().pb_3().overflow_y_scroll();
    let focused = state.focus.as_ref().and_then(|path| shown.all.iter().find(|row| row.row.path == *path));
    let Some(ranked) = focused else {
        return frame.child(scroll.child(div().pt_1().child(kit::muted("Choose a repository to see its changes, the commits waiting to come in and the latest on its branch."))));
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
    if record.is_some_and(Record::network_volume) {
        notes.push("Network volume · checked periodically".to_owned());
    }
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
    let entry = record.and_then(|record| record.fetch.as_deref());
    if let Some(trouble) = entry.and_then(|entry| entry.trouble.as_ref()) {
        notes.push(trouble.sentence());
    }
    if ranked.muted {
        notes.push("Muted until it changes.".to_owned());
    }
    if ranked.kept {
        notes.push("Kept at the top of its section.".to_owned());
    }
    let facts = table::fetch_facts(record.filter(|_| !ranked.row.missing), now);
    let fetched = facts.line(now).map(|text| (text, facts.stale));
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
        .child(
            div()
                .flex()
                .items_center()
                .gap_1()
                .children(ranked.condition().and_then(overview::Condition::icon).map(|icon| kit::icon(icon).size(px(12.)).flex_shrink_0().text_color(rgb(ink))))
                .child(div().text_size(px(TEXT_SMALL)).font_weight(FontWeight::MEDIUM).text_color(rgb(ink)).child(reason)),
        )
        .children(summary.map(|summary| div().text_size(px(TEXT_TINY)).text_color(rgb(palette().text_2)).child(super::tracking(summary, entry, now))))
        .children(fetched.map(|(text, stale)| {
            let ink = if stale { palette().modified } else { palette().text_2 };
            div().text_size(px(TEXT_TINY)).text_color(rgb(ink)).child(text)
        }))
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
            if !read.conflicted.is_empty() {
                let mut block = div().flex().flex_col().child(section("Conflicts", Some(read.conflicted.len())));
                for path in read.conflicted.iter().take(SHOWN_FILES) {
                    block = block.child(
                        div()
                            .h(px(22.))
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(kit::fit(path.clone()).size(TEXT_SMALL).color(palette().text_2).cut(kit::Cut::Start).grow())
                            .child(div().flex_shrink_0().text_size(px(TEXT_TINY)).text_color(rgb(palette().deleted)).child("conflicted")),
                    );
                }
                if read.conflicted.len() > SHOWN_FILES {
                    block = block.child(kit::muted(format!("{} more", read.conflicted.len() - SHOWN_FILES)));
                }
                body = body.child(block);
            }
            body = body
                .child(files("Staged", &read.staged, None, &path, true, ui, cx))
                .child(files("Unstaged", &read.unstaged, untracked, &path, false, ui, cx));
            let behind = summary.sync.map_or(0, |(_, behind)| behind);
            let heading = match &summary.upstream {
                Some(upstream) => format!("Incoming from {upstream}"),
                None => "Incoming".to_owned(),
            };
            let mut incoming = div().flex().flex_col().child(section(heading, Some(behind)));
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
    let mut request = div().flex().flex_col().child(section("Pull request", None));
    if let Some(hosted) = record.and_then(overview::Record::hosted) {
        if let Some(pull) = &hosted.result.pull {
            request = request.child(kit::link("overview-pr-open", format!("#{} {}", pull.number, pull.title),
                view::Action::Handoff(crate::handoff::Action::OpenUrl(pull.page.clone())), cx));
        }
        if let Some(summary) = hosted.checks_text() {
            request = request.child(kit::muted(summary)).child(kit::link("overview-pr-checks", "View checks",
                view::Action::Repos(Action::OpenChecks(path.clone())), cx));
        }
        if let Some(summary) = hosted.default_text() {
            request = request.child(kit::muted(summary));
        }
        if hosted.result.pull.is_none() && hosted.checks().is_none() {
            let text = match hosted.result.unavailable {
                Some(crate::github::overview::Unavailable::Access) => "GitHub access unavailable",
                Some(_) => "GitHub did not answer",
                None => "No pull request for this branch",
            };
            request = request.child(kit::muted(text));
        } else if hosted.stale(now) {
            request = request.child(kit::muted(format!("Last checked {}", crate::overview::rank::age(now.saturating_sub(hosted.at)))));
        }
    }
    let request = (record.and_then(overview::Record::hosted).is_some()).then_some(request);
    let one = |kind| view::Action::Repos(Action::RunOn(kind, vec![path.clone()]));
    let mut footer = div().flex_shrink_0().px_3().py_2().flex().flex_wrap().gap_2().border_t_1().border_color(rgb(palette().line));
    let condition = ranked.condition();
    if condition == Some(overview::Condition::SignIn) {
        let blocked = super::sign_in_blocked(app.ui(), cx);
        footer = footer.child(
            kit::btn("overview-panel-sign-in", "Sign in…")
                .small()
                .icon("lock")
                .enabled(blocked.is_none())
                .tip(blocked.unwrap_or_else(|| "Fetch this repository once, answering what Git or ssh asks".to_owned()))
                .on(view::Action::Repos(Action::SignIn(path.clone())), cx),
        );
    }
    let retry = matches!(condition, Some(overview::Condition::Offline | overview::Condition::FetchFailed));
    for offer in offered(state, record, ranked.row.missing) {
        let (id, label, icon) = match offer.kind {
            Kind::Fetch if retry => ("overview-panel-fetch", "Retry", "fetch"),
            Kind::Fetch => ("overview-panel-fetch", "Fetch", "fetch"),
            Kind::Pull => ("overview-panel-pull", "Pull", "arrow-down"),
            Kind::Push => ("overview-panel-push", "Push", "arrow-up"),
            Kind::Switch | Kind::Restore | Kind::CreateFeature | Kind::OpenPullRequests => continue,
        };
        footer = footer.child(kit::btn(id, label).small().icon(icon).enabled(offer.blocked.is_none()).tip(offer.tip).on(one(offer.kind), cx));
    }
    frame.child(scroll.child(header).child(callout).child(body).children(request)).child(footer)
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
                Counted { path: "src/main.rs".into(), added: Some(3), removed: Some(1), status: None },
                Counted { path: "logo.png".into(), added: None, removed: None, status: None },
                Counted { path: "notes\twith tab.txt".into(), added: Some(0), removed: Some(2), status: None },
            ]
        );
        let renamed = numstat(b"1\t0\t\0old.txt\0new.txt\0");
        assert_eq!(renamed, [Counted { path: "new.txt".into(), added: Some(1), removed: Some(0), status: None }]);
        assert!(numstat(b"").is_empty());
    }

    #[test]
    fn combined_diff_keeps_binary_and_mode_only_statuses_without_guessing_from_counts() {
        let output = b":000000 100644 0000000 0123456 A\0:logo.png\0\
            :100644 100755 0123456 0123456 M\0script.sh\0\
            :100644 000000 0123456 0000000 D\0empty.txt\0\
            -\t-\t:logo.png\x000\t0\tscript.sh\x000\t0\tempty.txt\0";
        let read = numstat(output);
        let statuses: Vec<_> = read.iter().map(|file| (file.path.as_str(), file.status)).collect();
        assert_eq!(statuses, [(":logo.png", Some("Added")), ("script.sh", Some("Modified")), ("empty.txt", Some("Deleted"))]);
        assert_eq!((read[0].added, read[0].removed), (None, None));
        assert_eq!((read[1].added, read[1].removed), (Some(0), Some(0)));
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
