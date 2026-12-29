use crate::{refs::Section, storage, sync::PullDefault, view::ColumnWidths, view::DiffMode};
use gpui::{App, Bounds, Global, Pixels, Window, WindowBounds, point, px, size};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::{
    ffi::OsStr,
    fs,
    num::NonZeroUsize,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
    sync::Mutex,
    time::Duration,
};

const SETTINGS: &str = "settings.json";
const MEMORY: &str = "state.json";
const LOCK: &str = "state.lock";
const PAUSE: Duration = Duration::from_millis(500);
const REPOSITORIES: usize = 64;
pub(crate) const RECENTS: usize = 30;
pub(crate) const FAVOURITES: usize = 99;
const NAMES: usize = 200;
pub(crate) const NAME_LENGTH: usize = 60;
pub(crate) const FETCH_MINUTES: u32 = 5;
pub(crate) const MAX_FETCH_MINUTES: u32 = 60;
pub(crate) const MIN_WINDOW: (f32, f32) = (860., 520.);
const WINDOW: [&str; 11] = [
    "window",
    "session",
    "last_repository",
    "tab_names",
    "overview",
    "overview_sides",
    "columns",
    "graph_columns",
    "zoom",
    "sidebar_hidden",
    "panel_hidden",
];

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(default)]
pub(crate) struct Settings {
    #[serde(deserialize_with = "storage::lenient")]
    pub(crate) diff_mode: DiffMode,
    pub(crate) show_ref_labels: bool,
    pub(crate) sidebar_hidden: bool,
    pub(crate) panel_hidden: bool,
    #[serde(default)]
    pub(crate) push_new_tags: bool,
    #[serde(default)]
    pub(crate) stash_in_the_way: bool,
    pub(crate) prune_on_fetch: bool,
    pub(crate) overview_checks_notices: bool,
    pub(crate) overview_system_alerts: bool,
    #[serde(deserialize_with = "storage::lenient")]
    pub(crate) default_branch: String,
    pub(crate) reopen_last: bool,
    #[serde(deserialize_with = "storage::lenient")]
    pub(crate) fetch_every: Option<u32>,
    #[serde(deserialize_with = "storage::lenient")]
    pub(crate) clone_folder: Option<Vec<u8>>,
    pub(crate) login_path: bool,
    #[serde(deserialize_with = "storage::lenient")]
    pub(crate) editor: Option<String>,
    #[serde(deserialize_with = "storage::lenient")]
    pub(crate) editor_command: String,
    #[serde(deserialize_with = "storage::lenient")]
    pub(crate) terminal: Option<String>,
    #[serde(deserialize_with = "storage::lenient")]
    pub(crate) diff_tool: Option<String>,
    #[serde(deserialize_with = "storage::lenient")]
    pub(crate) merge_tool: Option<String>,
    pub(crate) push_after_commit: bool,
    pub(crate) fill_from_template: bool,
    pub(crate) colour_code: bool,
    pub(crate) whole_file: bool,
    pub(crate) ignore_whitespace: bool,
    pub(crate) wrap_lines: bool,
    #[serde(deserialize_with = "storage::lenient")]
    pub(crate) diff_font: Option<String>,
    #[serde(deserialize_with = "storage::lenient")]
    pub(crate) diff_font_size: Option<u32>,
    #[serde(deserialize_with = "storage::lenient")]
    pub(crate) tab_width: Option<u32>,
    pub(crate) line_numbers: bool,
    #[serde(deserialize_with = "storage::lenient")]
    pub(crate) graph_columns: crate::columns::Layout,
    #[serde(deserialize_with = "storage::lenient_list")]
    pub(crate) hidden_sections: Vec<Section>,
    pub(crate) commit_bodies: bool,
    #[serde(deserialize_with = "storage::lenient")]
    pub(crate) file_list_mode: crate::file_list::Mode,
    #[serde(deserialize_with = "storage::lenient")]
    pub(crate) file_list_sort: crate::file_list::Sort,
    #[serde(deserialize_with = "storage::lenient_list")]
    pub(crate) profiles: Vec<crate::profiles::Profile>,
    #[serde(deserialize_with = "storage::lenient")]
    pub(crate) git_program: crate::engine::GitProgram,
    #[serde(deserialize_with = "storage::lenient")]
    pub(crate) ssh_command: String,
    #[serde(deserialize_with = "storage::lenient")]
    pub(crate) appearance: crate::appearance::Choice,
    #[serde(deserialize_with = "storage::lenient")]
    pub(crate) contrast: crate::appearance::Contrast,
    #[serde(deserialize_with = "storage::lenient")]
    pub(crate) zoom: Option<u16>,
    #[serde(deserialize_with = "storage::lenient")]
    pub(crate) dates: crate::appearance::Dates,
    #[serde(deserialize_with = "storage::lenient")]
    pub(crate) pictures: crate::photos::Pictures,
    #[serde(deserialize_with = "storage::lenient")]
    pub(crate) row_tint: crate::appearance::Tint,
    #[serde(deserialize_with = "storage::lenient")]
    pub(crate) notices: crate::appearance::Corner,
    #[serde(deserialize_with = "storage::lenient")]
    pub(crate) toolbar: crate::appearance::Toolbar,
    pub(crate) label_highlight: bool,
    pub(crate) check_updates: bool,
    pub(crate) check_spelling: bool,
    #[serde(deserialize_with = "storage::lenient")]
    pub(crate) reader: crate::reader::Look,
    #[serde(deserialize_with = "storage::lenient")]
    #[serde(skip_serializing_if = "crate::reader::Format::is_default")]
    pub(crate) walkthrough: crate::reader::Format,
    #[serde(deserialize_with = "storage::lenient")]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) walkthrough_file_limit: Option<NonZeroUsize>,
    #[serde(deserialize_with = "storage::lenient")]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) walkthrough_way: Option<crate::reader::Way>,
    #[serde(deserialize_with = "storage::lenient")]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) walkthrough_model: Option<String>,
    #[serde(deserialize_with = "storage::lenient")]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) browser_port: Option<u16>,
}

impl Settings {
    pub(crate) fn default_branch(&self) -> String {
        match self.default_branch.trim() {
            "" => "main".to_owned(),
            name => name.to_owned(),
        }
    }

    pub(crate) fn fetch_minutes(&self) -> u32 {
        self.fetch_every.unwrap_or(FETCH_MINUTES).min(MAX_FETCH_MINUTES)
    }

    pub(crate) fn walkthrough_files(&self) -> usize {
        self.walkthrough_file_limit.map_or(crate::reader::LIMITS.files, NonZeroUsize::get)
    }

    pub(crate) fn clone_folder(&self) -> Option<PathBuf> {
        self.clone_folder.as_ref().map(|bytes| PathBuf::from(OsStr::from_bytes(bytes)))
    }
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            diff_mode: DiffMode::default(),
            show_ref_labels: true,
            sidebar_hidden: false,
            panel_hidden: false,
            push_new_tags: false,
            stash_in_the_way: false,
            prune_on_fetch: true,
            overview_checks_notices: true,
            overview_system_alerts: false,
            default_branch: "main".to_owned(),
            reopen_last: true,
            fetch_every: None,
            clone_folder: None,
            login_path: true,
            editor: None,
            editor_command: String::new(),
            terminal: None,
            diff_tool: None,
            merge_tool: None,
            push_after_commit: false,
            fill_from_template: true,
            colour_code: true,
            whole_file: false,
            ignore_whitespace: false,
            wrap_lines: false,
            diff_font: None,
            diff_font_size: None,
            tab_width: None,
            line_numbers: true,
            graph_columns: crate::columns::Layout::default(),
            hidden_sections: Vec::new(),
            commit_bodies: false,
            file_list_mode: crate::file_list::Mode::default(),
            file_list_sort: crate::file_list::Sort::default(),
            profiles: Vec::new(),
            git_program: crate::engine::GitProgram::Bundled,
            ssh_command: String::new(),
            appearance: crate::appearance::Choice::default(),
            contrast: crate::appearance::Contrast::default(),
            zoom: None,
            dates: crate::appearance::Dates::default(),
            pictures: crate::photos::Pictures::default(),
            row_tint: crate::appearance::Tint::default(),
            notices: crate::appearance::Corner::default(),
            toolbar: crate::appearance::Toolbar::default(),
            label_highlight: true,
            check_updates: false,
            check_spelling: true,
            reader: crate::reader::Look::default(),
            walkthrough: crate::reader::Format::default(),
            walkthrough_file_limit: None,
            walkthrough_way: None,
            walkthrough_model: None,
            browser_port: None,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize)]
#[serde(default)]
pub(crate) struct Memory {
    #[serde(deserialize_with = "storage::lenient")]
    pub(crate) window: Option<Frame>,
    pub(crate) last_repository: Option<Vec<u8>>,
    #[serde(deserialize_with = "storage::lenient_list")]
    pub(crate) session: Vec<Vec<u8>>,
    #[serde(deserialize_with = "storage::lenient")]
    pub(crate) columns: Option<ColumnWidths>,
    #[serde(deserialize_with = "storage::lenient_list")]
    pub(crate) repositories: Vec<RepoView>,
    #[serde(deserialize_with = "storage::lenient_list")]
    pub(crate) recents: Vec<Recent>,
    #[serde(deserialize_with = "storage::lenient")]
    pub(crate) clone_parent: Option<Vec<u8>>,
    #[serde(deserialize_with = "storage::lenient")]
    pub(crate) updates_checked: Option<i64>,
    #[serde(deserialize_with = "storage::lenient")]
    pub(crate) last_version: Option<String>,
    #[serde(deserialize_with = "storage::lenient")]
    pub(crate) hints_seen: Option<Vec<String>>,
    #[serde(deserialize_with = "storage::lenient")]
    pub(crate) report_seen: Option<String>,
    #[serde(deserialize_with = "storage::lenient_list")]
    pub(crate) favourites: Vec<Vec<u8>>,
    #[serde(deserialize_with = "storage::lenient_list")]
    pub(crate) names: Vec<Named>,
    #[serde(deserialize_with = "storage::lenient_list")]
    pub(crate) tab_names: Vec<Named>,
    #[serde(deserialize_with = "storage::lenient")]
    pub(crate) projects: Option<Vec<u8>>,
    #[serde(deserialize_with = "storage::lenient_list")]
    pub(crate) collections: Vec<crate::collections::Collection>,
    #[serde(deserialize_with = "storage::lenient")]
    pub(crate) overview: Option<Pinned>,
    #[serde(deserialize_with = "storage::lenient")]
    pub(crate) overview_sides: Option<crate::repos::table::Sides>,
    #[serde(deserialize_with = "storage::lenient_list")]
    pub(crate) fetched: Vec<crate::overview::fetch::Fetched>,
    #[serde(deserialize_with = "storage::lenient_list")]
    pub(crate) activity: Vec<crate::repos::activity::Saved>,
    #[serde(deserialize_with = "storage::lenient_list")]
    pub(crate) reading: Vec<crate::reader::progress::Progress>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default)]
