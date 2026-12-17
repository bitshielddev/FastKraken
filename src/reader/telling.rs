use super::{
    At, View,
    article::To,
    chapters, follow,
    proposal,
    state::{List, Open, State},
    steer::{self, Landing},
    trail::{self, Aim, Kept, Left, Mode, Stop},
    walkthrough::{Errand, Walkthrough},
};
use crate::{
    Tab,
    navigate::{self, Move},
    notice::Notice,
    view::{self, Tone},
};
use gpui::{Context, Window};

const CHANGED: &str = "The commits changed after this was written";

impl Open {
    pub(super) fn tells(&self) -> bool {
        self.mode == Mode::Chapters && self.telling && self.walkthrough.is_some()
    }

    pub(super) fn telling(&self) -> Option<&Walkthrough> {
        self.walkthrough.as_deref().filter(|_| self.tells() && self.proposing().is_none())
    }

    pub(super) fn outdated(&self) -> bool {
        self.walkthrough.as_ref().is_some_and(|told| self.resolved.as_ref() != Some(&told.resolved))
    }

    pub(super) fn section(&self) -> Option<usize> {
        let told = self.telling()?;
        let text = &self.text;
        let (top, most) = (text.top(), f32::from(text.scroll.max_offset().height));
        if let Some(Landing::Block { anchor, .. }) = text.landing
            && let Some(at) = told.sections.iter().position(|section| told.prose.pieces[section.piece].anchor == anchor)
        {
            return Some(at);
        }
        let last = told.sections.len().checked_sub(1);
        if most > 0. && top >= most - 1. {
            return last;
        }
        let line = top - text.sight.head + steer::under_bar() + 2.;
        told.sections.iter().rposition(|section| text.galley.top(section.piece) <= line)
    }

    pub(super) fn section_beside(&self, forward: bool) -> Option<usize> {
        let count = self.telling()?.sections.len();
        match (self.section(), forward) {
            (None, true) => (count > 0).then_some(0),
            (None, false) => None,
            (Some(at), true) => (at + 1 < count).then_some(at + 1),
            (Some(at), false) => at.checked_sub(1),
        }
    }

    pub(super) fn onwards(&self, forward: bool) -> bool {
        if self.tells() { self.section_beside(forward).is_some() } else { self.chapter_beside(forward).is_some() }
    }

    pub(super) fn placed(&self) -> String {
        if !self.tells() {
            return self.numbered();
        }
        let count = self.walkthrough.as_ref().map_or(0, |told| told.sections.len());
        match (self.section(), count) {
            (Some(at), count) => format!("Section {} of {count}", at + 1),
            (None, 1) => "1 section".to_owned(),
            (None, count) => format!("{count} sections"),
        }
    }
}

pub(super) fn turn(tab: &mut Tab, aim: Aim) {
    tab.ui.reader.turned();
    let Some(open) = tab.ui.reader.open.as_mut() else { return };
    (open.mode, open.telling, open.reading, open.list) = (Mode::Chapters, true, false, List::Text);
    open.leaf_text().renew(aim.landing);
    open.leaf_text().link = aim.link;
}

pub(super) fn arrive(tab: &mut Tab, told: Walkthrough, cx: &mut Context<Tab>) {
    let Some(open) = tab.ui.reader.open.as_mut() else { return };
    let watching = open.proposing().is_some();
    if open.tells() {
        open.text.renew(Landing::Top);
    }
    open.trail.retain(|stop| !matches!(stop, Stop::Walkthrough { .. }));
    (open.walkthrough, open.chapters.told) = (Some(Box::new(told)), None);
    recolour(tab);
    if watching {
        proposal::hide(&mut tab.ui);
        show(tab);
    } else if !tab.ui.reader.open.as_ref().is_some_and(Open::tells) {
        let offer = view::Action::Reader(super::Action::Tell(true));
        tab.ui.notices.show(Notice::new(Tone::Info, "The walkthrough is ready", "It is under Chapters, beside the original commits.").offer("Read it", offer));
    }
    cx.notify();
}

fn show(tab: &mut Tab) {
    let reader = &mut tab.ui.reader;
    (reader.contents, reader.looking) = (false, false);
    let kept = trail::kept(reader);
    let Some(open) = reader.open.as_mut().filter(|open| open.walkthrough.is_some() && !open.tells()) else { return };
    let based = open.trail.iter().position(Stop::based).map(|base| open.trail.drain(base..).next());
    match (open.mode, based.flatten()) {
        (Mode::Chapters, _) => open.chapters.aim = kept.map(|kept| kept.aim),
        (Mode::Files, Some(Stop::Chapter { aim, left, .. })) => (open.chapters.aim, open.chapters.left) = (Some(aim), left.map(|left| *left)),
        (Mode::Files, Some(Stop::Walkthrough { aim, left })) => (open.chapters.told, open.chapters.left) = (Some(aim), left.map(|left| *left)),
        (Mode::Files, _) => {
            let trail = std::mem::take(&mut open.trail);
            open.chapters.left = kept.map(|kept| Left { kept, trail });
        }
    }
    let aim = open.chapters.told.take().unwrap_or_else(|| Landing::Top.into());
    turn(tab, aim);
}

