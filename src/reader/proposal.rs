use super::{
    Local, Resolved, Scope,
    article::{Article, Block, Kind, Words},
    brief::Format,
    courier::{Account, Courier},
    limits::Limits,
    material::{Key, Material, Part, Refused, Spot},
    pieces::Prose,
    progress, proposal_page,
    request::{Changed, Identity, Outgoing, Refusal, Request, Tally, refused},
    state::{self, Brush, List, Open, State},
    steer::{self, Landing, Reading},
    telling,
    trail::{self, Aim, Kept, Stop},
    View,
    walkthrough::{Fault, Walkthrough},
};
use crate::{
    Tab,
    navigate::Action as Keyed,
    notice::Notice,
    pull_request::Known,
    settings::{Settings, settings},
    view::{self, Ui},
};
use gpui::{Context, FocusHandle, Pixels, ScrollHandle, Window, point};
use std::{
    cell::Cell,
    collections::{BTreeSet, HashMap, HashSet},
    ops::Range,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
};

const AGAIN: &str = "Nothing was sent. Check the preview, then choose Generate walkthrough again.";
const AFTER: &str = "The commits being read changed after the request was sent. The preview below is of the commits as they are now.";
pub(super) const LEAVE: &str = "Close the preview of the request first";
const NOBODY: &str = "No account is connected.";
type Payer = Result<Account, String>;
static TICKETS: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Debug)]
pub(crate) enum Step {
    Open,
    Leave,
    Exact(bool),
    Include(Key, bool),
    IncludeAll(bool),
    Write(Format),
    Look(Key),
    Copy,
    Again,
    Generate,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Sending {
    #[default]
    Waiting,
    Checking,
    Going,
    Sent,
    Failed,
}

struct Gone {
    identity: Identity,
    error: Option<String>,
    heard: bool,
}

pub(super) struct Proposal {
    pub(super) shown: bool,
    pub(super) exact: Option<Prose>,
    pub(super) beneath: Reading,
    pub(super) reading: bool,
    pub(super) material: Option<Material>,
    pub(super) refused: Option<Refused>,
    pub(super) account: Option<Account>,
    pub(super) lacking: String,
    pub(super) rehearsed: bool,
    pub(super) format: Format,
    pub(super) included: BTreeSet<Key>,
    pub(super) tally: Tally,
    pub(super) refusal: Option<Refusal>,
    pub(super) told: Option<String>,
    pub(super) sending: Sending,
    pub(super) scroll: ScrollHandle,
    pub(super) stops: Vec<[FocusHandle; 2]>,
    pub(super) followed: Cell<Option<usize>>,
    pub(super) pressed: Rc<Cell<bool>>,
    gone: Option<Gone>,
    resolved: Resolved,
    off: HashSet<Key>,
    on: HashMap<Key, u64>,
    ticket: u64,
    brush: Brush,
}

fn since(error: Option<&str>) -> String {
    error.map_or_else(|| AFTER.to_owned(), |error| format!("{error} {AFTER}"))
}

fn ticket() -> u64 {
    TICKETS.fetch_add(1, Ordering::Relaxed)
}

impl Proposal {
    pub(super) fn new(resolved: Resolved) -> Self {
        Self {
            shown: false,
            exact: None,
            beneath: Reading::default(),
            reading: false,
            material: None,
            refused: None,
            account: None,
            lacking: NOBODY.to_owned(),
            rehearsed: false,
            format: Format::default(),
            included: BTreeSet::new(),
            tally: Tally::default(),
            refusal: None,
            told: None,
            sending: Sending::Waiting,
            scroll: ScrollHandle::new(),
            stops: Vec::new(),
            followed: Cell::new(None),
            pressed: Rc::default(),
            gone: None,
            resolved,
            off: HashSet::new(),
            on: HashMap::new(),
            ticket: ticket(),
            brush: Brush::default(),
        }
    }

    fn ticked(&self, part: &Part) -> bool {
        !self.off.contains(&part.key) && (part.findings.is_empty() || self.on.get(&part.key) == Some(&part.print))
    }

