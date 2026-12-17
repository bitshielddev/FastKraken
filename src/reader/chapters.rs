use super::{
    Action, At, Local, Problem,
    article::To,
    chapter::{Chapter, Excerpt, Plain},
    progress,
    state::{Brush, List, Open, State},
    steer::{self, Landing},
    telling,
    trail::{self, Aim, Left, Mode},
};
use crate::{
    Tab,
    notice::short,
    view::{self, Desk},
};
use gpui::{Context, ScrollHandle, ScrollStrategy, Window};
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::atomic::Ordering,
};

#[derive(Default)]
pub(super) struct Chapters {
    pub(super) at: Option<String>,
    pub(super) held: Option<Chapter>,
    pub(super) problem: Option<Problem>,
    pub(super) left: Option<Left>,
    pub(super) aim: Option<Aim>,
    pub(super) told: Option<Aim>,
    pub(super) lost: Option<String>,
    pub(super) slides: HashMap<usize, ScrollHandle>,
    brush: Brush,
}

impl Open {
    pub(super) fn chapter(&self) -> Option<&Chapter> {
        self.chapters.held.as_ref().filter(|_| self.mode == Mode::Chapters && !self.tells() && self.proposing().is_none())
    }

    pub(super) fn chapter_count(&self) -> usize {
        self.resolved.as_ref().map_or(0, |found| found.commits.len())
    }

    pub(super) fn chapter_index(&self) -> Option<usize> {
        let at = self.chapters.at.as_ref()?;
        self.resolved.as_ref()?.commits.iter().position(|oid| oid == at)
    }

    pub(super) fn chapter_beside(&self, forward: bool) -> Option<&String> {
        let at = self.chapter_index()?;
        self.resolved.as_ref()?.commits.get(if forward { at + 1 } else { at.checked_sub(1)? })
    }

    pub(super) fn numbered(&self) -> String {
        match (self.chapter_index(), self.chapter_count()) {
            (Some(at), count) => format!("Chapter {} of {count}", at + 1),
            (None, 1) => "1 chapter".to_owned(),
            (None, count) => format!("{count} chapters"),
        }
    }

    pub(super) fn resettle(&mut self, before: &[String]) -> Option<(String, Aim)> {
        let commits = &self.resolved.as_ref()?.commits;
        let Some(at) = self.chapters.at.clone() else {
            return if self.tells() { None } else { Some((commits.first()?.clone(), Landing::Top.into())) };
        };
        if commits.contains(&at) {
            let unread = !self.tells() && !self.reading && self.chapters.held.is_none() && self.chapters.problem.is_none();
            return unread.then(|| (at, Landing::Top.into()));
        }
        let was = before.iter().position(|oid| *oid == at).unwrap_or(0);
        let near = commits.get(was.min(commits.len().checked_sub(1)?))?.clone();
        self.chapters.lost = Some(at);
        Some((near, Landing::Top.into()))
    }
}

pub(super) fn turn(tab: &mut Tab, oid: String, aim: Aim, cx: &mut Context<Tab>) {
    let Some(repo) = tab.repo.clone() else { return };
    let (epoch, colour) = (tab.epoch, tab.ui.syntax.on);
    let ticket = tab.ui.reader.turned();
    let local = tab.ui.reader.page_reader(&repo);
    let Some(open) = tab.ui.reader.open.as_mut() else { return };
    (open.mode, open.telling) = (Mode::Chapters, false);
    open.chapters.at = Some(oid.clone());
    open.chapters.problem = None;
    if let Some(index) = open.chapter_index() {
        open.commit_scroll.scroll_to_item(index, ScrollStrategy::Center);
    }
    open.leaf_text().renew(aim.landing);
    open.leaf_text().link = aim.link;
    let whole = |chapter: &Chapter| chapter.commit.oid == oid && chapter.group.is_ok();
    open.reading = !open.chapters.held.as_ref().is_some_and(whole);
    if !open.reading {
        return;
    }
    (open.chapters.held, open.chapters.brush) = (None, Brush::default());
    Tab::work(
        cx,
        move || Chapter::read(&local, &oid),
        move |tab, read, cx| {
            if tab.epoch != epoch || !tab.ui.reader.still(ticket) {
                return;
            }
            let Some(open) = tab.ui.reader.open.as_mut() else { return };
            open.reading = false;
            match read {
                Ok((mut chapter, plain)) => {
                    chapter.compose(&super::sheet::said_by(&chapter.commit));
                    open.leaf_text().renew(aim.landing);
                    open.leaf_text().link = aim.link;
                    open.chapters.held = Some(chapter);
                    open.note_chapter();
                    if colour {
                        paint(tab, plain, cx);
                    }
                    progress::remember(tab, cx);
                }
                Err(problem) => open.chapters.problem = Some(problem),
            }
            cx.notify();
        },
    );
}

