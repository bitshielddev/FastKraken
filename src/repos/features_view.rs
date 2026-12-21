use super::{Action as RepoAction, Kind, Listed, bulk, features};
use crate::{
    Tab, kit, overview,
    repository::Repository,
    tabs,
    theme::*,
    view::{self, CommitInput, Desk, Ui},
};
use gpui::{App, Context, Div, Entity, Focusable, FontWeight, Stateful, Task, UniformListScrollHandle, Window, div, prelude::*, rgb, uniform_list};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    hash::{DefaultHasher, Hash, Hasher},
    ops::Range,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

const SWEEP: Duration = Duration::from_secs(12);
const RETRY: Duration = Duration::from_secs(1);
const OLD: i64 = 30 * 24 * 60 * 60;
const ROW: f32 = 32.;

#[derive(Clone, Debug)]
pub(crate) enum Action {
    Choose(String),
    Focus(PathBuf),
    Tick(PathBuf, bool),
    TickFocused,
    TickAll,
    Clear,
    Open(PathBuf),
    Involved(bool),
    Older(bool),
    Name,
    CancelName,
    CommitName,
    Pin,
    Run(Command),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Command {
    Create,
    Switch,
    Push,
    PullRequests,
}

impl Command {
    fn title(self) -> &'static str {
        match self {
            Self::Create => "Create in selected",
            Self::Switch => "Switch selected",
            Self::Push => "Push all ahead",
            Self::PullRequests => "Open missing pull requests",
        }
    }

    fn hint(self) -> &'static str {
        match self {
            Self::Create => "Create the branch from each checked-out commit and switch to it.",
            Self::Switch => "Review switches to the local branch or create it from its remote-tracking branch.",
            Self::Push => "Publish local branches or push them when they are ahead and not behind.",
            Self::PullRequests => "Review and open the GitHub comparison for each branch without an open pull request.",
        }
    }

    fn request(self, name: &str) -> (Kind, bulk::Request) {
        let name = name.to_owned();
        match self {
            Self::Create => (Kind::CreateFeature, bulk::Request::Feature(features::Action::Create, name)),
            Self::Switch => (Kind::Switch, bulk::Request::Switch(name)),
            Self::Push => (Kind::Push, bulk::Request::Feature(features::Action::Push, name)),
            Self::PullRequests => (Kind::OpenPullRequests, bulk::Request::Feature(features::Action::PullRequest, name)),
        }
    }
}

#[derive(Clone, Default)]
struct Cached {
    mark: Option<u64>,
    refs: Option<Arc<features::Refs>>,
    checked: Option<Instant>,
    matrix: Option<(String, Result<features::Matrix, String>)>,
    error: Option<String>,
}

pub(crate) struct State {
    visible: bool,
    collection: Option<u64>,
    cache: BTreeMap<PathBuf, Cached>,
    running: BTreeSet<PathBuf>,
    wake: Option<(Instant, Task<()>)>,
    catalog: Vec<features::Feature>,
    selected: Option<String>,
    pins: BTreeMap<u64, BTreeSet<String>>,
    ticked: BTreeSet<PathBuf>,
    anchor: Option<PathBuf>,
    focused: Option<PathBuf>,
    involved: bool,
    older: bool,
    naming: bool,
    filter: Entity<CommitInput>,
    name: Entity<CommitInput>,
    scroll: UniformListScrollHandle,
}

impl State {
    pub(crate) fn new(cx: &mut Context<Tab>) -> Self {
        let filter = cx.new(|cx| CommitInput::with_placeholder(cx, "Filter features"));
        let name = cx.new(|cx| CommitInput::with_placeholder(cx, "Branch name"));
        cx.observe(&filter, |_, _, cx| cx.notify()).detach();
        cx.observe(&name, |_, _, cx| cx.notify()).detach();
        Self {
            visible: false,
            collection: None,
            cache: BTreeMap::new(),
            running: BTreeSet::new(),
            wake: None,
            catalog: Vec::new(),
            selected: None,
            pins: BTreeMap::new(),
            ticked: BTreeSet::new(),
            anchor: None,
            focused: None,
            involved: false,
            older: false,
            naming: false,
            filter,
            name,
            scroll: UniformListScrollHandle::default(),
        }
    }

    pub(crate) fn selected(&self) -> Option<&str> {
        self.selected.as_deref()
    }

    pub(crate) fn focused(&self) -> Option<&Path> {
        self.focused.as_deref()
    }

    fn change(&mut self, selected: String) {
        if self.selected.as_ref() != Some(&selected) {
            self.selected = Some(selected);
            self.ticked.clear();
            self.anchor = None;
            self.focused = None;
            self.scroll.scroll_to_item(0, gpui::ScrollStrategy::Top);
        }
    }

    fn pinned(&self) -> Option<&BTreeSet<String>> {
        self.collection.and_then(|id| self.pins.get(&id))
    }

    fn recatalog(&mut self) {
        let pins: Vec<String> = self.pinned().into_iter().flat_map(|pins| pins.iter().cloned()).collect();
        self.catalog = features::catalog(
            self.cache.iter().filter_map(|(root, cached)| Some((root.as_path(), cached.refs.as_deref()?))),
            &pins,
        );
        if self.selected.as_ref().is_none_or(|selected| !self.catalog.iter().any(|item| &item.name == selected))
            && let Some(feature) = self.catalog.first()
        {
            self.change(feature.name.clone());
        }
    }
}

