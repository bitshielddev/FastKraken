use super::{
    At, View,
    article::To,
    chapters, follow,
    places::Side,
    proposal,
    shelf::Keeping,
    shelf_page,
    state::{List, Open, State},
    steer::{self, Landing},
    trail::{self, Aim, Kept, Left, Mode, Stop},
    walkthrough::{self, Errand, Walkthrough},
};
use crate::{
    Tab,
    diff_doc::DiffDoc,
    file_view::Version,
    navigate::{self, Move},
    notice::Notice,
    view::{self, Tone},
};
use gpui::{Context, ScrollStrategy, Window};
use std::{ops::{Range, RangeInclusive}, path::PathBuf};

pub(super) const UNSAVED: &str = "It is gone once this tab closes.";
const CHANGED: &str = "The commits changed after this was written";

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Cited {
    at: At,
    file: PathBuf,
    side: Side,
    lines: RangeInclusive<u32>,
}

impl Cited {
    pub(super) fn holds(&self, doc: &DiffDoc, row: usize) -> bool {
        let line = match &doc.file {
            Some(shown) => ((shown.version == Version::Before) == (self.side == Side::Old)).then_some(row as u32 + 1),
            None => doc.lines.get(row).and_then(|line| walkthrough::number(line, self.side)),
        };
        line.is_some_and(|line| self.lines.contains(&line))
    }

    pub(super) fn meets(&self, lines: &Range<u32>) -> bool {
        lines.start <= *self.lines.end() && lines.end > *self.lines.start()
    }
}

impl Open {
    pub(super) fn cited(&self) -> Option<&Cited> {
        let here = |cited: &&Cited| self.mode == Mode::Files && self.guest.is_none() && self.at == cited.at && self.file.as_ref() == Some(&cited.file);
        self.cited.as_ref().filter(here).filter(|_| !self.outdated())
    }

    pub(super) fn put_by(&mut self) {
        if self.tells() {
            self.chapters.slides = self.leaf_text().slides.clone();
        }
    }

    pub(super) fn tells(&self) -> bool {
        self.mode == Mode::Chapters && self.telling && self.walkthrough.is_some()
    }

    pub(super) fn telling(&self) -> Option<&Walkthrough> {
        self.walkthrough.as_deref().filter(|_| self.tells() && self.proposing().is_none())
    }

    pub(super) fn outdated(&self) -> bool {
        self.walkthrough.as_ref().is_some_and(|told| self.problem.is_some() || self.resolved.as_ref() != Some(&told.resolved))
    }

    pub(super) fn section(&self) -> Option<usize> {
        let told = self.telling()?;
        let text = &self.text;
        let (top, most) = (text.top(), f32::from(text.scroll.max_offset().y));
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
            (None, 0) => String::new(),
            (None, 1) => "1 section".to_owned(),
            (None, count) => format!("{count} sections"),
        }
    }
}

pub(super) fn turn(tab: &mut Tab, aim: Aim) {
    tab.ui.reader.turned();
    let Some(open) = tab.ui.reader.open.as_mut() else { return };
    (open.mode, open.telling, open.reading, open.list) = (Mode::Chapters, true, false, List::Text);
    open.cited = None;
    let slides = open.chapters.slides.clone();
    let text = open.leaf_text();
    text.renew(aim.landing);
    (text.link, text.slides) = (aim.link, slides);
}

pub(super) fn arrive(tab: &mut Tab, told: Walkthrough, cx: &mut Context<Tab>) {
    let Some(open) = tab.ui.reader.open.as_mut() else { return };
    let (watching, adrift) = (open.proposing().is_some(), open.adrift());
    if open.tells() {
        open.leaf_text().renew(Landing::Top);
    }
    open.forget_told();
    let failed = if let Keeping::Failed(why) = &told.kept { Some(why.clone()) } else { None };
    open.walkthrough = Some(Box::new(told));
    recolour(tab);
    if let Some(why) = failed {
        tab.ui.notices.show(Notice::new(Tone::Error, "The walkthrough could not be saved", format!("{UNSAVED} {why}")));
    }
    if watching {
        proposal::hide(&mut tab.ui);
        show(tab);
    } else if !tab.ui.reader.open.as_ref().is_some_and(Open::tells) {
        let offer = view::Action::Reader(super::Action::Tell(true));
        let text = if adrift { "It is about the commits as they were when you asked for it." } else { "It is under Chapters, beside the original commits." };
        tab.ui.notices.show(Notice::new(Tone::Info, "The walkthrough is ready", text).offer("Read it", offer));
    }
    shelf_page::refresh(tab, cx);
    cx.notify();
}

