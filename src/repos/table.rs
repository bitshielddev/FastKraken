use super::{
    Action, Chip, DEPTH, Kind, Listed, Page, Source, Step, collection_row, folder_name, heading, label, live, projects_row,
    repositories, rows, shown_collection, side_label, side_row, start_page, step_text,
};
use crate::{
    collections::{self, Collection},
    commands::Target,
    kit,
    overview::{
        self, Condition, Place, Record, Section, Verdict,
        rank::{self, Placed, Tint},
    },
    settings::{self, Memory},
    theme::*,
    view::{self, Desk, Ui},
};
use crate::theme::px;
use crate::theme::unzoomed;
use gpui::{
    App, Context, CursorStyle, Div, DragMoveEvent, ExternalPaths, FontWeight, MouseButton, MouseDownEvent, Pixels, Point, ScrollStrategy, Stateful,
    Window, div, prelude::*, rgb, uniform_list,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashMap},
    ops::Range,
    path::{Path, PathBuf},
    rc::Rc,
    time::{Duration, Instant},
};

pub(crate) const ROW: f32 = 28.;
pub(crate) const SIDEBAR: f32 = 220.;
pub(crate) const PANEL: f32 = 340.;
pub(crate) const PANEL_NARROW: f32 = 300.;
pub(crate) const SIDEBAR_MIN: f32 = 170.;
pub(crate) const SIDEBAR_MAX: f32 = 420.;
pub(crate) const PANEL_MIN: f32 = 260.;
pub(crate) const PANEL_MAX: f32 = 800.;
pub(crate) const TABLE_MIN: f32 = 480.;
const HANDLE: f32 = 6.;
pub(crate) const WIDE: f32 = 1300.;
pub(crate) const ROOMY: f32 = 1100.;
pub(crate) const SETTLE: Duration = Duration::from_secs(10);
const CONFIRM: Duration = Duration::from_secs(10);

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) enum Show {
    #[default]
    All,
    Needs,
    Worth,
    Changes,
    Behind,
    Ahead,
    Branch(String),
}

impl Show {
    pub(crate) const FIXED: [Show; 6] = [Show::All, Show::Needs, Show::Worth, Show::Changes, Show::Behind, Show::Ahead];

    pub(crate) fn title(&self) -> String {
        match self {
            Self::All => "All".to_owned(),
            Self::Needs => Section::Needs.title().to_owned(),
            Self::Worth => Section::Worth.title().to_owned(),
            Self::Changes => "Has changes".to_owned(),
            Self::Behind => "Behind".to_owned(),
            Self::Ahead => "Ahead".to_owned(),
            Self::Branch(name) => name.clone(),
        }
    }

    fn empty(&self) -> String {
        match self {
            Self::All => "No repositories here.".to_owned(),
            Self::Needs => "Nothing needs you now.".to_owned(),
            Self::Worth => "Nothing is worth a look now.".to_owned(),
            Self::Changes => "No repository has changes now.".to_owned(),
            Self::Behind => "No repository is behind now.".to_owned(),
            Self::Ahead => "No repository is ahead now.".to_owned(),
            Self::Branch(name) => format!("No repository has {name} checked out now."),
        }
    }