pub(crate) fn show(tab: &mut Tab, cx: &mut Context<Tab>) {
    tab.ui.repos.features.visible = true;
    pump(tab, cx);
}

pub(crate) fn hide(tab: &mut Tab) {
    let state = &mut tab.ui.repos.features;
    state.visible = false;
    state.wake = None;
}

pub(crate) fn changed(tab: &mut Tab, path: &Path, cx: &mut Context<Tab>) {
    let root = overview::shared(cx).and_then(|model| {
        model.read(cx).cache().record(path)?.repository().map(|repo| repo.common_dir().to_owned())
    });
    let state = &mut tab.ui.repos.features;
    if let Some(cached) = root.as_ref().and_then(|root| state.cache.get_mut(root)) {
        cached.checked = None;
    }
    if state.visible {
        pump(tab, cx);
    }
}

fn stamp(common: &Path) -> u64 {
    let mut hash = DefaultHasher::new();
    for name in ["config", "packed-refs", "reftable/tables.list", "refs/heads", "refs/remotes"] {
        visit(&common.join(name), &mut hash);
    }
    hash.finish()
}

fn visit(path: &Path, hash: &mut DefaultHasher) {
    path.file_name().hash(hash);
    let Ok(meta) = fs::symlink_metadata(path) else { return };
    meta.is_dir().hash(hash);
    if meta.is_dir() {
        let mut children: Vec<_> = fs::read_dir(path).into_iter().flatten().flatten()
            .filter(|child| !child.file_name().as_encoded_bytes().ends_with(b".lock"))
            .map(|child| child.path())
            .collect();
        children.sort_unstable();
        for child in children {
            visit(&child, hash);
        }
    } else {
        (meta.dev(), meta.ino(), meta.len(), meta.mtime(), meta.mtime_nsec()).hash(hash);
    }
}

fn load(repo: &Repository, mut cached: Cached, branch: Option<String>, now: Instant) -> Cached {
    let mark = stamp(repo.common_dir());
    let deadline = now + overview::DEADLINE;
    cached.checked = Some(now);
    let mut read = false;
    if cached.mark != Some(mark) || cached.refs.is_none() || cached.error.is_some() {
        read = true;
        match features::read(repo, deadline) {
            Ok(refs) => {
                cached.mark = Some(mark);
                cached.refs = Some(Arc::new(refs));
                cached.matrix = None;
                cached.error = None;
            }
            Err(error) => {
                cached.error = Some(overview::fetch::first(&error));
                return cached;
            }
        }
    }
    if let (Some(refs), Some(branch)) = (&cached.refs, branch)
        && cached.matrix.as_ref().is_none_or(|(was, result)| was != &branch || result.is_err())
    {
        read = true;
        let result = features::matrix(repo, refs, &branch, deadline);
        cached.matrix = Some((branch, result));
    }
    if read && stamp(repo.common_dir()) != mark {
        cached.checked = None;
    }
    cached
}

fn pump(tab: &mut Tab, cx: &mut Context<Tab>) {
    if !tab.ui.repos.features.visible || !tab.front || !tab.ui.repos.open {
        return;
    }
    let super::Page::Collection(collection) = tab.ui.repos.page() else { return };
    let listed = super::rows(&tab.ui, cx);
    let pins: BTreeSet<_> = crate::settings::memory(cx).and_then(|memory| crate::collections::find(&memory.collections, collection))
        .into_iter().flat_map(|collection| collection.feature_pins.iter().cloned()).collect();
    let model = overview::shared(cx);
    let overview = model.as_ref().map(|model| model.read(cx).cache());
    let mut pending = false;
    let repositories: BTreeMap<_, _> = listed.iter().filter(|row| !row.missing).filter_map(|row| {
        let record = overview.and_then(|cache| cache.record(&row.path));
        let repo = record.and_then(overview::Record::repository);
        pending |= repo.is_none() && record.is_none_or(|record| record.state.is_none());
        let repo = repo?;
        Some((repo.common_dir().to_owned(), repo.clone()))
    }).collect();
    let slots = super::LIMIT.saturating_sub(overview.map_or(0, |cache| cache.limiter().running()));
    let state = &mut tab.ui.repos.features;
    if state.collection != Some(collection) {
        state.collection = Some(collection);
        state.cache.clear();
        state.catalog.clear();
        state.selected = None;
        state.ticked.clear();
        state.anchor = None;
        state.focused = None;
        state.involved = listed.len() >= 40;
        state.wake = None;
        state.recatalog();
    }
    if state.pinned() != Some(&pins) {
        state.pins.insert(collection, pins);
        state.recatalog();
    }
    let kept = state.cache.len();
    state.cache.retain(|path, _| repositories.contains_key(path));
    if state.cache.len() != kept {
        state.recatalog();
    }
    state.ticked.retain(|path| listed.iter().any(|row| &row.path == path && !row.missing));
    let hosting = state.selected.as_ref().filter(|name| state.catalog.iter().any(|feature| &feature.name == *name)).map(|name| {
        let targets = listed.iter().filter(|row| !row.missing).filter_map(|row| {
            let repo = overview?.record(&row.path)?.repository()?;
            let refs = state.cache.get(repo.common_dir())?.refs.as_ref()?;
            Some((row.path.clone(), refs.hosting_target(name)?))
        }).collect();
        (name.clone(), targets)
    });
    let now = Instant::now();
    let mut due = Vec::new();
    let mut wake = pending.then_some(now + RETRY);
    for (key, repo) in repositories {
        if state.running.contains(&key) {
            continue;
        }
        let cached = state.cache.entry(key.clone()).or_default();
        let missing_selection = state.selected.as_ref().is_some_and(|selected| {
            cached.refs.is_some() && cached.matrix.as_ref().is_none_or(|(name, _)| name != selected)
        });
        let check = cached.checked.map_or(now, |checked| checked + SWEEP);
        if missing_selection || check <= now {
            let priority = if cached.refs.is_none() { 0 } else if missing_selection { 1 } else { 2 };
            due.push((priority, key, repo));
        } else if wake.is_none_or(|at| at > check) {
            wake = Some(check);
        }
    }
    due.sort_by_key(|(priority, key, _)| (*priority, key.clone()));
    let spare = slots.saturating_sub(state.running.len());
    for (_, key, repo) in due.into_iter().take(spare) {
        state.running.insert(key.clone());
        let cached = state.cache.entry(key.clone()).or_default();
        let before = cached.clone();
        let requested = Instant::now();
        cached.checked = Some(requested);
        let branch = state.selected.clone();
        Tab::work(cx, move || load(&repo, before, branch, requested), move |tab, cached, cx| {
            let state = &mut tab.ui.repos.features;
            state.running.remove(&key);
            if state.collection == Some(collection)
                && let Some(previous) = state.cache.get(&key).filter(|previous| previous.checked == Some(requested))
            {
                let changed = match (previous.refs.as_ref(), cached.refs.as_ref()) {
                    (Some(was), Some(now)) => !Arc::ptr_eq(was, now),
                    (None, None) => false,
                    _ => true,
                };
                state.cache.insert(key, cached);
                if changed {
                    state.recatalog();
                }
            }
            pump(tab, cx);
            cx.notify();
        });
    }
    if state.running.is_empty() && (pending || !state.cache.is_empty()) && spare == 0 {
        wake = Some(now + RETRY);
    }
    arm(tab, wake, cx);
    let (name, targets) = hosting.map_or_else(|| (None, BTreeMap::new()), |(name, targets)| (Some(name), targets));
    overview::watch_feature(name.as_deref(), targets, cx);
}