    pub(super) fn settle(&mut self, limits: &Limits) {
        let Some(material) = &self.material else { return };
        self.included = material.parts.iter().filter(|part| self.ticked(part)).map(|part| part.key.clone()).collect();
        self.tally = Tally::of(material, &self.included, self.format, limits);
        self.refusal = refused(material, &self.included, &self.tally, self.account.as_ref(), limits);
    }

    fn charge(&mut self, payer: Payer) {
        (self.account, self.lacking) = match payer {
            Ok(account) => (Some(account), String::new()),
            Err(lacking) => (None, lacking),
        };
    }

    fn reconsider(&mut self, scope: &Scope, limits: &Limits) {
        (self.ticket, self.sending) = (ticket(), Sending::Waiting);
        self.settle(limits);
        self.told = self.recall(Some(scope), limits);
    }

    fn recall(&mut self, scope: Option<&Scope>, limits: &Limits) -> Option<String> {
        self.gone.as_ref()?;
        let now = scope.filter(|_| self.refusal.is_none()).and_then(|scope| self.request(scope, limits)).map(|request| request.identity);
        let gone = self.gone.as_mut()?;
        let fresh = !std::mem::replace(&mut gone.heard, true);
        let again = now.is_some_and(|now| gone.identity.changed(&now).is_none());
        let to = gone.identity.account().shown();
        match &gone.error {
            Some(error) if again => Some(error.clone()),
            None if again => Some(format!("This was already sent to {to}. Generate walkthrough sends it again.")),
            _ if !fresh => None,
            error if scope.is_none() => Some(since(error.as_deref())),
            Some(error) => Some(error.clone()),
            None => Some(format!("The last request was sent to {to}.")),
        }
    }

    pub(super) fn locked(&self) -> bool {
        self.sending == Sending::Going
    }

    pub(super) fn tick(&mut self, key: &Key, on: bool) {
        let Some(part) = self.material.as_ref().and_then(|material| material.part(key)) else { return };
        if on {
            self.off.remove(key);
            self.on.insert(key.clone(), part.print);
        } else {
            self.on.remove(key);
            self.off.insert(key.clone());
        }
    }

    pub(super) fn flagged(&self) -> usize {
        self.material.iter().flat_map(|material| &material.parts).filter(|part| !part.findings.is_empty()).count()
    }

    pub(super) fn readable(&self) -> bool {
        !self.reading && self.material.is_some() && !matches!(self.refusal, Some(Refusal::Large { .. }))
    }

    pub(super) fn ready(&self) -> bool {
        !self.reading && self.material.is_some() && self.refusal.is_none() && self.account.is_some() && matches!(self.sending, Sending::Waiting | Sending::Failed)
    }

    pub(super) fn outgoing(&self, limits: &Limits) -> Option<Outgoing> {
        Some(Outgoing::new(self.material.as_ref()?, &self.included, self.format, limits))
    }

    fn request(&self, scope: &Scope, limits: &Limits) -> Option<Request> {
        let (material, account) = (self.material.as_ref()?, self.account.as_ref()?);
        Some(self.outgoing(limits)?.addressed(scope, &self.resolved, account, material, limits))
    }
}

fn written(outgoing: &Outgoing) -> Prose {
    let mut at = 1;
    let mut blocks = Vec::new();
    for (title, text) in [("The instruction", &outgoing.instruction), ("The material", &outgoing.input)] {
        let text = text.trim_end_matches('\n');
        let lines = text.lines().count() as u32;
        blocks.push(Block::new(at..at + 1, Kind::Heading { level: 2, words: Words::plain(title) }));
        blocks.push(Block::new(at + 1..at + 1 + lines, Kind::Code { language: None, from: 1, text: text.into() }));
        at += 1 + lines;
    }
    Prose::compose(&Article::new(blocks, false), &outgoing.whole(), &[])
}

impl Open {
    pub(super) fn proposing(&self) -> Option<&Proposal> {
        self.proposal.as_deref().filter(|proposal| proposal.shown)
    }