fn paint(tab: &mut Tab, plain: Vec<Plain>, cx: &mut Context<Tab>) {
    let Some(repo) = tab.repo.clone().filter(|_| !plain.is_empty()) else { return };
    let epoch = tab.epoch;
    let Some(open) = tab.ui.reader.open.as_mut() else { return };
    let Some(oid) = open.chapters.held.as_ref().map(|chapter| chapter.commit.oid.clone()) else { return };
    let stop = open.chapters.brush.0.clone();
    Tab::work(
        cx,
        {
            let stop = stop.clone();
            move || {
                let local = Local::of(&repo);
                plain.into_iter().map(|plain| plain.colour(&local, &stop)).collect::<Vec<_>>()
            }
        },
        move |tab, coloured, cx| {
            if tab.epoch != epoch || stop.load(Ordering::Relaxed) || !tab.ui.syntax.on {
                return;
            }
            let held = tab.ui.reader.open.as_mut().and_then(|open| open.chapters.held.as_mut());
            let Some(chapter) = held.filter(|chapter| chapter.commit.oid == oid) else { return };
            for (file, rows) in coloured {
                chapter.coloured(file, rows);
            }
            chapter.paint();
            cx.notify();
        },
    );
}

fn excerpts(tab: &mut Tab, wanted: Vec<usize>, cx: &mut Context<Tab>) {
    let Some(repo) = tab.repo.clone() else { return };
    let (epoch, colour) = (tab.epoch, tab.ui.syntax.on);
    let Some(chapter) = tab.ui.reader.open.as_ref().and_then(|open| open.chapters.held.as_ref()) else { return };
    let Ok(group) = &chapter.group else { return };
    let (oid, change) = (chapter.commit.oid.clone(), group.change.clone());
    let one = if let [file] = wanted[..] { Some(file) } else { None };
    let files: Vec<_> = wanted.into_iter().filter_map(|index| Some((index, group.files.get(index)?.clone()))).collect();
    Tab::work(
        cx,
        move || {
            let local = Local::of(&repo);
            files.into_iter().map(|(index, file)| (index, Excerpt::read(&local, &change, &file, index))).collect::<Vec<_>>()
        },
        move |tab, read, cx| {
            let mut plain = Vec::new();
            let away = tab.ui.reader.open.as_mut().filter(|open| open.exact()).map(|open| Landing::Back { top: open.leaf_text().top(), spot: None });
            let hold = away.or_else(|| one.and_then(|file| steer::entry(tab.ui.reader.open.as_ref()?, file))).unwrap_or_else(|| steer::kept(&tab.ui.reader));
            let held = tab.ui.reader.open.as_mut().and_then(|open| open.chapters.held.as_mut());
            let Some(chapter) = held.filter(|chapter| tab.epoch == epoch && chapter.commit.oid == oid) else { return };
            for (index, (excerpt, left)) in read {
                chapter.excerpts.insert(index, excerpt);
                plain.extend(left);
            }
            recompose(&mut tab.ui.reader, hold);
            if colour {
                paint(tab, plain, cx);
            }
            cx.notify();
        },
    );
}

fn recompose(reader: &mut State, landing: Landing) {
    let Some(open) = reader.open.as_mut() else { return };
    let Some(chapter) = open.chapters.held.as_mut() else { return };
    let byline = chapter.prose.units.get(1).map(|unit| unit.words.text.to_string()).unwrap_or_default();
    chapter.compose(&byline);
    if open.mode != Mode::Chapters || open.tells() {
        return;
    }
    let text = open.leaf_text();
    let link = text.link;
    text.renew(landing);
    text.link = link;
}

pub(super) fn fold(tab: &mut Tab, file: usize, cx: &mut Context<Tab>) {
    let Some(open) = tab.ui.reader.open.as_mut() else { return };
    let Some(landing) = steer::entry(open, file) else { return };
    let Some(chapter) = open.chapters.held.as_mut() else { return };
    let opened = !chapter.unfolded.remove(&file);
    if opened {
        chapter.unfolded.insert(file);
    }
    if opened && !chapter.excerpts.contains_key(&file) {
        excerpts(tab, vec![file], cx);
    }
    recompose(&mut tab.ui.reader, landing);
}

pub(super) fn recolour(tab: &mut Tab, cx: &mut Context<Tab>) {
    let on = tab.ui.syntax.on;
    let Some(chapter) = tab.ui.reader.open.as_mut().and_then(|open| open.chapters.held.as_mut()) else { return };
    let held: Vec<usize> = chapter.excerpts.keys().copied().collect();
    if on {
        excerpts(tab, held, cx);
    } else {
        chapter.clear();
    }
}

