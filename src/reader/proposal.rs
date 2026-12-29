use super::{
    Local, Resolved, Scope,
    away,
    approval::{Roll, broken_off},
    article::{Article, Block, Kind, Words},
    brief::Format,
    courier::{Account, Courier, Flight, Help, Leash, Model, Offer, Order, Stage, Told, Way},
    errand::{self, Errand, Plan},
    limits::{LIMITS, Limits},
    material::{Key, Material, Part, Refused, Spot},
    pieces::Prose,
    progress, proposal_page,
    request::{Changed, Identity, Outgoing, Refusal, Request, Tally, refused},
    shelf::{Keeping, Shelf},
    state::{self, Brush, List, Open, State},
    steer::{self, Landing, Reading},
    telling,
    trail::{self, Aim, Kept, Stop},
    View,
    walkthrough::Walkthrough,
};
use crate::{
    Tab,
    navigate::Action as Keyed,
    notice::Notice,
    pull_request::Known,
    settings::{Settings, settings},
    theme::ROW,
    view::{self, Tone, Ui},
};
use gpui::{Context, Window};
use std::{
    collections::{BTreeSet, HashMap, HashSet},
    ops::Range,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};

const AGAIN: &str = "Nothing was sent. Check the preview, then choose Generate walkthrough again.";
const AFTER: &str = "The commits being read changed after the request was sent. The preview below is of the commits as they are now.";
pub(super) const LEAVE: &str = "Close the preview of the request first";
pub(super) const CANCELLED: &str = "You cancelled the walkthrough.";
const NOBODY: &str = "No account is connected.";
const STARTED: &str = "The walkthrough could not be written, because FastKraken could not finish its own work on it. Try again.";
const LASTING: Duration = Duration::from_secs(12);
const BEAT: Duration = Duration::from_millis(500);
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
    By(Way),
    Look(Key),
    Copy,
    Again,
    Generate,
    Cancel,
    Models(bool),
    AllModels,
    Model(Model),
    FindModels,
    CopyAnswer,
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

enum Approved {
    Request(Request),
    Errand(Errand),
}

impl Approved {
    fn identity(&self) -> &Identity {
        match self {
            Self::Request(request) => &request.identity,
            Self::Errand(errand) => &errand.identity,
        }
    }
}

struct Gone {
    identity: Identity,
    error: Option<Told>,
    heard: bool,
}

pub(super) struct Proposal {
    pub(super) shown: bool,
    pub(super) exact: Option<Prose>,
    pub(super) beneath: Reading,
    pub(super) reading: bool,
    pub(super) way: Way,
    pub(super) plan: Option<Plan>,
    pub(super) material: Option<Arc<Material>>,
    pub(super) refused: Option<Refused>,
    pub(super) account: Option<Account>,
    pub(super) lacking: String,
    pub(super) rehearsed: bool,
    pub(super) format: Format,
    pub(super) included: BTreeSet<Key>,
    pub(super) tally: Tally,
    pub(super) refusal: Option<Refusal>,
    pub(super) told: Option<Told>,
    pub(super) offer: Offer,
    pub(super) asking: bool,
    pub(super) picking: bool,
    pub(super) wide: bool,
    unlisted: bool,
    pub(super) sending: Sending,
    pub(super) roll: Roll<2>,
    leash: Option<Leash>,
    gone: Option<Gone>,
    resolved: Resolved,
    off: HashSet<Key>,
    on: HashMap<Key, u64>,
    ticket: u64,
    brush: Brush,
}

