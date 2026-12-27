mod callback;
mod courier;
mod form;
mod generate;
mod grant;
mod identity;
mod models;
mod office;
mod pose;
mod signin;
mod stream;
#[cfg(test)]
mod tests;
mod trouble;
mod wire;
mod wording;

pub(crate) use form::{dialog, preferences};
pub(crate) use generate::{Patience, hurry_replay};
pub(crate) use office::{Choice, Connection, Health, Office};
pub(crate) use pose::{pose, posed_refusal};
pub(crate) use signin::{Attempt, Who};
pub(crate) use trouble::{Kind, Trouble, excerpt};
pub(crate) use wire::serve_replay_from;

use crate::{
    Tab, handoff,
    notice::Notice,
    prompt::{self, Answer, Spec},
    reader::Means,
    storage,
    view::{self, CommitInput, Tone, Ui},
};
use gpui::{App, BorrowAppContext, Context, Entity, FocusHandle, Focusable, Global, ScrollHandle, Subscription, Window, prelude::*};
use signin::{Heard, Outcome};
use std::{
    cell::Cell,
    collections::BTreeSet,
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
};
use trouble::{BILLING, LIMITS, SETTINGS};

pub(crate) struct Shared(Arc<Office>);

impl Global for Shared {}

pub(crate) fn office(cx: &mut App) -> Arc<Office> {
    if let Some(shared) = cx.try_global::<Shared>() {
        return shared.0.clone();
    }
    let office = Arc::new(Office::open(storage::directory().ok(), wire::Service::current()));
    cx.set_global(Shared(office.clone()));
    office
}

fn shared(cx: &App) -> Option<&Arc<Office>> {
    cx.try_global::<Shared>().map(|shared| &shared.0)
}

pub(crate) fn start_again(cx: &mut App) {
    cx.set_global(Shared(Arc::new(Office::open(storage::directory().ok(), wire::Service::current()))));
}

pub(crate) fn altered(cx: &mut App) {
    if cx.has_global::<Shared>() {
        cx.update_global::<Shared, _>(|_, _| {});
    }
}