pub(super) fn restore(tab: &mut Tab, told: Walkthrough) {
    let Some(open) = tab.ui.reader.open.as_mut().filter(|open| open.walkthrough.is_none()) else { return };
    let marked = |(id, _): &(String, Aim)| told.kept == Keeping::Here(id.clone());
    open.chapters.told = open.bookmark.take().filter(marked).map(|(_, aim)| aim);
    open.walkthrough = Some(Box::new(told));
    recolour(tab);
}

pub(super) fn show(tab: &mut Tab) {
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
        tab.ui.reader.contents = false;
        let aim = trail::aim(&tab.ui.reader);
        let Some(open) = tab.ui.reader.open.as_mut() else { return };
        open.put_by();
        (open.chapters.told, open.telling) = (Some(aim), false);
        let first = || open.resolved.as_ref().and_then(|found| found.commits.first().cloned());
        let at = open.chapters.at.clone().filter(|oid| open.listed(&At::Commit(oid.clone()))).or_else(first);
        let aim = open.chapters.aim.take().filter(|_| at == open.chapters.at).unwrap_or_else(|| Landing::Top.into());
        match at {
            Some(oid) => chapters::turn(tab, oid, aim, cx),
            None => open.leaf_text().renew(Landing::Top),
        }
    }
    view::focus(&tab.ui, window, cx);
}

fn toggle(tab: &mut Tab, occurrence: usize) {
    let Some(open) = tab.ui.reader.open.as_mut() else { return };
    let Some(told) = open.telling() else { return };
    if let Some(reason) = told.mistake(occurrence) {
        return follow::say(tab, "This source is unavailable", reason);
    }
    let landing = told.piece_of(occurrence).and_then(|piece| steer::stay(open, piece));
    let chosen = open.text.link.and_then(|(unit, link)| told.cite_at(unit, link)).or(open.text.link.map(|_| occurrence));
    let Some(told) = open.walkthrough.as_deref_mut() else { return };
    told.toggle(occurrence);
    let link = chosen.and_then(|occurrence| told.spot_of(occurrence));
    let slides = std::mem::take(&mut open.text.slides);
    open.text.renew(landing.unwrap_or(Landing::Top));
    (open.text.link, open.text.slides) = (link, slides);
}

fn visit(tab: &mut Tab, errand: usize, cx: &mut Context<Tab>) {
    let reader = &mut tab.ui.reader;
    let Some(open) = reader.open.as_ref() else { return };
    let Some(told) = open.telling() else { return };
    let Some(Errand::Read { cite, at, file, view, place }) = told.errand(errand).cloned() else { return };
    if open.outdated() || !open.listed(&at) {
        return follow::say(tab, CHANGED, "Its sources can no longer be opened from here. The excerpt still shows what was cited.");
    }
    let height = open.text.sight.height;
    let landing = place.filter(|_| file.is_some()).map_or(Landing::Top, |place| Landing::at(place, height / 3.));
    let claim = told.piece_of(cite).and_then(|piece| steer::stay(open, piece));
    let cited = told.cited(cite).zip(file.clone()).map(|((side, lines), file)| Cited { at: at.clone(), file, side, lines });
    let Some(mut stop) = trail::here(reader) else { return };
    if let (Stop::Walkthrough { aim, .. }, Some(claim)) = (&mut stop, claim) {
        aim.landing = claim;
    }
    let Some(open) = reader.open.as_mut() else { return };
    open.push(stop);
    open.cited = cited;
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
        open.section_scroll.scroll_to_item(section, ScrollStrategy::Center);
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

    pub(crate) fn record(&self) -> Vec<String> {
        let record = self.walkthrough().and_then(|told| told.record.as_ref());
        record.into_iter().flat_map(|record| record.told()).flat_map(|(_, lines)| lines).collect()
    }

    pub(crate) fn telling(&self) -> bool {
        self.open.as_ref().is_some_and(Open::tells)
    }

    pub(crate) fn section(&self) -> Option<usize> {
        self.open.as_ref()?.section()
    }

    pub(crate) fn cited(&self) -> Option<(Side, RangeInclusive<u32>)> {
        self.open.as_ref()?.cited().map(|cited| (cited.side, cited.lines.clone()))
    }

    pub(crate) fn outdated(&self) -> bool {
        self.open.as_ref().is_some_and(Open::outdated)
    }
}