fn arm(tab: &mut Tab, wake: Option<Instant>, cx: &mut Context<Tab>) {
    let state = &mut tab.ui.repos.features;
    if state.wake.as_ref().map(|(at, _)| *at) == wake {
        return;
    }
    state.wake = wake.map(|at| {
        let task = cx.spawn(async move |tab, cx| {
            cx.background_executor().timer(at.saturating_duration_since(Instant::now())).await;
            let _ = tab.update(cx, |tab, cx| {
                tab.ui.repos.features.wake = None;
                pump(tab, cx);
            });
        });
        (at, task)
    });
}

fn action(what: Action) -> view::Action {
    view::Action::Repos(RepoAction::Features(what))
}

#[derive(Clone)]
struct Row {
    repo: Listed,
    local: bool,
    remote: bool,
    has_remote: bool,
    remote_stale: bool,
    here: bool,
    where_: String,
    changes: String,
    upstream: Option<(usize, usize)>,
    default: Option<(usize, usize)>,
    base: Option<String>,
    ready: bool,
    recent: bool,
    lock: Option<String>,
    error: Option<String>,
    request: Option<String>,
    open_request: bool,
    checks: Option<String>,
}

impl Row {
    fn present(&self) -> bool {
        self.local || self.remote
    }

    fn eligible(&self, command: Command, name: &str) -> bool {
        if self.lock.is_some() || !self.ready || self.error.is_some() {
            return false;
        }
        match command {
            Command::Create => !self.present() && self.base.as_deref() != Some(name),
            Command::Switch => self.present() && !self.here,
            Command::Push => self.local && self.has_remote && match self.upstream {
                Some((ahead, behind)) => ahead > 0 && behind == 0,
                None => !self.remote || !self.recent,
            },
            Command::PullRequests => self.present() && self.has_remote && !self.open_request,
        }
    }
}

