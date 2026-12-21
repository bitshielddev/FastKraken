use crate::{
    Tab,
    collections::{self, COLLECTIONS, Collection, Stamp},
    commands::{Availability, Bar, Command, Group, Target, on_repo},
    kit,
    notice::Notice,
    overview,
    prompt::{self, Answer, Field, Spec},
    repository::{Repository, checked},
    settings::{self, Memory},
    tabs,
    theme::*,
    view::{self, Desk, Tone, Ui},
};
use crate::theme::px;
use crate::view::CommitInput;
use gpui::{
    App, Context, Div, Entity, EntityId, FocusHandle, Focusable, FontWeight, PathPromptOptions, ScrollStrategy, Subscription,
    UniformListScrollHandle, Window, div, prelude::*, rgb,
};
use std::{
    cell::Cell,
    collections::{BTreeMap, BTreeSet, HashMap},
    fs,
    path::{Path, PathBuf},
    sync::{Arc, atomic::AtomicU64},
    time::Instant,
};

pub(crate) mod bulk;
mod bulk_view;
pub(crate) mod activity;
pub(crate) mod features;
pub(crate) mod features_view;
pub(crate) mod panel;
pub(crate) mod peek;
pub(crate) mod table;

pub(crate) use table::Show;

pub(crate) const LIMIT: usize = 3;
pub(crate) const DEPTH: usize = 3;
const FOUND_LIMIT: usize = 400;
const VISITED_LIMIT: usize = 20_000;
const ROW: f32 = 34.;
const SUGGESTED: usize = 8;
pub(crate) const HEADING: &str = "Overview";
pub(crate) const LIBRARY: &str = "Library";
pub(crate) const BUSY: &str = "Wait for the repository operations to finish, or stop them";
pub(crate) const KEYED: &str = "Overview && !CommitField";
const PICKER: usize = 16;

pub(crate) const COMMANDS: &[Command] = &[
    Command::new(
        "overview.show",
        Group::Repository,
        |_, _| "Overview".into(),
        |_, target, _| {
            if *target == Target::Repo { Availability::Enabled } else { Availability::Hidden }
        },
        |_, _| Some(view::Action::Repos(Action::Toggle)),
    )
    .words(&["collections", "many repositories", "watch repositories", "status of every repository", "back from the overview"])
    .icon("grid")
    .keys("ctrl-cmd-o")
    .bar(Bar::View),
    Command::new(
        "overview.close",
        Group::Tabs,
        |_, _| "Close Overview".into(),
        |ui, target, cx| match target {
            Target::Tab(index) if tabs::pinned_at(*index, cx) => Availability::Enabled,
            Target::Repo if managing(ui) => Availability::Enabled,
            _ => Availability::Hidden,
        },
        |_, _| Some(view::Action::Repos(Action::Close)),
    )
    .words(&["stop watching", "close the overview"])
    .icon("x"),
    Command::new(
        "overview.tick",
        Group::Manage,
        |_, _| "Tick the focused repository".into(),
        |ui, target, _| {
            let focused = match ui.repos.segment {
                Segment::Repositories => ui.repos.focus.is_some(),
                Segment::Features => ui.repos.features.focused().is_some(),
                Segment::Activity => false,
            };
            if *target == Target::Repo && managing(ui) && focused { Availability::Enabled } else { Availability::Hidden }
        },
        |ui, _| match ui.repos.segment {
            Segment::Repositories => ui.repos.focus.clone().map(|path| view::Action::Repos(Action::Pick(path))),
            Segment::Features => Some(view::Action::Repos(Action::Features(features_view::Action::TickFocused))),
            Segment::Activity => None,
        },
    )
    .words(&["tick", "untick", "select repository", "check"])
    .icon("check")
    .keys("space")
    .scope(KEYED),
    Command::new(
        "overview.tick-all",
        Group::Manage,
        |_, _| "Tick every repository shown".into(),
        |ui, target, _| {
            if *target == Target::Repo && managing(ui) && ui.repos.page != Page::New && ui.repos.segment != Segment::Activity {
                Availability::Enabled
            } else {
                Availability::Hidden
            }
        },
        |ui, _| match ui.repos.segment {
            Segment::Repositories => Some(view::Action::Repos(Action::TickAll)),
            Segment::Features => Some(view::Action::Repos(Action::Features(features_view::Action::TickAll))),
            Segment::Activity => None,
        },
    )
    .words(&["select all", "tick all", "check all"])
    .icon("check")
    .keys("cmd-a")
    .scope(KEYED),
    Command::new(
        "overview.fetch",
        Group::Sync,
        |_, _| "Fetch ticked repositories".into(),
        |ui, target, cx| ticked_when(ui, target, cx),
        |_, _| Some(view::Action::Repos(Action::Run(Kind::Fetch))),
    )
    .words(&["fetch several", "download", "update remotes"])
    .icon("fetch")
    .keys("cmd-l")
    .scope(KEYED),
    Command::new(
        "overview.pull",
        Group::Sync,
        |_, _| "Pull ticked repositories".into(),
        |ui, target, cx| ticked_when(ui, target, cx),
        |_, _| Some(view::Action::Repos(Action::Run(Kind::Pull))),
    )
    .words(&["pull several", "fast-forward", "update"])
    .icon("arrow-down")
    .keys("cmd-shift-l")
    .scope(KEYED),
    Command::new(
        "overview.push",
        Group::Sync,
        |_, _| "Push ticked repositories".into(),
        |ui, target, cx| if matches!(ui.repos.page, Page::Collection(_)) { ticked_when(ui, target, cx) } else { Availability::Hidden },
        |_, _| Some(view::Action::Repos(Action::Run(Kind::Push))),
    )
    .words(&["push several", "upload", "push"])
    .icon("arrow-up")
    .keys("cmd-shift-k")
    .scope(KEYED),
    Command::new(
        "overview.switch",
        Group::Sync,
        |_, _| "Switch branch in ticked repositories…".into(),
        |ui, target, cx| if matches!(ui.repos.page, Page::Collection(_)) { ticked_when(ui, target, cx) } else { Availability::Hidden },
        |_, _| Some(view::Action::Repos(Action::Switch(Vec::new()))),
    )
    .words(&["checkout several", "switch branch"])
    .icon("branch"),
    Command::new(
        "overview.filter",
        Group::View,
        |ui, _| if ui.repos.segment == Segment::Activity { "Filter commit subjects".into() } else { "Filter repositories".into() },
        |ui, target, _| {
            if *target == Target::Repo && managing(ui) && ui.repos.page != Page::New { Availability::Enabled } else { Availability::Hidden }
        },
        |_, _| Some(view::Action::Repos(Action::FocusFilter)),
    )
    .words(&["find repository", "search repositories", "filter the overview"])
    .icon("search")
    .keys("cmd-f")
    .scope("Overview"),
    Command::new(
        "overview.activity-copy",
        Group::View,
        |_, _| "Copy selected commit SHA".into(),
        |ui, target, _| {
            if *target == Target::Repo && managing(ui) && ui.repos.segment == Segment::Activity && ui.repos.activity.has_focus() {
                Availability::Enabled
            } else {
                Availability::Hidden
            }
        },
        |_, _| Some(view::Action::Repos(Action::Activity(activity::Action::Copy))),
    )
    .keys("cmd-c")
    .scope(KEYED),
    Command::new(
        "repo.manage",
        Group::Repository,
        |_, _| "Show Library".into(),
        |_, target, _| {
            if *target == Target::Repo { Availability::Enabled } else { Availability::Hidden }
        },
        |_, _| Some(view::Action::Repos(Action::Open)),
    )
    .words(&["manage repositories", "repository manager", "favourites", "favorites", "projects folder", "fetch several", "pull several", "all repositories"])
    .icon("list")
    .keys("alt-cmd-o")
    .bar(Bar::File),
    Command::new(
        "repo.favourite",
        Group::Manage,
        |_, _| "Add to favourites".into(),
        |ui, target, cx| starred_when(ui, target, cx, false),
        |ui, _| Some(view::Action::Repos(Action::Favourite(ui.root.clone(), true))),
    )
    .words(&["star", "favorite", "favourite repository"])
    .icon("star"),
    Command::new(
        "repo.unfavourite",
        Group::Manage,
        |_, _| "Remove from favourites".into(),
        |ui, target, cx| starred_when(ui, target, cx, true),
        |ui, _| Some(view::Action::Repos(Action::Favourite(ui.root.clone(), false))),
    )
    .words(&["unstar", "favorite", "favourite repository"])
    .icon("star-filled"),
    Command::new(
        "repo.display-name",
        Group::Manage,
        |_, _| "Set display name…".into(),
        |ui, target, _| {
            if on_repo(ui, target) { Availability::Enabled } else { Availability::Hidden }
        },
        |ui, _| Some(view::Action::Repos(Action::Rename(ui.root.clone()))),
    )
    .words(&["alias", "rename repository", "nickname", "repository name"])
    .icon("pencil"),
];

fn ticked_when(ui: &Ui, target: &Target, cx: &App) -> Availability {
    if *target != Target::Repo || !managing(ui) || ui.repos.page == Page::New || ui.repos.segment != Segment::Repositories {
        return Availability::Hidden;
    }
    if ui.repos.running() {
        return Availability::Disabled(BUSY.to_owned());
    }
    if ticked(ui, cx).is_empty() {
        return Availability::Disabled("Tick the repositories first".to_owned());
    }
    Availability::Enabled
}

fn starred_when(ui: &Ui, target: &Target, cx: &App, starred: bool) -> Availability {
    if !on_repo(ui, target) {
        return Availability::Hidden;
    }
    let now = settings::memory(cx).is_some_and(|memory| memory.is_favourite(&ui.root));
    if now == starred { Availability::Enabled } else { Availability::Hidden }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Fetch,
    Pull,
    Push,
    Switch,
    Restore,
    CreateFeature,
    OpenPullRequests,
}

