use crate::{
    Tab, kit, overview,
    repository::{Repository, unrecorded, validate_oid},
    settings::{self, Memory},
    tabs, theme::*,
    view::{self, Desk, Selection},
};
use crate::theme::px;
use gpui::{Context, Div, FontWeight, ScrollStrategy, UniformListScrollHandle, div, prelude::*, rgb, uniform_list};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    hash::{DefaultHasher, Hash, Hasher},
    ops::Range,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

const DAY: i64 = 86_400;
const PER_REPOSITORY: usize = 200;
const PAGE: usize = 500;
const LOOK: Duration = Duration::from_secs(5);
const RETRY: Duration = Duration::from_secs(60);
const DEADLINE: Duration = Duration::from_secs(15);
const COLORS: [u32; 10] = [0xf7da20, 0x72b1ee, 0xa898f0, 0xe88fb0, 0x5fd3b8, 0xf29b5e, 0x83c861, 0xc9a78f, 0xe98b91, 0x7acddc];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Period {
    #[default]
    Day,
    Week,
    Since,
}

impl Period {
    fn title(self) -> &'static str {
        match self {
            Self::Day => "Last 24 hours",
            Self::Week => "Last 7 days",
            Self::Since => "Since you last looked",
        }
    }

    fn cutoff(self, now: i64, previous: Option<i64>) -> i64 {
        match self {
            Self::Day => now.saturating_sub(DAY),
            Self::Week => now.saturating_sub(7 * DAY),
            Self::Since => previous.map_or_else(|| now.saturating_sub(DAY), |at| at.min(now)),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Saved {
    collection: u64,
    looked: i64,
    #[serde(default)]
    period: Period,
}

fn kept(entries: impl IntoIterator<Item = Saved>) -> Vec<Saved> {
    let mut by_collection: BTreeMap<u64, Saved> = BTreeMap::new();
    for entry in entries {
        if by_collection.get(&entry.collection).is_none_or(|saved| saved.looked <= entry.looked) {
            by_collection.insert(entry.collection, entry);
        }
    }
    let mut entries: Vec<_> = by_collection.into_values().collect();
    entries.sort_by_key(|entry| (std::cmp::Reverse(entry.looked), entry.collection));
    entries.truncate(crate::collections::COLLECTIONS);
    entries
}

pub(crate) fn merged(ours: &Value, theirs: &Value) -> Value {
    let entries = [theirs, ours].into_iter().flat_map(|values| {
        values.as_array().into_iter().flatten().filter_map(|value| serde_json::from_value::<Saved>(value.clone()).ok())
    });
    serde_json::to_value(kept(entries)).unwrap_or_else(|_| ours.clone())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Key {
    path: PathBuf,
    oid: String,
}

#[derive(Clone, Debug)]
pub(crate) enum Action {
    Period(Period),
    Focus(Key),
    Open(Key),
    OpenFocused,
    Copy,
    Only(PathBuf),
    All,
    Page(usize),
    Refresh,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Branch {
    reference: String,
    tip: String,
    local: Option<String>,
    remote_head: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Commit {
    oid: String,
    short: String,
    author: String,
    time: i64,
    subject: String,
    parent: Option<String>,
}

struct Lane {
    stamp: u64,
    branch: Option<Branch>,
    floor: i64,
    commits: Vec<Commit>,
    not_pulled: BTreeSet<String>,
    capped: bool,
}

#[derive(Default)]
struct Slot {
    checked: Option<Instant>,
    lane: Option<Arc<Lane>>,
    failed: Option<String>,
}

struct Detail {
    files: Vec<super::panel::Counted>,
    conflicted: Vec<String>,
}

#[derive(Default)]
pub(crate) struct State {
    collection: Option<u64>,
    owner: Option<u64>,
    revision: u64,
    period: Period,
    previous: Option<i64>,
    opened: i64,
    paths: Vec<PathBuf>,
    slots: BTreeMap<PathBuf, Slot>,
    running: BTreeSet<PathBuf>,
    timer: Option<gpui::Task<()>>,
    focus: Option<Key>,
    detail: Option<Result<Detail, String>>,
    detail_ticket: u64,
    detail_running: bool,
    only: Option<PathBuf>,
    page: usize,
    scroll: UniformListScrollHandle,
}

impl State {
    pub(crate) fn has_focus(&self) -> bool {
        self.focus.is_some()
    }

    pub(crate) fn event(&self, path: &Path, oid: &str, now: i64) -> Option<(Key, bool)> {
        self.collection?;
        let lane = self.slots.get(path)?.lane.as_ref()?;
        let cutoff = self.period.cutoff(now, self.previous);
        lane.commits.iter().find(|commit| commit.oid == oid && commit.time >= cutoff)?;
        Some((Key { path: path.to_owned(), oid: oid.to_owned() }, lane.not_pulled.contains(oid)))
    }

    pub(crate) fn detail_includes(&self, path: &str) -> bool {
        self.detail.as_ref().and_then(|detail| detail.as_ref().ok())
            .is_some_and(|detail| detail.files.iter().any(|file| file.path == path))
    }
}

fn refs(repo: &Repository, fallback: &str, deadline: Instant) -> Result<Option<Branch>, String> {
    let bytes = unrecorded(repo.read_command().args([
        "for-each-ref", "--format=%(refname)%00%(objectname)%00%(symref)", "refs/heads", "refs/remotes",
    ]), deadline)?;
    let mut found = BTreeMap::new();
    for line in bytes.split(|&byte| byte == b'\n') {
        let mut fields = line.split(|&byte| byte == 0).map(std::str::from_utf8);
        let (Some(Ok(name)), Some(Ok(oid)), Some(Ok(sym))) = (fields.next(), fields.next(), fields.next()) else { continue };
        if validate_oid(oid).is_ok() {
            found.insert(name, (oid, sym));
        }
    }
    let symbolic = |name: &str, target: &str| {
        let remote = name.strip_prefix("refs/remotes/")?.strip_suffix("/HEAD")?;
        let local = target.strip_prefix(&format!("refs/remotes/{remote}/"))?;
        if local == "HEAD" || local.is_empty() {
            return None;
        }
        let (oid, _) = found.get(target)?;
        Some(Branch {
            reference: target.to_owned(), tip: (*oid).to_owned(), remote_head: Some(name.to_owned()),
            local: found.get(format!("refs/heads/{local}").as_str()).map(|&(oid, _)| oid.to_owned()),
        })
    };
    if let Some(branch) = found.get("refs/remotes/origin/HEAD").and_then(|&(_, target)| symbolic("refs/remotes/origin/HEAD", target)) {
        return Ok(Some(branch));
    }
    if let Some(branch) = found.iter().find_map(|(&name, &(_, target))| symbolic(name, target)) {
        return Ok(Some(branch));
    }
    for name in [fallback, "main", "master", "trunk"] {
        let local = found.get(format!("refs/heads/{name}").as_str()).map(|&(oid, _)| oid.to_owned());
        let reference = format!("refs/remotes/origin/{name}");
        if let Some(&(tip, _)) = found.get(reference.as_str()) {
            return Ok(Some(Branch { reference, tip: tip.to_owned(), local, remote_head: None }));
        }
    }
    Ok([fallback, "main", "master", "trunk"].into_iter().find_map(|name| {
        let reference = format!("refs/heads/{name}");
        let &(tip, _) = found.get(reference.as_str())?;
        let tip = tip.to_owned();
        Some(Branch { reference, local: Some(tip.clone()), tip, remote_head: None })
    }))
}

fn stamp(repo: &Repository, known: Option<&Branch>, fallback: &str) -> u64 {
    let common = repo.common_dir();
    let mut state = DefaultHasher::new();
    repo.opened_identity().hash(&mut state);
    fallback.hash(&mut state);
    let mut read = |path: &Path| {
        fs::metadata(common.join(path)).ok().map(|meta| (meta.mtime(), meta.mtime_nsec(), meta.ino(), meta.len())).hash(&mut state);
    };
    for path in ["packed-refs", "reftable/tables.list", "config", "refs/remotes/origin/HEAD"] {
        read(Path::new(path));
    }
    for name in [fallback, "main", "master", "trunk"] {
        read(Path::new(&format!("refs/heads/{name}")));
        read(Path::new(&format!("refs/remotes/origin/{name}")));
    }
    if let Some(branch) = known {
        read(Path::new(&branch.reference));
        if let Some(default) = &branch.remote_head {
            read(Path::new(default));
            if let Some(remote) = default.strip_suffix("/HEAD")
                && let Some(local) = branch.reference.strip_prefix(remote).and_then(|rest| rest.strip_prefix('/'))
            {
                read(Path::new(&format!("refs/heads/{local}")));
            }
        }
    }
    state.finish()
}

fn records(repo: &Repository, revision: &str, floor: i64, deadline: Instant) -> Result<Vec<Commit>, String> {
    let bytes = unrecorded(repo.read_command().args([
        "log", "--first-parent", "--no-show-signature", "--no-color", "-z",
        "--format=%H%x00%h%x00%an%x00%ct%x00%s%x00%P",
        &format!("--since=@{floor}"), &format!("--max-count={}", PER_REPOSITORY + 1),
        revision, "--",
    ]), deadline)?;
    let fields: Vec<_> = bytes.split(|&byte| byte == 0).collect();
    Ok(fields.chunks_exact(6).filter_map(|row| {
        let oid = std::str::from_utf8(row[0]).ok()?;
        let time = std::str::from_utf8(row[3]).ok()?.parse().ok()?;
        validate_oid(oid).ok()?;
        let parent = std::str::from_utf8(row[5]).ok()?.split_whitespace().next().map(str::to_owned);
        Some(Commit {
            oid: oid.to_owned(), short: String::from_utf8_lossy(row[1]).into_owned(),
            author: String::from_utf8_lossy(row[2]).into_owned(), time,
            subject: String::from_utf8_lossy(row[4]).into_owned(), parent,
        })
    }).collect())
}

fn remote_only(repo: &Repository, branch: &Branch, rows: &[Commit], floor: i64, deadline: Instant) -> Result<BTreeSet<String>, String> {
    let Some(local) = branch.local.as_deref() else { return Ok(rows.iter().map(|row| row.oid.clone()).collect()) };
    if local == branch.tip {
        return Ok(BTreeSet::new());
    }
    let bytes = unrecorded(repo.read_command().args([
        "rev-list", "--first-parent", &format!("--since=@{floor}"), &format!("--max-count={PER_REPOSITORY}"),
        &branch.tip, &format!("^{local}"), "--",
    ]), deadline)?;
    Ok(String::from_utf8_lossy(&bytes).lines().filter(|oid| validate_oid(oid).is_ok()).map(str::to_owned).collect())
}

fn read(repo: &Repository, previous: Option<Arc<Lane>>, fallback: &str, floor: i64, deadline: Instant) -> Result<Arc<Lane>, String> {
    let mark = stamp(repo, previous.as_ref().and_then(|lane| lane.branch.as_ref()), fallback);
    if let Some(lane) = &previous
        && lane.stamp == mark && lane.floor <= floor
    {
        return Ok(lane.clone());
    }
    let branch = refs(repo, fallback, deadline)?;
    let stamp = stamp(repo, branch.as_ref(), fallback);
    let Some(default) = &branch else {
        return Ok(Arc::new(Lane { stamp, branch, floor, commits: Vec::new(), not_pulled: BTreeSet::new(), capped: false }));
    };
    let prior = previous.as_ref().filter(|lane| lane.floor <= floor)
        .and_then(|lane| lane.branch.as_ref().filter(|before| before.reference == default.reference).map(|before| (lane, before)));
    let mut capped = false;
    let found = match prior {
        Some((lane, before)) if before.tip == default.tip => {
            capped = lane.capped;
            Some(lane.commits.iter().filter(|row| row.time >= floor).cloned().collect())
        }
        Some((lane, before)) => records(repo, &format!("{}..{}", before.tip, default.tip), floor, deadline).ok().and_then(|mut new| {
            if new.len() > PER_REPOSITORY {
                Some(new)
            } else if new.last().and_then(|row| row.parent.as_deref()) == Some(before.tip.as_str()) {
                new.extend(lane.commits.iter().filter(|row| row.time >= floor).cloned());
                capped = lane.capped;
                Some(new)
            } else {
                None
            }
        }),
        None => None,
    };
    let mut commits = match found {
        Some(found) => found,
        None => records(repo, &default.tip, floor, deadline)?,
    };
    capped |= commits.len() > PER_REPOSITORY;
    commits.truncate(PER_REPOSITORY);
    let not_pulled = remote_only(repo, default, &commits, floor, deadline)?;
    Ok(Arc::new(Lane { stamp, branch, floor, commits, not_pulled, capped }))
}

fn save(tab: &mut Tab, cx: &mut Context<Tab>) {
    let activity = &tab.ui.repos.activity;
    let Some(collection) = activity.collection else { return };
    let saved = Saved { collection, looked: activity.opened, period: activity.period };
    Memory::update(cx, |memory| {
        memory.activity = kept(memory.activity.iter().copied().chain(std::iter::once(saved)));
    });
}

pub(crate) fn hide(tab: &mut Tab) {
    let state = &mut tab.ui.repos.activity;
    state.collection = None;
    state.timer = None;
}

pub(crate) fn show(tab: &mut Tab, cx: &mut Context<Tab>) {
    let collection = settings::memory(cx).and_then(|memory| super::shown_collection(&tab.ui, memory)).map(|collection| collection.id);
    let Some(collection) = collection.filter(|_| tab.front) else { hide(tab); return };
    if tab.ui.repos.activity.collection == Some(collection) {
        follow(tab, cx);
        return;
    }
    let saved = settings::memory(cx).and_then(|memory| memory.activity.iter().find(|entry| entry.collection == collection)).copied();
    let state = &mut tab.ui.repos.activity;
    if state.owner != Some(collection) {
        state.owner = Some(collection);
        state.revision += 1;
        state.slots.clear();
        state.focus = None;
        state.detail = None;
        state.detail_ticket += 1;
        state.only = None;
        state.page = 0;
        state.scroll.scroll_to_item(0, ScrollStrategy::Top);
    }
    state.collection = Some(collection);
    state.previous = saved.map(|entry| entry.looked);
    state.opened = view::now();
    state.period = saved.map_or_else(Period::default, |entry| entry.period);
    state.timer = Some(cx.spawn(async move |tab, cx| {
        loop {
            cx.background_executor().timer(LOOK).await;
            let active = tab.update(cx, |tab, cx| {
                if !tab.front || tab.ui.repos.activity.collection != Some(collection) {
                    return false;
                }
                follow(tab, cx);
                cx.notify();
                true
            });
            if !matches!(active, Ok(true)) {
                break;
            }
        }
    }));
    save(tab, cx);
    follow(tab, cx);
}

pub(crate) fn follow(tab: &mut Tab, cx: &mut Context<Tab>) {
    let state = &mut tab.ui.repos.activity;
    let Some(id) = state.collection.filter(|_| tab.front) else { return };
    let Some(paths) = settings::memory(cx).and_then(|memory| crate::collections::find(&memory.collections, id)).map(|collection| collection.paths()) else { return };
    if paths != state.paths {
        let kept: BTreeSet<_> = paths.iter().collect();
        state.slots.retain(|path, _| kept.contains(path));
        if state.focus.as_ref().is_some_and(|focus| !kept.contains(&focus.path)) {
            state.focus = None;
            state.detail = None;
            state.detail_ticket += 1;
        }
        if state.only.as_ref().is_some_and(|only| !kept.contains(only)) {
            state.only = None;
        }
        state.paths = paths;
    }
    let floor = state.period.cutoff(view::now(), state.previous);
    let at = Instant::now();
    let lanes = state.paths.iter().filter(|path| !state.running.contains(*path));
    let mut pending: Vec<_> = lanes.filter_map(|path| {
        let slot = state.slots.get(path);
        let checked = slot.and_then(|slot| slot.checked);
        let wait = if slot.is_some_and(|slot| slot.failed.is_some()) { RETRY } else { LOOK };
        checked.is_none_or(|last| at.saturating_duration_since(last) >= wait).then(|| (checked, path.clone()))
    }).collect();
    pending.sort_unstable();
    let mut queued = Vec::new();
    for (_, path) in pending.into_iter().take(super::LIMIT.saturating_sub(state.running.len())) {
        let slot = state.slots.entry(path.clone()).or_default();
        state.running.insert(path.clone());
        slot.checked = Some(at);
        queued.push((path, slot.lane.clone(), state.revision));
    }
    let fallback = settings::settings(cx).default_branch();
    for (path, lane, revision) in queued {
        let known = overview::shared(cx).and_then(|model| model.read(cx).cache().record(&path).and_then(|record| record.repository().cloned()));
        let fallback = fallback.clone();
        let working = path.clone();
        Tab::work(cx, move || {
            let deadline = Instant::now() + DEADLINE;
            let repo = known.map_or_else(|| super::opened_quietly(&working, deadline), Ok)?;
            read(&repo, lane, &fallback, floor, deadline)
        }, move |tab, result, cx| {
            let state = &mut tab.ui.repos.activity;
            state.running.remove(&path);
            if state.revision == revision && let Some(slot) = state.slots.get_mut(&path) {
                let needed = state.period.cutoff(view::now(), state.previous);
                slot.checked = Some(Instant::now());
                match result {
                    Ok(lane) => {
                        if lane.floor > needed {
                            slot.checked = None;
                        }
                        slot.lane = Some(lane);
                        slot.failed = None;
                    }
                    Err(error) => slot.failed = Some(error.lines().next().unwrap_or_default().to_owned()),
                }
            }
            follow(tab, cx);
            cx.notify();
        });
    }
}

fn load_detail(path: &Path, oid: &str, conflicts: bool) -> Result<Detail, String> {
    validate_oid(oid)?;
    let deadline = Instant::now() + DEADLINE;
    let repo = super::opened_quietly(path, deadline)?;
    let output = unrecorded(repo.read_command().args([
        "show", "--format=", "--no-show-signature", "--no-color", "--diff-merges=first-parent",
        "--root", "--numstat", "-z", oid, "--",
    ]), deadline)?;
    let files = super::panel::numstat(&output);
    let conflicted = if conflicts {
        let paths = unrecorded(repo.read_command().args(["diff", "--name-only", "--diff-filter=U", "-z", "--"]), deadline)?;
        paths.split(|&byte| byte == 0).filter_map(|item| {
            let path = String::from_utf8_lossy(item);
            files.iter().any(|file| file.path == path).then(|| path.into_owned())
        }).collect()
    } else {
        Vec::new()
    };
    Ok(Detail { files, conflicted })
}

fn focus(tab: &mut Tab, key: Key, cx: &mut Context<Tab>) {
    let state = &mut tab.ui.repos.activity;
    if state.focus.as_ref() == Some(&key) {
        return;
    }
    if let Some(lane) = state.slots.get(&key.path).and_then(|slot| slot.lane.as_ref())
        && lane.commits.iter().any(|commit| commit.oid == key.oid)
    {
        state.focus = Some(key);
        state.detail = None;
        state.detail_ticket += 1;
        read_focus(tab, cx);
    }
}

fn read_focus(tab: &mut Tab, cx: &mut Context<Tab>) {
    let state = &mut tab.ui.repos.activity;
    if state.detail_running || state.collection.is_none() {
        return;
    }
    let Some(key) = state.focus.clone() else { return };
    let ticket = state.detail_ticket;
    state.detail_running = true;
    let conflicts = overview::shared(cx).is_some_and(|model| {
        model.read(cx).cache().record(&key.path).and_then(|record| record.summary()).is_some_and(|summary| summary.changes.conflicted > 0)
    });
    Tab::work(cx, move || load_detail(&key.path, &key.oid, conflicts), move |tab, detail, cx| {
        let state = &mut tab.ui.repos.activity;
        state.detail_running = false;
        if state.detail_ticket == ticket {
            state.detail = Some(detail);
            cx.notify();
        } else {
            read_focus(tab, cx);
        }
    });
}

fn open(tab: &mut Tab, key: Key, cx: &mut Context<Tab>) {
    if !tabs::open_elsewhere(key.path, move |opened, cx| opened.select(Selection::Commit(key.oid), cx), cx) {
        tab.refuse("The repository needs the FastKraken window".to_owned(), cx);
    }
}

pub(crate) fn dispatch(tab: &mut Tab, action: Action, cx: &mut Context<Tab>) {
    let state = &mut tab.ui.repos.activity;
    if state.collection.is_none() {
        return;
    }
    match action {
        Action::Period(period) => {
            state.period = period;
            state.page = 0;
            for slot in state.slots.values_mut() {
                slot.checked = None;
            }
            state.scroll.scroll_to_item(0, ScrollStrategy::Top);
            save(tab, cx);
            follow(tab, cx);
        }
        Action::Only(path) => {
            state.only = Some(path);
            state.page = 0;
            state.scroll.scroll_to_item(0, ScrollStrategy::Top);
        }
        Action::All => {
            state.only = None;
            state.page = 0;
            state.scroll.scroll_to_item(0, ScrollStrategy::Top);
        }
        Action::Page(page) => {
            state.page = page;
            state.scroll.scroll_to_item(0, ScrollStrategy::Top);
        }
        Action::Focus(key) => focus(tab, key, cx),
        Action::Open(key) => open(tab, key, cx),
        Action::OpenFocused => {
            if let Some(key) = state.focus.clone() {
                open(tab, key, cx);
            }
        }
        Action::Copy => {
            if let Some(key) = &state.focus {
                view::copy(key.oid.clone(), cx);
            }
        }
        Action::Refresh => {
            for slot in state.slots.values_mut() {
                slot.checked = None;
            }
            follow(tab, cx);
        }
    }
    cx.notify();
}

fn action(action: Action) -> view::Action {
    view::Action::Repos(super::Action::Activity(action))
}

#[derive(Clone)]
struct Event {
    key: Key,
    service: String,
    commit: Commit,
    color: u32,
    lane: usize,
    not_pulled: bool,
}

enum Line {
    Event(Event),
    LastLook,
}

#[derive(Clone, Copy)]
struct Span {
    lane: usize,
    first: usize,
    last: usize,
    color: u32,
}

fn repo_name(path: &Path, cx: &gpui::App) -> String {
    super::display_name(path, cx).unwrap_or_else(|| super::folder_name(path))
}

fn lanes<T: Desk>(app: &T, cx: &mut Context<T>) -> Div {
    let state = &app.ui().repos.activity;
    let palette = palette();
    let rows: Vec<_> = state.paths.iter().enumerate().map(|(index, path)| {
        let name = repo_name(path, cx);
        kit::btn(("activity-repository", index), name)
            .icon("repo")
            .small()
            .ghost()
            .selected(state.only.as_ref() == Some(path))
            .on(action(Action::Only(path.clone())), cx)
    }).collect();
    let periods: Vec<_> = [Period::Day, Period::Week, Period::Since].into_iter().enumerate().map(|(index, period)| {
        let mut button = kit::btn(("activity-period", index), period.title()).small().ghost().selected(state.period == period);
        if period == Period::Since && let Some(previous) = state.previous {
            button = button.tip(format!("Last looked {}", crate::dates::short(previous)));
        }
        button.on(action(Action::Period(period)), cx)
    }).collect();
    div().w(px(186.)).flex_shrink_0().h_full().flex().flex_col().bg(rgb(palette.panel)).border_r_1().border_color(rgb(palette.line))
        .child(div().px_3().pt_3().pb_1().child(kit::muted("Period")))
        .child(div().px_2().flex().flex_col().items_start().children(periods))
        .child(div().px_3().pt_3().pb_1().child(kit::muted("Repositories")))
        .child(div().id("activity-repositories").flex_1().min_h_0().px_2().flex().flex_col().items_start().overflow_y_scroll()
            .child(kit::btn("activity-all", "All repositories").small().ghost().selected(state.only.is_none()).on(action(Action::All), cx))
            .children(rows))
}

fn lane_width(count: usize) -> f32 {
    (count as f32 * 12. + 12.).clamp(22., 144.)
}

fn row<T: Desk>(event: &Event, at: usize, active: bool, count: usize, spans: &[Span], wide: bool, cx: &mut Context<T>) -> gpui::Stateful<Div> {
    let palette = palette();
    let lanes = lane_width(count);
    let position = |lane| 7. + (lanes - 14.) * lane as f32 / count.saturating_sub(1).max(1) as f32;
    let band = div().relative().w(px(lanes)).flex_shrink_0().h_full()
        .children(spans.iter().filter(|track| track.first <= at && at <= track.last && track.first < track.last)
            .filter(|track| count <= 40 || track.lane == event.lane)
            .map(|track| {
                let start = if track.first == at { 14. } else { 0. };
                let end = if track.last == at { 15. } else { 0. };
                div().absolute().left(px(position(track.lane))).top(px(start)).bottom(px(end))
                    .w(px(1.)).bg(rgb(track.color)).opacity(0.45)
            }))
        .child(div().absolute().left(px(position(event.lane) - 3.)).top(px(11.))
            .w(px(7.)).h(px(7.)).rounded_full().bg(rgb(event.color)));
    let key = event.key.clone();
    let when = view::when(event.commit.time, &view::date_of(event.commit.time), view::now());
    div().id(("activity-event", at)).h(px(29.)).w_full().flex().items_center().gap_2().pr_2()
        .border_b_1().border_color(rgb(palette.line))
        .when(active, |row| row.bg(rgb(palette.selected)))
        .when(!active, |row| row.hover(|row| row.bg(rgb(palette.hover))))
        .child(band)
        .child(div().w(px(104.)).min_w_0().child(kit::fit(event.service.clone()).size(TEXT_SMALL).grow()))
        .child(div().min_w_0().flex_1().child(kit::fit(event.commit.subject.clone()).size(TEXT_SMALL).grow()))
        .when(event.not_pulled, |row| row.child(div().flex_shrink_0().px_1().rounded(px(RADIUS)).bg(rgb(palette.raised))
            .text_color(rgb(palette.modified)).text_size(px(TEXT_TINY)).child("Not pulled")))
        .when(wide, |row| row.child(div().w(px(100.)).min_w_0().child(kit::fit(event.commit.author.clone()).size(TEXT_TINY).grow())))
        .child(div().w(px(81.)).min_w_0().child(kit::fit(when).size(TEXT_TINY).color(palette.text_3).grow()))
        .on_click(cx.listener(move |app, event: &gpui::ClickEvent, window, cx| {
            let next = if event.click_count() > 1 { Action::Open(key.clone()) } else { Action::Focus(key.clone()) };
            app.dispatch(action(next), window, cx);
        }))
}

fn inspector<T: Desk>(app: &T, cx: &mut Context<T>) -> Div {
    let palette = palette();
    let state = &app.ui().repos.activity;
    let shell = div().w(px(292.)).h_full().flex_shrink_0().bg(rgb(palette.panel)).border_l_1().border_color(rgb(palette.line));
    let body = div().id("activity-inspector").h_full().min_h_0().px_3().py_3().flex().flex_col().gap_2().overflow_y_scroll();
    let Some((key, lane, commit)) = state.focus.as_ref().and_then(|key| {
        let lane = state.slots.get(&key.path)?.lane.as_ref()?;
        let commit = lane.commits.iter().find(|commit| commit.oid == key.oid)?;
        Some((key, lane, commit))
    }) else {
        return shell.child(body.child(kit::muted("Select a commit to see its files.")));
    };
    let branch = lane.branch.as_ref().map(|branch| crate::guard::display(std::ffi::OsStr::new(&branch.reference))).unwrap_or_default();
    let name = repo_name(&key.path, cx);
    let files = match &state.detail {
        None => div().child(kit::muted("Reading changed files…")),
        Some(Err(error)) => div().child(kit::muted(error.clone())),
        Some(Ok(detail)) => {
            let mut shown = div().flex().flex_col().gap_1()
                .child(div().pb_1().child(kit::muted(format!("{} files changed", detail.files.len()))));
            if !detail.conflicted.is_empty() {
                shown = shown.child(div().pb_2().text_size(px(TEXT_SMALL)).text_color(rgb(palette.modified))
                    .child(format!("Also conflicted here: {}", detail.conflicted.join(", "))));
            }
            for file in &detail.files {
                let count = match (file.added, file.removed) {
                    (Some(added), Some(removed)) => format!("+{added} −{removed}"),
                    _ => "Binary".to_owned(),
                };
                shown = shown.child(div().flex().items_center().gap_2().min_w_0()
                    .child(kit::fit(file.path.clone()).size(TEXT_SMALL).cut(kit::Cut::Start).grow())
                    .child(kit::muted(count)));
            }
            shown
        }
    };
    shell.child(body
        .child(div().text_size(px(15.)).font_weight(FontWeight::SEMIBOLD).child(commit.subject.clone()))
        .child(kit::muted(format!("{} · {}", commit.author, crate::dates::short(commit.time))))
        .child(kit::muted(format!("{} on {branch} in {name}", commit.short)))
        .child(div().flex().items_center().gap_2()
            .child(kit::btn("activity-open", "Open in tab").small().on(action(Action::Open(key.clone())), cx))
            .child(kit::btn("activity-copy", "Copy SHA").small().ghost().on(action(Action::Copy), cx)))
        .child(files))
}

pub(crate) fn page<T: Desk>(app: &T, width: f32, cx: &mut Context<T>) -> Div {
    let state = &app.ui().repos.activity;
    let filter = app.ui().repos.filter.clone();
    let query = filter.read(cx).text().trim().to_lowercase();
    let palette = palette();
    let frame = div().flex_1().min_h_0().min_w_0().flex().bg(rgb(palette.canvas));
    if state.collection.is_none() {
        return frame.child(div().p_4().child(kit::muted("Choose a collection to see what landed.")));
    }
    let now = view::now();
    let cutoff = state.period.cutoff(now, state.previous);
    let mut recent = Vec::new();
    let mut not_pulled = 0;
    let mut shown_lanes = BTreeSet::new();
    let mut capped = false;
    let mut failed = Vec::new();
    let mut stale = Vec::new();
    let mut sign_in = None;
    let model = overview::shared(cx);
    for (index, path) in state.paths.iter().enumerate().filter(|(_, path)| state.only.as_ref().is_none_or(|only| only == *path)) {
        let Some(slot) = state.slots.get(path) else { continue };
        if slot.failed.is_some() {
            failed.push(repo_name(path, cx));
        }
        if let Some(lane) = &slot.lane {
            if lane.branch.as_ref().is_some_and(|branch| branch.reference.starts_with("refs/remotes/"))
                && let Some(fetched) = model.as_ref().and_then(|model| model.read(cx).cache().fetched(path)).filter(|fetched| fetched.stale(now))
            {
                stale.push(repo_name(path, cx));
                if sign_in.is_none() && fetched.needs_sign_in() {
                    sign_in = Some(path.clone());
                }
            }
            capped |= lane.capped;
            for commit in lane.commits.iter().filter(|commit| commit.time >= cutoff) {
                if !query.is_empty() && !commit.subject.to_lowercase().contains(&query) {
                    continue;
                }
                let needed = lane.not_pulled.contains(&commit.oid);
                not_pulled += usize::from(needed);
                shown_lanes.insert(index);
                recent.push((index, path, commit, needed));
            }
        }
    }
    recent.sort_unstable_by(|one, other| other.2.time.cmp(&one.2.time).then_with(|| one.0.cmp(&other.0)).then_with(|| one.2.oid.cmp(&other.2.oid)));
    let page = state.page.min(recent.len().saturating_sub(1) / PAGE);
    let offset = page * PAGE;
    let mut lines = Vec::new();
    let mut newer = false;
    for &(lane, path, commit, not_pulled) in recent.iter().skip(offset).take(PAGE) {
        if state.previous.is_some_and(|then| commit.time < then) && newer {
            lines.push(Line::LastLook);
            newer = false;
        } else if state.previous.is_some_and(|then| commit.time >= then) {
            newer = true;
        }
        lines.push(Line::Event(Event {
            key: Key { path: path.clone(), oid: commit.oid.clone() },
            service: repo_name(path, cx), commit: commit.clone(), color: COLORS[lane % COLORS.len()],
            lane, not_pulled,
        }));
    }
    let summary = format!("{} commits across {} repositories · {not_pulled} not pulled", recent.len(), shown_lanes.len());
    let centre = div().flex_1().min_h_0().min_w_0().flex().flex_col()
        .child(div().px_3().py_2().border_b_1().border_color(rgb(palette.line)).flex().flex_col()
            .child(div().text_size(px(16.)).font_weight(FontWeight::SEMIBOLD).child(state.period.title()))
            .child(kit::muted(summary))
            .child(div().pt_1().child(filter)))
        .when(!failed.is_empty(), |d| d.child(div().px_3().py_2().text_size(px(TEXT_SMALL)).text_color(rgb(palette.modified))
            .child(format!("Could not read activity in {}.", failed.join(", ")))))
        .when(!stale.is_empty(), |d| {
            let more = stale.len().saturating_sub(2);
            let names = stale.into_iter().take(2).collect::<Vec<_>>().join(", ");
            let names = if more == 0 { names } else { format!("{names} and {more} more") };
            d.child(div().px_3().py_2().flex().items_center().gap_2().bg(rgb(palette.raised))
                .child(div().flex_1().min_w_0().text_size(px(TEXT_SMALL)).text_color(rgb(palette.modified))
                    .child(format!("Remote commits may be missing in {names}.")))
                .children(sign_in.map(|path| kit::btn("activity-sign-in", "Sign in and fetch…").small()
                    .on(view::Action::Repos(super::Action::SignIn(path)), cx))))
        });
    let content = if lines.is_empty() {
        let text = if !query.is_empty() {
            "No commit subjects match this filter."
        } else if state.running.is_empty() {
            "Nothing landed on the default branches in this period."
        } else {
            "Reading default branches…"
        };
        centre.child(div().p_3().flex().flex_col().items_start().gap_2().child(kit::muted(text))
            .when(state.running.is_empty() && state.period != Period::Week, |d| {
                d.child(kit::btn("activity-week", "Show the last 7 days").small().ghost().on(action(Action::Period(Period::Week)), cx))
            }))
    } else {
        let mut spans: BTreeMap<usize, Span> = BTreeMap::new();
        for (at, line) in lines.iter().enumerate() {
            if let Line::Event(event) = line {
                spans.entry(event.lane).and_modify(|span| span.last = at)
                    .or_insert(Span { lane: event.lane, first: at, last: at, color: event.color });
            }
        }
        let spans: Vec<_> = spans.into_values().collect();
        let lines = Rc::new(lines);
        let previous = state.previous;
        let count = state.paths.len();
        let wide = width >= 1250.;
        centre.child(uniform_list("activity-timeline", lines.len(), cx.processor(move |app, range: Range<usize>, _, cx| {
            let focus = &app.ui().repos.activity.focus;
            range.filter_map(|at| lines.get(at).map(|item| (at, item))).map(|(at, item)| {
                match item {
                    Line::Event(event) => row(event, at, focus.as_ref() == Some(&event.key), count, &spans, wide, cx),
                    Line::LastLook => div().id(("activity-last-look", at)).h(px(29.)).px_3().flex().items_center()
                        .border_b_1().border_color(rgb(palette.accent)).text_color(rgb(palette.accent)).text_size(px(TEXT_SMALL))
                        .child(format!("Last looked {}", previous.map(crate::dates::short).unwrap_or_default())),
                }
            }).collect::<Vec<_>>()
        })).track_scroll(state.scroll.clone()).flex_1().min_h_0())
    };
    let footer = div().px_2().py_1().flex().items_center().gap_2().border_t_1().border_color(rgb(palette.line))
        .when(capped, |d| d.child(kit::muted(format!("Up to {PER_REPOSITORY} recent commits per repository"))))
        .child(kit::grow())
        .when(page > 0, |d| d.child(kit::btn("activity-newer", "Newer").small().on(action(Action::Page(page - 1)), cx)))
        .when(offset + PAGE < recent.len(), |d| d.child(kit::btn("activity-older", "Load earlier").small().on(action(Action::Page(page + 1)), cx)));
    frame.when(width >= 1020., |d| d.child(lanes(app, cx)))
        .child(if width < 1020. {
            let periods = [Period::Day, Period::Week, Period::Since].into_iter().enumerate().map(|(index, period)| {
                kit::btn(("activity-compact-period", index), period.title()).small().ghost().selected(state.period == period).on(action(Action::Period(period)), cx)
            }).collect::<Vec<_>>();
            div().flex_1().min_h_0().min_w_0().flex().flex_col().child(div().px_2().py_1().flex().gap_1().children(periods)).child(content.child(footer))
        } else { content.child(footer) })
        .when(width >= 810. || state.focus.is_some(), |d| d.child(inspector(app, cx)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::repository::tests::Fixture;

    fn head(repo: &Repository) -> String {
        repo.resolve(std::ffi::OsStr::new("HEAD")).unwrap()
    }

    #[test]
    fn the_default_timeline_chases_its_remote_tip_and_joins_the_local_default() {
        let f = Fixture::new();
        f.git(&["switch", "-c", "stable"]);
        f.git(&["commit", "--allow-empty", "-qm", "Initial release"]);
        let local = head(&f.repo);
        f.git(&["switch", "-c", "upstream-work"]);
        f.git(&["commit", "--allow-empty", "-qm", "Released remotely"]);
        let remote = head(&f.repo);
        f.git(&["update-ref", "refs/remotes/origin/stable", &remote]);
        f.git(&["symbolic-ref", "refs/remotes/origin/HEAD", "refs/remotes/origin/stable"]);
        f.git(&["switch", "--detach", &local]);
        let reaches = || Instant::now() + DEADLINE;
        let floor = view::now() - DAY;
        let fetched = read(&f.repo, None, "main", floor, reaches()).unwrap();
        assert_eq!(fetched.branch.as_ref().unwrap().reference, "refs/remotes/origin/stable");
        assert_eq!(fetched.commits.iter().map(|commit| commit.subject.as_str()).collect::<Vec<_>>(), ["Released remotely", "Initial release"]);
        assert!(fetched.not_pulled.contains(&remote));
        assert!(!fetched.not_pulled.contains(&local));
        let unchanged = read(&f.repo, Some(fetched.clone()), "main", floor, reaches()).unwrap();
        assert!(Arc::ptr_eq(&fetched, &unchanged));

        f.git(&["branch", "-f", "stable", &remote]);
        let local = read(&f.repo, Some(fetched), "main", floor, reaches()).unwrap();
        assert!(local.not_pulled.is_empty());
        f.git(&["switch", "upstream-work"]);
        f.git(&["commit", "--allow-empty", "-qm", "Another release"]);
        let tip = head(&f.repo);
        f.git(&["update-ref", "refs/remotes/origin/stable", &tip]);
        let latest = read(&f.repo, Some(local), "main", floor, reaches()).unwrap();
        assert_eq!(latest.commits.iter().map(|commit| commit.subject.as_str()).collect::<Vec<_>>(),
            ["Another release", "Released remotely", "Initial release"]);
        assert_eq!(latest.not_pulled, BTreeSet::from([tip]));
    }

    #[test]
    fn look_times_merge_per_collection_and_the_interval_keeps_its_previous_cutoff() {
        let now = 1_800_000_000;
        let writes = |ids: &[(u64, i64, Period)]| ids.iter().map(|&(collection, looked, period)| Saved { collection, looked, period }).collect::<Vec<_>>();
        let first = writes(&[(1, now, Period::Week), (2, now, Period::Day)]);
        let second = writes(&[(1, now - 1, Period::Since), (3, now + 1, Period::Since)]);
        let stored: Vec<Saved> = serde_json::from_value(merged(&serde_json::to_value(first).unwrap(), &serde_json::to_value(second).unwrap())).unwrap();
        assert_eq!(stored, writes(&[(3, now + 1, Period::Since), (1, now, Period::Week), (2, now, Period::Day)]));
        assert_eq!(Period::Since.cutoff(now, Some(now - 90)), now - 90);
        assert_eq!(Period::Since.cutoff(now, None), now - DAY);
        assert_eq!(Period::Week.cutoff(now, Some(now - 90)), now - 7 * DAY);
    }
}