fn rows(ui: &Ui, name: &str, cx: &App) -> Vec<Row> {
    let model = overview::shared(cx);
    let cache = model.as_ref().map(|model| model.read(cx).cache());
    super::rows(ui, cx).into_iter().map(|repo| {
        let record = cache.and_then(|cache| cache.record(&repo.path));
        let common = record.and_then(overview::Record::repository).map(Repository::common_dir);
        let cached = common.and_then(|key| ui.repos.features.cache.get(key));
        let refs = cached.and_then(|cached| cached.refs.as_deref());
        let branch = refs.and_then(|refs| refs.branch(name));
        let matrix = cached.and_then(|cached| cached.matrix.as_ref()).filter(|(branch, _)| branch == name);
        let counts = matrix.and_then(|(_, matrix)| matrix.as_ref().ok());
        let summary = record.and_then(overview::Record::summary);
        let here = summary.is_some_and(|summary| matches!(&summary.place, overview::Place::Branch(current) if current == name));
        let operation = summary.and_then(|summary| summary.operation.as_ref());
        let conflict = summary.is_some_and(|summary| summary.changes.conflicted > 0);
        let busy = tabs::repository_held(&repo.path, common, cx);
        let lock = if repo.missing {
            Some(super::GONE.to_owned())
        } else if busy {
            Some("Busy in its repository tab.".to_owned())
        } else if let Some(operation) = operation {
            Some(operation.sentence())
        } else if conflict {
            Some("Resolve its conflicts before using feature actions.".to_owned())
        } else if summary.is_some_and(|summary| summary.head.is_none()) {
            Some("Make the first commit in this repository.".to_owned())
        } else {
            None
        };
        let where_ = if here {
            "Here".to_owned()
        } else if let Some(operation) = operation {
            operation.title()
        } else {
            summary.map_or_else(|| "—".to_owned(), overview::Summary::branch)
        };
        let hosted = cache.and_then(|cache| cache.feature_hosting(&repo.path, name)).or_else(|| {
            record.and_then(overview::Record::hosted).filter(|found| found.branch.as_deref() == Some(name))
        });
        let remote_stale = record.and_then(|record| record.fetch.as_deref()).is_some_and(|entry| entry.trouble.is_some());
        let error = cached.and_then(|cached| cached.error.clone());
        let matrix_error = matrix.and_then(|(_, result)| result.as_ref().err()).map(|error| overview::fetch::first(error));
        Row {
            repo,
            local: branch.is_some_and(|branch| branch.local.is_some()),
            remote: branch.is_some_and(|branch| !branch.remote.is_empty()),
            has_remote: refs.and_then(features::Refs::primary).is_some(),
            remote_stale,
            here,
            where_,
            changes: summary.map_or_else(|| "—".to_owned(), overview::Summary::changed),
            upstream: counts.and_then(|matrix| matrix.upstream),
            default: counts.and_then(|matrix| matrix.default),
            base: refs.and_then(|refs| refs.default_branch(None)).map(str::to_owned),
            ready: refs.is_some() && summary.is_some(),
            recent: counts.is_some(),
            lock,
            error: error.or(matrix_error),
            request: hosted.and_then(overview::hosted::Observation::request_text),
            open_request: hosted.and_then(|found| found.result.pull.as_ref()).is_some_and(|pull| {
                matches!(pull.state, crate::github::PullState::Open | crate::github::PullState::Draft)
            }),
            checks: hosted.and_then(overview::hosted::Observation::checks_text),
        }
    }).collect()
}

pub(crate) fn presence(ui: &Ui, path: &Path, cx: &App) -> Option<(bool, bool)> {
    let name = ui.repos.features.selected()?;
    let row = rows(ui, name, cx).into_iter().find(|row| row.repo.path == path && row.ready)?;
    Some((row.local, row.remote))
}

fn ranked_rows(ui: &Ui, name: &str, cx: &App) -> Vec<Row> {
    let mut rows = rows(ui, name, cx);
    rows.sort_by_key(|row| !row.present());
    if ui.repos.features.involved {
        rows.retain(Row::present);
    }
    rows
}

fn pin(tab: &mut Tab, name: &str, keep: bool, cx: &mut Context<Tab>) {
    let Some(id) = tab.ui.repos.features.collection else { return };
    crate::settings::Memory::update(cx, |memory| {
        let Some(collection) = crate::collections::find_mut(&mut memory.collections, id) else { return };
        let pins = &mut collection.feature_pins;
        if keep {
            if pins.len() < crate::collections::MEMBERS && !pins.iter().any(|pin| pin == name) {
                pins.push(name.to_owned());
            }
        } else {
            pins.retain(|pin| pin != name);
        }
    });
    pump(tab, cx);
}

fn toggle(tab: &mut Tab, path: PathBuf, range: bool, cx: &App) {
    let Some(name) = tab.ui.repos.features.selected.as_deref() else { return };
    let rows = ranked_rows(&tab.ui, name, cx);
    let Some(index) = rows.iter().position(|row| row.repo.path == path && row.lock.is_none() && row.ready) else { return };
    let state = &mut tab.ui.repos.features;
    if let Some(anchor) = state.anchor.as_ref().filter(|_| range).and_then(|anchor| rows.iter().position(|row| row.repo.path == *anchor)) {
        state.ticked.extend(rows[index.min(anchor)..=index.max(anchor)].iter()
            .filter(|row| row.lock.is_none() && row.ready)
            .map(|row| row.repo.path.clone()));
    } else {
        if !state.ticked.remove(&path) {
            state.ticked.insert(path.clone());
        }
        state.anchor = Some(path);
    }
}

