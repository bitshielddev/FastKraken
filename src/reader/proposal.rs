use super::{
    Local, Resolved,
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
    trail::{self, Aim, Kept, Stop},
    View,
};
use crate::{
    Tab,
    navigate::Action as Keyed,
    notice::Notice,
    pull_request::Known,
    settings::{Settings, settings},
    view::{self, Ui},
};
use gpui::{Context, Pixels, ScrollHandle, Window, point};
use std::{
    collections::{BTreeSet, HashMap, HashSet},
    ops::Range,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

const AGAIN: &str = "Nothing was sent. Check the preview, then choose Generate walkthrough again.";
const AFTER: &str = "The commits being read changed after the request was sent. The preview below is of the commits as they are now.";
pub(super) const LEAVE: &str = "Close the preview of the request first";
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
}

pub(super) struct Proposal {
    pub(super) shown: bool,
    pub(super) exact: Option<Prose>,
    pub(super) beneath: Reading,
    pub(super) reading: bool,
    pub(super) material: Option<Material>,
    pub(super) refused: Option<Refused>,
    pub(super) account: Option<Account>,
    pub(super) format: Format,
    pub(super) included: BTreeSet<Key>,
    pub(super) tally: Tally,
    pub(super) refusal: Option<Refusal>,
    pub(super) told: Option<String>,
    pub(super) sending: Sending,
    pub(super) scroll: ScrollHandle,
    resolved: Resolved,
    off: HashSet<Key>,
    on: HashMap<Key, u64>,
    ticket: u64,
    brush: Brush,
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
            format: Format::default(),
            included: BTreeSet::new(),
            tally: Tally::default(),
            refusal: None,
            told: None,
            sending: Sending::Waiting,
            scroll: ScrollHandle::new(),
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

    fn reconsider(&mut self, limits: &Limits) {
        if self.sending != Sending::Going {
            (self.ticket, self.sending) = (ticket(), Sending::Waiting);
        }
        self.told = None;
        self.settle(limits);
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
        !self.reading && self.material.is_some() && self.refusal.is_none() && self.account.is_some() && self.sending == Sending::Waiting
    }

    pub(super) fn outgoing(&self, limits: &Limits) -> Option<Outgoing> {
        Some(Outgoing::new(self.material.as_ref()?, &self.included, self.format, limits))
    }

    fn request(&self, open: &Open, limits: &Limits) -> Option<Request> {
        let (material, account) = (self.material.as_ref()?, self.account.as_ref()?);
        Some(self.outgoing(limits)?.addressed(&open.scope, &self.resolved, account, material))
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
        (self.walkthroughs, self.courier, self.limits) = (true, Some(courier), limits);
    }

    pub(crate) fn proposing(&self) -> bool {
        self.open.as_ref().is_some_and(|open| open.proposing().is_some())
    }

    pub(super) fn proposed(&self) -> bool {
        let proposal = self.open.as_ref().and_then(Open::proposing);
        proposal.is_none_or(|proposal| !proposal.reading && !matches!(proposal.sending, Sending::Checking | Sending::Going))
    }

    pub(crate) fn preview(&self) -> Option<Preview<'_>> {
        self.open.as_ref()?.proposing().map(Preview)
    }

    fn account(&self) -> Option<Account> {
        self.courier.as_ref()?.account()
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

    pub(crate) fn includes(&self, key: &Key) -> bool {
        self.0.included.contains(key)
    }
}

pub(super) fn hide(ui: &mut Ui) {
    let Some(open) = ui.reader.open.as_mut() else { return };
    open.refold();
    if let Some(proposal) = open.proposal.as_deref_mut().filter(|proposal| proposal.shown) {
        proposal.shown = false;
        if proposal.sending != Sending::Going {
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
    let format = settings(cx).walkthrough;
    let reader = &mut tab.ui.reader;
    let (account, limits) = (reader.account(), reader.limits.clone());
    (reader.quiet, reader.contents, reader.looking) = (false, false, false);
    reader.picker.close();
    let Some(open) = reader.open.as_mut().filter(|open| offered(open).is_none()) else { return };
    let Some(resolved) = open.resolved.clone() else { return };
    open.refold();
    open.trail.retain(|stop| !matches!(stop, Stop::Proposal(_)));
    let proposal = open.proposal.get_or_insert_with(|| Box::new(Proposal::new(resolved.clone())));
    proposal.shown = true;
    if proposal.sending == Sending::Going {
        return;
    }
    (proposal.account, proposal.format, proposal.told, proposal.sending) = (account, format, None, Sending::Waiting);
    if proposal.resolved == resolved && proposal.material.is_some() {
        proposal.settle(&limits);
    } else {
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
                Ok(material) => proposal.material = Some(material),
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
    match open.proposing().filter(|proposal| proposal.resolved != resolved).map(|proposal| proposal.sending) {
        None | Some(Sending::Going) => {}
        Some(Sending::Sent) => {
            gather(tab, resolved, cx);
            if let Some(proposal) = tab.ui.reader.open.as_mut().and_then(|open| open.proposal.as_deref_mut()) {
                proposal.told = Some(AFTER.to_owned());
            }
        }
        Some(_) => moved(tab, resolved, cx),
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
    let Some(request) = open.proposing().filter(|proposal| proposal.ready()).and_then(|proposal| proposal.request(open, &limits)) else { return };
    let scope = open.scope.clone();
    let Some(proposal) = open.proposal.as_deref_mut() else { return };
    (proposal.sending, proposal.ticket, proposal.told) = (Sending::Checking, ticket(), None);
    let (local, held) = (Local::of(&repo), proposal.ticket);
    Tab::work(
        cx,
        move || local.resolve(&scope, suggested.as_deref()).map(|found| (found, suggested)),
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
    let changed = match (&account, proposal.outgoing(&limits)) {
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
            if let Some(proposal) = tab.ui.reader.open.as_mut().and_then(|open| open.proposal.as_deref_mut()) {
                proposal.account = account;
                proposal.reconsider(&limits);
            }
            tell(tab, changed);
        }
    }
}

fn send(tab: &mut Tab, request: Request, cx: &mut Context<Tab>) {
    let epoch = tab.epoch;
    let Some(courier) = tab.ui.reader.courier.clone() else { return };
    let Some(proposal) = tab.ui.reader.open.as_mut().and_then(|open| open.proposal.as_deref_mut()) else { return };
    (proposal.sending, proposal.ticket) = (Sending::Going, ticket());
    let held = proposal.ticket;
    Tab::work(
        cx,
        move || courier.send(&request),
        move |tab, sent, cx| {
            let Some(proposal) = standing(tab, epoch, held) else { return };
            match sent {
                Ok(()) => proposal.sending = Sending::Sent,
                Err(error) => {
                    (proposal.sending, proposal.told) = (Sending::Waiting, Some(error));
                }
            }
            reread(tab, cx);
            cx.notify();
        },
    );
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
    if let Some(Stop::Chapter { aim, .. }) = &stop {
        open.chapters.aim = Some(*aim);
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
    let Some(proposal) = open.proposal.as_deref_mut() else { return };
    match step {
        Step::Open => {}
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
            proposal.reconsider(&limits);
        }
        Step::IncludeAll(on) => {
            let parts = proposal.material.as_ref().map_or(&[][..], |material| material.parts.as_slice());
            let keys: Vec<Key> = parts.iter().filter(|part| !on || part.findings.is_empty()).map(|part| part.key.clone()).collect();
            keys.iter().for_each(|key| proposal.tick(key, on));
            proposal.reconsider(&limits);
        }
        Step::Write(format) => {
            proposal.format = format;
            proposal.reconsider(&limits);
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
