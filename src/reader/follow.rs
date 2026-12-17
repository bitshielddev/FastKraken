use super::{
    Local, Problem, article,
    page::{UNCHANGED, View},
    places::Place,
    state::{self, List, Open, State},
    steer::{self, Landing},
    target::{self, Target},
};
use crate::{
    Tab, handoff,
    notice::Notice,
    repository::ChangedFile,
    view::{self, Tone},
};
use gpui::{Context, ScrollStrategy};
use std::{path::PathBuf, time::Duration};

const KEPT: Duration = Duration::from_secs(20);
const TOLD: usize = 200;

pub(super) struct Guest {
    pub(super) file: ChangedFile,
    view: View,
    plain: bool,
    landing: Landing,
}

impl Guest {
    pub(super) fn left(&self) -> (View, bool, Landing) {
        (self.view, self.plain, self.landing)
    }
}

pub(super) fn brief(text: &str) -> String {
    match text.char_indices().nth(TOLD) {
        Some((at, _)) => format!("{}…", &text[..at]),
        None => text.to_owned(),
    }
}

fn say(tab: &mut Tab, title: impl Into<String>, detail: impl Into<String>) {
    tab.ui.notices.show(Notice::new(Tone::Info, title, detail).lasting(KEPT));
}

fn landing(spot: &target::Spot, height: f32, gone: bool) -> Landing {
    match spot {
        target::Spot::Start => Landing::Top,
        target::Spot::Heading(name) => Landing::Heading(article::print(&article::slug(name))),
        target::Spot::Line(line) => Landing::Place { place: Place::at(*line, gone), y: height / 3. },
    }
}

pub(super) fn follow(tab: &mut Tab, to: &str, cx: &mut Context<Tab>) {
    let Some(open) = tab.ui.reader.open.as_mut() else { return };
    let Some(page) = open.page.as_ref() else { return };
    let height = open.text.sight.height;
    let (path, spot) = match target::of(to, &page.file.path) {
        Target::Refused(reason) => return say(tab, "This link cannot be followed", format!("{} · {reason}", brief(to))),
        Target::Web(url) => {
            let mut notice = Notice::new(Tone::Info, "This link leads to a web page", brief(&url)).lasting(KEPT);
            if handoff::openable(&url) {
                notice = notice.offer("Open in browser", view::Action::Handoff(handoff::Action::OpenUrl(url.clone())));
            }
            tab.ui.notices.show(notice.offer("Copy address", view::Action::CopyText { text: url, what: "address" }));
            return;
        }
        Target::Here(spot) => (page.file.path.clone(), spot),
        Target::File { path, spot } => (path, spot),
    };
    let before = page.file.status == "Deleted";
    let aim = landing(&spot, height, before);
    if path == page.file.path {
        if unnamed(open, aim) {
            return say(tab, "This heading is not in this file", brief(to));
        }
        open.text.aim(aim);
        return;
    }
    let revision = if before { page.change.from.clone() } else { page.change.to.clone() };
    let held = open.files().iter().position(|file| file.path == path || (before && file.from.as_ref() == Some(&path)));
    match held.map(|index| (index, open.files()[index].clone())) {
        Some((_, file)) if file.status == "Deleted" && !before => {
            let offer = view::Action::Reader(super::Action::File(file.path.clone()));
            let gone = Notice::new(Tone::Info, "The file this link leads to is deleted here", path.display().to_string());
            tab.ui.notices.show(gone.lasting(KEPT).offer("Read it as it was", offer));
        }
        Some((index, file)) => {
            let aim = landing(&spot, height, file.status == "Deleted");
            open.pick(Some(file.path));
            open.rest();
            open.list = List::Text;
            open.file_scroll.scroll_to_item(index, ScrollStrategy::Center);
            state::read(tab, aim, cx);
        }
        None => visit(tab, revision, path, landing(&spot, height, false), cx),
    }
}

pub(super) fn unnamed(open: &Open, landing: Landing) -> bool {
    let Landing::Heading(print) = landing else { return false };
    let prose = open.page.as_ref().and_then(|page| page.prose.as_ref());
    prose.and_then(|prose| prose.named(print)).is_none()
}

