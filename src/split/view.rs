use super::{
    Source, Split,
    build::trees,
    editor::{Count, Editor, Goal, Listed, Row, To, counted},
    plan::{Mended, Part, Plan},
    proposal::{self, Desk as Proposals, Proposal, Step},
    proposal_page,
};
use crate::{
    Tab,
    commands::{self, Availability, Command, Entry, Group, Target, busy, operating},
    compare::Rev,
    diff_doc::{self, DiffDoc, Kind, PatchState},
    file_history::Back,
    guard::Seen,
    kit,
    notice::short,
    prompt::{self, Answer, Field, Spec},
    repository::{DiffOptions, Repository},
    settings, syntax,
    theme::*,
    view::{self, Desk, DiffLayout, Menu, Selection, Ui},
};
use gpui::{
    Context, Div, FontWeight, MouseButton, MouseDownEvent, Pixels, Point, ScrollHandle, ScrollStrategy, SharedString, Stateful,
    UniformListScrollHandle, Window, div, prelude::*, rgb, uniform_list,
};
use crate::theme::px;
use std::{
    fmt,
    ops::Range,
    path::PathBuf,
    sync::{Arc, Mutex},
};

const KEYED: &str = "SplitCommit && !CommitField";
const ROW_HEIGHT: f32 = 30.;
const MESSAGE_HEIGHT: f32 = 220.;
const MESSAGE_SHARE: f32 = 0.42;
const LEAD: usize = 3;
const GROUPED: usize = 16;
const NAMED: usize = 3;
const APPLYING: &str = "The commit is being split";
const NO_ROW: &str = "Select a file or a change to move it";
const UNSHOWN: &str = "This file was hidden, so the model was not shown it. Move it into a commit, or into a new one.";
const NO_COMMIT: &str = "Select a commit first";
const FIRST: &str = "The first commit has none before it to join";
const NOT_EMPTY: &str = "Only a commit without changes can be removed. Move its changes or join it instead";
const NOTHING_TO_UNDO: &str = "Nothing has been edited yet";
const NOTHING_TO_REDO: &str = "No edit has been undone";
const FINISH: &str = "Finish or cancel the split first";
const PROMISE: &str = "The result is identical to the original commit. The commits in between have not been built or tested.";
const UNPLACED: &str = "These changes are not in any commit yet. Move to… puts all of them into one commit, or into a new one. Select a file or change to move only that.";
const ONE_UNPLACED: &str = "This is not in any commit yet. Move it into one, or into a new one. Select Not placed above to move everything there at once.";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Pop {
    Commit,
    Move,
}

#[derive(Clone, Debug)]
pub(crate) enum Action {
    Highlight(usize),
    Step(isize),
    Toggle(usize),
    Sideways(bool),
    Choose,
    Edit(Option<usize>),
    Pop { what: Pop, row: Option<usize>, at: Option<Point<Pixels>> },
    Move(To),
    Drop { row: usize, onto: usize },
    Shift(isize),
    Join,
    Remove,
    Undo,
    Redo,
    Cancel,
    Apply,
    Propose(String),
    Again,
    Ask(Step),
}

impl Action {
    pub(crate) fn writes(&self) -> bool {
        matches!(self, Action::Apply | Action::Propose(_) | Action::Again | Action::Ask(Step::Plan))
    }
}

pub(crate) enum Leaving {
    View,
    Tab,
    Open(crate::tabs::Then),
}

impl fmt::Debug for Leaving {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::View => out.write_str("View"),
            Self::Tab => out.write_str("Tab"),
            Self::Open(_) => out.write_str("Open"),
        }
    }
}

#[derive(Debug)]
pub(crate) enum Ask {
    Message { part: usize, summary: String, body: String, added: Vec<String> },
    Discard(Leaving),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Focus {
    place: Option<usize>,
    file: Option<usize>,
}

#[derive(Clone, Copy)]
struct Asked {
    ticket: u64,
    focus: Focus,
    revision: u64,
}

#[derive(Default)]
struct Preview {
    trees: Vec<String>,
    revision: u64,
    shown: Option<(Focus, u64)>,
    reading: bool,
    placed: bool,
}

impl Preview {
    fn current(&self, focus: Focus) -> bool {
        self.shown == Some((focus, self.revision))
    }

    fn changed(&mut self, first: usize) {
        self.trees.truncate(first);
        self.revision += 1;
        if let Some((focus, revision)) = self.shown.as_mut()
            && *revision == self.revision - 1
            && focus.place.is_some_and(|place| place < first)
        {
            *revision = self.revision;
        }
    }

    fn landed(&mut self, asked: Asked, latest: u64, trees: Vec<String>) -> bool {
        if self.revision == asked.revision && self.trees.len() < trees.len() {
            self.trees = trees;
        }
        if asked.ticket != latest {
            return false;
        }
        self.reading = false;
        self.shown = Some((asked.focus, asked.revision));
        true
    }
}

struct Open {
    editor: Editor,
    back: Back,
    scroll: UniformListScrollHandle,
    message: ScrollHandle,
    applying: bool,
    preview: Preview,
}

#[derive(Default)]
pub(crate) struct State {
    open: Option<Open>,
    ticket: u64,
    pub(super) desk: Proposals,
}

impl State {
    pub(crate) fn open(&self) -> bool {
        self.open.is_some()
    }

    pub(crate) fn engaged(&self) -> bool {
        self.open() || self.page().is_some()
    }

    pub(crate) fn page(&self) -> Option<&Proposal> {
        self.desk.page()
    }

    pub(crate) fn asking(&self) -> bool {
        self.page().is_some_and(Proposal::locked)
    }

    pub(crate) fn editor(&self) -> Option<&Editor> {
        self.open.as_ref().map(|open| &open.editor)
    }

    pub(crate) fn applying(&self) -> bool {
        self.open.as_ref().is_some_and(|open| open.applying)
    }

    pub(crate) fn settled(&self) -> bool {
        self.desk.settled() && self.open.as_ref().is_none_or(|open| !open.preview.reading && !open.applying)
    }

    pub(crate) fn displaced(&mut self) {
        if let Some(open) = self.open.as_mut() {
            open.preview.placed = false;
        }
    }
}

impl Open {
    fn focus(&self) -> Focus {
        Focus { place: self.editor.place(), file: self.editor.file() }
    }