    pub(super) fn exact(&self) -> bool {
        self.proposal.as_ref().is_some_and(|proposal| proposal.exact.is_some())
    }

    pub(super) fn leaf_text(&mut self) -> &mut Reading {
        match self.proposal.as_deref_mut() {
            Some(proposal) if proposal.exact.is_some() => &mut proposal.beneath,
            _ => &mut self.text,
        }
    }

    fn unfold(&mut self, prose: Prose) {
        let Some(proposal) = self.proposal.as_deref_mut() else { return };
        if proposal.exact.replace(prose).is_none() {
            std::mem::swap(&mut self.text, &mut proposal.beneath);
        }
        self.text.renew(Landing::Top);
    }

    pub(super) fn refold(&mut self) -> bool {
        let Some(proposal) = self.proposal.as_deref_mut() else { return false };
        let folded = proposal.exact.take().is_some();
        if folded {
            std::mem::swap(&mut self.text, &mut proposal.beneath);
        }
        folded
    }
}

impl State {
    pub(crate) fn walkthroughs(&self) -> bool {
        self.walkthroughs
    }

    pub(crate) fn rehearse(&mut self, courier: Arc<dyn Courier>, limits: Limits) {
        (self.walkthroughs, self.rehearsed, self.courier, self.limits) = (true, true, Some(courier), limits);
    }

    pub(crate) fn offer(&mut self) {
        (self.walkthroughs, self.rehearsed, self.courier) = (true, false, None);
    }

    pub(crate) fn wants_connection(&self) -> bool {
        self.walkthroughs && !self.rehearsed
    }

    pub(crate) fn connect(&mut self, courier: Arc<dyn Courier>) {
        if self.wants_connection() {
            self.courier = Some(courier);
        }
    }

    pub(crate) fn proposing(&self) -> bool {
        self.open.as_ref().is_some_and(|open| open.proposing().is_some())
    }

    pub(crate) fn sending(&self) -> Option<Sending> {
        Some(self.open.as_ref()?.proposal.as_ref()?.sending)
    }

    pub(super) fn proposed(&self) -> bool {
        let proposal = self.open.as_ref().and_then(Open::proposing);
        proposal.is_none_or(|proposal| !proposal.reading && !matches!(proposal.sending, Sending::Checking | Sending::Going))
    }

    pub(crate) fn preview(&self) -> Option<Preview<'_>> {
        self.open.as_ref()?.proposing().map(Preview)
    }

    fn account(&self) -> Payer {
        let Some(courier) = &self.courier else { return Err(NOBODY.to_owned()) };
        courier.account().ok_or_else(|| courier.lacking())
    }
}

pub(crate) struct Preview<'a>(&'a Proposal);

impl Preview<'_> {
    pub(crate) fn exact(&self) -> Option<&str> {
        self.0.exact.as_ref().map(|prose| &*prose.source)
    }

    pub(crate) fn told(&self) -> Option<&str> {
        self.0.told.as_deref()
    }

    pub(crate) fn account(&self) -> Option<&Account> {
        self.0.account.as_ref()
    }

    pub(crate) fn lacking(&self) -> &str {
        &self.0.lacking
    }

    pub(crate) fn sending(&self) -> Sending {
        self.0.sending
    }

    pub(crate) fn format(&self) -> Format {
        self.0.format
    }

    pub(crate) fn tally(&self) -> Tally {
        self.0.tally
    }

    pub(crate) fn ready(&self) -> bool {
        self.0.ready()
    }

    pub(crate) fn refusal(&self) -> Option<&Refusal> {
        self.0.refusal.as_ref()
    }

    pub(crate) fn refused(&self) -> Option<&Refused> {
        self.0.refused.as_ref()
    }

    pub(crate) fn material(&self) -> Option<&Material> {
        self.0.material.as_ref()
    }

    pub(crate) fn seen(&self) -> Option<(Range<usize>, usize)> {
        let count = proposal_page::rows(self.0.material.as_ref()?).len();
        Some((proposal_page::visible(self.0, count), count))
    }

    pub(crate) fn focused(&self, window: &Window) -> Option<(usize, bool)> {
        proposal_page::focused(self.0, window).map(|row| (row, proposal_page::in_view(self.0, row)))
    }

    pub(crate) fn includes(&self, key: &Key) -> bool {
        self.0.included.contains(key)
    }
}

