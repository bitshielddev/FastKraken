use super::{
    answer::{self, Answer},
    asking::{Asking, Refusal, State, Tally},
    exact::Exact,
    proposal_page,
    request::{Changed, Identity, Place},
};
use crate::{
    Tab,
    commands::{self, Availability, Command, Group},
    guard::{Seen, display},
    notice::Notice,
    reader::{
        Account, Flight, Help, Leash, Limits, Model, Offer, Order, Sending, Stage, Told,
        approval::{Roll, broken_off},
    },
    repository::Repository,
    view::{self, Tone, Ui},
};
use gpui::{Context, Window};
use std::{
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

pub(super) const LEAVE: &str = "Close the preview of the split first";
const AGAIN: &str = "Nothing was sent. Check the preview, then choose Plan the split again.";
const REREAD: &str = "The commit was read again.";
const LOST: &str = "The connection it was using was changed or disconnected, so the request was cancelled.";
const STOPPED: &str = "You cancelled the request.";
const LEFT: &str = "You left the page, so the request was cancelled.";
const STARTED: &str = "The split could not be planned, because FastKraken could not finish its own work on it. Try again.";
const REFUSED: &str = "This commit cannot be split";
const READING: &str = "Reading the commit to split…";
const ELSEWHERE: &str = "The split was not opened";
const TURNED: &str = "Something else was selected while the commit was read.";
const KEPT: &str = "This commit cannot be planned again";
const LASTING: Duration = Duration::from_secs(12);
const BEAT: Duration = Duration::from_millis(500);
pub(super) const ROW: f32 = 34.;
static TICKETS: AtomicU64 = AtomicU64::new(1);

pub(super) type Payer = Result<Account, String>;
type Read = Result<Result<Asking, String>, String>;

#[derive(Clone, Debug)]
pub(crate) enum Step {
    Leave,
    Exact(bool),
    Set(usize, State),
    Fit,
    Message(bool),
    Copy,
    CopyAnswer,
    Again,
    Plan,
    Cancel,
    Models(bool),
    Model(Model),
    FindModels,
}

pub(crate) struct Proposal {
    pub(super) asking: Asking,
    pub(super) seen: Seen,
    pub(super) reading: bool,
    pub(super) stuck: Option<String>,
    pub(super) account: Option<Account>,
    pub(super) lacking: String,
    pub(super) rehearsed: bool,
    pub(super) offer: Offer,
    pub(super) finding: bool,
    pub(super) picking: bool,
    unlisted: bool,
    pub(super) tally: Tally,
    pub(super) refusal: Option<Refusal>,
    pub(super) told: Option<Told>,
    pub(super) whole: Option<String>,
    pub(super) exact: Option<Exact>,
    pub(super) sending: Sending,
    pub(super) cut: Option<String>,
    pub(super) order: Vec<proposal_page::Row>,
    pub(super) roll: Roll<3>,
    leash: Option<Leash>,
    ticket: u64,
}

fn ticket() -> u64 {
    TICKETS.fetch_add(1, Ordering::Relaxed)
}

fn payer(ui: &Ui) -> Payer {
    let courier = ui.reader.courier().ok_or_else(|| "No account is connected.".to_owned())?;
    courier.account().ok_or_else(|| courier.lacking())
}

fn offer(ui: &Ui) -> Offer {
    ui.reader.courier().map(|courier| courier.offer()).unwrap_or_default()
}

impl Proposal {
    pub(super) fn new(asking: Asking, seen: Seen, payer: Payer, offer: Offer, rehearsed: bool) -> Self {
        let mut page = Self {
            asking,
            seen,
            reading: false,
            stuck: None,
            account: None,
            lacking: String::new(),
            rehearsed,
            offer: Offer::default(),
            finding: false,
            picking: false,
            unlisted: false,
            tally: Tally::default(),
            refusal: None,
            told: None,
            whole: None,
            exact: None,
            sending: Sending::Waiting,
            cut: None,
            order: Vec::new(),
            roll: Roll::new(ROW),
            leash: None,
            ticket: ticket(),
        };
        page.charge(payer, offer);
        page.list();
        page
    }

    pub(super) fn charge(&mut self, payer: Payer, offer: Offer) {
        let altered = self.asking.leave_form_out(offer.formless);
        self.offer = offer;
        (self.account, self.lacking) = match payer {
            Ok(account) => (Some(account), String::new()),
            Err(lacking) => (None, lacking),
        };
        if altered {
            self.count();
        }
    }

    fn count(&mut self) {
        self.tally = self.asking.tally();
        self.refusal = self.asking.refusal(&self.tally, self.account.as_ref());
    }

    fn list(&mut self) {
        self.order = proposal_page::rows(self.asking.material());
        self.cut = proposal_page::trimmed(self);
        self.count();
    }

    pub(super) fn reconsider(&mut self) {
        self.ticket = ticket();
        if self.sending != Sending::Failed {
            self.sending = Sending::Waiting;
        }
        self.count();
    }

    fn choose(&mut self, change: impl FnOnce(&mut Asking) -> bool) {
        if change(&mut self.asking) {
            self.roll.stay();
            self.reconsider();
        }
    }

    pub(super) fn say(&mut self, told: impl Into<Told>) {
        self.told = Some(told.into());
        self.whole = None;
        self.roll.to_top();
    }

    pub(super) fn flight(&self) -> Option<&Flight> {
        self.leash.as_ref().filter(|_| self.locked()).map(Leash::flight)
    }

    pub(crate) fn locked(&self) -> bool {
        self.sending == Sending::Going
    }

    fn break_off(&mut self, why: &str) -> Option<String> {
        let stage = self.flight()?.stage();
        let service = self.account.as_ref().map_or("The service", |account| account.service.as_str());
        let text = broken_off(why, stage, service);
        (self.leash, self.ticket, self.sending) = (None, ticket(), Sending::Failed);
        self.say(text.clone());
        Some(text)
    }

    pub(super) fn readable(&self) -> bool {
        !self.reading && !matches!(self.refusal, Some(Refusal::Large { .. }))
    }

    pub(crate) fn ready(&self) -> bool {
        !self.reading && self.stuck.is_none() && self.refusal.is_none() && self.account.is_some() && matches!(self.sending, Sending::Waiting | Sending::Failed)
    }

    fn settled(&self) -> bool {
        !self.reading && !self.finding && !matches!(self.sending, Sending::Checking | Sending::Going)
    }

    pub(crate) fn asking(&self) -> &Asking {
        &self.asking
    }

    pub(crate) fn tally(&self) -> Tally {
        self.tally
    }

    pub(crate) fn sending(&self) -> Sending {
        self.sending
    }

    pub(crate) fn stage(&self) -> Option<Stage> {
        self.flight().map(Flight::stage)
    }

    pub(crate) fn told(&self) -> Option<&Told> {
        self.told.as_ref()
    }

    pub(crate) fn whole(&self) -> Option<&str> {
        self.whole.as_deref()
    }

    pub(crate) fn stuck(&self) -> Option<&str> {
        self.stuck.as_deref()
    }

    pub(crate) fn exact(&self) -> Option<&str> {
        self.exact.as_ref().map(Exact::text)
    }

    pub(crate) fn account(&self) -> Option<&Account> {
        self.account.as_ref()
    }

    pub(crate) fn scrolled(&self) -> (f32, f32) {
        self.roll.scrolled()
    }

    pub(crate) fn focused(&self, window: &Window) -> Option<(usize, bool)> {
        self.roll.focused(window).map(|row| (row, self.roll.in_view(row)))
    }

    pub(crate) fn place_of(&self, file: usize) -> Option<f32> {
        let row = self.order.iter().position(|row| matches!(row, proposal_page::Row::File(at) if *at == file))?;
        self.roll.place_of(row)
    }

    pub(crate) fn drawn(&self) -> (usize, usize) {
        (self.roll.visible(self.order.len()).len(), self.order.len())
    }
}

#[derive(Default)]
pub(crate) struct Desk {
    page: Option<Box<Proposal>>,
    kept: Option<Asking>,
    opening: Option<u64>,
}

impl Desk {
    pub(crate) fn page(&self) -> Option<&Proposal> {
        self.page.as_deref()
    }

    pub(super) fn settled(&self) -> bool {
        self.opening.is_none() && self.page().is_none_or(Proposal::settled)
    }

    fn close(&mut self) -> Option<Box<Proposal>> {
        let page = self.page.take()?;
        self.kept = Some(page.asking.clone());
        Some(page)
    }

    pub(super) fn plan_landed(&mut self) {
        self.opening = None;
        drop(self.close());
    }
}

pub(crate) fn unavailable(ui: &Ui) -> Option<String> {
    let covered = if ui.reader.open() {
        Some("Close Reader first".to_owned())
    } else if ui.rebase_editor.open() {
        Some("Finish or cancel the interactive rebase first".to_owned())
    } else {
        None
    };
    let detached = || (!crate::rebase::on_branch(ui)).then(|| "Check out a branch first".to_owned());
    covered.or_else(|| commands::operating(ui)).or_else(|| commands::busy(ui)).or_else(detached)
}

pub(crate) const COMMAND: Command = Command::new(
    "commit.split",
    Group::Reverse,
    |_, _| "Split commit with AI…".into(),
    |ui, target, _| match commands::commit(target) {
        Some(oid) if crate::rewrite::on_branch(ui, &[oid.to_owned()]) && !merges(ui, oid) => Availability::unless(super::view::blocks(ui).or_else(|| unavailable(ui))),
        _ => Availability::Hidden,
    },
    |_, target| commands::commit(target).map(|oid| view::Action::SplitCommit(super::view::Action::Propose(oid.to_owned()))),
)
.words(&["split", "divide", "break up", "separate", "several commits", "openai", "chatgpt"])
.icon("list-tree");

fn merges(ui: &Ui, oid: &str) -> bool {
    ui.history.iter().any(|row| row.oid == oid && row.parents.len() > 1)
}

fn read(repo: &Repository, commit: &str, limits: &Limits) -> Read {
    let seen = repo.checkout()?;
    let branch = seen.head_ref.as_deref().map(display).unwrap_or_default();
    Ok(super::open(repo, commit, &branch, &seen)?.map(|source| Asking::new(Arc::new(source), limits)))
}

pub(super) fn open(tab: &mut Tab, commit: String, again: bool, cx: &mut Context<Tab>) {
    let Some(repo) = tab.repo.clone() else { return };
    if let Some(reason) = unavailable(&tab.ui) {
        tab.refuse(reason, cx);
        return;
    }
    crate::openai::attach(tab, cx);
    let (epoch, limits, mine) = (tab.epoch, tab.ui.reader.limits().clone(), ticket());
    tab.ui.split.desk.opening = Some(mine);
    let (progress, selected, wanted) = (tab.ui.notices.progress(READING), tab.ui.selection.clone(), commit.clone());
    cx.notify();
    Tab::work(
        cx,
        move || read(&repo, &commit, &limits),
        move |tab, read, cx| {
            tab.ui.notices.remove(progress);
            cx.notify();
            if tab.epoch != epoch || tab.ui.split.desk.opening != Some(mine) {
                return;
            }
            tab.ui.split.desk.opening = None;
            if again != tab.ui.split.open() {
                return;
            }
            if selected.is_some() && tab.ui.selection != selected {
                let open = view::Action::SplitCommit(super::view::Action::Propose(wanted));
                tab.ui.notices.show(Notice::new(Tone::Info, ELSEWHERE, TURNED).offer("Open it", open));
                return;
            }
            match read {
                Ok(Ok(asking)) => show(tab, asking, cx),
                Ok(Err(reason)) | Err(reason) => {
                    tab.ui.notices.show(Notice::new(Tone::Info, if again { KEPT } else { REFUSED }, reason));
                }
            }
        },
    );
}

fn show(tab: &mut Tab, mut asking: Asking, cx: &mut Context<Tab>) {
    if let Some(reason) = unavailable(&tab.ui) {
        tab.refuse(reason, cx);
        return;
    }
    if let Some(before) = tab.ui.split.desk.kept.take().filter(|before| before.source().commit == asking.source().commit) {
        asking.resume(&before);
    }
    let ui = &tab.ui;
    let mut page = Proposal::new(asking, Seen::of(ui), payer(ui), offer(ui), !ui.reader.wants_connection());
    page.roll.hold(page.order.len(), cx);
    tab.ui.split.desk.page = Some(Box::new(page));
    tab.ui.activity.close();
    tab.ui.menu = None;
    tab.ui.navigate.centre();
    super::view::take_keys(&mut tab.ui);
    find_models(tab, cx);
}

fn visible(tab: &mut Tab) -> Option<&mut Proposal> {
    tab.ui.split.desk.page.as_deref_mut()
}

fn standing(tab: &mut Tab, epoch: u64, held: u64) -> Option<&mut Proposal> {
    let same = tab.epoch == epoch;
    visible(tab).filter(|page| same && page.ticket == held)
}

fn reread(tab: &mut Tab, cx: &mut Context<Tab>) {
    let Some(repo) = tab.repo.clone() else { return };
    let (epoch, limits, seen) = (tab.epoch, tab.ui.reader.limits().clone(), Seen::of(&tab.ui));
    let Some(page) = visible(tab) else { return };
    let failed = page.sending == Sending::Failed;
    (page.seen, page.ticket, page.reading, page.exact) = (seen, ticket(), true, None);
    page.sending = if failed { Sending::Failed } else { Sending::Waiting };
    let (commit, held) = (page.asking.source().commit.clone(), page.ticket);
    Tab::work(
        cx,
        move || read(&repo, &commit, &limits),
        move |tab, read, cx| {
            let Some(page) = standing(tab, epoch, held) else { return };
            page.reading = false;
            match read {
                Ok(Ok(mut asking)) => {
                    asking.resume(&page.asking);
                    (page.asking, page.stuck) = (asking, None);
                    page.list();
                    page.roll.hold(page.order.len(), cx);
                }
                Ok(Err(reason)) | Err(reason) => {
                    page.stuck = Some(reason);
                    if page.sending != Sending::Failed {
                        page.told = None;
                    }
                }
            }
            cx.notify();
        },
    );
}

pub(super) fn follow_branch(tab: &mut Tab, cx: &mut Context<Tab>) {
    let now = Seen::of(&tab.ui);
    let Some(page) = visible(tab).filter(|page| page.seen != now && !page.locked()) else { return };
    if page.stuck.is_none() && page.asking.source().seen == now {
        page.seen = now;
        return;
    }
    moved(tab, cx);
}

fn moved(tab: &mut Tab, cx: &mut Context<Tab>) {
    if let Some(page) = visible(tab) {
        let told = match page.told.take().filter(|_| page.sending == Sending::Failed) {
            Some(told) if told.text.ends_with(REREAD) => told,
            Some(told) => told.and(&format!("{} since. {REREAD}", Changed::Branch.text())),
            None => format!("{}. {REREAD} {AGAIN}", Changed::Branch.text()).into(),
        };
        page.say(told);
    }
    reread(tab, cx);
}

fn find_models(tab: &mut Tab, cx: &mut Context<Tab>) {
    let Some(courier) = tab.ui.reader.courier() else { return };
    let Some(page) = visible(tab).filter(|page| !page.finding && page.offer.stale) else { return };
    let Some(asked) = page.account.clone() else { return };
    page.finding = true;
    Tab::work(
        cx,
        move || courier.find_models(),
        move |tab, found, cx| {
            account_changed(tab, cx);
            crate::openai::settled(tab, cx);
            cx.notify();
            let Some(page) = visible(tab) else { return };
            page.finding = false;
            if page.account.as_ref().is_some_and(|now| !now.pays_like(&asked)) {
                return find_models(tab, cx);
            }
            page.unlisted = found.is_err();
            if let Err(told) = found
                && !page.locked()
                && page.account.as_ref().is_none_or(|account| account.model.is_none())
            {
                page.told = Some(told);
            }
        },
    );
}

pub(crate) fn account_changed(tab: &mut Tab, cx: &mut Context<Tab>) {
    let (payer, offer) = (payer(&tab.ui), offer(&tab.ui));
    let Some(page) = visible(tab) else { return };
    if let Some(flight) = page.flight() {
        let pays = |now: &Account| page.account.as_ref().is_some_and(|approved| approved.pays_like(now));
        if matches!(flight.stage(), Stage::Checking | Stage::Landed) || payer.as_ref().is_ok_and(pays) {
            return;
        }
        page.break_off(LOST);
    }
    let before = page.account.clone();
    page.charge(payer, offer);
    let fresh = match (&before, &page.account) {
        (Some(before), Some(now)) => !before.pays_like(now),
        (None, now) => now.is_some(),
        (Some(_), None) => false,
    };
    let unknown = page.account.as_ref().is_some_and(|account| account.model.is_none()) && !page.unlisted;
    if page.account != before {
        page.reconsider();
        let changed = match (&before, &page.account) {
            (Some(before), Some(now)) if before.pays_like(now) => (before.model.is_some() && now.model.is_some()).then_some(Changed::Model),
            (Some(_), _) => Some(Changed::Account),
            (None, _) => None,
        };
        match changed {
            _ if page.sending == Sending::Failed => {}
            Some(changed) => page.say(format!("{}. {AGAIN}", changed.text())),
            None => page.told = None,
        }
    }
    if fresh || unknown {
        find_models(tab, cx);
    }
}

fn pick(tab: &mut Tab, model: &Model, cx: &mut Context<Tab>) {
    let Some(courier) = tab.ui.reader.courier() else { return };
    let picked = courier.pick(model);
    let (payer, offer) = (payer(&tab.ui), offer(&tab.ui));
    let Some(page) = visible(tab) else { return };
    match picked {
        Ok(()) => {
            page.charge(payer, offer);
            page.picking = false;
            page.reconsider();
            if page.sending != Sending::Failed {
                page.told = None;
            }
        }
        Err(why) => page.say(why),
    }
    crate::openai::altered(cx);
}

fn plan(tab: &mut Tab, cx: &mut Context<Tab>) {
    if let Some(reason) = commands::operating(&tab.ui) {
        tab.refuse(reason, cx);
        return;
    }
    let Some(repo) = tab.repo.clone() else { return };
    let (epoch, courier) = (tab.epoch, tab.ui.reader.courier());
    let Some(page) = visible(tab).filter(|page| page.ready()) else { return };
    let Some(account) = page.account.clone() else { return };
    (page.sending, page.ticket, page.told, page.whole, page.exact) = (Sending::Checking, ticket(), None, None, None);
    let (asking, held) = (page.asking.clone(), page.ticket);
    Tab::work(
        cx,
        move || {
            if let Some(courier) = courier {
                courier.look_again();
            }
            let request = asking.request(&Place::planned(&repo, asking.source()), &account);
            Place::now(&repo, asking.source()).map(|now| (request, now))
        },
        move |tab, found, cx| {
            let (payer, offer) = (payer(&tab.ui), offer(&tab.ui));
            let Some(page) = standing(tab, epoch, held) else { return };
            match found {
                Err(problem) => {
                    page.sending = Sending::Waiting;
                    page.say(format!("{problem} {AGAIN}"));
                }
                Ok((request, now)) => {
                    page.asking.leave_form_out(offer.formless);
                    let current = |account: &Account| -> Identity { page.asking.identity(&now, account, &page.asking.outgoing()) };
                    let changed = payer.as_ref().map_or(Some(Changed::Account), |account| request.identity.changed(&current(account)));
                    match changed {
                        None => send(tab, request, cx),
                        Some(Changed::Branch) => {
                            page.sending = Sending::Waiting;
                            moved(tab, cx);
                        }
                        Some(changed) => {
                            page.charge(payer, offer);
                            page.reconsider();
                            page.say(format!("{}. {AGAIN}", changed.text()));
                        }
                    }
                }
            }
            cx.notify();
        },
    );
}

fn send(tab: &mut Tab, request: super::request::Request, cx: &mut Context<Tab>) {
    let epoch = tab.epoch;
    let Some(courier) = tab.ui.reader.courier() else { return };
    let Some(page) = visible(tab) else { return };
    let flight = Flight::new();
    (page.sending, page.ticket) = (Sending::Going, ticket());
    page.leash = Some(flight.held());
    let held = page.ticket;
    Tab::work_apart(
        cx,
        move || {
            let text = courier.send(Order::Split(&request), &flight)?.unwrap_or_default();
            let answer = answer::read(&request, &text).map_err(|fault| fault.told(&text).traced(&flight))?;
            Ok((request, answer))
        },
        move |tab, landed, cx| {
            arrive(tab, epoch, held, landed.unwrap_or_else(|| Err(STARTED.to_owned().into())), cx);
            crate::openai::settled(tab, cx);
            cx.notify();
        },
    );
    cx.spawn(async move |tab, cx| {
        loop {
            cx.background_executor().timer(BEAT).await;
            let going = tab.update(cx, |tab, cx| {
                let going = standing(tab, epoch, held).is_some_and(|page| page.locked());
                if going {
                    cx.notify();
                }
                going
            });
            if !matches!(going, Ok(true)) {
                return;
            }
        }
    })
    .detach();
}

fn arrive(tab: &mut Tab, epoch: u64, held: u64, landed: Result<(super::request::Request, Answer), Told>, cx: &mut Context<Tab>) {
    let Some(page) = standing(tab, epoch, held) else { return };
    page.leash = None;
    match landed {
        Ok((request, Answer::Split(plan, mended))) => {
            if matches!(tab.ui.prompt.asked(), Some(crate::prompt::Kind::Split(_))) {
                crate::prompt::withdraw(&mut tab.ui, cx);
            }
            super::view::show(tab, request.source, plan, mended, cx);
        }
        Ok((_, Answer::Whole(reason))) => {
            (page.sending, page.told, page.whole) = (Sending::Waiting, None, Some(reason));
            page.roll.to_top();
            follow_branch(tab, cx);
        }
        Err(told) => {
            page.sending = Sending::Failed;
            page.say(told);
            follow_branch(tab, cx);
        }
    }
}

fn leave(tab: &mut Tab) {
    let Some(mut page) = tab.ui.split.desk.close() else { return };
    if let Some(text) = page.break_off(LEFT) {
        tab.ui.notices.show(Notice::new(Tone::Info, "Planning the split was cancelled", text).lasting(LASTING));
    }
}

pub(super) fn back(tab: &mut Tab, window: &mut Window, cx: &mut Context<Tab>) {
    let folded = visible(tab).is_some_and(|page| page.exact.take().is_some());
    if !folded {
        leave(tab);
    }
    view::focus(&tab.ui, window, cx);
    cx.notify();
}

pub(super) fn dispatch(tab: &mut Tab, step: Step, window: &mut Window, cx: &mut Context<Tab>) {
    let Some(page) = visible(tab) else { return };
    match step {
        Step::Set(..) | Step::Fit | Step::Message(_) | Step::Again | Step::Model(_) if page.locked() || page.reading => {}
        Step::Leave => {
            leave(tab);
            view::focus(&tab.ui, window, cx);
        }
        Step::Exact(on) => {
            page.exact = (on && page.readable()).then(|| Exact::new(&page.asking.outgoing()));
            view::focus(&tab.ui, window, cx);
        }
        Step::Set(file, state) => page.choose(|asking| asking.set(file, state)),
        Step::Fit => page.choose(Asking::hide_to_fit),
        Step::Message(shown) => page.choose(|asking| asking.show_message(shown)),
        Step::Copy => {
            if page.readable() {
                view::copy(page.asking.outgoing().whole(), cx);
                tab.ui.notices.show(Notice::copied("the request"));
            }
        }
        Step::CopyAnswer => {
            if let Some(answer) = page.told.as_ref().and_then(|told| told.answer.as_ref()) {
                view::copy(answer.to_string(), cx);
                tab.ui.notices.show(Notice::copied("the answer"));
            }
        }
        Step::Again => reread(tab, cx),
        Step::Plan => plan(tab, cx),
        Step::Cancel => {
            page.break_off(STOPPED);
            follow_branch(tab, cx);
            view::focus(&tab.ui, window, cx);
        }
        Step::Models(on) => {
            page.picking = on;
            if on {
                page.roll.to_top();
            }
        }
        Step::Model(model) => pick(tab, &model, cx),
        Step::FindModels => {
            page.told = None;
            page.offer.stale = true;
            find_models(tab, cx);
        }
    }
    cx.notify();
}

pub(super) fn key(page: &Proposal, action: crate::navigate::Action) {
    match &page.exact {
        Some(exact) => exact.key(action),
        None => page.roll.key(action),
    }
}

pub(super) fn limited(page: &Proposal) -> bool {
    page.exact.is_none() && page.told.as_ref().is_some_and(|told| told.help == Some(Help::Usage))
}

pub(super) fn flagged(page: &Proposal) -> usize {
    page.asking.material().files.iter().filter(|entry| entry.suspect()).count()
}