    fn current(&self) -> bool {
        self.preview.current(self.focus())
    }
}

fn covers(ui: &Ui) -> bool {
    view::centre(ui) == view::Centre::SplitCommit && !ui.preferences.open()
}

pub(crate) fn showing(ui: &Ui) -> bool {
    covers(ui) && ui.split.page().is_none()
}

pub(crate) fn previewing(ui: &Ui) -> bool {
    covers(ui) && ui.split.page().is_some()
}

pub(crate) fn keyed(ui: &Ui) -> bool {
    showing(ui) && !ui.dialog_open() && !ui.modal_open() && !ui.transient_open()
}

pub(crate) fn shows_diff(ui: &Ui) -> bool {
    ui.split.page().is_none() && ui.split.open.as_ref().is_some_and(|open| open.preview.placed)
}

pub(crate) fn updating(ui: &Ui) -> bool {
    showing(ui) && ui.split.open.as_ref().is_some_and(|open| !open.current())
}

pub(crate) fn moved(ui: &Ui) -> Option<String> {
    let source = ui.split.editor()?.source();
    let now = Seen::of(ui);
    if now == source.seen {
        return None;
    }
    Some(match now.head_ref == source.seen.head_ref {
        true => format!("{} moved since this split was planned. Plan it again to go on.", source.branch),
        false => format!("{} is no longer checked out. Switch back to it to go on.", source.branch),
    })
}

fn interrupted(ui: &Ui) -> Option<String> {
    use crate::operation::Kind as Under;
    let kind = ui.operation.kind().filter(|kind| kind.holds())?;
    Some(match kind {
        Under::Applied => "Some files are in conflict. Cancel the split to resolve them.".to_owned(),
        kind => format!("A {} is in progress. Abort it, or cancel the split to finish it.", kind.noun()),
    })
}

pub(crate) fn refusal(ui: &Ui) -> Option<String> {
    let open = ui.split.open.as_ref()?;
    if open.applying {
        return Some(APPLYING.to_owned());
    }
    moved(ui).or_else(|| interrupted(ui)).or_else(|| operating(ui)).or_else(|| busy(ui)).or_else(|| open.editor.problem())
}

pub(crate) fn hides(ui: &Ui, action: &view::Action) -> Option<&'static str> {
    use view::Action as A;
    let finish = finish(ui)?;
    match action {
        A::TogglePanel | A::Commit | A::CommitAll | A::FocusSummary | A::ViewChanges | A::OpenDiff | A::ToggleAmend => Some(finish),
        A::Select(_)
        | A::Inspect(_)
        | A::Compare(_)
        | A::FileHistory(_)
        | A::Blame(_)
        | A::Browse(_)
        | A::Reader(_)
        | A::Reveal(crate::reveal::Action::Commit(_) | crate::reveal::Action::Stash(_))
        | A::Containing(_)
        | A::FileList(_)
        | A::FileView(_)
        | A::Picked(_)
        | A::RebaseEditor(_)
        | A::Refs(crate::refs::Action::Inspect(..))
        | A::Search(crate::search::Action::Open | crate::search::Action::ShowList)
        | A::Stash(crate::stash::Action::OpenFile(_) | crate::stash::Action::AllChanges)
        | A::Merge(crate::merge::Action::Open(_)) => Some(finish),
        _ => None,
    }
}

fn finish(ui: &Ui) -> Option<&'static str> {
    match ui.split.page() {
        Some(_) => Some(proposal::LEAVE),
        None => ui.split.open().then_some(FINISH),
    }
}

pub(crate) fn blocks(ui: &Ui) -> Option<String> {
    finish(ui).map(str::to_owned)
}

pub(crate) fn unplannable(ui: &Ui) -> Option<String> {
    let editor = ui.split.editor()?;
    if ui.split.applying() {
        return Some(APPLYING.to_owned());
    }
    let source = editor.source();
    let gone = ui.history_complete && !crate::rewrite::on_branch(ui, std::slice::from_ref(&source.commit));
    let left = || gone.then(|| format!("This commit is no longer on {}", source.branch));
    interrupted(ui).or_else(|| proposal::unavailable(ui)).or_else(left)
}

fn editing(ui: &Ui, target: &Target) -> bool {
    *target == Target::Repo && showing(ui)
}

fn offered(ui: &Ui, target: &Target, reason: impl FnOnce(&Editor) -> Option<&'static str>) -> Availability {
    match ui.split.open.as_ref().filter(|_| editing(ui, target)) {
        Some(open) if open.applying => Availability::Disabled(APPLYING.to_owned()),
        Some(open) => Availability::unless(reason(&open.editor).map(str::to_owned)),
        None => Availability::Hidden,
    }
}

fn unplaced(editor: &Editor) -> Option<&'static str> {
    editor.place().is_none().then_some(NO_COMMIT)
}

fn unmovable(editor: &Editor) -> Option<&'static str> {
    (editor.file().is_none() && editor.current() != Some(&Row::Unplaced)).then_some(NO_ROW)
}

fn unjoinable(editor: &Editor) -> Option<&'static str> {
    unplaced(editor).or_else(|| (editor.place() == Some(0)).then_some(FIRST))
}

fn unremovable(editor: &Editor) -> Option<&'static str> {
    unplaced(editor).or_else(|| editor.part().is_some_and(|part| !part.units.is_empty()).then_some(NOT_EMPTY))
}

fn unshiftable(editor: &Editor, delta: isize) -> Option<&'static str> {
    let last = editor.plan().parts.len().saturating_sub(1);
    unplaced(editor).or(match editor.place() {
        Some(0) if delta < 0 => Some("This is the first commit"),
        Some(at) if delta > 0 && at == last => Some("This is the last commit"),
        _ => None,
    })
}

pub(crate) fn undoing(ui: &Ui, back: bool) -> Option<Availability> {
    let finish = finish(ui)?;
    if !showing(ui) {
        return Some(Availability::Disabled(finish.to_owned()));
    }
    Some(offered(ui, &Target::Repo, |editor| match back {
        true => (!editor.can_undo()).then_some(NOTHING_TO_UNDO),
        false => (!editor.can_redo()).then_some(NOTHING_TO_REDO),
    }))
}

pub(crate) const COMMIT_MENU: &[&str] =
    &["split-commit.edit", "split-commit.move-up", "split-commit.move-down", "split-commit.join", "split-commit.remove"];

pub(crate) const COMMANDS: &[Command] = &[
    Command::new(
        "split-commit.edit",
        Group::Reverse,
        |_, _| "Edit message…".into(),
        |ui, target, _| offered(ui, target, unplaced),
        |_, _| Some(view::Action::SplitCommit(Action::Edit(None))),
    )
    .words(&["reword", "summary", "description"])
    .icon("pencil")
    .keys("e")
    .scope(KEYED),
    Command::new(
        "split-commit.move",
        Group::Reverse,
        |_, _| "Move to…".into(),
        |ui, target, _| offered(ui, target, unmovable),
        |_, _| Some(view::Action::SplitCommit(Action::Pop { what: Pop::Move, row: None, at: None })),
    )
    .words(&["move change", "move file", "new commit", "not placed"])
    .icon("commit")
    .keys("m")
    .scope(KEYED),
    Command::new(
        "split-commit.move-up",
        Group::Reverse,
        |_, _| "Move commit up".into(),
        |ui, target, _| offered(ui, target, |editor| unshiftable(editor, -1)),
        |_, _| Some(view::Action::SplitCommit(Action::Shift(-1))),
    )
    .words(&["reorder", "earlier"])
    .icon("arrow-up")
    .keys("alt-up")
    .scope(KEYED),
    Command::new(
        "split-commit.move-down",
        Group::Reverse,
        |_, _| "Move commit down".into(),
        |ui, target, _| offered(ui, target, |editor| unshiftable(editor, 1)),
        |_, _| Some(view::Action::SplitCommit(Action::Shift(1))),
    )
    .words(&["reorder", "later"])
    .icon("arrow-down")
    .keys("alt-down")
    .scope(KEYED),
    Command::new(
        "split-commit.join",
        Group::Reverse,
        |_, _| "Join with the commit before it".into(),
        |ui, target, _| offered(ui, target, unjoinable),
        |_, _| Some(view::Action::SplitCommit(Action::Join)),
    )
    .words(&["squash", "combine", "merge commits"])
    .icon("merge")
    .keys("s")
    .scope(KEYED),
    Command::new(
        "split-commit.remove",
        Group::Reverse,
        |_, _| "Remove empty commit".into(),
        |ui, target, _| offered(ui, target, unremovable),
        |_, _| Some(view::Action::SplitCommit(Action::Remove)),
    )
    .words(&["drop", "delete"])
    .icon("trash")
    .keys("backspace")
    .scope(KEYED),
    Command::new(
        "split-commit.plan-again",
        Group::Reverse,
        |_, _| "Plan the split again…".into(),
        |ui, target, _| match editing(ui, target) {
            true => Availability::unless(unplannable(ui)),
            false => Availability::Hidden,
        },
        |_, _| Some(view::Action::SplitCommit(Action::Again)),
    )
    .words(&["ask again", "new plan", "openai", "chatgpt"])
    .icon("refresh"),
    Command::new(
        "split-commit.apply",
        Group::Reverse,
        |ui, _| ui.split.editor().map_or_else(|| "Split commit".to_owned(), applying_title),
        |ui, target, _| match editing(ui, target) {
            true => Availability::unless(refusal(ui)),
            false => Availability::Hidden,
        },
        |_, _| Some(view::Action::SplitCommit(Action::Apply)),
    )
    .words(&["finish", "apply"])
    .icon("check")
    .keys("cmd-enter")
    .scope(KEYED),
];