fn visit(tab: &mut Tab, revision: String, path: PathBuf, landing: Landing, cx: &mut Context<Tab>) {
    let Some(repo) = tab.repo.clone() else { return };
    let (epoch, ticket) = (tab.epoch, tab.ui.reader.turned());
    let Some(open) = tab.ui.reader.open.as_mut() else { return };
    open.reading = true;
    Tab::work(
        cx,
        move || Local::of(&repo).file(&revision, &path).map(|_| path.clone()).map_err(|problem| (path, problem)),
        move |tab, found, cx| {
            if tab.epoch != epoch || !tab.ui.reader.still(ticket) {
                return;
            }
            let kept = steer::kept(&tab.ui.reader);
            let Some(open) = tab.ui.reader.open.as_mut() else { return };
            open.reading = false;
            match found {
                Ok(path) => {
                    let file = ChangedFile { path, status: UNCHANGED, from: None, submodule: None };
                    let guest = match open.guest.take() {
                        Some(guest) => Guest { file, ..guest },
                        None => Guest { file, view: open.view, plain: open.plain, landing: kept },
                    };
                    open.guest = Some(guest);
                    open.rest();
                    state::read(tab, landing, cx);
                }
                Err((path, Problem::NoFile { folder: true, .. })) => {
                    say(tab, "This link leads to a folder", format!("{} · Reader opens files only.", brief(&path.display().to_string())));
                }
                Err((path, Problem::NoFile { .. })) => {
                    say(tab, "The file this link leads to is not in this revision", brief(&path.display().to_string()));
                }
                Err((_, problem)) => say(tab, "This link could not be followed", problem.text()),
            }
            cx.notify();
        },
    );
}

pub(super) fn home(tab: &mut Tab, cx: &mut Context<Tab>) {
    let Some(open) = tab.ui.reader.open.as_mut() else { return };
    let Some(guest) = open.guest.take() else { return };
    let (view, plain, landing) = guest.left();
    (open.view, open.plain) = (view, plain);
    state::read(tab, landing, cx);
}

pub(super) fn next_link(open: &mut Open, forward: bool) {
    let Some(prose) = open.prose() else { return };
    let links: Vec<(usize, usize)> = prose.links().collect();
    let at = open.text.link.and_then(|held| links.iter().position(|link| *link == held));
    let seen = open.text.seen().start as f32;
    let ahead = || links.iter().position(|(unit, _)| open.text.galley.top(prose.units[*unit].piece) >= seen).unwrap_or(0);
    let next = match at {
        Some(at) if forward => (at + 1) % links.len(),
        Some(at) => (at + links.len() - 1) % links.len(),
        None if links.is_empty() => return,
        None if forward => ahead(),
        None => (ahead() + links.len() - 1) % links.len(),
    };
    let (unit, link) = links[next];
    let start = prose.units[unit].words.links[link].range.start;
    open.text.link = Some((unit, link));
    open.list = List::Text;
    if !steer::seen_at(open, unit, start) {
        open.text.aim(Landing::Row { row: unit, at: start });
    }
    steer::uncover(open, unit);
}

pub(super) fn chosen_link(open: &Open) -> Option<String> {
    let (unit, link) = open.text.link?;
    Some(open.prose()?.units.get(unit)?.words.links.get(link)?.to.clone())
}

pub(super) fn copy_section(tab: &mut Tab, piece: Option<usize>, cx: &mut Context<Tab>) {
    let Some(open) = tab.ui.reader.open.as_ref() else { return };
    let Some(prose) = open.prose() else { return };
    let piece = piece.unwrap_or_else(|| steer::reading_piece(open));
    let text = prose.section_text(piece);
    let what = if open.partial() && prose.source.trim_end().ends_with(text) { "the part of this section shown here" } else { "section" };
    view::copy(text.to_owned(), cx);
    tab.ui.notices.show(Notice::copied(what));
}

impl State {
    pub(crate) fn guest(&self) -> Option<&PathBuf> {
        Some(&self.open.as_ref()?.guest.as_ref()?.file.path)
    }

    pub(crate) fn link(&self) -> Option<String> {
        chosen_link(self.open.as_ref()?)
    }
}
