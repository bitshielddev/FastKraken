pub(crate) mod folders;

use crate::{
    Tab, kit,
    navigate::{self, Move},
    settings::{self, Memory},
    theme::*,
    view::{self, CommitInput, Desk, Ui},
};
use folders::{Checked, Found, Grounds, Kind, Listing, Place, Wanted};
use gpui::{
    App, Context, Div, Entity, FocusHandle, Focusable, Global, KeyBinding, KeyDownEvent, PathPromptOptions, ScrollStrategy,
    SharedString, Stateful, UniformListScrollHandle, Window, actions, div, prelude::*, rgb, uniform_list,
};
use std::{
    collections::VecDeque,
    ffi::OsString,
    ops::Range,
    path::{Path, PathBuf},
    pin::Pin,
    sync::{
        Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Duration,
};

actions!(fastkraken_chooser, [Outward, Inward, Accept]);

const LONG: Duration = Duration::from_millis(1500);
const PAUSE: Duration = Duration::from_millis(50);
const READERS: usize = 4;
const WIDE: f32 = 640.;
const ASIDE: f32 = 156.;
const LOW: f32 = 400.;
const STEPS: usize = 5;
pub(crate) const STILL: &str = "Still reading. Your Mac may be asking for permission on its own screen.";

pub(crate) fn bindings(cx: &mut App) {
    let filter = Some("FolderFilter > CommitField");
    cx.bind_keys([
        KeyBinding::new("up", view::MoveUp, filter),
        KeyBinding::new("down", view::MoveDown, filter),
        KeyBinding::new("pageup", view::MovePageUp, filter),
        KeyBinding::new("pagedown", view::MovePageDown, filter),
        KeyBinding::new("enter", view::ChooseRow, filter),
        KeyBinding::new("cmd-up", view::MoveFirst, filter),
        KeyBinding::new("cmd-down", view::MoveLast, filter),
        KeyBinding::new("left", Outward, filter),
        KeyBinding::new("right", Inward, filter),
        KeyBinding::new(view::key("cmd-enter", "ctrl-enter"), Accept, Some("FolderChooser")),
    ]);
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Want {
    Repository,
    Folder,
    File,
    New(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Ask {
    pub title: &'static str,
    pub button: &'static str,
    pub want: Want,
    pub start: Option<PathBuf>,
}

type Then = Box<dyn FnOnce(&mut Tab, PathBuf, &mut Window, &mut Context<Tab>)>;

static POSED: Mutex<Option<Grounds>> = Mutex::new(None);
static ANSWERS: Mutex<VecDeque<Option<PathBuf>>> = Mutex::new(VecDeque::new());
static ASKED: Mutex<Vec<Ask>> = Mutex::new(Vec::new());
static HELD: Mutex<Option<PathBuf>> = Mutex::new(None);
static TICKETS: AtomicU64 = AtomicU64::new(0);
static READING: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());
static TOUCH: AtomicBool = AtomicBool::new(false);

fn lock<T>(shared: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    shared.lock().unwrap_or_else(|e| e.into_inner())
}

pub(crate) fn pose(grounds: Option<Grounds>) {
    *lock(&POSED) = grounds;
}

pub(crate) fn hold(folder: Option<PathBuf>) {
    *lock(&HELD) = folder;
}

pub(crate) fn answer(path: Option<PathBuf>) {
    lock(&ANSWERS).push_back(path);
}

pub(crate) fn asked() -> Vec<Ask> {
    lock(&ASKED).clone()
}

pub(crate) fn readers() -> usize {
    lock(&READING).len()
}

pub(crate) fn feel(window: &Window) {
    if window.last_input_was_touch() {
        TOUCH.store(true, Ordering::Relaxed);
    } else if !window.last_input_was_keyboard() {
        TOUCH.store(false, Ordering::Relaxed);
    }
}

fn touch() -> bool {
    TOUCH.load(Ordering::Relaxed)
}

struct Visited(PathBuf);

impl Global for Visited {}

#[derive(Clone, Debug)]
pub(crate) enum Action {
    Go(PathBuf),
    Typed,
    Up,
    Into(OsString),
    Row(OsString, usize),
    ToggleHidden,
    Accept,
    Replace,
    Escape,
    Close,
}

struct Waiting {
    ticket: u64,
    checking: bool,
    long: bool,
}

struct Visit {
    ticket: u64,
    ask: Ask,
    then: Then,
    grounds: Grounds,
    at: PathBuf,
    listing: Option<Listing>,
    failed: Option<String>,
    shown: Vec<usize>,
    filtered: String,
    pick: Option<usize>,
    near: Option<usize>,
    hidden: bool,
    places: Vec<Place>,
    misplaced: Option<String>,
    problem: Option<String>,
    taken: Option<PathBuf>,
    waiting: Option<Waiting>,
    restore: Option<FocusHandle>,
}

impl Visit {
    fn files(&self) -> bool {
        self.ask.want == Want::File
    }

    fn picked(&self) -> Option<(PathBuf, Kind)> {
        let entry = &self.listing.as_ref()?.entries[self.pick?];
        Some((self.at.join(&entry.name), entry.kind))
    }

    fn target(&self, name: &str) -> Option<(PathBuf, Wanted)> {
        let listing = self.listing.as_ref()?;
        let folder = || self.picked().map_or_else(|| listing.folder.clone(), |(path, _)| path);
        match &self.ask.want {
            Want::Repository | Want::Folder => Some((folder(), Wanted::Folder)),
            Want::File => self.picked().filter(|(_, kind)| *kind == Kind::File).map(|(path, _)| (path, Wanted::File)),
            Want::New(_) => folders::name_problem(name).is_none().then(|| (folder().join(name), Wanted::New)),
        }
    }

    fn words(&self, name: &str) -> String {
        if self.waiting.as_ref().is_some_and(|waiting| waiting.checking && waiting.long) {
            return STILL.to_owned();
        }
        match (self.target(name), &self.ask.want) {
            (Some((path, _)), Want::New(_)) => format!("Saves {}", self.grounds.shown(&path)),
            (Some((path, _)), _) if self.pick.is_some() => format!("Selected: {}", self.grounds.shown(&path)),
            (Some((path, _)), _) => format!("This folder: {}", self.grounds.shown(&path)),
            (None, Want::File) if self.listing.is_some() => "Select a file.".to_owned(),
            _ => String::new(),
        }
    }

    fn sift(&mut self, filter: &str) {
        let entries = self.listing.as_ref().map_or(&[][..], |listing| &listing.entries);
        self.shown = folders::matching(entries, filter, self.hidden);
        if self.filtered != filter {
            self.filtered = filter.to_owned();
            if !filter.trim().is_empty() {
                self.pick = folders::best(entries, &self.shown, filter);
                self.near = None;
            }
        }
        if self.pick.is_some_and(|pick| !self.shown.contains(&pick)) {
            self.pick = folders::best(entries, &self.shown, filter);
        }
    }

    fn row_of(&self, index: Option<usize>) -> Option<usize> {
        let index = index?;
        self.shown.iter().position(|shown| *shown == index)
    }

    fn settle(&mut self) {
        self.problem = None;
        self.taken = None;
    }
}

pub(crate) struct State {
    visit: Option<Visit>,
    pub(crate) path: Entity<CommitInput>,
    pub(crate) filter: Entity<CommitInput>,
    pub(crate) name: Entity<CommitInput>,
    focus: FocusHandle,
    focus_pending: bool,
    scroll: UniformListScrollHandle,
}

impl State {
    pub(crate) fn new(cx: &mut Context<Tab>) -> Self {
        let path = cx.new(|cx| CommitInput::with_placeholder(cx, "Path of a folder"));
        let filter = cx.new(|cx| CommitInput::with_placeholder(cx, "Filter this folder"));
        let name = cx.new(|cx| CommitInput::with_placeholder(cx, "File name"));
        cx.observe(&path, |_, _, cx| cx.notify()).detach();
        cx.observe(&filter, |tab, _, cx| {
            sift(tab, cx);
            cx.notify();
        })
        .detach();
        cx.observe(&name, |tab, name, cx| {
            let typed = name.read(cx).text().trim().to_owned();
            if let Some(visit) = &mut tab.ui.chooser.visit
                && visit.taken.as_ref().is_some_and(|taken| taken.file_name() != Some(typed.as_ref()))
            {
                visit.settle();
            }
            cx.notify();
        })
        .detach();
        Self { visit: None, path, filter, name, focus: cx.focus_handle(), focus_pending: false, scroll: UniformListScrollHandle::new() }
    }

    pub(crate) fn open(&self) -> bool {
        self.visit.is_some()
    }

    pub(crate) fn for_repository(&self) -> bool {
        self.visit.as_ref().is_some_and(|visit| visit.ask.want == Want::Repository)
    }

    pub(crate) fn focus(&self) -> &FocusHandle {
        &self.focus
    }

    pub(crate) fn asks(&self) -> Option<&Ask> {
        self.visit.as_ref().map(|visit| &visit.ask)
    }

    pub(crate) fn reading(&self) -> bool {
        self.visit.as_ref().is_some_and(|visit| visit.waiting.is_some())
    }

    pub(crate) fn at(&self) -> Option<&Path> {
        self.visit.as_ref().map(|visit| visit.at.as_path())
    }

    pub(crate) fn rows(&self) -> Vec<&str> {
        let Some(visit) = &self.visit else { return Vec::new() };
        let Some(listing) = &visit.listing else { return Vec::new() };
        visit.shown.iter().map(|index| listing.entries[*index].shown.as_str()).collect()
    }

    pub(crate) fn places(&self) -> Vec<&str> {
        self.visit.iter().flat_map(|visit| &visit.places).map(|place| place.name.as_str()).collect()
    }

    pub(crate) fn picked(&self) -> Option<PathBuf> {
        self.visit.as_ref()?.picked().map(|(path, _)| path)
    }

    pub(crate) fn told(&self) -> Option<&str> {
        let visit = self.visit.as_ref()?;
        visit.misplaced.as_deref().or(visit.problem.as_deref()).or(visit.failed.as_deref())
    }

    pub(crate) fn taken(&self) -> Option<&Path> {
        self.visit.as_ref()?.taken.as_deref()
    }

    pub(crate) fn long(&self) -> bool {
        self.visit.as_ref().and_then(|visit| visit.waiting.as_ref()).is_some_and(|waiting| waiting.long)
    }

    fn edited(&self, cx: &App) -> bool {
        let text = self.path.read(cx).text();
        let shown = self.visit.as_ref().map(|visit| visit.grounds.shown(&visit.at));
        !text.trim().is_empty() && shown.is_some_and(|shown| text != shown && text.trim() != shown)
    }

    fn written(&self, cx: &App) -> Written {
        Written { path: self.path.read(cx).text().to_owned(), filter: self.filter.read(cx).text().to_owned() }
    }

    fn settle(&mut self, cx: &mut App) {
        let Some(visit) = &mut self.visit else { return };
        visit.settle();
        visit.misplaced = None;
        let shown = visit.grounds.shown(&visit.at);
        self.path.update(cx, |field, cx| if field.text() != shown { field.set_text(&shown, cx) });
    }

    fn waits_for(&self, ticket: u64) -> bool {
        self.visit.as_ref().and_then(|visit| visit.waiting.as_ref()).is_some_and(|waiting| waiting.ticket == ticket)
    }
}

#[derive(Default)]
struct Written {
    path: String,
    filter: String,
}

struct Seat(PathBuf);

impl Seat {
    fn take(folder: &Path) -> Option<Self> {
        let mut reading = lock(&READING);
        if reading.len() >= READERS || reading.iter().any(|read| read == folder) {
            return None;
        }
        reading.push(folder.to_owned());
        Some(Self(folder.to_owned()))
    }
}

impl Drop for Seat {
    fn drop(&mut self) {
        lock(&READING).retain(|read| *read != self.0);
    }
}

pub(crate) fn ask(
    tab: &mut Tab,
    ask: Ask,
    then: impl FnOnce(&mut Tab, PathBuf, &mut Window, &mut Context<Tab>) + 'static,
    window: &mut Window,
    cx: &mut Context<Tab>,
) {
    let posed = lock(&POSED).clone();
    if posed.is_some() || settings::serving() {
        show(tab, ask, Box::new(then), posed.unwrap_or_else(Grounds::real), window, cx);
    } else if crate::tools::standing_in() {
        lock(&ASKED).push(ask);
        let answered = lock(&ANSWERS).pop_front().flatten();
        if let Some(path) = answered {
            then(tab, path, window, cx);
        }
    } else {
        native(ask, then, window, cx);
    }
}

fn native(
    ask: Ask,
    then: impl FnOnce(&mut Tab, PathBuf, &mut Window, &mut Context<Tab>) + 'static,
    window: &mut Window,
    cx: &mut Context<Tab>,
) {
    let chosen: Pin<Box<dyn Future<Output = gpui::Result<Option<PathBuf>>>>> = if let Want::New(name) = &ask.want {
        let picker = cx.prompt_for_new_path(&ask.start.unwrap_or_default(), Some(name));
        Box::pin(async move { picker.await.unwrap_or(Ok(None)) })
    } else {
        let files = ask.want == Want::File;
        let picker = cx.prompt_for_paths(PathPromptOptions {
            files,
            directories: !files,
            multiple: false,
            prompt: Some(ask.button.into()),
        });
        Box::pin(async move { Ok(picker.await.unwrap_or(Ok(None))?.and_then(|paths| paths.into_iter().next())) })
    };
    let tab = cx.weak_entity();
    window
        .spawn(cx, async move |cx| {
            let chosen = chosen.await;
            let _ = cx.update(|window, cx| {
                tab.update(cx, |tab, cx| match chosen {
                    Ok(Some(path)) => then(tab, path, window, cx),
                    Ok(None) => {}
                    Err(error) => tab.error(error.to_string(), cx),
                })
            });
        })
        .detach();
}

fn show(tab: &mut Tab, ask: Ask, then: Then, grounds: Grounds, window: &mut Window, cx: &mut Context<Tab>) {
    feel(window);
    let memory = settings::memory(cx);
    let projects = memory.and_then(Memory::projects);
    let recents: Vec<PathBuf> = memory.map(|memory| memory.recents.iter().map(|recent| recent.path()).collect()).unwrap_or_default();
    let visited = cx.try_global::<Visited>().map(|visited| visited.0.clone());
    let holding = tab.tab_root().and_then(Path::parent).map(Path::to_owned);
    let starts = folders::starts([ask.start.clone(), visited, projects.clone(), holding], &grounds);
    let restore = window.focused(cx);
    let files = ask.want == Want::File;
    let state = &mut tab.ui.chooser;
    let name = if let Want::New(name) = &ask.want { name.as_str() } else { "" };
    state.name.update(cx, |field, cx| field.set_text(name, cx));
    state.filter.update(cx, |field, cx| field.clear(cx));
    state.path.update(cx, |field, cx| field.clear(cx));
    state.focus_pending = true;
    let ticket = TICKETS.fetch_add(1, Ordering::Relaxed);
    state.visit = Some(Visit {
        ticket,
        ask,
        then,
        grounds: grounds.clone(),
        at: starts[0].clone(),
        listing: None,
        failed: None,
        shown: Vec::new(),
        filtered: String::new(),
        pick: None,
        near: None,
        hidden: false,
        places: folders::places(projects.clone(), &recents, &[], &grounds),
        misplaced: None,
        problem: None,
        taken: None,
        waiting: None,
        restore,
    });
    let (first, volumes, all) = (starts[0].clone(), grounds.volumes.clone(), grounds.clone());
    let work = move || {
        let at = folders::first_there(&starts);
        let found = look(&at, files, &grounds);
        (at, found)
    };
    let done = |tab: &mut Tab, (at, found), _: &mut Window, cx: &mut Context<Tab>| arrived(tab, at, found, false, &Written::default(), cx);
    apart(tab, first, false, work, done, window, cx);
    let same = move |state: &State| state.visit.as_ref().is_some_and(|visit| visit.ticket == ticket);
    let work = move || folders::places(projects, &recents, &folders::volumes(&all), &all);
    let done = |tab: &mut Tab, places: Option<Vec<Place>>, _: &mut Window, _: &mut Context<Tab>| {
        if let (Some(visit), Some(places)) = (&mut tab.ui.chooser.visit, places) {
            visit.places = places;
        }
    };
    on_a_thread(volumes, same, work, done, window, cx);
    cx.notify();
}

fn look(path: &Path, files: bool, grounds: &Grounds) -> Result<Found, String> {
    while lock(&HELD).as_deref() == Some(path) {
        std::thread::sleep(PAUSE);
    }
    folders::visit(path, files, grounds)
}

fn apart<R: Send + 'static>(
    tab: &mut Tab,
    folder: PathBuf,
    checking: bool,
    work: impl FnOnce() -> R + Send + 'static,
    done: impl FnOnce(&mut Tab, R, &mut Window, &mut Context<Tab>) + 'static,
    window: &mut Window,
    cx: &mut Context<Tab>,
) {
    let ticket = TICKETS.fetch_add(1, Ordering::Relaxed);
    let Some(visit) = &mut tab.ui.chooser.visit else { return };
    visit.waiting = Some(Waiting { ticket, checking, long: false });
    let done = move |tab: &mut Tab, result: Option<R>, window: &mut Window, cx: &mut Context<Tab>| {
        if let Some(visit) = &mut tab.ui.chooser.visit {
            visit.waiting = None;
            if result.is_none() {
                visit.problem = Some("The folder could not be read. Try again.".to_owned());
            }
        }
        if let Some(result) = result {
            done(tab, result, window, cx);
        }
    };
    on_a_thread(folder, move |state| state.waits_for(ticket), work, done, window, cx);
    cx.spawn(async move |tab, cx| {
        cx.background_executor().timer(LONG).await;
        let _ = tab.update(cx, |tab, cx| {
            let waiting = tab.ui.chooser.visit.as_mut().and_then(|visit| visit.waiting.as_mut());
            if let Some(waiting) = waiting.filter(|waiting| waiting.ticket == ticket) {
                waiting.long = true;
                cx.notify();
            }
        });
    })
    .detach();
}

fn on_a_thread<R: Send + 'static>(
    folder: PathBuf,
    wanted: impl Fn(&State) -> bool + 'static,
    work: impl FnOnce() -> R + Send + 'static,
    done: impl FnOnce(&mut Tab, Option<R>, &mut Window, &mut Context<Tab>) + 'static,
    window: &mut Window,
    cx: &mut Context<Tab>,
) {
    let handle = cx.weak_entity();
    window
        .spawn(cx, async move |cx| {
            let seat = loop {
                if let Some(seat) = Seat::take(&folder) {
                    break seat;
                }
                cx.background_executor().timer(PAUSE).await;
                if !handle.read_with(cx, |tab, _| wanted(&tab.ui.chooser)).unwrap_or(false) {
                    return;
                }
            };
            let (say, heard) = async_channel::bounded(1);
            let reader = std::thread::Builder::new().name("folders".into()).spawn(move || {
                let _seat = seat;
                say.send_blocking(work()).is_ok()
            });
            let result = heard.recv().await;
            drop(reader);
            let _ = cx.update(|window, cx| {
                handle.update(cx, |tab, cx| {
                    if wanted(&tab.ui.chooser) {
                        done(tab, result.ok(), window, cx);
                        cx.notify();
                    }
                })
            });
        })
        .detach();
}

fn go(tab: &mut Tab, path: PathBuf, typed: bool, window: &mut Window, cx: &mut Context<Tab>) {
    let before = tab.ui.chooser.written(cx);
    let Some(visit) = &mut tab.ui.chooser.visit else { return };
    visit.misplaced = None;
    let (files, grounds, asked) = (visit.files(), visit.grounds.clone(), path.clone());
    let done = move |tab: &mut Tab, found, _: &mut Window, cx: &mut Context<Tab>| arrived(tab, path, found, typed, &before, cx);
    apart(tab, asked.clone(), false, move || look(&asked, files, &grounds), done, window, cx);
}

fn arrived(tab: &mut Tab, path: PathBuf, found: Result<Found, String>, typed: bool, before: &Written, cx: &mut Context<Tab>) {
    let state = &mut tab.ui.chooser;
    let Some(visit) = &mut state.visit else { return };
    let left = visit.at.clone();
    let mut chosen = None;
    match found {
        Err(why) if typed => {
            visit.misplaced = Some(why);
            return;
        }
        Err(why) => {
            visit.at = path;
            visit.listing = None;
            visit.failed = Some(why);
        }
        Ok(Found { listing, pick }) => {
            visit.at = listing.folder.clone();
            visit.failed = None;
            chosen = pick.and_then(|name| listing.at(&name));
            let from = left.strip_prefix(&visit.at).ok().and_then(|rest| rest.components().next());
            visit.near = from.and_then(|from| listing.at(from.as_os_str()));
            let visited = if listing.repository { listing.folder.parent() } else { None };
            cx.set_global(Visited(visited.unwrap_or(&listing.folder).to_owned()));
            visit.listing = Some(listing);
        }
    }
    if left != visit.at {
        visit.settle();
    }
    let shown = visit.grounds.shown(&visit.at);
    let filter = state.filter.read(cx).text().to_owned();
    let rest = filter.strip_prefix(&before.filter).unwrap_or(&filter).to_owned();
    if state.path.read(cx).text() == before.path {
        state.focus_pending |= typed;
        state.path.update(cx, |field, cx| field.set_text(&shown, cx));
    }
    visit.filtered = String::new();
    visit.pick = chosen;
    visit.sift(&rest);
    let row = visit.row_of(visit.pick.or(visit.near));
    state.scroll.scroll_to_item(row.unwrap_or(0), if row.is_some() { ScrollStrategy::Center } else { ScrollStrategy::Top });
    if rest != filter {
        state.filter.update(cx, |field, cx| field.set_text(&rest, cx));
    }
}

fn sift(tab: &mut Tab, cx: &mut Context<Tab>) {
    let state = &mut tab.ui.chooser;
    let filter = state.filter.read(cx).text();
    if let Some(visit) = state.visit.as_mut().filter(|visit| visit.filtered != filter) {
        visit.sift(filter);
        let row = visit.row_of(visit.pick).unwrap_or(0);
        state.scroll.scroll_to_item(row, ScrollStrategy::Center);
        state.settle(cx);
    }
}

fn enter(tab: &mut Tab, index: usize, window: &mut Window, cx: &mut Context<Tab>) {
    let Some(visit) = &tab.ui.chooser.visit else { return };
    let Some(entry) = visit.listing.as_ref().and_then(|listing| listing.entries.get(index)) else { return };
    let chooses = entry.kind == Kind::File || (entry.kind == Kind::Repository && visit.ask.want == Want::Repository);
    let path = visit.at.join(&entry.name);
    if chooses { accept(tab, window, cx) } else { go(tab, path, false, window, cx) }
}

fn accept(tab: &mut Tab, window: &mut Window, cx: &mut Context<Tab>) {
    let name = tab.ui.chooser.name.read(cx).text().trim().to_owned();
    let Some(visit) = &mut tab.ui.chooser.visit else { return };
    if visit.waiting.is_some() || visit.taken.is_some() {
        return;
    }
    let Some((path, wanted)) = visit.target(&name) else { return };
    visit.settle();
    let (grounds, asked) = (visit.grounds.clone(), path.clone());
    let done = move |tab: &mut Tab, checked, window: &mut Window, cx: &mut Context<Tab>| match checked {
        Ok(Checked::Fine) => finish(tab, path, window, cx),
        Ok(Checked::Taken) => {
            if let Some(visit) = &mut tab.ui.chooser.visit {
                visit.taken = Some(path);
            }
        }
        Err(why) => {
            let Some(visit) = &mut tab.ui.chooser.visit else { return };
            visit.problem = Some(why);
            let at = visit.at.clone();
            go(tab, at, false, window, cx);
        }
    };
    apart(tab, asked.clone(), true, move || folders::check(&asked, wanted, &grounds), done, window, cx);
}

fn close(tab: &mut Tab, window: &mut Window, cx: &mut Context<Tab>) -> Option<Then> {
    let visit = tab.ui.chooser.visit.take()?;
    if crate::tabs::in_front(cx.entity_id(), cx) {
        match visit.restore {
            Some(handle) => window.focus(&handle, cx),
            None => view::focus(&tab.ui, window, cx),
        }
    }
    Some(visit.then)
}

fn finish(tab: &mut Tab, path: PathBuf, window: &mut Window, cx: &mut Context<Tab>) {
    if let Some(then) = close(tab, window, cx) {
        then(tab, path, window, cx);
    }
}

fn escape(tab: &mut Tab, window: &mut Window, cx: &mut Context<Tab>) {
    let state = &mut tab.ui.chooser;
    let Some(visit) = &mut state.visit else { return };
    let shown = visit.grounds.shown(&visit.at);
    if visit.taken.take().is_some() {
        state.focus_pending = true;
    } else if state.path.focus_handle(cx).is_focused(window) && state.path.read(cx).text() != shown {
        visit.misplaced = None;
        state.path.update(cx, |field, cx| field.set_text(&shown, cx));
        state.focus_pending = true;
    } else if !state.filter.read(cx).text().is_empty() {
        state.filter.update(cx, |field, cx| field.clear(cx));
    } else {
        close(tab, window, cx);
    }
}

pub(crate) fn dispatch(tab: &mut Tab, action: Action, window: &mut Window, cx: &mut Context<Tab>) {
    let edited = tab.ui.chooser.edited(cx);
    let Some(visit) = &mut tab.ui.chooser.visit else { return };
    let at = visit.at.clone();
    let index = |name: &OsString| visit.listing.as_ref().and_then(|listing| listing.at(name));
    let browsing = matches!(action, Action::Go(_) | Action::Up | Action::Into(_) | Action::Row(..) | Action::ToggleHidden);
    match action {
        Action::Go(path) => go(tab, path, false, window, cx),
        Action::Up => {
            if let Some(parent) = at.parent() {
                go(tab, parent.to_owned(), false, window, cx);
            }
        }
        Action::Into(name) => go(tab, at.join(name), false, window, cx),
        Action::Row(name, clicks) => {
            let Some(index) = index(&name) else { return };
            visit.pick = Some(index);
            tab.ui.chooser.settle(cx);
            if clicks == 2 {
                enter(tab, index, window, cx);
            }
        }
        Action::ToggleHidden => {
            visit.hidden = !visit.hidden;
            let filter = visit.filtered.clone();
            visit.sift(&filter);
        }
        Action::Typed => {
            let path = folders::typed(tab.ui.chooser.path.read(cx).text(), &at, &visit.grounds);
            go(tab, path, true, window, cx);
        }
        Action::Accept if edited => dispatch(tab, Action::Typed, window, cx),
        Action::Accept => accept(tab, window, cx),
        Action::Replace => {
            if let Some(path) = visit.taken.clone() {
                finish(tab, path, window, cx);
            }
        }
        Action::Escape => escape(tab, window, cx),
        Action::Close => {
            close(tab, window, cx);
        }
    }
    if browsing {
        tab.ui.chooser.focus_pending = true;
    }
    cx.notify();
}

pub(crate) fn key(tab: &mut Tab, action: navigate::Action, window: &mut Window, cx: &mut Context<Tab>) {
    use navigate::Action as Key;
    let edited = tab.ui.chooser.edited(cx);
    let Some(visit) = &mut tab.ui.chooser.visit else { return };
    let current = visit.pick.or(visit.near);
    match action {
        Key::Left | Key::First => return dispatch(tab, Action::Up, window, cx),
        Key::Right | Key::Last => {
            let picked = current.and_then(|index| visit.listing.as_ref()?.entries.get(index));
            if let Some(entry) = picked.filter(|entry| entry.kind != Kind::File) {
                let name = entry.name.clone();
                dispatch(tab, Action::Into(name), window, cx);
            }
            return;
        }
        Key::Choose if edited => return dispatch(tab, Action::Typed, window, cx),
        Key::Choose => {
            let here = visit.ask.want == Want::Repository && visit.listing.as_ref().is_some_and(|listing| listing.repository);
            match visit.pick {
                _ if visit.waiting.is_some() => {}
                Some(index) => enter(tab, index, window, cx),
                None if here => accept(tab, window, cx),
                None => {}
            }
            cx.notify();
            return;
        }
        _ => {}
    }
    let height = unzoomed(tab.ui.chooser.scroll.0.borrow().base_handle.bounds().size.height);
    let Some(how) = navigate::how(action, navigate::page_rows(height, Look::new(window).row)) else { return };
    let row = if visit.pick.is_none() && current.is_some() && matches!(how, Move::By(1)) {
        visit.row_of(current)
    } else {
        navigate::moved(visit.row_of(current), visit.shown.len(), how)
    };
    if let Some(row) = row {
        visit.pick = visit.shown.get(row).copied();
        tab.ui.chooser.settle(cx);
        tab.ui.chooser.focus_pending = true;
        tab.ui.chooser.scroll.scroll_to_item(row, ScrollStrategy::Center);
        cx.notify();
    }
}

pub(crate) fn passes(action: &view::Action) -> bool {
    matches!(
        action,
        view::Action::Chooser(_) | view::Action::Navigate(_) | view::Action::Notice(_) | view::Action::CopyText { .. } | view::Action::Jobs(_)
    )
}

pub(crate) fn take_focus(ui: &mut Ui, window: &mut Window, cx: &mut App) {
    let state = &mut ui.chooser;
    if state.visit.is_none() || (!state.focus_pending && state.focus.contains_focused(window, cx)) {
        return;
    }
    state.focus_pending = false;
    if touch() {
        window.focus(&state.focus, cx);
    } else {
        window.focus(&state.filter.focus_handle(cx), cx);
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Look {
    width: f32,
    height: f32,
    row: f32,
    control: f32,
    text: f32,
    small: f32,
    touch: bool,
    aside: bool,
    phone: bool,
}

impl Look {
    fn new(window: &Window) -> Self {
        let size = window.viewport_size();
        Self::of(unzoomed(size.width), unzoomed(size.height), touch())
    }

    fn of(width: f32, height: f32, touch: bool) -> Self {
        let room = |most: f32| ((width - 32.).min(most), height - 32.);
        if !touch {
            let (width, height) = room(700.);
            Self { width, height: height.min(540.), row: ROW, control: CONTROL, text: 12.5, small: TEXT_SMALL, touch, aside: width > WIDE, phone: false }
        } else if height < width * 1.5 {
            let (width, height) = room(820.);
            Self { width, height: height.min(760.), row: 48., control: 44., text: 15., small: 13., touch, aside: width > WIDE, phone: false }
        } else {
            let (width, height) = room(900.);
            Self { width, height: height.min(1500.), row: 88., control: 80., text: 25., small: 21., touch, aside: false, phone: true }
        }
    }

    fn field(&self) -> f32 {
        if self.touch { self.control } else { 30. }
    }

    fn button(&self, id: impl Into<gpui::ElementId>, label: impl Into<SharedString>, icon: &'static str) -> kit::Btn {
        let button = kit::btn(id, label);
        if self.touch { button } else { button.icon(icon) }
    }

    fn sized(&self, button: Stateful<Div>) -> Stateful<Div> {
        button.when(self.touch, |d| d.h(px(self.control)).px(px(self.control * 0.3)).text_size(px(self.text)))
    }
}

fn on_enter<T: Desk>(action: Action, cx: &mut Context<T>) -> impl Fn(&KeyDownEvent, &mut Window, &mut App) + 'static {
    cx.listener(move |app: &mut T, e: &KeyDownEvent, w, cx| {
        if e.keystroke.key == "enter" && e.keystroke.modifiers == Default::default() {
            app.dispatch(view::Action::Chooser(action.clone()), w, cx);
            cx.stop_propagation();
        }
    })
}

fn act(action: Action) -> view::Action {
    view::Action::Chooser(action)
}

pub(crate) fn render<T: Desk>(app: &T, window: &Window, cx: &mut Context<T>) -> Option<impl IntoElement + use<T>> {
    let state = &app.ui().chooser;
    let visit = state.visit.as_ref()?;
    let look = Look::new(window);
    for field in [&state.path, &state.filter, &state.name] {
        field.update(cx, |field, cx| field.enlarge(look.text / 12.5, look.field(), cx));
    }
    let name = state.name.read(cx).text().trim().to_owned();
    let warning = |text: String| div().text_size(px(look.small)).text_color(rgb(palette().deleted)).child(text);
    let up = look.button("folder-up", "Up", "arrow-up").enabled(visit.at.parent().is_some()).on(act(Action::Up), cx);
    let path = div()
        .flex()
        .items_center()
        .gap_2()
        .child(look.sized(up))
        .child(div().flex_1().min_w_0().on_key_down(on_enter(Action::Typed, cx)).child(state.path.clone()));
    let empty = |app: &T, cx: &App| app.ui().chooser.filter.read(cx).text().is_empty();
    let filter = div()
        .flex_1()
        .min_w_0()
        .key_context("FolderFilter")
        .on_action(cx.listener(move |app, _: &Outward, w, cx| {
            if empty(app, cx) { app.dispatch(act(Action::Up), w, cx) } else { cx.propagate() }
        }))
        .on_action(cx.listener(move |app, _: &Inward, w, cx| {
            if empty(app, cx) { app.dispatch(view::Action::Navigate(navigate::Action::Right), w, cx) } else { cx.propagate() }
        }))
        .child(state.filter.clone());
    let hidden = div()
        .id("folder-hidden")
        .flex()
        .flex_shrink_0()
        .items_center()
        .gap_2()
        .px_1()
        .rounded(px(RADIUS_CHIP))
        .text_size(px(look.text))
        .text_color(rgb(palette().text_2))
        .cursor_pointer()
        .focusable()
        .min_h(px(if look.touch { look.control } else { TARGET }))
        .focus(kit::ring_clear)
        .child(kit::checkbox(visit.hidden).when(look.touch, |d| d.size(px(look.text)).rounded(px(look.text / 4.))))
        .child(if visit.files() { "Hidden files" } else { "Hidden folders" });
    let filter = div().flex().items_center().gap_2().child(filter).child(kit::pressable(hidden, act(Action::ToggleHidden), cx));
    let list = div()
        .flex_1()
        .min_w_0()
        .min_h_0()
        .flex()
        .flex_col()
        .rounded(px(RADIUS))
        .border_1()
        .border_color(rgb(palette().line))
        .bg(rgb(palette().canvas))
        .overflow_hidden()
        .when(look.height > LOW, |d| d.child(steps(visit, look, cx)))
        .child(list(state, visit, look, cx));
    let body = kit::titled(visit.ask.title, if look.touch { look.text } else { TEXT_TITLE }, look.width)
        .h(px(look.height))
        .key_context("FolderChooser")
        .on_action(cx.listener(|app, _: &Accept, w, cx| app.dispatch(act(Action::Accept), w, cx)))
        .child(path)
        .children(visit.misplaced.clone().map(warning))
        .when(!look.aside, |d| d.child(places(visit, look, cx)))
        .child(filter)
        .child(div().flex_1().min_h_0().flex().gap_3().when(look.aside, |d| d.child(places(visit, look, cx))).child(list))
        .when(matches!(visit.ask.want, Want::New(_)), |d| {
            d.child(
                div()
                    .flex()
                    .flex_shrink_0()
                    .flex_col()
                    .gap(px(5.))
                    .on_key_down(on_enter(Action::Accept, cx))
                    .child(kit::label("File name").text_size(px(look.small)))
                    .child(state.name.clone())
                    .children(folders::name_problem(&name).map(|why| kit::muted(why).text_size(px(look.small)))),
            )
        })
        .children(visit.problem.clone().map(warning))
        .children(visit.taken.as_ref().map(|taken| {
            let replace = kit::btn("folder-replace", "Replace").destructive().small().on(act(Action::Replace), cx);
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(warning(format!("{} already exists. Replace it?", visit.grounds.shown(taken))).flex_1().min_w_0())
                .child(look.sized(replace))
        }))
        .child(footer(visit, &name, state.edited(cx), look, cx));
    Some(kit::modal(body, Some(act(Action::Close)), &state.focus, cx).with_priority(4))
}

fn footer<T: Desk>(visit: &Visit, name: &str, edited: bool, look: Look, cx: &Context<T>) -> Div {
    let ready = edited || (visit.target(name).is_some() && visit.taken.is_none());
    let words = if edited { "Goes to the path you typed first.".to_owned() } else { visit.words(name) };
    let words = kit::fit(words).size(look.small).color(palette().text_3).cut(kit::Cut::Start).grow();
    let buttons = div()
        .flex()
        .flex_shrink_0()
        .justify_end()
        .gap_2()
        .child(look.sized(kit::btn("folder-cancel", "Cancel").on(act(Action::Close), cx)))
        .child(look.sized(kit::btn("folder-accept", visit.ask.button).primary().enabled(ready).on(act(Action::Accept), cx)));
    div()
        .flex()
        .flex_shrink_0()
        .gap_3()
        .map(|d| if look.phone { d.flex_col() } else { d.items_center() })
        .child(div().min_w_0().flex().when(!look.phone, |d| d.flex_1()).child(words))
        .child(buttons)
}

fn places<T: Desk>(visit: &Visit, look: Look, cx: &Context<T>) -> Stateful<Div> {
    let shown = visit.places.iter().enumerate().map(|(index, place)| {
        let here = place.path == visit.at;
        let tip = visit.grounds.shown(&place.path);
        let go = act(Action::Go(place.path.clone()));
        if !look.aside {
            let button = look.button(("folder-place", index), place.name.clone(), place.icon).selected(here).tip(tip).on(go, cx);
            return look.sized(button);
        }
        let row = kit::row(("folder-place", index), here)
            .h(px(look.row))
            .pl(px(8.))
            .pr_2()
            .gap_2()
            .focusable()
            .focus(kit::ring_clear)
            .tooltip(kit::tip(tip))
            .child(kit::icon(place.icon).size(px(look.text)).text_color(rgb(if here { palette().accent } else { palette().text_3 })))
            .child(kit::fit(place.name.clone()).size(look.small).grow());
        kit::pressable(row, go, cx)
    });
    let area = div().id("folder-places").flex().flex_shrink_0();
    if look.aside {
        area.w(px(ASIDE * if look.touch { 1.25 } else { 1. })).flex_col().overflow_y_scroll().children(shown)
    } else {
        area.gap_2().overflow_x_scroll().children(shown)
    }
}

fn steps<T: Desk>(visit: &Visit, look: Look, cx: &Context<T>) -> Div {
    let (cut, steps) = folders::steps(&visit.at, STEPS, &visit.grounds);
    let last = steps.len() - 1;
    let mut bar = div()
        .flex()
        .flex_shrink_0()
        .items_center()
        .h(px(look.row))
        .px(px(6.))
        .border_b_1()
        .border_color(rgb(palette().line))
        .text_size(px(look.small))
        .text_color(rgb(palette().text_3))
        .overflow_hidden()
        .when(cut, |d| d.child(div().pl_1().child("…")));
    for (index, (name, path)) in steps.into_iter().enumerate() {
        if index > 0 || cut {
            bar = bar.child(kit::icon("chevron-right").size(px(look.small - 2.)).text_color(rgb(palette().text_3)));
        }
        let ink = if index == last { palette().text } else { palette().text_2 };
        let step = div()
            .id(("folder-step", index))
            .h(px(look.row - 4.))
            .px(px(5.))
            .min_w_0()
            .flex()
            .items_center()
            .rounded(px(RADIUS_CHIP))
            .border_1()
            .border_color(kit::clear())
            .child(kit::fit(name).size(look.small).color(ink));
        bar = bar.child(if index == last {
            step
        } else {
            let step = step.cursor_pointer().hover(|s| s.bg(rgb(palette().hover))).focusable().focus(kit::ring_clear);
            kit::pressable(step, act(Action::Go(path)), cx)
        });
    }
    bar
}

fn emptiness(visit: &Visit, filter: &str) -> Option<String> {
    if visit.waiting.as_ref().is_some_and(|waiting| waiting.long && !waiting.checking) {
        return Some(STILL.to_owned());
    }
    if visit.failed.is_some() {
        return visit.failed.clone();
    }
    if visit.listing.is_none() {
        return Some("Reading…".to_owned());
    }
    visit.shown.is_empty().then(|| match (filter.trim(), visit.files()) {
        ("", true) => "There is nothing here.".to_owned(),
        ("", false) => "There are no folders here.".to_owned(),
        (filter, true) => format!("Nothing matches “{filter}”."),
        (filter, false) => format!("No folder matches “{filter}”."),
    })
}

fn list<T: Desk>(state: &State, visit: &Visit, look: Look, cx: &mut Context<T>) -> Div {
    let area = div().flex_1().min_h_0().flex().flex_col();
    if let Some(text) = emptiness(visit, &visit.filtered) {
        return area.p(px(10.)).child(kit::muted(text).text_size(px(look.small)));
    }
    let rows = uniform_list(
        "folder-rows",
        visit.shown.len(),
        cx.processor(move |app, range: Range<usize>, _, cx| {
            let Some(visit) = &app.ui().chooser.visit else { return Vec::new() };
            range.filter_map(|row| row_of(visit, row, look, cx)).collect::<Vec<_>>()
        }),
    );
    area.child(rows.track_scroll(&state.scroll).flex_1().min_h_0()).child(kit::scrollbar("folder-scrollbar", &state.scroll))
}

fn row_of<T: Desk>(visit: &Visit, row: usize, look: Look, cx: &Context<T>) -> Option<Stateful<Div>> {
    let index = *visit.shown.get(row)?;
    let entry = visit.listing.as_ref()?.entries.get(index)?;
    let picked = visit.pick == Some(index);
    let (icon, ink) = match entry.kind {
        Kind::Repository => ("branch", palette().accent),
        Kind::Folder => ("folder", palette().text_2),
        Kind::File => ("file", palette().text_3),
    };
    let name = entry.name.clone();
    let shown = kit::row(("folder-row", row), picked)
        .h(px(look.row))
        .pl(px(8.))
        .gap_2()
        .child(kit::icon(icon).size(px(look.text)).text_color(rgb(ink)))
        .child(kit::fit(entry.shown.clone()).size(look.text).cut(kit::Cut::Middle).grow())
        .when(entry.kind == Kind::Repository, |d| d.child(kit::muted("Repository").flex_shrink_0().text_size(px(look.small))))
        .when(entry.kind == Kind::File, |d| d.pr_3())
        .when(entry.kind != Kind::File, |d| {
            let name = name.clone();
            d.child(
                div()
                    .id(("folder-into", row))
                    .h_full()
                    .w(px(look.row * if look.touch { 1.3 } else { 1.2 }))
                    .flex()
                    .flex_shrink_0()
                    .items_center()
                    .justify_center()
                    .hover(|s| s.bg(rgb(palette().raised)))
                    .tooltip(kit::tip("Show what is in it"))
                    .child(kit::icon("chevron-right").size(px(look.text)).text_color(rgb(palette().text_3)))
                    .on_click(cx.listener(move |app, event: &gpui::ClickEvent, w, cx| {
                        cx.stop_propagation();
                        if event.click_count() == 1 {
                            app.dispatch(act(Action::Into(name.clone())), w, cx);
                        }
                    })),
            )
        });
    Some(kit::cursor(shown, !picked && visit.pick.is_none() && visit.near == Some(index)).on_click(cx.listener(
        move |app, event: &gpui::ClickEvent, w, cx| app.dispatch(act(Action::Row(name.clone(), event.click_count())), w, cx),
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn visit(dir: &Path, want: Want) -> Visit {
        let grounds = Grounds { home: Some(dir.to_owned()), volumes: dir.join("Volumes") };
        let found = folders::visit(dir, want == Want::File, &grounds).unwrap();
        let mut visit = Visit {
            ticket: 0,
            ask: Ask { title: "Choose", button: "Use this folder", want, start: None },
            then: Box::new(|_, _, _, _| {}),
            grounds,
            at: dir.to_owned(),
            listing: Some(found.listing),
            failed: None,
            shown: Vec::new(),
            filtered: String::new(),
            pick: None,
            near: None,
            hidden: false,
            places: Vec::new(),
            misplaced: None,
            problem: None,
            taken: None,
            waiting: None,
            restore: None,
        };
        visit.sift("");
        visit
    }

    fn folder() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        for name in ["app/.git", "bay", "old-bay", ".cache"] {
            std::fs::create_dir_all(dir.path().join(name)).unwrap();
        }
        std::fs::write(dir.path().join("fix.patch"), "").unwrap();
        dir
    }

    #[test]
    fn the_button_takes_the_selected_row_or_the_folder_itself_and_the_words_say_so() {
        let dir = folder();
        let mut plain = visit(dir.path(), Want::Folder);
        assert_eq!(plain.target(""), Some((dir.path().to_owned(), Wanted::Folder)));
        assert_eq!(plain.words(""), "This folder: ~");
        plain.sift("BAY");
        assert_eq!(plain.target(""), Some((dir.path().join("bay"), Wanted::Folder)));
        assert_eq!(plain.words(""), "Selected: ~/bay");
        plain.sift("nothing like it");
        assert_eq!(emptiness(&plain, "nothing like it").as_deref(), Some("No folder matches “nothing like it”."));
        plain.sift("");
        assert_eq!((plain.pick, plain.shown.len()), (None, 3));

        let mut file = visit(dir.path(), Want::File);
        assert_eq!((file.target(""), file.words("")), (None, "Select a file.".to_owned()));
        file.sift("bay");
        assert_eq!(file.target(""), None);
        file.sift("fix");
        assert_eq!(file.target(""), Some((dir.path().join("fix.patch"), Wanted::File)));

        let mut new = visit(dir.path(), Want::New("x.patch".into()));
        assert_eq!(new.target("x.patch"), Some((dir.path().join("x.patch"), Wanted::New)));
        assert_eq!((new.target(""), new.target("a/b"), new.words("")), (None, None, String::new()));
        new.sift("bay");
        assert_eq!(new.words("x.patch"), "Saves ~/bay/x.patch");
    }

    #[test]
    fn hidden_folders_and_a_folder_without_any_are_told_apart() {
        let dir = folder();
        let mut shown = visit(&dir.path().join("bay"), Want::Folder);
        assert_eq!(emptiness(&shown, "").as_deref(), Some("There are no folders here."));
        shown.failed = Some("It cannot be read.".into());
        assert_eq!(emptiness(&shown, "").as_deref(), Some("It cannot be read."));
        shown.waiting = Some(Waiting { ticket: 1, checking: false, long: true });
        assert_eq!(emptiness(&shown, "").as_deref(), Some(STILL));
        let mut shown = visit(dir.path(), Want::Folder);
        shown.hidden = true;
        shown.pick = Some(shown.listing.as_ref().unwrap().at(".cache".as_ref()).unwrap());
        shown.sift("");
        assert_eq!((shown.shown.len(), shown.pick.is_some()), (4, true));
        shown.hidden = false;
        shown.sift("");
        assert_eq!((shown.shown.len(), shown.pick), (3, None));
    }

    #[test]
    fn at_most_four_folders_are_read_at_once_and_none_of_them_twice() {
        let mut seats: Vec<Seat> = ["a", "a", "b", "c", "d", "e"].iter().filter_map(|folder| Seat::take(Path::new(folder))).collect();
        assert_eq!(seats.iter().map(|seat| seat.0.as_path()).collect::<Vec<_>>(), ["a", "b", "c", "d"].map(Path::new));
        assert!(Seat::take(Path::new("e")).is_none());
        seats.remove(0);
        assert!(Seat::take(Path::new("b")).is_none());
        assert!(Seat::take(Path::new("a")).is_some());
        drop(seats);
        assert_eq!(readers(), 0);
    }

    #[test]
    fn rows_are_tall_enough_for_a_finger_and_the_window_fits() {
        for (width, height) in [(860., 520.), (1180., 760.), (573., 346.), (860., 1910.), (1154., 520.)] {
            for touch in [false, true] {
                let look = Look::of(width, height, touch);
                assert!(look.width <= width - 32. && look.height <= height - 32., "{look:?}");
                assert_eq!(look.aside, look.width > WIDE && !(touch && height > width * 1.5), "{look:?}");
            }
        }
        let phone = Look::of(860., 1910., true);
        assert!(phone.row * 412. / 860. >= 40. && phone.control * 412. / 860. >= 36.);
        assert!(Look::of(1154., 520., true).row >= 44.);
        assert_eq!(Look::of(860., 520., false).row, ROW);
    }
}