pub(crate) fn dispatch(tab: &mut Tab, what: Action, window: &mut Window, cx: &mut Context<Tab>) {
    match what {
        Action::Choose(name) => {
            tab.ui.repos.features.change(name);
            pump(tab, cx);
        }
        Action::Focus(path) => tab.ui.repos.features.focused = Some(path),
        Action::Tick(path, range) => toggle(tab, path, range, cx),
        Action::TickFocused => {
            if let Some(path) = tab.ui.repos.features.focused.clone() {
                toggle(tab, path, false, cx);
            }
        }
        Action::TickAll => {
            if let Some(name) = tab.ui.repos.features.selected.as_deref() {
                let paths: Vec<_> = ranked_rows(&tab.ui, name, cx).into_iter()
                    .filter(|row| row.lock.is_none() && row.ready)
                    .map(|row| row.repo.path).collect();
                let state = &mut tab.ui.repos.features;
                if paths.iter().all(|path| state.ticked.contains(path)) {
                    state.ticked.retain(|path| !paths.contains(path));
                } else {
                    state.ticked.extend(paths);
                }
            }
        }
        Action::Clear => tab.ui.repos.features.ticked.clear(),
        Action::Open(path) => {
            if !tabs::open_elsewhere(path, |_, _| {}, cx) {
                tab.refuse("Open this repository from the FastKraken window.".to_owned(), cx);
            }
        }
        Action::Involved(on) => tab.ui.repos.features.involved = on,
        Action::Older(on) => tab.ui.repos.features.older = on,
        Action::Name => {
            let state = &mut tab.ui.repos.features;
            state.naming = true;
            state.name.update(cx, |name, cx| name.clear(cx));
            window.focus(&state.name.focus_handle(cx), cx);
        }
        Action::CancelName => tab.ui.repos.features.naming = false,
        Action::CommitName => {
            let state = &mut tab.ui.repos.features;
            let name = state.name.read(cx).text().trim().to_owned();
            if crate::refs::name_problem(crate::refs::Kind::Branch, &name, []).is_none() {
                state.naming = false;
                state.involved = false;
                pin(tab, &name, true, cx);
                tab.ui.repos.features.change(name);
                pump(tab, cx);
            }
        }
        Action::Pin => {
            let state = &tab.ui.repos.features;
            if let Some(name) = state.selected.clone() {
                let keep = state.pinned().is_none_or(|pins| !pins.contains(&name));
                pin(tab, &name, keep, cx);
            }
        }
        Action::Run(command) => {
            let Some(name) = tab.ui.repos.features.selected.as_deref() else { return };
            let (kind, request) = command.request(name);
            let paths: Vec<_> = rows(&tab.ui, name, cx).into_iter()
                .filter(|row| tab.ui.repos.features.ticked.contains(&row.repo.path) && row.eligible(command, name))
                .map(|row| (row.repo.path, request.clone()))
                .collect();
            super::bulk_view::check(tab, kind, paths, cx);
        }
    }
    cx.notify();
}

pub(crate) fn focus_filter(tab: &Tab, window: &mut Window, cx: &mut App) {
    window.focus(&tab.ui.repos.features.filter.focus_handle(cx), cx);
}

pub(crate) fn key(tab: &mut Tab, what: crate::navigate::Action, window: &mut Window, cx: &mut Context<Tab>) {
    use crate::navigate::{self, Action as Nav, Move};
    let state = &tab.ui.repos.features;
    let Some(name) = state.selected.as_deref() else { return };
    if what == Nav::Choose {
        if let Some(path) = state.focused.clone() {
            dispatch(tab, Action::Open(path), window, cx);
        }
        return;
    }
    if matches!(what, Nav::First | Nav::Last) {
        let filter = state.filter.read(cx).text().trim().to_lowercase();
        let names: Vec<_> = state.catalog.iter().filter(|feature| feature.name.to_lowercase().contains(&filter)).collect();
        let current = names.iter().position(|feature| feature.name == name);
        let delta = if what == Nav::First { -1 } else { 1 };
        if let Some(name) = navigate::moved(current, names.len(), Move::By(delta)).and_then(|index| names.get(index)).map(|feature| feature.name.clone()) {
            dispatch(tab, Action::Choose(name), window, cx);
        }
        return;
    }
    let rows = ranked_rows(&tab.ui, name, cx);
    let current = state.focused.as_ref().and_then(|path| rows.iter().position(|row| &row.repo.path == path));
    let extend = matches!(what, Nav::Parent | Nav::Child);
    let movement = match what {
        Nav::Parent => Some(Move::By(1)),
        Nav::Child => Some(Move::By(-1)),
        _ => navigate::how(what, 10),
    };
    if let Some(path) = movement.and_then(|movement| navigate::moved(current, rows.len(), movement))
        .and_then(|index| rows.get(index)).map(|row| row.repo.path.clone())
    {
        if let Some(index) = matrix_lines(name, rows).iter().position(|line| matches!(line, Line::Repo(row) if row.repo.path == path)) {
            state.scroll.scroll_to_item(index, gpui::ScrollStrategy::Center);
        }
        if extend {
            let state = &mut tab.ui.repos.features;
            if state.anchor.is_none() {
                state.anchor = state.focused.clone();
            }
            toggle(tab, path.clone(), true, cx);
        }
        dispatch(tab, Action::Focus(path), window, cx);
    }
}

fn library<T: Desk>(state: &State, cx: &Context<T>) -> Div {
    let query = state.filter.read(cx).text().trim().to_lowercase();
    let pins = state.pinned();
    let mut pinned = Vec::new();
    let mut recent = Vec::new();
    let mut old = Vec::new();
    let now = view::now();
    for feature in state.catalog.iter().filter(|feature| feature.name.to_lowercase().contains(&query)) {
        if pins.is_some_and(|pins| pins.contains(&feature.name)) {
            pinned.push(feature);
        } else if now.saturating_sub(feature.activity) >= OLD {
            old.push(feature);
        } else {
            recent.push(feature);
        }
    }
    let mut header = div().flex_shrink_0().p_2().child(state.filter.clone());
    if state.naming {
        let name = state.name.read(cx).text();
        let valid = crate::refs::name_problem(crate::refs::Kind::Branch, name.trim(), []).is_none();
        header = header.child(
            div().pt_2().flex().flex_col().gap_2()
                .child(state.name.clone())
                .child(div().flex().gap_1()
                    .child(kit::btn("feature-name-cancel", "Cancel").small().ghost().on(action(Action::CancelName), cx))
                    .child(kit::btn("feature-name-continue", "Choose repositories").small().primary().enabled(valid).on(action(Action::CommitName), cx))),
        );
    }
    let mut list = div().id("feature-sidebar-list").flex_1().min_h_0().overflow_y_scroll().flex().flex_col();
    for (title, entries) in [("Features", recent), ("Pinned", pinned)] {
        if !entries.is_empty() {
            list = list.child(kit::label(title).pt_2().px_3())
                .children(entries.into_iter().map(|feature| feature_row(state, feature, now, cx)));
        }
    }
    if !old.is_empty() {
        list = list.child(kit::btn("feature-older", format!("Older than 30 days ({})", old.len()))
            .small().ghost().on(action(Action::Older(!state.older)), cx));
        if state.older {
            list = list.children(old.into_iter().map(|feature| feature_row(state, feature, now, cx)));
        }
    }
    div().w(px(205.)).flex_shrink_0().h_full().flex().flex_col().border_r_1().border_color(rgb(palette().line))
        .bg(rgb(palette().panel))
        .child(header)
        .child(list)
        .child(div().p_2().border_t_1().border_color(rgb(palette().line))
            .child(kit::btn("feature-new", "New feature…").icon("plus").small().on(action(Action::Name), cx)))
}

