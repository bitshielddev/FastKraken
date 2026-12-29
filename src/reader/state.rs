use super::{
    Base, Change, Group, Local, Message, Note, Problem, Resolved, Scope,
    article::To,
    away::{self, Away},
    bases::{Picker, Picking},
    chapters::{self, Chapters},
    courier::{Courier, Way},
    follow,
    limits::{LIMITS, Limits},
    look::{Choice, Look},
    page::{Page, Plain, View},
    pieces::Prose,
    places::Place,
    progress::{self, Progress},
    proposal::{self, Proposal},
    shelf::Shelf,
    shelf_page::{self, Shelves},
    steer::{self, Landing, Reading, Rest},
    telling,
    touches::Touch,
    trail::{self, Aim, Mode, Stop},
    walkthrough::Walkthrough,
};
use crate::{
    Tab,
    diff_doc::DiffDoc,
    diff_select, inspection,
    navigate::{self, Move},
    notice::Notice,
    pull_request::Known,
    repository::{ChangedFile, Commit, Repository},
    syntax,
    view::{self, Centre, Desk, Tone, Ui},
};
use gpui::{Context, FocusHandle, ScrollStrategy, Task, UniformListScrollHandle, Window};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

pub(crate) const PAGE: usize = 200;
const TRIED: usize = 12;