pub(crate) struct Pinned {
    #[serde(deserialize_with = "storage::lenient")]
    pub(crate) shown: String,
    #[serde(deserialize_with = "storage::lenient")]
    pub(crate) collection: Option<u64>,
    #[serde(deserialize_with = "storage::lenient")]
    pub(crate) front: bool,
    #[serde(deserialize_with = "storage::lenient")]
    #[serde(skip_serializing_if = "crate::repos::Segment::is_default")]
    pub(crate) segment: crate::repos::Segment,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize)]
#[serde(default)]
pub(crate) struct Named {
    pub(crate) path: Vec<u8>,
    pub(crate) name: String,
}


#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize)]
#[serde(default)]
pub(crate) struct Recent {
    pub(crate) path: Vec<u8>,
    pub(crate) name: String,
    pub(crate) opened: i64,
}

impl Recent {
    pub(crate) fn path(&self) -> PathBuf {
        PathBuf::from(OsStr::from_bytes(&self.path))
    }
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize)]
#[serde(default)]
pub(crate) struct RepoView {
    pub(crate) directory: Vec<u8>,
    #[serde(deserialize_with = "storage::lenient_list")]
    pub(crate) closed: Vec<Section>,
    pub(crate) folded: Vec<String>,
    #[serde(deserialize_with = "storage::lenient")]
    pub(crate) pull: Option<PullDefault>,
    #[serde(deserialize_with = "storage::lenient")]
    pub(crate) merge: Option<crate::merge::Mode>,
    #[serde(deserialize_with = "storage::lenient")]
    pub(crate) push_after: Option<bool>,
    #[serde(deserialize_with = "storage::lenient")]
    pub(crate) graph: Option<crate::graph_view::GraphView>,
    #[serde(deserialize_with = "storage::lenient")]
    pub(crate) journal: Option<crate::journal::Stored>,
    #[serde(deserialize_with = "storage::lenient_map")]
    pub(crate) journals: std::collections::BTreeMap<String, crate::journal::Stored>,
    #[serde(deserialize_with = "storage::lenient")]
    pub(crate) update_submodules: Option<bool>,
    #[serde(deserialize_with = "storage::lenient")]
    pub(crate) offer_initialise: Option<bool>,
}

impl RepoView {
    fn is_blank(&self) -> bool {
        *self == Self { directory: self.directory.clone(), ..Self::default() }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum FrameMode {
    #[default]
    Windowed,
    Maximized,
    Fullscreen,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize)]
#[serde(default)]
pub(crate) struct Frame {
    pub(crate) display: Option<String>,
    pub(crate) x: f32,
    pub(crate) y: f32,
    pub(crate) width: f32,
    pub(crate) height: f32,
    #[serde(deserialize_with = "storage::lenient")]
    pub(crate) mode: FrameMode,
}

impl Frame {
    pub(crate) fn new(bounds: WindowBounds, display: Option<String>) -> Self {
        let (mode, frame) = match bounds {
            WindowBounds::Windowed(b) => (FrameMode::Windowed, b),
            WindowBounds::Maximized(b) => (FrameMode::Maximized, b),
            WindowBounds::Fullscreen(b) => (FrameMode::Fullscreen, b),
        };
        Self {
            display,
            x: frame.origin.x.into(),
            y: frame.origin.y.into(),
            width: frame.size.width.into(),
            height: frame.size.height.into(),
            mode,
        }
    }

    pub(crate) fn place<D>(
        &self,
        displays: impl IntoIterator<Item = (D, Option<String>, Bounds<Pixels>)>,
        primary: Option<(D, Bounds<Pixels>)>,
    ) -> Option<(D, WindowBounds)> {
        let numbers = [self.x, self.y, self.width, self.height];
        if numbers.iter().any(|n| !n.is_finite()) {
            return None;
        }
        let (display, screen) = match &self.display {
            Some(uuid) => displays
                .into_iter()
                .find(|(_, id, _)| id.as_ref() == Some(uuid))
                .map(|(display, _, screen)| (display, screen))?,
            None => primary?,
        };
        let (screen_w, screen_h) = (f32::from(screen.size.width), f32::from(screen.size.height));
        let (least_w, least_h) = crate::zoom::min_window();
        let least_w = least_w.min(screen_w.max(MIN_WINDOW.0));
        let least_h = least_h.min(screen_h.max(MIN_WINDOW.1));
        let width = self.width.max(least_w).min(screen_w.max(least_w));
        let height = self.height.max(least_h).min(screen_h.max(least_h));
        let visible = (self.x + width).min(screen_w) - self.x.max(0.);
        if visible < 120. || self.y < -1. || self.y > screen_h - 40. {
            return None;
        }
        let frame = Bounds::new(point(px(self.x), px(self.y)), size(px(width), px(height)));
        Some((
            display,
            match self.mode {
                FrameMode::Windowed => WindowBounds::Windowed(frame),
                FrameMode::Maximized => WindowBounds::Maximized(frame),
                FrameMode::Fullscreen => WindowBounds::Fullscreen(frame),
            },
        ))
    }
}

fn key(common_dir: &Path) -> Vec<u8> {
    common_dir.as_os_str().as_bytes().to_vec()
}

impl Memory {
    pub(crate) fn repo(&self, common_dir: &Path) -> Option<&RepoView> {
        let key = key(common_dir);
        self.repositories.iter().find(|view| view.directory == key)
    }

    pub(crate) fn change_repo(&mut self, common_dir: &Path, change: impl FnOnce(&mut RepoView)) {
        let key = key(common_dir);
        let mut view = match self.repositories.iter().position(|view| view.directory == key) {
            Some(index) => self.repositories.remove(index),
            None => RepoView {
                directory: key,
                ..RepoView::default()
            },
        };
        change(&mut view);
        if !view.is_blank() {
            self.repositories.push(view);
        }
        let excess = self.repositories.len().saturating_sub(REPOSITORIES);
        self.repositories.drain(..excess);
    }

    pub(crate) fn last_repository(&self) -> Option<PathBuf> {
        self.last_repository
            .as_ref()
            .map(|bytes| PathBuf::from(OsStr::from_bytes(bytes)))
    }

    pub(crate) fn session(&self) -> Vec<PathBuf> {
        if self.session.is_empty() {
            return self.last_repository().into_iter().collect();
        }
        self.session.iter().map(|bytes| PathBuf::from(OsStr::from_bytes(bytes))).collect()
    }

    pub(crate) fn set_session(&mut self, open: &[PathBuf], front: Option<&Path>) {
        self.session = open.iter().map(|root| root.as_os_str().as_bytes().to_vec()).collect();
        self.last_repository = front.map(|root| root.as_os_str().as_bytes().to_vec());
    }

    pub(crate) fn add_recent(&mut self, root: &Path, now: i64) {
        let path = root.as_os_str().as_bytes().to_vec();
        self.recents.retain(|recent| recent.path != path);
        let name = root.file_name().unwrap_or(root.as_os_str()).to_string_lossy().into_owned();
        self.recents.insert(0, Recent { path, name, opened: now });
        self.recents.truncate(RECENTS);
    }

    pub(crate) fn is_recent(&self, path: &Path) -> bool {
        let path = path.as_os_str().as_bytes();
        self.recents.iter().any(|recent| recent.path == path)
    }

    pub(crate) fn remove_recent(&mut self, path: &Path) {
        let path = path.as_os_str().as_bytes();
        self.recents.retain(|recent| recent.path != path);
    }

    pub(crate) fn clear_recents(&mut self) -> Vec<Recent> {
        std::mem::take(&mut self.recents)
    }

    pub(crate) fn restore_recents(&mut self, earlier: Vec<Recent>) {
        for recent in earlier {
            if !self.recents.iter().any(|kept| kept.path == recent.path) {
                self.recents.push(recent);
            }
        }
        self.recents.truncate(RECENTS);
    }

    pub(crate) fn set_clone_parent(&mut self, parent: &Path) {
        self.clone_parent = Some(parent.as_os_str().as_bytes().to_vec());
    }

    pub(crate) fn clone_parent(&self) -> Option<PathBuf> {
        self.clone_parent.as_ref().map(|bytes| PathBuf::from(OsStr::from_bytes(bytes)))
    }

    pub(crate) fn favourites(&self) -> Vec<PathBuf> {
        self.favourites.iter().map(|bytes| PathBuf::from(OsStr::from_bytes(bytes))).collect()
    }

    pub(crate) fn is_favourite(&self, path: &Path) -> bool {
        let path = path.as_os_str().as_bytes();
        self.favourites.iter().any(|kept| kept == path)
    }

    pub(crate) fn set_favourite(&mut self, path: &Path, favourite: bool) -> bool {
        let bytes = path.as_os_str().as_bytes().to_vec();
        self.favourites.retain(|kept| *kept != bytes);
        if favourite {
            if self.favourites.len() >= FAVOURITES {
                return false;
            }
            self.favourites.push(bytes);
        }
        true
    }

    pub(crate) fn name_of(&self, path: &Path) -> Option<&str> {
        named(&self.names, path)
    }

    pub(crate) fn set_name(&mut self, path: &Path, name: Option<&str>) {
        rename(&mut self.names, path, name);
        let excess = self.names.len().saturating_sub(NAMES);
        self.names.drain(..excess);
    }