fn applying_title(editor: &Editor) -> String {
    format!("Split into {}", counted(editor.plan().parts.len(), "commit", "commits"))
}

fn titled(at: usize, part: &Part) -> String {
    match part.summary.trim() {
        "" => format!("{}  No summary yet", at + 1),
        summary => format!("{}  {summary}", at + 1),
    }
}

pub(crate) fn entries(ui: &Ui, what: Pop, cx: &gpui::App) -> Vec<Entry> {
    if what == Pop::Commit {
        return commands::listed(ui, &Target::Repo, COMMIT_MENU, cx);
    }
    let Some(editor) = ui.split.editor() else { return Vec::new() };
    let entry = |id: &'static str, title: String, icon: &'static str, group: Group, to: To, here: bool| Entry {
        id,
        title,
        icon: Some(icon),
        group,
        shortcut: None,
        danger: false,
        disabled: here.then(|| "It is already there".to_owned()),
        action: (!here).then_some(view::Action::SplitCommit(Action::Move(to))),
        children: Vec::new(),
        mark: None,
        check: None,
        note: None,
    };
    let parts = &editor.plan().parts;
    let place = editor.place();
    let mut commits: Vec<Entry> = parts
        .iter()
        .enumerate()
        .map(|(at, part)| entry("split-move", titled(at, part), "commit", Group::Switch, To::Part(at), place == Some(at)))
        .collect();
    if commits.len() > GROUPED {
        let mut grouped = Vec::new();
        for first in (0..parts.len()).step_by(GROUPED) {
            let children: Vec<Entry> = commits.drain(..commits.len().min(GROUPED)).collect();
            let title = format!("Commits {} to {}", first + 1, first + children.len());
            grouped.push(Entry { children, action: None, ..entry("split-move-range", title, "list", Group::Switch, To::New, false) });
        }
        commits = grouped;
    }
    commits.push(entry("split-move-new", "New commit".to_owned(), "plus", Group::Reverse, To::New, false));
    commits.push(entry("split-move-out", "Not placed".to_owned(), "x", Group::Reverse, To::Unplaced, place.is_none()));
    commits
}

pub(crate) fn describe(ask: &Ask) -> Spec {
    match ask {
        Ask::Discard(_) => Spec::new("Discard this split?", "Discard split")
            .line("The plan and your changes to it will be lost. The repository is not affected.")
            .danger(),
        Ask::Message { summary, body, added, .. } => {
            let mut spec = Spec::new("Edit commit message", "Update message");
            if !added.is_empty() {
                spec = spec.line(format!("FastKraken adds to this message: {}", added.join(", ")));
            }
            spec.field = Some(Field {
                label: "Summary",
                placeholder: "Summary",
                initial: summary.clone(),
                masked: false,
                validate: Box::new(|text, _| text.trim().is_empty().then(|| "Enter a summary.".to_owned())),
            });
            spec.second = Some(Field {
                label: "Description",
                placeholder: "Description (optional)",
                initial: body.clone(),
                masked: false,
                validate: Box::new(|_, _| None),
            });
            spec.second_lines = true;
            spec
        }
    }
}

pub(crate) fn confirm(tab: &mut Tab, ask: Ask, answer: Answer, window: &mut Window, cx: &mut Context<Tab>) {
    match ask {
        Ask::Message { part, .. } => {
            if let Some(open) = tab.ui.split.open.as_mut().filter(|open| !open.applying) {
                open.editor.edit(part, &answer.text, &answer.second);
            }
            tab.ui.focus_on_open = true;
        }
        Ask::Discard(leaving) => {
            if tab.ui.split.applying() {
                return;
            }
            match leaving {
                Leaving::View => close(tab, cx),
                Leaving::Tab => {
                    close(tab, cx);
                    tab.dispatch(view::Action::Tabs(crate::tabs::Action::Close(None)), window, cx);
                }
                Leaving::Open(enter) => enter(tab, cx),
            }
        }
    }
    cx.notify();
}

pub(crate) fn ask_to_leave(tab: &mut Tab, leaving: Leaving, cx: &mut Context<Tab>) {
    if tab.ui.prompt.open() {
        tab.refuse("Close the open dialog first".to_owned(), cx);
        return;
    }
    tab.ui.menu = None;
    prompt::ask(&mut tab.ui, prompt::Kind::Split(Ask::Discard(leaving)), cx);
}

fn abandon(tab: &mut Tab) -> Option<Back> {
    tab.ui.split.ticket += 1;
    let open = tab.ui.split.open.take()?;
    tab.ui.split.desk = Proposals::default();
    tab.clear_diff();
    tab.ui.focus_on_open = true;
    Some(open.back)
}

fn close(tab: &mut Tab, cx: &mut Context<Tab>) {
    if let Some(back) = abandon(tab) {
        crate::file_history::restore(tab, back, cx);
    }
}

pub(super) fn take_keys(ui: &mut Ui) {
    if !ui.dialog_open() && !ui.modal_open() && !ui.transient_open() && !ui.preferences.open() {
        ui.focus_on_open = true;
    }
}

pub(crate) fn holds_place(ui: &Ui) -> bool {
    ui.split.open.as_ref().is_some_and(|open| !open.back.nowhere())
}

pub(crate) fn selected(tab: &mut Tab, selection: &Selection) -> bool {
    match tab.ui.split.open.as_mut() {
        Some(open) => {
            open.back = Back::to(selection.clone());
            true
        }
        None => false,
    }
}

pub(crate) fn show(tab: &mut Tab, source: Arc<Source>, plan: Plan, mended: Mended, cx: &mut Context<Tab>) {
    if tab.repo.is_none() || tab.ui.split.applying() {
        return;
    }
    tab.ui.split.desk.plan_landed();
    let back = match tab.ui.split.open.take() {
        Some(open) => open.back,
        None => {
            crate::reader::leave(&mut tab.ui);
            crate::blame::leave(tab);
            crate::browse::leave(tab);
            let back = Back::of(&tab.ui);
            crate::file_history::leave(tab);
            back
        }
    };
    tab.ui.activity.close();
    tab.ui.diff_open = false;
    tab.ui.menu = None;
    tab.ui.picked = None;
    tab.ui.text.unfocus();
    tab.ui.selection = None;
    crate::stash::selected(tab, None, cx);
    crate::inspection::selected(tab, None, cx);
    crate::compare::selected(tab, cx);
    crate::image_diff::follow(tab, None, crate::image_diff::Owner::Reader);
    tab.ui.split.open = Some(Open {
        editor: Editor::new(source, plan, mended),
        back,
        scroll: UniformListScrollHandle::new(),
        message: ScrollHandle::new(),
        applying: false,
        preview: Preview::default(),
    });
    tab.ui.navigate.centre();
    take_keys(&mut tab.ui);
    load(tab, cx);
    cx.notify();
}