fn feature_row<T: Desk>(state: &State, feature: &features::Feature, now: i64, cx: &Context<T>) -> Stateful<Div> {
    let name = feature.name.clone();
    let age = (feature.activity > 0).then(|| super::table::fetched_age(now - feature.activity));
    let subtitle = match age {
        Some(age) => format!("{} · {age}", super::repositories(feature.repositories)),
        None => super::repositories(feature.repositories),
    };
    kit::pressable(
        kit::row(gpui::SharedString::from(format!("feature-select-{name}")), state.selected.as_ref() == Some(&name))
            .min_h(px(42.)).px_2().py_1().flex_col().items_start().justify_center()
            .child(kit::fit(name.clone()).size(TEXT_SMALL).grow())
            .child(kit::muted(subtitle)),
        action(Action::Choose(name)),
        cx,
    )
}

const COLUMNS: [(&str, f32); 8] = [
    ("Repository", 124.),
    ("Local", 45.),
    ("Remote", 51.),
    ("Checked out", 110.),
    ("Upstream", 78.),
    ("vs default", 74.),
    ("Changes", 80.),
    ("Pull request", 84.),
];

fn cell(text: impl Into<gpui::SharedString>, width: f32, color: u32) -> Div {
    div().flex().min_w_0().w(px(width)).flex_shrink_0().items_center()
        .child(kit::fit(text).size(TEXT_SMALL).color(color).grow())
}

fn sync(counts: Option<(usize, usize)>) -> String {
    match counts {
        Some((0, 0)) => "Up to date".to_owned(),
        Some((ahead, 0)) => format!("↑{ahead}"),
        Some((0, behind)) => format!("↓{behind}"),
        Some((ahead, behind)) => format!("↑{ahead} ↓{behind}"),
        None => "—".to_owned(),
    }
}

#[derive(Clone)]
enum Line {
    Section(String),
    Repo(Row),
}

fn matrix_lines(name: &str, rows: Vec<Row>) -> Vec<Line> {
    let yes = rows.iter().filter(|row| row.present()).count();
    let no = rows.len() - yes;
    let mut lines = Vec::new();
    for (count, involved) in [(yes, true), (no, false)] {
        if count > 0 {
            let verb = if involved { "Has" } else { "Missing" };
            lines.push(Line::Section(format!("{verb} {name} · {count}")));
            lines.extend(rows.iter().filter(|row| row.present() == involved).cloned().map(Line::Repo));
        }
    }
    lines
}

fn matrix_row<T: Desk>(app: &T, index: usize, row: &Row, hosting: bool, cx: &Context<T>) -> Stateful<Div> {
    let state = &app.ui().repos.features;
    let path = row.repo.path.clone();
    let picked = state.ticked.contains(&path);
    let focused = state.focused.as_ref() == Some(&path);
    let can_tick = row.ready && row.lock.is_none();
    let tick_path = path.clone();
    let absent = if row.ready { "—" } else { "…" };
    let local = if row.local { "Yes" } else { absent };
    let remote = if row.remote_stale { "?" } else if row.remote { "Yes" } else { absent };
    let mark = row.lock.clone().or_else(|| row.error.clone()).unwrap_or_else(|| {
        row.base.as_ref().map_or_else(|| row.repo.parent.clone(), |base| format!("Comparisons use {base} as the default branch."))
    });
    let theme = palette();
    kit::row(("feature-matrix-row", index), focused).h(px(ROW)).px_2()
        .tooltip(kit::tip(mark))
        .child(div().id(("feature-matrix-tick", index)).w(px(26.)).flex_shrink_0()
            .when(!can_tick, |d| d.opacity(0.3))
            .child(kit::checkbox(picked && can_tick))
            .when(can_tick, |d| d.on_click(cx.listener(move |app, event: &gpui::ClickEvent, window, cx| {
                cx.stop_propagation();
                app.dispatch(action(Action::Tick(tick_path.clone(), event.modifiers().shift)), window, cx);
            }))))
        .child(cell(row.repo.name.clone(), COLUMNS[0].1, theme.text))
        .child(cell(local, COLUMNS[1].1, theme.text_3))
        .child(cell(remote, COLUMNS[2].1, if row.remote_stale { theme.modified } else { theme.text_3 }))
        .child(cell(row.where_.clone(), COLUMNS[3].1, if row.here { theme.accent } else { theme.text_2 }))
        .child(cell(sync(row.upstream), COLUMNS[4].1, theme.text_2))
        .child(cell(sync(row.default), COLUMNS[5].1, theme.text_2))
        .child(cell(row.changes.clone(), COLUMNS[6].1, if row.changes == "Clean" { theme.text_3 } else { theme.modified }))
        .when(hosting, |d| d
            .child(cell(row.request.clone().unwrap_or_else(|| "—".to_owned()), COLUMNS[7].1, theme.text_2))
            .child(div().flex_1().min_w_0().flex().child(kit::fit(row.checks.clone().unwrap_or_else(|| "—".to_owned())).size(TEXT_SMALL).color(theme.text_3).grow())))
        .on_click(cx.listener(move |app, event: &gpui::ClickEvent, window, cx| {
            let modifiers = event.modifiers();
            let picked = if event.click_count() > 1 {
                Action::Open(path.clone())
            } else if can_tick && (modifiers.shift || modifiers.platform) {
                Action::Tick(path.clone(), modifiers.shift)
            } else {
                Action::Focus(path.clone())
            };
            app.dispatch(action(picked), window, cx);
        }))
}

