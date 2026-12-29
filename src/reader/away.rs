use super::{
    Action, Scope,
    courier::Told,
    proposal::{self, Proposal, Sending},
    shelf::Keeping,
    shelf_page,
    state::{Due, Open, State},
    trail::Stop,
    walkthrough::Walkthrough,
};
use crate::{
    Tab,
    notice::Notice,
    tabs,
    view::{self, Tone},
};
use gpui::Context;

pub(super) const READY: &str = "The walkthrough is ready";
pub(super) const UNWRITTEN: &str = "The walkthrough was not written";
const GOING_ON: &str = "Still writing the walkthrough";
const UNSENT: &str = "The walkthrough was not started";
pub(super) const LOST: &str = "The connection it was using was changed or disconnected, so the walkthrough was cancelled.";

pub(super) struct Away {
    scope: Scope,
    proposal: Option<Box<Proposal>>,
    told: Option<Box<Walkthrough>>,
}

pub(crate) struct Run {
    pub(crate) scope: Scope,
    pub(crate) covers: String,
    pub(crate) said: String,
}

impl Away {
    pub(super) fn proposal(&mut self) -> Option<&mut Proposal> {
        self.proposal.as_deref_mut()
    }

    fn running(&self) -> Option<&Proposal> {
        self.proposal.as_deref().filter(|proposal| proposal.locked())
    }
}

fn going_on(scope: Scope, covers: &str) -> Notice {
    let text = format!("It is about {covers}. You can do something else, and will be told when it is ready.");
    Notice::new(Tone::Info, GOING_ON, text).offer("See progress", view::Action::Reader(Action::See(scope, Due::Preview)))
}

impl State {
    fn set_aside(&mut self, scope: Scope, proposal: Option<Box<Proposal>>, told: Option<Box<Walkthrough>>) -> Option<Notice> {
        let told = told.filter(|told| !matches!(told.kept, Keeping::Here(_)));
        let proposal = proposal.filter(|proposal| proposal.locked());
        let notice = proposal.as_ref().map(|proposal| going_on(scope.clone(), proposal.covers()));
        if proposal.is_some() || told.is_some() {
            self.away.push(Away { scope, proposal, told });
        }
        notice
    }

    pub(super) fn lay_by(&mut self, scope: Scope, told: Option<Box<Walkthrough>>) {
        self.set_aside(scope, None, told);
    }

    pub(super) fn park(&mut self, open: &mut Open) -> Option<Notice> {
        let unsent = open.proposal.as_ref().is_some_and(|proposal| proposal.sending == Sending::Checking);
        let (proposal, told) = (open.proposal.take(), open.walkthrough.take());
        let notice = self.set_aside(open.scope.clone(), proposal.map(Proposal::covered_up), told);
        notice.or_else(|| unsent.then(|| Notice::new(Tone::Info, UNSENT, "Reader was closed before anything was sent. Nothing was used.")))
    }

    pub(crate) fn untold(&self) -> bool {
        self.open.as_ref().is_some_and(|open| open.walkthrough.is_some() && !open.tells())
    }

    pub(super) fn reclaim(&mut self) {
        let Some(open) = self.open.as_mut() else { return };
        while let Some(at) = self.away.iter().position(|away| away.scope == open.scope) {
            let Away { proposal, told, .. } = self.away.remove(at);
            if let Some(proposal) = proposal {
                self.way = proposal.way;
                open.proposal = Some(proposal);
            }
            if told.is_some() {
                open.walkthrough = told;
            }
        }
    }

    pub(crate) fn runs(&self) -> Vec<Run> {
        let limits = self.bounds();
        let here = self.open.iter().filter_map(|open| Some((&open.scope, open.proposal.as_deref().filter(|proposal| proposal.locked())?)));
        let away = self.away.iter().filter_map(|away| Some((&away.scope, away.running()?)));
        let told = |(scope, proposal): (&Scope, &Proposal)| Run { scope: scope.clone(), covers: proposal.covers().to_owned(), said: super::proposal_page::standing(proposal, &limits) };
        here.chain(away).map(told).collect()
    }
}