pub(crate) fn settle(tab: &mut Tab, cx: &mut Context<Tab>) {
    if tab.ui.split.open.as_ref().is_some_and(|open| !open.preview.placed) {
        load(tab, cx);
    }
    proposal::follow_branch(tab, cx);
}

pub(crate) fn reload(tab: &mut Tab, cx: &mut Context<Tab>) {
    if let Some(open) = tab.ui.split.open.as_mut() {
        open.preview.shown = open.preview.shown.map(|(focus, _)| (focus, u64::MAX));
        load(tab, cx);
    }
}

struct Loaded {
    doc: DiffDoc,
    layout: DiffLayout,
    rest: Vec<syntax::Request>,
}

struct Wanted {
    source: Arc<Source>,
    parts: Vec<Part>,
    built: Vec<String>,
    place: Option<usize>,
    paths: Option<(PathBuf, Option<PathBuf>)>,
    options: DiffOptions,
    colour: bool,
    tab_width: usize,
}

fn read(repo: &Repository, wanted: Wanted) -> (Vec<String>, Result<Loaded, String>) {
    let Wanted { source, parts, mut built, place, paths, options, colour, tab_width } = wanted;
    match trees(repo, &source.cut, &parts, built.len()) {
        Ok(more) => built.extend(more),
        Err(error) => return (built, Err(error)),
    }
    let base = || source.cut.base.clone().unwrap_or_else(|| crate::compare::empty_tree_like(&source.commit));
    let (from, to) = match place {
        Some(0) => (Some(base()), built.first().cloned()),
        Some(at) => (built.get(at - 1).cloned(), built.get(at).cloned()),
        None => (Some(built.last().cloned().unwrap_or_else(base)), Some(source.commit.clone())),
    };
    let loaded = (|| {
        let (Some(from), Some(to)) = (from, to) else { return Err(super::plan::STALE.to_owned()) };
        let (path, old) = paths.map_or((None, None), |(path, old)| (Some(path), old));
        let diff = repo.compared_patch((&Rev::Commit(from), &Rev::Commit(to), false), path.as_deref(), old.as_deref(), options)?;
        let blobs = diff_doc::binary_blobs(&diff.text);
        let sizes = if blobs.is_empty() { Default::default() } else { repo.object_sizes(&blobs).unwrap_or_default() };
        let mut doc = DiffDoc::build(&diff_doc::Source {
            text: &diff.text,
            stageable: false,
            truncated: diff.truncated,
            sizes: &sizes,
            working_size: None,
            options,
        });
        let layout = DiffLayout::new(&doc, tab_width);
        let rest = if colour {
            let wanted = syntax::requests(&doc, None);
            syntax::from_cache(&mut doc, wanted)
        } else {
            Vec::new()
        };
        Ok(Loaded { doc, layout, rest })
    })();
    (built, loaded)
}

fn place(tab: &mut Tab, doc: DiffDoc, layout: DiffLayout) {
    tab.diff_ticket += 1;
    tab.diff = None;
    tab.ui.replace_diff(doc, layout);
    crate::lines::reloaded(&mut tab.ui);
    crate::diff_select::reloaded(&mut tab.ui);
    if let Some(open) = tab.ui.split.open.as_mut() {
        open.preview.placed = true;
    }
}

fn waiting(state: PatchState) -> DiffDoc {
    let mut doc = DiffDoc::default();
    doc.state = state;
    doc
}

fn load(tab: &mut Tab, cx: &mut Context<Tab>) {
    let Some(repo) = tab.repo.clone() else { return };
    let options = tab.ui.diff_options.request();
    let tab_width = tab.ui.diff_text.face.tab;
    let colour = settings::settings(cx).colour_code;
    tab.ui.syntax.on = colour;
    let state = &mut tab.ui.split;
    state.ticket += 1;
    let ticket = state.ticket;
    let Some(open) = state.open.as_mut() else { return };
    let focus = open.focus();
    let asked = Asked { ticket, focus, revision: open.preview.revision };
    let source = open.editor.source().clone();
    let wanted = Wanted {
        source: source.clone(),
        parts: open.editor.plan().parts.clone(),
        built: open.preview.trees.clone(),
        place: focus.place,
        paths: focus.file.and_then(|file| open.editor.paths(file)),
        options,
        colour,
        tab_width,
    };
    open.preview.reading = true;
    if !open.preview.placed || open.preview.shown.is_none_or(|(shown, _)| shown != focus) {
        open.preview.shown = None;
        open.message.set_offset(Point::default());
        place(tab, waiting(PatchState::Loading), DiffLayout::default());
    }
    let epoch = tab.epoch;
    Tab::work(
        cx,
        move || read(&repo, wanted),
        move |tab, (trees, result), cx| {
            if tab.epoch != epoch {
                return;
            }
            let state = &mut tab.ui.split;
            let Some(open) = state.open.as_mut().filter(|open| Arc::ptr_eq(open.editor.source(), &source)) else { return };
            let again = open.preview.shown.is_some();
            if !open.preview.landed(asked, state.ticket, trees) {
                return;
            }
            let kept = again.then(|| tab.ui.diff_scroll.0.borrow().base_handle.offset());
            match result {
                Ok(loaded) => {
                    let shown_tab = tab.ui.diff_text.face.tab;
                    let layout = if shown_tab == tab_width { loaded.layout } else { DiffLayout::new(&loaded.doc, shown_tab) };
                    place(tab, loaded.doc, layout);
                    if let Some(offset) = kept {
                        tab.ui.diff_scroll.0.borrow().base_handle.set_offset(offset);
                    } else {
                        seek(tab);
                    }
                    match tab.ui.syntax.on == colour {
                        true => syntax::run(tab, loaded.rest, cx),
                        false => syntax::follow(tab, !colour, cx),
                    }
                }
                Err(error) => place(tab, waiting(PatchState::Unreadable(error)), DiffLayout::default()),
            }
            cx.notify();
        },
    );
}

fn sought(doc: &DiffDoc, goal: &Goal) -> Option<usize> {
    doc.lines.iter().position(|line| match line.kind {
        Kind::Added => goal.new.is_some() && line.new == goal.new,
        Kind::Deleted => goal.old.is_some() && line.old == goal.old,
        _ => false,
    })
}

fn seek(tab: &mut Tab) {
    let ui = &tab.ui;
    let Some(goal) = ui.split.editor().and_then(Editor::goal) else { return };
    let Some(row) = sought(&ui.diff, &goal).and_then(|row| view::diff_visual_of(ui, row)) else { return };
    ui.diff_scroll.scroll_to_item_strict_with_offset(row, ScrollStrategy::Top, LEAD.min(row));
}

fn follow(tab: &mut Tab, cx: &mut Context<Tab>) {
    let Some(open) = tab.ui.split.open.as_ref() else { return };
    open.scroll.scroll_to_item(open.editor.highlighted(), ScrollStrategy::Nearest);
    if !open.current() {
        load(tab, cx);
    } else {
        seek(tab);
    }
}