fn since(error: Option<&Told>) -> Told {
    error.map_or_else(|| AFTER.to_owned().into(), |error| error.and(AFTER))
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
            way: Way::default(),
            plan: None,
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
            offer: Offer::default(),
            asking: false,
            picking: false,
            wide: false,
            unlisted: false,
            sending: Sending::Waiting,
            roll: Roll::new(ROW),
            leash: None,
            gone: None,
            resolved,
            off: HashSet::new(),
            on: HashMap::new(),
            ticket: ticket(),
            brush: Brush::default(),
        }
    }

    fn ticked(&self, part: &Part) -> bool {
        let kept = self.way == Way::Request && self.off.contains(&part.key);
        !kept && (part.findings.is_empty() || self.on.get(&part.key) == Some(&part.print))
    }

    pub(super) fn settle(&mut self, limits: &Limits) {
        let Some(material) = &self.material else { return };
        self.included = material.parts.iter().filter(|part| self.ticked(part)).map(|part| part.key.clone()).collect();
        self.tally = Tally::of(material, &self.included, self.format, limits);
        self.plan = (self.way == Way::Agents).then(|| errand::plan(material, &self.included, self.account.as_ref().and_then(|account| account.room)));
        self.refusal = refused(material, &self.included, &self.tally, self.account.as_ref(), limits);
    }

    fn say(&mut self, told: impl Into<Told>) {
        self.told = Some(told.into());
        self.roll.to_top();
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

    pub(super) fn flight(&self) -> Option<&Flight> {
        self.leash.as_ref().filter(|_| self.locked()).map(Leash::flight)
    }

    pub(super) fn break_off(&mut self, why: &str) -> Option<String> {
        let stage = self.flight()?.stage();
        let account = self.account.as_ref().map_or("The service", |account| account.service.as_str());
        let text = broken_off(why, stage, account);
        (self.leash, self.ticket, self.sending) = (None, ticket(), Sending::Failed);
        if let Some(gone) = &mut self.gone {
            (gone.error, gone.heard) = (Some(text.clone().into()), true);
        }
        self.say(text.clone());
        Some(text)
    }

    pub(super) fn covers(&self) -> &str {
        &self.resolved.title
    }

    pub(super) fn ticket(&self) -> u64 {
        self.ticket
    }

    pub(super) fn covered_up(mut self: Box<Self>) -> Box<Self> {
        (self.shown, self.picking, self.wide) = (false, false, false);
        self
    }

    pub(super) fn finish(&mut self, error: Option<&Told>, shown: bool) {
        self.leash = None;
        self.sending = if error.is_some() { Sending::Failed } else { Sending::Sent };
        if let Some(error) = error {
            self.say(error.clone());
        }
        if let Some(gone) = &mut self.gone {
            (gone.error, gone.heard) = (error.cloned(), shown);
        }
    }

    pub(super) fn deserted(&self, reader: &State) -> bool {
        let Some(flight) = self.flight() else { return false };
        let stands = self.account.as_ref().is_some_and(|approved| reader.writer_by(self.way).is_some_and(|writer| writer.stands_by(approved)));
        !matches!(flight.stage(), Stage::Checking | Stage::Landed) && !stands
    }

    fn recall(&mut self, scope: Option<&Scope>, limits: &Limits) -> Option<Told> {
        self.gone.as_ref()?;
        let now = scope.filter(|_| self.refusal.is_none()).and_then(|scope| self.identity(scope, &self.resolved, self.account.as_ref()?, limits));
        let gone = self.gone.as_mut()?;
        let fresh = !std::mem::replace(&mut gone.heard, true);
        let again = now.is_some_and(|now| gone.identity.changed(&now).is_none());
        let to = gone.identity.account().shown();
        match &gone.error {
            Some(error) if again => Some(error.clone()),
            None if again => Some(format!("This was already sent to {to}. Generate walkthrough sends it again.").into()),
            _ if !fresh => None,
            error if scope.is_none() => Some(since(error.as_ref())),
            Some(error) => Some(error.clone()),
            None => Some(format!("The last request was sent to {to}.").into()),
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
        self.way == Way::Request && !self.reading && self.material.is_some() && !matches!(self.refusal, Some(Refusal::Large { .. }))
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

    fn identity(&self, scope: &Scope, resolved: &Resolved, account: &Account, limits: &Limits) -> Option<Identity> {
        match self.way {
            Way::Agents => Some(Identity::of(scope, resolved, account, self.format, &self.included, self.material.as_ref()?)),
            Way::Request => Some(Identity::new(scope, resolved, account, &self.outgoing(limits)?)),
        }
    }

    fn approved(&self, scope: &Scope, limits: &Limits) -> Option<Approved> {
        if self.way == Way::Request {
            return self.request(scope, limits).map(Approved::Request);
        }
        let identity = self.identity(scope, &self.resolved, self.account.as_ref()?, limits)?;
        Some(Approved::Errand(Errand { identity, material: self.material.clone()?, included: self.included.clone(), limits: limits.clone() }))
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

    pub(super) fn adrift(&self) -> bool {
        self.problem.is_some() || self.resolved.as_ref().is_none_or(|found| found.commits.is_empty())
    }

    pub(super) fn outlives(&self) -> bool {
        self.telling().is_some() || self.proposing().is_some_and(Proposal::locked)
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
    pub(crate) fn rehearse(&mut self, courier: Arc<dyn Courier>, limits: Limits) {
        (self.rehearsed, self.courier, self.limits, self.way) = (true, Some(courier), limits, Way::Request);
    }

    pub(crate) fn unrehearse(&mut self) {
        (self.rehearsed, self.courier, self.limits, self.crew) = (false, None, LIMITS, None);
    }

    pub(crate) fn drafted(&self) -> Option<Request> {
        let open = self.open.as_ref()?;
        open.proposing().filter(|proposal| proposal.ready())?.request(&open.scope, &self.bounds())
    }

    fn writer(&self) -> Option<&Arc<dyn Courier>> {
        self.writer_by(self.way)
    }

    fn writer_by(&self, way: Way) -> Option<&Arc<dyn Courier>> {
        match way {
            Way::Agents => self.crew.as_ref(),
            Way::Request => self.courier.as_ref(),
        }
    }

    pub(crate) fn bounds(&self) -> Limits {
        match self.way {
            Way::Agents => self.limits.lifted(),
            Way::Request => self.limits.clone(),
        }
    }

    pub(crate) fn limits(&self) -> &Limits {
        &self.limits
    }

    pub(crate) fn courier(&self) -> Option<Arc<dyn Courier>> {
        self.courier.clone()
    }

    pub(crate) fn wants_connection(&self) -> bool {
        !self.rehearsed
    }

    pub(crate) fn connect(&mut self, courier: Arc<dyn Courier>) {
        if self.wants_connection() {
            self.courier = Some(courier);
        }
    }

    pub(crate) fn hire(&mut self, crew: Arc<dyn Courier>) {
        if self.wants_connection() {
            self.crew = Some(crew);
        }
    }

    pub(crate) fn writing(&self) -> bool {
        self.sending() == Some(Sending::Going)
    }

    fn offer(&self) -> Offer {
        self.writer().map(|courier| courier.offer()).unwrap_or_default()
    }

    pub(crate) fn proposing(&self) -> bool {
        self.open.as_ref().is_some_and(|open| open.proposing().is_some())
    }

    pub(crate) fn sending(&self) -> Option<Sending> {
        Some(self.open.as_ref()?.proposal.as_ref()?.sending)
    }

    pub(super) fn proposed(&self) -> bool {
        let proposal = self.open.as_ref().and_then(Open::proposing);
        proposal.is_none_or(|proposal| !proposal.reading && !proposal.asking && !matches!(proposal.sending, Sending::Checking | Sending::Going))
    }

    pub(crate) fn preview(&self) -> Option<Preview<'_>> {
        self.open.as_ref()?.proposing().map(Preview)
    }

    fn account(&self) -> Payer {
        let Some(courier) = self.writer() else { return Err(NOBODY.to_owned()) };
        courier.account().ok_or_else(|| courier.lacking())
    }
}

pub(crate) struct Preview<'a>(&'a Proposal);

impl Preview<'_> {
    pub(crate) fn exact(&self) -> Option<&str> {
        self.0.exact.as_ref().map(|prose| &*prose.source)
    }

    pub(crate) fn told(&self) -> Option<&str> {
        self.0.told.as_ref().map(|told| told.text.as_str())
    }

    pub(crate) fn help(&self) -> Option<Help> {
        self.0.told.as_ref()?.help
    }

    pub(crate) fn answer(&self) -> Option<&str> {
        self.0.told.as_ref()?.answer.as_deref()
    }

    pub(crate) fn scrolled(&self) -> (f32, f32) {
        self.0.roll.scrolled()
    }

    pub(crate) fn standing(&self, limits: &Limits) -> String {
        proposal_page::standing(self.0, limits)
    }

    pub(crate) fn stage(&self) -> Option<Stage> {
        self.0.flight().map(Flight::stage)
    }

    pub(crate) fn offer(&self) -> &Offer {
        &self.0.offer
    }

    pub(crate) fn asking(&self) -> bool {
        self.0.asking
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

    pub(crate) fn way(&self) -> Way {
        self.0.way
    }

    pub(crate) fn plan(&self) -> Option<Plan> {
        self.0.plan
    }

    pub(crate) fn steps(&self) -> Vec<String> {
        proposal_page::steps(self.0).into_iter().map(|(_, text)| text).collect()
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
        self.0.material.as_deref()
    }

    pub(crate) fn seen(&self) -> Option<(Range<usize>, usize)> {
        let count = proposal_page::rows(self.0.material.as_ref()?, self.0.way).len();
        Some((self.0.roll.visible(count), count))
    }

    pub(crate) fn focused(&self, window: &Window) -> Option<(usize, bool)> {
        self.0.roll.focused(window).map(|row| (row, self.0.roll.in_view(row)))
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
    if open.proposal.as_deref().is_some_and(Proposal::locked) {
        return None;
    }
    if open.problem.is_some() || open.resolved.is_none() {
        return Some("The commits are not listed yet");
    }
    open.resolved.as_ref().is_some_and(|found| found.commits.is_empty()).then_some("There are no commits to write about")
}

pub(super) fn cancelled(text: String) -> Notice {
    Notice::new(Tone::Info, "The walkthrough was cancelled", text).lasting(LASTING)
}

pub(super) fn abandon(tab: &mut Tab, why: &str) {
    let Some(open) = tab.ui.reader.open.as_mut() else { return };
    let adrift = open.adrift();
    let Some(proposal) = open.proposal.as_deref_mut() else { return };
    let shown = proposal.shown && !adrift;
    if let Some(text) = proposal.break_off(why).filter(|_| !shown) {
        tab.ui.notices.show(cancelled(text));
    }
    if adrift {
        hide(&mut tab.ui);
    }
}

pub(super) fn cancel(tab: &mut Tab, cx: &mut Context<Tab>) {
    abandon(tab, CANCELLED);
    reread(tab, cx);
}

pub(super) fn show(tab: &mut Tab, cx: &mut Context<Tab>) {
    progress::remember(tab, cx);
    crate::openai::attach(tab, cx);
    crate::pi::attach(tab, cx);
    let chosen = settings(cx);
    let reader = &mut tab.ui.reader;
    reader.limits.files = chosen.walkthrough_files();
    if !reader.writing() && !reader.rehearsed {
        reader.way = chosen.walkthrough_way.unwrap_or_else(|| if crate::pi::on_this_mac() { Way::Agents } else { Way::Request });
    }
    let (account, offer, limits, rehearsed, way) = (reader.account(), reader.offer(), reader.bounds(), reader.rehearsed, reader.way);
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
    (proposal.format, proposal.rehearsed, proposal.offer, proposal.unlisted) = (chosen.walkthrough, rehearsed, offer, false);
    (proposal.picking, proposal.wide) = (false, false);
    let same = std::mem::replace(&mut proposal.way, way) == way && proposal.resolved == resolved;
    if same && proposal.material.as_ref().is_some_and(|material| material.file_count() <= limits.files) {
        proposal.reconsider(&open.scope, &limits);
    } else {
        proposal.told = proposal.recall(None, &limits);
        gather(tab, resolved, cx);
    }
    find_models(tab, cx);
}

fn find_models(tab: &mut Tab, cx: &mut Context<Tab>) {
    let Some(courier) = tab.ui.reader.writer().cloned() else { return };
    let Some(proposal) = tab.ui.reader.open.as_mut().and_then(|open| open.proposal.as_deref_mut()).filter(|proposal| proposal.shown) else { return };
    let (way, asked) = (proposal.way, proposal.account.clone());
    if proposal.asking || !proposal.offer.stale || (asked.is_none() && way == Way::Request) {
        return;
    }
    proposal.asking = true;
    Tab::work(
        cx,
        move || courier.find_models(),
        move |tab, found, cx| {
            account_changed(tab, cx);
            crate::openai::settled(tab, cx);
            cx.notify();
            let Some(proposal) = tab.ui.reader.open.as_mut().and_then(|open| open.proposal.as_deref_mut()) else { return };
            proposal.asking = false;
            let another = proposal.account.as_ref().zip(asked.as_ref()).is_some_and(|(now, asked)| !now.pays_like(asked));
            if another || proposal.way != way {
                return find_models(tab, cx);
            }
            proposal.unlisted = found.is_err();
            if let Err(told) = found
                && !proposal.locked()
                && proposal.account.as_ref().is_none_or(|account| account.model.is_none())
            {
                proposal.told = Some(told);
            }
        },
    );
}

fn gather(tab: &mut Tab, resolved: Resolved, cx: &mut Context<Tab>) {
    let Some(repo) = tab.repo.clone() else { return };
    let (epoch, limits) = (tab.epoch, tab.ui.reader.bounds());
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
                    proposal.roll.hold(proposal_page::rows(&material, proposal.way).len(), cx);
                    proposal.material = Some(Arc::new(material));
                }
                Err(refused) => proposal.refused = Some(refused),
            }
            let limits = tab.ui.reader.bounds();
            if let Some(proposal) = standing(tab, epoch, held) {
                proposal.settle(&limits);
            }
            cx.notify();
        },
    );
}