pub(super) fn hide(ui: &mut Ui) {
    let Some(open) = ui.reader.open.as_mut() else { return };
    open.refold();
    if let Some(proposal) = open.proposal.as_deref_mut().filter(|proposal| proposal.shown) {
        proposal.shown = false;
        if !proposal.locked() {
            (proposal.ticket, proposal.sending) = (ticket(), Sending::Waiting);
            if proposal.reading {
                (proposal.reading, proposal.brush) = (false, Brush::default());
            }
        }
    }
}

pub(super) fn offered(open: &Open) -> Option<&'static str> {
    if open.problem.is_some() || open.resolved.is_none() {
        return Some("The commits are not listed yet");
    }
    open.resolved.as_ref().is_some_and(|found| found.commits.is_empty()).then_some("There are no commits to write about")
}

pub(super) fn show(tab: &mut Tab, cx: &mut Context<Tab>) {
    if !tab.ui.reader.walkthroughs() {
        return;
    }
    progress::remember(tab, cx);
    crate::openai::attach(tab, cx);
    let format = settings(cx).walkthrough;
    let reader = &mut tab.ui.reader;
    let (account, limits, rehearsed) = (reader.account(), reader.limits.clone(), reader.rehearsed);
    (reader.quiet, reader.contents, reader.looking) = (false, false, false);
    reader.picker.close();
    let Some(open) = reader.open.as_mut().filter(|open| offered(open).is_none()) else { return };
    let Some(resolved) = open.resolved.clone() else { return };
    open.refold();
    open.trail.retain(|stop| !matches!(stop, Stop::Proposal(_)));
    let proposal = open.proposal.get_or_insert_with(|| Box::new(Proposal::new(resolved.clone())));
    proposal.shown = true;
    if proposal.locked() {
        return;
    }
    proposal.charge(account);
    (proposal.format, proposal.rehearsed) = (format, rehearsed);
    if proposal.resolved == resolved && proposal.material.is_some() {
        proposal.reconsider(&open.scope, &limits);
    } else {
        proposal.told = proposal.recall(None, &limits);
        gather(tab, resolved, cx);
    }
}

fn gather(tab: &mut Tab, resolved: Resolved, cx: &mut Context<Tab>) {
    let Some(repo) = tab.repo.clone() else { return };
    let (epoch, limits) = (tab.epoch, tab.ui.reader.limits.clone());
    let Some(open) = tab.ui.reader.open.as_mut() else { return };
    open.refold();
    let scope = open.scope.clone();
    let Some(proposal) = open.proposal.as_deref_mut() else { return };
    (proposal.brush, proposal.ticket, proposal.reading) = (Brush::default(), ticket(), true);
    (proposal.material, proposal.refused, proposal.sending) = (None, None, Sending::Waiting);
    proposal.resolved = resolved.clone();
    let (local, held) = (Local::of(&repo).stopped_by(proposal.brush.0.clone()), proposal.ticket);
    Tab::work(
        cx,
        move || Material::read(&local, &scope, &resolved, &limits),
        move |tab, read, cx| {
            let Some(proposal) = standing(tab, epoch, held) else { return };
            proposal.reading = false;
            match read {
                Ok(material) => {
                    let stops = proposal_page::stops(&material);
                    proposal.stops.resize_with(stops.max(proposal.stops.len()), || std::array::from_fn(|_| cx.focus_handle().tab_stop(true)));
                    proposal.material = Some(material);
                }
                Err(refused) => proposal.refused = Some(refused),
            }
            let limits = tab.ui.reader.limits.clone();
            if let Some(proposal) = standing(tab, epoch, held) {
                proposal.settle(&limits);
            }
            cx.notify();
        },
    );
}

