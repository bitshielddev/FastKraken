use super::{
    At, Scope, View,
    article::{Anchor, print},
    chapters,
    mark::Mark,
    places::Place,
    scope::Base,
    shelf::Keeping,
    state::{Due, List, Open, State},
    steer::Landing,
    trail::{self, Aim, Kept, Left, Mode, Stop},
};
use crate::{
    Tab,
    settings::{self, Memory},
    storage,
    view,
};
use gpui::{App, Context};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    cmp::Reverse,
    ffi::OsStr,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
    time::Duration,
};

const PLACES: usize = 64;
const HERE: usize = 12;
const SEEN: usize = 500;
const FARTHEST: f32 = 20_000.;
const PAUSE: Duration = Duration::from_millis(600);

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Passage {
    place: Place,
    y: f32,
    #[serde(default, deserialize_with = "storage::lenient")]
    mark: Mark,
    #[serde(default, deserialize_with = "storage::lenient")]
    anchor: Option<(Anchor, u32)>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Progress {
    worktree: Vec<u8>,
    scope: u64,
    noted: i64,
    #[serde(deserialize_with = "storage::lenient")]
    mode: Mode,
    #[serde(deserialize_with = "storage::lenient")]
    commit: Option<String>,
    #[serde(deserialize_with = "storage::lenient")]
    file: Option<Vec<u8>>,
    #[serde(deserialize_with = "storage::lenient")]
    view: View,
    #[serde(deserialize_with = "storage::lenient")]
    plain: bool,
    #[serde(deserialize_with = "storage::lenient")]
    passage: Option<Passage>,
    #[serde(deserialize_with = "storage::lenient")]
    chapter: Option<String>,
    #[serde(deserialize_with = "storage::lenient")]
    paragraph: Option<Passage>,
    #[serde(deserialize_with = "storage::lenient", skip_serializing_if = "std::ops::Not::not")]
    telling: bool,
    #[serde(deserialize_with = "storage::lenient", skip_serializing_if = "Option::is_none")]
    article: Option<(String, Option<Passage>)>,
    #[serde(deserialize_with = "storage::lenient_list")]
    seen: Vec<u64>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Seen(Vec<u64>);

impl Seen {
    fn note(&mut self, stamp: u64) {
        self.0.retain(|held| *held != stamp);
        self.0.push(stamp);
        let excess = self.0.len().saturating_sub(SEEN);
        self.0.drain(..excess);
    }
}

impl Passage {
    fn of(landing: Landing) -> Option<Self> {
        match landing {
            Landing::Place { place, y, mark } => Some(Self { place, y, mark, anchor: None }),
            Landing::Block { anchor, into, place, y, mark } => Some(Self { place, y, mark, anchor: Some((anchor, into)) }),
            Landing::Back { spot: Some((place, y)), .. } => Some(Self { place, y, mark: Mark::default(), anchor: None }),
            _ => None,
        }
    }

    fn landing(&self) -> Landing {
        let (place, mark) = (self.place, self.mark);
        let y = if self.y.is_finite() { self.y.clamp(-FARTHEST, FARTHEST) } else { 0. };
        match self.anchor {
            Some((anchor, into)) => Landing::Block { anchor, into, place, y, mark },
            None => Landing::Place { place, y, mark },
        }
    }
}

fn hex(name: &OsStr) -> String {
    name.as_bytes().iter().map(|byte| format!("{byte:02x}")).collect()
}

fn aimed(passage: Option<&Passage>) -> Aim {
    passage.map_or(Landing::Top, Passage::landing).into()
}

impl Scope {
    fn named(&self) -> u64 {
        print(&match self {
            Self::Branch { branch, base } => {
                let base = match base {
                    Base::Suggested => "suggested".to_owned(),
                    Base::Ref(name) => format!("ref {}", hex(name)),
                    Base::Commit(oid) => format!("commit {oid}"),
                };
                format!("branch {} from {base}", hex(branch))
            }
            Self::Pushed { place, old, new } => format!("pushed {old} {new} {place}"),
            Self::Commit(oid) => format!("one {oid}"),
            Self::Commits(oids) => format!("some {}", oids.iter().map(String::as_str).collect::<Vec<_>>().join(" ")),
        })
    }
}

impl Open {
    fn stamp(&self, path: &Path, from: Option<&Path>) -> Option<u64> {
        let (how, oid) = match &self.at {
            At::Commit(oid) => ("commit", oid),
            At::Together => {
                let Some(Ok(touched)) = &self.touched else { return None };
                let last = touched.iter().filter_map(|touches| touches.last());
                ("all", &last.clone().find(|touch| touch.path == path).or_else(|| last.clone().find(|touch| Some(touch.path.as_path()) == from))?.oid)
            }
        };
        Some(print(&format!("{how} {oid} {}", hex(path.as_os_str()))))
    }

    pub(super) fn note_file(&mut self) {
        let Some(file) = self.files().get(self.file_index().unwrap_or(usize::MAX)).filter(|_| self.guest.is_none()) else { return };
        if let Some(stamp) = self.stamp(&file.path, file.from.as_deref()) {
            self.seen.note(stamp);
        }
    }

    pub(super) fn note_chapter(&mut self) {
        if let Some(oid) = &self.chapters.at {
            self.seen.note(print(&format!("chapter {oid}")));
        }
    }

    pub(super) fn seen_file(&self, index: usize) -> bool {
        let stamp = self.files().get(index).and_then(|file| self.stamp(&file.path, file.from.as_deref()));
        stamp.is_some_and(|stamp| self.seen.0.contains(&stamp))
    }

    pub(super) fn seen_chapter(&self, oid: &str) -> bool {
        self.seen.0.contains(&print(&format!("chapter {oid}")))
    }
}

pub(super) fn of(reader: &State) -> Option<Progress> {
    let open = reader.open.as_ref()?;
    let unread = open.mode == Mode::Files && open.page.is_none() && open.reading;
    if open.resolved.is_none() || open.resume.is_some() || open.rebased || open.exact() || unread || open.root.as_os_str().is_empty() {
        return None;
    }
    let now = trail::kept(reader)?;
    let home = open.trail.iter().rev().find_map(|stop| match stop {
        Stop::File(kept) if kept.guest.is_none() => Some(&**kept),
        _ => None,
    });
    let (files, chapter) = match open.mode {
        Mode::Chapters => (open.chapters.left.as_ref().map(|left| &left.kept), if open.tells() { open.chapters.aim } else { Some(now.aim) }),
        Mode::Files => {
            let left = open.trail.iter().find_map(|stop| if let Stop::Chapter { aim, .. } = stop { Some(*aim) } else { None });
            (if now.guest.is_some() { home } else { Some(&now) }, left.or(open.chapters.aim))
        }
    };
    let told = if open.tells() { Some(now.aim) } else { open.trail.iter().find_map(|stop| if let Stop::Walkthrough { aim, .. } = stop { Some(*aim) } else { None }).or(open.chapters.told) };
    let article = open.walkthrough.as_ref().and_then(|told| if let Keeping::Here(id) = &told.kept { Some(id.clone()) } else { None });
    let commit = files.and_then(|kept| if let At::Commit(oid) = &kept.at { Some(oid.clone()) } else { None });
    Some(Progress {
        worktree: open.root.as_os_str().as_bytes().to_vec(),
        scope: open.scope.named(),
        noted: 0,
        mode: open.mode,
        commit,
        file: files.and_then(|kept| kept.file.as_ref()).map(|path| path.as_os_str().as_bytes().to_vec()),
        view: files.map_or(View::File, |kept| kept.view),
        plain: files.is_some_and(|kept| kept.plain),
        passage: files.and_then(|kept| Passage::of(kept.aim.landing)),
        chapter: open.chapters.at.clone(),
        paragraph: chapter.and_then(|aim| Passage::of(aim.landing)),
        telling: open.tells() && article.is_some(),
        article: article.map(|id| (id, told.and_then(|aim| Passage::of(aim.landing)))),
        seen: open.seen.0.clone(),
    })
}

fn note(progress: Progress, cx: &mut App) {
    let same = |held: &&Progress| held.worktree == progress.worktree && held.scope == progress.scope;
    let held = settings::memory(cx).and_then(|memory| memory.reading.iter().find(same));
    if held.is_some_and(|held| Progress { noted: 0, ..held.clone() } == progress) {
        return;
    }
    let now = view::now();
    Memory::update(cx, |memory| {
        memory.reading.retain(|held| !(held.worktree == progress.worktree && held.scope == progress.scope));
        memory.reading.insert(0, Progress { noted: now, ..progress });
        memory.reading = sanitized(std::mem::take(&mut memory.reading));
    });
}

pub(crate) fn sanitized(mut reading: Vec<Progress>) -> Vec<Progress> {
    let now = view::now();
    reading.retain(|held| !held.worktree.is_empty());
    reading.iter_mut().for_each(|held| held.noted = held.noted.min(now));
    reading.sort_by_key(|held| Reverse(held.noted));
    let mut kept: Vec<Progress> = Vec::new();
    for mut held in reading {
        let here = kept.iter().filter(|other| other.worktree == held.worktree);
        if kept.len() < PLACES && here.clone().count() < HERE && here.clone().all(|other| other.scope != held.scope) {
            let excess = held.seen.len().saturating_sub(SEEN);
            held.seen.drain(..excess);
            kept.push(held);
        }
    }
    kept
}

pub(crate) fn merged(ours: &Value, theirs: &Value) -> Value {
    let read = |value: &Value| storage::lenient_list::<_, Progress>(value.clone()).unwrap_or_default();
    let now = view::now();
    let misdated = |held: Progress| if held.noted > now { Progress { noted: 0, ..held } } else { held };
    let all = sanitized(read(ours)).into_iter().chain(read(theirs).into_iter().map(misdated)).collect();
    serde_json::to_value(sanitized(all)).unwrap_or_else(|_| ours.clone())
}

pub(crate) fn remember(tab: &mut Tab, cx: &mut Context<Tab>) {
    let parked = tab.ui.reader.parked.take();
    for progress in parked.into_iter().chain(of(&tab.ui.reader)) {
        note(progress, cx);
    }
}

pub(crate) fn watch(tab: &mut Tab, cx: &mut Context<Tab>) {
    let reader = &mut tab.ui.reader;
    let Some(rest) = reader.open.as_ref().and_then(|open| open.text.rest()) else { return };
    if reader.rested.as_ref().is_some_and(|(held, _)| *held == rest) {
        return;
    }
    let saving = cx.spawn(async move |tab, cx| {
        cx.background_executor().timer(PAUSE).await;
        let _ = tab.update(cx, remember);
    });
    reader.rested = Some((rest, saving));
}

pub(crate) fn unpark(tab: &mut Tab, cx: &mut Context<Tab>) {
    if let Some(progress) = tab.ui.reader.parked.take() {
        note(progress, cx);
    }
}

pub(super) fn resume(tab: &mut Tab, cx: &mut Context<Tab>) {
    let Some(root) = tab.repo.as_ref().map(|repo| repo.root.clone()) else { return };
    let Some(open) = tab.ui.reader.open.as_mut() else { return };
    let (name, worktree) = (open.scope.named(), root.as_os_str().as_bytes());
    let held = settings::memory(cx).and_then(|memory| memory.reading.iter().find(|held| held.worktree == worktree && held.scope == name)).cloned();
    open.seen = Seen(held.as_ref().map(|held| held.seen.clone()).unwrap_or_default());
    let telling = held.as_ref().is_some_and(|held| held.telling);
    open.due = telling.then_some(Due::Article);
    open.bookmark = held.as_ref().and_then(|held| held.article.as_ref()).map(|(id, passage)| (id.clone(), aimed(passage.as_ref())));
    open.resume = held;
    open.root = root;
}

pub(super) fn land(tab: &mut Tab, progress: Progress, default: At, cx: &mut Context<Tab>) {
    let Some(open) = tab.ui.reader.open.as_mut() else { return };
    let was = progress.commit.map_or(At::Together, At::Commit);
    let at = if open.listed(&was) { was } else { default };
    let file = progress.file.map(|path| PathBuf::from(OsStr::from_bytes(&path)));
    let aim = if file.is_some() { aimed(progress.passage.as_ref()) } else { Landing::First.into() };
    let kept = Kept { at, file, guest: None, view: progress.view, plain: progress.plain, aim, list: List::Text, returning: None };
    let chapter = progress.chapter.filter(|oid| open.listed(&At::Commit(oid.clone())));
    let aim = aimed(progress.paragraph.as_ref());
    match chapter {
        Some(oid) if progress.mode == Mode::Chapters => {
            open.chapters.left = Some(Left { kept, trail: Vec::new() });
            chapters::turn(tab, oid, aim, cx);
        }
        chapter => {
            (open.chapters.aim, open.chapters.at) = (chapter.is_some().then_some(aim), chapter);
            trail::restore(tab, kept, cx);
        }
    }
}