pub(super) fn follow(tab: &mut Tab, to: &To, cx: &mut Context<Tab>) {
    if tab.ui.reader.open.as_ref().is_some_and(Open::tells) {
        return telling::follow(tab, to, cx);
    }
    match to {
        To::Cite(_) => {}
        To::Fold(file) => fold(tab, *file, cx),
        To::Source(source) => visit(tab, *source, cx),
        To::Written(_) => {}
    }
}

fn visit(tab: &mut Tab, source: usize, cx: &mut Context<Tab>) {
    let reader = &mut tab.ui.reader;
    let Some(open) = reader.open.as_ref() else { return };
    let height = open.text.sight.height;
    let Some(source) = open.chapter().and_then(|chapter| chapter.sources.get(source)) else { return };
    let landing = source.place.map_or(Landing::Top, |place| Landing::at(place, height / 3.));
    let (at, file, view) = (At::Commit(source.oid.clone()), source.file.path.clone(), source.view);
    let Some(stop) = trail::here(reader) else { return };
    let Some(open) = reader.open.as_mut() else { return };
    open.push(stop);
    let kept = trail::Kept { at, file: Some(file), guest: None, view, plain: false, aim: landing.into(), list: List::Text, returning: None };
    trail::restore(tab, kept, cx);
}

pub(super) fn choose(tab: &mut Tab, oid: String, cx: &mut Context<Tab>) {
    let Some(open) = tab.ui.reader.open.as_mut().filter(|open| open.listed(&At::Commit(oid.clone()))) else { return };
    open.chapters.lost = None;
    if open.chapters.at.as_ref() != Some(&oid) || open.chapters.problem.is_some() {
        turn(tab, oid, Landing::Top.into(), cx);
    } else if let Some(open) = tab.ui.reader.open.as_mut() {
        open.text.aim(Landing::Top);
    }
}

pub(super) fn step(tab: &mut Tab, forward: bool, cx: &mut Context<Tab>) {
    let next = tab.ui.reader.open.as_ref().and_then(|open| open.chapter_beside(forward)).cloned();
    if let Some(oid) = next {
        choose(tab, oid, cx);
    }
}

pub(super) fn retry(tab: &mut Tab, cx: &mut Context<Tab>) {
    let held = tab.ui.reader.open.as_ref().and_then(|open| open.chapters.at.clone());
    if let Some(oid) = held {
        turn(tab, oid, Landing::Top.into(), cx);
    }
}

pub(super) fn step_row(tab: &mut Tab, step: crate::navigate::Move, window: &mut Window, cx: &mut Context<Tab>) {
    let Some(open) = tab.ui.reader.open.as_ref() else { return };
    let Some(index) = crate::navigate::moved(open.chapter_index(), open.chapter_lines(), step) else { return };
    open.commit_scroll.scroll_to_item(index, ScrollStrategy::Center);
    match open.rows.get(index).map(|row| row.oid.clone()) {
        Some(oid) => choose(tab, oid, cx),
        None => tab.dispatch(view::Action::Reader(Action::MoreCommits), window, cx),
    }
}

impl Open {
    pub(super) fn chapter_lines(&self) -> usize {
        self.rows.len() + usize::from(self.rows.len() < self.chapter_count())
    }

    pub(super) fn chapter_trouble(&self) -> Option<String> {
        let (at, problem) = (self.chapters.at.as_ref()?, self.chapters.problem.as_ref()?);
        Some(format!("Could not read commit {}. {}", short(at), problem.text()))
    }

}

impl State {
    pub(crate) fn chapter(&self) -> Option<&String> {
        let open = self.open.as_ref().filter(|open| open.mode == Mode::Chapters && !open.tells())?;
        open.chapters.at.as_ref()
    }

    pub(crate) fn numbered(&self) -> Option<String> {
        self.open.as_ref().filter(|open| open.mode == Mode::Chapters).map(Open::placed)
    }

    pub(crate) fn unfolded_files(&self) -> Vec<PathBuf> {
        let Some(chapter) = self.open.as_ref().and_then(Open::chapter) else { return Vec::new() };
        chapter.unfolded.iter().filter_map(|&index| Some(chapter.files().get(index)?.path.clone())).collect()
    }

    pub(crate) fn source(&self, path: &std::path::Path, view: super::View) -> Option<To> {
        let chapter = self.open.as_ref().and_then(Open::chapter)?;
        chapter.sources.iter().position(|source| source.file.path == path && source.view == view).map(To::Source)
    }
}