fn below(open: &Open) -> Point<Pixels> {
    let state = open.scroll.0.borrow();
    let list = &state.base_handle;
    let bounds = list.bounds();
    let top = bounds.top() + list.offset().y + whole_px(ROW_HEIGHT) * (open.editor.highlighted() + 1) as f32;
    gpui::point(bounds.left() + px(28.), top.clamp(bounds.top(), bounds.bottom()))
}

fn edit(tab: &mut Tab, part: usize, cx: &mut Context<Tab>) {
    let Some(editor) = tab.ui.split.editor() else { return };
    let Some(held) = editor.plan().parts.get(part) else { return };
    let ask = Ask::Message { part, summary: held.summary.clone(), body: held.body.clone(), added: editor.added_lines(part) };
    prompt::ask(&mut tab.ui, prompt::Kind::Split(ask), cx);
}

fn apply(tab: &mut Tab, cx: &mut Context<Tab>) {
    if let Some(reason) = refusal(&tab.ui) {
        tab.refuse(reason, cx);
        return;
    }
    let Some(open) = tab.ui.split.open.as_mut() else { return };
    open.applying = true;
    let split = Split { source: open.editor.source().clone(), plan: open.editor.plan().clone() };
    let landed = Arc::new(Mutex::new(None));
    let last = landed.clone();
    tab.run_operation_or(
        cx,
        "Splitting the commit…",
        "Commit split",
        false,
        move |repo| {
            split.apply(&repo).map(|applied| {
                *landed.lock().unwrap_or_else(|e| e.into_inner()) = Some(applied.last);
                applied.outcome
            })
        },
        move |tab, cx| {
            abandon(tab);
            let oid = last.lock().unwrap_or_else(|e| e.into_inner()).take();
            if let Some(oid) = oid {
                crate::reveal::land_on(tab, oid, cx);
            }
        },
        |tab, _| {
            if let Some(open) = tab.ui.split.open.as_mut() {
                open.applying = false;
            }
        },
    );
}

pub(crate) fn dispatch(tab: &mut Tab, action: Action, window: &mut Window, cx: &mut Context<Tab>) {
    if tab.ui.dialog_open() {
        return;
    }
    if tab.ui.split.applying() {
        tab.refuse(APPLYING.to_owned(), cx);
        return;
    }
    let commit = tab.ui.split.editor().map(|editor| editor.source().commit.clone());
    match (action, commit) {
        (Action::Ask(step), _) => return proposal::dispatch(tab, step, window, cx),
        (Action::Cancel, _) if tab.ui.split.page().is_some() => return proposal::back(tab, window, cx),
        (Action::Again, Some(commit)) if tab.ui.split.page().is_none() => match unplannable(&tab.ui) {
            Some(reason) => tab.refuse(reason, cx),
            None => proposal::open(tab, commit, true, cx),
        },
        (Action::Propose(commit), _) => match blocks(&tab.ui) {
            Some(reason) => tab.refuse(reason, cx),
            None => proposal::open(tab, commit, false, cx),
        },
        (action, Some(_)) if tab.ui.split.page().is_none() => edit_plan(tab, action, window, cx),
        _ => {}
    }
}

fn edit_plan(tab: &mut Tab, action: Action, window: &mut Window, cx: &mut Context<Tab>) {
    let Some(open) = tab.ui.split.open.as_mut() else { return };
    if matches!(action, Action::Highlight(_) | Action::Toggle(_) | Action::Pop { row: Some(_), .. }) {
        tab.ui.navigate.centre();
    }
    let editor = &mut open.editor;
    let changed = match action {
        Action::Cancel => {
            ask_to_leave(tab, Leaving::View, cx);
            return;
        }
        Action::Apply => {
            apply(tab, cx);
            cx.notify();
            return;
        }
        Action::Edit(part) => {
            match part.or(editor.place()) {
                Some(part) => edit(tab, part, cx),
                None => tab.refuse(NO_COMMIT.to_owned(), cx),
            }
            return;
        }
        Action::Choose => {
            let next = match editor.current() {
                Some(Row::Part(at)) => Action::Edit(Some(*at)),
                Some(Row::Unplaced) => Action::Toggle(editor.highlighted()),
                _ => Action::Pop { what: Pop::Move, row: None, at: None },
            };
            edit_plan(tab, next, window, cx);
            return;
        }
        Action::Pop { what, row, at } => {
            if let Some(row) = row {
                editor.highlight(row);
            }
            if let Some(reason) = unmovable(editor).filter(|_| what == Pop::Move) {
                tab.refuse(reason.to_owned(), cx);
                return;
            }
            let at = at.unwrap_or_else(|| below(open));
            follow(tab, cx);
            view::focus(&tab.ui, window, cx);
            tab.ui.menu = Some(Menu::Split { what, at });
            tab.ui.menu_cursor = Default::default();
            cx.notify();
            return;
        }
        Action::Highlight(index) => {
            editor.highlight(index);
            None
        }
        Action::Step(delta) => {
            editor.step(delta);
            None
        }
        Action::Toggle(index) => {
            editor.toggle(index);
            None
        }
        Action::Sideways(open) => {
            editor.sideways(open);
            None
        }
        Action::Move(to) => editor.move_to(editor.highlighted(), to),
        Action::Drop { row, onto } => match (editor.rows().get(row).cloned(), editor.rows().get(onto).cloned()) {
            (Some(Row::Part(from)), Some(Row::Part(to))) => editor.move_part(from, to),
            (Some(Row::File(_) | Row::Change { .. }), Some(Row::Part(to))) => editor.move_to(row, To::Part(to)),
            (Some(Row::File(_) | Row::Change { .. }), Some(Row::Unplaced)) => editor.move_to(row, To::Unplaced),
            _ => None,
        },
        Action::Shift(delta) => editor.shift(delta),
        Action::Join => editor.join(),
        Action::Remove => editor.remove(),
        Action::Undo => editor.undo(),
        Action::Redo => editor.redo(),
        Action::Propose(_) | Action::Again | Action::Ask(_) => return,
    };
    if let Some(first) = changed {
        open.preview.changed(first);
    }
    follow(tab, cx);
    cx.notify();
}

pub(crate) fn key(tab: &mut Tab, action: crate::navigate::Action, window: &mut Window, cx: &mut Context<Tab>) {
    use crate::navigate::Action as Nav;
    if let Some(page) = tab.ui.split.page() {
        proposal::key(page, action);
        cx.notify();
        return;
    }
    let last = tab.ui.split.editor().map_or(0, |editor| editor.rows().len().saturating_sub(1));
    let wanted = match action {
        Nav::Step(delta) => Action::Step(delta),
        Nav::First => Action::Highlight(0),
        Nav::Last => Action::Highlight(last),
        Nav::Left => Action::Sideways(false),
        Nav::Right => Action::Sideways(true),
        Nav::Choose => Action::Choose,
        Nav::Page(_) | Nav::Home | Nav::End => {
            crate::navigate::scroll_patch(&tab.ui, action);
            cx.notify();
            return;
        }
        _ => return,
    };
    tab.dispatch(view::Action::SplitCommit(wanted), window, cx);
}