fn standing(tab: &mut Tab, epoch: u64, held: u64) -> Option<&mut Proposal> {
    let same = tab.epoch == epoch;
    tab.ui.reader.open.as_mut()?.proposal.as_deref_mut().filter(|proposal| same && proposal.ticket == held)
}

pub(super) fn reread(tab: &mut Tab, cx: &mut Context<Tab>) {
    let Some(open) = tab.ui.reader.open.as_ref().filter(|open| open.proposing().is_some()) else { return };
    if open.problem.is_some() {
        hide(&mut tab.ui);
        return;
    }
    let Some(resolved) = open.resolved.clone() else { return };
    let Some(proposal) = open.proposing().filter(|proposal| proposal.resolved != resolved) else { return };
    match proposal.sending {
        Sending::Going => {}
        Sending::Sent | Sending::Failed => {
            let told = since(proposal.gone.as_ref().and_then(|gone| gone.error.as_deref()));
            gather(tab, resolved, cx);
            if let Some(proposal) = tab.ui.reader.open.as_mut().and_then(|open| open.proposal.as_deref_mut()) {
                proposal.told = Some(told);
            }
        }
        Sending::Waiting | Sending::Checking => moved(tab, resolved, cx),
    }
}

fn moved(tab: &mut Tab, resolved: Resolved, cx: &mut Context<Tab>) {
    gather(tab, resolved, cx);
    tell(tab, Changed::Scope);
}

fn tell(tab: &mut Tab, changed: Changed) {
    if let Some(proposal) = tab.ui.reader.open.as_mut().and_then(|open| open.proposal.as_deref_mut()) {
        proposal.told = Some(format!("{}. {AGAIN}", changed.text()));
    }
}

fn generate(tab: &mut Tab, cx: &mut Context<Tab>) {
    let Some(repo) = tab.repo.clone() else { return };
    let (epoch, limits, suggested) = (tab.epoch, tab.ui.reader.limits.clone(), suggested(tab));
    let Some(open) = tab.ui.reader.open.as_mut() else { return };
    let Some(request) = open.proposing().filter(|proposal| proposal.ready()).and_then(|proposal| proposal.request(&open.scope, &limits)) else { return };
    let scope = open.scope.clone();
    let Some(proposal) = open.proposal.as_deref_mut() else { return };
    (proposal.sending, proposal.ticket, proposal.told) = (Sending::Checking, ticket(), None);
    let (local, held) = (Local::of(&repo), proposal.ticket);
    let courier = tab.ui.reader.courier.clone();
    Tab::work(
        cx,
        move || {
            if let Some(courier) = courier {
                courier.look_again();
            }
            local.resolve(&scope, suggested.as_deref()).map(|found| (found, suggested))
        },
        move |tab, found, cx| {
            if standing(tab, epoch, held).is_none() {
                return;
            }
            match found {
                Ok((now, hinted)) if hinted == self::suggested(tab) => checked(tab, request, now, cx),
                Ok(_) => {
                    tell(tab, Changed::Scope);
                    rest(tab);
                    state::load(tab, cx);
                }
                Err(problem) => {
                    if let Some(proposal) = standing(tab, epoch, held) {
                        proposal.told = Some(format!("{} {AGAIN}", problem.text()));
                    }
                    rest(tab);
                    state::load(tab, cx);
                }
            }
            cx.notify();
        },
    );
}

fn suggested(tab: &Tab) -> Option<std::ffi::OsString> {
    tab.ui.reader.scope()?.suggestion(Known::of(&tab.ui))
}

fn rest(tab: &mut Tab) {
    if let Some(proposal) = tab.ui.reader.open.as_mut().and_then(|open| open.proposal.as_deref_mut()) {
        proposal.sending = Sending::Waiting;
    }
}