    pub(crate) fn tab_name_of(&self, path: &Path) -> Option<&str> {
        named(&self.tab_names, path)
    }

    pub(crate) fn set_tab_names(&mut self, names: &[(PathBuf, String)]) {
        self.tab_names = names
            .iter()
            .map(|(path, name)| Named { path: path.as_os_str().as_bytes().to_vec(), name: name.clone() })
            .collect();
    }

    pub(crate) fn projects(&self) -> Option<PathBuf> {
        self.projects.as_ref().map(|bytes| PathBuf::from(OsStr::from_bytes(bytes)))
    }

    pub(crate) fn set_projects(&mut self, folder: Option<&Path>) {
        self.projects = folder.map(|folder| folder.as_os_str().as_bytes().to_vec());
    }
}

pub(crate) fn tidy_name(name: &str) -> Option<String> {
    let name: String = name.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
    (!name.is_empty()).then(|| name.chars().take(NAME_LENGTH).collect())
}

fn named<'a>(names: &'a [Named], path: &Path) -> Option<&'a str> {
    let path = path.as_os_str().as_bytes();
    names.iter().find(|named| named.path == path).map(|named| named.name.as_str())
}

fn rename(names: &mut Vec<Named>, path: &Path, name: Option<&str>) {
    let bytes = path.as_os_str().as_bytes().to_vec();
    names.retain(|named| named.path != bytes);
    if let Some(name) = name.and_then(tidy_name) {
        names.push(Named { path: bytes, name });
    }
}

struct Store {
    dir: Option<PathBuf>,
    settings: Settings,
    memory: Memory,
    generation: u64,
    written: u64,
    startup_notice: Option<String>,
}

impl Global for Store {}

struct Written {
    generation: u64,
    base: Option<(Settings, Memory)>,
}

static WRITTEN: Mutex<Written> = Mutex::new(Written { generation: 0, base: None });

pub(crate) fn serving() -> bool {
    #[cfg(test)]
    if tests::SERVING.get() {
        return true;
    }
    #[cfg(feature = "remote")]
    if crate::serve::active() {
        return true;
    }
    false
}

pub(crate) fn load(dir: Option<PathBuf>, cx: &mut App) {
    let (settings, memory, notice) = match &dir {
        Some(dir) => read(dir),
        None => (Settings::default(), Memory::default(), None),
    };
    let written = {
        let mut written = WRITTEN.lock().unwrap_or_else(|e| e.into_inner());
        written.base = Some((settings.clone(), memory.clone()));
        written.generation
    };
    cx.set_global(Store {
        dir,
        settings,
        memory,
        generation: written,
        written,
        startup_notice: notice,
    });
    crate::appearance::start(cx);
    crate::zoom::start(cx);
    crate::photos::start(cx);
    crate::guide::start(cx);
}

fn read(dir: &Path) -> (Settings, Memory, Option<String>) {
    let (mut settings, first) = storage::load_or_set_aside::<Settings>(dir, SETTINGS);
    settings.graph_columns = settings.graph_columns.sanitized();
    settings.reader = settings.reader.sanitized();
    let (mut memory, second) = storage::load_or_set_aside::<Memory>(dir, MEMORY);
    memory.columns = memory.columns.map(ColumnWidths::sanitized);
    memory.overview_sides = memory.overview_sides.map(crate::repos::table::Sides::sanitized);
    memory.collections = crate::collections::sanitized(std::mem::take(&mut memory.collections));
    memory.reading = crate::reader::progress::sanitized(std::mem::take(&mut memory.reading));
    let notice = match (first, second) {
        (Some(a), Some(b)) => Some(format!("{a} {b}")),
        (a, b) => a.or(b),
    };
    (settings, memory, notice)
}

pub(crate) fn reload(dir: &Path) -> Memory {
    read(dir).1
}

pub(crate) fn settings(cx: &App) -> Settings {
    cx.try_global::<Store>()
        .map(|store| store.settings.clone())
        .unwrap_or_default()
}

pub(crate) fn peek<R>(cx: &App, look: impl FnOnce(&Settings) -> R) -> R {
    match cx.try_global::<Store>() {
        Some(store) => look(&store.settings),
        None => look(&Settings::default()),
    }
}

pub(crate) fn folder(cx: &App) -> Option<PathBuf> {
    cx.try_global::<Store>().and_then(|store| store.dir.clone())
}

pub(crate) fn observe_memory<T: 'static>(
    cx: &mut gpui::Context<T>,
    changed: impl FnMut(&mut T, &mut gpui::Context<T>) + 'static,
) -> gpui::Subscription {
    cx.observe_global::<Store>(changed)
}

pub(crate) fn memory(cx: &App) -> Option<&Memory> {
    cx.try_global::<Store>().map(|store| &store.memory)
}

pub(crate) fn on_disk(cx: &App) -> bool {
    cx.try_global::<Store>().is_some_and(|store| store.dir.is_some())
}

pub(crate) fn tell_at_startup(cx: &mut App, notice: String) {
    if cx.has_global::<Store>() {
        let store = cx.global_mut::<Store>();
        store.startup_notice = Some(match store.startup_notice.take() {
            Some(earlier) => format!("{earlier} {notice}"),
            None => notice,
        });
    }
}

pub(crate) fn take_startup_notice(cx: &mut App) -> Option<String> {
    if !cx.has_global::<Store>() {
        return None;
    }
    cx.global_mut::<Store>().startup_notice.take()
}

impl Settings {
    pub(crate) fn update(cx: &mut App, change: impl FnOnce(&mut Settings)) {
        change_store(cx, |store| change(&mut store.settings));
    }
}

impl Memory {
    pub(crate) fn update(cx: &mut App, change: impl FnOnce(&mut Memory)) {
        change_store(cx, |store| change(&mut store.memory));
    }
}

pub(crate) fn remember_window(window: &Window, cx: &mut App) {
    let display = window
        .display(cx)
        .and_then(|display| display.uuid().ok())
        .map(|uuid| uuid.to_string());
    let frame = Frame::new(window.window_bounds(), display);
    Memory::update(cx, |memory| memory.window = Some(frame));
}

pub(crate) fn placement(cx: &App) -> Option<(gpui::DisplayId, WindowBounds)> {
    let frame = memory(cx)?.window.as_ref()?;
    let displays = cx
        .displays()
        .into_iter()
        .map(|d| (d.id(), d.uuid().ok().map(|uuid| uuid.to_string()), d.bounds()));
    let primary = cx.primary_display().map(|display| (display.id(), display.bounds()));
    frame.place(displays, primary)
}

fn change_store(cx: &mut App, change: impl FnOnce(&mut Store)) {
    if !cx.has_global::<Store>() {
        return;
    }
    let store = cx.global_mut::<Store>();
    let before = (store.settings.clone(), store.memory.clone());
    change(store);
    if before == (store.settings.clone(), store.memory.clone()) || store.dir.is_none() {
        return;
    }
    store.generation += 1;
    let generation = store.generation;
    cx.spawn(async move |cx| {
        cx.background_executor().timer(PAUSE).await;
        let _ = cx.update(|cx| save(cx, generation, false));
    })
    .detach();
}

fn save(cx: &mut App, generation: u64, now: bool) {
    let Some(store) = cx.try_global::<Store>() else {
        return;
    };
    if store.generation != generation || (!now && store.written >= generation) {
        return;
    }
    let Some(dir) = store.dir.clone() else {
        return;
    };
    let snapshot = (store.settings.clone(), store.memory.clone());
    cx.global_mut::<Store>().written = generation;
    let write = move || {
        let mut written = WRITTEN.lock().unwrap_or_else(|e| e.into_inner());
        if written.generation >= generation {
            return;
        }
        match write_files(&dir, &snapshot.0, &snapshot.1, written.base.as_ref()) {
            Ok(()) => written.base = Some(snapshot),
            Err(err) => eprintln!("FastKraken could not save its settings: {err}"),
        }
        written.generation = generation;
    };
    if now {
        write();
    } else {
        cx.background_executor().spawn(async move { write() }).detach();
    }
}

fn write_files(
    dir: &Path,
    settings: &Settings,
    memory: &Memory,
    base: Option<&(Settings, Memory)>,
) -> Result<(), String> {
    let _guard = storage::lock(dir, LOCK)?;
    let settings = merged(dir, SETTINGS, settings, base.map(|base| &base.0))?;
    storage::write(dir, SETTINGS, "settings", &settings)?;
    let memory = merged(dir, MEMORY, memory, base.map(|base| &base.1))?;
    storage::write(dir, MEMORY, "remembered state", &memory)
}

fn merged<T: Serialize>(
    dir: &Path,
    name: &str,
    ours: &T,
    base: Option<&T>,
) -> Result<Value, String> {
    let object = |value: Value| match value {
        Value::Object(map) => map,
        _ => Map::new(),
    };
    let ours = object(serde_json::to_value(ours).map_err(|e| e.to_string())?);
    let base = match base {
        Some(base) => Some(object(serde_json::to_value(base).map_err(|e| e.to_string())?)),
        None => None,
    };
    let mut file = fs::read(dir.join(name))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .map(object)
        .unwrap_or_default();
    let serving = serving();
    for (key, value) in ours {
        if serving && WINDOW.contains(&key.as_str()) {
            continue;
        }
        let before = base.as_ref().and_then(|base| base.get(&key));
        let value = match (key.as_str(), file.get(&key)) {
            (_, None) => value,
            ("repositories", Some(theirs)) => repositories(&value, before, theirs),
            ("recents", Some(theirs)) => recents(&value, before, theirs),
            ("collections", Some(theirs)) => crate::collections::merged(&value, before, theirs),
            ("fetched", Some(theirs)) => crate::overview::fetch::merged(&value, theirs),
            ("reading", Some(theirs)) => crate::reader::progress::merged(&value, theirs),
            ("activity", Some(theirs)) => crate::repos::activity::merged(&value, theirs),
            (_, Some(theirs)) if before == Some(&value) => theirs.clone(),
            _ => value,
        };
        file.insert(key, value);
    }
    Ok(Value::Object(file))
}

