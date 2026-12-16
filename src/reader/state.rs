use super::{Base, Change, Group, Local, Message, Note, Problem, Resolved, Scope, bases::Picker};
use crate::{
    Tab,
    diff_doc::{self, DiffDoc, Source},
    inspection,
    navigate::{self, Move},
    notice::Notice,
    pull_request::Known,
    repository::{ChangedFile, Commit, DiffOptions},
    view::{self, Centre, Desk, DiffLayout, Selection, Tone, Ui},
};
use gpui::{Context, FocusHandle, ScrollHandle, ScrollStrategy, UniformListScrollHandle, Window};
use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

pub(crate) const PAGE: usize = 200;

#[derive(Clone, Debug)]
pub(crate) enum Action {
    Open(Scope),
    Retry,
    ToggleBases,
    Base(Base),
    Together,
    Commit(String),
    MoreCommits,
    File(PathBuf),
    Back,
    Close,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum At {
    Together,
    Commit(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum List {
    Commits,
    Files,
}

pub(super) struct Leaf {
    pub(super) change: Change,
    pub(super) files: Vec<ChangedFile>,
    pub(super) notes: Vec<Note>,
}

pub(super) struct Page {
    pub(super) change: Change,
    pub(super) file: ChangedFile,
    pub(super) doc: DiffDoc,
    pub(super) layout: DiffLayout,
}

pub(super) struct Open {
    pub(super) scope: Scope,
    pub(super) hidden: usize,
    pub(super) resolved: Option<Resolved>,
    pub(super) problem: Option<Problem>,
    pub(super) resolving: bool,
    pub(super) rows: Vec<Commit>,
    pub(super) paging: bool,
    pub(super) at: At,
    pub(super) commit: Option<Commit>,
    pub(super) leaf: Option<Leaf>,
    pub(super) leaf_problem: Option<Problem>,
    pub(super) file: Option<PathBuf>,
    pub(super) lost: Option<PathBuf>,
    pub(super) page: Option<Page>,
    pub(super) page_problem: Option<Problem>,
    pub(super) reading: bool,
    pub(super) list: List,
    pub(super) commit_scroll: UniformListScrollHandle,
    pub(super) file_scroll: UniformListScrollHandle,
    pub(super) page_scroll: UniformListScrollHandle,
    pub(super) message_scroll: ScrollHandle,
    stop: Arc<AtomicBool>,
    focus: Option<FocusHandle>,
    under: [bool; 14],
}

impl Open {
    fn new(scope: Scope, hidden: usize, focus: Option<FocusHandle>, under: [bool; 14]) -> Self {
        Self {
            scope,
            hidden,
            resolved: None,
            problem: None,
            resolving: true,
            rows: Vec::new(),
            paging: false,
            at: At::Together,
            commit: None,
            leaf: None,
            leaf_problem: None,
            file: None,
            lost: None,
            page: None,
            page_problem: None,
            reading: false,
            list: List::Files,
            commit_scroll: UniformListScrollHandle::new(),
            file_scroll: UniformListScrollHandle::new(),
            page_scroll: UniformListScrollHandle::new(),
            message_scroll: ScrollHandle::new(),
            stop: Arc::default(),
            focus,
            under,
        }
    }

    pub(super) fn files(&self) -> &[ChangedFile] {
        self.leaf.as_ref().map_or(&[], |leaf| leaf.files.as_slice())
    }

    pub(super) fn together(&self) -> bool {
        self.resolved.as_ref().is_some_and(|found| found.net.is_some()) && !matches!(self.scope, Scope::Commit(_))
    }

    pub(super) fn commit_lines(&self) -> usize {
        let listed = self.resolved.as_ref().map_or(0, |found| found.commits.len());
        usize::from(self.together()) + self.rows.len() + usize::from(self.rows.len() < listed)
    }

    fn file_index(&self) -> Option<usize> {
        let wanted = self.file.as_ref()?;
        self.files().iter().position(|file| file.path == *wanted)
    }

    pub(super) fn commit_index(&self) -> Option<usize> {
        match &self.at {
            At::Together => self.together().then_some(0),
            At::Commit(oid) => Some(self.rows.iter().position(|row| row.oid == *oid)? + usize::from(self.together())),
        }
    }
}

impl Drop for Open {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

pub(crate) struct State {
    pub(super) open: Option<Open>,
    ticket: u64,
    page_ticket: u64,
    listed: Option<Result<(), String>>,
    pub(super) picker: Picker,
    pub(super) message: inspection::Message,
}

impl State {
    pub(crate) fn new(cx: &mut Context<Tab>) -> Self {
        Self {
            open: None,
            ticket: 0,
            page_ticket: 0,
            listed: None,
            picker: Picker::new(cx),
            message: inspection::Message::new(cx),
        }
    }

    pub(crate) fn open(&self) -> bool {
        self.open.is_some()
    }

    pub(crate) fn scope(&self) -> Option<&Scope> {
        self.open.as_ref().map(|open| &open.scope)
    }

    pub(crate) fn resolved(&self) -> Option<&Resolved> {
        self.open.as_ref()?.resolved.as_ref()
    }

    pub(crate) fn at(&self) -> Option<&At> {
        self.open.as_ref().map(|open| &open.at)
    }

    pub(crate) fn files(&self) -> &[ChangedFile] {
        self.open.as_ref().map_or(&[], Open::files)
    }

    pub(crate) fn file(&self) -> Option<&PathBuf> {
        self.open.as_ref()?.file.as_ref()
    }

    pub(crate) fn commits(&self) -> &[Commit] {
        self.open.as_ref().map_or(&[], |open| open.rows.as_slice())
    }

    pub(crate) fn doc(&self) -> Option<&DiffDoc> {
        self.open.as_ref()?.page.as_ref().map(|page| &page.doc)
    }

    pub(crate) fn words(&self, cx: &gpui::App) -> (String, String) {
        let text = |field: &gpui::Entity<view::CommitInput>| field.read(cx).text().to_owned();
        (text(&self.message.subject), text(&self.message.body))
    }

    pub(crate) fn filter_bases(&self, text: &str, cx: &mut gpui::App) {
        self.picker.filter.update(cx, |field, cx| field.set_text(text, cx));
    }

    pub(super) fn unlisted(&self) -> bool {
        matches!(self.listed, Some(Err(_)))
    }

    pub(crate) fn settled(&self) -> bool {
        self.open.as_ref().is_some_and(|open| !open.resolving && !open.paging && !open.reading)
    }

    fn close(&mut self) -> Option<Open> {
        self.ticket += 1;
        self.page_ticket += 1;
        self.picker.close();
        self.open.take()
    }
}

pub(crate) fn showing(ui: &Ui) -> bool {
    view::centre(ui) == Centre::Reader && !ui.preferences.open()
}

pub(crate) fn choosing(ui: &Ui) -> bool {
    ui.reader.picker.open()
}

fn beneath(ui: &Ui) -> [bool; 14] {
    [
        ui.diff_open,
        ui.search.open(),
        ui.blame.open(),
        ui.file_history.open(),
        ui.browse.open(),
        ui.rebase_editor.open(),
        ui.merge.editing().is_some(),
        ui.conflict.showing().is_some(),
        ui.refs.list_open,
        ui.sync.options_open(),
        ui.publish.branch_open(),
        ui.stash.options_open(),
        ui.commit_options.picking(),
        ui.author_picker.open(),
    ]
}

pub(crate) fn settle(ui: &mut Ui) {
    let now = beneath(ui);
    let Some(open) = ui.reader.open.as_mut() else { return };
    let uncovered = open.under.iter().zip(now).any(|(was, is)| !was && is);
    open.under = now;
    if uncovered {
        ui.reader.close();
    }
}

pub(crate) fn leave(ui: &mut Ui) {
    ui.reader.close();
}

pub(crate) fn hides(ui: &Ui, action: &view::Action) -> Option<&'static str> {
    use view::Action as A;
    if !showing(ui) {
        return None;
    }
    match action {
        A::ToggleSidebar | A::TogglePanel => Some("Close Reader to show or hide the side panels"),
        A::Sidebar(crate::sidebar::Action::FocusFilter) => Some("Close Reader to filter the sidebar"),
        A::FileList(crate::file_list::Action::Filter(_)) => Some("Close Reader to filter the list of files"),
        A::Commit | A::CommitAll => Some("Close Reader to commit"),
        _ => None,
    }
}

pub(crate) fn refusal(ui: &Ui) -> Option<String> {
    if ui.rebase_editor.open() {
        return Some("Finish or cancel the interactive rebase first".to_owned());
    }
    ui.merge.editing().map(|_| "Close the conflict you are resolving first".to_owned())
}

pub(crate) fn dispatch(tab: &mut Tab, action: Action, window: &mut Window, cx: &mut Context<Tab>) {
    match action {
        Action::Open(scope) => open(tab, scope, window, cx),
        Action::Retry => retry(tab, cx),
        Action::ToggleBases => {
            if tab.ui.reader.picker.open() {
                tab.ui.reader.picker.close();
                view::focus(&tab.ui, window);
            } else if matches!(tab.ui.reader.scope(), Some(Scope::Branch { .. })) {
                tab.ui.reader.picker.start(window, cx);
            }
        }
        Action::Base(chosen) => {
            tab.ui.reader.picker.close();
            view::focus(&tab.ui, window);
            let Some(open) = tab.ui.reader.open.as_mut() else { return };
            if let Scope::Branch { base, .. } = &mut open.scope {
                *base = chosen;
                load(tab, cx);
            }
        }
        Action::Together => {
            let Some(open) = tab.ui.reader.open.as_mut() else { return };
            if open.together() {
                open.list = List::Commits;
                turn(tab, At::Together, cx);
            }
        }
        Action::Commit(oid) => {
            let Some(open) = tab.ui.reader.open.as_mut() else { return };
            if open.resolved.as_ref().is_some_and(|found| found.commits.contains(&oid)) {
                open.list = List::Commits;
                turn(tab, At::Commit(oid), cx);
            }
        }
        Action::MoreCommits => more_commits(tab, cx),
        Action::File(path) => {
            let Some(open) = tab.ui.reader.open.as_mut() else { return };
            if open.files().iter().any(|file| file.path == path) {
                open.list = List::Files;
                open.lost = None;
                open.file = Some(path);
                read(tab, cx);
            }
        }
        Action::Back if tab.ui.reader.picker.open() => {
            tab.ui.reader.picker.close();
            view::focus(&tab.ui, window);
        }
        Action::Back if tab.ui.reader.message.focused(window, cx) => view::focus(&tab.ui, window),
        Action::Back | Action::Close => close(tab, window, cx),
    }
    cx.notify();
}

fn open(tab: &mut Tab, scope: Scope, window: &mut Window, cx: &mut Context<Tab>) {
    if tab.repo.is_none() || tab.ui.dialog_open() {
        return;
    }
    if let Some(reason) = refusal(&tab.ui) {
        tab.ui.notices.show(Notice::new(Tone::Info, reason, ""));
        return;
    }
    if tab.ui.preferences.open() {
        crate::preferences::dispatch(tab, crate::preferences::Action::Close, window, cx);
    }
    if tab.ui.activity.open() {
        tab.ui.activity.close();
    }
    let hidden = match &scope {
        Scope::Commits(picks) => crate::compare::out_of_sight(&tab.ui, picks.iter().map(String::as_str)),
        _ => 0,
    };
    let focus = match tab.ui.reader.close() {
        Some(mut before) => before.focus.take(),
        None => window.focused(cx),
    };
    let under = beneath(&tab.ui);
    tab.ui.reader.open = Some(Open::new(scope, hidden, focus, under));
    view::focus(&tab.ui, window);
    load(tab, cx);
}

fn close(tab: &mut Tab, window: &mut Window, _: &mut Context<Tab>) {
    let Some(mut open) = tab.ui.reader.close() else { return };
    match open.focus.take() {
        Some(focus) => window.focus(&focus),
        None => view::focus(&tab.ui, window),
    }
}

fn retry(tab: &mut Tab, cx: &mut Context<Tab>) {
    let Some(open) = tab.ui.reader.open.as_ref() else { return };
    if open.problem.is_some() && matches!(open.scope, Scope::Branch { .. }) {
        tab.ui.reader.listed = None;
        load(tab, cx);
        crate::refs::refresh(tab, cx);
    } else if open.problem.is_some() || open.resolved.is_none() {
        load(tab, cx);
    } else if open.leaf.is_none() {
        let at = open.at.clone();
        turn(tab, at, cx);
    } else {
        read(tab, cx);
    }
}

pub(crate) fn refs_loaded(tab: &mut Tab, cx: &mut Context<Tab>) {
    tab.ui.reader.listed = Some(Ok(()));
    if matches!(tab.ui.reader.scope(), Some(Scope::Branch { .. })) {
        load(tab, cx);
    }
}

pub(crate) fn refs_failed(tab: &mut Tab, error: &str, cx: &mut Context<Tab>) {
    tab.ui.reader.listed = Some(Err(error.to_owned()));
    if matches!(tab.ui.reader.scope(), Some(Scope::Branch { .. })) {
        load(tab, cx);
    }
}

fn load(tab: &mut Tab, cx: &mut Context<Tab>) {
    let Some(repo) = tab.repo.clone() else { return };
    let epoch = tab.epoch;
    let Some(scope) = tab.ui.reader.scope().cloned() else { return };
    let suggested = scope.suggestion(Known::of(&tab.ui));
    let state = &mut tab.ui.reader;
    state.ticket += 1;
    let ticket = state.ticket;
    let listed = match &scope {
        Scope::Branch { .. } => state.listed.clone(),
        _ => Some(Ok(())),
    };
    let Some(open) = state.open.as_mut() else { return };
    open.stop.store(true, Ordering::Relaxed);
    open.stop = Arc::default();
    match listed {
        Some(Ok(())) => {}
        None => {
            open.resolving = true;
            open.problem = None;
            return;
        }
        Some(Err(error)) => {
            open.resolving = false;
            open.problem = Some(Problem::Git(error));
            return;
        }
    }
    open.resolving = true;
    let wanted = open.rows.len().max(PAGE);
    let local = Local::of(&repo).stopped_by(open.stop.clone());
    Tab::work(
        cx,
        move || {
            let found = local.resolve(&scope, suggested.as_deref())?;
            let rows = local.commits(&found.commits[..found.commits.len().min(wanted)])?;
            Ok::<_, Problem>((found, rows))
        },
        move |tab, result, cx| {
            if tab.epoch != epoch || tab.ui.reader.ticket != ticket {
                return;
            }
            let Some(open) = tab.ui.reader.open.as_mut() else { return };
            open.resolving = false;
            open.paging = false;
            match result {
                Ok((found, rows)) => landed(tab, found, rows, cx),
                Err(problem) => open.problem = Some(problem),
            }
            cx.notify();
        },
    );
}

fn landed(tab: &mut Tab, found: Resolved, rows: Vec<Commit>, cx: &mut Context<Tab>) {
    let Some(open) = tab.ui.reader.open.as_mut() else { return };
    let fresh = open.resolved.is_none();
    let same = open.resolved.as_ref() == Some(&found) && open.leaf.is_some();
    open.problem = None;
    open.rows = rows;
    if same {
        return;
    }
    let kept = match &open.at {
        At::Commit(oid) => found.commits.contains(oid),
        At::Together => !fresh && found.net.is_some(),
    };
    let one = matches!(open.scope, Scope::Commit(_));
    let first = found.commits.first().cloned();
    open.resolved = Some(found);
    let at = match first {
        _ if kept => open.at.clone(),
        Some(oid) if one || !open.together() => At::Commit(oid),
        _ => At::Together,
    };
    if fresh && !open.together() && !one {
        open.list = List::Commits;
    }
    turn(tab, at, cx);
}

fn turn(tab: &mut Tab, at: At, cx: &mut Context<Tab>) {
    let Some(repo) = tab.repo.clone() else { return };
    let epoch = tab.epoch;
    let state = &mut tab.ui.reader;
    state.page_ticket += 1;
    let ticket = state.page_ticket;
    let Some(open) = state.open.as_mut() else { return };
    if open.at != at {
        open.commit = None;
        open.leaf = None;
        open.lost = None;
        open.page = None;
        open.page_problem = None;
        open.file_scroll = UniformListScrollHandle::new();
        open.message_scroll = ScrollHandle::new();
    }
    open.at = at.clone();
    open.leaf_problem = None;
    let oid = match at {
        At::Commit(oid) => oid,
        At::Together => {
            let net = open.resolved.as_ref().and_then(|found| found.net.clone());
            match net {
                Some(net) => show(tab, Leaf { change: net.change, files: net.files, notes: Vec::new() }, cx),
                None => {
                    open.leaf = None;
                    open.page = None;
                    open.reading = false;
                }
            }
            return;
        }
    };
    if let Some(index) = open.commit_index() {
        open.commit_scroll.scroll_to_item(index, ScrollStrategy::Center);
    }
    open.reading = true;
    let local = Local::of(&repo);
    Tab::work(
        cx,
        move || {
            let commit = local.commits(std::slice::from_ref(&oid))?.pop();
            let commit = commit.ok_or(Problem::Missing { oid: oid.clone(), partial: false })?;
            let message = local.message(&oid)?;
            let group = local.group(&commit);
            Ok::<_, Problem>((commit, message, group))
        },
        move |tab, result: Result<(Commit, Message, Result<Group, Problem>), Problem>, cx| {
            if tab.epoch != epoch || tab.ui.reader.page_ticket != ticket {
                return;
            }
            let State { open, message: words, .. } = &mut tab.ui.reader;
            let Some(open) = open.as_mut() else { return };
            let group = result.and_then(|(commit, message, group)| {
                words.subject.update(cx, |field, cx| field.show(subject(&message.subject), cx));
                words.body.update(cx, |field, cx| field.show(&message.body, cx));
                open.commit = Some(commit);
                group
            });
            match group {
                Ok(Group { change, files, notes, .. }) => show(tab, Leaf { change, files, notes }, cx),
                Err(problem) => {
                    open.reading = false;
                    open.leaf = None;
                    open.page = None;
                    open.leaf_problem = Some(problem);
                }
            }
            cx.notify();
        },
    );
}

pub(super) fn subject(written: &str) -> &str {
    if written.trim().is_empty() { "No commit message" } else { written }
}

fn followed(files: &[ChangedFile], wanted: &PathBuf) -> Option<usize> {
    let named = files.iter().position(|file| file.path == *wanted);
    named.or_else(|| files.iter().position(|file| file.from.as_ref() == Some(wanted)))
}

fn show(tab: &mut Tab, leaf: Leaf, cx: &mut Context<Tab>) {
    let Some(open) = tab.ui.reader.open.as_mut() else { return };
    let refreshed = open.leaf.is_some();
    let was = open.file_index();
    let before = open.file.take();
    let found = before.as_ref().and_then(|path| followed(&leaf.files, path));
    let last = leaf.files.len().checked_sub(1);
    let index = found.or_else(|| last.map(|last| was.unwrap_or(0).min(last)));
    if refreshed && found.is_none() && before.is_some() {
        open.lost = before;
    }
    open.file = index.and_then(|index| leaf.files.get(index)).map(|file| file.path.clone());
    open.leaf = Some(leaf);
    if let Some(index) = index {
        open.file_scroll.scroll_to_item(index, ScrollStrategy::Center);
    }
    read(tab, cx);
}

fn read(tab: &mut Tab, cx: &mut Context<Tab>) {
    let Some(repo) = tab.repo.clone() else { return };
    let epoch = tab.epoch;
    let cells = tab.ui.diff_text.face.tab;
    let state = &mut tab.ui.reader;
    state.page_ticket += 1;
    let ticket = state.page_ticket;
    let Some(open) = state.open.as_mut() else { return };
    open.reading = false;
    open.page_problem = None;
    let chosen = open.file_index().and_then(|index| open.files().get(index)).cloned();
    let (Some(leaf), Some(file)) = (open.leaf.as_ref(), chosen) else {
        open.page = None;
        return;
    };
    let change = leaf.change.clone();
    if open.page.as_ref().is_some_and(|page| page.change == change && page.file == file) {
        return;
    }
    if !open.page.as_ref().is_some_and(|page| page.file.path == file.path) {
        open.page = None;
        open.page_scroll = UniformListScrollHandle::new();
    }
    open.reading = true;
    let local = Local::of(&repo);
    Tab::work(
        cx,
        move || {
            let doc = document(&local, &change, &file)?;
            let layout = DiffLayout::new(&doc, cells);
            Ok::<_, Problem>(Page { change, file, doc, layout })
        },
        move |tab, result, cx| {
            if tab.epoch != epoch || tab.ui.reader.page_ticket != ticket {
                return;
            }
            let Some(open) = tab.ui.reader.open.as_mut() else { return };
            open.reading = false;
            match result {
                Ok(page) => open.page = Some(page),
                Err(problem) => {
                    open.page = None;
                    open.page_problem = Some(problem);
                }
            }
            cx.notify();
        },
    );
}

fn document(local: &Local, change: &Change, file: &ChangedFile) -> Result<DiffDoc, Problem> {
    let options = DiffOptions::default();
    let diff = local.patch(change, Some(file), options)?;
    let blobs = diff_doc::binary_blobs(&diff.text);
    let sizes = if blobs.is_empty() { Default::default() } else { local.repository().object_sizes(&blobs).unwrap_or_default() };
    let mut doc = DiffDoc::build(&Source {
        text: &diff.text,
        stageable: false,
        truncated: diff.truncated,
        sizes: &sizes,
        working_size: None,
        options,
    });
    let ends = Selection::Compare {
        from: crate::compare::Rev::Commit(change.from.clone()),
        to: crate::compare::Rev::Commit(change.to.clone()),
        since_fork: false,
    };
    crate::lfs::recognise(local.repository(), &mut doc, &ends);
    Ok(doc)
}

fn more_commits(tab: &mut Tab, cx: &mut Context<Tab>) {
    let Some(repo) = tab.repo.clone() else { return };
    let epoch = tab.epoch;
    let state = &mut tab.ui.reader;
    let ticket = state.ticket;
    let Some(open) = state.open.as_mut() else { return };
    let Some(found) = open.resolved.as_ref().filter(|_| !open.paging && !open.resolving) else { return };
    let start = open.rows.len();
    let next: Vec<String> = found.commits.iter().skip(start).take(PAGE).cloned().collect();
    if next.is_empty() {
        return;
    }
    open.paging = true;
    let local = Local::of(&repo);
    Tab::work(
        cx,
        move || local.commits(&next),
        move |tab, result, cx| {
            if tab.epoch != epoch || tab.ui.reader.ticket != ticket {
                return;
            }
            let Some(open) = tab.ui.reader.open.as_mut() else { return };
            open.paging = false;
            match result {
                Ok(rows) if open.rows.len() == start => open.rows.extend(rows),
                Ok(_) => {}
                Err(problem) => tab.error(problem.text(), cx),
            }
            cx.notify();
        },
    );
}

fn rows_in_view(handle: &UniformListScrollHandle, row: f32) -> usize {
    let height = crate::theme::unzoomed(handle.0.borrow().base_handle.bounds().size.height);
    navigate::page_rows(height, crate::theme::pitch(row))
}

pub(crate) fn key(tab: &mut Tab, action: navigate::Action, window: &mut Window, cx: &mut Context<Tab>) {
    use navigate::Action as Key;
    if tab.ui.reader.picker.open() {
        super::bases::key(tab, action, window, cx);
        return;
    }
    let Some(open) = tab.ui.reader.open.as_mut() else { return };
    match action {
        Key::Page(_) | Key::Home | Key::End => navigate::scroll_lines(&open.page_scroll, action),
        Key::Left => open.list = List::Commits,
        Key::Right => open.list = List::Files,
        Key::Step(_) | Key::First | Key::Last => {
            let Some(step) = navigate::how(action, rows_in_view(&open.file_scroll, crate::theme::FILE_ROW)) else { return };
            match open.list {
                List::Files => step_file(tab, step, window, cx),
                List::Commits => step_commit(tab, step, window, cx),
            }
            return;
        }
        Key::Choose | Key::Parent | Key::Child => return,
    }
    cx.notify();
}

fn step_file(tab: &mut Tab, step: Move, window: &mut Window, cx: &mut Context<Tab>) {
    let Some(open) = tab.ui.reader.open.as_ref() else { return };
    let Some(index) = navigate::moved(open.file_index(), open.files().len(), step) else { return };
    open.file_scroll.scroll_to_item(index, ScrollStrategy::Center);
    let path = open.files()[index].path.clone();
    tab.dispatch(view::Action::Reader(Action::File(path)), window, cx);
}

fn step_commit(tab: &mut Tab, step: Move, window: &mut Window, cx: &mut Context<Tab>) {
    let Some(open) = tab.ui.reader.open.as_ref() else { return };
    let Some(index) = navigate::moved(open.commit_index(), open.commit_lines(), step) else { return };
    open.commit_scroll.scroll_to_item(index, ScrollStrategy::Center);
    let together = usize::from(open.together());
    let action = if index < together {
        Action::Together
    } else {
        match open.rows.get(index - together) {
            Some(row) => Action::Commit(row.oid.clone()),
            None => Action::MoreCommits,
        }
    };
    tab.dispatch(view::Action::Reader(action), window, cx);
}