impl Kind {
    fn label(self) -> &'static str {
        match self {
            Self::Fetch => "Fetch",
            Self::Pull => "Pull",
            Self::Push => "Push",
            Self::Switch => "Switch",
            Self::Restore => "Switch back",
            Self::CreateFeature => "Create branch",
            Self::OpenPullRequests => "Open pull requests",
        }
    }

    fn doing(self) -> &'static str {
        match self {
            Self::Fetch => "Fetching",
            Self::Pull => "Pulling",
            Self::Push => "Pushing",
            Self::Switch => "Switching",
            Self::Restore => "Switching back",
            Self::CreateFeature => "Creating branches",
            Self::OpenPullRequests => "Preparing pull requests",
        }
    }

    fn done(self) -> &'static str {
        match self {
            Self::Fetch => "Fetched",
            Self::Pull => "Pulled",
            Self::Push => "Pushed",
            Self::Switch => "Switched",
            Self::Restore => "Switched back",
            Self::CreateFeature => "Created branches in",
            Self::OpenPullRequests => "Opened pull-request pages for",
        }
    }

    fn verb(self) -> &'static str {
        match self {
            Self::Fetch => "fetch",
            Self::Pull => "pull",
            Self::Push => "push",
            Self::Switch => "switch",
            Self::Restore => "switch back",
            Self::CreateFeature => "create a branch in",
            Self::OpenPullRequests => "open pull requests for",
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) enum Action {
    Open,
    Toggle,
    Close,
    Show(Page),
    Segment(Segment),
    Activity(activity::Action),
    Focus(PathBuf),
    Unfocus,
    OpenFocused,
    Favourite(PathBuf, bool),
    Pick(PathBuf),
    TickRange(PathBuf),
    PickAll,
    PickNone,
    ChooseProjects,
    UseProjects(PathBuf),
    ForgetProjects,
    Rescan,
    Refresh,
    Run(Kind),
    RunOn(Kind, Vec<PathBuf>),
    Review(Kind, Vec<PathBuf>),
    Switch(Vec<PathBuf>),
    Restore,
    Report(bool),
    ClearReport,
    CopyReport,
    RetryReport(PathBuf),
    ReportOutput(PathBuf),
    Stop,
    Rename(PathBuf),
    OpenRepository(PathBuf),
    OpenTicked,
    Showing(Show),
    Hover(bool),
    Resort,
    TickAll,
    FocusFilter,
    ClearFilter,
    Overlay(bool),
    Keep(PathBuf, bool),
    Mute(PathBuf, bool),
    Reveal(PathBuf),
    SignIn(PathBuf),
    OpenChecks(PathBuf),
    CommitGraph(PathBuf),
    Features(features_view::Action),
    Resize(table::Edge, f32),
    File(peek::Peek),
    MoreFiles(PathBuf),
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Step {
    Waiting,
    Running,
    Done(Result<String, String>),
    Skipped,
    SkippedWith(String),
}

pub(crate) struct Batch {
    pub(crate) kind: Kind,
    pub(crate) rows: Vec<(PathBuf, Step)>,
    pub(crate) running: usize,
    pub(crate) peak: usize,
    ticket: u64,
    stopped: bool,
    bulk: Option<bulk_view::Run>,
    finished_at: Option<i64>,
}

impl Batch {
    fn new(kind: Kind, paths: Vec<PathBuf>, ticket: u64) -> Self {
        Self {
            kind,
            rows: paths.into_iter().map(|path| (path, Step::Waiting)).collect(),
            running: 0,
            peak: 0,
            ticket,
            stopped: false,
            bulk: None,
            finished_at: None,
        }
    }

    fn take_next(&mut self) -> Option<PathBuf> {
        if self.stopped || self.running >= LIMIT {
            return None;
        }
        let index = if self.bulk.is_some() {
            bulk_view::take(self)?
        } else {
            self.rows.iter().position(|(_, step)| *step == Step::Waiting)?
        };
        let (path, step) = &mut self.rows[index];
        *step = Step::Running;
        self.running += 1;
        self.peak = self.peak.max(self.running);
        Some(path.clone())
    }

    fn finish(&mut self, path: &Path, result: Result<String, String>) {
        if let Some((_, step)) = self.rows.iter_mut().find(|(row, step)| row == path && *step == Step::Running) {
            *step = Step::Done(result);
            self.running = self.running.saturating_sub(1);
        }
    }

    fn stop(&mut self) {
        self.stopped = true;
        for (_, step) in &mut self.rows {
            if *step == Step::Waiting {
                *step = Step::Skipped;
            }
        }
    }

    pub(crate) fn finished(&self) -> bool {
        self.running == 0 && !self.rows.iter().any(|(_, step)| *step == Step::Waiting)
    }

    pub(crate) fn step(&self, path: &Path) -> Option<&Step> {
        self.rows.iter().find(|(row, _)| row == path).map(|(_, step)| step)
    }

    fn counts(&self) -> (usize, usize, usize) {
        let ok = self.rows.iter().filter(|(_, step)| matches!(step, Step::Done(Ok(_)))).count();
        let failed = self.rows.iter().filter(|(_, step)| matches!(step, Step::Done(Err(_)))).count();
        let skipped = self.rows.iter().filter(|(_, step)| matches!(step, Step::Skipped | Step::SkippedWith(_))).count();
        (ok, failed, skipped)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Source {
    Favourites,
    Recent,
    Projects,
}

impl Source {
    fn section(self) -> Section {
        match self {
            Self::Favourites => Section::Favourites,
            Self::Recent => Section::Recent,
            Self::Projects => Section::Projects,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Page {
    #[default]
    New,
    Library(Option<Source>),
    Collection(u64),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Segment {
    #[default]
    Repositories,
    Features,
    Activity,
}

impl Segment {
    pub(crate) fn is_default(&self) -> bool {
        *self == Self::Repositories
    }
}

impl Page {
    pub(crate) fn pinned(self, front: bool) -> settings::Pinned {
        let (shown, collection) = match self {
            Self::New => ("new", None),
            Self::Library(None) => ("library", None),
            Self::Library(Some(Source::Favourites)) => ("favourites", None),
            Self::Library(Some(Source::Recent)) => ("recent", None),
            Self::Library(Some(Source::Projects)) => ("projects", None),
            Self::Collection(id) => ("collection", Some(id)),
        };
        settings::Pinned { shown: shown.to_owned(), collection, front, segment: Segment::Repositories }
    }

    pub(crate) fn of(pinned: &settings::Pinned) -> Option<Self> {
        Some(match (pinned.shown.as_str(), pinned.collection) {
            ("new", _) => Self::New,
            ("library", _) => Self::Library(None),
            ("favourites", _) => Self::Library(Some(Source::Favourites)),
            ("recent", _) => Self::Library(Some(Source::Recent)),
            ("projects", _) => Self::Library(Some(Source::Projects)),
            ("collection", Some(id)) => Self::Collection(id),
            _ => return None,
        })
    }
}

pub(crate) struct State {
    pub(crate) open: bool,
    picked: BTreeSet<PathBuf>,
    found: Vec<PathBuf>,
    scanned: Option<PathBuf>,
    scanning: Option<u64>,
    tickets: u64,
    batch: Option<Batch>,
    preview: Option<u64>,
    report: bool,
    report_output: Option<PathBuf>,
    signing: Option<PathBuf>,
    scroll: UniformListScrollHandle,
    viewer: Option<overview::Viewer>,
    memory: Option<Subscription>,
    following: Option<Subscription>,
    page: Page,
    segment: Segment,
    activity: activity::State,
    pub(crate) features: features_view::State,
    focus: Option<PathBuf>,
    stamps: HashMap<u64, Stamp>,
    looking: Option<(u64, u64)>,
    pub(crate) filter: Entity<CommitInput>,
    pub(crate) panel: FocusHandle,
    show: Show,
    held: Option<Vec<(PathBuf, overview::Section)>>,
    hovering: bool,
    since: Option<Instant>,
    anchor: Option<PathBuf>,
    overlay: bool,
    detail: Option<panel::Detail>,
    reading: Option<(u64, panel::Mark)>,
    latest: Arc<AtomicU64>,
    drawn: Cell<table::Layout>,
    peek: peek::State,
    expanded: Option<PathBuf>,
}

impl State {
    pub(crate) fn new(cx: &mut Context<Tab>) -> Self {
        let filter = cx.new(|cx| CommitInput::with_placeholder(cx, "Filter repositories"));
        cx.observe(&filter, |_, _, cx| cx.notify()).detach();
        Self {
            open: false,
            picked: BTreeSet::new(),
            found: Vec::new(),
            scanned: None,
            scanning: None,
            tickets: 0,
            batch: None,
            preview: None,
            report: false,
            report_output: None,
            signing: None,
            scroll: UniformListScrollHandle::default(),
            viewer: None,
            memory: None,
            following: None,
            page: Page::default(),
            segment: Segment::Repositories,
            activity: activity::State::default(),
            features: features_view::State::new(cx),
            focus: None,
            stamps: HashMap::new(),
            looking: None,
            filter,
            panel: cx.focus_handle().tab_stop(true),
            show: Show::All,
            held: None,
            hovering: false,
            since: None,
            anchor: None,
            overlay: false,
            detail: None,
            reading: None,
            latest: Arc::default(),
            drawn: Cell::new(table::Layout::default()),
            peek: peek::State::default(),
            expanded: None,
        }
    }

    pub(crate) fn show(&self) -> &Show {
        &self.show
    }

    pub(crate) fn held(&self) -> bool {
        self.held.is_some()
    }

    pub(crate) fn drawn(&self) -> table::Layout {
        self.drawn.get()
    }

    pub(crate) fn overlay(&self) -> bool {
        self.overlay
    }

    pub(crate) fn detail(&self) -> Option<&panel::Detail> {
        self.detail.as_ref()
    }

    pub(crate) fn picked(&self) -> &BTreeSet<PathBuf> {
        &self.picked
    }

    pub(crate) fn found(&self) -> &[PathBuf] {
        &self.found
    }

    pub(crate) fn scanning(&self) -> bool {
        self.scanning.is_some()
    }

    pub(crate) fn batch(&self) -> Option<&Batch> {
        self.batch.as_ref()
    }

    pub(crate) fn scroll(&self) -> &UniformListScrollHandle {
        &self.scroll
    }

    pub(crate) fn running(&self) -> bool {
        self.batch.as_ref().is_some_and(|batch| !batch.finished())
    }

    pub(crate) fn working(&self) -> Vec<PathBuf> {
        let running = self.batch.iter().flat_map(|batch| batch.rows.iter().filter(|(_, step)| *step == Step::Running).map(|(path, _)| path.clone()));
        running.chain(self.signing.clone()).collect()
    }

    pub(crate) fn shown(&self) -> Option<u64> {
        match self.page {
            Page::Collection(id) => Some(id),
            _ => None,
        }
    }

    pub(crate) fn page(&self) -> Page {
        self.page
    }

    pub(crate) fn pinned(&self, front: bool) -> settings::Pinned {
        settings::Pinned { segment: self.segment, ..self.page.pinned(front) }
    }

    pub(crate) fn activity(&self) -> &activity::State {
        &self.activity
    }

    pub(crate) fn focus(&self) -> Option<&Path> {
        self.focus.as_deref()
    }

    pub(crate) fn watching(&self) -> bool {
        self.viewer.is_some()
    }

    pub(crate) fn looking(&self) -> Option<u64> {
        self.looking.map(|(_, id)| id)
    }

    fn ticket(&mut self) -> u64 {
        self.tickets += 1;
        self.tickets
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Section {
    Favourites,
    Recent,
    Projects,
    Collection(String),
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Listed {
    pub(crate) path: PathBuf,
    pub(crate) name: String,
    pub(crate) parent: String,
    pub(crate) section: Section,
    pub(crate) favourite: bool,
    pub(crate) missing: bool,
    pub(crate) open: bool,
}

pub(crate) fn folder_name(path: &Path) -> String {
    path.file_name().unwrap_or(path.as_os_str()).to_string_lossy().into_owned()
}

pub(crate) fn listed(memory: &Memory, found: &[PathBuf], open: &[PathBuf], exists: impl Fn(&Path) -> bool) -> Vec<Listed> {
    let candidates = memory
        .favourites()
        .into_iter()
        .map(|path| (path, Section::Favourites))
        .chain(memory.recents.iter().map(|recent| (recent.path(), Section::Recent)))
        .chain(found.iter().map(|path| (path.clone(), Section::Projects)));
    gathered(memory, candidates, open, exists)
}

pub(crate) fn sourced(memory: &Memory, source: Source, found: &[PathBuf], open: &[PathBuf], exists: impl Fn(&Path) -> bool) -> Vec<Listed> {
    let paths: Vec<PathBuf> = match source {
        Source::Favourites => memory.favourites().into_iter().collect(),
        Source::Recent => memory.recents.iter().map(|recent| recent.path()).collect(),
        Source::Projects => found.to_vec(),
    };
    let section = source.section();
    gathered(memory, paths.into_iter().map(|path| (path, section.clone())), open, exists)
}

pub(crate) fn collected(memory: &Memory, collection: &Collection, open: &[PathBuf], exists: impl Fn(&Path) -> bool) -> Vec<Listed> {
    let section = Section::Collection(collection.name.clone());
    gathered(memory, collection.paths().into_iter().map(|path| (path, section.clone())), open, exists)
}

fn gathered(
    memory: &Memory,
    candidates: impl IntoIterator<Item = (PathBuf, Section)>,
    open: &[PathBuf],
    exists: impl Fn(&Path) -> bool,
) -> Vec<Listed> {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let mut seen = BTreeSet::new();
    let mut rows = Vec::new();
    for (path, section) in candidates {
        if !seen.insert(path.clone()) {
            continue;
        }
        let name = memory.name_of(&path).map_or_else(|| folder_name(&path), str::to_owned);
        let parent = path.parent().map(|parent| crate::start::homely(parent, home.as_deref())).unwrap_or_default();
        rows.push(Listed {
            favourite: memory.is_favourite(&path),
            missing: !exists(&path),
            open: open.contains(&path),
            path,
            name,
            parent,
            section,
        });
    }
    rows
}

pub(crate) fn managing(ui: &Ui) -> bool {
    ui.repo.is_empty() && ui.opening.is_none() && ui.repos.open
}

pub(crate) fn filtered(ui: &Ui, cx: &App) -> bool {
    ui.repos.show != Show::All || !ui.repos.filter.read(cx).text().trim().is_empty()
}

pub(crate) fn shown_collection<'a>(ui: &Ui, memory: &'a Memory) -> Option<&'a Collection> {
    ui.repos.shown().and_then(|id| collections::find(&memory.collections, id))
}

fn rows_by(ui: &Ui, cx: &App, exists: impl Fn(&Path) -> bool) -> Vec<Listed> {
    let Some(memory) = settings::memory(cx) else { return Vec::new() };
    let open = tabs::open_roots(cx);
    match ui.repos.page {
        Page::Collection(_) => shown_collection(ui, memory).map(|collection| collected(memory, collection, &open, &exists)).unwrap_or_default(),
        Page::Library(None) => listed(memory, &ui.repos.found, &open, &exists),
        Page::Library(Some(source)) => sourced(memory, source, &ui.repos.found, &open, &exists),
        Page::New => Vec::new(),
    }
}

pub(crate) fn rows(ui: &Ui, cx: &App) -> Vec<Listed> {
    rows_by(ui, cx, Path::exists)
}

fn present(rows: &[Listed]) -> Vec<PathBuf> {
    rows.iter().filter(|row| !row.missing).map(|row| row.path.clone()).collect()
}

pub(crate) fn watched(memory: &Memory, lead: Option<u64>) -> Vec<PathBuf> {
    let mut seen = BTreeSet::new();
    let union: Vec<PathBuf> = memory.collections.iter().flat_map(Collection::paths).filter(|path| seen.insert(path.clone())).collect();
    let Some(first) = lead.filter(|_| union.len() > overview::LIVE).and_then(|id| collections::find(&memory.collections, id)) else {
        return union;
    };
    let mut seen = BTreeSet::new();
    first.paths().into_iter().chain(union).filter(|path| seen.insert(path.clone())).collect()
}

pub(crate) fn relist(tab: &mut Tab, cx: &mut Context<Tab>) {
    relisted(tab, cx);
    show_segment(tab, cx);
}

fn relisted(tab: &mut Tab, cx: &mut Context<Tab>) -> Vec<PathBuf> {
    if !tab.ui.repos.watching() {
        return Vec::new();
    }
    if let Page::Collection(id) = tab.ui.repos.page
        && settings::memory(cx).is_some_and(|memory| collections::find(&memory.collections, id).is_none())
    {
        tab.ui.repos.page = opening_page(cx);
        tab.ui.repos.picked.clear();
        tab.ui.repos.focus = None;
    }
    let shown = if tab.front { present(&rows(&tab.ui, cx)) } else { Vec::new() };
    let (paths, live) = members(&tab.ui, &shown, cx);
    overview::listing(paths, live, cx);
    shown
}

pub(crate) fn brought(tab: &mut Tab, cx: &mut Context<Tab>) {
    let shown = relisted(tab, cx);
    overview::glance(&shown, cx);
    show_segment(tab, cx);
}

pub(crate) fn set_segment(tab: &mut Tab, segment: Segment, cx: &mut Context<Tab>) {
    tab.ui.repos.segment = if matches!(tab.ui.repos.page, Page::Collection(_)) { segment } else { Segment::Repositories };
    if tab.ui.repos.segment != Segment::Repositories {
        peek::close(tab);
    }
    show_segment(tab, cx);
    cx.notify();
}

fn show_segment(tab: &mut Tab, cx: &mut Context<Tab>) {
    let showing = tab.front && matches!(tab.ui.repos.page, Page::Collection(_));
    if !showing || tab.ui.repos.segment != Segment::Features {
        overview::watch_feature(None, BTreeMap::new(), cx);
    }
    if !showing {
        activity::hide(tab);
        features_view::hide(tab);
        if !matches!(tab.ui.repos.page, Page::Collection(_)) {
            tab.ui.repos.segment = Segment::Repositories;
        }
        return;
    }
    match tab.ui.repos.segment {
        Segment::Repositories => {
            activity::hide(tab);
            features_view::hide(tab);
        }
        Segment::Features => {
            activity::hide(tab);
            features_view::show(tab, cx);
        }
        Segment::Activity => {
            features_view::hide(tab);
            activity::show(tab, cx);
        }
    }
}

pub(crate) fn members(ui: &Ui, shown: &[PathBuf], cx: &App) -> (Vec<PathBuf>, usize) {
    let Some(memory) = settings::memory(cx) else { return (Vec::new(), 0) };
    let mut paths = watched(memory, ui.repos.shown());
    let live = paths.len();
    if matches!(ui.repos.page, Page::Library(_)) {
        let kept: BTreeSet<PathBuf> = paths.iter().cloned().collect();
        paths.extend(shown.iter().filter(|path| !kept.contains(*path)).cloned());
    }
    (paths, live)
}

pub(crate) fn label(ui: &Ui, cx: &App) -> String {
    match ui.repos.page {
        Page::Collection(id) => settings::memory(cx)
            .and_then(|memory| collections::find(&memory.collections, id))
            .map_or_else(|| HEADING.to_owned(), |collection| collection.name.clone()),
        Page::Library(_) => LIBRARY.to_owned(),
        Page::New => HEADING.to_owned(),
    }
}

pub(crate) fn ticked(ui: &Ui, cx: &App) -> Vec<PathBuf> {
    let picked = &ui.repos.picked;
    if picked.is_empty() {
        return Vec::new();
    }
    let present: Vec<PathBuf> = rows_by(ui, cx, |path| !picked.contains(path) || path.exists())
        .into_iter()
        .filter(|row| !row.missing && picked.contains(&row.path))
        .map(|row| row.path)
        .collect();
    if !filtered(ui, cx) {
        return present;
    }
    let filter = table::filter_text(ui, cx);
    let shown: BTreeSet<PathBuf> = table::ranked(ui, cx).into_iter().filter(|row| row.shows(&ui.repos.show) && row.matches(&filter)).map(|row| row.row.path).collect();
    present.into_iter().filter(|path| shown.contains(path)).collect()
}

pub(crate) fn display_name(root: &Path, cx: &App) -> Option<String> {
    settings::memory(cx).and_then(|memory| memory.name_of(root)).map(str::to_owned)
}

pub(crate) fn shown(ui: &Ui, cx: &App) -> String {
    if ui.repo.is_empty() {
        return ui.repo.clone();
    }
    display_name(&ui.root, cx).unwrap_or_else(|| ui.repo.clone())
}

pub(crate) fn is_repository(dir: &Path) -> bool {
    let git = dir.join(".git");
    git.is_file() || (git.is_dir() && git.join("HEAD").is_file())
}

pub(crate) fn scan(folder: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    if is_repository(folder) {
        found.push(folder.to_owned());
        return found;
    }
    let mut visited = 0;
    walk(folder, 1, &mut found, &mut visited);
    found
}

fn walk(folder: &Path, depth: usize, found: &mut Vec<PathBuf>, visited: &mut usize) {
    let Ok(entries) = fs::read_dir(folder) else { return };
    let mut folders: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .filter(|entry| !entry.file_name().to_string_lossy().starts_with('.'))
        .map(|entry| entry.path())
        .collect();
    folders.sort();
    for inner in folders {
        if found.len() >= FOUND_LIMIT || *visited >= VISITED_LIMIT {
            return;
        }
        *visited += 1;
        if is_repository(&inner) {
            found.push(inner);
        } else if depth < DEPTH {
            walk(&inner, depth + 1, found, visited);
        }
    }
}

pub(crate) fn own_root(repo: &Repository, path: &Path) -> Result<(), String> {
    let wanted = fs::canonicalize(path).map_err(|_| GONE.to_owned())?;
    let root = fs::canonicalize(&repo.root).unwrap_or_else(|_| repo.root.clone());
    if root != wanted {
        return Err(format!("The folder is now inside {}, not a repository of its own.", repo.root.display()));
    }
    Ok(())
}

pub(crate) const GONE: &str = "The folder is no longer there.";

fn opened_with(path: &Path, open: impl FnOnce(&Path) -> Result<Repository, String>) -> Result<Repository, String> {
    if !path.is_dir() {
        return Err(GONE.into());
    }
    let repo = open(path).map_err(|error| format!("It is not a Git repository FastKraken can open: {error}"))?;
    own_root(&repo, path)?;
    Ok(repo)
}

pub(crate) fn opened(path: &Path) -> Result<Repository, String> {
    opened_with(path, Repository::open)
}

pub(crate) fn opened_quietly(path: &Path, deadline: std::time::Instant) -> Result<Repository, String> {
    opened_with(path, |path| Repository::open_unrecorded(path, deadline))
}

pub(crate) fn fetch_repository(repo: &Repository, prune: bool) -> Result<String, String> {
    crate::sync::fetch_every(repo, prune)
}

pub(crate) fn checked_out(repo: &Repository, kind: Kind) -> Result<(String, String), String> {
    let (branchless, nothing) = match kind {
        Kind::Push => ("there is no branch to push", "there is nothing to push"),
        Kind::Pull | Kind::Fetch | Kind::Switch | Kind::Restore | Kind::CreateFeature | Kind::OpenPullRequests => ("there is no branch to pull into", "there is nothing to pull into"),
    };
    let attached = checked(repo.read_command().args(["symbolic-ref", "--quiet", "HEAD"]))
        .map_err(|_| format!("HEAD is detached, so {branchless}."))?;
    let attached = String::from_utf8_lossy(&attached).trim_end().to_owned();
    let branch = attached
        .strip_prefix("refs/heads/")
        .filter(|name| !name.is_empty())
        .ok_or_else(|| format!("HEAD is not on a local branch, so {nothing}."))?
        .to_owned();
    let head = checked(repo.read_command().args(["rev-parse", "--verify", "--quiet", "HEAD^{commit}"]))
        .map_err(|_| format!("{branch} has no commits yet, so {nothing}."))?;
    Ok((branch, String::from_utf8_lossy(&head).trim_end().to_owned()))
}

pub(crate) fn pull_from(repo: &Repository, branch: &str, head: &str) -> Result<String, String> {
    crate::sync::fast_forward_checked_out(repo, branch, head)
}

pub(crate) fn pull_repository(repo: &Repository) -> Result<String, String> {
    let (branch, head) = checked_out(repo, Kind::Pull)?;
    pull_from(repo, &branch, &head)
}

fn work(kind: Kind, path: &Path, prune: bool) -> Result<String, String> {
    let repo = opened(path)?;
    match kind {
        Kind::Fetch => fetch_repository(&repo, prune),
        Kind::Pull => pull_repository(&repo),
        Kind::Push => {
            let (branch, head) = checked_out(&repo, Kind::Push)?;
            crate::sync::push_checked_out(&repo, &branch, &head)
        }
        Kind::Switch | Kind::Restore | Kind::CreateFeature | Kind::OpenPullRequests => Err("Review the branch actions before starting them.".to_owned()),
    }
}

fn names(paths: &[PathBuf], cx: &App) -> Vec<String> {
    paths.iter().map(|path| display_name(path, cx).unwrap_or_else(|| folder_name(path))).collect()
}

fn joined(names: &[String]) -> String {
    match names {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

pub(crate) fn needing(count: usize) -> String {
    match count {
        1 => "1 repository needs you".to_owned(),
        n => format!("{n} repositories need you"),
    }
}

pub(crate) fn repositories(count: usize) -> String {
    match count {
        1 => "1 repository".to_owned(),
        n => format!("{n} repositories"),
    }
}

pub(crate) fn summary(batch: &Batch, named: impl Fn(&Path) -> String) -> Notice {
    let (ok, failed, skipped) = batch.counts();
    let total = batch.rows.len();
    let kind = batch.kind;
    let lines: Vec<String> = batch
        .rows
        .iter()
        .map(|(path, step)| {
            let said = match step {
                Step::Done(Ok(detail)) if detail.trim().is_empty() => kind.done().to_owned(),
                Step::Done(Ok(detail)) => detail.trim().to_owned(),
                Step::Done(Err(error)) => format!("Failed — {}", error.trim()),
                Step::Skipped => "Not started".to_owned(),
                Step::SkippedWith(reason) => reason.clone(),
                Step::Waiting | Step::Running => "Still running".to_owned(),
            };
            format!("{}: {said}", named(path))
        })
        .collect();
    let succeeded: Vec<String> = batch
        .rows
        .iter()
        .filter(|(_, step)| matches!(step, Step::Done(Ok(_))))
        .map(|(path, _)| named(path))
        .collect();
    let mut notice = if failed == 0 && skipped == 0 {
        Notice::new(Tone::Success, format!("{} {}", kind.done(), repositories(ok)), format!("{} {}.", kind.done(), joined(&succeeded)))
    } else if failed == 0 {
        let detail = if batch.bulk.is_some() {
            format!("{} skipped.", repositories(skipped))
        } else {
            let were = if skipped == 1 { "was" } else { "were" };
            format!("Stopped before the other {} {were} started.", repositories(skipped))
        };
        Notice::new(Tone::Info, format!("{} {ok} of {total} repositories", kind.done()), detail)
    } else {
        let first = batch.rows.iter().find_map(|(path, step)| match step {
            Step::Done(Err(error)) => Some(format!("{}: {}", named(path), error.trim())),
            _ => None,
        });
        let title = match ok {
            0 if skipped == 0 => format!("Could not {} {}", kind.verb(), repositories(failed)),
            _ => format!("{} {ok} of {total} repositories", kind.done()),
        };
        let mut detail = first.unwrap_or_default();
        if failed > 1 {
            detail.push_str(&format!(" {} more could not be {}.", failed - 1, kind.done().to_lowercase()));
        }
        Notice::new(Tone::Error, title, detail).sticky()
    };
    notice.output = Some(lines.join("\n"));
    notice
}

#[derive(Debug)]
pub(crate) enum Ask {
    Tab { id: EntityId, current: String },
    Display { path: PathBuf, current: String },
    Close { kind: Kind, left: usize },
    Switch { paths: Vec<PathBuf>, branches: BTreeMap<String, usize> },
    Review(bulk_view::Review),
    CommitGraph { path: PathBuf, expected: [(u64, u64); 3] },
}

pub(crate) fn length(text: &str, _: &Ui) -> Option<String> {
    (text.trim().chars().count() > settings::NAME_LENGTH).then(|| format!("Use at most {} characters.", settings::NAME_LENGTH))
}

pub(crate) fn describe(ask: &Ask, _: &Ui) -> Spec {
    match ask {
        Ask::Tab { current, .. } => {
            let mut spec = Spec::new("Rename tab", "Rename")
                .line("The name shows on the tab and in the Window menu. Leave it empty to show the repository's own name again.");
            spec.field = Some(Field {
                label: "Tab name",
                placeholder: "Name for this tab",
                initial: current.clone(),
                masked: false,
                validate: Box::new(length),
            });
            spec
        }
        Ask::Display { path, current } => {
            let mut spec = Spec::new(format!("Display name for {}", folder_name(path)), "Save")
                .line("FastKraken shows this name in tabs, the window title and its lists of repositories. The folder keeps its name on disk. Leave it empty to use the folder's name.");
            spec.field = Some(Field {
                label: "Display name",
                placeholder: "Name to show",
                initial: current.clone(),
                masked: false,
                validate: Box::new(length),
            });
            spec
        }
        Ask::Switch { paths, branches } => bulk_view::describe_switch(paths, branches),
        Ask::Review(review) => bulk_view::describe(review),
        Ask::CommitGraph { path, .. } => Spec::new(format!("Write a commit graph for {}?", folder_name(path)), "Write commit graph")
            .line(path.display().to_string())
            .line("Git will store a graph in the repository’s metadata to speed up ahead and behind counts."),
        Ask::Close { kind, left } => Spec::new("Close the Overview?", "Stop and close")
            .line(format!(
                "{} {} is still under way. Closing the Overview stops the ones not started yet; any already running finish.",
                kind.doing(),
                repositories(*left)
            ))
            .line("Repositories stop being watched until you show the Overview again.")
            .danger(),
    }
}

pub(crate) fn confirm(tab: &mut Tab, ask: Ask, answer: Answer, cx: &mut Context<Tab>) {
    match ask {
        Ask::Tab { id, .. } => {
            let name = settings::tidy_name(&answer.text);
            if !tabs::ask(cx, tabs::Request::Name(id, name.clone())) {
                tab.name = name;
            }
        }
        Ask::Display { path, .. } => {
            let name = settings::tidy_name(&answer.text);
            Memory::update(cx, |memory| memory.set_name(&path, name.as_deref()));
            tab.ui.title_shown = None;
            tab.ui.bar_shown.clear();
            let folder = folder_name(&path);
            let notice = match name {
                Some(name) => Notice::new(Tone::Success, format!("{folder} is shown as {name}"), "The folder keeps its name on disk."),
                None => Notice::new(Tone::Success, format!("{folder} is shown by its folder name"), ""),
            };
            tab.ui.notices.show(notice);
        }
        Ask::Switch { paths, .. } => bulk_view::switch(tab, paths, answer.text, cx),
        Ask::Review(review) => bulk_view::start(tab, review, answer, cx),
        Ask::CommitGraph { path, expected } => {
            if tab.ui.repos.running() {
                tab.refuse(BUSY.to_owned(), cx);
            } else if !tabs::open_elsewhere(path, move |tab, cx| crate::maintenance::start_commit_graph(tab, expected, cx), cx) {
                tab.refuse("Open the repository in FastKraken to write the commit graph.".to_owned(), cx);
            }
        }
        Ask::Close { .. } => {
            if let Some(batch) = tab.ui.repos.batch.as_mut() {
                batch.stop();
            }
            tabs::ask(cx, tabs::Request::CloseOverview(true));
        }
    }
    cx.notify();
}

pub(crate) fn begin(tab: &mut Tab, page: Option<Page>, cx: &mut Context<Tab>) {
    let state = &mut tab.ui.repos;
    state.open = true;
    state.viewer = Some(overview::view(cx));
    state.memory = Some(settings::observe_memory(cx, |tab, cx| relist(tab, cx)));
    let model = overview::model(cx);
    tab.ui.repos.following = Some(cx.observe(&model, |tab, _, cx| {
        match tab.ui.repos.segment {
            Segment::Repositories => panel::follow(tab, cx),
            Segment::Features if tab.front => features_view::show(tab, cx),
            Segment::Activity if tab.front => activity::follow(tab, cx),
            _ => {},
        }
    }));
    rescan_if_needed(tab, cx);
    let page = page.unwrap_or_else(|| opening_page(cx));
    set_page(tab, page, cx);
}

pub(crate) fn end(tab: &mut Tab) {
    peek::close(tab);
    tab.ui.repos.expanded = None;
    activity::hide(tab);
    features_view::hide(tab);
    let state = &mut tab.ui.repos;
    if let Some(batch) = state.batch.as_mut() {
        batch.stop();
    }
    state.viewer = None;
    state.memory = None;
    state.following = None;
    state.held = None;
    state.hovering = false;
    state.detail = None;
    panel::cancel(state);
}

fn opening_page(cx: &App) -> Page {
    settings::memory(cx).and_then(|memory| memory.collections.first()).map_or(Page::New, |collection| Page::Collection(collection.id))
}

pub(crate) fn ask_close(tab: &mut Tab, cx: &mut Context<Tab>) {
    let Some(batch) = tab.ui.repos.batch.as_ref().filter(|batch| !batch.finished()) else {
        tabs::ask(cx, tabs::Request::CloseOverview(true));
        return;
    };
    let left = batch.rows.iter().filter(|(_, step)| matches!(step, Step::Waiting | Step::Running)).count();
    let kind = batch.kind;
    prompt::ask(&mut tab.ui, prompt::Kind::Repos(Ask::Close { kind, left }), cx);
}

pub(crate) fn dispatch(tab: &mut Tab, action: Action, window: &mut Window, cx: &mut Context<Tab>) {
    match action {
        Action::Open => request(tab, Some(Page::Library(None)), false, cx),
        Action::Toggle => request(tab, None, true, cx),
        Action::Show(page) if managing(&tab.ui) => show_page(tab, page, cx),
        Action::Show(page) => request(tab, Some(page), false, cx),
        Action::Segment(segment) => set_segment(tab, segment, cx),
        Action::Activity(action) if tab.ui.repos.segment == Segment::Activity => activity::dispatch(tab, action, cx),
        Action::Activity(_) => {}
        Action::Close => {
            tabs::ask(cx, tabs::Request::CloseOverview(false));
        }
        Action::Focus(path) => {
            tab.ui.repos.focus = Some(path);
            tab.ui.repos.anchor = None;
            panel::follow(tab, cx);
        }
        Action::Unfocus => {
            tab.ui.repos.focus = None;
            tab.ui.repos.anchor = None;
            panel::follow(tab, cx);
        }
        Action::OpenFocused if tab.ui.repos.segment == Segment::Activity => activity::dispatch(tab, activity::Action::OpenFocused, cx),
        Action::OpenFocused => match tab.ui.repos.focus.clone() {
            Some(path) => dispatch(tab, Action::OpenRepository(path), window, cx),
            None => tab.refuse("Choose a repository in the list first".to_owned(), cx),
        },
        Action::Favourite(path, favourite) => {
            let mut kept = true;
            Memory::update(cx, |memory| kept = memory.set_favourite(&path, favourite));
            if !kept {
                tab.refuse(format!("FastKraken keeps at most {} favourites. Remove one first.", settings::FAVOURITES), cx);
            } else if tab.repo.is_some() {
                let name = shown(&tab.ui, cx);
                let title = if favourite { format!("{name} is a favourite") } else { format!("{name} is no longer a favourite") };
                tab.ui.notices.show(Notice::new(Tone::Success, title, ""));
            }
        }
        Action::Pick(path) => {
            if !tab.ui.repos.picked.remove(&path) {
                tab.ui.repos.picked.insert(path.clone());
                tab.ui.repos.anchor = Some(path);
            }
        }
        Action::TickRange(path) => {
            let shown = table::shown(&tab.ui, cx);
            let order: Vec<(PathBuf, bool)> = shown.lines.iter().filter_map(table::Line::row).map(|row| (row.row.path.clone(), row.row.missing)).collect();
            let state = &mut tab.ui.repos;
            let from = state.anchor.clone().or_else(|| state.focus.clone()).unwrap_or_else(|| path.clone());
            let ends = (order.iter().position(|(row, _)| *row == from), order.iter().position(|(row, _)| *row == path));
            let (low, high) = match ends {
                (Some(one), Some(other)) => (one.min(other), one.max(other)),
                (None, Some(at)) => (at, at),
                _ => return,
            };
            state.picked.extend(order[low..=high].iter().filter(|(_, missing)| !missing).map(|(row, _)| row.clone()));
            state.anchor = Some(from);
        }
        Action::PickAll => {
            let all: BTreeSet<PathBuf> = rows(&tab.ui, cx).into_iter().filter(|row| !row.missing).map(|row| row.path).collect();
            tab.ui.repos.picked = all;
        }
        Action::PickNone => tab.ui.repos.picked.clear(),
        Action::ChooseProjects => choose_projects(window, cx),
        Action::UseProjects(folder) => {
            let folder = fs::canonicalize(&folder).unwrap_or(folder);
            if !folder.is_dir() {
                tab.refuse(format!("{} is not a folder", folder.display()), cx);
                return;
            }
            Memory::update(cx, |memory| memory.set_projects(Some(&folder)));
            start_scan(tab, folder, cx);
        }
        Action::ForgetProjects => {
            Memory::update(cx, |memory| memory.set_projects(None));
            let state = &mut tab.ui.repos;
            state.scanning = None;
            state.scanned = None;
            let found: BTreeSet<PathBuf> = std::mem::take(&mut state.found).into_iter().collect();
            state.picked.retain(|path| !found.contains(path));
            if state.page == Page::Library(Some(Source::Projects)) {
                state.page = Page::Library(None);
            }
            relist(tab, cx);
        }
        Action::Rescan => {
            if let Some(folder) = settings::memory(cx).and_then(Memory::projects) {
                start_scan(tab, folder, cx);
            }
        }
        Action::Refresh if tab.ui.repos.segment == Segment::Activity => activity::dispatch(tab, activity::Action::Refresh, cx),
        Action::Refresh if tab.ui.repos.open => {
            let paths = rows(&tab.ui, cx).into_iter().filter(|row| !row.missing).map(|row| row.path).collect();
            overview::force(paths, cx);
        }
        Action::Refresh => {}
        Action::Run(kind) => run(tab, kind, cx),
        Action::RunOn(kind, paths) => run_paths(tab, kind, paths, false, cx),
        Action::Review(kind, paths) => bulk_view::pull_or_push(tab, kind, paths, cx),
        Action::Switch(paths) => {
            let paths = if paths.is_empty() { bulk_view::selected(&tab.ui, cx) } else { paths };
            bulk_view::ask_switch(tab, paths, cx);
        }
        Action::Restore => bulk_view::restore(tab, cx),
        Action::Report(on) => {
            if on && tab.ui.repos.segment == Segment::Activity {
                set_segment(tab, Segment::Repositories, cx);
            }
            if on && !managing(&tab.ui) {
                tabs::ask(cx, tabs::Request::Overview { page: None, toggle: false });
            } else {
                tab.ui.repos.report = on;
                hold(tab, cx);
            }
        }
        Action::ClearReport if !tab.ui.repos.running() => {
            tab.ui.repos.batch = None;
            tab.ui.repos.report = false;
            tab.ui.repos.report_output = None;
            hold(tab, cx);
        }
        Action::ClearReport => {}
        Action::CopyReport => {
            if let Some(batch) = tab.ui.repos.batch() {
                let said = bulk_view::text(batch, None, cx);
                view::copy(said, cx);
                tab.ui.say(Tone::Info, "Report copied.");
            }
        }
        Action::RetryReport(path) => bulk_view::retry(tab, path, cx),
        Action::ReportOutput(path) => {
            let shown = &mut tab.ui.repos.report_output;
            *shown = (*shown != Some(path.clone())).then_some(path);
        }
        Action::SignIn(path) => sign_in(tab, path, cx),
        Action::Features(action) => features_view::dispatch(tab, action, window, cx),
        Action::OpenChecks(path) => {
            let page = overview::shared(cx).and_then(|model| model.read(cx).cache().record(&path)
                .and_then(overview::Record::hosted).and_then(overview::hosted::Observation::checks_page));
            if let Some(page) = page {
                crate::handoff::open_url(cx, &page);
            }
        }
        Action::OpenTicked => {
            for path in ticked(&tab.ui, cx) {
                if !tabs::open_elsewhere(path.clone(), |_, _| {}, cx) {
                    tab.refuse("The repositories need the FastKraken window".to_owned(), cx);
                    break;
                }
            }
        }
        Action::Showing(show) => {
            peek::close(tab);
            tab.ui.repos.show = show;
            tab.ui.repos.scroll.scroll_to_item(0, ScrollStrategy::Top);
        }
        Action::Hover(on) => {
            tab.ui.repos.hovering = on;
            hold(tab, cx);
        }
        Action::Resort => {
            if tab.ui.repos.held.is_some() {
                tab.ui.repos.held = Some(table::snapshot(&table::ranked(&tab.ui, cx)));
            }
        }
        Action::TickAll => {
            let shown = table::shown(&tab.ui, cx);
            let all = shown.lines.iter().filter_map(table::Line::row).filter(|row| !row.row.missing).map(|row| row.row.path.clone());
            tab.ui.repos.picked.extend(all);
        }
        Action::FocusFilter if tab.ui.repos.segment == Segment::Features => features_view::focus_filter(tab, window, cx),
        Action::FocusFilter => {
            if !tab.ui.repos.drawn.get().sidebar {
                tab.ui.repos.overlay = true;
            }
            window.focus(&tab.ui.repos.filter.focus_handle(cx), cx);
        }
        Action::ClearFilter => {
            tab.ui.repos.filter.clone().update(cx, |field, cx| field.clear(cx));
            tab.ui.repos.show = Show::All;
            view::focus(&tab.ui, window, cx);
        }
        Action::Overlay(on) => tab.ui.repos.overlay = on,
        Action::Keep(path, on) => {
            let Some(id) = tab.ui.repos.shown() else {
                tab.refuse("Keep at top works in a collection".to_owned(), cx);
                return;
            };
            Memory::update(cx, |memory| {
                if let Some(collection) = collections::find_mut(&mut memory.collections, id) {
                    collection.keep(&path, on);
                }
            });
        }
        Action::Mute(path, on) => overview::mute(&path, on, cx),
        Action::Reveal(path) => crate::handoff::reveal(cx, &path),
        Action::Stop => {
            if let Some(batch) = tab.ui.repos.batch.as_mut().filter(|batch| !batch.finished()) {
                batch.stop();
                if batch.finished() {
                    batch.finished_at = Some(view::now());
                    bulk_view::finish_session(tab, cx);
                    announce(tab, cx);
                    hold(tab, cx);
                }
            }
        }
        Action::Resize(edge, x) => {
            let width = crate::theme::unzoomed(window.viewport_size().width);
            let layout = table::layout(width, table::chosen(cx));
            let sides = layout.sides().dragged(edge, width, layout.sidebar, x);
            if sides != layout.sides() {
                Memory::update(cx, |memory| memory.overview_sides = Some(sides));
            }
        }
        Action::File(file) => {
            peek::open(tab, file, cx);
            view::focus(&tab.ui, window, cx);
        }
        Action::MoreFiles(path) => tab.ui.repos.expanded = Some(path),
        Action::Rename(path) => {
            let current = settings::memory(cx).and_then(|memory| memory.name_of(&path)).unwrap_or_default().to_owned();
            prompt::ask(&mut tab.ui, prompt::Kind::Repos(Ask::Display { path, current }), cx);
        }
        Action::CommitGraph(path) => {
            if tab.ui.repos.running() {
                return tab.refuse(BUSY.to_owned(), cx);
            }
            let Some(expected) = commit_graph_candidate(&path, cx) else {
                return tab.refuse("This repository no longer needs a commit graph.".to_owned(), cx);
            };
            prompt::ask(&mut tab.ui, prompt::Kind::Repos(Ask::CommitGraph { path, expected }), cx);
        }
        Action::OpenRepository(path) => {
            tab.ui.repos.focus = Some(path.clone());
            if !path.exists() {
                crate::init::refused(tab, path, crate::init::Unopenable::Missing, cx);
            } else if !tabs::open_elsewhere(path.clone(), |_, _| {}, cx) {
                tab.open(path, cx);
            }
        }
    }
    cx.notify();
}

pub(crate) fn rename_tab(tab: &mut Tab, id: EntityId, current: Option<String>, cx: &mut Context<Tab>) {
    let current = current.unwrap_or_default();
    prompt::ask(&mut tab.ui, prompt::Kind::Repos(Ask::Tab { id, current }), cx);
}

fn choose_projects(window: &mut Window, cx: &mut Context<Tab>) {
    choose_folder("Use as projects folder", |folder| view::Action::Repos(Action::UseProjects(folder)), window, cx);
}

pub(crate) fn choose_folder(
    prompt: &'static str,
    then: impl FnOnce(PathBuf) -> view::Action + 'static,
    window: &mut Window,
    cx: &mut Context<Tab>,
) {
    let picker = cx.prompt_for_paths(PathPromptOptions {
        files: false,
        directories: true,
        multiple: false,
        prompt: Some(prompt.into()),
    });
    let tab = cx.weak_entity();
    window
        .spawn(cx, async move |cx| match picker.await {
            Ok(Ok(Some(paths))) => {
                if let Some(folder) = paths.into_iter().next() {
                    let _ = cx.update(|window, cx| tab.update(cx, |tab, cx| tab.dispatch(then(folder), window, cx)));
                }
            }
            Ok(Err(error)) => {
                let _ = tab.update(cx, |tab, cx| tab.error(error.to_string(), cx));
            }
            _ => {}
        })
        .detach();
}

fn rescan_if_needed(tab: &mut Tab, cx: &mut Context<Tab>) {
    let Some(folder) = settings::memory(cx).and_then(Memory::projects) else { return };
    if tab.ui.repos.scanned.as_ref() != Some(&folder) && tab.ui.repos.scanning.is_none() {
        start_scan(tab, folder, cx);
    }
}

fn request(tab: &mut Tab, page: Option<Page>, toggle: bool, cx: &mut Context<Tab>) {
    if !tabs::ask(cx, tabs::Request::Overview { page, toggle }) {
        tab.refuse("The Overview needs the FastKraken window".to_owned(), cx);
    }
}

pub(crate) fn show(tab: &mut Tab, id: Option<u64>, window: &mut Window, cx: &mut Context<Tab>) {
    let page = id.map_or(Page::Library(None), Page::Collection);
    dispatch(tab, Action::Show(page), window, cx);
}

pub(crate) fn shown_now(tab: &mut Tab, id: Option<u64>, cx: &mut Context<Tab>) {
    show_page(tab, id.map_or(Page::Library(None), Page::Collection), cx);
}

pub(crate) fn show_page(tab: &mut Tab, page: Page, cx: &mut Context<Tab>) {
    set_page(tab, page, cx);
    brought(tab, cx);
    cx.notify();
}

fn set_page(tab: &mut Tab, page: Page, cx: &mut Context<Tab>) {
    let page = match page {
        Page::Collection(id) if settings::memory(cx).is_none_or(|memory| collections::find(&memory.collections, id).is_none()) => {
            opening_page(cx)
        }
        page => page,
    };
    if tab.ui.repos.page != page {
        peek::close(tab);
        tab.ui.repos.expanded = None;
    }
    let state = &mut tab.ui.repos;
    if state.page != page || state.since.is_none() {
        state.page = page;
        state.picked.clear();
        state.focus = None;
        state.anchor = None;
        state.held = None;
        state.hovering = false;
        state.show = Show::All;
        state.detail = None;
        panel::cancel(state);
        state.scroll.scroll_to_item(0, ScrollStrategy::Top);
        settle_later(tab, cx);
    }
    if let Page::Collection(id) = page {
        look(tab, id, Look::Changed, cx);
    }
}

pub(crate) fn stamped(tab: &mut Tab, id: u64, stamp: Stamp) {
    tab.ui.repos.stamps.insert(id, stamp);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Look {
    Changed,
    Again,
    Asked,
}

pub(crate) fn look(tab: &mut Tab, id: u64, why: Look, cx: &mut Context<Tab>) {
    let folder = settings::memory(cx).and_then(|memory| collections::find(&memory.collections, id)).and_then(Collection::folder);
    let Some(folder) = folder.filter(|folder| folder.is_dir()) else {
        if why == Look::Asked {
            tab.refuse("The linked folder is not there now".to_owned(), cx);
        }
        return;
    };
    let stamp = Stamp::of(&folder);
    let state = &mut tab.ui.repos;
    if why == Look::Changed && (state.stamps.get(&id) == Some(&stamp) || state.looking() == Some(id)) {
        return;
    }
    let ticket = state.ticket();
    state.looking = Some((ticket, id));
    let looked = folder.clone();
    Tab::work(
        cx,
        move || scan(&looked),
        move |tab, found, cx| {
            if tab.ui.repos.looking.map(|(ticket, _)| ticket) != Some(ticket) {
                return;
            }
            tab.ui.repos.looking = None;
            tab.ui.repos.stamps.insert(id, stamp);
            let mut moved = (0, 0);
            Memory::update(cx, |memory| {
                moved = collections::refreshed(&mut memory.collections, id, &folder, &found, Path::exists);
            });
            if why == Look::Asked {
                let name = settings::memory(cx)
                    .and_then(|memory| collections::find(&memory.collections, id))
                    .map(|collection| collection.name.clone())
                    .unwrap_or_default();
                let title = match moved {
                    (0, 0) => format!("No new repositories in {}", collections::homely(&folder)),
                    (joined, 0) => format!("{} joined {name}", repositories(joined)),
                    (0, left) => format!("{} left {name}", repositories(left)),
                    (joined, left) => format!("{} joined and {} left {name}", repositories(joined), repositories(left)),
                };
                tab.ui.notices.show(Notice::new(Tone::Info, title, ""));
            }
            cx.notify();
        },
    );
}

fn start_scan(tab: &mut Tab, folder: PathBuf, cx: &mut Context<Tab>) {
    let ticket = tab.ui.repos.ticket();
    tab.ui.repos.scanning = Some(ticket);
    let looked = folder.clone();
    Tab::work(
        cx,
        move || scan(&looked),
        move |tab, found, cx| {
            if tab.ui.repos.scanning != Some(ticket) {
                return;
            }
            let state = &mut tab.ui.repos;
            state.scanning = None;
            state.scanned = Some(folder);
            state.found = found;
            cx.notify();
        },
    );
}

fn run(tab: &mut Tab, kind: Kind, cx: &mut Context<Tab>) {
    if matches!(kind, Kind::Pull | Kind::Push) && matches!(tab.ui.repos.page, Page::Collection(_)) {
        let paths = bulk_view::selected(&tab.ui, cx);
        bulk_view::pull_or_push(tab, kind, paths, cx);
        return;
    }
    let paths = ticked(&tab.ui, cx);
    if paths.is_empty() && !tab.ui.repos.running() {
        tab.refuse("Tick the repositories to fetch or pull first".to_owned(), cx);
        return;
    }
    run_paths(tab, kind, paths, true, cx);
}

fn run_paths(tab: &mut Tab, kind: Kind, paths: Vec<PathBuf>, selected: bool, cx: &mut Context<Tab>) {
    if tab.ui.repos.running() {
        tab.refuse(BUSY.to_owned(), cx);
        return;
    }
    if paths.is_empty() || tab.ui.repos.preview.is_some() || tab.ui.repos.signing.is_some() {
        return;
    }
    let ticket = tab.ui.repos.ticket();
    let show_report = selected && matches!(tab.ui.repos.page, Page::Collection(_));
    let commands = (kind == Kind::Fetch && show_report).then(|| bulk_view::fetch(&paths, cx));
    let mut batch = Batch::new(kind, paths, ticket);
    batch.bulk = commands;
    tab.ui.repos.batch = Some(batch);
    tab.ui.repos.report = show_report;
    tab.ui.repos.report_output = None;
    hold(tab, cx);
    for _ in 0..LIMIT {
        next(tab, cx);
    }
}

pub(crate) fn behind(tab: &mut Tab, cx: &mut Context<Tab>) {
    activity::hide(tab);
    features_view::hide(tab);
    overview::watch_feature(None, BTreeMap::new(), cx);
    tab.ui.repos.hovering = false;
    hold(tab, cx);
}

fn hold(tab: &mut Tab, cx: &mut Context<Tab>) {
    let state = &tab.ui.repos;
    let holding = state.hovering || state.running() || state.report && state.batch.is_some();
    match (holding, state.held.is_some()) {
        (true, false) => tab.ui.repos.held = Some(table::snapshot(&table::ranked(&tab.ui, cx))),
        (false, true) => tab.ui.repos.held = None,
        _ => {}
    }
}

fn settle_later(tab: &mut Tab, cx: &mut Context<Tab>) {
    tab.ui.repos.since = Some(Instant::now());
    cx.spawn(async move |tab, cx| {
        cx.background_executor().timer(table::SETTLE).await;
        let _ = tab.update(cx, |_, cx| cx.notify());
    })
    .detach();
}

fn next(tab: &mut Tab, cx: &mut Context<Tab>) {
    let prune = settings::settings(cx).prune_on_fetch;
    let Some(batch) = tab.ui.repos.batch.as_mut() else { return };
    let (kind, ticket) = (batch.kind, batch.ticket);
    let Some(path) = batch.take_next() else { return };
    if let Some(candidate) = batch.bulk.as_ref().and_then(|run| run.candidates.get(&path)).cloned() {
        bulk_view::execute(tab, path, ticket, candidate, cx);
        return;
    }
    let working = path.clone();
    Tab::work(
        cx,
        move || work(kind, &working, prune),
        move |tab, result, cx| {
            if kind == Kind::Fetch {
                overview::report_fetch(&path, result.as_ref().map(|_| ()).map_err(Clone::clone), cx);
            }
            let Some(batch) = tab.ui.repos.batch.as_mut().filter(|batch| batch.ticket == ticket) else { return };
            batch.finish(&path, result);
            finish_turn(tab, &path, cx);
        },
    );
}

fn finish_turn(tab: &mut Tab, path: &Path, cx: &mut Context<Tab>) {
    features_view::changed(tab, path, cx);
    overview::refresh(path, cx);
    let Some(batch) = tab.ui.repos.batch.as_mut() else { return };
    if batch.finished() {
        batch.finished_at = Some(view::now());
        bulk_view::finish_session(tab, cx);
        announce(tab, cx);
        hold(tab, cx);
    } else {
        next(tab, cx);
    }
    cx.notify();
}

pub(crate) fn close_refusal(ui: &Ui) -> Option<String> {
    if ui.repos.signing.is_some() {
        return Some("Finish or cancel the sign-in before closing the Overview".to_owned());
    }
    if let Some(running) = ui.jobs.refusal() {
        return Some(format!("{running}. Cancel it or let it finish before closing the Overview."));
    }
    (!ui.jobs.idle_but_background()).then(|| "Wait for the current operation to finish".to_owned())
}

fn add_unlocked(keys: Vec<PathBuf>, agent: Option<&Path>, keychain: bool, add: impl Fn(&Path, Option<&Path>, bool) -> Result<(), String>) -> (Vec<PathBuf>, Vec<String>) {
    let mut added = Vec::new();
    let mut details = Vec::new();
    for key in keys {
        let name = key.file_name().unwrap_or(key.as_os_str()).to_string_lossy();
        let detail = match agent {
            Some(agent) => match add(&key, Some(agent), keychain) {
                Ok(()) => {
                    let detail = crate::keys::unlocked(&name, keychain);
                    added.push(key);
                    detail
                }
                Err(error) => format!("{name} could not be added to the SSH agent, so background fetches will need its passphrase again. {error}"),
            },
            None => format!("No SSH agent is running, so {name} was not added to one, and background fetches will need its passphrase again."),
        };
        details.push(detail);
    }
    (added, details)
}

pub(crate) fn sign_in_blocked(ui: &Ui, cx: &App) -> Option<String> {
    if ui.repos.running() {
        return Some(BUSY.to_owned());
    }
    if ui.repos.signing.is_some() || overview::signing(cx) {
        return Some("Wait for the sign-in under way to finish".to_owned());
    }
    ui.jobs.refusal()
}

fn sign_in(tab: &mut Tab, path: PathBuf, cx: &mut Context<Tab>) {
    if let Some(reason) = sign_in_blocked(&tab.ui, cx) {
        tab.refuse(reason, cx);
        return;
    }
    let (repo, common, asked) = match overview::begin_sign_in(&path, cx) {
        Ok(started) => started,
        Err(reason) => {
            tab.refuse(reason, cx);
            return;
        }
    };
    let name = display_name(&path, cx).unwrap_or_else(|| folder_name(&path));
    let link = crate::jobs::Link::interactive();
    if let Some(session) = link.session() {
        session.keep_by_default();
        session.remember_passphrases_from(repo.root.clone());
    }
    let progress = format!("Fetching {name}…");
    let spinner = tab.ui.notices.progress(progress.clone());
    let id = tab.ui.jobs.start_network(crate::jobs::Spec::fetch(None), &progress, link.clone(), Some(spinner));
    tab.ui.repos.signing = Some(path.clone());
    crate::jobs::tick(&mut tab.ui, Instant::now());
    crate::jobs::watch(tab, cx);
    let prune = settings::settings(cx).prune_on_fetch;
    let work = move || {
        link.enter(|| {
            let (setup, result) = overview::fetch::by_hand(&repo, prune);
            let declined = link.declined();
            let (added, details) = match (&result, link.session()) {
                (Ok(_), Some(session)) if !declined => {
                    let keys = session.unlocked();
                    session.reuse_unlocked();
                    let places = crate::keys::Places::here();
                    add_unlocked(keys, places.agent.as_deref(), places.keychain, crate::keys::add_to_agent)
                }
                _ => (Vec::new(), Vec::new()),
            };
            (setup, result, declined, added, details)
        })
    };
    Tab::work(cx, work, move |tab, (setup, result, declined, added, details), cx| {
        tab.ui.repos.signing = None;
        let ended = tab.ui.jobs.end_network(id);
        crate::askpass::poll(tab, cx);
        let stopped = declined || ended.as_ref().is_none_or(|job| job.link.cancelled());
        let notice = match &result {
            _ if stopped => Notice::new(Tone::Info, "Sign-in cancelled", format!("{name} was not fetched.")),
            Ok(fetched) => {
                let detail: Vec<String> = std::iter::once(fetched.clone()).chain(details).filter(|line| !line.trim().is_empty()).collect();
                Notice::new(Tone::Success, format!("Signed in and fetched {name}"), detail.join(" "))
            }
            Err(trouble) => Notice::new(Tone::Error, format!("Fetching {name} failed"), trouble.sentence()),
        };
        tab.ui.notices.finish(spinner, notice);
        let result = (!stopped).then(|| result.map(|_| ()));
        overview::end_sign_in(&common, setup, result, asked.as_ref(), &added, cx);
        cx.notify();
    });
    cx.notify();
}

fn announce(tab: &mut Tab, cx: &mut Context<Tab>) {
    let Some(batch) = tab.ui.repos.batch.as_ref() else { return };
    let paths: Vec<PathBuf> = batch.rows.iter().map(|(path, _)| path.clone()).collect();
    let shown = names(&paths, cx);
    let notice = summary(batch, |path| {
        paths.iter().position(|row| row == path).and_then(|at| shown.get(at).cloned()).unwrap_or_else(|| folder_name(path))
    });
    let notice = notice.offer("Show report", view::Action::Repos(Action::Report(true)));
    tab.ui.notices.show(notice);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Ink {
    Quiet,
    Plain,
    Busy,
    Good,
    Warn,
    Bad,
    Changed,
}

fn step_text(kind: Kind, step: &Step) -> (String, Ink, Option<String>) {
    match step {
        Step::Waiting => ("Waiting".to_owned(), Ink::Quiet, None),
        Step::Running => (format!("{}…", kind.doing()), Ink::Busy, None),
        Step::Done(Ok(detail)) => (kind.done().to_owned(), Ink::Good, Some(detail.clone())),
        Step::Done(Err(error)) => ("Failed".to_owned(), Ink::Bad, Some(error.clone())),
        Step::Skipped => ("Not started".to_owned(), Ink::Quiet, None),
        Step::SkippedWith(reason) => ("Skipped".to_owned(), Ink::Warn, Some(reason.clone())),
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Live {
    pub(crate) state: Option<(String, Ink)>,
    pub(crate) branch: (String, Ink),
    pub(crate) sync: Option<(String, Ink)>,
    pub(crate) changes: Option<(String, Ink)>,
    pub(crate) detail: Vec<String>,
}

pub(crate) fn tracking(summary: &overview::Summary, entry: Option<&overview::fetch::Fetched>, now: i64) -> String {
    let line = summary.tracking();
    let remote = summary.upstream.is_some() && !matches!(summary.place, overview::Place::Unborn(_));
    match overview::fetch::as_of(entry, now).filter(|_| remote) {
        Some(as_of) => format!("{line}, {as_of}"),
        None => line,
    }
}

pub(crate) fn live(row: &Listed, record: Option<&overview::Record>, step: Option<(Kind, &Step)>, now: i64) -> Live {
    let mut live = Live { state: None, branch: ("Checking…".to_owned(), Ink::Quiet), sync: None, changes: None, detail: Vec::new() };
    let entry = record.and_then(|record| record.fetch.as_deref());
    match record.and_then(|record| record.state.as_ref()) {
        _ if row.missing => live.branch = ("No longer there".to_owned(), Ink::Quiet),
        Some(overview::State::Missing) => live.branch = ("No longer there".to_owned(), Ink::Quiet),
        Some(overview::State::Unanswered) => {
            live.branch = ("Not answering".to_owned(), Ink::Warn);
            live.detail.push(format!("Git did not answer within {} seconds, so the check was stopped.", overview::DEADLINE.as_secs()));
        }
        Some(overview::State::Unopenable(error)) => {
            live.branch = ("Not a repository".to_owned(), Ink::Bad);
            live.detail.push(error.clone());
        }
        Some(overview::State::Failed(error)) => {
            live.branch = ("Status failed".to_owned(), Ink::Bad);
            live.detail.push(error.clone());
        }
        Some(overview::State::Ready(summary)) => {
            live.state = summary.operation.as_ref().map(|operation| (operation.title(), Ink::Warn));
            live.branch = (summary.branch(), Ink::Plain);
            let ink = match summary.sync {
                _ if summary.gone() => Ink::Warn,
                Some((ahead, behind)) if ahead + behind > 0 => Ink::Plain,
                _ => Ink::Quiet,
            };
            live.sync = Some((summary.sync(), ink));
            if summary.sync == Some((0, 0)) && overview::fetch::unfetched(entry) {
                live.sync = Some(("Unknown".to_owned(), Ink::Warn));
            }
            let ink = match summary.changes {
                changes if changes.conflicted > 0 => Ink::Bad,
                changes if changes.paths == 0 => Ink::Quiet,
                _ => Ink::Changed,
            };
            live.changes = Some((summary.changed(), ink));
            live.detail = summary.detail(now);
            let plain = summary.tracking();
            if let Some(line) = live.detail.iter_mut().find(|line| **line == plain) {
                *line = tracking(summary, entry, now);
            }
        }
        None => {}
    }
    if row.missing || matches!(record.and_then(|record| record.state.as_ref()), Some(overview::State::Missing)) {
        live.detail.insert(0, GONE.to_owned());
    } else if let Some(entry) = entry {
        if entry.at.is_some() || entry.trouble.is_none() {
            live.detail.push(crate::autofetch::last_fetched(entry.at, now));
        }
        live.detail.extend(entry.trouble.as_ref().map(overview::fetch::Trouble::sentence));
    } else if let Some(fetched) = record.and_then(|record| record.fetched) {
        live.detail.push(crate::autofetch::last_fetched(Some(fetched), now));
    }
    if row.open {
        live.detail.push("Open in a tab".to_owned());
    }
    if let Some((kind, step)) = step {
        let (text, ink, detail) = step_text(kind, step);
        let pending = matches!(step, Step::Waiting | Step::Running);
        if pending || live.state.is_none() {
            live.state = Some((text, ink));
        }
        live.detail.extend(detail.map(|detail| detail.trim().to_owned()).filter(|detail| !detail.is_empty()));
    }
    live
}

fn heading(section: &Section, projects: Option<&Path>) -> String {
    match section {
        Section::Collection(name) => name.clone(),
        Section::Favourites => "Favourites".to_owned(),
        Section::Recent => "Recent".to_owned(),
        Section::Projects => match projects {
            Some(folder) => format!("In {}", folder_name(folder)),
            None => "In the projects folder".to_owned(),
        },
    }
}

pub(crate) fn capped(name: &str) -> String {
    match name.char_indices().nth(PICKER) {
        Some((end, _)) => format!("{}…", name[..end].trim_end()),
        None => name.to_owned(),
    }
}

fn counted(verb: &str, count: usize) -> String {
    match count {
        0 => verb.to_owned(),
        count => format!("{verb} {count}"),
    }
}

pub(crate) fn toolbar<T: Desk>(bar: Div, app: &T, cx: &mut Context<T>) -> Div {
    let ui = app.ui();
    let state = &ui.repos;
    let named = label(ui, cx);
    let picker = kit::btn("overview-picker", capped(&named))
        .ghost()
        .icon("grid")
        .trailing("chevron-down")
        .tip(format!("{named}\nShow a collection or the Library"))
        .menu(|at| view::Action::Menu(Some(view::Menu::Object { target: Target::Picker, at })), cx);
    if state.page == Page::New {
        return bar.child(view::held(picker));
    }
    let picked = ticked(ui, cx).len();
    let collection = matches!(state.page, Page::Collection(_));
    let selected = if collection { bulk_view::selected(ui, cx) } else { Vec::new() };
    let pull = if collection { bulk_view::count(Kind::Pull, &selected, cx) } else { picked };
    let push = if collection { bulk_view::count(Kind::Push, &selected, cx) } else { 0 };
    let views = kit::segmented()
        .child(kit::segment("overview-repositories", "Repositories", Some("list"), state.segment == Segment::Repositories,
            view::Action::Repos(Action::Segment(Segment::Repositories)), cx))
        .when(collection, |views| views
            .child(kit::segment("overview-features", "Features", Some("branch"), state.segment == Segment::Features,
                view::Action::Repos(Action::Segment(Segment::Features)), cx))
            .child(kit::segment("overview-activity", "Activity", None, state.segment == Segment::Activity,
                view::Action::Repos(Action::Segment(Segment::Activity)), cx)));
    let progress = state.batch.as_ref().filter(|batch| !batch.finished()).map(|batch| {
        let done = batch.rows.iter().filter(|(_, step)| matches!(step, Step::Done(_))).count();
        format!("{} {} of {}…", batch.kind.doing(), done + batch.running.min(1), batch.rows.len())
    });
    let toggle = (state.segment == Segment::Repositories && !state.drawn().sidebar).then(|| {
        let tip = if state.overlay { "Hide the sidebar" } else { "Show the sidebar with the filter, the Show filters and the collections" };
        view::held(kit::icon_btn("overview-sidebar-toggle", "list", tip, view::Action::Repos(Action::Overlay(!state.overlay)), cx))
    });
    let bar = bar
        .children(toggle)
        .child(view::held(picker))
        .child(div().w(px(1.)).h(px(18.)).mx_1().flex_shrink_0().bg(rgb(palette().line_strong)))
        .child(view::held(views));
    let bar = match progress {
        Some(progress) => bar
            .child(div().flex_1().min_w_0().flex().justify_end().child(kit::fit(progress).size(TEXT_SMALL).color(palette().text_3)))
            .child(view::held(kit::btn("repos-stop", "Stop").small().on(view::Action::Repos(Action::Stop), cx))),
        None if state.preview.is_some() => bar
            .child(div().flex_1().min_w_0().flex().justify_end()
                .child(kit::fit("Checking repositories…").size(TEXT_SMALL).color(palette().text_3))),
        None => bar.child(kit::grow()),
    };
    let bar = bar.child(view::held(
        kit::btn("repos-refresh", "Refresh")
            .ghost()
            .icon("fetch")
            .hint("⌘R")
            .tip(if state.segment == Segment::Activity { "Read the default branches again." } else { "Check the shown repositories again, including files edited since the last check." })
            .on(view::Action::Repos(Action::Refresh), cx),
    ));
    if state.running() || state.preview.is_some() || state.segment != Segment::Repositories {
        return bar;
    }
    bar.child(view::held(
        kit::btn("repos-fetch", counted("Fetch", picked))
            .icon("fetch")
            .small()
            .enabled(picked > 0)
            .tip(format!("Fetch the ticked repositories from every remote, at most {LIMIT} at a time."))
            .on(view::Action::Repos(Action::Run(Kind::Fetch)), cx),
    ))
    .child(view::held(
        kit::btn("repos-pull", counted("Pull", pull))
            .icon("arrow-down")
            .small()
            .enabled(pull > 0)
            .tip("Review and fast-forward the selected branches from their upstreams.")
            .on(view::Action::Repos(Action::Run(Kind::Pull)), cx),
    ))
    .when(collection, |bar| bar
        .child(view::held(
            kit::btn("repos-push", counted("Push", push))
                .icon("arrow-up")
                .small()
                .enabled(push > 0)
                .tip("Review and push the selected branches that are ahead of their upstreams.")
                .on(view::Action::Repos(Action::Run(Kind::Push)), cx),
        ))
        .child(view::held(
            kit::btn("repos-switch", "Switch branch…")
                .icon("branch")
                .small()
                .enabled(!selected.is_empty())
                .tip("Choose a branch and check which repositories can switch to it.")
                .on(view::Action::Repos(Action::Switch(Vec::new())), cx),
        ))
    )
}

pub(crate) fn page<T: Desk>(app: &T, window: &Window, cx: &mut Context<T>) -> Div {
    let width = crate::theme::unzoomed(window.viewport_size().width);
    match app.ui().repos.segment {
        Segment::Repositories => table::page(app, width, window, cx),
        Segment::Features => features_view::page(app, width, cx),
        Segment::Activity => activity::page(app, width, cx),
    }
}

fn side_label(text: &'static str) -> Div {
    div().px_3().pt_3().pb_1().child(kit::label(text))
}

fn side_row<T: Desk>(
    id: impl Into<gpui::ElementId>,
    icon: &'static str,
    name: String,
    count: Option<String>,
    selected: bool,
    indent: bool,
    action: view::Action,
    cx: &Context<T>,
) -> gpui::Stateful<Div> {
    let row = kit::row(id, selected)
        .h(px(28.))
        .pl(px(if indent { 24. } else { 10. }))
        .pr_2()
        .gap_2()
        .child(kit::icon(icon).size(px(13.)).text_color(rgb(if selected { palette().accent } else { palette().text_3 })))
        .child(div().flex_1().min_w_0().flex().child(kit::fit(name).size(TEXT_SMALL).color(palette().text).grow()))
        .children(count.map(|count| div().flex_shrink_0().text_size(px(TEXT_TINY)).text_color(rgb(palette().text_3)).child(count)));
    kit::pressable(row, action, cx)
}

fn projects_row<T: Desk>(projects: Option<&Path>, state: &State, cx: &Context<T>) -> Div {
    match projects {
        Some(folder) => {
            let found = if state.scanning() { "Looking for repositories…".to_owned() } else { format!("{} found", repositories(state.found.len())) };
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(kit::icon("folder").text_color(rgb(palette().accent)))
                .child(div().flex_shrink_1().max_w(px(300.)).min_w(px(60.)).flex().child(kit::fit(folder.display().to_string()).cut(kit::Cut::Start)))
                .child(
                    div()
                        .id("repos-found")
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .tooltip(kit::tip(format!("FastKraken looks up to {DEPTH} folders deep and skips hidden folders.")))
                        .child(kit::fit(found).size(TEXT_SMALL).color(palette().text_3).grow()),
                )
                .child(kit::btn("repos-rescan", "Look again").ghost().small().enabled(!state.scanning()).on(view::Action::Repos(Action::Rescan), cx))
                .child(kit::btn("repos-projects", "Change…").ghost().small().on(view::Action::Repos(Action::ChooseProjects), cx))
                .child(
                    kit::btn("repos-forget", "Forget")
                        .ghost()
                        .small()
                        .tip("Stop listing the repositories in this folder. Nothing on disk changes.")
                        .on(view::Action::Repos(Action::ForgetProjects), cx),
                )
        }
        None => div()
            .flex()
            .items_center()
            .gap_2()
            .child(kit::muted("Choose a projects folder to list every repository in it, up to three folders deep."))
            .child(kit::grow())
            .child(kit::btn("repos-projects", "Choose projects folder…").icon("folder").small().on(view::Action::Repos(Action::ChooseProjects), cx)),
    }
}

pub(crate) fn suggestions(projects: &Path, found: &[PathBuf], linked: &[PathBuf]) -> Vec<(PathBuf, usize)> {
    let mut folders: Vec<(PathBuf, usize)> = Vec::new();
    for path in found {
        let Some(parent) = path.parent().filter(|parent| *parent != projects && parent.starts_with(projects)) else { continue };
        match folders.iter_mut().find(|(known, _)| known == parent) {
            Some((_, count)) => *count += 1,
            None => folders.push((parent.to_owned(), 1)),
        }
    }
    folders.retain(|(folder, count)| *count >= 3 && !linked.contains(folder));
    for (folder, count) in &mut folders {
        *count = found.iter().filter(|path| path.starts_with(&*folder)).count();
    }
    folders.sort();
    folders.truncate(SUGGESTED);
    folders
}

pub(crate) struct Offer {
    pub(crate) id: &'static str,
    pub(crate) label: String,
    pub(crate) icon: &'static str,
    pub(crate) tip: &'static str,
    pub(crate) enabled: bool,
    pub(crate) action: view::Action,
}

pub(crate) fn offers(cx: &App) -> Vec<Offer> {
    let open = tabs::open_roots(cx).len();
    let room = settings::memory(cx).is_none_or(|memory| memory.collections.len() < COLLECTIONS);
    vec![
        Offer {
            id: "overview-add-folder",
            label: "Add a folder…".to_owned(),
            icon: "folder",
            tip: "Make a collection of the repositories in a folder. Ones cloned there later join it.",
            enabled: room,
            action: view::Action::Collections(collections::Action::FromFolder),
        },
        Offer {
            id: "overview-choose",
            label: "Choose repositories…".to_owned(),
            icon: "list",
            tip: "Tick repositories in the Library, then choose Add to collection.",
            enabled: true,
            action: view::Action::Repos(Action::Show(Page::Library(None))),
        },
        Offer {
            id: "overview-use-tabs",
            label: format!("Use open tabs ({open})"),
            icon: "plus",
            tip: if open > 0 { "Make a collection of the repositories open in tabs." } else { "Open a repository in a tab first." },
            enabled: room && open > 0,
            action: view::Action::Collections(collections::Action::FromTabs),
        },
    ]
}

pub(crate) fn suggested(ui: &Ui, cx: &App) -> Option<Vec<(PathBuf, usize, Offer)>> {
    let memory = settings::memory(cx)?;
    let projects = memory.projects()?;
    if ui.repos.scanning() {
        return None;
    }
    let room = memory.collections.len() < COLLECTIONS;
    let linked: Vec<PathBuf> = memory.collections.iter().filter_map(Collection::folder).collect();
    let found = suggestions(&projects, &ui.repos.found, &linked);
    Some(
        found
            .into_iter()
            .map(|(path, count)| {
                let add = Offer {
                    id: "overview-suggest-add",
                    label: "Add".to_owned(),
                    icon: "plus",
                    tip: "Make a collection linked to this folder. Repositories cloned there later join it.",
                    enabled: room,
                    action: view::Action::Collections(collections::Action::FolderChosen(path.clone())),
                };
                (path, count, add)
            })
            .collect(),
    )
}

fn start_page<T: Desk>(app: &T, cx: &mut Context<T>) -> Div {
    let ui = app.ui();
    let mut buttons = div().flex().flex_wrap().gap_2();
    for (index, offer) in offers(cx).into_iter().enumerate() {
        let button = kit::btn(offer.id, offer.label).icon(offer.icon).enabled(offer.enabled).tip(offer.tip);
        let button = if index == 0 { button.primary() } else { button };
        buttons = buttons.child(button.on(offer.action, cx));
    }
    let projects = settings::memory(cx).and_then(Memory::projects);
    let suggested = match (&projects, suggested(ui, cx)) {
        (Some(folder), None) => div().child(kit::muted(format!("Looking for repositories in {}…", folder_name(folder)))),
        (Some(folder), Some(found)) => {
            let homely = Some(collections::homely(folder)).filter(|homely| homely.chars().count() <= 40).unwrap_or_else(|| folder_name(folder));
            let mut list = div().flex().flex_col().gap_1().child(kit::label(format!("Folders in {homely} with several repositories")));
            if found.is_empty() {
                list = list.child(kit::muted(format!("No folder in {homely} holds three or more repositories yet.")));
            }
            for (index, (path, count, add)) in found.into_iter().enumerate() {
                let tip = format!("{}: {}", collections::homely(&path), add.tip);
                list = list.child(
                    div()
                        .id(("overview-suggested", index))
                        .h(px(ROW))
                        .px_2()
                        .flex()
                        .items_center()
                        .gap_2()
                        .rounded(px(RADIUS))
                        .border_1()
                        .border_color(rgb(palette().line))
                        .bg(rgb(palette().panel))
                        .tooltip(kit::tip(tip))
                        .child(kit::icon("folder").size(px(13.)).text_color(rgb(palette().accent)))
                        .child(div().flex_1().min_w_0().flex().child(kit::fit(folder_name(&path)).weight(FontWeight::MEDIUM).grow()))
                        .child(kit::muted(repositories(count)))
                        .child(kit::btn((add.id, index), add.label).small().icon(add.icon).enabled(add.enabled).on(add.action, cx)),
                );
            }
            list
        }
        (None, _) => div()
            .flex()
            .items_center()
            .gap_2()
            .child(kit::muted("Choose a projects folder to see the folders in it that hold several repositories."))
            .child(kit::grow())
            .child(kit::btn("overview-projects", "Choose projects folder…").ghost().small().icon("folder").on(view::Action::Repos(Action::ChooseProjects), cx)),
    };
    let column = div()
        .w_full()
        .max_w(px(600.))
        .flex()
        .flex_col()
        .gap_3()
        .child(kit::icon("grid").size(px(28.)).text_color(rgb(palette().text_3)))
        .child(div().text_size(px(22.)).font_weight(FontWeight::SEMIBOLD).child("Watch the repositories you work on together"))
        .child(div().text_color(rgb(palette().text_2)).child(
            "A collection keeps a set of repositories in view: the branch each is on, how far it is ahead or behind, and what has changed, kept up to date while the Overview is open.",
        ))
        .child(buttons)
        .child(div().mt_3().child(suggested));
    div().flex_1().min_w_0().min_h_0().flex().flex_col().items_center().pt(px(64.)).px_6().child(column)
}

pub(crate) fn key(tab: &mut Tab, action: crate::navigate::Action, window: &mut Window, cx: &mut Context<Tab>) {
    if tab.ui.repos.segment == Segment::Features {
        features_view::key(tab, action, window, cx);
        return;
    }
    if tab.ui.repos.segment == Segment::Activity {
        if action == crate::navigate::Action::Choose {
            activity::dispatch(tab, activity::Action::OpenFocused, cx);
        }
        return;
    }
    use crate::navigate::{Action as Nav, Move};
    if peek::showing(&tab.ui) {
        peek::key(tab, action, window, cx);
        return;
    }
    if action == Nav::Choose {
        dispatch(tab, Action::OpenFocused, window, cx);
        return;
    }
    if tab.ui.repos.segment != Segment::Repositories {
        return;
    }
    let shown = table::shown(&tab.ui, cx);
    let order: Vec<(PathBuf, bool)> = shown.lines.iter().filter_map(table::Line::row).map(|row| (row.row.path.clone(), row.row.missing)).collect();
    let current = tab.ui.repos.focus.as_ref().and_then(|focus| order.iter().position(|(path, _)| path == focus));
    let (step, extend) = match action {
        Nav::Parent => (Move::By(1), true),
        Nav::Child => (Move::By(-1), true),
        other => match crate::navigate::how(other, 10) {
            Some(step) => (step, false),
            None => return,
        },
    };
    let Some(at) = crate::navigate::moved(current, order.len(), step) else { return };
    let target = order[at].0.clone();
    let state = &mut tab.ui.repos;
    if extend {
        let anchor = state.anchor.clone().or_else(|| state.focus.clone()).unwrap_or_else(|| target.clone());
        let from = order.iter().position(|(path, _)| *path == anchor).unwrap_or(at);
        state.anchor = Some(anchor);
        let (low, high) = (from.min(at), from.max(at));
        state.picked.extend(order[low..=high].iter().filter(|(_, missing)| !missing).map(|(path, _)| path.clone()));
    } else {
        state.anchor = None;
    }
    state.focus = Some(target.clone());
    table::scroll_to(&tab.ui, &shown.lines, &target);
    panel::follow(tab, cx);
    cx.notify();
}

fn commit_graph_candidate(path: &Path, cx: &App) -> Option<[(u64, u64); 3]> {
    let model = overview::shared(cx)?;
    let record = model.read(cx).cache().record(path)?;
    let repo = record.repository()?;
    record.offer_commit_graph().then(|| repo.opened_identity())
}

pub(crate) fn row_menu(ui: &Ui, path: &Path, cx: &App) -> Vec<crate::commands::Entry> {
    use crate::commands::Entry;
    let Some(memory) = settings::memory(cx).filter(|_| managing(ui)) else { return Vec::new() };
    let row = rows(ui, cx).into_iter().find(|row| row.path == path);
    let Some(row) = row else { return Vec::new() };
    let ticked = ticked(ui, cx);
    let many = ticked.len() > 1 && ticked.iter().any(|ticked| ticked == path);
    let chosen = if many { ticked.clone() } else { vec![path.to_owned()] };
    let entry = |id: &'static str, title: String, icon: Option<&'static str>, group: Group, action: Option<view::Action>, disabled: Option<String>| Entry {
        id,
        title,
        icon,
        group,
        shortcut: None,
        danger: false,
        action: if disabled.is_none() { action } else { None },
        disabled,
        children: Vec::new(),
        mark: None,
        check: None,
        note: None,
    };
    let gone = row.missing.then(|| GONE.to_owned());
    let busy = ui.repos.running().then(|| BUSY.to_owned());
    let act = |action| Some(view::Action::Repos(action));
    let mut entries = vec![entry("overview.row-open", "Open".to_owned(), Some("external"), Group::Repository, act(Action::OpenRepository(path.to_owned())), gone.clone())];
    if many {
        entries.push(entry("overview.row-open-ticked", format!("Open {} in tabs", ticked.len()), Some("external"), Group::Repository, act(Action::OpenTicked), None));
    }
    let what = |verb: &str| if many { format!("{verb} {}", repositories(chosen.len())) } else { verb.to_owned() };
    let (fetch, pull, push) = if many {
        (busy.clone(), busy.clone(), busy.clone())
    } else {
        let model = overview::shared(cx);
        let record = model.as_ref().and_then(|model| model.read(cx).cache().record(path));
        let [fetch, pull, push] = panel::offered(&ui.repos, record, row.missing);
        (fetch.blocked, pull.blocked, push.blocked)
    };
    let signing = overview::shared(cx).and_then(|model| model.read(cx).cache().fetched(path).is_some_and(overview::fetch::Fetched::needs_sign_in).then_some(()));
    if signing.is_some() && !many {
        entries.push(entry("overview.row-sign-in", "Sign in…".to_owned(), Some("lock"), Group::Sync, act(Action::SignIn(path.to_owned())), sign_in_blocked(ui, cx)));
    }
    entries.push(entry("overview.row-fetch", what("Fetch"), Some("fetch"), Group::Sync, act(Action::RunOn(Kind::Fetch, chosen.clone())), fetch));
    let collection = matches!(ui.repos.page, Page::Collection(_));
    let pull_action = if many && collection { Action::Review(Kind::Pull, chosen.clone()) } else { Action::RunOn(Kind::Pull, chosen.clone()) };
    entries.push(entry("overview.row-pull", if many && collection { format!("{}…", what("Pull")) } else { what("Pull") }, Some("arrow-down"), Group::Sync, act(pull_action), pull));
    if collection {
        let push_action = if many { Action::Review(Kind::Push, chosen.clone()) } else { Action::RunOn(Kind::Push, chosen.clone()) };
        entries.push(entry("overview.row-push", if many { format!("{}…", what("Push")) } else { what("Push") }, Some("arrow-up"), Group::Sync, act(push_action), push));
        entries.push(entry("overview.row-switch", "Switch branch…".to_owned(), Some("branch"), Group::Sync, act(Action::Switch(chosen)), busy.clone().or(gone.clone())));
    }
    entries.push(entry(
        "overview.row-copy-path",
        "Copy path".to_owned(),
        Some("copy"),
        Group::Changes,
        Some(view::Action::CopyText { text: path.display().to_string(), what: "Path" }),
        None,
    ));
    entries.push(entry("overview.row-reveal", "Show in Finder".to_owned(), Some("folder"), Group::Changes, act(Action::Reveal(path.to_owned())), gone));
    let (title, icon) = if row.favourite { ("Remove from favourites", "star-filled") } else { ("Add to favourites", "star") };
    entries.push(entry("overview.row-favourite", title.to_owned(), Some(icon), Group::Manage, act(Action::Favourite(path.to_owned(), !row.favourite)), None));
    entries.push(entry("overview.row-display-name", "Set display name…".to_owned(), Some("pencil"), Group::Manage, act(Action::Rename(path.to_owned())), None));
    if !many && !row.missing && commit_graph_candidate(path, cx).is_some() {
        entries.push(entry("overview.row-commit-graph", "Write commit graph…".to_owned(), Some("list-tree"), Group::Manage, act(Action::CommitGraph(path.to_owned())), busy));
    }
    let collection = shown_collection(ui, memory);
    if let Some(collection) = collection {
        let kept = collection.keeps(path);
        let title = if kept { "Stop keeping at top" } else { "Keep at top" };
        entries.push(entry("overview.row-keep", title.to_owned(), Some("pin"), Group::Manage, act(Action::Keep(path.to_owned(), !kept)), None));
    }
    let attention = overview::shared(cx).and_then(|model| model.read(cx).cache().record(path).map(|record| record.attention.clone()));
    let quiet = attention.as_ref().and_then(overview::Attention::condition).is_none_or(|condition| condition.section() == overview::Section::Quiet);
    match attention.as_ref().is_some_and(|attention| attention.muted()) {
        true => entries.push(entry("overview.row-mute", "Unmute".to_owned(), Some("eye"), Group::Manage, act(Action::Mute(path.to_owned(), false)), None)),
        false if !quiet => entries.push(entry("overview.row-mute", "Mute until it changes".to_owned(), Some("eye-off"), Group::Manage, act(Action::Mute(path.to_owned(), true)), None)),
        false => {}
    }
    let name = row.name.clone();
    let children: Vec<Entry> = memory
        .collections
        .iter()
        .map(|other| {
            let disabled = if other.contains(path) {
                Some(format!("{name} is already in {}", other.name))
            } else if other.full() {
                Some(format!("{} already holds {} repositories, the most a collection can", other.name, collections::MEMBERS))
            } else {
                None
            };
            entry("overview.row-add-to", other.name.clone(), None, Group::Manage, Some(view::Action::Collections(collections::Action::AddPath(other.id, path.to_owned()))), disabled)
        })
        .collect();
    if !children.is_empty() {
        let mut add = entry("overview.row-add", "Add to collection".to_owned(), Some("plus"), Group::Manage, None, None);
        add.children = children;
        entries.push(add);
    }
    if let Some(collection) = collection {
        entries.push(entry(
            "overview.row-remove",
            format!("Remove from {}", collection.name),
            Some("minus"),
            Group::Manage,
            Some(view::Action::Collections(collections::Action::Remove(collection.id, path.to_owned()))),
            None,
        ));
    }
    entries
}

struct Chip {
    id: u64,
    name: String,
    count: usize,
    folder: Option<PathBuf>,
}

impl Chip {
    fn of(collection: &Collection) -> Self {
        Self { id: collection.id, name: collection.name.clone(), count: collection.paths.len(), folder: collection.folder() }
    }
}

fn collection_row<T: Desk>(collection: &Collection, looking: bool, cx: &Context<T>) -> Div {
    let id = collection.id;
    let act = |action| view::Action::Collections(action);
    let (icon, said, tip) = match collection.folder() {
        Some(folder) => (
            "folder",
            collections::homely(&folder),
            "Linked to this folder: repositories within three folders of it join the collection, and so do ones cloned there later.".to_owned(),
        ),
        None => ("list", "Not linked to a folder".to_owned(), "Its repositories were chosen one by one.".to_owned()),
    };
    let count = match collection.hidden.len() {
        _ if looking => "Looking for new repositories…".to_owned(),
        0 => repositories(collection.paths.len()),
        1 => format!("{}; 1 you removed stays out", repositories(collection.paths.len())),
        kept_out => format!("{}; {kept_out} you removed stay out", repositories(collection.paths.len())),
    };
    let linked = collection.folder.is_some();
    div()
        .flex()
        .items_center()
        .gap_2()
        .child(kit::icon(icon).text_color(rgb(palette().accent)))
        .child(
            div()
                .id("repos-collection-folder")
                .flex_shrink_1()
                .max_w(px(300.))
                .min_w(px(60.))
                .flex()
                .tooltip(kit::tip(tip))
                .child(kit::fit(said).cut(kit::Cut::Start)),
        )
        .child(div().flex_1().min_w_0().flex().child(kit::fit(count).size(TEXT_SMALL).color(palette().text_3).grow()))
        .when(linked, |d| {
            d.child(
                kit::btn("repos-collection-look", "Look again")
                    .ghost()
                    .small()
                    .enabled(!looking)
                    .tip("Look for repositories cloned into the folder since the last look.")
                    .on(act(collections::Action::Look(id)), cx),
            )
            .child(
                kit::btn("repos-collection-unlink", "Unlink folder")
                    .ghost()
                    .small()
                    .tip("Stop following the folder. The repositories in the collection stay.")
                    .on(act(collections::Action::Unlink(id)), cx),
            )
        })
        .when(!linked, |d| {
            d.child(
                kit::btn("repos-collection-link", "Link to folder…")
                    .ghost()
                    .small()
                    .tip("Follow a folder: its repositories join now, and ones cloned there later join too.")
                    .on(act(collections::Action::Link(id)), cx),
            )
        })
        .child(kit::btn("repos-collection-rename", "Rename…").ghost().small().on(act(collections::Action::Rename(id)), cx))
        .child(
            kit::btn("repos-collection-delete", "Delete")
                .ghost()
                .small()
                .tip("Delete the collection. The repositories in it are untouched.")
                .on(act(collections::Action::Delete(id)), cx),
        )
}

pub(crate) fn star<T: Desk>(id: impl Into<gpui::ElementId>, favourite: bool, action: view::Action, cx: &Context<T>) -> gpui::Stateful<Div> {
    let (name, tip, ink) = match favourite {
        true => ("star-filled", "Remove from favourites", palette().accent),
        false => ("star", "Add to favourites", palette().text_3),
    };
    div()
        .id(id)
        .size(px(TARGET))
        .flex()
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .rounded(px(5.))
        .cursor_pointer()
        .hover(|s| s.bg(rgb(palette().hover)))
        .tooltip(kit::tip(tip))
        .child(kit::icon(name).text_color(rgb(ink)))
        .on_click(cx.listener(move |app, _, w, cx| {
            cx.stop_propagation();
            app.dispatch(action.clone(), w, cx)
        }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::repository::tests::Fixture;

    #[test]
    fn keys_unlocked_while_signing_in_are_added_to_the_agent_and_the_notice_says_so() {
        let added = std::cell::RefCell::new(Vec::new());
        let add = |key: &Path, agent: Option<&Path>, keychain: bool| {
            added.borrow_mut().push((key.to_owned(), agent.map(Path::to_owned), keychain));
            Ok(())
        };
        let agent = Path::new("/tmp/agent.sock");
        let key = vec![PathBuf::from("/k/id_trail")];
        assert_eq!(add_unlocked(Vec::new(), Some(agent), true, add), (Vec::new(), Vec::new()), "a password unlocks no key");
        let (unlocked, details) = add_unlocked(key.clone(), Some(agent), true, add);
        assert_eq!(unlocked, key);
        assert_eq!(details, ["id_trail is unlocked for ssh until you log out, and its passphrase is kept in your Keychain."]);
        assert_eq!(added.borrow().as_slice(), [(PathBuf::from("/k/id_trail"), Some(agent.to_owned()), true)]);
        let (unlocked, details) = add_unlocked(key.clone(), None, true, add);
        assert!(unlocked.is_empty());
        assert_eq!(details, ["No SSH agent is running, so id_trail was not added to one, and background fetches will need its passphrase again."]);
        assert_eq!(added.borrow().len(), 1, "without an agent nothing is tried");
        let (unlocked, details) = add_unlocked(key, Some(agent), false, |_, _, _| Err("ssh-add could not add the key: bad passphrase".to_owned()));
        assert!(unlocked.is_empty());
        assert_eq!(details, ["id_trail could not be added to the SSH agent, so background fetches will need its passphrase again. ssh-add could not add the key: bad passphrase"]);
    }

    fn text(f: &Fixture, dir: &Path, args: &[&str]) -> String {
        let bytes = checked(f.repo.command().current_dir(dir).args(args)).unwrap();
        String::from_utf8(bytes).unwrap().trim_end().to_owned()
    }

    struct Remote {
        local: Fixture,
        _folder: tempfile::TempDir,
        peer: PathBuf,
    }

    impl Remote {
        fn new() -> Self {
            let local = Fixture::new();
            fs::write(local.dir.join("trail.txt"), "start\n").unwrap();
            local.git(&["add", "trail.txt"]);
            local.git(&["commit", "-qm", "Start the trail"]);
            let folder = tempfile::tempdir().unwrap();
            let bare = folder.path().join("origin.git");
            let peer = folder.path().join("peer");
            local.git(&["init", "-q", "--bare", "-b", "main", bare.to_str().unwrap()]);
            local.git(&["remote", "add", "origin", bare.to_str().unwrap()]);
            local.git(&["push", "-qu", "origin", "main"]);
            local.git(&["clone", "-q", bare.to_str().unwrap(), peer.to_str().unwrap()]);
            Self { local, _folder: folder, peer }
        }

        fn peer_commit(&self, subject: &str) -> String {
            let f = &self.local;
            fs::write(self.peer.join("trail.txt"), format!("{subject}\n")).unwrap();
            text(f, &self.peer, &["-c", "user.name=Peer", "-c", "user.email=peer@example.invalid", "commit", "-qam", subject]);
            text(f, &self.peer, &["push", "-q", "origin", "main"]);
            text(f, &self.peer, &["rev-parse", "HEAD"])
        }

        fn at(&self, args: &[&str]) -> String {
            text(&self.local, &self.local.dir, args)
        }
    }

    #[test]
    fn a_fetch_updates_only_the_remote_tracking_branch() {
        let remote = Remote::new();
        let head = remote.at(&["rev-parse", "HEAD"]);
        let incoming = remote.peer_commit("Peer work");
        fs::write(remote.local.dir.join("draft.txt"), "draft\n").unwrap();
        fetch_repository(&remote.local.repo, false).unwrap();
        assert_eq!(remote.at(&["rev-parse", "refs/remotes/origin/main"]), incoming);
        assert_eq!(remote.at(&["rev-parse", "HEAD"]), head);
        assert_eq!(remote.at(&["status", "--porcelain=v1"]), "?? draft.txt");
        assert_eq!(fs::read_to_string(remote.local.dir.join("trail.txt")).unwrap(), "start\n");
    }

    #[test]
    fn a_pull_fast_forwards_the_checked_out_branch_and_keeps_other_changes() {
        let remote = Remote::new();
        let incoming = remote.peer_commit("Peer work");
        fs::write(remote.local.dir.join("draft.txt"), "draft\n").unwrap();
        let said = pull_repository(&remote.local.repo).unwrap();
        assert!(said.contains("main"), "{said}");
        assert_eq!(remote.at(&["rev-parse", "HEAD"]), incoming);
        assert_eq!(remote.at(&["rev-parse", "refs/remotes/origin/main"]), incoming);
        assert_eq!(fs::read_to_string(remote.local.dir.join("trail.txt")).unwrap(), "Peer work\n");
        assert_eq!(remote.at(&["status", "--porcelain=v1"]), "?? draft.txt");
        assert_eq!(remote.at(&["diff", "--cached", "--name-only"]), "");
    }

    #[test]
    fn a_pull_leaves_a_branch_with_its_own_commits_alone() {
        let remote = Remote::new();
        remote.peer_commit("Peer work");
        fs::write(remote.local.dir.join("mine.txt"), "mine\n").unwrap();
        remote.local.git(&["add", "mine.txt"]);
        remote.local.git(&["commit", "-qm", "My own work"]);
        let mine = remote.at(&["rev-parse", "HEAD"]);
        let refused = pull_repository(&remote.local.repo).unwrap_err();
        assert!(refused.contains("has 1 commit that origin/main does not"), "{refused}");
        assert_eq!(remote.at(&["rev-parse", "HEAD"]), mine);
        assert_eq!(remote.at(&["status", "--porcelain=v1"]), "");
        assert_eq!(remote.at(&["rev-list", "--count", "HEAD"]), "2");
    }

    #[test]
    fn a_pull_refuses_a_branch_that_moved_after_it_was_read() {
        let remote = Remote::new();
        let incoming = remote.peer_commit("Peer work");
        let (branch, head) = checked_out(&remote.local.repo, Kind::Pull).unwrap();
        assert_eq!(branch, "main");
        remote.local.git(&["commit", "--allow-empty", "-qm", "Moved meanwhile"]);
        let moved = remote.at(&["rev-parse", "HEAD"]);
        let refused = pull_from(&remote.local.repo, &branch, &head).unwrap_err();
        assert!(refused.contains("changed"), "{refused}");
        assert_eq!(remote.at(&["rev-parse", "HEAD"]), moved);
        assert_ne!(moved, incoming);
        remote.local.git(&["switch", "-q", "--detach"]);
        assert!(pull_repository(&remote.local.repo).unwrap_err().contains("detached"));
        assert_eq!(checked_out(&remote.local.repo, Kind::Push).unwrap_err(), "HEAD is detached, so there is no branch to push.");
        assert_eq!(remote.at(&["rev-parse", "HEAD"]), moved);
    }

    #[test]
    fn a_pull_without_an_upstream_says_so_and_changes_nothing() {
        let f = Fixture::new();
        f.git(&["commit", "--allow-empty", "-qm", "Alone"]);
        let head = text(&f, &f.dir, &["rev-parse", "HEAD"]);
        let refused = pull_repository(&f.repo).unwrap_err();
        assert!(refused.contains("upstream"), "{refused}");
        assert_eq!(text(&f, &f.dir, &["rev-parse", "HEAD"]), head);
        let empty = Fixture::new();
        assert!(pull_repository(&empty.repo).unwrap_err().contains("no commits"));
    }

    #[test]
    fn a_folder_inside_another_repository_is_not_its_own_root() {
        let f = Fixture::new();
        f.git(&["commit", "--allow-empty", "-qm", "Start"]);
        let inner = f.dir.join("docs");
        fs::create_dir(&inner).unwrap();
        let opened = f.open(&inner);
        assert!(own_root(&opened, &inner).unwrap_err().contains("inside"));
        own_root(&f.repo, &f.dir).unwrap();
        assert!(own_root(&f.repo, &f.dir.join("gone")).unwrap_err().contains("no longer there"));
    }

    #[test]
    fn the_projects_folder_is_searched_three_folders_deep() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path();
        let repository = |path: &Path| {
            fs::create_dir_all(path.join(".git")).unwrap();
            fs::write(path.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
        };
        repository(&root.join("Alder"));
        repository(&root.join("team/Birch"));
        repository(&root.join("team/apps/Hazel"));
        repository(&root.join("a/b/c/Deep"));
        repository(&root.join(".hidden/Secret"));
        repository(&root.join("Alder/vendor/Inner"));
        fs::create_dir_all(root.join("notes/plain")).unwrap();
        fs::create_dir_all(root.join("Worktree")).unwrap();
        fs::write(root.join("Worktree/.git"), "gitdir: /elsewhere\n").unwrap();
        fs::create_dir_all(root.join("Broken/.git")).unwrap();
        std::os::unix::fs::symlink(root.join("team"), root.join("linked")).unwrap();
        let found = scan(root);
        let names: Vec<_> = found.iter().map(|path| path.strip_prefix(root).unwrap().display().to_string()).collect();
        assert_eq!(names, ["Alder", "Worktree", "team/Birch", "team/apps/Hazel"]);
        assert_eq!(scan(&root.join("Alder")), [root.join("Alder")]);
        assert!(scan(&root.join("missing")).is_empty());
    }

    #[test]
    fn the_list_puts_favourites_first_and_shows_each_repository_once() {
        let mut memory = Memory::default();
        memory.add_recent(Path::new("/w/Oak"), 1);
        memory.add_recent(Path::new("/w/Elm"), 2);
        memory.set_favourite(Path::new("/w/Oak"), true);
        memory.set_favourite(Path::new("/w/Ash"), true);
        memory.set_name(Path::new("/w/Elm"), Some("Elm (site)"));
        let found = [PathBuf::from("/p/Fir"), PathBuf::from("/w/Elm")];
        let open = [PathBuf::from("/w/Elm")];
        let rows = listed(&memory, &found, &open, |path| path != Path::new("/w/Ash"));
        let shown: Vec<_> = rows.iter().map(|row| (row.name.as_str(), row.section.clone(), row.favourite, row.missing, row.open)).collect();
        assert_eq!(
            shown,
            [
                ("Oak", Section::Favourites, true, false, false),
                ("Ash", Section::Favourites, true, true, false),
                ("Elm (site)", Section::Recent, false, false, true),
                ("Fir", Section::Projects, false, false, false),
            ]
        );
        assert_eq!(rows[3].parent, "/p");

        let mut list = Vec::new();
        let id = collections::make(&mut list, 1, "Grove", None, &[PathBuf::from("/p/Fir"), PathBuf::from("/w/Ash"), PathBuf::from("/w/Oak")]).unwrap();
        let rows = collected(&memory, collections::find(&list, id).unwrap(), &open, |path| path != Path::new("/w/Ash"));
        let shown: Vec<_> = rows.iter().map(|row| (row.name.as_str(), row.section.clone(), row.favourite, row.missing)).collect();
        let grove = Section::Collection("Grove".to_owned());
        assert_eq!(
            shown,
            [("Fir", grove.clone(), false, false), ("Ash", grove.clone(), true, true), ("Oak", grove, true, false)]
        );
    }

    #[test]
    fn the_overview_remembers_what_it_showed_and_ignores_what_it_cannot_read() {
        for page in [
            Page::New,
            Page::Library(None),
            Page::Library(Some(Source::Favourites)),
            Page::Library(Some(Source::Recent)),
            Page::Library(Some(Source::Projects)),
            Page::Collection(42),
        ] {
            let pinned = page.pinned(true);
            assert!(pinned.front);
            assert_eq!(Page::of(&pinned), Some(page));
        }
        let odd = settings::Pinned { shown: "colour".into(), ..settings::Pinned::default() };
        assert_eq!(Page::of(&odd), None);
        assert_eq!(Page::of(&settings::Pinned { shown: "collection".into(), front: true, ..settings::Pinned::default() }), None);
    }

    #[test]
    fn each_library_source_lists_all_of_its_repositories_and_everything_lists_each_once() {
        let mut memory = Memory::default();
        memory.add_recent(Path::new("/p/a"), 1);
        memory.add_recent(Path::new("/p/b"), 2);
        memory.set_favourite(Path::new("/p/b"), true);
        let found = [PathBuf::from("/p/a"), PathBuf::from("/p/b"), PathBuf::from("/p/c")];
        let shown = |source: Option<Source>| -> Vec<(String, Section)> {
            let rows = match source {
                Some(source) => sourced(&memory, source, &found, &[], |_| true),
                None => listed(&memory, &found, &[], |_| true),
            };
            rows.into_iter().map(|row| (row.path.display().to_string(), row.section)).collect()
        };
        let recent: Vec<String> = memory.recents.iter().map(|recent| recent.path().display().to_string()).collect();
        assert_eq!(shown(Some(Source::Favourites)), [("/p/b".to_owned(), Section::Favourites)]);
        assert_eq!(shown(Some(Source::Recent)).into_iter().map(|(path, _)| path).collect::<Vec<_>>(), recent);
        assert!(shown(Some(Source::Recent)).iter().all(|(_, section)| *section == Section::Recent));
        assert_eq!(
            shown(Some(Source::Projects)),
            [("/p/a".to_owned(), Section::Projects), ("/p/b".to_owned(), Section::Projects), ("/p/c".to_owned(), Section::Projects)]
        );
        assert_eq!(shown(None).len(), 3);
        assert_eq!((memory.favourites().len(), memory.recents.len(), found.len()), (1, 2, 3));
    }

    #[test]
    fn a_long_collection_name_is_shortened_on_the_picker() {
        assert_eq!(capped("Cedar platform"), "Cedar platform");
        assert_eq!(capped("Payments and settlement services"), "Payments and set…");
        assert_eq!(capped("Sixteen letters!"), "Sixteen letters!");
        assert_eq!(capped("Seventeen letters"), "Seventeen letter…");
        assert_eq!(counted("Fetch", 0), "Fetch");
        assert_eq!(counted("Pull", 3), "Pull 3");
    }

    #[test]
    fn every_collection_is_watched_once_and_the_shown_one_leads_only_past_the_live_limit() {
        let mut memory = Memory::default();
        let first = collections::make(&mut memory.collections, 1, "Grove", None, &[PathBuf::from("/a"), PathBuf::from("/b")]).unwrap();
        let second = collections::make(&mut memory.collections, 2, "Ridge", None, &[PathBuf::from("/b"), PathBuf::from("/c")]).unwrap();
        let few = [PathBuf::from("/a"), PathBuf::from("/b"), PathBuf::from("/c")];
        assert_eq!(watched(&memory, Some(second)), few);
        assert_eq!(watched(&memory, Some(first)), few);
        let crowd: Vec<PathBuf> = (0..overview::LIVE).map(|number| PathBuf::from(format!("/r{number:02}"))).collect();
        let third = collections::make(&mut memory.collections, 3, "Crowd", None, &crowd).unwrap();
        let led = watched(&memory, Some(second));
        assert_eq!(led[..2], [PathBuf::from("/b"), PathBuf::from("/c")]);
        assert_eq!(led.len(), overview::LIVE + 3);
        assert_eq!(watched(&memory, Some(third))[0], crowd[0]);
        assert_eq!(watched(&memory, None)[..3], few);

        let mut memory = Memory::default();
        let wide: Vec<PathBuf> = (0..40).map(|number| PathBuf::from(format!("/r{number:02}"))).collect();
        let a = collections::make(&mut memory.collections, 1, "Wide", None, &wide).unwrap();
        let b = collections::make(&mut memory.collections, 2, "Narrow", None, &wide[10..]).unwrap();
        assert_eq!(watched(&memory, Some(a)), wide);
        assert_eq!(watched(&memory, Some(b)), wide);
    }

    #[test]
    fn folders_holding_three_or_more_repositories_are_suggested_unless_linked() {
        let projects = Path::new("/p");
        let found: Vec<PathBuf> = [
            "/p/Alder",
            "/p/Birch",
            "/p/Cedar",
            "/p/team/a",
            "/p/team/b",
            "/p/team/c",
            "/p/team/deep/d",
            "/p/work/acme/a",
            "/p/work/acme/b",
            "/p/work/acme/c",
            "/p/work/side/x",
            "/p/pair/a",
            "/p/pair/b",
            "/p/linked/a",
            "/p/linked/b",
            "/p/linked/c",
            "/q/x/a",
        ]
        .iter()
        .map(PathBuf::from)
        .collect();
        let linked = [PathBuf::from("/p/linked")];
        assert_eq!(suggestions(projects, &found, &linked), [(PathBuf::from("/p/team"), 4), (PathBuf::from("/p/work/acme"), 3)]);
        assert_eq!(
            suggestions(projects, &found, &[]),
            [(PathBuf::from("/p/linked"), 3), (PathBuf::from("/p/team"), 4), (PathBuf::from("/p/work/acme"), 3)]
        );
    }

    #[test]
    fn a_batch_runs_three_at_a_time_and_counts_what_happened() {
        let paths: Vec<PathBuf> = ["/a", "/b", "/c", "/d", "/e"].iter().map(PathBuf::from).collect();
        let mut batch = Batch::new(Kind::Fetch, paths.clone(), 1);
        let started: Vec<_> = std::iter::from_fn(|| batch.take_next()).collect();
        assert_eq!(started, paths[..LIMIT]);
        assert_eq!((batch.running, batch.peak), (LIMIT, LIMIT));
        batch.finish(Path::new("/b"), Ok("1 new branch".into()));
        assert_eq!(batch.take_next(), Some(PathBuf::from("/d")));
        assert_eq!(batch.take_next(), None);
        batch.finish(Path::new("/a"), Err("Could not reach origin".into()));
        batch.finish(Path::new("/a"), Ok("twice".into()));
        assert_eq!(batch.step(Path::new("/a")), Some(&Step::Done(Err("Could not reach origin".into()))));
        batch.stop();
        assert_eq!(batch.take_next(), None);
        assert_eq!(batch.step(Path::new("/e")), Some(&Step::Skipped));
        assert!(!batch.finished());
        batch.finish(Path::new("/c"), Ok(String::new()));
        batch.finish(Path::new("/d"), Ok(String::new()));
        assert!(batch.finished());
        assert_eq!(batch.counts(), (3, 1, 1));
        assert!(batch.peak <= LIMIT);
        let notice = summary(&batch, |path| path.display().to_string().trim_start_matches('/').to_uppercase());
        assert_eq!(notice.title, "Fetched 3 of 5 repositories");
        assert!(notice.detail.starts_with("A: Could not reach origin"), "{}", notice.detail);
        assert_eq!(notice.output.as_deref(), Some("A: Failed — Could not reach origin\nB: 1 new branch\nC: Fetched\nD: Fetched\nE: Not started"));

        let mut all = Batch::new(Kind::Pull, paths[..3].to_vec(), 2);
        while let Some(path) = all.take_next() {
            all.finish(&path, Ok(String::new()));
        }
        let notice = summary(&all, |path| path.display().to_string().trim_start_matches('/').to_uppercase());
        assert_eq!((notice.title.as_str(), notice.detail.as_str()), ("Pulled 3 repositories", "Pulled A, B and C."));
    }
}