fn checked(tab: &mut Tab, approved: Request, now: Resolved, cx: &mut Context<Tab>) {
    let (account, limits) = (tab.ui.reader.account(), tab.ui.reader.limits.clone());
    let Some(open) = tab.ui.reader.open.as_ref() else { return };
    let Some(proposal) = open.proposal.as_deref() else { return };
    let changed = match (account.as_ref().ok(), proposal.outgoing(&limits)) {
        (Some(account), Some(outgoing)) => approved.identity.changed(&Identity::new(&open.scope, &now, account, &outgoing)),
        _ => Some(Changed::Account),
    };
    match changed {
        None => send(tab, approved, cx),
        Some(Changed::Scope) => {
            moved(tab, now, cx);
            state::load(tab, cx);
        }
        Some(changed) => {
            if let Some(Open { proposal: Some(proposal), scope, .. }) = tab.ui.reader.open.as_mut() {
                proposal.charge(account);
                proposal.reconsider(scope, &limits);
            }
            tell(tab, changed);
        }
    }
}

fn send(tab: &mut Tab, request: Request, cx: &mut Context<Tab>) {
    let epoch = tab.epoch;
    let Some(courier) = tab.ui.reader.courier.clone() else { return };
    let Some(repo) = tab.repo.clone() else { return };
    let Some(proposal) = tab.ui.reader.open.as_mut().and_then(|open| open.proposal.as_deref_mut()) else { return };
    (proposal.sending, proposal.ticket) = (Sending::Going, ticket());
    let held = proposal.ticket;
    Tab::work(
        cx,
        move || {
            let read = |text: String| Walkthrough::read(&Local::of(&repo), &text, &request, &AtomicBool::new(false)).map_err(Fault::text);
            let answer = courier.send(&request).and_then(|answer| answer.map(read).transpose());
            (answer, request.identity)
        },
        move |tab, (answer, identity), cx| {
            crate::openai::settled(tab, cx);
            let Some(proposal) = standing(tab, epoch, held) else { return };
            let (told, error) = match answer {
                Ok(told) => (told, None),
                Err(error) => (None, Some(error)),
            };
            proposal.sending = if error.is_some() { Sending::Failed } else { Sending::Sent };
            proposal.told = error.clone();
            proposal.gone = Some(Gone { identity, error, heard: proposal.shown });
            match told {
                Some(told) => telling::arrive(tab, told, cx),
                None => reread(tab, cx),
            }
            cx.notify();
        },
    );
}

pub(crate) fn account_changed(tab: &mut Tab) {
    let reader = &mut tab.ui.reader;
    if !reader.wants_connection() {
        return;
    }
    let (payer, limits) = (reader.account(), reader.limits.clone());
    let Some(open) = reader.open.as_mut() else { return };
    let Some(proposal) = open.proposal.as_deref_mut().filter(|proposal| proposal.shown && !proposal.locked()) else { return };
    let before = proposal.account.clone();
    proposal.charge(payer);
    if proposal.account == before {
        return;
    }
    let failed = if proposal.sending == Sending::Failed { proposal.told.clone() } else { None };
    if proposal.material.is_none() {
        return;
    }
    proposal.reconsider(&open.scope, &limits);
    if failed.is_some() {
        (proposal.sending, proposal.told) = (Sending::Failed, failed);
    } else if before.is_some() {
        tell(tab, Changed::Account);
    }
}

fn look(tab: &mut Tab, key: &Key, window: &mut Window, cx: &mut Context<Tab>) {
    let reader = &mut tab.ui.reader;
    let Some(open) = reader.open.as_ref().filter(|open| open.listed(&key.at())) else { return };
    let height = open.text.sight.height;
    let part = open.proposing().and_then(|proposal| proposal.material.as_ref()?.part(key));
    let place = part.and_then(|part| part.findings.iter().find_map(|found| if let Spot::Line(place) = found.spot { Some(place) } else { None }));
    let landing = match key {
        Key::Message(_) => Landing::Top,
        Key::File { .. } => place.map_or(Landing::First, |place| Landing::at(place, height / 3.)),
    };
    let (file, view) = match key {
        Key::Message(_) => (None, View::File),
        Key::File { path, .. } => (Some(path.clone()), if part.is_some() { View::Diff } else { View::File }),
    };
    hide(&mut tab.ui);
    let stop = trail::here(&mut tab.ui.reader);
    let Some(open) = tab.ui.reader.open.as_mut() else { return };
    match &stop {
        Some(Stop::Chapter { aim, .. }) => open.chapters.aim = Some(*aim),
        Some(Stop::Walkthrough { aim, .. }) => open.chapters.told = Some(*aim),
        _ => {}
    }
    open.push(Stop::Proposal(stop.map(Box::new)));
    let aim: Aim = landing.into();
    trail::restore(tab, Kept { at: key.at(), file, guest: None, view, plain: false, aim, list: List::Text, returning: None }, cx);
    view::focus(&tab.ui, window);
}