fn body<T: Desk>(app: &T, name: &str, every: &[Row], hosting: bool, cx: &Context<T>) -> Div {
    let state = &app.ui().repos.features;
    let chosen = state.ticked.len();
    let busy = app.ui().repos.running() || app.ui().repos.preview.is_some();
    let mut commands = div().flex().flex_wrap().flex_shrink_0().items_center().p_2().gap_1()
        .border_b_1().border_color(rgb(palette().line))
        .child(kit::muted(format!("{chosen} selected")));
    for (at, command) in [Command::Create, Command::Switch, Command::Push, Command::PullRequests].into_iter().enumerate() {
        let n = every.iter().filter(|row| state.ticked.contains(&row.repo.path) && row.eligible(command, name)).count();
        let tip = if n == 0 { "Tick eligible repositories to use this action." } else { command.hint() };
        commands = commands.child(kit::btn(("feature-action", at), format!("{} {n}", command.title())).small()
            .enabled(n > 0 && !busy).tip(tip).on(action(Action::Run(command)), cx));
    }
    commands = commands.child(kit::grow())
        .child(kit::btn("feature-involvement", if state.involved { "Show all" } else { "Show involved" })
            .small().ghost().on(action(Action::Involved(!state.involved)), cx))
        .when(chosen > 0, |d| d.child(kit::btn("feature-clear-ticks", "Clear").small().ghost().on(action(Action::Clear), cx)));
    let visible: Vec<Row> = every.iter().filter(|row| !state.involved || row.present()).cloned().collect();
    let checked = visible.iter().any(|row| row.ready && row.lock.is_none())
        && visible.iter().filter(|row| row.ready && row.lock.is_none()).all(|row| state.ticked.contains(&row.repo.path));
    let mut head = div().h(px(ROW)).px_2().flex().items_center().border_b_1().border_color(rgb(palette().line))
        .child(kit::pressable(
            div().id("feature-tick-all").w(px(26.)).flex_shrink_0().cursor_pointer().child(kit::checkbox(checked)),
            action(Action::TickAll),
            cx,
        ));
    for (label, width) in COLUMNS.into_iter().take(if hosting { COLUMNS.len() } else { COLUMNS.len() - 1 }) {
        head = head.child(cell(label, width, palette().text_3));
    }
    if hosting {
        head = head.child(kit::muted("Checks"));
    }
    let lines = matrix_lines(name, visible);
    let count = lines.len();
    div().flex_1().min_w_0().min_h_0().flex().flex_col().overflow_hidden().child(commands).child(head)
        .child(uniform_list("feature-matrix", count, cx.processor(move |app, range: Range<usize>, _, cx| {
            range.filter_map(|index| {
                match lines.get(index)? {
                    Line::Section(title) => Some(div().id(("feature-group", index)).h(px(ROW)).px_2().flex().items_center()
                        .border_b_1().border_color(rgb(palette().line)).bg(rgb(palette().well)).child(kit::label(title.clone()))),
                    Line::Repo(row) => Some(matrix_row(app, index, row, hosting, cx)),
                }
            }).collect::<Vec<_>>()
        }))
            .flex_1().min_h_0().track_scroll(&state.scroll))
}