pub(crate) fn settled(tab: &mut Tab, cx: &mut Context<Tab>) {
    if let Some(trouble) = shared(cx).and_then(|office| office.unkept()) {
        tab.ui.notices.show(Notice::new(Tone::Error, "A ChatGPT sign-in could not be saved", trouble.text()).sticky());
    }
    altered(cx);
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Action {
    Connect,
    Manage,
    Add,
    Close,
    Back,
    Choose(Option<String>),
    SignIn(Who),
    OpenPage,
    CopyPage,
    SetUpKey(Option<String>),
    SaveKey,
    Check(String),
    Disconnect(String),
    Remove(String),
    Usage,
    Billing,
    Limits,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Ask {
    id: String,
    title: String,
    means: Means,
    users: usize,
    signed_in: bool,
    remove: bool,
    host: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) enum Page {
    #[default]
    Closed,
    Choose,
    Waiting(String),
    Finishing,
    Welcome,
    Unchecked(Trouble, String),
    Failed(Trouble, Who),
    Key {
        replaced: Option<String>,
        saving: bool,
        told: Option<Trouble>,
    },
}

pub(crate) struct State {
    page: Page,
    directory: Option<PathBuf>,
    home: Option<PathBuf>,
    pub(crate) name: Entity<CommitInput>,
    pub(crate) key: Entity<CommitInput>,
    pub(crate) endpoint: Entity<CommitInput>,
    attempt: Option<Attempt>,
    ticket: u64,
    told: Option<String>,
    added: Option<String>,
    busy: BTreeSet<String>,
    list: ScrollHandle,
    stops: Vec<[FocusHandle; 2]>,
    followed: Cell<Option<usize>>,
    pressed: Rc<Cell<bool>>,
    _heard: Subscription,
}

impl State {
    pub(crate) fn new(cx: &mut Context<Tab>) -> Self {
        let name = cx.new(|cx| CommitInput::with_placeholder(cx, "Work"));
        let key = cx.new(|cx| CommitInput::secret(cx, "sk-…"));
        let endpoint = cx.new(|cx| CommitInput::with_placeholder(cx, wire::API));
        for field in [&name, &key, &endpoint] {
            cx.observe(field, |_, _, cx| cx.notify()).detach();
        }
        let heard = cx.observe_global::<Shared>(|tab, cx| {
            attach(tab, cx);
            let rows = shared(cx).map_or(0, |office| office.connections().len());
            let stops = &mut tab.ui.openai.stops;
            stops.resize_with(rows.max(stops.len()), || std::array::from_fn(|_| cx.focus_handle().tab_stop(true)));
            crate::reader::account_changed(tab, cx);
            crate::split::proposal::account_changed(tab, cx);
            cx.notify();
        });
        Self {
            page: Page::Closed,
            directory: None,
            home: None,
            name,
            key,
            endpoint,
            attempt: None,
            ticket: 0,
            told: None,
            added: None,
            busy: BTreeSet::new(),
            list: ScrollHandle::new(),
            stops: Vec::new(),
            followed: Cell::new(None),
            pressed: Rc::default(),
            _heard: heard,
        }
    }

    pub(crate) fn open(&self) -> bool {
        self.page != Page::Closed
    }

    pub(crate) fn page(&self) -> &Page {
        &self.page
    }

    pub(crate) fn told(&self) -> Option<&str> {
        self.told.as_deref()
    }

    pub(crate) fn reached(&self) -> Option<(usize, bool)> {
        let at = self.followed.get()?;
        let (row, list) = (self.list.bounds_for_item(at)?, self.list.bounds());
        let top = row.top() + self.list.offset().y;
        Some((at, top >= list.top() && top + row.size.height <= list.bottom()))
    }

    pub(crate) fn busy(&self) -> bool {
        !self.busy.is_empty()
    }

    fn turn(&mut self, page: Page, cx: &mut Context<Tab>) {
        self.ticket += 1;
        (self.page, self.attempt, self.told) = (page, None, None);
        for field in [&self.name, &self.key, &self.endpoint] {
            field.update(cx, |field, cx| field.clear(cx));
        }
    }
}

pub(crate) fn field_focused(ui: &Ui, window: &Window, cx: &App) -> bool {
    let shown = matches!(ui.openai.page, Page::Key { .. });
    !shown && [&ui.openai.name, &ui.openai.key, &ui.openai.endpoint].iter().any(|field| field.focus_handle(cx).is_focused(window))
}

pub(crate) fn attach(tab: &mut Tab, cx: &mut Context<Tab>) {
    let Some(directory) = tab.repo.as_ref().map(|repo| repo.common_dir().to_owned()) else { return };
    if tab.ui.reader.wants_connection() {
        let office = office(cx);
        warn(tab, &office);
        tab.ui.reader.connect(Arc::new(courier::Connected { office, directory }));
    }
}

fn warn(tab: &mut Tab, office: &Office) {
    if let Some(problem) = office.problem() {
        tab.ui.notices.show(Notice::new(Tone::Error, "The OpenAI connections could not be read", problem));
    }
}

fn open(tab: &mut Tab, directory: Option<PathBuf>, cx: &mut Context<Tab>) {
    let office = office(cx);
    warn(tab, &office);
    office.look_again();
    tab.ui.menu = None;
    (tab.ui.openai.directory, tab.ui.openai.added) = (directory, None);
    let chosen = tab.ui.openai.directory.as_ref().and_then(|directory| match office.chosen(directory) {
        Choice::One(chosen) => office.connections().iter().position(|connection| connection.id == chosen.id),
        _ => None,
    });
    tab.ui.openai.list.scroll_to_item(chosen.unwrap_or_default());
    tab.ui.openai.turn(Page::Choose, cx);
    altered(cx);
}

pub(crate) fn shown(tab: &mut Tab, cx: &mut Context<Tab>) {
    let office = office(cx);
    warn(tab, &office);
    office.look_again();
    tab.ui.openai.home = tab.repo.as_ref().map(|repo| repo.common_dir().to_owned());
    altered(cx);
}

pub(crate) fn dispatch(tab: &mut Tab, action: Action, window: &mut Window, cx: &mut Context<Tab>) {
    let office = office(cx);
    match action {
        Action::Connect => {
            let directory = tab.repo.as_ref().map(|repo| repo.common_dir().to_owned());
            open(tab, directory, cx);
            view::focus(&tab.ui, window, cx);
        }
        Action::Add => {
            open(tab, None, cx);
            view::focus(&tab.ui, window, cx);
        }
        Action::Manage => {
            tab.ui.openai.turn(Page::Closed, cx);
            crate::preferences::dispatch(tab, crate::preferences::Action::Open(Some(crate::preferences::Section::OpenAi)), window, cx);
        }
        Action::Close => match tab.ui.openai.page {
            Page::Waiting(_) | Page::Finishing => {
                let answered = tab.ui.openai.page == Page::Finishing;
                tab.ui.openai.turn(Page::Choose, cx);
                let told = if answered { "The sign-in was stopped. If OpenAI had already let you in, the account is in the list of connections." } else { "The sign-in was cancelled. Nothing was changed." };
                tab.ui.openai.told = Some(told.to_owned());
            }
            _ => {
                tab.ui.openai.turn(Page::Closed, cx);
                view::focus(&tab.ui, window, cx);
            }
        },
        Action::Back => {
            tab.ui.openai.added = None;
            tab.ui.openai.turn(Page::Choose, cx);
        }
        Action::Choose(id) => {
            let Some(directory) = tab.ui.openai.directory.clone() else { return };
            match office.assign(&directory, id.as_deref()) {
                Ok(()) if id.is_some() => {
                    tab.ui.openai.turn(Page::Closed, cx);
                    view::focus(&tab.ui, window, cx);
                }
                Ok(()) => tab.ui.openai.told = None,
                Err(trouble) => tab.ui.openai.told = Some(trouble.text()),
            }
            altered(cx);
        }
        Action::SignIn(who) => sign_in(tab, office, who, cx),
        Action::OpenPage => {
            if let Page::Waiting(url) = &tab.ui.openai.page
                && !url.is_empty()
            {
                handoff::open_url(cx, url);
            }
        }
        Action::CopyPage => {
            if let Page::Waiting(url) = &tab.ui.openai.page
                && !url.is_empty()
            {
                view::copy(url.clone(), cx);
                tab.ui.notices.show(Notice::copied("the address of the page"));
            }
        }
        Action::SetUpKey(replaced) => {
            let before = replaced.as_ref().and_then(|id| office.find(id));
            let (name, endpoint) = (before.as_ref().map(|connection| connection.name.clone()), before.and_then(|connection| connection.endpoint));
            if !tab.ui.openai.open() {
                tab.ui.openai.directory = None;
            }
            tab.ui.openai.turn(Page::Key { replaced, saving: false, told: None }, cx);
            let field = if name.is_some() { &tab.ui.openai.key } else { &tab.ui.openai.name };
            window.focus(&field.focus_handle(cx), cx);
            tab.ui.openai.name.update(cx, |field, cx| field.set_text(&name.unwrap_or_default(), cx));
            tab.ui.openai.endpoint.update(cx, |field, cx| field.set_text(&endpoint.unwrap_or_default(), cx));
        }
        Action::SaveKey => save_key(tab, office, cx),
        Action::Check(id) => check(tab, office, id, cx),
        Action::Disconnect(id) => ask(tab, &office, id, false, cx),
        Action::Remove(id) => ask(tab, &office, id, true, cx),
        Action::Usage => handoff::open_url(cx, SETTINGS),
        Action::Billing => handoff::open_url(cx, BILLING),
        Action::Limits => handoff::open_url(cx, LIMITS),
    }
    cx.notify();
}

fn sign_in(tab: &mut Tab, office: Arc<Office>, who: Who, cx: &mut Context<Tab>) {
    if !tab.ui.openai.open() {
        tab.ui.openai.directory = None;
    }
    tab.ui.openai.turn(Page::Waiting(String::new()), cx);
    #[cfg(feature = "remote")]
    if crate::serve::active() {
        let told = "OpenAI sends its answer to the Mac FastKraken runs on. From another computer, connect with an API key instead.";
        tab.ui.notices.show(Notice::new(Tone::Info, "Finish this sign-in in a browser on that Mac", told).sticky());
    }
    let new = matches!(who, Who::New { .. });
    let (attempt, heard) = signin::begin(office, who);
    tab.ui.openai.attempt = Some(attempt);
    let ticket = tab.ui.openai.ticket;
    cx.spawn(async move |tab, cx| {
        while let Ok(heard) = heard.recv().await {
            let told = tab.update(cx, |tab, cx| {
                let current = tab.ui.openai.ticket == ticket;
                match heard {
                    Heard::Open(url) if current => {
                        handoff::open_url(cx, &url);
                        tab.ui.openai.page = Page::Waiting(url);
                    }
                    Heard::Answered if current => tab.ui.openai.page = Page::Finishing,
                    Heard::Done(outcome) if current => finished(tab, *outcome, new, cx),
                    _ => {}
                }
                settled(tab, cx);
                cx.notify();
            });
            if told.is_err() {
                return;
            }
        }
    })
    .detach();
}

fn finished(tab: &mut Tab, outcome: Outcome, new: bool, cx: &mut Context<Tab>) {
    let office = office(cx);
    if let Some(left) = &outcome.left {
        tab.ui.notices.show(Notice::new(Tone::Info, "The sign-in before this one may still be open", left.text()).sticky());
    }
    match outcome.ended {
        Ok((connection, told)) => match take_up(&tab.ui.openai, &office, &connection, new) {
            Err(trouble) => tab.ui.openai.turn(Page::Failed(trouble, outcome.again), cx),
            Ok(elsewhere) => {
                let added = tab.ui.openai.added.take();
                let twin = office.twin(&connection).filter(|_| new || added.as_ref() == Some(&connection.id));
                if let Some(trouble) = told {
                    tab.ui.openai.turn(Page::Unchecked(trouble, connection.title()), cx);
                } else if elsewhere.is_some() {
                    tab.ui.openai.turn(Page::Choose, cx);
                    tab.ui.openai.told = elsewhere;
                } else if office.welcomed() {
                    tab.ui.openai.turn(Page::Closed, cx);
                    if twin.is_none() {
                        tab.ui.notices.show(joined(&connection, None));
                    }
                } else {
                    let _ = office.welcome();
                    tab.ui.openai.turn(Page::Welcome, cx);
                }
                if let Some(twin) = twin {
                    tab.ui.notices.show(doubled(&connection, &twin));
                }
            }
        },
        Err(trouble) if trouble.kind == Kind::Cancelled => {
            tab.ui.openai.turn(Page::Choose, cx);
            tab.ui.openai.told = Some(trouble.text());
        }
        Err(trouble) => {
            if let (true, Who::Saved { id, .. }) = (new, &outcome.again) {
                tab.ui.openai.added = Some(id.clone());
            }
            tab.ui.openai.turn(Page::Failed(trouble, outcome.again), cx);
        }
    }
}

fn take_up(state: &State, office: &Office, connection: &Connection, new: bool) -> Result<Option<String>, Trouble> {
    let Some(directory) = &state.directory else { return Ok(None) };
    if new || state.added.as_ref() == Some(&connection.id) {
        return office.assign(directory, Some(&connection.id)).map(|()| None);
    }
    let (title, place) = (connection.title(), form::folder(directory));
    Ok(match office.chosen(directory) {
        Choice::One(current) if current.id == connection.id => None,
        Choice::One(current) => Some(format!("{title} can be used again. {place} still uses {}.", current.title())),
        _ => Some(format!("{title} can be used again. Choose it below to use it in {place}.")),
    })
}

fn joined(connection: &Connection, told: Option<Trouble>) -> Notice {
    let title = match connection.means {
        Means::Plan => format!("Signed in as {}", connection.title()),
        Means::Key => format!("Saved the API key {}", connection.title()),
    };
    match told {
        Some(told) => Notice::new(Tone::Info, title, format!("One thing to know: {}", told.text())).sticky(),
        None => Notice::new(Tone::Success, title, "Nothing is sent until you choose Generate walkthrough or Plan the split."),
    }
}

fn doubled(connection: &Connection, twin: &Connection) -> Notice {
    let title = format!("Signed in as {}", connection.title());
    let text = format!("{} was already in the list. Both are kept, because OpenAI does not say whether they are for the same workspace. If they are, remove one of them in Preferences, under OpenAI.", twin.title());
    Notice::new(Tone::Info, title, text).sticky()
}

fn save_key(tab: &mut Tab, office: Arc<Office>, cx: &mut Context<Tab>) {
    let typed = tab.ui.openai.key.read(cx).text().trim().to_owned();
    let name = tab.ui.openai.name.read(cx).text().trim().to_owned();
    let endpoint = wire::endpoint(tab.ui.openai.endpoint.read(cx).text());
    let Page::Key { replaced, saving, told } = &mut tab.ui.openai.page else { return };
    if *saving {
        return;
    }
    if let Some(problem) = office::key_problem(&typed) {
        *told = Some(Trouble::new(Kind::KeyRefused, problem, ""));
        return;
    }
    let endpoint = match endpoint {
        Ok(endpoint) => endpoint,
        Err(problem) => {
            *told = Some(Trouble::new(Kind::Unsafe, problem, ""));
            return;
        }
    };
    let reached = endpoint.clone();
    (*saving, *told) = (true, None);
    let (ticket, replaced, new) = (tab.ui.openai.ticket, replaced.clone(), replaced.is_none());
    let asked = office.clone();
    Tab::work(
        cx,
        move || (asked.try_key(&typed, reached.as_deref()), typed),
        move |tab, (tried, typed), cx| {
            if tab.ui.openai.ticket != ticket {
                return;
            }
            let note = match tried {
                Ok(note) => note,
                Err(trouble) => return key_refused(tab, trouble, cx),
            };
            let keeping = office.clone();
            Tab::work(
                cx,
                move || keeping.keep_key(replaced.as_deref(), &name, &typed, endpoint.as_deref()),
                move |tab, kept, cx| {
                    altered(cx);
                    if tab.ui.openai.ticket != ticket {
                        return;
                    }
                    let taken = kept.and_then(|connection| Ok((take_up(&tab.ui.openai, &office, &connection, new)?, connection)));
                    match taken {
                        Ok((elsewhere, connection)) => {
                            tab.ui.openai.turn(if elsewhere.is_some() { Page::Choose } else { Page::Closed }, cx);
                            tab.ui.openai.told = elsewhere;
                            tab.ui.notices.show(joined(&connection, note));
                            cx.notify();
                        }
                        Err(trouble) => key_refused(tab, trouble, cx),
                    }
                },
            );
        },
    );
}

fn key_refused(tab: &mut Tab, trouble: Trouble, cx: &mut Context<Tab>) {
    if let Page::Key { saving, told, .. } = &mut tab.ui.openai.page {
        (*saving, *told) = (false, Some(trouble));
    }
    cx.notify();
}

fn check(tab: &mut Tab, office: Arc<Office>, id: String, cx: &mut Context<Tab>) {
    if !tab.ui.openai.busy.insert(id.clone()) {
        return;
    }
    tab.ui.openai.told = None;
    Tab::work(
        cx,
        move || (office.models(&id).map(|models| (models.len(), office.find(&id))), id),
        |tab, (checked, id), cx| {
            tab.ui.openai.busy.remove(&id);
            let notice = match checked {
                Ok((count, connection)) => {
                    let service = connection.as_ref().map_or_else(|| "OpenAI".to_owned(), Connection::service);
                    let title = connection.map_or_else(|| "The connection works".to_owned(), |connection| format!("{} works", connection.title()));
                    let models = if count == 1 { "1 model".to_owned() } else { format!("{count} models") };
                    Notice::new(Tone::Success, title, format!("{service} offers it {models}. Nothing from your repositories was sent."))
                }
                Err(trouble) => troubled("The connection could not be used", &trouble),
            };
            tab.ui.notices.show(notice);
            settled(tab, cx);
            cx.notify();
        },
    );
}

fn troubled(title: &str, trouble: &Trouble) -> Notice {
    let notice = Notice::new(Tone::Error, title, trouble.text());
    if trouble.kind == Kind::Limit { notice.offer("Manage usage", view::Action::OpenAi(Action::Usage)) } else { notice }
}

fn ask(tab: &mut Tab, office: &Office, id: String, remove: bool, cx: &mut Context<Tab>) {
    let Some(connection) = office.find(&id) else { return };
    let users = office.users(&id).len();
    let signed_in = matches!(connection.health, Health::Ready | Health::NoPlan | Health::Barred | Health::Leaving);
    let asked = Ask { id, title: connection.title(), means: connection.means, users, signed_in, remove, host: connection.host() };
    prompt::ask(&mut tab.ui, prompt::Kind::OpenAi(asked), cx);
}

pub(crate) fn describe(ask: &Ask) -> Spec {
    let title = &ask.title;
    let used = match ask.users {
        0 => "No repository uses it.".to_owned(),
        1 => "One repository uses it. FastKraken asks there which connection to use, and never picks another by itself.".to_owned(),
        count => format!("{count} repositories use it. FastKraken asks there which connection to use, and never picks another by itself."),
    };
    let kept = office::store();
    match (ask.means, ask.remove) {
        (Means::Plan, false) => Spec::new(format!("Disconnect {title}?"), "Disconnect")
            .line(format!("FastKraken asks OpenAI to end this sign-in and deletes it from {kept}. The connection stays listed, so you can sign in again."))
            .line(used)
            .danger(),
        (Means::Plan, true) => {
            let first = if ask.signed_in { format!("FastKraken asks OpenAI to end this sign-in, deletes it from {kept} and forgets the account.") } else { "FastKraken forgets this account.".to_owned() };
            Spec::new(format!("Remove {title}?"), "Remove").line(first).line(used).danger()
        }
        (Means::Key, _) => Spec::new(format!("Remove the API key {title}?"), "Remove")
            .line(match &ask.host {
                Some(host) => format!("FastKraken deletes it from {kept}. The key itself still works. To turn it off, ask whoever runs {host}."),
                None => format!("FastKraken deletes it from {kept}. The key itself still works. To turn it off, delete it at platform.openai.com."),
            })
            .line(used)
            .danger(),
    }
}

pub(crate) fn confirm(tab: &mut Tab, ask: Ask, _: Answer, cx: &mut Context<Tab>) {
    let office = office(cx);
    if !tab.ui.openai.busy.insert(ask.id.clone()) {
        return;
    }
    let remove = ask.remove;
    if ask.means == Means::Plan {
        office.begin_leaving(&ask.id);
        altered(cx);
    }
    Tab::work(
        cx,
        move || (if remove { office.remove(&ask.id) } else { office.disconnect(&ask.id) }, ask),
        |tab, (ended, ask), cx| {
            tab.ui.openai.busy.remove(&ask.id);
            let title = match (ask.means, ask.remove) {
                (Means::Plan, false) => format!("Disconnected {}", ask.title),
                _ => format!("Removed {}", ask.title),
            };
            let notice = match ended {
                Ok(None) => Notice::new(Tone::Success, title, ""),
                Ok(Some(told)) => Notice::new(Tone::Info, title, told.text()).sticky(),
                Err(trouble) => troubled(&format!("{} could not be fully disconnected", ask.title), &trouble),
            };
            tab.ui.notices.show(notice);
            altered(cx);
            cx.notify();
        },
    );
    cx.notify();
}

pub(crate) fn uses(cx: &App, directory: &Path) -> Choice {
    shared(cx).map_or(Choice::None, |office| office.chosen(directory))
}