pub(crate) fn facts(ui: &Ui) -> Vec<(String, bool)> {
    let Some(editor) = ui.split.editor() else { return Vec::new() };
    let source = editor.source();
    let known = &source.facts;
    let mut told = Vec::new();
    if known.later > 0 {
        told.push((format!("{} will be rewritten.", counted(known.later, "later commit", "later commits")), false));
    }
    if known.signatures > 0 {
        told.push((format!("{} will be lost.", counted(known.signatures, "signature", "signatures")), false));
    }
    if known.headers > 0 {
        told.push((format!("{} will be lost.", counted(known.headers, "extra commit header", "extra commit headers")), false));
    }
    let signed = known.signed(editor.plan().parts.len());
    if signed > 0 {
        told.push((format!("{} will be signed.", counted(signed, "commit", "commits")), false));
    }
    if !known.staying.is_empty() {
        let mut names: Vec<String> = known.staying.iter().take(NAMED).cloned().collect();
        let more = known.staying.len() - names.len();
        if more > 0 {
            names.push(format!("{more} more"));
        }
        let last = names.pop().unwrap_or_default();
        let (names, stay) = match names.is_empty() {
            true => (last, "stays"),
            false => (format!("{} and {last}", names.join(", ")), "stay"),
        };
        told.push((format!("{names} {stay} on the old commits."), false));
    }
    if let Some(upstream) = &known.upstream {
        told.push((format!("{upstream} already has this commit. You will need to force push afterwards."), true));
    }
    told
}

#[derive(Clone)]
struct Carried(usize);

fn act(action: Action) -> view::Action {
    view::Action::SplitCommit(action)
}

fn tally(count: Count) -> Div {
    let number = |sign: &str, value: usize, ink: u32| {
        (value > 0).then(|| div().text_color(rgb(ink)).child(format!("{sign}{value}")))
    };
    div()
        .flex()
        .flex_shrink_0()
        .items_center()
        .gap(px(5.))
        .font_family(MONO)
        .text_size(px(11.))
        .children(number("+", count.added, palette().added))
        .children(number("−", count.removed, palette().deleted))
}

fn chevron(open: bool) -> impl IntoElement {
    kit::icon(if open { "chevron-down" } else { "chevron-right" }).size(px(11.)).flex_shrink_0().text_color(rgb(palette().text_3))
}

fn toggler<T: Desk>(index: usize, open: bool, cx: &Context<T>) -> Stateful<Div> {
    div()
        .id(("split-toggle", index))
        .w(px(TARGET))
        .h_full()
        .mx(px(-3.))
        .flex()
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .child(chevron(open))
        .on_click(cx.listener(move |app, _, w, cx| {
            cx.stop_propagation();
            app.dispatch(act(Action::Toggle(index)), w, cx)
        }))
}

fn quiet(text: impl Into<SharedString>) -> Div {
    div().flex_shrink_0().text_size(px(11.)).text_color(rgb(palette().text_3)).child(text.into())
}

fn part_row<T: Desk>(at: usize, part: &Part, count: Count, open: bool, index: usize, cx: &Context<T>) -> Vec<gpui::AnyElement> {
    let empty = part.summary.trim().is_empty();
    let text = if empty { "No summary yet".to_owned() } else { part.summary.clone() };
    let files = match count.files {
        0 => "empty".to_owned(),
        n => counted(n, "file", "files"),
    };
    let clipped = kit::Clipped::default();
    vec![
        toggler(index, open, cx).into_any_element(),
        div()
            .min_w(px(18.))
            .flex_shrink_0()
            .text_size(px(TEXT_SMALL))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(rgb(palette().text_3))
            .child(format!("{}", at + 1))
            .into_any_element(),
        div()
            .id("split-summary")
            .flex_1()
            .min_w_0()
            .flex()
            .child(
                kit::fit(text.clone())
                    .weight(FontWeight::MEDIUM)
                    .color(if empty { palette().modified } else { palette().text })
                    .clipped(&clipped)
                    .grow(),
            )
            .tooltip(kit::tip_when_clipped(text, &clipped))
            .into_any_element(),
        quiet(files).when(count.files == 0, |d| d.text_color(rgb(palette().modified))).into_any_element(),
        tally(count).into_any_element(),
    ]
}

fn file_row<T: Desk>(listed: &Listed, open: bool, index: usize, cx: &Context<T>) -> Vec<gpui::AnyElement> {
    let lead = match listed.changes {
        0 | 1 => div().size(px(18.)).flex_shrink_0().into_any_element(),
        _ => toggler(index, open, cx).into_any_element(),
    };
    let label = kit::file_label(("split-file", index), listed.status, &listed.path, listed.from.as_deref());
    let mut cells = vec![div().w(px(14.)).flex_shrink_0().into_any_element(), lead, label.into_any_element()];
    if listed.unshown {
        cells.push(quiet("Not shown to the model").into_any_element());
    }
    if listed.here < listed.changes {
        cells.push(quiet(format!("{} of {}", listed.here, listed.changes)).into_any_element());
    }
    cells.push(tally(listed.count).into_any_element());
    cells
}

fn change_row(lines: &str, text: &str, count: Count) -> Vec<gpui::AnyElement> {
    vec![
        div().w(px(50.)).flex_shrink_0().into_any_element(),
        div()
            .min_w(px(52.))
            .flex_shrink_0()
            .font_family(MONO)
            .text_size(px(11.))
            .text_color(rgb(palette().text_3))
            .child(lines.to_owned())
            .into_any_element(),
        kit::fit(text.to_owned()).size(11.5).mono().color(palette().text_2).grow().into_any_element(),
        tally(count).into_any_element(),
    ]
}

fn row<T: Desk>(editor: &Editor, index: usize, cx: &mut Context<T>) -> Option<Stateful<Div>> {
    let held = editor.rows().get(index)?;
    let chosen = editor.highlighted() == index;
    let (cells, label) = match held {
        Row::Unplaced => {
            let count = editor.count_of(None);
            let open = editor.place().is_none() && !editor.folded();
            let cells = vec![
                toggler(index, open, cx).into_any_element(),
                kit::icon("alert").size(px(13.)).flex_shrink_0().text_color(rgb(palette().modified)).into_any_element(),
                kit::fit("Not placed").weight(FontWeight::SEMIBOLD).color(palette().modified).grow().into_any_element(),
                quiet(counted(editor.plan().unplaced.len(), "change", "changes")).into_any_element(),
                tally(count).into_any_element(),
            ];
            (cells, None)
        }
        Row::Part(at) => {
            let part = editor.plan().parts.get(*at)?;
            let open = editor.place() == Some(*at) && !editor.folded();
            (part_row(*at, part, editor.count_of(Some(*at)), open, index, cx), Some(titled(*at, part)))
        }
        Row::File(listed) => (file_row(listed, editor.opened(listed.file), index, cx), Some(listed.path.to_string_lossy().into_owned())),
        Row::Change { lines, text, count, .. } => (change_row(lines, text, *count), Some(text.clone())),
    };
    let (heads, whole) = (matches!(held, Row::Unplaced | Row::Part(_)), matches!(held, Row::Part(_)));
    let pop = if whole { Pop::Commit } else { Pop::Move };
    let element = kit::row(("split-row", index), chosen)
        .h(whole_px(ROW_HEIGHT))
        .pl_1()
        .pr_3()
        .gap(px(6.))
        .children(cells)
        .on_click(cx.listener(move |app, event: &gpui::ClickEvent, w, cx| {
            let action = match event.click_count() {
                2 if whole => Action::Choose,
                2 if !heads => Action::Toggle(index),
                _ => Action::Highlight(index),
            };
            app.dispatch(act(action), w, cx)
        }))
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(move |app, event: &MouseDownEvent, w, cx| {
                cx.stop_propagation();
                app.dispatch(act(Action::Pop { what: pop, row: Some(index), at: Some(event.position) }), w, cx)
            }),
        )
        .when_some(label, |d, label| {
            d.on_drag(Carried(index), move |_, grabbed, _, cx| {
                let subject = label.clone();
                cx.new(|_| crate::rebase_editor::Preview { subject, grabbed })
            })
        });
    if !heads || !cx.has_active_drag() {
        return Some(element);
    }
    Some(
        element
            .drag_over::<Carried>(move |style, carried, _, _| match carried.0 == index {
                true => style,
                false => style.bg(soft(palette().accent, 0x2e)),
            })
            .on_drop(cx.listener(move |app, carried: &Carried, w, cx| {
                app.dispatch(act(Action::Drop { row: carried.0, onto: index }), w, cx)
            })),
    )
}