fn detail<T: Desk>(app: &T, name: &str, rows: &[Row], width: f32, cx: &Context<T>) -> Stateful<Div> {
    let ui = app.ui();
    let frame = div().id("feature-detail").w(px(width)).flex_shrink_0().h_full().flex().flex_col()
        .border_l_1().border_color(rgb(palette().line)).bg(rgb(palette().panel));
    if ui.repos.report
        && let Some(batch) = ui.repos.batch()
    {
        return super::bulk_view::panel(frame, ui, batch, cx);
    }
    let frame = frame.children(super::bulk_view::bar::<T>(ui, cx));
    let panel = div().id("feature-detail-body").p_3().flex_1().min_h_0().overflow_y_scroll().flex().flex_col().gap_2();
    let Some(row) = ui.repos.features.focused.as_ref().and_then(|path| rows.iter().find(|row| &row.repo.path == path)) else {
        return frame.child(panel.child(kit::muted("Select a repository to see its branch and changes.")));
    };
    frame.child(panel
        .child(div().text_size(px(15.)).font_weight(FontWeight::SEMIBOLD).child(row.repo.name.clone()))
        .child(kit::muted(row.repo.parent.clone()))
        .child(kit::label(name.to_owned()))
        .child(kit::muted(format!("Checked out: {}", row.where_)))
        .child(kit::muted(format!("Working changes: {}", row.changes)))
        .when(row.present(), |d| d
            .child(kit::muted(format!("Against upstream: {}", sync(row.upstream))))
            .child(kit::muted(format!("Against {}: {}", row.base.as_deref().unwrap_or("the default branch"), sync(row.default)))))
        .children(row.request.as_ref().map(|request| kit::muted(format!("Pull request {request}"))))
        .children(row.checks.as_ref().map(|checks| kit::muted(checks.clone())))
        .children(row.lock.as_ref().or(row.error.as_ref()).cloned().map(kit::muted))
        .child(div().flex().child(kit::btn("feature-open-repository", "Open in tab").small().icon("external").enabled(!row.repo.missing)
            .on(action(Action::Open(row.repo.path.clone())), cx))))
}

pub(crate) fn page<T: Desk>(app: &T, width: f32, cx: &mut Context<T>) -> Div {
    let ui = app.ui();
    let state = &ui.repos.features;
    let side = library::<T>(state, cx);
    let shown = state.selected.as_deref().filter(|name| state.catalog.iter().any(|feature| feature.name == *name));
    let Some(name) = shown else {
        let reading = !state.running.is_empty() || state.cache.values().any(|cached| cached.checked.is_none());
        let title = if reading { "Looking for shared branches…" } else { "No branch is shared by two or more repositories yet." };
        return div().flex_1().min_h_0().flex().child(side).child(
            div().flex_1().min_w_0().p_6().flex().flex_col().items_start().gap_3()
                .child(div().text_size(px(17.)).font_weight(FontWeight::SEMIBOLD).child(title))
                .when(!reading, |d| d.child(kit::btn("feature-empty-new", "New feature…").primary().small().on(action(Action::Name), cx))),
        );
    };
    let all = rows(ui, name, cx);
    let (n, total) = (all.iter().filter(|row| row.present()).count(), all.len());
    let pinned = state.pinned().is_some_and(|pins| pins.contains(name));
    let report = ui.repos.report && ui.repos.batch().is_some();
    let detail_width = if report || width >= 1130. { 270. } else { 0. };
    let hosting = width - 205. - detail_width >= 700.;
    let centre = div().flex_1().min_w_0().min_h_0().flex().flex_col()
        .child(div().px_3().py_3().flex().flex_shrink_0().items_center().gap_2().border_b_1().border_color(rgb(palette().line))
            .child(kit::icon("branch").text_color(rgb(palette().accent)))
            .child(div().flex_1().min_w_0().flex().flex_col().gap_1()
                .child(div().flex().child(kit::fit(name.to_owned()).size(17.).weight(FontWeight::SEMIBOLD).grow()))
                .child(kit::muted(format!("In {n} of {total} repositories"))))
            .child(kit::btn("feature-pin", if pinned { "Unpin" } else { "Pin" }).small().ghost().icon("pin").on(action(Action::Pin), cx)))
        .child(body(app, name, &all, hosting, cx));
    let panel = (detail_width > 0.).then(|| detail(app, name, &all, detail_width, cx));
    div().flex_1().min_h_0().flex().child(side).child(centre).children(panel)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::repository::tests::Fixture;

    #[test]
    fn nested_ref_changes_invalidate_but_lock_files_do_not() {
        let fixture = Fixture::new();
        let common = fixture.repo.common_dir();
        let directory = common.join("refs/heads/feature");
        fs::create_dir_all(&directory).unwrap();
        let initial = stamp(common);
        fs::write(directory.join("trail.lock"), "pending").unwrap();
        assert_eq!(stamp(common), initial);
        fs::write(directory.join("trail"), "a").unwrap();
        let created = stamp(common);
        assert_ne!(created, initial);
        fs::write(directory.join("trail"), "next").unwrap();
        assert_ne!(stamp(common), created);
    }

    #[test]
    fn branch_actions_follow_matrix_and_exclude_work_in_progress() {
        let mut row = Row {
            repo: Listed {
                path: PathBuf::from("/trail"), name: "Trail".into(), parent: "/".into(),
                section: super::super::Section::Collection("Trails".into()), favourite: false, missing: false, open: false,
            },
            local: false, remote: false, has_remote: true, remote_stale: false, here: false, where_: "main".into(),
            changes: "Clean".into(), upstream: None, default: None, base: Some("main".into()), ready: true, recent: true,
            lock: None, error: None, request: None, open_request: false, checks: None,
        };
        assert!(row.eligible(Command::Create, "feature/trail"));
        assert!(!row.eligible(Command::Create, "main"));
        row.remote = true;
        assert!(row.eligible(Command::Switch, "feature/trail"));
        assert!(row.eligible(Command::PullRequests, "feature/trail"));
        row.open_request = true;
        assert!(!row.eligible(Command::PullRequests, "feature/trail"));
        row.local = true;
        row.upstream = Some((2, 1));
        assert!(!row.eligible(Command::Push, "feature/trail"));
        row.upstream = Some((2, 0));
        assert!(row.eligible(Command::Push, "feature/trail"));
        row.lock = Some("Rebasing".into());
        assert!(!row.eligible(Command::Push, "feature/trail"));
    }
}