    fn icon(&self) -> &'static str {
        match self {
            Self::All => "list",
            Self::Needs => "alert",
            Self::Worth => "eye",
            Self::Changes => "pencil",
            Self::Behind => "arrow-down",
            Self::Ahead => "arrow-up",
            Self::Branch(_) => "branch",
        }
    }

    fn id(&self) -> &'static str {
        match self {
            Self::All => "overview-show-all",
            Self::Needs => "overview-show-needs",
            Self::Worth => "overview-show-worth",
            Self::Changes => "overview-show-changes",
            Self::Behind => "overview-show-behind",
            Self::Ahead => "overview-show-ahead",
            Self::Branch(_) => "overview-show-branch",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Edge {
    Sidebar,
    Panel,
}

#[derive(Clone, Copy, Debug, PartialEq, Deserialize, Serialize)]
#[serde(default)]
pub(crate) struct Sides {
    pub(crate) sidebar: f32,
    pub(crate) panel: f32,
}

impl Default for Sides {
    fn default() -> Self {
        Self { sidebar: SIDEBAR, panel: PANEL }
    }
}

impl Sides {
    fn standard(window: f32) -> Self {
        Self { sidebar: SIDEBAR, panel: if window >= WIDE { PANEL } else { PANEL_NARROW } }
    }

    pub(crate) fn sanitized(self) -> Self {
        let clamp = |value: f32, least: f32, most: f32, default: f32| if value.is_finite() { value.clamp(least, most) } else { default };
        Self { sidebar: clamp(self.sidebar, SIDEBAR_MIN, SIDEBAR_MAX, SIDEBAR), panel: clamp(self.panel, PANEL_MIN, PANEL_MAX, PANEL) }
    }

    fn fit(self, window: f32, sidebar: bool) -> Self {
        let (side, least) = if sidebar { (self.sidebar, SIDEBAR_MIN) } else { (0., 0.) };
        let extra = side - least + self.panel - PANEL_MIN;
        let available = (window - TABLE_MIN - least - PANEL_MIN).max(0.);
        if extra <= available {
            return self;
        }
        let scale = available / extra;
        Self {
            sidebar: if sidebar { SIDEBAR_MIN + (self.sidebar - SIDEBAR_MIN) * scale } else { self.sidebar },
            panel: PANEL_MIN + (self.panel - PANEL_MIN) * scale,
        }
    }

    pub(crate) fn dragged(self, edge: Edge, window: f32, sidebar: bool, x: f32) -> Self {
        let mut sides = self.fit(window, sidebar);
        let side = if sidebar { sides.sidebar } else { 0. };
        match edge {
            Edge::Sidebar => {
                let most = (window - TABLE_MIN - sides.panel).clamp(SIDEBAR_MIN, SIDEBAR_MAX);
                sides.sidebar = x.clamp(SIDEBAR_MIN, most);
            }
            Edge::Panel => {
                let most = (window - TABLE_MIN - side).clamp(PANEL_MIN, PANEL_MAX);
                sides.panel = (window - x).clamp(PANEL_MIN, most);
            }
        }
        sides
    }
}

pub(crate) fn chosen(cx: &App) -> Option<Sides> {
    settings::memory(cx).and_then(|memory| memory.overview_sides)
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Layout {
    pub(crate) window: f32,
    pub(crate) sidebar: bool,
    pub(crate) side: f32,
    pub(crate) panel: f32,
    pub(crate) table: f32,
    pub(crate) request: bool,
    pub(crate) last: bool,
    pub(crate) fetched: bool,
}

impl Layout {
    pub(crate) fn sides(&self) -> Sides {
        Sides { sidebar: self.side, panel: self.panel }
    }
}

pub(crate) fn layout(window: f32, chosen: Option<Sides>) -> Layout {
    let sidebar = window >= ROOMY;
    let sides = chosen.unwrap_or_else(|| Sides::standard(window)).fit(window, sidebar);
    let table = (window - sides.panel - if sidebar { sides.sidebar } else { 0. }).max(0.);
    Layout {
        window,
        sidebar,
        side: sides.sidebar,
        panel: sides.panel,
        table,
        request: table >= 960.,
        last: table >= 800.,
        fetched: table >= 880.,
    }
}

fn handle(edge: Edge, at: f32) -> Stateful<Div> {
    let placed = div()
        .id(match edge {
            Edge::Sidebar => "overview-sidebar-divider",
            Edge::Panel => "overview-panel-divider",
        })
        .absolute()
        .top_0()
        .bottom_0()
        .w(px(HANDLE))
        .cursor(CursorStyle::ResizeLeftRight)
        .hover(|style| style.bg(rgb(palette().line_strong)))
        .on_drag(edge, |_, _, _, cx| cx.new(|_| view::DividerDrag));
    match edge {
        Edge::Sidebar => placed.left(px(at - HANDLE / 2.)),
        Edge::Panel => placed.right(px(at + crate::scrollbar::INSET - HANDLE)),
    }
}

fn resizable<T: Desk>(frame: Div, layout: &Layout, panel: bool, cx: &mut Context<T>) -> Div {
    frame
        .relative()
        .when(layout.sidebar, |d| d.child(handle(Edge::Sidebar, layout.side)))
        .when(panel, |d| d.child(handle(Edge::Panel, layout.panel)))
        .on_drag_move(cx.listener(|app, event: &DragMoveEvent<Edge>, window, cx| {
            let edge = *event.drag(cx);
            app.dispatch(view::Action::Repos(Action::Resize(edge, unzoomed(event.event.position.x))), window, cx);
        }))
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Widths {
    pub(crate) repo: f32,
    pub(crate) branch: f32,
    pub(crate) sync: f32,
    pub(crate) changes: f32,
}

const INSET: f32 = 50.;
const STATE_ROOM: f32 = 230.;
const MOST: [f32; 4] = [150., 110., 62., 78.];
const LEAST: [f32; 4] = [96., 64., 40., 56.];
const SHRINK: [usize; 4] = [1, 0, 3, 2];

pub(crate) fn widths(layout: &Layout) -> (Widths, f32) {
    let optional: f32 = [(layout.request, REQUEST), (layout.last, LAST), (layout.fetched, FETCHED)]
        .iter()
        .filter(|(shown, _)| *shown)
        .map(|(_, width)| width + GAP)
        .sum();
    let inner = (layout.table - INSET - TICK - GAP * 5. - optional).max(0.);
    let mut sizes = MOST;
    let mut short = (sizes.iter().sum::<f32>() + STATE_ROOM - inner).max(0.);
    for pair in SHRINK.chunks(2) {
        let give: f32 = pair.iter().map(|&at| MOST[at] - LEAST[at]).sum();
        let taken = short.min(give);
        for &at in pair {
            sizes[at] -= taken * (MOST[at] - LEAST[at]) / give;
        }
        short -= taken;
    }
    let state = (inner - sizes.iter().sum::<f32>()).max(STATE);
    (Widths { repo: sizes[0], branch: sizes[1], sync: sizes[2], changes: sizes[3] }, state)
}

fn sync_text(text: String, width: f32) -> String {
    if width >= MOST[2] {
        return text;
    }
    match text.as_str() {
        "Up to date" => "✓".to_owned(),
        "Upstream gone" => "Gone".to_owned(),
        "No upstream" => "Local".to_owned(),
        "Unknown" => "?".to_owned(),
        _ => text,
    }
}

const TICK: f32 = 24.;
const REQUEST: f32 = 70.;
const LAST: f32 = 40.;
const FETCHED: f32 = 64.;
const GAP: f32 = 6.;
const STATE: f32 = 120.;

#[derive(Clone)]
pub(crate) struct Carried {
    pub(crate) paths: Vec<PathBuf>,
}

struct Preview {
    label: String,
    grabbed: Point<Pixels>,
}

impl Render for Preview {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().pl((self.grabbed.x - px(8.)).max(px(0.))).pt((self.grabbed.y - px(9.)).max(px(0.))).child(
            div()
                .px_2()
                .py_1()
                .rounded(px(RADIUS))
                .border_1()
                .border_color(rgb(palette().accent))
                .bg(rgb(palette().raised))
                .text_size(px(TEXT_SMALL))
                .text_color(rgb(palette().text))
                .child(self.label.clone()),
        )
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Ranked {
    pub(crate) row: Listed,
    pub(crate) verdict: Option<Verdict>,
    pub(crate) kept: bool,
    pub(crate) muted: bool,
    pub(crate) unseen: bool,
    pub(crate) branch: Option<String>,
    pub(crate) ahead: usize,
    pub(crate) behind: usize,
    pub(crate) changed: bool,
    pub(crate) activity: i64,
}

impl Ranked {
    pub(crate) fn section(&self) -> Section {
        self.verdict.as_ref().map_or(Section::Unread, Verdict::section)
    }

    pub(crate) fn condition(&self) -> Option<Condition> {
        self.verdict.as_ref().map(|verdict| verdict.condition)
    }

    fn placed(&self) -> Placed {
        Placed {
            section: self.section(),
            condition: self.condition().unwrap_or(Condition::Quiet),
            kept: self.kept,
            muted: self.muted,
            activity: self.activity,
            name: self.row.name.clone(),
        }
    }

    pub(crate) fn shows(&self, show: &Show) -> bool {
        match show {
            Show::All => true,
            Show::Needs => self.section() == Section::Needs,
            Show::Worth => self.section() == Section::Worth,
            Show::Changes => self.changed,
            Show::Behind => self.behind > 0,
            Show::Ahead => self.ahead > 0,
            Show::Branch(name) => self.branch.as_deref() == Some(name.as_str()),
        }
    }

    pub(crate) fn matches(&self, filter: &str) -> bool {
        let filter = filter.trim().to_lowercase();
        if filter.is_empty() {
            return true;
        }
        [self.row.name.as_str(), self.row.parent.as_str(), self.branch.as_deref().unwrap_or_default()]
            .into_iter()
            .any(|text| text.to_lowercase().contains(&filter))
            || self.row.path.to_string_lossy().to_lowercase().contains(&filter)
    }
}

pub(crate) fn judged(row: Listed, record: Option<&Record>, kept: bool, confirm: Duration, now: i64) -> Ranked {
    let verdict = match record {
        Some(record) => record.verdict(&row.path, row.missing, now),
        None => rank::judge(&row.path, None, row.missing, None, now),
    };
    let summary = record.and_then(Record::summary);
    let attention = record.map(|record| &record.attention);
    let (ahead, behind) = summary.and_then(|summary| summary.sync).unwrap_or_default();
    Ranked {
        verdict,
        kept,
        muted: attention.is_some_and(|attention| attention.muted()),
        unseen: attention.is_some_and(|attention| attention.unseen() && (!attention.needs() || attention.confirmed(confirm))),
        branch: summary.and_then(|summary| match &summary.place {
            Place::Branch(name) => Some(name.clone()),
            _ => None,
        }),
        ahead,
        behind,
        changed: summary.is_some_and(|summary| summary.changes.paths > 0),
        activity: record
            .and_then(|record| record.activity)
            .or_else(|| summary.and_then(|summary| summary.commits.first().map(|commit| commit.time)))
            .unwrap_or(0),
        row,
    }
}

pub(crate) fn kept(ui: &Ui, cx: &App) -> Vec<PathBuf> {
    settings::memory(cx).and_then(|memory| shown_collection(ui, memory)).map(Collection::kept).unwrap_or_default()
}

pub(crate) fn ranked(ui: &Ui, cx: &App) -> Vec<Ranked> {
    let listed = rows(ui, cx);
    let kept = kept(ui, cx);
    let now = view::now();
    let model = overview::shared(cx);
    let overview = model.as_ref().map(|model| model.read(cx));
    let confirm = overview.map_or(CONFIRM, |overview| overview.pace().confirm);
    listed
        .into_iter()
        .map(|row| {
            let record = overview.and_then(|overview| overview.cache().record(&row.path));
            let kept = kept.contains(&row.path);
            judged(row, record, kept, confirm, now)
        })
        .collect()
}

pub(crate) fn sorted(mut ranked: Vec<Ranked>) -> Vec<Ranked> {
    ranked.sort_by(|one, other| rank::order(&one.placed(), &other.placed()));
    ranked
}

pub(crate) fn snapshot(ranked: &[Ranked]) -> Vec<(PathBuf, Section)> {
    sorted(ranked.to_vec()).into_iter().map(|row| (row.row.path.clone(), row.section())).collect()
}

pub(crate) fn settled(since: Option<Instant>, ranked: &[Ranked], now: Instant) -> bool {
    since.is_none_or(|since| now.saturating_duration_since(since) >= SETTLE) || ranked.iter().all(|row| row.verdict.is_some())
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Line {
    Heading(Section, usize),
    Row(Ranked),
}

impl Line {
    pub(crate) fn row(&self) -> Option<&Ranked> {
        match self {
            Self::Row(row) => Some(row),
            Self::Heading(..) => None,
        }
    }
}

pub(crate) fn lines(ranked: Vec<Ranked>, sectioned: bool, held: Option<&[(PathBuf, Section)]>) -> Vec<Line> {
    if !sectioned {
        return ranked.into_iter().map(Line::Row).collect();
    }
    let places: HashMap<&Path, (Section, usize)> =
        held.unwrap_or_default().iter().enumerate().map(|(at, (path, section))| (path.as_path(), (*section, at))).collect();
    let place = |row: &Ranked| places.get(row.row.path.as_path()).copied().unwrap_or((row.section(), usize::MAX));
    let mut ranked = ranked;
    ranked.sort_by(|one, other| {
        let ((first, at), (second, other_at)) = (place(one), place(other));
        first.cmp(&second).then(at.cmp(&other_at)).then_with(|| rank::order(&one.placed(), &other.placed()))
    });
    let mut grouped: BTreeMap<Section, Vec<Ranked>> = BTreeMap::new();
    for row in ranked {
        grouped.entry(place(&row).0).or_default().push(row);
    }
    let mut lines = Vec::new();
    for (section, rows) in grouped {
        lines.push(Line::Heading(section, rows.len()));
        lines.extend(rows.into_iter().map(Line::Row));
    }
    lines
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Counts {
    pub(crate) all: usize,
    pub(crate) needs: usize,
    pub(crate) worth: usize,
    pub(crate) changes: usize,
    pub(crate) behind: usize,
    pub(crate) ahead: usize,
}

impl Counts {
    pub(crate) fn of(&self, show: &Show) -> usize {
        match show {
            Show::All => self.all,
            Show::Needs => self.needs,
            Show::Worth => self.worth,
            Show::Changes => self.changes,
            Show::Behind => self.behind,
            Show::Ahead => self.ahead,
            Show::Branch(_) => 0,
        }
    }
}

pub(crate) fn counts(ranked: &[Ranked]) -> Counts {
    let count = |show: Show| ranked.iter().filter(|row| row.shows(&show)).count();
    Counts {
        all: ranked.len(),
        needs: count(Show::Needs),
        worth: count(Show::Worth),
        changes: count(Show::Changes),
        behind: count(Show::Behind),
        ahead: count(Show::Ahead),
    }
}

pub(crate) fn checked_out(ranked: &[Ranked]) -> Vec<(String, usize)> {
    let mut counted: BTreeMap<&str, usize> = BTreeMap::new();
    for branch in ranked.iter().filter_map(|row| row.branch.as_deref()) {
        *counted.entry(branch).or_default() += 1;
    }
    let mut shared: Vec<(String, usize)> = counted.into_iter().filter(|(_, count)| *count >= 2).map(|(name, count)| (name.to_owned(), count)).collect();
    shared.sort_by(|(one, first), (other, second)| second.cmp(first).then_with(|| one.cmp(other)));
    shared
}

pub(crate) fn filter_text(ui: &Ui, cx: &App) -> String {
    ui.repos.filter.read(cx).text().trim().to_owned()
}

pub(crate) struct Shown {
    pub(crate) all: Vec<Ranked>,
    pub(crate) lines: Vec<Line>,
    pub(crate) sectioned: bool,
    pub(crate) moved: bool,
}

pub(crate) fn shown(ui: &Ui, cx: &App) -> Shown {
    let all = ranked(ui, cx);
    let state = &ui.repos;
    let sectioned = settled(state.since, &all, Instant::now());
    let filter = filter_text(ui, cx);
    let held = state.held.as_deref();
    let moved = held.is_some_and(|held| {
        let live = snapshot(&all);
        let kept: Vec<&(PathBuf, Section)> = held.iter().filter(|(path, _)| live.iter().any(|(other, _)| other == path)).collect();
        kept.len() != live.len() || kept.iter().zip(live.iter()).any(|(one, other)| *one != other)
    });
    let picked: Vec<Ranked> = all.iter().filter(|row| row.shows(&state.show) && row.matches(&filter)).cloned().collect();
    let lines = lines(picked, sectioned, held);
    Shown { all, lines, sectioned, moved }
}

pub(crate) fn tint(tint: Tint) -> u32 {
    let palette = palette();
    match tint {
        Tint::Stopped => palette.conflict,
        Tint::Broken => palette.deleted,
        Tint::Decide => palette.conflict,
        Tint::Push => palette.accent,
        Tint::Behind => palette.remote,
        Tint::Changed => palette.modified,
        Tint::Faint => palette.text_2,
        Tint::Quiet => palette.text_3,
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Cells {
    pub(crate) state: (String, Option<Tint>),
    short_state: Option<String>,
    pub(crate) branch: Option<String>,
    pub(crate) sync: Option<String>,
    pub(crate) changes: Option<String>,
    pub(crate) last: Option<String>,
    pub(crate) fetched: Option<String>,
    pub(crate) stale: bool,
    pub(crate) detail: Vec<String>,
}

pub(crate) fn fetched_age(seconds: i64) -> String {
    match rank::short_age(seconds).as_str() {
        "now" => "just now".to_owned(),
        age => format!("{age} ago"),
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Facts {
    pub(crate) at: Option<i64>,
    pub(crate) fetching: bool,
    pub(crate) stale: bool,
}

impl Facts {
    pub(crate) fn cell(&self, now: i64) -> Option<String> {
        if self.fetching {
            return Some("Fetching…".to_owned());
        }
        self.at.map(|at| rank::short_age(now - at))
    }

    pub(crate) fn line(&self, now: i64) -> Option<String> {
        if self.fetching {
            return Some("Fetching…".to_owned());
        }
        self.at.map(|at| format!("Fetched {}", fetched_age(now - at)))
    }
}

pub(crate) fn fetch_facts(record: Option<&Record>, now: i64) -> Facts {
    let Some(record) = record else { return Facts::default() };
    let entry = record.fetch.as_deref();
    let stale = !record.fetching && entry.is_some_and(|entry| entry.stale(now));
    Facts { at: entry.and_then(|entry| entry.at), fetching: record.fetching, stale }
}

pub(crate) fn cells(ranked: &Ranked, record: Option<&Record>, step: Option<(Kind, &Step)>, now: i64) -> Cells {
    let shown = live(&ranked.row, record, step, now);
    let ready = record.and_then(Record::summary).filter(|_| !ranked.row.missing);
    let pending = step.filter(|(_, step)| matches!(step, Step::Waiting | Step::Running));
    let fetched = fetch_facts(record.filter(|_| !ranked.row.missing), now);
    let state = match (pending, &ranked.verdict) {
        (Some((kind, step)), _) => (step_text(kind, step).0, None),
        (None, Some(verdict)) => (verdict.reason.clone(), Some(verdict.condition.tint())),
        (None, None) => ("…".to_owned(), None),
    };
    let short_state = if pending.is_none() && ranked.condition() == Some(Condition::Conflicted) {
        ready.and_then(|summary| summary.operation.as_ref()).and_then(|operation| {
            let (at, total) = operation.step?;
            let operation = match operation.kind {
                crate::operation::Kind::Rebase => "Rebase",
                crate::operation::Kind::Patches => "Patch",
                _ => return None,
            };
            Some(format!("{operation} conflict · {at}/{total}"))
        })
    } else {
        None
    };
    Cells {
        state,
        short_state,
        branch: ready.map(|_| shown.branch.0.clone()),
        sync: ready.and(shown.sync.map(|(text, _)| text)),
        changes: ready.and(shown.changes.map(|(text, _)| text)),
        last: ready.and_then(|summary| summary.commits.first()).map(|commit| rank::short_age(now - commit.time)),
        fetched: fetched.cell(now),
        stale: fetched.stale,
        detail: shown.detail,
    }
}

pub(crate) fn tip(ranked: &Ranked, detail: &[String], slow: Option<&str>, notes: &[String]) -> String {
    let mut lines = vec![ranked.row.path.display().to_string()];
    lines.extend(ranked.verdict.as_ref().map(|verdict| verdict.reason.clone()));
    lines.extend(slow.map(str::to_owned));
    lines.extend(detail.iter().filter(|line| ranked.verdict.as_ref().is_none_or(|verdict| verdict.reason != **line)).cloned());
    lines.extend(notes.iter().cloned());
    if ranked.muted {
        lines.push("Muted until it changes".to_owned());
    }
    if ranked.kept {
        lines.push("Kept at the top".to_owned());
    }
    lines.join("\n")
}

pub(crate) fn row_tip(ui: &Ui, path: &Path, cx: &App) -> Option<String> {
    let ranked = ranked(ui, cx).into_iter().find(|row| row.row.path == path)?;
    let model = overview::shared(cx)?;
    let overview = model.read(cx);
    let record = overview.cache().record(path);
    let step = ui.repos.batch.as_ref().and_then(|batch| batch.step(path).map(|step| (batch.kind, step)));
    let shown = cells(&ranked, record, step, view::now());
    let notes = record.map(|record| record.notes(Instant::now(), overview.pace())).unwrap_or_default();
    Some(tip(&ranked, &shown.detail, record.and_then(Record::slow), &notes))
}

pub(crate) fn page<T: Desk>(app: &T, width: f32, window: &Window, cx: &mut Context<T>) -> Div {
    let ui = app.ui();
    let layout = layout(width, chosen(cx));
    ui.repos.drawn.set(layout);
    let listed = rows(ui, cx);
    let present: Vec<PathBuf> = listed.iter().filter(|row| !row.missing).map(|row| row.path.clone()).collect();
    let (paths, live_count) = super::members(ui, &present, cx);
    overview::listing(paths, live_count, cx);
    if ui.repos.page == Page::New {
        let frame = div().flex_1().min_h_0().flex().when(layout.sidebar, |d| d.child(sidebar(app, None, layout.side, cx))).child(start_page(app, cx));
        return resizable(frame, &layout, false, cx);
    }
    let shown = shown(ui, cx);
    let overlay = !layout.sidebar && ui.repos.overlay;
    let centre = if super::peek::showing(ui) {
        view::diff_pane(app, window, cx)
    } else {
        centre(app, &shown, live_count, &layout, cx)
    };
    let panel = super::panel::panel(app, &shown, &layout, cx);
    let side = (layout.sidebar || overlay).then(|| sidebar(app, Some(&shown.all), layout.side, cx));
    let body = div().flex_1().min_w_0().min_h_0().flex().relative().child(centre).child(panel);
    let frame = match side {
        Some(side) if overlay => div().flex_1().min_h_0().flex().child(
            body.child(
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .bottom_0()
                    .flex()
                    .shadow_lg()
                    .child(side)
                    .on_mouse_down_out(cx.listener(|app, _, w, cx| app.dispatch(view::Action::Repos(Action::Overlay(false)), w, cx))),
            ),
        ),
        Some(side) => div().flex_1().min_h_0().flex().child(side).child(body),
        None => div().flex_1().min_h_0().flex().child(body),
    };
    resizable(frame, &layout, true, cx)
}

fn sidebar<T: Desk>(app: &T, ranked: Option<&[Ranked]>, width: f32, cx: &mut Context<T>) -> Stateful<Div> {
    let ui = app.ui();
    let state = &ui.repos;
    let page = state.page;
    let show_page = |page: Page| view::Action::Repos(Action::Show(page));
    let memory = settings::memory(cx);
    let chips: Vec<Chip> = memory.map(|memory| memory.collections.iter().map(Chip::of).collect()).unwrap_or_default();
    let favourites = memory.map_or(0, |memory| memory.favourites().len());
    let recents = memory.map_or(0, |memory| memory.recents.len());
    let projects = memory.and_then(Memory::projects);
    let mut side = div()
        .id("overview-sidebar")
        .w(px(width))
        .h_full()
        .flex_shrink_0()
        .flex()
        .flex_col()
        .bg(rgb(palette().panel))
        .border_r_1()
        .border_color(rgb(palette().line))
        .overflow_y_scroll();
    if let Some(ranked) = ranked {
        let counts = counts(ranked);
        side = side.child(div().px_2().pt_3().pb_1().flex_shrink_0().child(state.filter.clone())).child(side_label("Show"));
        for (index, show) in Show::FIXED.iter().enumerate() {
            side = side.child(side_row(
                (show.id(), index),
                show.icon(),
                show.title(),
                Some(counts.of(show).to_string()),
                state.show == *show,
                false,
                view::Action::Repos(Action::Showing(show.clone())),
                cx,
            ));
        }
        let shared = checked_out(ranked);
        if !shared.is_empty() {
            side = side.child(side_label("Checked out"));
            for (index, (name, count)) in shared.into_iter().enumerate() {
                let show = Show::Branch(name.clone());
                side = side.child(
                    side_row(
                        ("overview-checked-out", index),
                        "branch",
                        name.clone(),
                        Some(count.to_string()),
                        state.show == show,
                        false,
                        view::Action::Repos(Action::Showing(show)),
                        cx,
                    )
                    .tooltip(kit::tip(format!("{name} is checked out in {}", repositories(count)))),
                );
            }
        }
    }
    let needs = overview::shared(cx).map(|model| {
        let overview = model.read(cx);
        chips
            .iter()
            .map(|chip| {
                let paths = memory.and_then(|memory| collections::find(&memory.collections, chip.id)).map(Collection::paths).unwrap_or_default();
                overview.needs(&paths).0
            })
            .collect::<Vec<usize>>()
    });
    side = side.child(side_label("Collections"));
    for (index, chip) in chips.iter().enumerate() {
        let id = chip.id;
        let icon = if chip.folder.is_some() { "folder" } else { "list" };
        let waiting = needs.as_ref().and_then(|needs| needs.get(index).copied()).unwrap_or(0);
        let tip = match &chip.folder {
            Some(folder) => format!("{}, linked to {}. Right-click for more.", repositories(chip.count), collections::homely(folder)),
            None => format!("{}. Right-click for more.", repositories(chip.count)),
        };
        let tip = match waiting {
            0 => tip,
            waiting => format!("{tip}\n{}.", super::needing(waiting)),
        };
        let count = match waiting {
            0 => chip.count.to_string(),
            waiting => format!("{waiting} · {}", chip.count),
        };
        side = side.child(
            side_row(("overview-collection", index), icon, chip.name.clone(), Some(count), page == Page::Collection(id), false, show_page(Page::Collection(id)), cx)
                .tooltip(kit::tip(tip))
                .drag_over::<Carried>(|style, _, _, _| style.bg(rgb(palette().selected)))
                .on_drop(cx.listener(move |app, carried: &Carried, w, cx| {
                    app.dispatch(view::Action::Collections(collections::Action::AddDropped(id, carried.paths.clone())), w, cx)
                }))
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |app, event: &MouseDownEvent, w, cx| {
                        cx.stop_propagation();
                        let menu = view::Menu::Object { target: Target::Collection(id), at: event.position };
                        app.dispatch(view::Action::Menu(Some(menu)), w, cx);
                    }),
                ),
        );
    }
    side = side
        .child(side_row("overview-new", "plus", "New collection…".to_owned(), None, page == Page::New, false, show_page(Page::New), cx))
        .child(side_label("Library"))
        .child(side_row("overview-library", "grid", "Everything".to_owned(), None, page == Page::Library(None), false, show_page(Page::Library(None)), cx))
        .child(side_row(
            "overview-favourites",
            "star",
            "Favourites".to_owned(),
            Some(favourites.to_string()),
            page == Page::Library(Some(Source::Favourites)),
            true,
            show_page(Page::Library(Some(Source::Favourites))),
            cx,
        ))
        .child(side_row(
            "overview-recent",
            "history",
            "Recent".to_owned(),
            Some(recents.to_string()),
            page == Page::Library(Some(Source::Recent)),
            true,
            show_page(Page::Library(Some(Source::Recent))),
            cx,
        ));
    side = match &projects {
        Some(folder) => {
            let count = if state.scanning() { "…".to_owned() } else { state.found.len().to_string() };
            let menu = |at| view::Action::Menu(Some(view::Menu::Object { target: Target::Projects, at }));
            side.child(
                side_row(
                    "overview-projects",
                    "folder",
                    format!("In {}", folder_name(folder)),
                    Some(count),
                    page == Page::Library(Some(Source::Projects)),
                    true,
                    show_page(Page::Library(Some(Source::Projects))),
                    cx,
                )
                .tooltip(kit::tip(format!("{}. FastKraken looks up to {DEPTH} folders deep and skips hidden folders. Right-click to look again, change or forget it.", folder.display())))
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |app, event: &MouseDownEvent, w, cx| {
                        cx.stop_propagation();
                        app.dispatch(menu(event.position), w, cx);
                    }),
                ),
            )
        }
        None => side.child(side_row(
            "overview-choose-projects",
            "folder",
            "Choose projects folder…".to_owned(),
            None,
            false,
            true,
            view::Action::Repos(Action::ChooseProjects),
            cx,
        )),
    };
    side.child(div().px_3().py_3().child(kit::muted("Collections are watched live while the Overview is open.")))
}

fn centre<T: Desk>(app: &T, shown: &Shown, total: usize, layout: &Layout, cx: &mut Context<T>) -> Div {
    let ui = app.ui();
    let state = &ui.repos;
    let projects = settings::memory(cx).and_then(Memory::projects);
    let collection = settings::memory(cx).and_then(|memory| shown_collection(ui, memory)).cloned();
    let title = match state.page {
        Page::Library(Some(source)) => heading(&source.section(), projects.as_deref()),
        _ => label(ui, cx),
    };
    let header = div()
        .flex()
        .items_center()
        .gap_2()
        .child(div().flex_shrink_0().text_size(px(20.)).font_weight(FontWeight::SEMIBOLD).child(title))
        .child(kit::muted(repositories(shown.all.len())));
    let info = match (&collection, state.page) {
        (Some(collection), _) => collection_row(collection, state.looking() == Some(collection.id), cx),
        (None, Page::Library(None) | Page::Library(Some(Source::Projects))) => projects_row(projects.as_deref(), state, cx),
        (None, Page::Library(Some(Source::Favourites))) => div().child(kit::muted("Star a repository in any list, or in its tab's menu, to keep it here.")),
        _ => div().child(kit::muted("The repositories you opened most recently.")),
    };
    let all_ticked = shown.all.iter().filter(|row| !row.row.missing && state.picked.contains(&row.row.path)).count();
    let ticked = shown.lines.iter().filter_map(Line::row).filter(|row| !row.row.missing && state.picked.contains(&row.row.path)).count();
    let hidden = all_ticked - ticked;
    let actions = (all_ticked > 0).then(|| {
        let said = match hidden {
            0 => kit::muted(format!("{ticked} ticked")).into_any_element(),
            hidden => div()
                .id("repos-ticked-hidden")
                .child(kit::muted(format!("{ticked} ticked · {hidden} hidden")))
                .tooltip(kit::tip("Ticked rows hidden by the filter are left out of Fetch, Pull, Open and Add to collection."))
                .into_any_element(),
        };
        div()
            .flex()
            .items_center()
            .gap_2()
            .child(said)
            .child(kit::btn("repos-pick-none", "Clear").ghost().small().tip("Untick every repository (Escape)").on(view::Action::Repos(Action::PickNone), cx))
            .child(kit::grow())
            .child(
                kit::btn("repos-collect", format!("Add {ticked} to collection"))
                    .icon("plus")
                    .trailing("chevron-down")
                    .ghost()
                    .small()
                    .tip("Add the ticked repositories to a collection, or make a new one of them. A repository can be in more than one collection.")
                    .menu(|at| view::Action::Menu(Some(view::Menu::Object { target: Target::Ticked, at })), cx),
            )
    });
    let footer = footer(app, shown, collection.as_ref(), total, cx);
    let table = table(app, shown, collection.as_ref(), layout, cx);
    let collection = collection.as_ref();
    div()
        .flex_1()
        .min_w_0()
        .min_h_0()
        .flex()
        .flex_col()
        .gap_3()
        .px_4()
        .pt_4()
        .pb_3()
        .child(header)
        .child(info)
        .children(actions)
        .child(
            div()
                .id("repos-table-area")
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .gap_3()
                .child(kit::pointer(cx.listener(|app, hovered: &bool, w, cx| app.dispatch(view::Action::Repos(Action::Hover(*hovered)), w, cx))))
                .when_some(collection.map(|collection| collection.id), |area, id| {
                    area.drag_over::<ExternalPaths>(|style, _, _, _| style.border_color(rgb(palette().accent)).border_dashed())
                        .border_1()
                        .border_color(kit::clear())
                        .rounded(px(RADIUS))
                        .on_drop(cx.listener(move |app, dropped: &ExternalPaths, w, cx| {
                            let paths = dropped.paths().to_vec();
                            app.dispatch(view::Action::Collections(collections::Action::AddDropped(id, paths)), w, cx)
                        }))
                })
                .child(table)
                .children(footer),
        )
}

fn footer<T: Desk>(app: &T, shown: &Shown, collection: Option<&Collection>, total: usize, cx: &mut Context<T>) -> Option<Div> {
    let state = &app.ui().repos;
    if state.held.is_some() && shown.moved {
        let why = if state.report {
            "while the report is open"
        } else if state.running() {
            "while repositories are busy"
        } else {
            "while the pointer is over the list"
        };
        return Some(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(kit::muted(format!("Order kept {why}. Some rows would move.")))
                .child(kit::btn("repos-resort", "Re-sort").ghost().small().icon("sort").on(view::Action::Repos(Action::Resort), cx)),
        );
    }
    let said = match collection {
        Some(_) => (total > overview::LIVE).then(|| {
            format!("{total} repositories are in collections. The first {} are watched live; the others are checked when shown and every 30 minutes.", overview::LIVE)
        }),
        None => Some("The Library is checked each time it is shown, not watched live. Add repositories to a collection to watch them.".to_owned()),
    };
    said.map(kit::muted)
}

fn header_cell(width: Option<f32>, text: &'static str) -> Div {
    let cell = match width {
        Some(width) => div().w(px(width)).flex_shrink_0(),
        None => div().flex_1().min_w(px(STATE)),
    };
    cell.min_w_0().overflow_hidden().whitespace_nowrap().text_size(px(TEXT_TINY)).font_weight(FontWeight::SEMIBOLD).text_color(rgb(palette().text_3)).child(text)
}

fn table<T: Desk>(app: &T, shown: &Shown, collection: Option<&Collection>, layout: &Layout, cx: &mut Context<T>) -> Div {
    let ui = app.ui();
    let state = &ui.repos;
    let (sizes, _) = widths(layout);
    let paths: Vec<PathBuf> = shown.lines.iter().filter_map(Line::row).filter(|row| !row.row.missing).map(|row| row.row.path.clone()).collect();
    let all_ticked = !paths.is_empty() && paths.iter().all(|path| state.picked.contains(path));
    let some_ticked = !all_ticked && paths.iter().any(|path| state.picked.contains(path));
    let tick_all = if all_ticked { Action::PickNone } else { Action::TickAll };
    let head_box = if some_ticked {
        div()
            .size(px(14.))
            .flex()
            .flex_shrink_0()
            .items_center()
            .justify_center()
            .rounded(px(3.5))
            .border_1()
            .border_color(rgb(palette().accent))
            .bg(rgb(palette().accent_fill))
            .child(div().w(px(8.)).h(px(2.)).rounded(px(1.)).bg(rgb(palette().accent_ink)))
    } else {
        kit::checkbox(all_ticked)
    };
    let head = div()
        .h(px(ROW))
        .flex_shrink_0()
        .px_2()
        .flex()
        .items_center()
        .gap(px(GAP))
        .border_b_1()
        .border_color(rgb(palette().line))
        .child(
            div()
                .id("repos-tick-all")
                .w(px(TICK))
                .h(px(TICK))
                .flex()
                .flex_shrink_0()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .tooltip(kit::tip(if all_ticked { "Untick every row" } else { "Tick every row shown (⌘A)" }))
                .child(head_box)
                .on_click(cx.listener(move |app, _, w, cx| app.dispatch(view::Action::Repos(tick_all.clone()), w, cx))),
        )
        .child(header_cell(Some(sizes.repo), "Repository"))
        .child(header_cell(None, "State"))
        .child(header_cell(Some(sizes.branch), "Branch"))
        .child(header_cell(Some(sizes.sync), "Sync"))
        .child(header_cell(Some(sizes.changes), "Changes"))
        .when(layout.request, |d| d.child(header_cell(Some(REQUEST), "Pull request")))
        .when(layout.last, |d| d.child(header_cell(Some(LAST), "Last")))
        .when(layout.fetched, |d| d.child(header_cell(Some(FETCHED), "Fetched")));
    let filter = filter_text(ui, cx);
    let body = if shown.all.is_empty() {
        let empty = match collection {
            Some(collection) => match collection.folder() {
                Some(folder) => format!(
                    "No repositories within three folders of {} yet. Ones cloned there join {}.",
                    collections::homely(&folder),
                    collection.name
                ),
                None => format!(
                    "No repositories in {} yet. Tick some in the Library and choose Add to collection, or use Add to collection in a repository tab's menu.",
                    collection.name
                ),
            },
            None => "Repositories you open, star or keep in your projects folder are listed here.".to_owned(),
        };
        let offers = collection.filter(|collection| collection.folder().is_none()).map(|collection| {
            div()
                .flex()
                .gap_2()
                .child(
                    kit::btn("repos-empty-library", "Add repositories…")
                        .small()
                        .icon("plus")
                        .tip("Show the Library, tick repositories there and choose Add to collection")
                        .on(view::Action::Repos(Action::Show(Page::Library(None))), cx),
                )
                .child(
                    kit::btn("repos-empty-projects", "Choose projects folder…")
                        .small()
                        .ghost()
                        .icon("folder")
                        .tip("Choose the folder that holds your repositories; they are listed in the Library")
                        .on(view::Action::Repos(Action::ChooseProjects), cx),
                )
                .child(kit::muted(format!("Or drop repository folders here to add them to {}.", collection.name)))
        });
        div()
            .min_h(px(ROW * 3.))
            .px_3()
            .py_3()
            .flex()
            .flex_col()
            .justify_center()
            .gap_2()
            .child(kit::muted(empty))
            .children(offers)
            .into_any_element()
    } else if shown.lines.is_empty() {
        let said = match (filter.is_empty(), &state.show) {
            (false, Show::All) => format!("No repository matches “{filter}”."),
            (false, show) => format!("{} No repository there matches “{filter}”.", show.empty()),
            (true, show) => show.empty(),
        };
        div()
            .h(px(ROW * 3.))
            .px_3()
            .flex()
            .items_center()
            .gap_2()
            .child(kit::muted(said))
            .child(kit::btn("repos-clear-filter", "Clear filter").ghost().small().on(view::Action::Repos(Action::ClearFilter), cx))
            .into_any_element()
    } else {
        let lines = Rc::new(shown.lines.clone());
        let carried: Rc<Vec<PathBuf>> =
            Rc::new(shown.lines.iter().filter_map(Line::row).filter(|row| !row.row.missing && state.picked.contains(&row.row.path)).map(|row| row.row.path.clone()).collect());
        let count = lines.len();
        let layout = *layout;
        let scroll = state.scroll.clone();
        div()
            .id("repos-table")
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(
                uniform_list(
                    "repos-list",
                    count,
                    cx.processor(move |app, range: Range<usize>, _, cx| {
                        let visible: Vec<PathBuf> = range.clone().filter_map(|index| lines.get(index).and_then(Line::row)).map(|row| row.row.path.clone()).collect();
                        overview::visible(visible, cx);
                        let model = overview::model(cx);
                        let now = view::now();
                        let instant = Instant::now();
                        let state = &app.ui().repos;
                        range
                            .filter_map(|index| lines.get(index).map(|line| (index, line)))
                            .map(|(index, line)| match line {
                                Line::Heading(section, count) => heading_line(index, *section, *count),
                                Line::Row(ranked) => {
                                    let step = state.batch.as_ref().and_then(|batch| batch.step(&ranked.row.path).map(|step| (batch.kind, step)));
                                    let overview = model.read(cx);
                                    let record = overview.cache().record(&ranked.row.path);
                                    let shown = cells(ranked, record, step, now);
                                    let slow = record.and_then(Record::slow);
                                    let notes = record.map(|record| record.notes(instant, overview.pace())).unwrap_or_default();
                                    let said = tip(ranked, &shown.detail, slow, &notes);
                                    let marks = (state.picked.contains(&ranked.row.path), state.focus.as_ref() == Some(&ranked.row.path));
                                    let next = next_action(ranked, &super::panel::offered(state, record, ranked.row.missing));
                                    let row = table_row(ranked, index, shown, (slow.is_some(), said, next), marks, &layout, cx);
                                    match ranked.row.missing {
                                        true => row,
                                        false => {
                                            let paths = if marks.0 { carried.to_vec() } else { vec![ranked.row.path.clone()] };
                                            let label = match paths.len() {
                                                1 => ranked.row.name.clone(),
                                                count => repositories(count),
                                            };
                                            row.on_drag(Carried { paths }, move |_, grabbed, _, cx| cx.new(|_| Preview { label: label.clone(), grabbed }))
                                        }
                                    }
                                }
                            })
                            .collect::<Vec<_>>()
                    }),
                )
                .track_scroll(&scroll)
                .flex_1()
                .min_h_0(),
            )
            .child(kit::scrollbar("repos-scrollbar", &scroll))
            .into_any_element()
    };
    let loading = (!shown.sectioned).then(|| {
        div().px_3().py_1().border_t_1().border_color(rgb(palette().line)).child(kit::muted(format!("Checking {}…", repositories(shown.all.len()))))
    });
    div()
        .flex_1()
        .min_h_0()
        .flex()
        .flex_col()
        .rounded(px(RADIUS))
        .border_1()
        .border_color(rgb(palette().line))
        .bg(rgb(palette().panel))
        .overflow_hidden()
        .child(head)
        .child(body)
        .children(loading)
}

fn heading_line(index: usize, section: Section, count: usize) -> Stateful<Div> {
    let ink = match section {
        Section::Needs => palette().deleted,
        Section::Worth => palette().text,
        Section::Quiet | Section::Unread => palette().text_2,
    };
    div()
        .id(("repos-heading", index))
        .w_full()
        .h(px(ROW))
        .px_3()
        .flex()
        .items_center()
        .gap_2()
        .bg(rgb(palette().canvas))
        .child(div().flex_shrink_0().text_size(px(TEXT_SMALL)).font_weight(FontWeight::SEMIBOLD).text_color(rgb(ink)).child(section.title()))
        .child(div().flex_shrink_0().text_size(px(TEXT_TINY)).text_color(rgb(palette().text_3)).child(count.to_string()))
        .child(kit::fit(section.subtitle()).size(TEXT_TINY).color(palette().text_3).grow())
}

fn cell(width: f32, text: Option<String>, ink: u32) -> Div {
    let cell = div().w(px(width)).flex_shrink_0().min_w_0().flex();
    match text {
        Some(text) => cell.child(kit::fit(text).size(TEXT_SMALL).color(ink).grow()),
        None => cell.child(kit::fit("—").size(TEXT_SMALL).color(palette().text_3)),
    }
}

fn table_row<T: Desk>(
    ranked: &Ranked,
    index: usize,
    cells: Cells,
    (slow, tip, next): (bool, String, Option<(&'static str, Action)>),
    (picked, focused): (bool, bool),
    layout: &Layout,
    cx: &Context<T>,
) -> Stateful<Div> {
    let row = &ranked.row;
    let (sizes, state_width) = widths(layout);
    let model = overview::shared(cx);
    let record = model.as_ref().and_then(|model| model.read(cx).cache().record(&row.path));
    let hosting = record.and_then(|record| {
        let row = record.hosted()?;
        let ink = if row.stale(view::now()) { palette().text_3 } else {
            match row.checks().map(|checks| checks.state) {
                Some(crate::github::RunState::Failed) => palette().deleted,
                Some(crate::github::RunState::Running) => palette().accent,
                Some(crate::github::RunState::Passed) => palette().added,
                _ => palette().text_2,
            }
        };
        let label = row.request_text().or_else(|| row.checks_text())?;
        Some((label, ink, row.checks_text()))
    });
    let (state_text, state_tint) = cells.state;
    let state_text = if state_width < 280. { cells.short_state.unwrap_or(state_text) } else { state_text };
    let state_ink = state_tint.map_or(palette().text_3, tint);
    let path = row.path.clone();
    let pick = row.path.clone();
    let menu_path = row.path.clone();
    let name_ink = if ranked.muted { palette().text_3 } else { palette().text };
    let severity = ranked.condition().and_then(Condition::dot).map(|ink| div().size(px(6.)).flex_shrink_0().rounded_full().bg(rgb(tint(ink))));
    let dot = ranked.unseen.then(|| {
        div()
            .id(("repos-unseen", index))
            .size(px(6.))
            .flex_shrink_0()
            .rounded_full()
            .bg(rgb(palette().accent))
            .tooltip(kit::tip("Changed since you looked"))
    });
    let repository = div()
        .w(px(sizes.repo))
        .flex_shrink_0()
        .min_w_0()
        .flex()
        .items_center()
        .gap_1()
        .children(severity)
        .child(kit::fit(row.name.clone()).size(TEXT_SMALL).weight(FontWeight::MEDIUM).color(name_ink))
        .children(dot)
        .child(kit::grow())
        .when(record.is_some_and(Record::network_volume), |d| d.child(kit::icon("globe").size(px(11.)).flex_shrink_0().text_color(rgb(palette().text_3))))
        .when(ranked.kept, |d| d.child(kit::icon("pin").size(px(11.)).flex_shrink_0().text_color(rgb(palette().text_3))))
        .when(ranked.muted, |d| d.child(kit::icon("eye-off").size(px(11.)).flex_shrink_0().text_color(rgb(palette().text_3))))
        .when(row.favourite, |d| d.child(kit::icon("star-filled").size(px(11.)).flex_shrink_0().text_color(rgb(palette().accent))));
    let state = div()
        .flex_1()
        .min_w(px(STATE))
        .flex()
        .items_center()
        .gap_1()
        .children(ranked.condition().and_then(Condition::icon).map(|icon| kit::icon(icon).size(px(11.)).flex_shrink_0().text_color(rgb(state_ink))))
        .child(kit::fit(state_text).size(TEXT_SMALL).color(state_ink).grow())
        .when(slow, |d| d.child(kit::icon("history").size(px(11.)).flex_shrink_0().text_color(rgb(palette().text_3))))
        .when_some(next, |d, (label, action)| {
            d.child(
                div()
                    .flex_shrink_0()
                    .when(!focused, |d| d.invisible().group_hover("repos-row", |s| s.visible()))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(kit::btn(("repos-next", index), label).small().ghost().tip(format!("{label} {}", row.name)).on(view::Action::Repos(action), cx)),
            )
        });
    kit::row(("repos-row", index), focused)
        .group("repos-row")
        .h(px(ROW))
        .px_2()
        .gap(px(GAP))
        .when(row.missing, |d| d.opacity(0.55))
        .tooltip(kit::tip(tip))
        .child(
            div()
                .id(("repos-pick", index))
                .size(px(TICK))
                .flex()
                .flex_shrink_0()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .child(kit::checkbox(picked))
                .on_click(cx.listener(move |app, _, w, cx| {
                    cx.stop_propagation();
                    app.dispatch(view::Action::Repos(Action::Pick(pick.clone())), w, cx)
                })),
        )
        .child(repository)
        .child(state)
        .child(cell(sizes.branch, cells.branch, palette().text_2))
        .child(cell(sizes.sync, cells.sync.map(|text| sync_text(text, sizes.sync)), palette().text_2))
        .child(cell(sizes.changes, cells.changes, if ranked.changed { palette().modified } else { palette().text_3 }))
        .when(layout.request, |d| {
            let (label, ink, note) = hosting.map_or((None, palette().text_3, None), |(label, ink, note)| (Some(label), ink, note));
            match note {
                Some(note) => d.child(div().id(("repos-pr", index)).tooltip(kit::tip(note)).child(cell(REQUEST, label, ink))),
                None => d.child(cell(REQUEST, label, ink)),
            }
        })
        .when(layout.last, |d| d.child(cell(LAST, cells.last, palette().text_3)))
        .when(layout.fetched, |d| {
            let ink = if cells.stale { palette().modified } else { palette().text_3 };
            d.child(cell(FETCHED, cells.fetched.or_else(|| cells.stale.then(|| "—".to_owned())), ink))
        })
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(move |app, event: &MouseDownEvent, w, cx| {
                cx.stop_propagation();
                app.dispatch(view::Action::Repos(Action::Focus(menu_path.clone())), w, cx);
                let menu = view::Menu::Object { target: Target::Row(menu_path.clone()), at: event.position };
                app.dispatch(view::Action::Menu(Some(menu)), w, cx);
            }),
        )
        .on_click(cx.listener(move |app, event: &gpui::ClickEvent, w, cx| {
            let held = event.modifiers();
            let action = match event.click_count() {
                count if count > 1 => Action::OpenRepository(path.clone()),
                _ if held.platform => Action::Pick(path.clone()),
                _ if held.shift => Action::TickRange(path.clone()),
                _ => Action::Focus(path.clone()),
            };
            app.dispatch(view::Action::Repos(action), w, cx)
        }))
}

pub(crate) fn next_action(ranked: &Ranked, offers: &[super::panel::Offered; 3]) -> Option<(&'static str, Action)> {
    let path = ranked.row.path.clone();
    let run = |kind: Kind| offers.iter().find(|offer| offer.kind == kind && offer.blocked.is_none()).map(|_| Action::RunOn(kind, vec![path.clone()]));
    match ranked.condition()? {
        Condition::ChecksFailed | Condition::ChecksRunning => Some(("View checks", Action::OpenChecks(path))),
        Condition::SignIn => Some(("Sign in…", Action::SignIn(path))),
        Condition::Offline | Condition::FetchFailed => run(Kind::Fetch).map(|action| ("Retry", action)),
        Condition::Behind => run(Kind::Pull).map(|action| ("Pull", action)),
        Condition::Ahead => run(Kind::Push).map(|action| ("Push", action)),
        Condition::Quiet | Condition::Missing | Condition::Unopenable | Condition::Unanswered => None,
        _ => Some(("Open", Action::OpenRepository(path))),
    }
}

pub(crate) fn scroll_to(ui: &Ui, lines: &[Line], path: &Path) {
    if let Some(at) = lines.iter().position(|line| line.row().is_some_and(|row| row.row.path == path)) {
        ui.repos.scroll.scroll_to_item(at, ScrollStrategy::Center);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::overview::fetch::{Asked, Fetched, Trouble};
    use crate::repos::Section as Kept;
    use std::sync::Arc;

    #[test]
    fn the_fetched_cell_gives_the_last_success_and_warns_when_old_or_failing() {
        let now = 1_800_000_000;
        let facts = |entry: Option<Fetched>, fetching: bool| {
            let mut record = Record::default();
            record.fetch = entry.map(Arc::new);
            record.fetching = fetching;
            let facts = fetch_facts(Some(&record), now);
            (facts.cell(now), facts.line(now), facts.stale)
        };
        let entry = |at: Option<i64>, trouble: Option<Trouble>| Fetched { dir: b"/r/a/.git".to_vec(), at, tried: at, trouble, failures: 1, noted: now };
        let text = |cell: &str, line: &str| (Some(cell.to_owned()), Some(line.to_owned()));
        let shown = |(cell, line, stale): (Option<String>, Option<String>, bool)| ((cell, line), stale);
        assert_eq!(facts(None, false), (None, None, false));
        assert_eq!(shown(facts(Some(entry(Some(now - 30), None)), false)), (text("now", "Fetched just now"), false));
        assert_eq!(shown(facts(Some(entry(Some(now - 240), None)), false)), (text("4m", "Fetched 4m ago"), false), "the same age format as Last");
        assert_eq!(shown(facts(Some(entry(Some(now - 7_200), None)), false)), (text("2h", "Fetched 2h ago"), true), "older than an hour");
        let offline = Some(Trouble::Offline { host: None });
        assert_eq!(shown(facts(Some(entry(Some(now - 240), offline.clone())), false)), (text("4m", "Fetched 4m ago"), true), "a failing row keeps its last success");
        assert_eq!(facts(Some(entry(None, offline.clone())), false), (None, None, true), "and warns without one");
        assert_eq!(shown(facts(Some(entry(Some(now - 7_200), offline)), true)), (text("Fetching…", "Fetching…"), false));
    }

    #[test]
    fn remote_facts_say_which_fetch_they_come_from_and_a_row_never_fetched_is_not_up_to_date() {
        use crate::overview::{State, Summary, probe::Changes};
        let now = 1_800_000_000;
        let summary = Summary {
            head: None,
            place: Place::Branch("main".into()),
            upstream: Some("origin/main".into()),
            sync: Some((0, 0)),
            stashes: 0,
            stashed: None,
            unpublished: false,
            changes: Changes::default(),
            operation: None,
            commits: Vec::new(),
        };
        let live = |entry: &Fetched| {
            let mut record = Record::default();
            record.state = Some(State::Ready(summary.clone()));
            record.fetch = Some(Arc::new(entry.clone()));
            crate::repos::live(&listed("Fen"), Some(&record), None, now)
        };
        let mut entry = Fetched::new(Path::new("/r/Fen/.git"));
        entry.note(Err(Trouble::SignIn { asked: Asked::Key { host: "github.com".into() } }), now);
        let never = live(&entry);
        assert_eq!(never.sync.map(|(text, _)| text).as_deref(), Some("Unknown"));
        assert!(never.detail.contains(&"Tracks origin/main, and matches it, but no fetch has reached the remote yet".to_owned()), "{:?}", never.detail);
        assert_eq!(sync_text("Unknown".into(), 40.), "?");
        let mut once = Fetched::new(Path::new("/r/Fen/.git"));
        once.note(Err(Trouble::Offline { host: None }), now);
        assert_eq!(live(&once).sync.map(|(text, _)| text).as_deref(), Some("Up to date"), "one failed fetch does not yet doubt the remote facts");
        entry.note(Ok(()), now - 60);
        let fetched = live(&entry);
        assert_eq!(fetched.sync.map(|(text, _)| text).as_deref(), Some("Up to date"));
        assert!(fetched.detail.iter().any(|line| line.starts_with("Tracks origin/main, and matches it, as of the fetch ")), "{:?}", fetched.detail);
    }

    fn listed(name: &str) -> Listed {
        Listed {
            path: PathBuf::from(format!("/r/{name}")),
            name: name.to_owned(),
            parent: "~/r".to_owned(),
            section: Kept::Collection("Work".to_owned()),
            favourite: false,
            missing: false,
            open: false,
        }
    }

    fn row(name: &str, condition: Option<Condition>) -> Ranked {
        Ranked {
            row: listed(name),
            verdict: condition.map(|condition| Verdict::new(condition, format!("{condition:?}"))),
            kept: false,
            muted: false,
            unseen: false,
            branch: Some("main".to_owned()),
            ahead: 0,
            behind: 0,
            changed: false,
            activity: 0,
        }
    }

    fn names(lines: &[Line]) -> Vec<String> {
        lines
            .iter()
            .map(|line| match line {
                Line::Heading(section, count) => format!("{}:{count}", section.title()),
                Line::Row(row) => row.row.name.clone(),
            })
            .collect()
    }

    #[test]
    fn rows_group_into_sections_with_counts_and_a_held_order_keeps_rows_where_they_were() {
        let rows = vec![
            row("ash", Some(Condition::Quiet)),
            row("birch", Some(Condition::Behind)),
            row("cedar", Some(Condition::Conflicted)),
            row("dogwood", Some(Condition::Changed)),
        ];
        let live = lines(rows.clone(), true, None);
        assert_eq!(names(&live), ["Needs you:1", "cedar", "Worth a look:2", "birch", "dogwood", "All quiet:1", "ash"]);
        assert_eq!(names(&lines(rows.clone(), false, None)), ["ash", "birch", "cedar", "dogwood"]);
        let held = snapshot(&rows);
        let mut later = rows.clone();
        later[0].verdict = Some(Verdict::new(Condition::Missing, "gone"));
        later[2].verdict = Some(Verdict::new(Condition::Quiet, "fine"));
        assert_eq!(names(&lines(later.clone(), true, Some(&held))), ["Needs you:1", "cedar", "Worth a look:2", "birch", "dogwood", "All quiet:1", "ash"]);
        assert_eq!(names(&lines(later, true, None)), ["Needs you:1", "ash", "Worth a look:2", "birch", "dogwood", "All quiet:1", "cedar"]);
    }

    #[test]
    fn filters_count_every_row_and_branches_checked_out_twice_are_offered() {
        let mut rows = vec![row("ash", Some(Condition::Quiet)), row("birch", Some(Condition::Behind)), row("cedar", Some(Condition::Paused))];
        rows[1].behind = 3;
        rows[1].changed = true;
        rows[2].ahead = 1;
        rows[2].branch = Some("topic".to_owned());
        let counted = counts(&rows);
        assert_eq!(counted, Counts { all: 3, needs: 1, worth: 1, changes: 1, behind: 1, ahead: 1 });
        assert_eq!(checked_out(&rows), [("main".to_owned(), 2)]);
        assert!(rows[2].shows(&Show::Branch("topic".to_owned())) && !rows[0].shows(&Show::Branch("topic".to_owned())));
        assert!(rows[1].matches("BIR") && rows[1].matches("  ") && rows[1].matches("main") && !rows[1].matches("cedar"));
        assert!(rows[0].matches("/r/ash"));
    }

    #[test]
    fn narrow_windows_hide_the_sidebar_then_drop_columns_and_the_reason_keeps_its_room() {
        let widest = layout(1600., None);
        assert!(widest.request && widest.fetched && widest.last);
        let wide = layout(1440., None);
        assert_eq!((wide.sidebar, wide.panel, wide.table), (true, PANEL, 880.));
        assert!(wide.fetched && wide.last && !wide.request);
        let usual = layout(1180., None);
        assert_eq!((usual.sidebar, usual.panel, usual.table), (true, PANEL_NARROW, 660.));
        assert!(!usual.fetched && !usual.last && !usual.request);
        let small = layout(1099., None);
        assert_eq!((small.sidebar, small.table), (false, 799.));
        assert!(!small.request && !small.last && !small.fetched);
        let least = layout(860., None);
        assert!(!least.sidebar && !least.request && !least.last);
        for window in [1600., 1440., 1180., 1099.] {
            let (sizes, state) = widths(&layout(window, None));
            assert!(state >= STATE_ROOM - 0.5, "{window}: {sizes:?} {state}");
        }
        assert_eq!(widths(&wide), (Widths { repo: 150., branch: 110., sync: 62., changes: 78. }, 260.));
        let (usual, _) = widths(&usual);
        assert!(usual.sync == 62. && usual.changes == 78. && usual.branch < 110. && usual.repo < 150. && usual.branch > 64., "{usual:?}");
        let (least, state) = widths(&least);
        assert!(state > STATE && least.sync < 62., "{least:?} {state}");
        assert_eq!((sync_text("Up to date".into(), least.sync), sync_text("↑2".into(), least.sync)), ("✓".to_owned(), "↑2".to_owned()));
        assert_eq!(sync_text("Up to date".into(), 62.), "Up to date");
    }

    #[test]
    fn dragged_sides_keep_the_table_its_room_and_shrink_with_the_window() {
        let wide = layout(1600., None);
        let sides = wide.sides().dragged(Edge::Panel, 1600., true, 1000.);
        assert_eq!(sides, Sides { sidebar: SIDEBAR, panel: 600. });
        let drawn = layout(1600., Some(sides));
        assert_eq!((drawn.side, drawn.panel, drawn.table), (SIDEBAR, 600., 780.));
        assert!(!drawn.request && !drawn.fetched && !drawn.last);
        assert_eq!(sides.dragged(Edge::Panel, 1600., true, 0.).panel, PANEL_MAX);
        assert_eq!(sides.dragged(Edge::Panel, 1300., true, 0.).panel, 1300. - TABLE_MIN - SIDEBAR);
        assert_eq!(sides.dragged(Edge::Panel, 1600., true, 1590.).panel, PANEL_MIN);
        assert_eq!(sides.dragged(Edge::Sidebar, 1600., true, 330.).sidebar, 330.);
        assert_eq!(sides.dragged(Edge::Sidebar, 1600., true, 900.).sidebar, SIDEBAR_MAX);
        assert_eq!(sides.dragged(Edge::Sidebar, 1300., true, 400.).sidebar, 1300. - TABLE_MIN - 600.);
        assert_eq!(sides.dragged(Edge::Sidebar, 1600., true, 20.).sidebar, SIDEBAR_MIN);
        let wider = Sides { sidebar: SIDEBAR_MAX, panel: PANEL_MAX };
        let small = layout(1180., Some(wider));
        assert!((small.table - TABLE_MIN).abs() < 0.01 && small.side < SIDEBAR_MAX && small.panel < PANEL_MAX, "{small:?}");
        assert!(small.side > SIDEBAR_MIN && small.panel > PANEL_MIN, "{small:?}");
        let narrow = layout(1000., Some(wider));
        assert!(!narrow.sidebar && (narrow.panel - (1000. - TABLE_MIN)).abs() < 0.01 && narrow.side == SIDEBAR_MAX, "{narrow:?}");
        assert_eq!(layout(1600., Some(Sides::default())), layout(1600., None));
        let odd = Sides { sidebar: f32::NAN, panel: 5_000. }.sanitized();
        assert_eq!(odd, Sides { sidebar: SIDEBAR, panel: PANEL_MAX });
    }

    #[test]
    fn rebase_conflicts_keep_the_step_in_the_compact_reason_and_the_full_tooltip() {
        use crate::overview::{Operation, State, Summary, probe::Changes};
        let mut record = Record::default();
        record.state = Some(State::Ready(Summary {
            head: Some("abc".into()),
            place: Place::Detached(None),
            upstream: None,
            sync: None,
            stashes: 0,
            stashed: None,
            unpublished: false,
            changes: Changes { conflicted: 1, ..Changes::default() },
            operation: Some(Operation { kind: crate::operation::Kind::Rebase, branch: Some("topic".into()), step: Some((2, 4)) }),
            commits: Vec::new(),
        }));
        let now = 1_800_000_000;
        let ranked = judged(listed("cedar"), Some(&record), false, CONFIRM, now);
        let cell = cells(&ranked, Some(&record), None, now);
        assert_eq!(cell.short_state.as_deref(), Some("Rebase conflict · 2/4"));
        assert!(tip(&ranked, &cell.detail, None, &[]).contains("Rebase stopped on a conflict · step 2 of 4"));
        assert!(cells(&ranked, Some(&record), Some((Kind::Fetch, &Step::Running)), now).short_state.is_none());
    }

    #[test]
    fn rows_wait_for_a_first_check_or_a_second_before_they_are_sorted() {
        let rows = vec![row("ash", Some(Condition::Quiet)), row("birch", None)];
        let now = Instant::now();
        assert!(!settled(Some(now), &rows, now));
        assert!(!settled(Some(now), &rows, now + Duration::from_secs(5)));
        assert!(settled(Some(now), &rows, now + SETTLE));
        assert_eq!(names(&lines(rows.clone(), true, None)), ["All quiet:1", "ash", "Checking:1", "birch"]);
        assert!(settled(Some(now), &rows[..1], now));
        assert!(settled(None, &rows, now));
    }
}