fn warning(text: String, ink: u32) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(5.))
        .text_size(px(TEXT_SMALL))
        .text_color(rgb(ink))
        .child(kit::icon("alert").size(px(12.)).flex_shrink_0().text_color(rgb(ink)))
        .child(div().min_w_0().child(text))
}

fn actions<T: Desk>(ui: &Ui, open: &Open, cx: &Context<T>) -> Div {
    let refused = refusal(ui);
    let mut split = kit::btn("apply-split", applying_title(&open.editor)).primary().small().enabled(refused.is_none());
    split = split.tip(refused.unwrap_or_else(|| commands::tip_with_keys("Replace the commit with these", "split-commit.apply")));
    div()
        .flex()
        .flex_shrink_0()
        .items_center()
        .gap_2()
        .child(
            kit::btn("undo-split-edit", "Undo edit")
                .small()
                .ghost()
                .enabled(open.editor.can_undo() && !open.applying)
                .tip(commands::tip_with_keys("Take back the last edit of the plan", "edit.undo"))
                .on(act(Action::Undo), cx),
        )
        .child({
            let refused = unplannable(ui);
            let again = kit::btn("plan-split-again", "Plan again…").small().ghost().enabled(refused.is_none());
            again.tip(refused.unwrap_or_else(|| "Look at what is sent, and ask for a new plan".to_owned())).on(act(Action::Again), cx)
        })
        .child(kit::btn("cancel-split", "Cancel").small().enabled(!open.applying).tip("Discard the plan (Esc)").on(act(Action::Cancel), cx))
        .child(split.on(act(Action::Apply), cx))
}

fn hint() -> String {
    let key = |id: &str| commands::find(id).and_then(|command| command.shortcut).map(commands::keys).unwrap_or_default();
    format!(
        "First commit at the top. Select a file or change, then Move to… ({}). {} and {} move a commit; Return edits it.",
        key("split-commit.move"),
        key("split-commit.move-up"),
        key("split-commit.move-down"),
    )
}

fn header<T: Desk>(ui: &Ui, open: &Open, cx: &Context<T>) -> Div {
    let editor = &open.editor;
    let held = refusal(ui).filter(|_| !open.applying);
    let note = editor.note().map(str::to_owned).or_else(|| editor.mended());
    div()
        .flex_shrink_0()
        .px_3()
        .py_2()
        .flex()
        .flex_col()
        .gap_1()
        .bg(rgb(palette().panel))
        .border_b_1()
        .border_color(rgb(palette().line))
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap_x_3()
                .gap_y_1()
                .child(
                    div()
                        .flex_1()
                        .min_w(px(220.))
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(kit::icon("list-tree").size(px(14.)).flex_shrink_0().text_color(rgb(palette().text_3)))
                        .child(kit::fit(editor.heading()).size(TEXT_TITLE).weight(FontWeight::SEMIBOLD))
                        .child(
                            div()
                                .flex_shrink_0()
                                .font_family(MONO)
                                .text_size(px(11.5))
                                .text_color(rgb(palette().text_3))
                                .child(short(&editor.source().commit).to_owned()),
                        ),
                )
                .child(actions(ui, open, cx)),
        )
        .child(kit::muted(editor.summary()))
        .child(kit::muted(hint()))
        .children(note.map(|note| div().text_size(px(TEXT_SMALL)).text_color(rgb(palette().text_2)).child(note)))
        .children(held.map(|text| warning(text, palette().modified)))
}

fn plan_list<T: Desk>(open: &Open, width: f32, cx: &mut Context<T>) -> Div {
    let list = uniform_list(
        "split-rows",
        open.editor.rows().len(),
        cx.processor(|app, range: Range<usize>, _, cx| {
            let state = app.ui().split.open.as_ref().map(|open| &open.editor);
            let rows: Vec<Stateful<Div>> = match state {
                Some(_) => range.filter_map(|index| row(app.ui().split.editor()?, index, cx)).collect(),
                None => Vec::new(),
            };
            rows
        }),
    )
    .track_scroll(&open.scroll)
    .flex_1()
    .min_h_0();
    div()
        .w(px(width))
        .flex_shrink_0()
        .min_h_0()
        .flex()
        .flex_col()
        .bg(rgb(palette().canvas))
        .child(list)
        .child(kit::scrollbar("split-rows-scrollbar", &open.scroll))
}

fn tools<T: Desk>(ui: &Ui, editor: &Editor, cx: &Context<T>) -> Div {
    let idle = !ui.split.applying();
    let tool = |id: &'static str, label: &'static str, icon: &'static str, refused: Option<&'static str>, tip: &str, command: &str| {
        let tip = refused.map_or_else(|| commands::tip_with_keys(tip, command), str::to_owned);
        kit::btn(id, label).small().ghost().icon(icon).enabled(idle && refused.is_none()).tip(tip)
    };
    let moving = unmovable(editor);
    let bar = div().ml(px(-8.)).flex().flex_wrap().flex_shrink_0().items_center().gap(px(2.));
    let tip = if editor.current() == Some(&Row::Unplaced) { "Put all of these changes into one commit" } else { "Put this file or change into another commit" };
    let moves = tool("split-move-to", "Move to…", "commit", moving, tip, "split-commit.move")
        .menu(|at| act(Action::Pop { what: Pop::Move, row: None, at: Some(at) }), cx);
    if editor.place().is_none() {
        return bar.child(moves);
    }
    let empty = unremovable(editor).is_none();
    bar.child(tool("split-edit", "Edit message…", "pencil", None, "Edit the message of this commit", "split-commit.edit").on(act(Action::Edit(None)), cx))
        .child(moves)
        .child(match empty {
            true => tool("split-remove", "Remove", "trash", None, "Remove this empty commit", "split-commit.remove").on(act(Action::Remove), cx),
            false => tool("split-join", "Join", "merge", unjoinable(editor), "Join with the commit before it", "split-commit.join").on(act(Action::Join), cx),
        })
        .child(tool("split-up", "", "arrow-up", unshiftable(editor, -1), "Move this commit up", "split-commit.move-up").on(act(Action::Shift(-1)), cx))
        .child(tool("split-down", "", "arrow-down", unshiftable(editor, 1), "Move this commit down", "split-commit.move-down").on(act(Action::Shift(1)), cx))
}