pub(super) fn rebase(tab: &mut Tab) {
    let reader = &mut tab.ui.reader;
    let Some(open) = reader.open.as_mut() else { return };
    let scope = open.scope.clone();
    let proposal = open.proposal.take_if(|proposal| proposal.locked());
    let told = if open.tells() { None } else { open.walkthrough.take() };
    if open.walkthrough.is_none() {
        open.forget_told();
    }
    if let Some(notice) = reader.set_aside(scope, proposal, told) {
        tab.ui.notices.show(notice);
    }
}

pub(super) fn call(tab: &Tab, tone: Tone, title: &str, cx: &mut Context<Tab>) {
    if tab.front {
        return;
    }
    let show = view::Action::Tabs(tabs::Action::Bring(cx.entity_id()));
    let notice = Notice::new(tone, format!("{title} in {}", tab.ui.repo), "").offer("Show", show).sticky();
    tabs::ask(cx, tabs::Request::Tell(notice));
}

pub(super) fn landed(tab: &mut Tab, held: u64, answer: Result<Option<Walkthrough>, Told>, cx: &mut Context<Tab>) {
    let reader = &mut tab.ui.reader;
    let Some(at) = reader.away.iter_mut().position(|away| away.proposal().is_some_and(|proposal| proposal.ticket() == held)) else { return };
    let away = &mut reader.away[at];
    let scope = away.scope.clone();
    let see = |due| view::Action::Reader(Action::See(scope.clone(), due));
    let notice = match answer {
        Ok(Some(told)) => {
            let covers = told.resolved.title.clone();
            let notice = match &told.kept {
                Keeping::Here(id) => Notice::new(Tone::Info, READY, format!("It is about {covers}. It is saved, and stays under Saved walkthroughs in the Reader menu."))
                    .offer("Read it", view::Action::Reader(Action::Shelf(shelf_page::Step::Read(id.clone())))),
                kept => {
                    let why = if let Keeping::Failed(why) = kept { format!(" It could not be saved, so it is gone once this tab closes. {why}") } else { String::new() };
                    Notice::new(Tone::Info, READY, format!("It is about {covers}.{why}")).offer("Read it", see(Due::Article))
                }
            };
            if matches!(told.kept, Keeping::Here(_)) {
                reader.away.remove(at);
            } else {
                (away.proposal, away.told) = (None, Some(Box::new(told)));
            }
            notice
        }
        Ok(None) => {
            reader.away.remove(at);
            return;
        }
        Err(error) => {
            let back = see(Due::Preview);
            let Some(proposal) = away.proposal() else { return };
            proposal.finish(Some(&error), false);
            Notice::new(Tone::Error, UNWRITTEN, format!("It was to be about {}. {}", proposal.covers(), error.text)).offer("Back to the preview", back)
        }
    };
    tab.ui.notices.show(notice.sticky());
    shelf_page::refresh(tab, cx);
}

pub(super) fn stop(tab: &mut Tab, scope: &Scope, why: &str) {
    let away = &mut tab.ui.reader.away;
    let Some(at) = away.iter().position(|away| away.scope == *scope && away.running().is_some()) else { return };
    let text = away.remove(at).proposal().and_then(|proposal| proposal.break_off(why));
    if let Some(text) = text {
        tab.ui.notices.show(proposal::cancelled(text));
    }
}

pub(super) fn recheck(tab: &mut Tab) {
    let reader = &tab.ui.reader;
    let lost = |away: &&Away| away.running().is_some_and(|proposal| proposal.deserted(reader));
    let lost: Vec<Scope> = reader.away.iter().filter(lost).map(|away| away.scope.clone()).collect();
    lost.iter().for_each(|scope| stop(tab, scope, LOST));
}

impl Open {
    pub(super) fn forget_told(&mut self) {
        self.trail.retain(|stop| !matches!(stop, Stop::Walkthrough { .. }));
        self.chapters.told = None;
        self.chapters.slides.clear();
        self.cited = None;
    }
}

pub(super) fn drop_all(tab: &mut Tab) {
    let reader = &mut tab.ui.reader;
    reader.away.clear();
    if let Some(open) = reader.open.as_mut() {
        open.proposal = None;
    }
}