fn repositories(ours: &Value, before: Option<&Value>, theirs: &Value) -> Value {
    let (Some(ours), Some(theirs)) = (ours.as_array(), theirs.as_array()) else {
        return ours.clone();
    };
    let before = before.and_then(Value::as_array).cloned().unwrap_or_default();
    let key = |entry: &Value| entry.get("directory").cloned();
    let of = |list: &[Value], entry: &Value| list.iter().find(|other| key(other) == key(entry)).cloned();
    let mut merged = theirs.clone();
    for old in &before {
        if of(ours, old).is_none() {
            merged.retain_mut(|entry| {
                if key(entry) != key(old) {
                    return true;
                }
                *entry = repository(&blank(old), old, entry);
                RepoView::deserialize(&*entry).is_ok_and(|view| !view.is_blank())
            });
        }
    }
    for entry in ours {
        if !before.contains(entry) {
            let other = of(&merged, entry).filter(|other| RepoView::deserialize(other).is_ok());
            merged.retain(|other| key(other) != key(entry));
            merged.push(match other {
                Some(other) => repository(entry, &of(&before, entry).unwrap_or_else(|| blank(entry)), &other),
                None => own_journals(entry),
            });
        }
    }
    let excess = merged.len().saturating_sub(REPOSITORIES);
    merged.drain(..excess);
    Value::Array(merged)
}

fn blank(entry: &Value) -> Value {
    let mut blank = serde_json::to_value(RepoView::default()).unwrap_or_default();
    blank["directory"] = entry["directory"].clone();
    blank
}

fn repository(ours: &Value, before: &Value, theirs: &Value) -> Value {
    let mut merged = changed(ours, before, theirs);
    merged["journals"] = changed(&ours["journals"], &before["journals"], &theirs["journals"]);
    merged
}

fn changed(ours: &Value, before: &Value, theirs: &Value) -> Value {
    let fields = |value: &Value| value.as_object().cloned().unwrap_or_default();
    let (ours, before, mut merged) = (fields(ours), fields(before), fields(theirs));
    merged.retain(|key, _| ours.contains_key(key) || !before.contains_key(key));
    for (key, value) in ours {
        if before.get(&key) != Some(&value) {
            merged.insert(key, value);
        }
    }
    Value::Object(merged)
}

fn own_journals(entry: &Value) -> Value {
    let mut entry = entry.clone();
    if let Some(journals) = entry.get_mut("journals").and_then(Value::as_object_mut) {
        journals.retain(|space, _| crate::journal::owns(space));
    }
    if !crate::journal::owns(crate::journal::MAIN_WORKTREE) {
        entry["journal"] = Value::Null;
    }
    entry
}

fn recents(ours: &Value, before: Option<&Value>, theirs: &Value) -> Value {
    if !theirs.is_array() {
        return ours.clone();
    }
    let listed = |value: &Value| storage::lenient_list::<_, Recent>(value.clone()).unwrap_or_default();
    let (mut merged, before, theirs) = (listed(ours), before.map(listed).unwrap_or_default(), listed(theirs));
    merged.retain(|recent| !before.contains(recent) || theirs.iter().any(|other| other.path == recent.path));
    for other in theirs {
        if before.contains(&other) || merged.iter().any(|recent| recent.path == other.path && recent.opened >= other.opened) {
            continue;
        }
        merged.retain(|recent| recent.path != other.path);
        let at = merged.iter().position(|recent| recent.opened < other.opened).unwrap_or(merged.len());
        merged.insert(at, other);
    }
    merged.truncate(RECENTS);
    serde_json::to_value(merged).unwrap_or_default()
}