#[derive(Clone, Debug)]
pub(crate) enum Action {
    Open(Scope),
    Compare(Option<std::ffi::OsString>),
    Retry,
    ToggleBases,
    Base(Base),
    Together,
    Commit(String),
    MoreCommits,
    File(PathBuf),
    Revision(Touch),
    Earlier(bool),
    NextFile(bool),
    NextChange(bool),
    Show(View),
    ToggleLook,
    Set(Choice, bool),
    Size(i32),
    ToggleFocus,
    ToggleContents,
    Message,
    ReadFirst,
    Read(Mode),
    Slide(bool),
    Follow(To),
    NextLink(bool),
    CopySection(Option<usize>),
    Tell(bool),
    Section(usize),
    Return,
    Propose(proposal::Step),
    See(Scope, Due),
    Stop(Scope),
    Shelf(shelf_page::Step),
    Back,
    Close,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum At {
    Together,
    Commit(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Due {
    Preview,
    Article,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum List {
    Commits,
    Files,
    Text,
}

pub(super) struct Leaf {
    pub(super) change: Change,
    pub(super) files: Vec<ChangedFile>,
    pub(super) notes: Vec<Note>,
}

#[derive(Clone)]
pub(super) struct Return {
    path: PathBuf,
    view: View,
    plain: bool,
    landing: Option<Landing>,
    strayed: bool,
}

#[derive(Default)]
pub(super) struct Brush(pub(super) Arc<AtomicBool>);

impl Drop for Brush {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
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
    pub(super) reading: bool,
    pub(super) view: View,
    pub(super) plain: bool,
    pub(super) guest: Option<ChangedFile>,
    pub(super) mode: Mode,
    pub(super) chapters: Chapters,
    pub(super) trail: Vec<Stop>,
    pub(super) proposal: Option<Box<Proposal>>,
    pub(super) walkthrough: Option<Box<Walkthrough>>,
    pub(super) telling: bool,
    pub(super) due: Option<Due>,
    pub(super) bookmark: Option<(String, Aim)>,
    pub(super) cited: Option<telling::Cited>,
    pub(super) stale: bool,
    pub(super) resume: Option<Progress>,
    pub(super) rebased: bool,
    pub(super) seen: progress::Seen,
    pub(super) unfolded: bool,
    pub(super) touched: Option<Result<Vec<Vec<Touch>>, Problem>>,
    pub(super) returning: Option<Return>,
    pub(super) text: Reading,
    pub(super) list: List,
    pub(super) commit_scroll: UniformListScrollHandle,
    pub(super) file_scroll: UniformListScrollHandle,
    pub(super) section_scroll: UniformListScrollHandle,
    pub(super) root: PathBuf,
    stop: Arc<AtomicBool>,
    brush: Brush,
    focus: Option<FocusHandle>,
    under: [bool; 15],
}

impl Open {
    pub(super) fn new(scope: Scope, hidden: usize, focus: Option<FocusHandle>, under: [bool; 15]) -> Self {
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
            reading: false,
            view: View::File,
            plain: false,
            guest: None,
            mode: Mode::default(),
            chapters: Chapters::default(),
            trail: Vec::new(),
            proposal: None,
            walkthrough: None,
            telling: false,
            due: None,
            bookmark: None,
            cited: None,
            stale: false,
            resume: None,
            rebased: false,
            seen: progress::Seen::default(),
            unfolded: false,
            touched: None,
            returning: None,
            text: Reading::default(),
            list: List::Text,
            commit_scroll: UniformListScrollHandle::new(),
            file_scroll: UniformListScrollHandle::new(),
            section_scroll: UniformListScrollHandle::new(),
            root: PathBuf::new(),
            stop: Arc::default(),
            brush: Brush::default(),
            focus,
            under,
        }
    }

    pub(super) fn files(&self) -> &[ChangedFile] {
        self.leaf.as_ref().map_or(&[], |leaf| leaf.files.as_slice())
    }

    pub(super) fn together(&self) -> bool {
        self.resolved.as_ref().is_some_and(|found| found.net.is_some() || found.lost.is_some()) && !matches!(self.scope, Scope::Commit(_))
    }

    pub(super) fn commit_lines(&self) -> usize {
        let listed = self.resolved.as_ref().map_or(0, |found| found.commits.len());
        usize::from(self.together()) + self.rows.len() + usize::from(self.rows.len() < listed)
    }

    pub(super) fn file_index(&self) -> Option<usize> {
        let wanted = self.file.as_ref()?;
        self.files().iter().position(|file| file.path == *wanted)
    }

    pub(super) fn first(&self) -> At {
        let first = self.resolved.as_ref().and_then(|found| found.commits.first());
        match first {
            Some(oid) if !self.together() => At::Commit(oid.clone()),
            _ => At::Together,
        }
    }

    fn clear(&mut self, landing: Landing) {
        self.page = None;
        self.reading = false;
        self.leaf_text().renew(landing);
    }

    pub(super) fn pick(&mut self, path: Option<PathBuf>) {
        self.lost = None;
        self.guest = None;
        self.file = path;
        if let Some(back) = self.returning.as_mut().filter(|_| self.at != At::Together) {
            back.strayed = true;
        }
        self.retrace();
    }

    pub(super) fn beside(&self, forward: bool) -> Option<&ChangedFile> {
        let at = self.file_index()?;
        self.files().get(if forward { at + 1 } else { at.checked_sub(1)? })
    }

    pub(super) fn shown(&self) -> View {
        self.page.as_ref().map_or(self.view, |page| page.shown(self.view, self.plain))
    }

    pub(super) fn written(&self) -> bool {
        self.page.as_ref().is_some_and(|page| page.prose.is_some())
    }

    pub(super) fn choose(&mut self, view: View) {
        if self.written() && matches!(view, View::File | View::Preview) {
            self.plain = view == View::File;
        }
        self.view = if view == View::Preview { View::File } else { view };
    }

    pub(super) fn rest(&mut self) {
        (self.view, self.plain) = (View::File, false);
    }

    pub(super) fn prose(&self) -> Option<&Prose> {
        if let Some(proposal) = self.proposing() {
            return proposal.exact.as_ref();
        }
        match self.mode {
            Mode::Files => self.page.as_ref()?.prose(self.shown()),
            Mode::Chapters if self.tells() => self.telling().map(|told| &told.prose),
            Mode::Chapters => self.chapter().map(|chapter| &chapter.prose),
        }
    }

    pub(super) fn current(&self) -> Option<&ChangedFile> {
        match &self.guest {
            Some(guest) => Some(guest),
            None => self.files().get(self.file_index()?),
        }
    }

    pub(super) fn touches(&self) -> &[Touch] {
        let Some(Ok(touched)) = self.touched.as_ref().filter(|_| self.guest.is_none()) else { return &[] };
        let files = self.resolved.iter().flat_map(|found| &found.net).map(|net| net.files.as_slice()).next().unwrap_or_default();
        let wanted = match &self.at {
            At::Together => self.file_index(),
            At::Commit(oid) => {
                let path = self.file.as_ref();
                touched.iter().position(|touches| touches.iter().any(|touch| touch.oid == *oid && Some(&touch.path) == path))
            }
        };
        wanted.filter(|&index| index < files.len()).and_then(|index| touched.get(index)).map_or(&[], Vec::as_slice)
    }

    pub(super) fn revision(&self, earlier: bool) -> Option<At> {
        let touches = self.touches();
        let at = match &self.at {
            At::Together => touches.len(),
            At::Commit(oid) => touches.iter().position(|touch| touch.oid == *oid)?,
        };
        if earlier {
            return at.checked_sub(1).map(|index| At::Commit(touches[index].oid.clone()));
        }
        match touches.get(at + 1) {
            Some(touch) => Some(At::Commit(touch.oid.clone())),
            None if at < touches.len() && self.together() => Some(At::Together),
            None => None,
        }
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

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Laid {
    pub(crate) cells: Option<usize>,
    pub(crate) number: f32,
    pub(crate) rows: usize,
    pub(crate) marks: usize,
}

pub(crate) struct State {
    pub(super) open: Option<Open>,
    pub(super) away: Vec<Away>,
    pub(super) shelves: Shelves,
    ticket: u64,
    page_ticket: u64,
    page_stop: Brush,
    listed: Option<Result<(), String>>,
    pub(super) picker: Picker,
    pub(super) message: inspection::Message,
    pub(super) look: Look,
    pub(super) quiet: bool,
    pub(super) looking: bool,
    pub(super) contents: bool,
    pub(super) parked: Option<Progress>,
    pub(super) rested: Option<(Rest, Task<()>)>,
    pub(super) courier: Option<Arc<dyn Courier>>,
    pub(super) crew: Option<Arc<dyn Courier>>,
    pub(super) way: Way,
    pub(super) rehearsed: bool,
    pub(super) limits: Limits,
}

impl State {
    pub(crate) fn new(cx: &mut Context<Tab>) -> Self {
        let look = crate::settings::settings(cx).reader;
        Self {
            open: None,
            away: Vec::new(),
            shelves: Shelves::default(),
            ticket: 0,
            page_ticket: 0,
            page_stop: Brush::default(),
            listed: None,
            picker: Picker::new(cx),
            message: inspection::Message::styled(cx, look.subject(), look.body()),
            look,
            quiet: false,
            looking: false,
            contents: false,
            parked: None,
            rested: None,
            courier: None,
            crew: None,
            way: Way::Request,
            rehearsed: false,
            limits: LIMITS,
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

    pub(crate) fn page(&self) -> Option<&Page> {
        self.open.as_ref()?.page.as_ref()
    }

    pub(crate) fn view(&self) -> Option<View> {
        self.open.as_ref().filter(|open| open.mode == Mode::Files).map(Open::shown)
    }

    pub(crate) fn doc(&self) -> Option<&DiffDoc> {
        let open = self.open.as_ref()?;
        open.page.as_ref()?.sheet(open.shown()).ok().map(|sheet| &sheet.doc)
    }

    pub(crate) fn look(&self) -> Look {
        Look { body: self.unfolded(), ..self.look }
    }

    pub(crate) fn quiet(&self) -> bool {
        self.quiet
    }

    pub(crate) fn listed(&self) -> bool {
        listing(self)
    }

    pub(crate) fn spot(&self) -> Option<(Place, f32)> {
        steer::spot(self)
    }

    pub(crate) fn laid(&self) -> Option<Laid> {
        let text = &self.open.as_ref()?.text;
        Some(Laid {
            cells: text.frame.cells,
            number: text.frame.number,
            rows: text.rows(),
            marks: self.open.as_ref()?.marked(&self.look).len(),
        })
    }

    pub(crate) fn traced(&self) -> bool {
        self.open.as_ref().is_some_and(|open| open.touched.is_some())
    }

    pub(crate) fn applies(&self, choice: Choice) -> bool {
        let Some(open) = self.open.as_ref().filter(|open| open.proposing().is_none()) else { return false };
        if open.mode == Mode::Chapters {
            return choice == Choice::Numbers && (open.chapter().is_some() || open.telling().is_some());
        }
        match choice {
            Choice::Wrap | Choice::Numbers => open.lines().is_some(),
            Choice::Marks => open.prose().is_some() || (open.lines().is_some() && open.shown() == View::File),
            Choice::Whole => open.lines().is_some() && open.shown() == View::Diff,
            Choice::Body => self.message_drawn(),
            Choice::Column => !self.quiet,
        }
    }

    pub(crate) fn steps(&self) -> (Option<usize>, usize) {
        self.open.as_ref().map_or((None, 0), |open| (open.text.change(), open.text.stops.len()))
    }

    pub(crate) fn top(&self) -> (f32, f32) {
        self.open.as_ref().map_or((0., 0.), |open| (open.text.sight.top, open.text.sight.head))
    }

    pub(crate) fn message_drawn(&self) -> bool {
        let open = self.open.as_ref().filter(|open| !self.quiet && open.mode == Mode::Files && open.proposing().is_none());
        open.is_some_and(|open| match &open.at {
            At::Together => open.page.as_ref().is_some_and(|page| page.latest.is_some()),
            At::Commit(_) => open.commit.is_some(),
        })
    }

    pub(super) fn unfolded(&self) -> bool {
        match &self.open {
            Some(open) if open.at == At::Together => open.unfolded,
            _ => self.look.body,
        }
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
        self.open.as_ref().is_some_and(|open| !open.resolving && !open.paging && !open.reading) && self.proposed()
    }

    pub(crate) fn prose_there(&self) -> bool {
        self.open.as_ref().is_some_and(Open::written)
    }

    pub(crate) fn reading_view(&self) -> View {
        match &self.open {
            Some(open) if open.written() && !open.plain => View::Preview,
            _ => View::File,
        }
    }

    pub(super) fn turned(&mut self) -> u64 {
        self.page_ticket += 1;
        self.page_stop = Brush::default();
        self.page_ticket
    }

    pub(super) fn page_reader(&self, repo: &Repository) -> Local {
        Local::of(repo).stopped_by(self.page_stop.0.clone())
    }

    pub(super) fn still(&self, ticket: u64) -> bool {
        self.page_ticket == ticket
    }

    fn close(&mut self) -> Option<Open> {
        if let Some(open) = self.open.as_mut() {
            open.refold();
        }
        self.parked = progress::of(self).or(self.parked.take());
        self.ticket += 1;
        self.turned();
        self.picker.close();
        self.quiet = false;
        self.looking = false;
        self.contents = false;
        self.open.take()
    }
}

pub(crate) fn showing(ui: &Ui) -> bool {
    view::centre(ui) == Centre::Reader && !ui.preferences.open()
}

pub(crate) fn choosing(ui: &Ui) -> bool {
    ui.reader.picker.open()
}

pub(crate) fn looking(ui: &Ui) -> bool {
    ui.reader.looking
}

pub(crate) fn dismiss(ui: &mut Ui) {
    ui.reader.picker.close();
    ui.reader.looking = false;
}

fn covered(ui: &Ui) -> [bool; 15] {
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
        ui.split.engaged(),
    ]
}

fn shut(ui: &mut Ui, next: Option<&Scope>) -> Option<Open> {
    let mut open = ui.reader.close()?;
    let notice = ui.reader.park(&mut open).filter(|_| next != Some(&open.scope));
    notice.into_iter().for_each(|notice| {
        ui.notices.show(notice);
    });
    Some(open)
}

pub(crate) fn settle(ui: &mut Ui) {
    let now = covered(ui);
    let Some(open) = ui.reader.open.as_mut() else { return };
    let uncovered = open.under.iter().zip(now).any(|(was, is)| !was && is);
    open.under = now;
    if uncovered {
        shut(ui, None);
    }
}

pub(crate) fn leave(ui: &mut Ui) {
    ui.reader.shelves.close();
    if ui.reader.open.is_some() {
        shut(ui, None);
    }
}

pub(crate) fn beneath(tab: &mut Tab, act: impl FnOnce(&mut Tab)) {
    let held = tab.ui.reader.open.take();
    act(tab);
    if held.is_some() {
        tab.ui.reader.open = held;
        absorb(&mut tab.ui);
    }
}

pub(crate) fn absorb(ui: &mut Ui) {
    let now = covered(ui);
    if let Some(open) = ui.reader.open.as_mut() {
        open.under = now;
    }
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
        A::DiffMode(_)
        | A::FileView(_)
        | A::Images(_)
        | A::DiffOptions(crate::diff_options::Action::Set(..))
        | A::DiffText(crate::diff_text::Action::ToggleNumbers) => {
            Some("Reader has its own choices under Aa. Close it to change how diffs are shown")
        }
        _ => None,
    }
}

pub(crate) fn refusal(ui: &Ui) -> Option<String> {
    if let Some(reason) = crate::split::view::blocks(ui) {
        return Some(reason);
    }
    if ui.rebase_editor.open() {
        return Some("Finish or cancel the interactive rebase first".to_owned());
    }
    ui.merge.editing().map(|_| "Close the conflict you are resolving first".to_owned())
}

pub(crate) fn dispatch(tab: &mut Tab, action: Action, window: &mut Window, cx: &mut Context<Tab>) {
    if tab.ui.reader.proposing() && !beside_proposal(&action) {
        proposal::hide(&mut tab.ui);
    }
    let aside = matches!(action, Action::Size(_) | Action::Slide(_) | Action::MoreCommits | Action::Stop(_) | Action::Shelf(_));
    if let Some(open) = tab.ui.reader.open.as_mut().filter(|_| !aside) {
        open.due = None;
    }
    if matches!(action, Action::Open(_) | Action::Compare(_)) {
        tab.ui.reader.shelves.close();
    }
    match action {
        Action::Open(scope) => open(tab, scope, window, cx),
        Action::See(scope, due) => {
            tab.ui.reader.shelves.close();
            see(tab, scope, due, window, cx)
        }
        Action::Stop(scope) => stop(tab, &scope, cx),
        Action::Shelf(step) => shelf_page::dispatch(tab, step, window, cx),
        Action::Compare(branch) => {
            if tab.repo.is_none() || tab.ui.dialog_open() || showing(&tab.ui) {
                return;
            }
            let picking = branch.map_or(Picking::Source, Picking::Against);
            tab.ui.reader.picker.start(picking, window, cx);
        }
        Action::Retry => retry(tab, cx),
        Action::ToggleBases => {
            if tab.ui.reader.picker.open() {
                tab.ui.reader.picker.close();
                view::focus(&tab.ui, window, cx);
            } else if matches!(tab.ui.reader.scope(), Some(Scope::Branch { .. })) {
                // The empty and error pages also offer this picker. Reveal its toolbar anchor.
                tab.ui.reader.quiet = false;
                tab.ui.reader.looking = false;
                tab.ui.reader.picker.start(Picking::Base, window, cx);
            }
        }
        Action::Base(chosen) => {
            let comparing = tab.ui.reader.picker.against().cloned();
            tab.ui.reader.picker.close();
            view::focus(&tab.ui, window, cx);
            if let Some(branch) = comparing {
                open(tab, Scope::Branch { branch, base: chosen }, window, cx);
                cx.notify();
                return;
            }
            let Some(Scope::Branch { base, .. }) = tab.ui.reader.scope() else { return };
            if *base != chosen {
                progress::remember(tab, cx);
                away::rebase(tab);
                if let Some(open) = tab.ui.reader.open.as_mut() {
                    if let Scope::Branch { base, .. } = &mut open.scope {
                        *base = chosen;
                    }
                    open.rebased = true;
                }
                progress::resume(tab, cx);
                tab.ui.reader.reclaim();
            }
            load(tab, cx);
        }
        Action::Together => {
            let Some(open) = tab.ui.reader.open.as_mut() else { return };
            if open.together() {
                turn(tab, At::Together, cx);
            }
        }
        Action::Commit(oid) => {
            let listing = listing(&tab.ui.reader);
            if let Some(open) = tab.ui.reader.open.as_mut().filter(|_| listing) {
                open.list = List::Commits;
            }
            if tab.ui.reader.mode() == Some(Mode::Chapters) {
                tab.ui.reader.contents = false;
                chapters::choose(tab, oid, cx);
            } else {
                commit(tab, oid, cx);
            }
        }
        Action::ReadFirst => {
            let first = tab.ui.reader.resolved().and_then(|found| found.commits.first()).cloned();
            if let Some(oid) = first {
                commit(tab, oid, cx);
            }
        }
        Action::Revision(touch) => revisit(tab, touch, cx),
        Action::Earlier(earlier) => {
            let Some(open) = tab.ui.reader.open.as_ref() else { return };
            match open.revision(earlier) {
                Some(At::Commit(oid)) => {
                    if let Some(touch) = open.touches().iter().find(|touch| touch.oid == oid).cloned() {
                        revisit(tab, touch, cx);
                    }
                }
                Some(At::Together) => turn(tab, At::Together, cx),
                None => return,
            }
        }
        Action::MoreCommits => more_commits(tab, cx),
        Action::File(path) => {
            trail::switch(tab, Mode::Files, window, cx);
            let Some(open) = tab.ui.reader.open.as_mut() else { return };
            if open.files().iter().any(|file| file.path == path) {
                open.pick(Some(path));
                open.list = if open.text.frame.docked { List::Files } else { List::Text };
                tab.ui.reader.contents = false;
                read(tab, Landing::First, cx);
            }
        }
        Action::NextFile(forward) if tab.ui.reader.telling() => telling::step(tab, forward),
        Action::NextFile(forward) if tab.ui.reader.mode() == Some(Mode::Chapters) => chapters::step(tab, forward, cx),
        Action::NextFile(forward) => {
            let Some(open) = tab.ui.reader.open.as_mut() else { return };
            let Some(path) = open.beside(forward).map(|file| file.path.clone()) else { return };
            if let Some(index) = open.files().iter().position(|file| file.path == path) {
                open.file_scroll.scroll_to_item(index, ScrollStrategy::Center);
            }
            open.pick(Some(path));
            read(tab, Landing::First, cx);
        }
        Action::NextChange(forward) => steer::step_change(&mut tab.ui, forward),
        Action::Show(view) => steer::cross(&mut tab.ui, view),
        Action::ToggleLook => {
            let reader = &mut tab.ui.reader;
            if reader.open.is_some() {
                reader.picker.close();
                reader.looking = !reader.looking;
            }
        }
        Action::Set(choice, on) => set(tab, choice, on, cx),
        Action::Size(by) => resize(tab, by, cx),
        Action::ToggleFocus => {
            let reader = &mut tab.ui.reader;
            if reader.open.is_some() {
                reader.quiet = !reader.quiet;
                reader.contents = false;
            }
        }
        Action::ToggleContents => {
            let reader = &mut tab.ui.reader;
            let Some(open) = reader.open.as_mut() else { return };
            let chapters = open.mode == Mode::Chapters;
            if reader.quiet {
                reader.quiet = false;
                reader.contents = chapters;
            } else if chapters || !open.text.frame.roomy {
                reader.contents = !reader.contents;
                reader.looking = false;
            } else {
                reader.look.column = !reader.look.column;
            }
            let listed = reader.contents || (!chapters && open.text.frame.roomy && reader.look.column);
            if let Some(section) = open.section() {
                open.section_scroll.scroll_to_item(section, ScrollStrategy::Center);
            }
            open.list = match listed {
                true if chapters => List::Commits,
                true => List::Files,
                false => List::Text,
            };
            remember_look(tab, cx);
        }
        Action::Message => {
            let reader = &mut tab.ui.reader;
            reader.quiet = false;
            if let Some(open) = reader.open.as_mut() {
                open.text.aim(Landing::Top);
            }
        }
        Action::Read(mode) => trail::switch(tab, mode, window, cx),
        Action::Slide(right) => steer::slide(&mut tab.ui, right),
        Action::Follow(To::Written(to)) => follow::follow(tab, &to, cx),
        Action::Follow(to) => chapters::follow(tab, &to, cx),
        Action::NextLink(forward) => {
            let reader = &mut tab.ui.reader;
            if let Some(open) = reader.open.as_mut() {
                follow::next_link(open, forward);
                reader.contents &= open.text.link.is_none();
            }
        }
        Action::CopySection(piece) => follow::copy_section(tab, piece, cx),
        Action::Tell(on) => telling::tell(tab, on, window, cx),
        Action::Section(section) => {
            tab.ui.reader.contents = false;
            if let Some(open) = tab.ui.reader.open.as_mut() {
                open.list = List::Text;
            }
            telling::turn_to(tab, section);
        }
        Action::Return => trail::back(tab, window, cx),
        Action::Propose(step) => proposal::dispatch(tab, step, window, cx),
        Action::Back => back(tab, window, cx),
        Action::Close => close(tab, window, cx),
    }
    progress::remember(tab, cx);
    cx.notify();
}

fn beside_proposal(action: &Action) -> bool {
    matches!(action, Action::Propose(_) | Action::Size(_) | Action::Slide(_) | Action::MoreCommits | Action::Stop(_) | Action::Shelf(_) | Action::Back | Action::Close)
}

fn back(tab: &mut Tab, window: &mut Window, cx: &mut Context<Tab>) {
    if tab.ui.reader.picker.open() || tab.ui.reader.looking {
        dismiss(&mut tab.ui);
        view::focus(&tab.ui, window, cx);
    } else if crate::find::shown(&tab.ui).is_some() {
        crate::find::dispatch(tab, crate::find::Action::Close, window, cx);
    } else if tab.ui.reader.message.focused(window, cx) {
        view::focus(&tab.ui, window, cx);
    } else if tab.ui.reader.contents {
        tab.ui.reader.contents = false;
        if let Some(open) = tab.ui.reader.open.as_mut() {
            open.list = List::Text;
        }
    } else if diff_select::current(&tab.ui).is_some() {
        diff_select::dispatch(tab, diff_select::Action::Clear, window, cx);
    } else if tab.ui.reader.open.as_mut().is_some_and(|open| open.prose().is_some() && open.text.link.take().is_some()) {
        view::focus(&tab.ui, window, cx);
    } else if proposal::back(tab, window, cx) {
    } else if tab.ui.reader.open.as_ref().is_some_and(|open| !open.trail.is_empty()) {
        trail::back(tab, window, cx);
    } else if tab.ui.reader.quiet {
        tab.ui.reader.quiet = false;
    } else if proposal::return_to(tab, window, cx) {
    } else {
        close(tab, window, cx);
    }
}

fn set(tab: &mut Tab, choice: Choice, on: bool, cx: &mut Context<Tab>) {
    let reader = &mut tab.ui.reader;
    match (choice, reader.open.as_mut()) {
        (Choice::Body, Some(open)) if open.at == At::Together => open.unfolded = on,
        _ => reader.look.set(choice, on),
    }
    if choice == Choice::Whole {
        let landing = steer::kept(reader);
        read(tab, landing, cx);
    }
    remember_look(tab, cx);
}

fn remember_look(tab: &Tab, cx: &mut Context<Tab>) {
    let look = tab.ui.reader.look;
    if crate::settings::settings(cx).reader != look {
        crate::settings::Settings::update(cx, |settings| settings.reader = look);
    }
}

fn restyle(reader: &mut State, look: Look, cx: &mut Context<Tab>) {
    let sized = reader.look.size != look.size;
    reader.look = look;
    if sized {
        let (subject, body) = (look.subject(), look.body());
        reader.message.subject.update(cx, |field, cx| field.restyle(subject, cx));
        reader.message.body.update(cx, |field, cx| field.restyle(body, cx));
    }
}

fn resize(tab: &mut Tab, by: i32, cx: &mut Context<Tab>) {
    let reader = &mut tab.ui.reader;
    let Some(size) = reader.look.resized(by) else { return };
    let look = Look { size, ..reader.look };
    restyle(reader, look, cx);
    remember_look(tab, cx);
}

fn commit(tab: &mut Tab, oid: String, cx: &mut Context<Tab>) {
    let known = tab.ui.reader.resolved().is_some_and(|found| found.commits.contains(&oid));
    if known {
        depart(&mut tab.ui.reader);
        turn(tab, At::Commit(oid), cx);
    }
}

fn revisit(tab: &mut Tab, touch: Touch, cx: &mut Context<Tab>) {
    depart(&mut tab.ui.reader);
    if let Some(open) = tab.ui.reader.open.as_mut() {
        open.pick(Some(touch.path));
        turn(tab, At::Commit(touch.oid), cx);
    }
}

fn depart(reader: &mut State) {
    let kept = steer::kept(reader);
    let Some(open) = reader.open.as_mut().filter(|open| open.at == At::Together) else { return };
    if let Some(path) = open.file.clone() {
        let left = open.trail.iter().rev().find_map(|stop| match stop {
            Stop::File(left) if open.guest.is_some() && left.is(&open.at, Some(&path)) => Some((left.view, left.plain, left.aim.landing)),
            _ => None,
        });
        let (view, plain, kept) = left.unwrap_or((open.view, open.plain, kept));
        let landing = open.page.is_some().then_some(kept);
        open.returning = Some(Return { path, view, plain, landing, strayed: false });
    }
}

fn stop(tab: &mut Tab, scope: &Scope, cx: &mut Context<Tab>) {
    if tab.ui.reader.scope() == Some(scope) && tab.ui.reader.writing() {
        proposal::cancel(tab, cx);
    } else {
        away::stop(tab, scope, proposal::CANCELLED);
    }
}

fn uncover(tab: &mut Tab, window: &mut Window, cx: &mut Context<Tab>) {
    if tab.ui.preferences.open() {
        crate::preferences::dispatch(tab, crate::preferences::Action::Close, window, cx);
    }
    if tab.ui.activity.open() {
        tab.ui.activity.close();
    }
}

pub(super) fn see(tab: &mut Tab, scope: Scope, due: Due, window: &mut Window, cx: &mut Context<Tab>) {
    if tab.ui.reader.scope() == Some(&scope) {
        uncover(tab, window, cx);
    } else {
        open(tab, scope.clone(), window, cx);
    }
    let Some(open) = tab.ui.reader.open.as_mut().filter(|open| open.scope == scope) else { return };
    let writing = open.proposal.as_deref_mut().filter(|proposal| due == Due::Preview && proposal.locked());
    match writing {
        Some(proposal) => (proposal.shown, open.due) = (true, None),
        None => {
            open.due = Some(due);
            if !open.resolving {
                settle_due(tab, cx);
            }
        }
    }
    view::focus(&tab.ui, window, cx);
}

fn settle_due(tab: &mut Tab, cx: &mut Context<Tab>) {
    match tab.ui.reader.open.as_mut().and_then(|open| open.due.take()) {
        Some(Due::Preview) => proposal::show(tab, cx),
        Some(Due::Article) => telling::show(tab),
        None => {}
    }
}

pub(super) fn open(tab: &mut Tab, scope: Scope, window: &mut Window, cx: &mut Context<Tab>) {
    if tab.repo.is_none() || tab.ui.dialog_open() {
        return;
    }
    if let Some(reason) = refusal(&tab.ui) {
        tab.ui.notices.show(Notice::new(Tone::Info, reason, ""));
        return;
    }
    uncover(tab, window, cx);
    progress::remember(tab, cx);
    let hidden = match &scope {
        Scope::Commits(picks) => crate::compare::out_of_sight(&tab.ui, picks.iter().map(String::as_str)),
        _ => 0,
    };
    let focus = match shut(&mut tab.ui, Some(&scope)) {
        Some(mut before) => before.focus.take(),
        None => window.focused(cx),
    };
    let under = covered(&tab.ui);
    let look = crate::settings::settings(cx).reader;
    restyle(&mut tab.ui.reader, look, cx);
    tab.ui.reader.open = Some(Open::new(scope, hidden, focus, under));
    tab.ui.reader.reclaim();
    progress::resume(tab, cx);
    view::focus(&tab.ui, window, cx);
    load(tab, cx);
}

fn close(tab: &mut Tab, window: &mut Window, cx: &mut Context<Tab>) {
    let Some(mut open) = shut(&mut tab.ui, None) else { return };
    match open.focus.take() {
        Some(focus) => window.focus(&focus, cx),
        None => view::focus(&tab.ui, window, cx),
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
    } else if open.mode == Mode::Chapters {
        chapters::retry(tab, cx);
    } else if open.resolved.as_ref().is_some_and(|found| found.lost.is_some() && open.at == At::Together) {
        load(tab, cx);
    } else if open.leaf.is_none() {
        let at = open.at.clone();
        turn(tab, at, cx);
    } else {
        read(tab, Landing::First, cx);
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

pub(super) fn load(tab: &mut Tab, cx: &mut Context<Tab>) {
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
            settle_due(tab, cx);
            return proposal::reread(tab, cx);
        }
    }
    open.resolving = true;
    let wanted = open.rows.len().max(PAGE);
    let alone = matches!(scope, Scope::Commit(_));
    let local = Local::of(&repo).stopped_by(open.stop.clone());
    let shelf = Shelf::of(cx).filter(|_| open.walkthrough.is_none());
    Tab::work(
        cx,
        move || {
            let read = || {
                let found = local.resolve(&scope, suggested.as_deref())?;
                let rows = local.commits(&found.commits[..found.commits.len().min(wanted)])?;
                let touched = if found.commits.len() <= PAGE && !alone { touched(&local, &found) } else { None };
                Ok::<_, Problem>((found, rows, touched))
            };
            let result = read();
            let resolved = result.as_ref().ok().map(|(found, ..)| found);
            let told = shelf.and_then(|shelf| shelf.find(repo.common_dir(), &scope, resolved));
            (result, told)
        },
        move |tab, (result, told), cx| {
            if tab.epoch != epoch || tab.ui.reader.ticket != ticket {
                return;
            }
            let Some(open) = tab.ui.reader.open.as_mut() else { return };
            open.resolving = false;
            open.paging = false;
            match result {
                Ok((found, rows, touched)) => landed(tab, found, rows, touched, cx),
                Err(problem) => open.problem = Some(problem),
            }
            told.into_iter().for_each(|told| telling::restore(tab, told));
            settle_due(tab, cx);
            proposal::reread(tab, cx);
            cx.notify();
        },
    );
}

fn landed(tab: &mut Tab, found: Resolved, rows: Vec<Commit>, touched: Option<Result<Vec<Vec<Touch>>, Problem>>, cx: &mut Context<Tab>) {
    let Some(open) = tab.ui.reader.open.as_mut() else { return };
    let fresh = open.resolved.is_none();
    let chapters = open.mode == Mode::Chapters;
    let resumed = open.resume.take();
    open.rebased = false;
    let same = resumed.is_none() && open.resolved.as_ref() == Some(&found) && (open.leaf.is_some() || chapters);
    open.problem = None;
    open.rows = rows;
    let one = matches!(open.scope, Scope::Commit(_));
    let untraced = touched.is_none() && found.net.is_some() && !one;
    if same {
        if untraced && open.touched.is_none() {
            trace(tab, cx);
        }
        return;
    }
    open.refold();
    let kept = match &open.at {
        At::Commit(oid) => found.commits.contains(oid),
        At::Together => !fresh && (found.net.is_some() || found.lost.is_some()),
    };
    let first = found.commits.first().cloned();
    let before = open.resolved.replace(found).map(|before| before.commits).unwrap_or_default();
    open.touched = touched;
    open.prune();
    let at = match first {
        _ if kept => open.at.clone(),
        Some(oid) if one || !open.together() => At::Commit(oid),
        _ => At::Together,
    };
    match resumed {
        Some(progress) => {
            (open.leaf, open.page) = (None, None);
            open.trail.clear();
            progress::land(tab, progress, at, cx);
        }
        None if chapters => {
            open.stale = true;
            open.note_chapter();
            match open.resettle(&before) {
                Some((oid, aim)) if open.tells() => (open.chapters.at, open.chapters.aim) = (Some(oid), Some(aim)),
                Some((oid, aim)) => chapters::turn(tab, oid, aim, cx),
                None => {}
            }
        }
        None => turn(tab, at, cx),
    }
    if untraced {
        trace(tab, cx);
    }
}

fn touched(local: &Local, found: &Resolved) -> Option<Result<Vec<Vec<Touch>>, Problem>> {
    Some(local.touches(&found.commits, &found.net.as_ref()?.files))
}

fn trace(tab: &mut Tab, cx: &mut Context<Tab>) {
    let Some(repo) = tab.repo.clone() else { return };
    let (epoch, ticket) = (tab.epoch, tab.ui.reader.ticket);
    let Some(open) = tab.ui.reader.open.as_ref() else { return };
    let Some(found) = open.resolved.clone() else { return };
    let local = Local::of(&repo).stopped_by(open.stop.clone());
    Tab::work(
        cx,
        move || touched(&local, &found),
        move |tab, touched, cx| {
            if tab.epoch != epoch || tab.ui.reader.ticket != ticket {
                return;
            }
            let Some(open) = tab.ui.reader.open.as_mut() else { return };
            open.touched = touched;
            open.note_file();
            let latest = open.touches().last().map(|touch| touch.oid.clone()).filter(|_| open.at == At::Together);
            if let Some(oid) = latest.filter(|_| open.page.as_ref().is_some_and(|page| page.latest.is_none())) {
                introduce(tab, oid, cx);
            }
            cx.notify();
        },
    );
}

fn introduce(tab: &mut Tab, oid: String, cx: &mut Context<Tab>) {
    let Some(repo) = tab.repo.clone() else { return };
    let (epoch, ticket) = (tab.epoch, tab.ui.reader.page_ticket);
    let local = tab.ui.reader.page_reader(&repo);
    Tab::work(
        cx,
        move || local.message(&oid).map(|message| (oid, message)),
        move |tab, result, cx| {
            if tab.epoch != epoch || tab.ui.reader.page_ticket != ticket {
                return;
            }
            let State { open, message: words, .. } = &mut tab.ui.reader;
            let page = open.as_mut().filter(|open| open.at == At::Together).and_then(|open| open.page.as_mut());
            if let (Some(page), Ok((oid, message))) = (page, result) {
                speak(words, &message, cx);
                page.latest = Some((oid, message));
                cx.notify();
            }
        },
    );
}

fn speak(words: &inspection::Message, message: &Message, cx: &mut Context<Tab>) {
    words.subject.update(cx, |field, cx| field.show(subject(&message.subject), cx));
    words.body.update(cx, |field, cx| field.show(&message.body, cx));
}

fn turn(tab: &mut Tab, at: At, cx: &mut Context<Tab>) {
    turn_to(tab, at, None, None, cx);
}

pub(super) fn turn_to(tab: &mut Tab, at: At, aim: Option<Aim>, guest: Option<ChangedFile>, cx: &mut Context<Tab>) {
    let Some(repo) = tab.repo.clone() else { return };
    let epoch = tab.epoch;
    let state = &mut tab.ui.reader;
    let ticket = state.turned();
    let local = state.page_reader(&repo);
    let kept = steer::kept(state);
    let Some(open) = state.open.as_mut() else { return };
    let moved = open.at != at;
    (open.mode, open.stale) = (Mode::Files, false);
    if aim.is_some() {
        open.guest = guest.clone();
    }
    if moved {
        open.commit = None;
        open.leaf = None;
        open.lost = None;
        open.guest = guest;
        open.page = None;
        open.file_scroll = UniformListScrollHandle::new();
    }
    let settled = open.page.is_some() || open.leaf.as_ref().is_some_and(|leaf| leaf.files.is_empty());
    let aim = aim.unwrap_or_else(|| match at {
        _ if !moved && settled => Aim { firm: false, ..kept.into() },
        At::Together => Landing::First.into(),
        At::Commit(_) => Landing::Top.into(),
    });
    open.at = at.clone();
    open.leaf_problem = None;
    if let Some(index) = open.commit_index() {
        open.commit_scroll.scroll_to_item(index, ScrollStrategy::Center);
    }
    let oid = match at {
        At::Commit(oid) => oid,
        At::Together => {
            let back = arrive(open);
            let aim = back.map_or(aim, Aim::from);
            let net = open.resolved.as_ref().and_then(|found| found.net.clone());
            match net {
                Some(net) => show(tab, Leaf { change: net.change, files: net.files, notes: Vec::new() }, aim, cx),
                None => {
                    open.leaf = None;
                    open.clear(aim.landing);
                    open.leaf_problem = open.resolved.as_ref().and_then(|found| found.lost.clone());
                }
            }
            return;
        }
    };
    open.reading = true;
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
                speak(words, &message, cx);
                open.commit = Some(commit);
                group
            });
            match group {
                Ok(Group { change, files, notes, .. }) => show(tab, Leaf { change, files, notes }, aim, cx),
                Err(problem) => {
                    open.leaf = None;
                    open.clear(aim.landing);
                    open.leaf_problem = Some(problem);
                }
            }
            cx.notify();
        },
    );
}

fn arrive(open: &mut Open) -> Option<Landing> {
    let back = open.returning.take()?;
    let files = &open.resolved.as_ref()?.net.as_ref()?.files;
    let at = files.iter().position(|file| file.path == back.path)?;
    let followed = || {
        let Some(Ok(touched)) = &open.touched else { return false };
        touched.get(at).is_some_and(|touches| touches.iter().any(|touch| Some(&touch.path) == open.file.as_ref()))
    };
    if back.strayed && open.file.as_ref() != Some(&back.path) && !followed() {
        return None;
    }
    open.file = Some(back.path);
    (open.view, open.plain) = (back.view, back.plain);
    back.landing
}

pub(super) fn subject(written: &str) -> &str {
    if written.trim().is_empty() { "No commit message" } else { written }
}

fn followed(files: &[ChangedFile], wanted: &Path) -> Option<usize> {
    let named = files.iter().position(|file| file.path == *wanted);
    named.or_else(|| files.iter().position(|file| file.from.as_deref() == Some(wanted)))
}

fn show(tab: &mut Tab, leaf: Leaf, mut aim: Aim, cx: &mut Context<Tab>) {
    let Some(open) = tab.ui.reader.open.as_mut() else { return };
    let refreshed = open.leaf.is_some();
    if let Some(guest) = open.guest.take_if(|guest| leaf.files.iter().any(|file| file.path == guest.path)) {
        open.file = Some(guest.path);
    }
    let was = open.file_index();
    let before = open.file.take();
    let found = before.as_ref().and_then(|path| followed(&leaf.files, path));
    if found.is_none() && before.is_some() && open.guest.is_none() && matches!(aim.landing, Landing::Place { .. } | Landing::Block { .. }) {
        aim = Landing::First.into();
    }
    let last = leaf.files.len().checked_sub(1);
    let index = found.or_else(|| last.map(|last| was.unwrap_or(0).min(last)));
    if refreshed && found.is_none() && before.is_some() {
        open.lost = before.clone();
    }
    open.file = index.and_then(|index| leaf.files.get(index)).map(|file| file.path.clone());
    open.leaf = Some(leaf);
    if let Some(index) = index {
        open.file_scroll.scroll_to_item(index, ScrollStrategy::Center);
    }
    fetch(tab, aim, before.is_none(), cx);
}

pub(super) fn read(tab: &mut Tab, aim: impl Into<Aim>, cx: &mut Context<Tab>) {
    fetch(tab, aim.into(), false, cx);
}

fn first_readable(local: &Local, change: &Change, files: &[ChangedFile], whole: bool) -> Option<Page> {
    let mut first = None;
    for file in files.iter().take(TRIED) {
        let page = Page::read(local, change, file, whole);
        if page.readable() {
            return Some(page);
        }
        first.get_or_insert(page);
    }
    first
}

fn fetch(tab: &mut Tab, aim: Aim, hunting: bool, cx: &mut Context<Tab>) {
    let Some(repo) = tab.repo.clone() else { return };
    let epoch = tab.epoch;
    let colour = tab.ui.syntax.on;
    let state = &mut tab.ui.reader;
    let whole = state.look.whole;
    let ticket = state.turned();
    let local = state.page_reader(&repo);
    let Some(open) = state.open.as_mut() else { return };
    open.reading = false;
    let at = open.file_index();
    let (guest, chosen) = (open.guest.is_some(), open.current().cloned());
    let (Some(leaf), Some(file)) = (open.leaf.as_ref(), chosen) else {
        open.clear(aim.landing);
        return;
    };
    let change = leaf.change.clone();
    let read = open.page.as_ref().is_some_and(|page| page.change == change && page.file == file && page.whole == whole);
    let latest = open.touches().last().map(|touch| touch.oid.clone()).filter(|_| open.at == At::Together);
    if read && open.page.as_ref().and_then(|page| page.latest.as_ref()).map(|(oid, _)| oid) == latest.as_ref() && !failed(open) {
        if aim.firm {
            let text = open.leaf_text();
            text.aim(aim.landing);
            text.link = aim.link.or(text.link);
        }
        open.note_file();
        return;
    }
    let wanted = if hunting && !guest { leaf.files[at.unwrap_or(0)..].to_vec() } else { vec![file.clone()] };
    if !open.page.as_ref().is_some_and(|page| page.file.path == file.path) {
        open.page = None;
    }
    open.reading = true;
    let net = open.resolved.as_ref().and_then(|found| found.net.as_ref()).map(|net| net.files.clone()).unwrap_or_default();
    let touched = match &open.touched {
        Some(Ok(touched)) if open.at == At::Together => touched.clone(),
        _ => Vec::new(),
    };
    Tab::work(
        cx,
        move || {
            let mut page = first_readable(&local, &change, &wanted, whole)?;
            let last = net.iter().position(|file| file.path == page.file.path).and_then(|index| touched.get(index)?.last());
            page.latest = last.and_then(|touch| Some((touch.oid.clone(), local.message(&touch.oid).ok()?)));
            let plain = if colour { page.colour() } else { Plain::default() };
            Some((page, plain))
        },
        move |tab, read, cx| {
            if tab.epoch != epoch || tab.ui.reader.page_ticket != ticket {
                return;
            }
            let State { open, message: words, .. } = &mut tab.ui.reader;
            let (Some(open), Some((page, plain))) = (open.as_mut(), read) else { return };
            open.reading = false;
            if !guest && open.file.as_ref() != Some(&page.file.path) {
                open.file = Some(page.file.path.clone());
                if let Some(index) = open.file_index() {
                    open.file_scroll.scroll_to_item(index, ScrollStrategy::Center);
                }
            }
            if let Some((_, message)) = &page.latest {
                speak(words, message, cx);
            }
            let named = page.file.path.display().to_string();
            let landing = aim.landing.settled(&page);
            open.leaf_text().renew(landing);
            open.leaf_text().link = aim.link;
            open.page = Some(page);
            open.note_file();
            let unnamed = follow::unnamed(open, landing);
            if unnamed {
                let notice = Notice::new(Tone::Info, "The heading this link leads to is not in this file", named);
                tab.ui.notices.show(notice);
            }
            paint(tab, plain, cx);
            progress::remember(tab, cx);
            cx.notify();
        },
    );
}

fn failed(open: &Open) -> bool {
    open.page.as_ref().is_some_and(|page| page.text.is_err() || page.diff.is_err())
}

fn paint(tab: &mut Tab, plain: Plain, cx: &mut Context<Tab>) {
    let Some(open) = tab.ui.reader.open.as_mut() else { return };
    open.brush = Brush::default();
    let stop = open.brush.0.clone();
    let Some(repo) = tab.repo.clone().filter(|_| !plain.is_empty()) else { return };
    let epoch = tab.epoch;
    Tab::work(
        cx,
        {
            let stop = stop.clone();
            move || {
                let local = Local::of(&repo);
                let coloured = plain.docs.into_iter().map(|(view, wanted)| (view, syntax::colour(local.repository(), &wanted, &stop).rows));
                let coloured: Vec<_> = coloured.collect();
                let fences = plain.fences.into_iter().filter_map(|fence| Some((fence.unit, syntax::colour_fence(&fence.language, &fence.text, &stop)?)));
                (coloured, fences.collect::<HashMap<_, _>>())
            }
        },
        move |tab, (coloured, fences), cx| {
            if tab.epoch != epoch || stop.load(Ordering::Relaxed) || !tab.ui.syntax.on {
                return;
            }
            let Some(page) = tab.ui.reader.open.as_mut().and_then(|open| open.page.as_mut()) else { return };
            if let Some(prose) = page.prose.as_mut() {
                prose.colours = fences;
            }
            for (view, rows) in coloured {
                for (held, doc) in page.docs() {
                    if held == view {
                        syntax::apply(doc, rows.clone());
                    }
                }
            }
            cx.notify();
        },
    );
}

pub(crate) fn recolour(tab: &mut Tab, cx: &mut Context<Tab>) {
    chapters::recolour(tab, cx);
    telling::recolour(tab);
    let on = tab.ui.syntax.on;
    let Some(page) = tab.ui.reader.open.as_mut().and_then(|open| open.page.as_mut()) else { return };
    if on {
        let plain = page.colour();
        paint(tab, plain, cx);
    } else {
        page.docs().for_each(|(_, doc)| syntax::clear(doc));
        if let Some(prose) = page.prose.as_mut() {
            prose.colours.clear();
        }
    }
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

pub(crate) fn listing(reader: &State) -> bool {
    !reader.quiet && !reader.proposing() && (reader.contents || reader.open.as_ref().is_some_and(|open| open.text.frame.docked && open.mode == Mode::Files))
}

pub(crate) fn key(tab: &mut Tab, action: navigate::Action, window: &mut Window, cx: &mut Context<Tab>) {
    use navigate::Action as Key;
    if tab.ui.reader.picker.open() {
        super::bases::key(tab, action, window, cx);
        return;
    }
    if let Some(open) = tab.ui.reader.open.as_mut().filter(|open| open.proposing().is_some()) {
        proposal::key(open, action);
        return cx.notify();
    }
    let listing = listing(&tab.ui.reader);
    let one = matches!(tab.ui.reader.scope(), Some(Scope::Commit(_)));
    let Some(open) = tab.ui.reader.open.as_mut() else { return };
    let list = if listing { open.list } else { List::Text };
    match (action, list) {
        (Key::Left | Key::Right, _) if !listing => {
            dispatch(tab, Action::NextFile(action == Key::Right), window, cx);
            return;
        }
        (Key::Choose, List::Text) if follow::chosen_link(open).is_some() => {
            let to = follow::chosen_link(open);
            return to.into_iter().for_each(|to| dispatch(tab, Action::Follow(to), window, cx));
        }
        (Key::Left, List::Text) if open.mode == Mode::Chapters => open.list = List::Commits,
        (Key::Left | Key::Right, List::Commits) if open.mode == Mode::Chapters => {
            open.list = List::Text;
            tab.ui.reader.contents = false;
        }
        (Key::Left, List::Text) => open.list = List::Files,
        (Key::Left, _) if !one => open.list = List::Commits,
        (Key::Left, _) => return,
        (Key::Right, List::Commits) => open.list = List::Files,
        (Key::Right | Key::Choose, _) => {
            open.list = List::Text;
            tab.ui.reader.contents = false;
        }
        (Key::Page(_) | Key::Home | Key::End, _) | (Key::Step(_) | Key::First | Key::Last, List::Text) => steer::scroll(open, action),
        (Key::Step(_) | Key::First | Key::Last, _) => {
            let Some(step) = navigate::how(action, rows_in_view(&open.file_scroll, crate::theme::FILE_ROW)) else { return };
            match list {
                List::Commits if open.tells() => telling::step_row(tab, step),
                List::Commits if open.mode == Mode::Chapters => chapters::step_row(tab, step, window, cx),
                List::Commits => step_commit(tab, step, window, cx),
                _ => step_file(tab, step, cx),
            }
            return;
        }
        (Key::Parent | Key::Child, _) => return,
    }
    cx.notify();
}

fn step_file(tab: &mut Tab, step: Move, cx: &mut Context<Tab>) {
    let Some(open) = tab.ui.reader.open.as_mut() else { return };
    let Some(index) = navigate::moved(open.file_index(), open.files().len(), step) else { return };
    open.file_scroll.scroll_to_item(index, ScrollStrategy::Center);
    open.pick(open.files().get(index).map(|file| file.path.clone()));
    read(tab, Landing::First, cx);
    cx.notify();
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