pub(super) fn dispatch(tab: &mut Tab, step: Step, window: &mut Window, cx: &mut Context<Tab>) {
    if let Step::Open = step {
        show(tab, cx);
        return view::focus(&tab.ui, window);
    }
    let limits = tab.ui.reader.limits.clone();
    let Some(open) = tab.ui.reader.open.as_mut().filter(|open| open.proposing().is_some()) else { return };
    let Open { proposal: Some(proposal), scope, .. } = open else { return };
    match step {
        Step::Open => {}
        Step::Include(..) | Step::IncludeAll(_) | Step::Write(_) | Step::Again if proposal.locked() => {}
        Step::Leave => {
            hide(&mut tab.ui);
            view::focus(&tab.ui, window);
        }
        Step::Exact(true) if proposal.readable() => {
            if let Some(outgoing) = proposal.outgoing(&limits) {
                open.unfold(written(&outgoing));
            }
            view::focus(&tab.ui, window);
        }
        Step::Exact(_) => {
            open.refold();
            view::focus(&tab.ui, window);
        }
        Step::Include(key, on) => {
            proposal.tick(&key, on);
            proposal.reconsider(scope, &limits);
        }
        Step::IncludeAll(on) => {
            let parts = proposal.material.as_ref().map_or(&[][..], |material| material.parts.as_slice());
            let keys: Vec<Key> = parts.iter().filter(|part| !on || part.findings.is_empty()).map(|part| part.key.clone()).collect();
            keys.iter().for_each(|key| proposal.tick(key, on));
            proposal.reconsider(scope, &limits);
        }
        Step::Write(format) => {
            proposal.format = format;
            proposal.reconsider(scope, &limits);
            if settings(cx).walkthrough != format {
                Settings::update(cx, |settings| settings.walkthrough = format);
            }
            if open.refold() {
                view::focus(&tab.ui, window);
            }
        }
        Step::Look(key) => look(tab, &key, window, cx),
        Step::Copy => {
            if let Some(outgoing) = proposal.outgoing(&limits).filter(|_| proposal.readable()) {
                view::copy(outgoing.whole(), cx);
                tab.ui.notices.show(Notice::copied("the request"));
            }
        }
        Step::Again => {
            let resolved = proposal.resolved.clone();
            gather(tab, resolved, cx);
        }
        Step::Generate => generate(tab, cx),
    }
}

pub(super) fn back(tab: &mut Tab, window: &mut Window) -> bool {
    let Some(open) = tab.ui.reader.open.as_mut().filter(|open| open.proposing().is_some()) else { return false };
    if !open.refold() {
        hide(&mut tab.ui);
    }
    view::focus(&tab.ui, window);
    true
}

pub(super) fn key(open: &mut Open, action: Keyed) {
    let Some(proposal) = open.proposal.as_deref() else { return };
    if proposal.exact.is_some() {
        return steer::scroll(open, action);
    }
    let (scroll, most) = (&proposal.scroll, f32::from(proposal.scroll.max_offset().height));
    let (top, height) = (-f32::from(scroll.offset().y), f32::from(scroll.bounds().size.height));
    let wanted = match action {
        Keyed::Step(by) => top + by as f32 * 48.,
        Keyed::Page(by) => top + by as f32 * height * 0.9,
        Keyed::Home | Keyed::First => 0.,
        Keyed::End | Keyed::Last => most,
        _ => return,
    };
    scroll.set_offset(point(Pixels::ZERO, Pixels::from(-wanted.clamp(0., most))));
}