pub(crate) fn flush(cx: &mut App) {
    let Some(generation) = cx.try_global::<Store>().map(|store| store.generation) else {
        return;
    };
    save(cx, generation, true);
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::{repository::tests::Fixture, storage::tests::Folder};
    use std::{cell::Cell, fs};

    thread_local! {
        pub(super) static SERVING: Cell<bool> = const { Cell::new(false) };
    }

    pub(crate) fn while_serving<R>(run: impl FnOnce() -> R) -> R {
        SERVING.set(true);
        let result = run();
        SERVING.set(false);
        result
    }

    fn sample_memory() -> Memory {
        let mut memory = Memory {
            window: Some(Frame {
                display: Some("3C1F6A2E-0000-4000-8000-00000000CAFE".into()),
                x: 80.,
                y: 40.,
                width: 1300.,
                height: 820.,
                mode: FrameMode::Maximized,
            }),
            last_repository: Some(b"/tmp/Cedar".to_vec()),
            session: vec![b"/tmp/Oak".to_vec(), b"/tmp/Cedar".to_vec()],
            columns: Some(ColumnWidths::new(240., 330.)),
            repositories: Vec::new(),
            recents: Vec::new(),
            clone_parent: Some(b"/tmp/clones".to_vec()),
            updates_checked: Some(1_795_000_200),
            last_version: Some("0.8.0".into()),
            hints_seen: Some(vec!["menus".into()]),
            report_seen: Some("crash-20261126-101500.txt".into()),
            favourites: vec![b"/tmp/Cedar".to_vec()],
            names: vec![Named { path: b"/tmp/Oak".to_vec(), name: "Oak (work)".into() }],
            tab_names: vec![Named { path: b"/tmp/Cedar".to_vec(), name: "Review".into() }],
            projects: Some(b"/tmp/projects".to_vec()),
            collections: Vec::new(),
            overview: Some(Pinned {
                shown: "collection".into(), collection: Some(7), front: true, segment: crate::repos::Segment::Activity,
            }),
            overview_sides: Some(crate::repos::table::Sides { sidebar: 260., panel: 520. }),
            fetched: vec![crate::overview::fetch::Fetched {
                dir: b"/tmp/Cedar/.git".to_vec(),
                at: Some(1_795_000_100),
                tried: Some(1_795_000_160),
                trouble: Some(crate::overview::fetch::Trouble::Offline { host: Some("github.com".into()) }),
                failures: 1,
                noted: 1_795_000_160,
            }],
            activity: Vec::new(),
            reading: vec![place_read("/tmp/Cedar", 1_795_000_170)],
        };
        crate::collections::make(&mut memory.collections, 7, "Cedar platform", Some(Path::new("/tmp/cedar")), &[PathBuf::from("/tmp/cedar/api")]).unwrap();
        memory.add_recent(Path::new("/tmp/Oak"), 1_795_000_000);
        memory.add_recent(Path::new("/tmp/Cedar"), 1_795_000_100);
        memory.change_repo(Path::new("/tmp/Cedar/.git"), |view| {
            view.closed = vec![Section::Tags, Section::Stashes];
            view.folded = vec!["origin".into(), "feature".into()];
        });
        memory.change_repo(Path::new("/tmp/Oak/.git"), |view| {
            view.pull = Some(PullDefault { fetch: false, strategy: crate::sync::Strategy::Rebase });
        });
        memory.change_repo(Path::new("/tmp/Elm/.git"), |view| view.merge = Some(crate::merge::Mode::Squash));
        memory.change_repo(Path::new("/tmp/Ash/.git"), |view| view.push_after = Some(false));
        memory
    }

    fn place_read(worktree: &str, noted: i64) -> crate::reader::progress::Progress {
        let place = serde_json::json!({"side": "New", "line": 40, "beside": 40});
        serde_json::from_value(serde_json::json!({
            "worktree": worktree.as_bytes(), "scope": 7, "noted": noted, "mode": "Chapters", "file": b"src/tiles.rs".to_vec(),
            "passage": {"place": place, "y": 120.5, "mark": vec![9; 27]}, "chapter": "0123456789abcdef", "seen": [4, 5],
        }))
        .unwrap()
    }

    #[test]
    fn settings_and_memory_round_trip() {
        let folder = Folder::new();
        let settings = Settings {
            diff_mode: DiffMode::Split,
            show_ref_labels: false,
            sidebar_hidden: true,
            panel_hidden: true,
            push_new_tags: true,
            stash_in_the_way: true,
            prune_on_fetch: false,
            overview_checks_notices: false,
            overview_system_alerts: true,
            default_branch: "trunk".to_owned(),
            reopen_last: false,
            fetch_every: Some(0),
            clone_folder: Some(b"/tmp/clones".to_vec()),
            login_path: false,
            editor: Some("custom".to_owned()),
            editor_command: "nvim +{line} {file}".to_owned(),
            terminal: Some("iterm".to_owned()),
            diff_tool: Some("kaleidoscope".to_owned()),
            merge_tool: Some("git".to_owned()),
            push_after_commit: true,
            fill_from_template: false,
            colour_code: false,
            whole_file: true,
            ignore_whitespace: true,
            wrap_lines: true,
            diff_font: Some("Monaco".to_owned()),
            diff_font_size: Some(15),
            tab_width: Some(2),
            line_numbers: false,
            graph_columns: crate::columns::Layout {
                hidden: vec![crate::columns::Column::Changes],
                shown: vec![crate::columns::Column::Author],
                graph: Some(210.),
                author: 150.,
                changes: 120.,
                date: 96.,
                sha: 70.,
            },
            hidden_sections: vec![Section::Tags, Section::Stashes],
            commit_bodies: true,
            file_list_mode: crate::file_list::Mode::Tree,
            file_list_sort: crate::file_list::Sort::Status,
            profiles: vec![crate::profiles::Profile {
                name: "Work".to_owned(),
                user_name: "Cedar".to_owned(),
                email: "cedar@work.invalid".to_owned(),
                signing_key: "/tmp/keys/work.pub".to_owned(),
                ssh_key: "/tmp/keys/work".to_owned(),
            }],
            git_program: crate::engine::GitProgram::Chosen(b"/opt/git/bin/git".to_vec()),
            ssh_command: "ssh -F /tmp/ssh/config".to_owned(),
            appearance: crate::appearance::Choice::System,
            contrast: crate::appearance::Contrast::Increased,
            zoom: Some(130),
            dates: crate::appearance::Dates::Absolute,
            pictures: crate::photos::Pictures::Gravatar,
            row_tint: crate::appearance::Tint::Lane,
            notices: crate::appearance::Corner::TopRight,
            toolbar: crate::appearance::Toolbar::Icons,
            label_highlight: false,
            check_updates: true,
            check_spelling: false,
            reader: crate::reader::Look { size: 17, wrap: false, numbers: false, marks: false, body: false, column: false, whole: true },
            walkthrough: crate::reader::Format::Markdown,
            walkthrough_file_limit: NonZeroUsize::new(301),
            walkthrough_way: Some(crate::reader::Way::Agents),
            walkthrough_model: Some("example/large-2".to_owned()),
            browser_port: Some(8138),
        };
        let memory = sample_memory();
        write_files(&folder.0, &settings, &memory, None).unwrap();
        let (loaded_settings, loaded_memory, notice) = read(&folder.0);
        assert_eq!(loaded_settings, settings);
        assert_eq!(loaded_memory, memory);
        assert_eq!(notice, None);
        assert_eq!(loaded_memory.last_repository(), Some(PathBuf::from("/tmp/Cedar")));
        assert_eq!(loaded_memory.session(), [PathBuf::from("/tmp/Oak"), PathBuf::from("/tmp/Cedar")]);
        assert_eq!(loaded_memory.recents.iter().map(|recent| recent.name.as_str()).collect::<Vec<_>>(), ["Cedar", "Oak"]);
        assert_eq!(loaded_memory.clone_parent(), Some(PathBuf::from("/tmp/clones")));
        assert_eq!(
            loaded_memory.repo(Path::new("/tmp/Cedar/.git")).unwrap().closed,
            [Section::Tags, Section::Stashes]
        );
        assert_eq!(loaded_memory.repo(Path::new("/tmp/Elm/.git")).unwrap().merge, Some(crate::merge::Mode::Squash));
        assert_eq!(loaded_memory.repo(Path::new("/tmp/Ash/.git")).unwrap().push_after, Some(false));
        assert_eq!(loaded_memory.repo(Path::new("/tmp/Oak/.git")).unwrap().merge, None);
    }

    #[test]
    fn the_session_is_the_open_tabs_or_an_older_file_s_last_repository() {
        let older: Memory = serde_json::from_str(r#"{"last_repository": [47, 114, 47, 79, 97, 107]}"#).unwrap();
        assert_eq!(older.session(), [PathBuf::from("/r/Oak")]);
        let mut memory = Memory::default();
        assert!(memory.session().is_empty());
        memory.set_session(&[PathBuf::from("/r/Oak"), PathBuf::from("/r/Elm")], Some(Path::new("/r/Elm")));
        assert_eq!(memory.session(), [PathBuf::from("/r/Oak"), PathBuf::from("/r/Elm")]);
        assert_eq!(memory.last_repository(), Some(PathBuf::from("/r/Elm")));
        memory.set_session(&[PathBuf::from("/r/Oak")], None);
        assert_eq!((memory.session(), memory.last_repository()), (vec![PathBuf::from("/r/Oak")], None));
        let damaged: Memory = serde_json::from_str(r#"{"session": 7, "recents": []}"#).unwrap();
        assert!(damaged.session.is_empty());
        memory.set_session(&[], None);
        assert!(memory.session().is_empty() && memory.last_repository.is_none());
    }

    #[test]
    fn favourites_names_and_the_projects_folder_are_kept_once_each() {
        let mut memory = Memory::default();
        assert!(memory.set_favourite(Path::new("/r/Oak"), true));
        assert!(memory.set_favourite(Path::new("/r/Elm"), true));
        assert!(memory.set_favourite(Path::new("/r/Oak"), true));
        assert_eq!(memory.favourites(), [PathBuf::from("/r/Elm"), PathBuf::from("/r/Oak")]);
        assert!(memory.is_favourite(Path::new("/r/Oak")) && !memory.is_favourite(Path::new("/r/Ash")));
        memory.set_favourite(Path::new("/r/Elm"), false);
        assert_eq!(memory.favourites(), [PathBuf::from("/r/Oak")]);
        for n in 0..FAVOURITES + 3 {
            memory.set_favourite(Path::new(&format!("/many/{n}")), true);
        }
        assert_eq!(memory.favourites.len(), FAVOURITES);
        assert!(!memory.set_favourite(Path::new("/r/one-too-many"), true));

        memory.set_name(Path::new("/r/Oak"), Some("  Oak\n  (work) "));
        assert_eq!(memory.name_of(Path::new("/r/Oak")), Some("Oak (work)"));
        memory.set_name(Path::new("/r/Oak"), Some(&"x".repeat(NAME_LENGTH + 9)));
        assert_eq!(memory.name_of(Path::new("/r/Oak")).map(str::len), Some(NAME_LENGTH));
        memory.set_name(Path::new("/r/Oak"), Some("   "));
        assert_eq!(memory.name_of(Path::new("/r/Oak")), None);
        memory.set_name(Path::new("/r/Elm"), Some("Elm"));
        memory.set_name(Path::new("/r/Elm"), None);
        assert!(memory.names.is_empty());

        memory.set_tab_names(&[(PathBuf::from("/r/Oak"), "Review".into())]);
        assert_eq!(memory.tab_name_of(Path::new("/r/Oak")), Some("Review"));
        assert_eq!(memory.tab_name_of(Path::new("/r/Elm")), None);
        memory.set_tab_names(&[]);
        assert!(memory.tab_names.is_empty());

        assert_eq!(memory.projects(), None);
        memory.set_projects(Some(Path::new("/r/projects")));
        assert_eq!(memory.projects(), Some(PathBuf::from("/r/projects")));
        memory.set_projects(None);
        assert_eq!(memory.projects(), None);
        let damaged: Memory = serde_json::from_str(r#"{"favourites": [7, [47]], "names": [{"path": [47], "name": "r"}, 3], "projects": 9}"#).unwrap();
        assert_eq!(damaged.favourites(), [PathBuf::from("/")]);
        assert_eq!(damaged.name_of(Path::new("/")), Some("r"));
        assert_eq!(damaged.projects(), None);
    }

    #[test]
    fn recent_repositories_are_newest_first_once_each_and_capped() {
        let mut memory = Memory::default();
        memory.add_recent(Path::new("/r/Oak"), 10);
        memory.add_recent(Path::new("/r/Cedar"), 20);
        memory.add_recent(Path::new("/r/Oak"), 30);
        let listed: Vec<_> = memory.recents.iter().map(|recent| (recent.name.as_str(), recent.opened)).collect();
        assert_eq!(listed, [("Oak", 30), ("Cedar", 20)]);
        assert_eq!(memory.recents[0].path(), PathBuf::from("/r/Oak"));
        for n in 0..RECENTS + 5 {
            memory.add_recent(Path::new(&format!("/r/{n}")), 100 + n as i64);
        }
        assert_eq!(memory.recents.len(), RECENTS);
        assert_eq!(memory.recents[0].name, (RECENTS + 4).to_string());
        assert!(!memory.recents.iter().any(|recent| recent.name == "Cedar"));
        assert!(memory.is_recent(Path::new("/r/10")));
        memory.remove_recent(Path::new("/r/10"));
        assert!(!memory.is_recent(Path::new("/r/10")));
        assert_eq!(memory.recents.len(), RECENTS - 1);
        assert_eq!(memory.recents[0].name, (RECENTS + 4).to_string());
        let cleared = memory.clear_recents();
        assert!(memory.recents.is_empty() && cleared.len() == RECENTS - 1);
        memory.add_recent(Path::new("/r/Elm"), 500);
        memory.add_recent(Path::new("/r/12"), 501);
        memory.restore_recents(cleared);
        assert_eq!(memory.recents.len(), RECENTS);
        assert_eq!(memory.recents[0].name, "12");
        assert_eq!(memory.recents[1].name, "Elm");
        assert_eq!(memory.recents[2].name, (RECENTS + 4).to_string());
        assert_eq!(memory.recents.iter().filter(|recent| recent.name == "12").count(), 1);
    }

    #[test]
    fn an_empty_or_unreadable_default_branch_is_main() {
        let named = |name: &str| Settings { default_branch: name.to_owned(), ..Settings::default() };
        assert_eq!(Settings::default().default_branch(), "main");
        assert_eq!(named("  ").default_branch(), "main");
        assert_eq!(named(" trunk ").default_branch(), "trunk");
        let read: Settings = serde_json::from_str(r#"{"default_branch": 7}"#).unwrap();
        assert_eq!(read.default_branch(), "main");
    }

    #[test]
    fn the_fetch_interval_and_clone_folder_read_back_or_fall_back() {
        let read = |json: &str| serde_json::from_str::<Settings>(json).unwrap();
        assert_eq!(read(r#"{"fetch_every": 0}"#).fetch_minutes(), 0);
        assert_eq!(read(r#"{"fetch_every": 15}"#).fetch_minutes(), 15);
        assert_eq!(read(r#"{"fetch_every": 900}"#).fetch_minutes(), MAX_FETCH_MINUTES);
        assert_eq!(read(r#"{"fetch_every": "often"}"#).fetch_minutes(), FETCH_MINUTES);
        assert_eq!(read(r#"{"fetch_every": -3}"#).fetch_minutes(), FETCH_MINUTES);
        assert_eq!(read(r#"{"clone_folder": [47, 116]}"#).clone_folder(), Some(PathBuf::from("/t")));
        assert_eq!(read(r#"{"clone_folder": "/t"}"#).clone_folder(), None);
        assert!(!read(r#"{"reopen_last": false}"#).reopen_last);
    }

    #[test]
    fn diff_text_settings_read_back_or_fall_back_to_the_defaults() {
        let read = |json: &str| serde_json::from_str::<Settings>(json).unwrap();
        let older = read(r#"{"wrap_lines": true}"#);
        assert_eq!((older.diff_font, older.diff_font_size, older.tab_width), (None, None, None));
        assert!(older.line_numbers);
        let chosen = read(r#"{"diff_font": "SF Mono", "diff_font_size": 14, "tab_width": 8, "line_numbers": false}"#);
        assert_eq!(chosen.diff_font.as_deref(), Some("SF Mono"));
        assert_eq!((chosen.diff_font_size, chosen.tab_width, chosen.line_numbers), (Some(14), Some(8), false));
        let odd = read(r#"{"diff_font": 7, "diff_font_size": "huge", "tab_width": -2}"#);
        assert_eq!((odd.diff_font, odd.diff_font_size, odd.tab_width), (None, None, None));
    }

    #[test]
    fn spelling_is_checked_unless_turned_off_and_older_settings_check_it() {
        let read = |json: &str| serde_json::from_str::<Settings>(json).unwrap();
        assert!(Settings::default().check_spelling);
        assert!(read(r#"{"wrap_lines": true}"#).check_spelling);
        assert!(!read(r#"{"check_spelling": false}"#).check_spelling);
    }

    #[test]
    fn missing_files_give_the_defaults() {
        let folder = Folder::new();
        let (settings, memory, notice) = read(&folder.0);
        assert_eq!(settings, Settings::default());
        assert!(settings.show_ref_labels);
        assert_eq!(memory, Memory::default());
        assert_eq!(notice, None);
    }

    #[test]
    fn files_from_another_version_still_load() {
        let folder = Folder::new();
        fs::write(
            folder.0.join(SETTINGS),
            r#"{"diff_mode": "split", "pull_strategy": "rebase", "theme": "ink", "future": {"a": 1}}"#,
        )
        .unwrap();
        fs::write(
            folder.0.join(MEMORY),
            r#"{"columns": {"sidebar": 260, "panel": 320, "graph": 400},
                "window": {"x": 1, "y": 2, "width": 900, "height": 600, "mode": "tiled"},
                "repositories": [
                    {"directory": [47, 114], "closed": ["tags", "issues"], "folded": ["origin"]},
                    {"directory": [47, 115], "pull": {"fetch": true, "strategy": "squash"}},
                    {"directory": [47, 116], "pull": "sometimes", "merge": "octopus"},
                    {"directory": [47, 117], "merge": "no-fast-forward"},
                    {"unexpected": true}
                ],
                "recents": [{"path": [47, 114], "name": "r", "opened": 5}, 7, {"path": "nope"}],
                "clone_parent": "nope",
                "updates_checked": "yesterday",
                "last_version": 8,
                "hints_seen": "all",
                "report_seen": ["x"],
                "tabs": ["one", "two"]}"#,
        )
        .unwrap();
        let (settings, memory, notice) = read(&folder.0);
        assert_eq!(notice, None);
        assert_eq!(settings.diff_mode, DiffMode::Split);
        assert!(settings.show_ref_labels);
        assert!(!settings.push_new_tags);
        assert!(!settings.stash_in_the_way);
        assert!(settings.prune_on_fetch);
        assert_eq!(settings.default_branch(), "main");
        assert!(settings.reopen_last && settings.login_path);
        assert_eq!(settings.fetch_minutes(), FETCH_MINUTES);
        assert_eq!(settings.clone_folder(), None);
        assert_eq!(memory.columns, Some(ColumnWidths::new(260., 320.)));
        assert_eq!(memory.recents, [Recent { path: b"/r".to_vec(), name: "r".into(), opened: 5 }]);
        assert_eq!(memory.clone_parent(), None);
        assert_eq!(memory.updates_checked, None);
        assert_eq!((memory.last_version, memory.hints_seen, memory.report_seen), (None, None, None));
        assert!(!settings.check_updates);
        assert_eq!(memory.window.as_ref().unwrap().mode, FrameMode::Windowed);
        assert_eq!(memory.repositories[0].closed, [Section::Tags]);
        assert_eq!(memory.repositories[0].folded, ["origin"]);
        let fetch = PullDefault { fetch: true, strategy: crate::sync::Strategy::FastForwardIfPossible };
        assert_eq!(memory.repositories[1].pull, Some(fetch));
        assert_eq!(memory.repositories[2].pull, None);
        assert_eq!(memory.repositories[0].pull, None);
        assert_eq!(memory.repositories[2].merge, None);
        assert_eq!(memory.repositories[3].merge, Some(crate::merge::Mode::NoFastForward));
        assert_eq!(memory.repositories[0].merge, None);
    }

    #[test]
    fn walkthrough_file_limits_default_safely_and_can_be_reset_on_disk() {
        let folder = Folder::new();
        for file in ["{}", r#"{"walkthrough_file_limit":0}"#, r#"{"walkthrough_file_limit":-1}"#, r#"{"walkthrough_file_limit":"many"}"#] {
            fs::write(folder.0.join(SETTINGS), file).unwrap();
            let (settings, _, notice) = read(&folder.0);
            assert_eq!((settings.walkthrough_files(), notice), (300, None), "{file}");
        }
        let saved = Settings { walkthrough_file_limit: NonZeroUsize::new(301), ..Settings::default() };
        let memory = Memory::default();
        write_files(&folder.0, &saved, &memory, None).unwrap();
        assert_eq!(read(&folder.0).0.walkthrough_files(), 301);
        let reset = Settings { walkthrough_file_limit: NonZeroUsize::new(crate::reader::LIMITS.files), ..Settings::default() };
        write_files(&folder.0, &reset, &memory, Some(&(saved, memory.clone()))).unwrap();
        assert_eq!(read(&folder.0).0.walkthrough_files(), 300);
    }

    #[test]
    fn the_format_of_an_article_is_kept_once_it_is_chosen() {
        use crate::reader::Format;
        let folder = Folder::new();
        for (held, wanted) in [("{}", Format::Html), (r#"{"walkthrough": "Markdown"}"#, Format::Markdown), (r#"{"walkthrough": "Pdf"}"#, Format::Html)] {
            fs::write(folder.0.join(SETTINGS), held).unwrap();
            let (settings, _, notice) = read(&folder.0);
            assert_eq!((settings.walkthrough, notice), (wanted, None), "{held}");
            let written = serde_json::to_value(&settings).unwrap();
            assert_eq!(written.get("walkthrough").is_some(), wanted == Format::Markdown, "{held}");
        }
    }

    #[test]
    fn reader_choices_and_places_load_from_older_and_damaged_files() {
        let folder = Folder::new();
        fs::write(folder.0.join(SETTINGS), r#"{"diff_mode": "split", "wrap_lines": true}"#).unwrap();
        fs::write(folder.0.join(MEMORY), r#"{"tabs": []}"#).unwrap();
        let (settings, memory, notice) = read(&folder.0);
        assert_eq!((settings.reader, memory.reading.len(), notice), (crate::reader::Look::default(), 0, None));

        fs::write(folder.0.join(SETTINGS), r#"{"diff_mode": "split", "reader": "large"}"#).unwrap();
        let held = serde_json::to_value(place_read("/r/Cedar", 5)).unwrap();
        fs::write(folder.0.join(MEMORY), serde_json::json!({"reading": [held, 7, {"worktree": "nope"}, {}], "last_version": "0.16.0"}).to_string()).unwrap();
        let (settings, memory, notice) = read(&folder.0);
        assert_eq!((settings.diff_mode, settings.reader, notice), (DiffMode::Split, crate::reader::Look::default(), None));
        assert_eq!((memory.reading, memory.last_version.as_deref()), (vec![place_read("/r/Cedar", 5)], Some("0.16.0")));

        fs::write(folder.0.join(SETTINGS), r#"{"reader": {"size": 400, "wrap": false}}"#).unwrap();
        fs::write(folder.0.join(MEMORY), r#"{"reading": {"one": 1}}"#).unwrap();
        let (settings, memory, notice) = read(&folder.0);
        let largest = crate::reader::Look { size: 22, wrap: false, ..crate::reader::Look::default() };
        assert_eq!((settings.reader, memory.reading.len(), notice), (largest, 0, None));
    }

    #[test]
    fn places_read_in_two_instances_are_both_kept() {
        let folder = Folder::new();
        let base = (Settings::default(), Memory::default());
        for (worktree, noted) in [("/r/Cedar", 5), ("/r/Oak", 6)] {
            let mut memory = base.1.clone();
            memory.reading = vec![place_read(worktree, noted)];
            write_files(&folder.0, &base.0, &memory, Some(&base)).unwrap();
        }
        assert_eq!(read(&folder.0).1.reading, [place_read("/r/Oak", 6), place_read("/r/Cedar", 5)]);
    }

    #[test]
    fn unreadable_files_are_set_aside_and_named_once() {
        let folder = Folder::new();
        fs::write(folder.0.join(SETTINGS), b"{\"diff_mode\": ").unwrap();
        fs::write(folder.0.join(MEMORY), b"not json").unwrap();
        let (settings, memory, notice) = read(&folder.0);
        assert_eq!((settings, memory), (Settings::default(), Memory::default()));
        let notice = notice.unwrap();
        assert!(notice.contains("settings.json.broken") && notice.contains("state.json.broken"));
        assert!(folder.0.join("settings.json.broken").exists());
        assert!(!folder.0.join(SETTINGS).exists());
        write_files(&folder.0, &Settings::default(), &Memory::default(), None).unwrap();
        assert_eq!(fs::read(folder.0.join("state.json.broken")).unwrap(), b"not json");
        assert_eq!(read(&folder.0).2, None);
    }

    #[test]
    fn saved_column_widths_are_kept_within_the_drag_limits() {
        let folder = Folder::new();
        fs::write(
            folder.0.join(MEMORY),
            r#"{"columns": {"sidebar": 5000, "panel": -3}}"#,
        )
        .unwrap();
        let (_, memory, _) = read(&folder.0);
        assert_eq!(memory.columns, Some(ColumnWidths::new(420., 240.)));
    }

    #[test]
    fn a_save_keeps_what_another_instance_saved() {
        let folder = Folder::new();
        fs::write(folder.0.join(SETTINGS), r#"{"theme": "ink"}"#).unwrap();
        let (settings, memory, _) = read(&folder.0);
        let base = (settings, memory);
        let mut one = base.clone();
        one.0.diff_mode = DiffMode::Split;
        one.1.change_repo(Path::new("/r/Cedar/.git"), |view| view.closed = vec![Section::Tags]);
        write_files(&folder.0, &one.0, &one.1, Some(&base)).unwrap();
        let mut two = base.clone();
        two.1.window = sample_memory().window;
        two.1.change_repo(Path::new("/r/Oak/.git"), |view| view.folded = vec!["origin".into()]);
        write_files(&folder.0, &two.0, &two.1, Some(&base)).unwrap();
        let (settings, memory, _) = read(&folder.0);
        assert_eq!(settings.diff_mode, DiffMode::Split);
        assert_eq!(memory.window, sample_memory().window);
        assert_eq!(memory.repo(Path::new("/r/Cedar/.git")).unwrap().closed, [Section::Tags]);
        assert_eq!(memory.repo(Path::new("/r/Oak/.git")).unwrap().folded, ["origin"]);
        let mut three = two.clone();
        three.1.change_repo(Path::new("/r/Oak/.git"), |view| view.folded.clear());
        write_files(&folder.0, &three.0, &three.1, Some(&two)).unwrap();
        let (_, memory, _) = read(&folder.0);
        assert!(memory.repo(Path::new("/r/Oak/.git")).is_none());
        assert!(memory.repo(Path::new("/r/Cedar/.git")).is_some());
        let raw: Value =
            serde_json::from_slice(&fs::read(folder.0.join(SETTINGS)).unwrap()).unwrap();
        assert_eq!(raw["theme"], "ink");
    }

    pub(crate) fn released() -> Folder {
        let folder = Folder::new();
        fs::write(folder.0.join(SETTINGS), include_str!("../tests/released/settings.json")).unwrap();
        fs::write(folder.0.join(MEMORY), include_str!("../tests/released/state.json")).unwrap();
        folder
    }

    fn saved(folder: &Folder) -> [Value; 2] {
        [SETTINGS, MEMORY].map(|name| serde_json::from_slice(&fs::read(folder.0.join(name)).unwrap()).unwrap())
    }

    fn journal(id: u64) -> crate::journal::Stored {
        let entry = crate::journal::Entry { id, title: "Commit".into(), changes: Vec::new(), at: 5, head: None, was: None };
        crate::journal::Stored { undo: vec![entry], redo: Vec::new(), next: id + 1 }
    }

    fn listed(recents: &[Recent]) -> Vec<(&str, i64)> {
        recents.iter().map(|recent| (recent.name.as_str(), recent.opened)).collect()
    }

    #[test]
    fn files_of_the_released_version_load_and_are_saved_as_they_were() {
        let folder = released();
        let held = saved(&folder);
        let (settings, memory, notice) = read(&folder.0);
        assert_eq!((settings.zoom, settings.sidebar_hidden, settings.wrap_lines, notice), (Some(130), true, true, None));
        assert_eq!((&memory.window, &memory.session), (&sample_memory().window, &sample_memory().session));
        assert_eq!((&memory.recents, &memory.collections), (&sample_memory().recents, &sample_memory().collections));
        let cedar = memory.repo(Path::new("/tmp/Cedar/.git")).unwrap();
        assert_eq!(cedar.journals.keys().collect::<Vec<_>>(), ["main", "worktrees/ridge-tree"]);
        assert_eq!((cedar.journals["main"].undo.len(), cedar.journals["main"].redo.len(), cedar.journals["main"].next), (1, 1, 5));
        assert_eq!(memory.repo(Path::new("/tmp/Ash/.git")).unwrap().journal.as_ref().map(|journal| journal.next), Some(3));
        let base = (settings, memory);
        write_files(&folder.0, &base.0, &base.1, Some(&base)).unwrap();
        assert_eq!(saved(&folder), held);
        while_serving(|| write_files(&folder.0, &base.0, &base.1, Some(&base))).unwrap();
        assert_eq!(saved(&folder), held);
        let mut ours = base.clone();
        ours.1.change_repo(Path::new("/tmp/Cedar/.git"), |view| {
            view.journals.insert("main".into(), journal(6));
        });
        write_files(&folder.0, &ours.0, &ours.1, Some(&base)).unwrap();
        let [_, state] = saved(&folder);
        assert_eq!(state["repositories"], serde_json::to_value(&ours.1.repositories).unwrap());
        assert_eq!(read(&folder.0).1, ours.1);
    }

    #[test]
    fn what_describes_the_window_is_read_but_never_saved_while_serving() {
        let folder = released();
        let held = saved(&folder);
        let (settings, memory, _) = read(&folder.0);
        let base = (settings, memory);
        let mut ours = base.clone();
        ours.0.zoom = Some(80);
        ours.0.sidebar_hidden = false;
        ours.0.panel_hidden = true;
        ours.0.graph_columns.author = 190.;
        ours.0.wrap_lines = false;
        ours.1.window = None;
        ours.1.set_session(&[PathBuf::from("/tmp/Elm")], Some(Path::new("/tmp/Elm")));
        ours.1.set_tab_names(&[]);
        ours.1.overview = None;
        ours.1.overview_sides = None;
        ours.1.columns = None;
        ours.1.set_name(Path::new("/tmp/Oak"), Some("Oak"));
        let wanted = [serde_json::to_value(&ours.0).unwrap(), serde_json::to_value(&ours.1).unwrap()];
        while_serving(|| write_files(&folder.0, &ours.0, &ours.1, Some(&base))).unwrap();
        let served = saved(&folder);
        for key in WINDOW {
            let at = usize::from(held[0].get(key).is_none());
            assert_ne!(wanted[at][key], held[at][key], "{key}");
            assert_eq!(served[at][key], held[at][key], "{key}");
        }
        assert_eq!((&served[0]["wrap_lines"], &served[1]["names"]), (&wanted[0]["wrap_lines"], &wanted[1]["names"]));
        write_files(&folder.0, &ours.0, &ours.1, Some(&base)).unwrap();
        assert_eq!(saved(&folder), wanted);

        let empty = Folder::new();
        while_serving(|| write_files(&empty.0, &ours.0, &ours.1, None)).unwrap();
        assert!(saved(&empty).iter().all(|file| WINDOW.iter().all(|key| file.get(key).is_none())));
        let (settings, memory, notice) = read(&empty.0);
        assert_eq!((settings.zoom, memory.session.len(), memory.window, notice), (None, 0, None, None));
    }

    #[test]
    fn the_window_and_the_browser_both_keep_what_they_changed() {
        for window_first in [true, false] {
            let folder = released();
            let (settings, memory, _) = read(&folder.0);
            let base = (settings, memory);
            let cedar = Path::new("/tmp/Cedar/.git");
            let mut window = base.clone();
            window.0.diff_mode = DiffMode::Split;
            window.0.zoom = Some(90);
            window.1.set_name(Path::new("/tmp/Cedar"), Some("Cedar (main)"));
            window.1.add_recent(Path::new("/tmp/Elm"), 1_795_000_400);
            window.1.change_repo(cedar, |view| {
                view.closed.clear();
                view.journals.insert("main".into(), journal(5));
            });
            let mut browser = base.clone();
            browser.0.colour_code = false;
            browser.0.zoom = Some(200);
            browser.1.set_favourite(Path::new("/tmp/Elm"), true);
            browser.1.add_recent(Path::new("/tmp/Ash"), 1_795_000_500);
            browser.1.reading.push(place_read("/tmp/Elm", 1_795_000_600));
            browser.1.change_repo(cedar, |view| {
                view.folded = vec!["origin".into()];
                view.journals.insert("browser/main".into(), journal(0));
            });
            let of_window = |folder: &Path| write_files(folder, &window.0, &window.1, Some(&base)).unwrap();
            let of_browser = |folder: &Path| while_serving(|| write_files(folder, &browser.0, &browser.1, Some(&base))).unwrap();
            if window_first {
                of_window(&folder.0);
                of_browser(&folder.0);
            } else {
                of_browser(&folder.0);
                of_window(&folder.0);
            }
            let (settings, memory, notice) = read(&folder.0);
            assert_eq!((settings.diff_mode, settings.colour_code, settings.zoom, notice), (DiffMode::Split, false, Some(90), None));
            assert_eq!(memory.name_of(Path::new("/tmp/Cedar")), Some("Cedar (main)"));
            assert!(memory.is_favourite(Path::new("/tmp/Elm")));
            assert_eq!(memory.reading.len(), 2);
            assert_eq!(
                listed(&memory.recents),
                [("Ash", 1_795_000_500), ("Elm", 1_795_000_400), ("Cedar", 1_795_000_100), ("Oak", 1_795_000_000)]
            );
            let view = memory.repo(cedar).unwrap();
            assert_eq!((view.closed.len(), view.folded.as_slice()), (0, &["origin".to_owned()][..]));
            assert_eq!(view.journals.keys().collect::<Vec<_>>(), ["browser/main", "main", "worktrees/ridge-tree"]);
            assert_eq!((&view.journals["main"], &view.journals["browser/main"]), (&journal(5), &journal(0)));
        }
    }

    #[test]
    fn neither_side_brings_back_or_drops_undo_entries_of_the_other() {
        let folder = Folder::new();
        let served = while_serving(|| format!("{}main", crate::journal::side()));
        let cedar = Path::new("/r/Cedar/.git");
        let undo = |memory: &mut Memory, space: &str, stored: Option<crate::journal::Stored>| {
            memory.change_repo(cedar, |view| {
                match stored {
                    Some(stored) => view.journals.insert(space.to_owned(), stored),
                    None => view.journals.remove(space),
                };
            })
        };
        let kept = || reload(&folder.0).repo(cedar).map(|view| view.journals.clone()).unwrap_or_default();
        let settings = Settings::default();
        let mut start = Memory::default();
        undo(&mut start, "main", Some(journal(1)));
        undo(&mut start, &served, Some(journal(2)));
        write_files(&folder.0, &settings, &start, None).unwrap();
        let start = (settings.clone(), reload(&folder.0));

        let mut browser = start.clone();
        undo(&mut browser.1, &served, None);
        while_serving(|| write_files(&folder.0, &settings, &browser.1, Some(&start))).unwrap();
        assert_eq!(kept().into_keys().collect::<Vec<_>>(), ["main"]);
        let mut window = start.clone();
        undo(&mut window.1, "main", Some(journal(3)));
        write_files(&folder.0, &settings, &window.1, Some(&start)).unwrap();
        assert_eq!(kept(), [("main".to_owned(), journal(3))].into());

        let emptied = window.clone();
        undo(&mut window.1, "main", None);
        write_files(&folder.0, &settings, &window.1, Some(&emptied)).unwrap();
        assert!(kept().is_empty());
        let emptied = browser.clone();
        browser.1.change_repo(cedar, |view| {
            view.journal = Some(journal(7));
            view.journals.insert(served.clone(), journal(4));
        });
        fs::remove_file(folder.0.join(MEMORY)).unwrap();
        write_files(&folder.0, &settings, &Memory::default(), None).unwrap();
        while_serving(|| write_files(&folder.0, &settings, &browser.1, Some(&emptied))).unwrap();
        assert_eq!(kept(), [(served.clone(), journal(4))].into());
        assert_eq!(reload(&folder.0).repo(cedar).unwrap().journal, None);

        let mut cleared = window.clone();
        cleared.1.repositories.clear();
        write_files(&folder.0, &settings, &cleared.1, Some(&start)).unwrap();
        assert!(kept().is_empty());
        let mut held = Memory::default();
        held.change_repo(cedar, |view| view.folded = vec!["origin".into()]);
        let held = (settings.clone(), held);
        write_files(&folder.0, &settings, &held.1, None).unwrap();
        while_serving(|| write_files(&folder.0, &settings, &browser.1, Some(&emptied))).unwrap();
        write_files(&folder.0, &settings, &Memory::default(), Some(&held)).unwrap();
        let memory = reload(&folder.0);
        let view = memory.repo(cedar).unwrap();
        assert!(view.folded.is_empty());
        assert_eq!(view.journals, [(served.clone(), journal(4))].into());
    }

    #[test]
    fn a_damaged_journal_costs_only_itself() {
        let folder = Folder::new();
        let held = serde_json::json!({"repositories": [{"directory": [47, 114], "folded": [], "journals": {
            "browser/main": {"undo": [{"id": "x"}], "redo": [], "next": 1}, "main": journal(3),
        }}]});
        fs::write(folder.0.join(MEMORY), held.to_string()).unwrap();
        assert_eq!(reload(&folder.0).repositories[0].journals, [("main".to_owned(), journal(3))].into());
        fs::write(folder.0.join(MEMORY), r#"{"repositories": [{"directory": [47, 114], "folded": ["origin"], "journals": 7}]}"#).unwrap();
        let memory = reload(&folder.0);
        assert!(memory.repositories[0].journals.is_empty() && memory.repositories[0].folded == ["origin"]);
    }

    #[test]
    fn recent_repositories_are_merged_with_those_of_another_instance() {
        let folder = Folder::new();
        let save = |ours: &Memory, base: &Memory| {
            write_files(&folder.0, &Settings::default(), ours, Some(&(Settings::default(), base.clone()))).unwrap()
        };
        let mut start = Memory::default();
        for (name, opened) in [("/r/Oak", 10), ("/r/Cedar", 20), ("/r/Elm", 30)] {
            start.add_recent(Path::new(name), opened);
        }
        save(&start, &Memory::default());
        let (mut one, mut two) = (start.clone(), start.clone());
        one.add_recent(Path::new("/r/Ash"), 50);
        one.add_recent(Path::new("/r/Oak"), 60);
        one.remove_recent(Path::new("/r/Elm"));
        two.add_recent(Path::new("/r/Oak"), 40);
        two.add_recent(Path::new("/r/Fir"), 55);
        two.remove_recent(Path::new("/r/Cedar"));
        save(&one, &start);
        save(&two, &start);
        assert_eq!(listed(&reload(&folder.0).recents), [("Oak", 60), ("Fir", 55), ("Ash", 50)]);

        let (held, mut cleared) = (reload(&folder.0), reload(&folder.0));
        cleared.clear_recents();
        let mut opened = held.clone();
        opened.add_recent(Path::new("/r/Yew"), 70);
        opened.add_recent(Path::new("/r/Ash"), 80);
        save(&opened, &held);
        save(&cleared, &held);
        assert_eq!(listed(&reload(&folder.0).recents), [("Ash", 80), ("Yew", 70)]);

        let base = reload(&folder.0);
        let (mut one, mut two) = (base.clone(), base.clone());
        for n in 0..RECENTS as i64 {
            one.add_recent(Path::new(&format!("/one/{n}")), 100 + 2 * n);
            two.add_recent(Path::new(&format!("/two/{n}")), 101 + 2 * n);
        }
        save(&one, &base);
        save(&two, &base);
        let recents = reload(&folder.0).recents;
        assert_eq!((recents.len(), recents[0].opened, recents[1].opened), (RECENTS, 159, 158));
        assert!(recents.is_sorted_by(|a, b| a.opened >= b.opened));
    }

    #[test]
    fn collections_are_merged_one_by_one_with_another_instance() {
        let folder = Folder::new();
        let base = (Settings::default(), Memory::default());
        let mut first = base.clone();
        let cedar = crate::collections::make(&mut first.1.collections, 1, "Cedar", None, &[PathBuf::from("/r/a")]).unwrap();
        write_files(&folder.0, &first.0, &first.1, Some(&base)).unwrap();
        let mut second = base.clone();
        let oak = crate::collections::make(&mut second.1.collections, 2, "Oak", None, &[PathBuf::from("/r/b")]).unwrap();
        write_files(&folder.0, &second.0, &second.1, Some(&base)).unwrap();
        let (_, memory, _) = read(&folder.0);
        let names: Vec<&str> = memory.collections.iter().map(|collection| collection.name.as_str()).collect();
        assert_eq!(names, ["Cedar", "Oak"]);
        let mut renamed = first.clone();
        crate::collections::rename(&mut renamed.1.collections, cedar, "Cedar platform").unwrap();
        write_files(&folder.0, &renamed.0, &renamed.1, Some(&first)).unwrap();
        let mut grown = second.clone();
        crate::collections::make(&mut grown.1.collections, 3, "Cedar copy", None, &[]).unwrap();
        grown.1.collections.iter_mut().find(|collection| collection.id == oak).unwrap().add(Path::new("/r/c")).unwrap();
        write_files(&folder.0, &grown.0, &grown.1, Some(&second)).unwrap();
        let memory = reload(&folder.0);
        let names: Vec<&str> = memory.collections.iter().map(|collection| collection.name.as_str()).collect();
        assert_eq!(names, ["Cedar platform", "Oak", "Cedar copy"]);
        let kept = crate::collections::find(&memory.collections, oak).unwrap();
        assert_eq!(kept.paths(), [PathBuf::from("/r/b"), PathBuf::from("/r/c")]);
        let raw: Value = serde_json::from_slice(&fs::read(folder.0.join(MEMORY)).unwrap()).unwrap();
        assert_eq!(raw["collections"][0]["paths"][0], serde_json::json!(b"/r/a".to_vec()));
    }

    fn screen(w: f32, h: f32) -> Bounds<Pixels> {
        Bounds::new(point(px(0.), px(0.)), size(px(w), px(h)))
    }

    #[test]
    fn a_frame_reopens_on_its_own_display() {
        let frame = Frame {
            display: Some("B".into()),
            x: 100.,
            y: 60.,
            width: 1200.,
            height: 800.,
            mode: FrameMode::Windowed,
        };
        let displays = [
            (1, Some("A".to_owned()), screen(1512., 982.)),
            (2, Some("B".to_owned()), screen(2560., 1440.)),
        ];
        let (display, bounds) = frame.place(displays.clone(), None).unwrap();
        assert_eq!(display, 2);
        assert_eq!(
            bounds,
            WindowBounds::Windowed(Bounds::new(
                point(px(100.), px(60.)),
                size(px(1200.), px(800.))
            ))
        );
        let small = Frame { width: 300., height: 200., ..frame.clone() };
        let (_, bounds) = small.place(displays, None).unwrap();
        assert_eq!(bounds.get_bounds().size, size(px(860.), px(520.)));
    }

    #[test]
    fn a_frame_off_every_display_is_rejected() {
        let displays = || [(1, Some("A".to_owned()), screen(1512., 982.))];
        let frame = Frame {
            display: Some("A".into()),
            x: 100.,
            y: 60.,
            width: 1200.,
            height: 800.,
            mode: FrameMode::Windowed,
        };
        assert!(frame.place(displays(), None).is_some());
        let unnamed = Frame { display: None, ..frame.clone() };
        assert_eq!(unnamed.place(displays(), Some((7, screen(1512., 982.)))).unwrap().0, 7);
        assert!(unnamed.place(displays(), None).is_none());
        for gone in [
            Frame { display: Some("B".into()), ..frame.clone() },
            Frame { x: 1450., ..frame.clone() },
            Frame { x: -1150., ..frame.clone() },
            Frame { y: -300., ..frame.clone() },
            Frame { y: 970., ..frame.clone() },
            Frame { width: f32::NAN, ..frame.clone() },
        ] {
            assert!(gone.place(displays(), None).is_none(), "{gone:?}");
        }
        assert!(frame.place(Vec::<(u8, Option<String>, Bounds<Pixels>)>::new(), None).is_none());
    }

    #[test]
    fn repository_view_state_is_keyed_by_the_common_directory() {
        let f = Fixture::new();
        fs::write(f.dir.join("a.txt"), "a\n").unwrap();
        f.git(&["add", "a.txt"]);
        f.git(&["commit", "-qm", "Start"]);
        let linked = f.dir.with_extension("linked");
        f.git(&["worktree", "add", "-q", "-b", "side", linked.to_str().unwrap()]);
        let other = f.open(&linked);
        let mut memory = Memory::default();
        memory.change_repo(f.repo.common_dir(), |view| view.closed = vec![Section::Remotes]);
        assert_eq!(
            memory.repo(other.common_dir()).map(|view| view.closed.clone()),
            Some(vec![Section::Remotes])
        );
        memory.change_repo(other.common_dir(), |view| view.closed.clear());
        assert!(memory.repositories.is_empty());
        for n in 0..REPOSITORIES + 3 {
            memory.change_repo(Path::new(&format!("/r/{n}/.git")), |view| {
                view.folded = vec!["origin".into()]
            });
        }
        assert_eq!(memory.repositories.len(), REPOSITORIES);
        assert!(memory.repo(Path::new("/r/0/.git")).is_none());
        assert!(memory.repo(Path::new(&format!("/r/{}/.git", REPOSITORIES + 2))).is_some());
        f.git(&["worktree", "remove", "--force", linked.to_str().unwrap()]);
    }
}
