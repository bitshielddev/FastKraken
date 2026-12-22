use super::{
    chapters, proposal,
    state::{self, At, List, Open, Return, State},
    steer::{self, Landing},
    telling,
};
use crate::{Tab, repository::ChangedFile, view};
use gpui::{Context, Window};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub(super) const LONGEST: usize = 16;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum Mode {
    #[default]
    Files,
    Chapters,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Aim {
    pub(super) landing: Landing,
    pub(super) link: Option<(usize, usize)>,
    pub(super) firm: bool,
}

impl From<Landing> for Aim {
    fn from(landing: Landing) -> Self {
        Self { landing, link: None, firm: true }
    }
}

pub(super) struct Kept {
    pub(super) at: At,
    pub(super) file: Option<PathBuf>,
    pub(super) guest: Option<ChangedFile>,
    pub(super) view: super::View,
    pub(super) plain: bool,
    pub(super) aim: Aim,
    pub(super) list: List,
    pub(super) returning: Option<Return>,
}

pub(super) struct Left {
    pub(super) kept: Kept,
    pub(super) trail: Vec<Stop>,
}

pub(super) enum Stop {
    Chapter { oid: String, aim: Aim, left: Option<Box<Left>> },
    File(Box<Kept>),
    Proposal(Option<Box<Stop>>),
    Walkthrough { aim: Aim, left: Option<Box<Left>> },
}

impl Stop {
    pub(super) fn based(&self) -> bool {
        matches!(self, Self::Chapter { .. } | Self::Walkthrough { .. })
    }
}

impl Kept {
    fn path(&self) -> Option<&Path> {
        self.guest.as_ref().map(|guest| guest.path.as_path()).or(self.file.as_deref())
    }

    pub(super) fn is(&self, at: &At, path: Option<&Path>) -> bool {
        self.guest.is_none() && self.at == *at && self.file.as_deref() == path
    }
}

pub(super) fn aim(reader: &State) -> Aim {
    Aim { link: reader.open.as_ref().and_then(|open| open.text.link), ..steer::promised(reader).into() }
}

pub(super) fn kept(reader: &State) -> Option<Kept> {
    let aim = aim(reader);
    let open = reader.open.as_ref()?;
    Some(Kept {
        at: open.at.clone(),
        file: open.file.clone(),
        guest: open.guest.clone(),
        view: open.view,
        plain: open.plain,
        aim,
        list: open.list,
        returning: open.returning.clone(),
    })
}

pub(super) fn here(reader: &mut State) -> Option<Stop> {
    let kept = kept(reader)?;
    let open = reader.open.as_mut()?;
    open.put_by();
    match open.mode {
        Mode::Files => Some(Stop::File(Box::new(kept))),
        Mode::Chapters if open.tells() => Some(Stop::Walkthrough { aim: kept.aim, left: open.chapters.left.take().map(Box::new) }),
        Mode::Chapters => Some(Stop::Chapter { oid: open.chapters.at.clone()?, aim: kept.aim, left: open.chapters.left.take().map(Box::new) }),
    }
}

impl Open {
    pub(super) fn listed(&self, at: &At) -> bool {
        match at {
            At::Together => self.together(),
            At::Commit(oid) => self.resolved.as_ref().is_some_and(|found| found.commits.contains(oid)),
        }
    }

    pub(super) fn push(&mut self, stop: Stop) {
        if self.trail.len() >= LONGEST {
            let base = usize::from(self.trail.first().is_some_and(Stop::based));
            self.trail.remove(base);
        }
        self.trail.push(stop);
    }

    pub(super) fn retrace(&mut self) {
        while let Some(Stop::File(kept)) = self.trail.last() {
            if !kept.is(&self.at, self.file.as_deref()) {
                break;
            }
            self.trail.pop();
        }
    }

    pub(super) fn prune(&mut self) {
        let mut trail = std::mem::take(&mut self.trail);
        trail.retain(|stop| match stop {
            Stop::Chapter { oid, .. } => self.listed(&At::Commit(oid.clone())),
            Stop::File(kept) => self.listed(&kept.at),
            Stop::Proposal(_) => true,
            Stop::Walkthrough { .. } => self.walkthrough.is_some(),
        });
        self.trail = trail;
    }

    pub(super) fn back_to(&self) -> Option<(&'static str, String)> {
        Some(match self.trail.last()? {
            Stop::Proposal(_) => ("Back to the preview", "Back to what will be sent (Esc)".to_owned()),
            Stop::Walkthrough { .. } => ("Back to paragraph", "Back to the walkthrough you were reading (Esc)".to_owned()),
            Stop::Chapter { .. } => ("Back to paragraph", "Back to the chapter you were reading (Esc)".to_owned()),
            Stop::File(kept) => {
                let place = kept.path().map_or_else(|| "where you were".to_owned(), |path| path.display().to_string());
                ("Back", format!("Back to {place} (Esc)"))
            }
        })
    }
}

pub(super) fn restore(tab: &mut Tab, kept: Kept, cx: &mut Context<Tab>) {
    let Some(open) = tab.ui.reader.open.as_mut() else { return };
    let Kept { at, file, guest, view, plain, mut aim, list, returning } = kept;
    let entering = std::mem::take(&mut open.mode) == Mode::Chapters;
    let at = if open.listed(&at) {
        at
    } else {
        aim = Landing::First.into();
        open.first()
    };
    (open.file, open.view, open.plain, open.list, open.returning, open.lost) = (file, view, plain, list, returning, None);
    if entering {
        open.text.renew(aim.landing);
        open.text.link = aim.link;
    }
    if open.at == at && open.leaf.is_some() && !open.stale {
        open.guest = guest;
        state::read(tab, aim, cx);
    } else {
        state::turn_to(tab, at, Some(aim), guest, cx);
    }
}

pub(super) fn back(tab: &mut Tab, window: &mut Window, cx: &mut Context<Tab>) {
    let Some(stop) = tab.ui.reader.open.as_mut().and_then(|open| open.trail.pop()) else { return };
    match stop {
        Stop::File(kept) => restore(tab, *kept, cx),
        Stop::Proposal(under) => {
            if let Some(open) = tab.ui.reader.open.as_mut().filter(|_| under.is_some()) {
                open.trail.extend(under.map(|stop| *stop));
                back(tab, window, cx);
            }
            proposal::show(tab, cx);
        }
        Stop::Walkthrough { aim, left } => {
            if let Some(open) = tab.ui.reader.open.as_mut() {
                open.chapters.left = left.map(|left| *left);
            }
            telling::turn(tab, aim);
        }
        Stop::Chapter { oid, aim, left } => {
            if let Some(open) = tab.ui.reader.open.as_mut() {
                open.chapters.left = left.map(|left| *left);
            }
            chapters::turn(tab, oid, aim, cx);
        }
    }
    view::focus(&tab.ui, window, cx);
}

pub(super) fn switch(tab: &mut Tab, mode: Mode, window: &mut Window, cx: &mut Context<Tab>) {
    let reader = &mut tab.ui.reader;
    if reader.open.as_ref().is_none_or(|open| open.mode == mode || open.resolved.is_none()) {
        return;
    }
    (reader.contents, reader.looking) = (false, false);
    let kept = kept(reader);
    let Some(open) = reader.open.as_mut() else { return };
    match mode {
        Mode::Chapters => {
            if let Some(base) = open.trail.iter().position(Stop::based) {
                open.trail.truncate(base + 1);
                return back(tab, window, cx);
            }
            let trail = std::mem::take(&mut open.trail);
            open.chapters.left = kept.map(|kept| Left { kept, trail });
            if open.telling && open.walkthrough.is_some() {
                let aim = open.chapters.told.take().unwrap_or_else(|| Landing::Top.into());
                telling::turn(tab, aim);
                return view::focus(&tab.ui, window, cx);
            }
            let first = match &open.at {
                At::Commit(oid) => Some(oid.clone()),
                At::Together => None,
            };
            let at = open.chapters.at.clone().or(first).filter(|oid| open.listed(&At::Commit(oid.clone())));
            let aim = open.chapters.aim.take().filter(|_| open.chapters.at == at).unwrap_or_else(|| Landing::Top.into());
            let at = at.or_else(|| open.resolved.as_ref().and_then(|found| found.commits.first().cloned()));
            if let Some(oid) = at {
                chapters::turn(tab, oid, aim, cx);
            }
        }
        Mode::Files => {
            let aim = kept.map(|kept| kept.aim);
            open.put_by();
            if open.tells() { open.chapters.told = aim } else { open.chapters.aim = aim }
            match open.chapters.left.take() {
                Some(Left { kept, trail }) => {
                    open.trail = trail;
                    open.prune();
                    restore(tab, kept, cx);
                }
                None => {
                    let (at, list) = (open.first(), List::Text);
                    let kept = Kept { at, file: None, guest: None, view: open.view, plain: open.plain, aim: Landing::First.into(), list, returning: None };
                    restore(tab, kept, cx);
                }
            }
        }
    }
    view::focus(&tab.ui, window, cx);
}

impl State {
    pub(crate) fn mode(&self) -> Option<Mode> {
        self.open.as_ref().map(|open| open.mode)
    }

    pub(crate) fn steps_back(&self) -> usize {
        self.open.as_ref().map_or(0, |open| open.trail.len())
    }
}
