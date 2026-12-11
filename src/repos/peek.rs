use super::{Segment, managing};
use crate::{
    Tab,
    diff_doc::{self, DiffDoc, PatchState},
    overview::{self, Record},
    repository::{DiffOptions, Repository},
    settings, syntax,
    view::{DiffLayout, Ui},
};
use gpui::Context;
use std::{
    collections::hash_map::DefaultHasher,
    hash::{Hash, Hasher},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

const DEADLINE: Duration = Duration::from_secs(15);

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Peek {
    pub(crate) repository: PathBuf,
    pub(crate) path: String,
    pub(crate) staged: bool,
}

#[derive(Default)]
pub(crate) struct State {
    file: Option<Peek>,
    shown: Option<u64>,
}

struct Loaded {
    text: u64,
    doc: DiffDoc,
    layout: DiffLayout,
    rest: Vec<syntax::Request>,
    repo: Repository,
}

pub(crate) fn current(ui: &Ui) -> Option<&Peek> {
    let state = &ui.repos;
    state.peek.file.as_ref().filter(|file| {
        ui.diff_open && managing(ui) && state.segment == Segment::Repositories && state.focus.as_ref() == Some(&file.repository)
    })
}

pub(crate) fn showing(ui: &Ui) -> bool {
    current(ui).is_some()
}

pub(crate) fn held(ui: &Ui) -> bool {
    ui.repos.peek.file.is_some()
}

pub(crate) fn open(tab: &mut Tab, file: Peek, cx: &mut Context<Tab>) {
    if !managing(&tab.ui) || tab.ui.repos.segment != Segment::Repositories {
        return;
    }
    if current(&tab.ui) == Some(&file) {
        return;
    }
    tab.clear_diff();
    tab.ui.menu = None;
    tab.ui.repos.focus = Some(file.repository.clone());
    tab.ui.diff_title = file.path.clone();
    tab.ui.diff.state = PatchState::Loading;
    tab.ui.diff_open = true;
    tab.ui.repos.peek = State { file: Some(file), shown: None };
    load(tab, cx);
}

pub(crate) fn close(tab: &mut Tab) {
    if tab.ui.repos.peek.file.is_none() {
        return;
    }
    tab.ui.repos.peek = State::default();
    tab.ui.diff_open = false;
    tab.clear_diff();
}

pub(crate) fn reload(tab: &mut Tab, cx: &mut Context<Tab>) {
    tab.ui.repos.peek.shown = None;
    load(tab, cx);
}

pub(crate) fn refresh(tab: &mut Tab, cx: &mut Context<Tab>) {
    let Some(file) = tab.ui.repos.peek.file.clone() else { return };
    let listed = {
        let Some(Ok(read)) = tab.ui.repos.detail.as_ref().filter(|detail| detail.path == file.repository).map(|detail| &detail.read) else {
            return;
        };
        let on = |staged: bool| (if staged { &read.staged } else { &read.unstaged }).iter().any(|counted| counted.path == file.path);
        (on(file.staged), on(!file.staged))
    };
    match listed {
        (true, _) => load(tab, cx),
        (false, true) => open(tab, Peek { staged: !file.staged, ..file }, cx),
        (false, false) => close(tab),
    }
}

pub(crate) fn key(tab: &mut Tab, action: crate::navigate::Action, window: &mut gpui::Window, cx: &mut Context<Tab>) {
    use crate::navigate::Action as Nav;
    match action {
        Nav::Page(_) | Nav::Home | Nav::End => crate::navigate::scroll_patch(&tab.ui, action),
        Nav::Choose => super::dispatch(tab, super::Action::OpenFocused, window, cx),
        other => {
            let Some(how) = crate::navigate::how(other, 10) else { return };
            let files = super::panel::listed(&tab.ui);
            let at = files.iter().position(|file| current(&tab.ui) == Some(file));
            let Some(next) = crate::navigate::moved(at, files.len(), how) else { return };
            if let Some(file) = files.into_iter().nth(next) {
                open(tab, file, cx);
            }
        }
    }
    cx.notify();
}

fn load(tab: &mut Tab, cx: &mut Context<Tab>) {
    let Some(file) = tab.ui.repos.peek.file.clone() else { return };
    let (ticket, epoch) = (tab.diff_ticket, tab.epoch);
    let colour = settings::settings(cx).colour_code;
    let tab_width = tab.ui.diff_text.face.tab;
    let options = tab.ui.diff_options.request();
    let shown = tab.ui.repos.peek.shown;
    tab.ui.syntax.on = colour;
    let known = overview::shared(cx)
        .and_then(|model| model.read(cx).cache().record(&file.repository).and_then(Record::repository).cloned());
    let wanted = file.clone();
    Tab::work(
        cx,
        move || read(known, &wanted, options, colour, tab_width, shown),
        move |tab, result, cx| {
            if tab.epoch != epoch || tab.diff_ticket != ticket || tab.ui.repos.peek.file.as_ref() != Some(&file) {
                return;
            }
            match result {
                Ok(Some(loaded)) => show(tab, loaded, colour, tab_width, cx),
                Ok(None) => {}
                Err(error) if tab.ui.repos.peek.shown.is_none() => tab.ui.diff.state = PatchState::Unreadable(error),
                Err(_) => {}
            }
            cx.notify();
        },
    );
}

fn read(
    known: Option<Repository>,
    file: &Peek,
    options: DiffOptions,
    colour: bool,
    tab_width: usize,
    shown: Option<u64>,
) -> Result<Option<Loaded>, String> {
    let repo = match known {
        Some(repo) => repo,
        None => super::opened_quietly(&file.repository, Instant::now() + DEADLINE)?,
    };
    let path = Path::new(&file.path);
    let diff = repo.file_diff_with(path, file.staged, options)?;
    let mut hasher = DefaultHasher::new();
    (&diff.text, diff.truncated, options.whole_file, options.ignore_whitespace).hash(&mut hasher);
    let text = hasher.finish();
    if shown == Some(text) {
        return Ok(None);
    }
    let blobs = diff_doc::binary_blobs(&diff.text);
    let (sizes, working_size) = if blobs.is_empty() {
        Default::default()
    } else {
        let working_size = std::fs::symlink_metadata(repo.root.join(path))
            .ok()
            .filter(|metadata| !file.staged && !metadata.is_dir())
            .map(|metadata| metadata.len());
        (repo.object_sizes(&blobs).unwrap_or_default(), working_size)
    };
    let mut doc = DiffDoc::build(&diff_doc::Source {
        text: &diff.text,
        stageable: false,
        truncated: diff.truncated,
        sizes: &sizes,
        working_size,
        options,
    });
    let layout = DiffLayout::new(&doc, tab_width);
    let rest = if colour {
        let working = (!file.staged).then_some(repo.root.as_path());
        let wanted = syntax::requests(&doc, working);
        syntax::from_cache(&mut doc, wanted)
    } else {
        Vec::new()
    };
    Ok(Some(Loaded { text, doc, layout, rest, repo }))
}

fn show(tab: &mut Tab, loaded: Loaded, colour: bool, tab_width: usize, cx: &mut Context<Tab>) {
    let refreshed = tab.ui.repos.peek.shown.is_some();
    let offset = refreshed.then(|| tab.ui.diff_scroll.0.borrow().base_handle.offset());
    let shown_tab = tab.ui.diff_text.face.tab;
    let layout = if shown_tab == tab_width { loaded.layout } else { DiffLayout::new(&loaded.doc, shown_tab) };
    tab.ui.replace_diff(loaded.doc, layout);
    if let Some(offset) = offset {
        tab.ui.diff_scroll.0.borrow().base_handle.set_offset(offset);
    }
    tab.ui.repos.peek.shown = Some(loaded.text);
    crate::lines::reloaded(&mut tab.ui);
    crate::diff_select::reloaded(&mut tab.ui);
    if tab.ui.syntax.on == colour {
        syntax::run_in(tab, loaded.repo, loaded.rest, cx);
    }
}