fn standing(tab: &mut Tab, epoch: u64, held: u64) -> Option<&mut Proposal> {
    let same = tab.epoch == epoch;
    let State { open, away, .. } = &mut tab.ui.reader;
    let here = open.as_mut().and_then(|open| open.proposal.as_deref_mut());
    here.into_iter().chain(away.iter_mut().filter_map(away::Away::proposal)).find(|proposal| same && proposal.ticket == held)
}

pub(crate) fn file_limit_changed(tab: &mut Tab, cx: &mut Context<Tab>) {
    let files = crate::settings::peek(cx, Settings::walkthrough_files);
    let reader = &mut tab.ui.reader;
    if reader.limits.files == files {
        return;
    }
    reader.limits.files = files;
    let Some(proposal) = reader.open.as_ref().and_then(Open::proposing).filter(|proposal| proposal.way == Way::Request) else { return };
    if proposal.reading {
        let resolved = proposal.resolved.clone();
        gather(tab, resolved, cx);
    } else {
        reread(tab, cx);
    }
    cx.notify();
}

pub(super) fn reread(tab: &mut Tab, cx: &mut Context<Tab>) {
    let Some(open) = tab.ui.reader.open.as_ref().filter(|open| open.proposing().is_some()) else { return };
    if open.adrift() {
        if !open.outlives() {
            hide(&mut tab.ui);
        }
        return;
    }
    let Some(resolved) = open.resolved.clone() else { return };
    let Some(proposal) = open.proposing() else { return };
    if proposal.resolved == resolved {
        let limit = tab.ui.reader.bounds().files;
        let allowed = matches!(proposal.refused, Some(Refused::Files(count)) if count <= limit);
        let over = proposal.material.as_ref().is_some_and(|material| material.file_count() > limit);
        if !proposal.locked() && (allowed || over) {
            gather(tab, resolved, cx);
        }
        return;
    }
    match proposal.sending {
        Sending::Going => {}
        Sending::Sent | Sending::Failed => {
            let told = since(proposal.gone.as_ref().and_then(|gone| gone.error.as_ref()));
            gather(tab, resolved, cx);
            if let Some(proposal) = tab.ui.reader.open.as_mut().and_then(|open| open.proposal.as_deref_mut()) {
                proposal.say(told);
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
        proposal.say(format!("{}. {AGAIN}", changed.text()));
    }
}

fn generate(tab: &mut Tab, cx: &mut Context<Tab>) {
    let Some(repo) = tab.repo.clone() else { return };
    let (epoch, limits, suggested) = (tab.epoch, tab.ui.reader.bounds(), suggested(tab));
    let Some(open) = tab.ui.reader.open.as_mut() else { return };
    let Some(approved) = open.proposing().filter(|proposal| proposal.ready()).and_then(|proposal| proposal.approved(&open.scope, &limits)) else { return };
    open.refold();
    let scope = open.scope.clone();
    let Some(proposal) = open.proposal.as_deref_mut() else { return };
    (proposal.sending, proposal.ticket, proposal.told) = (Sending::Checking, ticket(), None);
    let (local, held) = (Local::of(&repo), proposal.ticket);
    let courier = tab.ui.reader.writer().cloned();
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
                Ok((now, hinted)) if hinted == self::suggested(tab) => checked(tab, approved, now, cx),
                Ok(_) => {
                    tell(tab, Changed::Scope);
                    rest(tab);
                    state::load(tab, cx);
                }
                Err(problem) => {
                    if let Some(proposal) = standing(tab, epoch, held) {
                        proposal.say(format!("{} {AGAIN}", problem.text()));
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

fn checked(tab: &mut Tab, approved: Approved, now: Resolved, cx: &mut Context<Tab>) {
    let (account, limits) = (tab.ui.reader.account(), tab.ui.reader.bounds());
    let Some(open) = tab.ui.reader.open.as_ref() else { return };
    let Some(proposal) = open.proposal.as_deref() else { return };
    let now_is = account.as_ref().ok().and_then(|account| proposal.identity(&open.scope, &now, account, &limits));
    let changed = now_is.map_or(Some(Changed::Account), |now| approved.identity().changed(&now));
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

fn send(tab: &mut Tab, approved: Approved, cx: &mut Context<Tab>) {
    let epoch = tab.epoch;
    let Some(courier) = tab.ui.reader.writer().cloned() else { return };
    let Some(repo) = tab.repo.clone() else { return };
    let keeper = Keeper { shelf: Shelf::of(cx), repository: repo.common_dir().to_owned(), scope: approved.identity().scope().clone() };
    let Some(open) = tab.ui.reader.open.as_mut() else { return };
    let Some(proposal) = open.proposal.as_deref_mut() else { return };
    let flight = Flight::new();
    (proposal.sending, proposal.ticket, proposal.told) = (Sending::Going, ticket(), None);
    proposal.leash = Some(flight.held());
    proposal.gone = Some(Gone { identity: approved.identity().clone(), error: None, heard: true });
    let held = proposal.ticket;
    Tab::work_apart(
        cx,
        move || {
            let told = match approved {
                Approved::Errand(errand) => errand.run(Local::of(&repo), &*courier, &flight).map(Some),
                Approved::Request(request) => {
                    let answer = courier.send(Order::Walkthrough(&request), &flight)?;
                    let read = |text: String| Walkthrough::read(&Local::of(&repo), &text, &request.basis(), flight.stop_sign()).map_err(|fault| fault.told(&text).traced(&flight));
                    answer.map(read).transpose()
                }
            }?;
            Ok(told.map(|told| if flight.stop_sign().load(Ordering::Relaxed) { told } else { keeper.keep(told) }))
        },
        move |tab, answer, cx| {
            landed(tab, epoch, held, answer.unwrap_or_else(|| Err(STARTED.to_owned().into())), cx);
            crate::openai::settled(tab, cx);
            cx.notify();
        },
    );
    cx.spawn(async move |tab, cx| {
        loop {
            cx.background_executor().timer(BEAT).await;
            let going = tab.update(cx, |tab, cx| {
                let going = standing(tab, epoch, held).is_some_and(|proposal| proposal.locked());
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

struct Keeper {
    shelf: Option<Shelf>,
    repository: PathBuf,
    scope: Scope,
}

impl Keeper {
    fn keep(&self, mut told: Walkthrough) -> Walkthrough {
        let millis = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |since| since.as_millis() as i64);
        let saved = self.shelf.as_ref().map(|shelf| shelf.save(&self.repository, &self.scope, &told, millis));
        told.kept = match saved {
            None => Keeping::Nowhere,
            Some(Ok(saved)) => Keeping::Here(saved.id),
            Some(Err(why)) => Keeping::Failed(why),
        };
        told
    }
}

fn unwanted(answer: Result<Option<Walkthrough>, Told>, cx: &mut Context<Tab>) {
    let (Ok(Some(Walkthrough { kept: Keeping::Here(id), .. })), Some(shelf)) = (answer, Shelf::of(cx)) else { return };
    Tab::work(cx, move || shelf.remove(&id), |_, _, _| {});
}

fn landed(tab: &mut Tab, epoch: u64, held: u64, answer: Result<Option<Walkthrough>, Told>, cx: &mut Context<Tab>) {
    if standing(tab, epoch, held).is_none() {
        return unwanted(answer, cx);
    }
    match &answer {
        Ok(Some(_)) => away::call(tab, Tone::Info, away::READY, cx),
        Ok(None) => {}
        Err(_) => away::call(tab, Tone::Error, away::UNWRITTEN, cx),
    }
    if tab.ui.reader.open.as_ref().and_then(|open| open.proposal.as_ref()).is_none_or(|proposal| proposal.ticket != held) {
        return away::landed(tab, held, answer, cx);
    }
    let adrift = tab.ui.reader.open.as_ref().is_some_and(Open::adrift);
    let Some(proposal) = standing(tab, epoch, held) else { return };
    let (told, error) = match answer {
        Ok(told) => (told, None),
        Err(error) => (None, Some(error)),
    };
    let shown = proposal.shown && !adrift;
    proposal.finish(error.as_ref(), shown);
    match (told, error) {
        (Some(told), _) => return telling::arrive(tab, told, cx),
        (None, Some(error)) if !shown => {
            let offer = view::Action::Reader(super::Action::Propose(Step::Open));
            let notice = Notice::new(Tone::Error, away::UNWRITTEN, error.text).sticky();
            tab.ui.notices.show(if adrift { notice } else { notice.offer("Back to the preview", offer) });
        }
        _ => {}
    }
    reread(tab, cx);
    let failed = |proposal: &&mut Proposal| proposal.way == Way::Agents && proposal.sending == Sending::Failed;
    if let Some(proposal) = tab.ui.reader.open.as_mut().and_then(|open| open.proposal.as_deref_mut()).filter(failed) {
        proposal.offer.stale = true;
        find_models(tab, cx);
    }
}

pub(crate) fn account_changed(tab: &mut Tab, cx: &mut Context<Tab>) {
    away::recheck(tab);
    let reader = &tab.ui.reader;
    let (payer, offer, limits) = (reader.account(), reader.offer(), reader.bounds());
    let Some(proposal) = reader.open.as_ref().and_then(|open| open.proposal.as_deref()) else { return };
    if proposal.locked() {
        if !proposal.deserted(reader) {
            return;
        }
        abandon(tab, away::LOST);
    }
    let Some(open) = tab.ui.reader.open.as_mut() else { return };
    let Some(proposal) = open.proposal.as_deref_mut().filter(|proposal| proposal.shown) else { return };
    let (before, stopped) = (proposal.account.clone(), proposal.told.clone());
    proposal.charge(payer);
    proposal.offer = offer;
    let fresh = match (&before, &proposal.account) {
        (Some(before), Some(now)) => !before.pays_like(now),
        (None, now) => now.is_some(),
        (Some(_), None) => false,
    };
    let unknown = proposal.account.as_ref().is_some_and(|account| account.model.is_none()) && !proposal.unlisted;
    if proposal.account != before && proposal.material.is_some() {
        let failed = proposal.sending == Sending::Failed;
        proposal.reconsider(&open.scope, &limits);
        let changed = match (&before, &proposal.account) {
            (Some(before), Some(now)) if before.pays_like(now) => (before.model.is_some() && now.model.is_some()).then_some(Changed::Model),
            (Some(_), _) => Some(Changed::Account),
            (None, _) => None,
        };
        if failed {
            (proposal.sending, proposal.told) = (Sending::Failed, stopped);
        } else if let Some(changed) = changed {
            tell(tab, changed);
        }
    }
    if fresh || unknown {
        find_models(tab, cx);
    }
}

fn pick(tab: &mut Tab, model: &Model, cx: &mut Context<Tab>) {
    let Some(courier) = tab.ui.reader.writer().cloned() else { return };
    let picked = courier.pick(model);
    let reader = &tab.ui.reader;
    let (payer, offer, limits) = (reader.account(), reader.offer(), reader.bounds());
    let Some(Open { proposal: Some(proposal), scope, .. }) = tab.ui.reader.open.as_mut() else { return };
    match picked {
        Ok(()) => {
            proposal.charge(payer);
            (proposal.offer, proposal.picking) = (offer, false);
            proposal.reconsider(scope, &limits);
        }
        Err(why) => proposal.say(why),
    }
    if proposal.way == Way::Agents && !proposal.rehearsed {
        Settings::update(cx, |settings| settings.walkthrough_model = Some(model.slug.clone()));
    }
    crate::openai::altered(cx);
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
    view::focus(&tab.ui, window, cx);
}

pub(super) fn dispatch(tab: &mut Tab, step: Step, window: &mut Window, cx: &mut Context<Tab>) {
    if let Step::Open = step {
        show(tab, cx);
        return view::focus(&tab.ui, window, cx);
    }
    if let Step::Cancel = step {
        cancel(tab, cx);
        return view::focus(&tab.ui, window, cx);
    }
    let limits = tab.ui.reader.bounds();
    let Some(open) = tab.ui.reader.open.as_mut().filter(|open| open.proposing().is_some()) else { return };
    let Open { proposal: Some(proposal), scope, .. } = open else { return };
    match step {
        Step::Open | Step::Cancel => {}
        Step::Include(..) | Step::IncludeAll(_) | Step::Write(_) | Step::By(_) | Step::Again | Step::Model(_) if proposal.locked() => {}
        Step::Leave => {
            hide(&mut tab.ui);
            view::focus(&tab.ui, window, cx);
        }
        Step::Exact(true) if proposal.readable() => {
            if let Some(outgoing) = proposal.outgoing(&limits) {
                open.unfold(written(&outgoing));
            }
            view::focus(&tab.ui, window, cx);
        }
        Step::Exact(_) => {
            open.refold();
            view::focus(&tab.ui, window, cx);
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
                view::focus(&tab.ui, window, cx);
            }
        }
        Step::By(way) => {
            if proposal.way != way {
                tab.ui.reader.way = way;
                if !tab.ui.reader.rehearsed {
                    Settings::update(cx, |settings| settings.walkthrough_way = Some(way));
                }
                show(tab, cx);
                view::focus(&tab.ui, window, cx);
            }
        }
        Step::Look(key) => look(tab, &key, window, cx),
        Step::Copy => {
            if let Some(outgoing) = proposal.outgoing(&limits).filter(|_| proposal.readable()) {
                view::copy(outgoing.whole(), cx);
                tab.ui.notices.show(Notice::copied("the request"));
            }
        }
        Step::CopyAnswer => {
            if let Some(answer) = proposal.told.as_ref().and_then(|told| told.answer.as_ref()) {
                view::copy(answer.to_string(), cx);
                tab.ui.notices.show(Notice::copied("the answer"));
            }
        }
        Step::Again => {
            let resolved = proposal.resolved.clone();
            gather(tab, resolved, cx);
        }
        Step::Generate => generate(tab, cx),
        Step::Models(on) => {
            (proposal.picking, proposal.wide) = (on, false);
            if on {
                proposal.roll.to_top();
            }
            if on && proposal.way == Way::Agents {
                proposal.offer.stale = true;
                find_models(tab, cx);
            }
        }
        Step::AllModels => proposal.wide = true,
        Step::Model(model) => pick(tab, &model, cx),
        Step::FindModels => {
            proposal.told = None;
            if proposal.sending == Sending::Failed {
                proposal.sending = Sending::Waiting;
            }
            proposal.offer.stale = true;
            find_models(tab, cx);
        }
    }
}

pub(super) fn back(tab: &mut Tab, window: &mut Window, cx: &mut Context<Tab>) -> bool {
    let Some(open) = tab.ui.reader.open.as_mut().filter(|open| open.proposing().is_some()) else { return false };
    if !open.refold() {
        hide(&mut tab.ui);
    }
    view::focus(&tab.ui, window, cx);
    true
}

pub(super) fn return_to(tab: &mut Tab, window: &mut Window, cx: &mut Context<Tab>) -> bool {
    let away = |open: &Open| open.proposal.as_deref().is_some_and(|proposal| proposal.locked() && !proposal.shown);
    let away = tab.ui.reader.open.as_ref().is_some_and(away);
    if away {
        show(tab, cx);
        view::focus(&tab.ui, window, cx);
    }
    away && tab.ui.reader.proposing()
}

pub(super) fn key(open: &mut Open, action: Keyed) {
    let Some(proposal) = open.proposal.as_deref() else { return };
    if proposal.exact.is_some() {
        return steer::scroll(open, action);
    }
    proposal.roll.key(action);
}