pub(super) fn tell(tab: &mut Tab, on: bool, window: &mut Window, cx: &mut Context<Tab>) {
    if on {
        show(tab);
    } else if tab.ui.reader.open.as_ref().is_some_and(Open::tells) {
        let aim = trail::aim(&tab.ui.reader);
        let Some(open) = tab.ui.reader.open.as_mut() else { return };
        (open.chapters.told, open.telling) = (Some(aim), false);
        let first = || open.resolved.as_ref().and_then(|found| found.commits.first().cloned());
        let at = open.chapters.at.clone().filter(|oid| open.listed(&At::Commit(oid.clone()))).or_else(first);
        let aim = open.chapters.aim.take().filter(|_| at == open.chapters.at).unwrap_or_else(|| Landing::Top.into());
        tab.ui.reader.contents = false;
        if let Some(oid) = at {
            chapters::turn(tab, oid, aim, cx);
        }
    }
    view::focus(&tab.ui, window);
}

fn toggle(tab: &mut Tab, occurrence: usize) {
    let Some(open) = tab.ui.reader.open.as_mut() else { return };
    let Some(told) = open.telling() else { return };
    if let Some(reason) = told.mistake(occurrence) {
        return follow::say(tab, "This source is unavailable", reason);
    }
    let landing = told.spot_of(occurrence).and_then(|(unit, _)| steer::stay(open, told.prose.units[unit].piece));
    let chosen = open.text.link.and_then(|(unit, link)| told.cite_at(unit, link)).or(open.text.link.map(|_| occurrence));
    let Some(told) = open.walkthrough.as_deref_mut() else { return };
    told.toggle(occurrence);
    let link = chosen.and_then(|occurrence| told.spot_of(occurrence));
    open.text.renew(landing.unwrap_or(Landing::Top));
    open.text.link = link;
}

fn visit(tab: &mut Tab, errand: usize, cx: &mut Context<Tab>) {
    let reader = &mut tab.ui.reader;
    let Some(open) = reader.open.as_ref() else { return };
    let Some(Errand::Read { at, file, view, place }) = open.telling().and_then(|told| told.errand(errand)).cloned() else { return };
    if open.outdated() || !open.listed(&at) {
        return follow::say(tab, CHANGED, "Its sources can no longer be opened from here. The excerpt still shows what was cited.");
    }
    let height = open.text.sight.height;
    let landing = place.filter(|_| file.is_some()).map_or(Landing::Top, |place| Landing::at(place, height / 3.));
    let Some(stop) = trail::here(reader) else { return };
    let Some(open) = reader.open.as_mut() else { return };
    open.push(stop);
    let view = if file.is_some() { view } else { View::File };
    trail::restore(tab, Kept { at, file, guest: None, view, plain: false, aim: landing.into(), list: List::Text, returning: None }, cx);
}

pub(super) fn follow(tab: &mut Tab, to: &To, cx: &mut Context<Tab>) {
    match to {
        To::Cite(occurrence) => toggle(tab, *occurrence),
        To::Source(errand) => visit(tab, *errand, cx),
        To::Fold(_) | To::Written(_) => {}
    }
}

pub(super) fn turn_to(tab: &mut Tab, section: usize) {
    let Some(open) = tab.ui.reader.open.as_mut() else { return };
    let landing = open.telling().and_then(|told| {
        let piece = told.prose.pieces.get(told.sections.get(section)?.piece)?;
        Some(steer::headed_by(piece))
    });
    if let Some(landing) = landing {
        open.text.aim(landing);
    }
}

pub(super) fn step(tab: &mut Tab, forward: bool) {
    if let Some(section) = tab.ui.reader.open.as_ref().and_then(|open| open.section_beside(forward)) {
        turn_to(tab, section);
    }
}

pub(super) fn step_row(tab: &mut Tab, step: Move) {
    let Some(open) = tab.ui.reader.open.as_ref() else { return };
    let count = open.telling().map_or(0, |told| told.sections.len());
    if let Some(section) = navigate::moved(open.section(), count, step) {
        turn_to(tab, section);
    }
}

pub(super) fn recolour(tab: &mut Tab) {
    let on = tab.ui.syntax.on;
    if let Some(told) = tab.ui.reader.open.as_mut().and_then(|open| open.walkthrough.as_deref_mut()) {
        told.recolour(on);
    }
}

impl State {
    pub(crate) fn walkthrough(&self) -> Option<&Walkthrough> {
        self.open.as_ref()?.walkthrough.as_deref()
    }

    pub(crate) fn telling(&self) -> bool {
        self.open.as_ref().is_some_and(Open::tells)
    }

    pub(crate) fn section(&self) -> Option<usize> {
        self.open.as_ref()?.section()
    }

    pub(crate) fn outdated(&self) -> bool {
        self.open.as_ref().is_some_and(Open::outdated)
    }
}