fn message<T: Desk>(ui: &Ui, open: &Open, cx: &Context<T>) -> Stateful<Div> {
    let editor = &open.editor;
    let (title, ink) = match editor.part() {
        None => ("Not placed".to_owned(), palette().modified),
        Some(part) if part.summary.trim().is_empty() => ("No summary yet".to_owned(), palette().modified),
        Some(part) => (part.summary.clone(), palette().text),
    };
    let words = div()
        .id("split-message")
        .min_h_0()
        .max_h(px(MESSAGE_HEIGHT))
        .overflow_y_scroll()
        .track_scroll(&open.message)
        .flex()
        .flex_col()
        .gap_1()
        .child(div().text_size(px(TEXT_TITLE)).font_weight(FontWeight::SEMIBOLD).text_color(rgb(ink)).child(title));
    let words = match (editor.place(), editor.part()) {
        (Some(at), Some(part)) => {
            let added = editor.added_lines(at);
            words
                .when(!part.body.trim().is_empty(), |d| {
                    d.child(div().text_size(px(12.5)).text_color(rgb(palette().text_2)).child(part.body.trim().to_owned()))
                })
                .when(!added.is_empty(), |d| {
                    d.child(
                        div()
                            .mt_1()
                            .pl_2()
                            .border_l_2()
                            .border_color(rgb(palette().line_strong))
                            .flex()
                            .flex_col()
                            .child(kit::muted("Added by FastKraken"))
                            .children(added.into_iter().map(|line| {
                                div().font_family(MONO).text_size(px(11.5)).text_color(rgb(palette().text_2)).child(line)
                            })),
                    )
                })
                .when(!part.reason.is_empty(), |d| d.child(kit::muted(format!("Why: {}", part.reason))))
        }
        _ if editor.file().is_none() => words.child(kit::muted(UNPLACED)),
        _ => words.child(kit::muted(if editor.unshown() { UNSHOWN } else { ONE_UNPLACED })),
    };
    div()
        .id("split-part")
        .flex_shrink_0()
        .max_h(gpui::relative(MESSAGE_SHARE))
        .px_3()
        .py_2()
        .flex()
        .flex_col()
        .gap_1()
        .bg(rgb(palette().canvas))
        .border_b_1()
        .border_color(rgb(palette().line))
        .child(tools(ui, editor, cx))
        .child(words)
        .child(kit::scrollbar("split-message-scrollbar", &open.message))
}

fn footer(ui: &Ui) -> Div {
    let facts = facts(ui);
    let quiet: Vec<String> = facts.iter().filter(|(_, warn)| !warn).map(|(text, _)| text.clone()).collect();
    let loud = facts.into_iter().filter(|(_, warn)| *warn).map(|(text, _)| kit::muted(text).text_color(rgb(palette().modified)));
    div()
        .flex_shrink_0()
        .px_3()
        .py_2()
        .flex()
        .flex_col()
        .gap(px(2.))
        .bg(rgb(palette().panel))
        .border_t_1()
        .border_color(rgb(palette().line))
        .child(kit::muted(PROMISE).text_color(rgb(palette().text_2)))
        .when(!quiet.is_empty(), |d| d.child(kit::muted(quiet.join(" "))))
        .children(loud)
}

pub(crate) fn diff_title(ui: &Ui) -> (String, Option<String>) {
    let Some(editor) = ui.split.editor() else { return Default::default() };
    if let Some((path, from)) = editor.file().and_then(|file| editor.paths(file)) {
        return (path.to_string_lossy().into_owned(), from.map(|from| from.to_string_lossy().into_owned()));
    }
    let title = match editor.place() {
        Some(at) => format!("All changes in commit {}", at + 1),
        None => "All changes that are not placed".to_owned(),
    };
    (title, None)
}

pub(crate) fn list_id(ui: &Ui) -> String {
    ui.split.open.as_ref().map_or_else(String::new, |open| format!("split-patch-{:?}", open.focus()))
}

pub(crate) fn render<T: Desk>(app: &T, window: &Window, cx: &mut Context<T>) -> Div {
    let ui = app.ui();
    if let Some(page) = ui.split.page() {
        return proposal_page::render(app, page, window, cx);
    }
    let Some(open) = ui.split.open.as_ref() else { return div().flex_1() };
    let width = view::split_width(ui, unzoomed(window.viewport_size().width));
    let header = header(ui, open, cx);
    let list = plan_list(open, width, cx);
    let message = message(ui, open, cx);
    let diff = view::diff_pane(app, window, cx);
    div()
        .flex_1()
        .min_w_0()
        .min_h_0()
        .flex()
        .flex_col()
        .bg(rgb(palette().canvas))
        .child(header)
        .child(
            div()
                .flex_1()
                .min_h_0()
                .flex()
                .child(list)
                .child(view::divider(view::Column::Split, cx))
                .child(div().flex_1().min_w_0().min_h_0().flex().flex_col().child(message).child(diff)),
        )
        .child(footer(ui))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn trees(name: &str, count: usize) -> Vec<String> {
        (0..count).map(|at| format!("{name}{at}")).collect()
    }

    fn commit(place: usize) -> Focus {
        Focus { place: Some(place), file: None }
    }

    #[test]
    fn a_preview_of_an_older_plan_is_never_current_unless_its_commit_comes_before_the_edit() {
        let mut preview = Preview::default();
        assert!(preview.landed(Asked { ticket: 1, focus: commit(1), revision: 0 }, 1, trees("a", 3)));
        assert!(preview.current(commit(1)));
        assert!(!preview.current(commit(2)));
        preview.changed(2);
        assert!(preview.current(commit(1)), "nothing up to the second commit changed");
        assert_eq!(preview.trees, trees("a", 2));
        preview.changed(1);
        assert!(!preview.current(commit(1)));
        preview.changed(2);
        assert!(!preview.current(commit(1)), "a later edit does not make an old preview current again");
        assert_eq!(preview.trees, trees("a", 1));
    }

    #[test]
    fn only_the_preview_asked_for_last_is_shown_whichever_lands_first() {
        let (first, second) = (Asked { ticket: 1, focus: commit(0), revision: 0 }, Asked { ticket: 2, focus: commit(1), revision: 0 });
        let mut preview = Preview { reading: true, ..Preview::default() };
        assert!(!preview.landed(first, 2, trees("a", 1)));
        assert!(preview.reading && preview.shown.is_none());
        assert!(preview.landed(second, 2, trees("a", 2)));
        assert!(!preview.reading && preview.current(commit(1)));
        let mut preview = Preview { reading: true, ..Preview::default() };
        assert!(preview.landed(second, 2, trees("a", 2)));
        assert!(!preview.landed(first, 2, trees("a", 1)));
        assert!(preview.current(commit(1)));
        assert_eq!(preview.trees, trees("a", 2), "fewer trees do not replace more");
    }

    #[test]
    fn trees_of_an_older_plan_are_not_kept_for_a_newer_one() {
        let (old, new) = (Asked { ticket: 1, focus: commit(2), revision: 0 }, Asked { ticket: 2, focus: commit(2), revision: 1 });
        let mut preview = Preview::default();
        preview.changed(0);
        assert!(!preview.landed(old, 2, trees("old", 3)));
        assert!(preview.trees.is_empty());
        assert!(preview.landed(new, 2, trees("new", 3)));
        assert_eq!(preview.trees, trees("new", 3));
        preview.changed(1);
        assert!(!preview.landed(old, 3, trees("old", 3)));
        assert_eq!(preview.trees, trees("new", 1));
    }
}
