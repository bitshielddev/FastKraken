use crate::{
    Tab, chooser,
    commands::{Availability, Command, Entry, Group, Submenu, Target, on_repo},
    notice::Notice,
    prompt::{self, Answer, Field, Spec},
    repos,
    settings::{self, Memory, tidy_name},
    storage, tabs,
    view::{self, Tone, Ui},
};
use gpui::{App, Context, Window};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    ffi::OsStr,
    fs,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

pub(crate) const COLLECTIONS: usize = 20;
pub(crate) const MEMBERS: usize = 99;
const HIDDEN: usize = MEMBERS;

#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize)]
#[serde(default)]
pub(crate) struct Collection {
    #[serde(deserialize_with = "storage::lenient")]
    pub(crate) id: u64,
    #[serde(deserialize_with = "storage::lenient")]
    pub(crate) name: String,
    #[serde(deserialize_with = "storage::lenient")]
    pub(crate) folder: Option<Vec<u8>>,
    #[serde(deserialize_with = "storage::lenient_list")]
    pub(crate) paths: Vec<Vec<u8>>,
    #[serde(deserialize_with = "storage::lenient_list")]
    pub(crate) hidden: Vec<Vec<u8>>,
    #[serde(deserialize_with = "storage::lenient_list", skip_serializing_if = "Vec::is_empty")]
    pub(crate) top: Vec<Vec<u8>>,
    #[serde(deserialize_with = "storage::lenient_list", skip_serializing_if = "Vec::is_empty")]
    pub(crate) feature_pins: Vec<String>,
}

fn bytes(path: &Path) -> Vec<u8> {
    path.as_os_str().as_bytes().to_vec()
}

fn path_of(bytes: &[u8]) -> PathBuf {
    PathBuf::from(OsStr::from_bytes(bytes))
}

impl Collection {
    pub(crate) fn paths(&self) -> Vec<PathBuf> {
        self.paths.iter().map(|bytes| path_of(bytes)).collect()
    }

    pub(crate) fn folder(&self) -> Option<PathBuf> {
        self.folder.as_deref().map(path_of)
    }

    pub(crate) fn contains(&self, path: &Path) -> bool {
        self.paths.contains(&bytes(path))
    }

    pub(crate) fn kept(&self) -> Vec<PathBuf> {
        self.top.iter().map(|bytes| path_of(bytes)).collect()
    }

    pub(crate) fn keeps(&self, path: &Path) -> bool {
        self.top.contains(&bytes(path))
    }

    pub(crate) fn keep(&mut self, path: &Path, on: bool) -> bool {
        let path = bytes(path);
        if on == self.top.contains(&path) || (on && !self.paths.contains(&path)) {
            return false;
        }
        if on {
            self.top.push(path);
        } else {
            self.top.retain(|kept| *kept != path);
        }
        true
    }

    pub(crate) fn full(&self) -> bool {
        self.paths.len() >= MEMBERS
    }

    pub(crate) fn add(&mut self, path: &Path) -> Result<bool, String> {
        self.insert(self.paths.len(), path)
    }

    pub(crate) fn insert(&mut self, at: usize, path: &Path) -> Result<bool, String> {
        let path = bytes(path);
        if self.paths.contains(&path) {
            return Ok(false);
        }
        if self.full() {
            return Err(full(&self.name));
        }
        self.hidden.retain(|hidden| *hidden != path);
        self.paths.insert(at.min(self.paths.len()), path);
        Ok(true)
    }

    pub(crate) fn position(&self, path: &Path) -> Option<usize> {
        let path = bytes(path);
        self.paths.iter().position(|kept| *kept == path)
    }

    pub(crate) fn remove(&mut self, path: &Path) -> bool {
        let gone = bytes(path);
        let before = self.paths.len();
        self.paths.retain(|kept| *kept != gone);
        if self.paths.len() == before {
            return false;
        }
        self.top.retain(|kept| *kept != gone);
        if self.folder().is_some_and(|folder| path.starts_with(folder)) && !self.hidden.contains(&gone) {
            self.hidden.push(gone);
            let excess = self.hidden.len().saturating_sub(HIDDEN);
            self.hidden.drain(..excess);
        }
        true
    }

    pub(crate) fn link(&mut self, folder: Option<&Path>) {
        let folder = folder.map(bytes);
        if self.folder != folder {
            self.folder = folder;
            self.hidden.clear();
        }
    }

    pub(crate) fn refresh(&mut self, found: &[PathBuf], exists: impl Fn(&Path) -> bool) -> (usize, usize) {
        let Some(folder) = self.folder().filter(|folder| exists(folder)) else { return (0, 0) };
        let before = self.paths.len();
        self.paths.retain(|kept| {
            let path = path_of(kept);
            !path.starts_with(&folder) || found.contains(&path) || exists(&path)
        });
        let left = before - self.paths.len();
        let members = self.paths.clone();
        self.top.retain(|kept| members.contains(kept));
        self.hidden.retain(|hidden| exists(&path_of(hidden)));
        let mut joined = 0;
        for path in found {
            let path = bytes(path);
            if self.full() {
                break;
            }
            if !self.paths.contains(&path) && !self.hidden.contains(&path) {
                self.paths.push(path);
                joined += 1;
            }
        }
        (joined, left)
    }
}

fn full(name: &str) -> String {
    format!("{name} already holds {MEMBERS} repositories, the most a collection can")
}

pub(crate) fn crowded_text() -> String {
    format!("FastKraken keeps at most {COLLECTIONS} collections, so delete one first")
}

pub(crate) fn find(list: &[Collection], id: u64) -> Option<&Collection> {
    list.iter().find(|collection| collection.id == id)
}

pub(crate) fn find_mut(list: &mut [Collection], id: u64) -> Option<&mut Collection> {
    list.iter_mut().find(|collection| collection.id == id)
}

pub(crate) fn names(list: &[Collection], except: Option<u64>) -> Vec<String> {
    list.iter().filter(|collection| Some(collection.id) != except).map(|collection| collection.name.clone()).collect()
}

pub(crate) fn problem(text: &str, taken: &[String]) -> Option<String> {
    let Some(name) = tidy_name(text) else { return Some(String::new()) };
    let name = name.to_lowercase();
    taken
        .iter()
        .find(|other| other.to_lowercase() == name)
        .map(|other| format!("Another collection is already called {other}."))
}

pub(crate) fn seed() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(1, |since| since.as_micros() as u64)
}

fn fresh(list: &[Collection], seed: u64) -> u64 {
    let mut id = seed.max(1);
    while list.iter().any(|collection| collection.id == id) {
        id = id.wrapping_add(1).max(1);
    }
    id
}

pub(crate) fn make(list: &mut Vec<Collection>, seed: u64, name: &str, folder: Option<&Path>, paths: &[PathBuf]) -> Result<u64, String> {
    if list.len() >= COLLECTIONS {
        return Err(crowded_text());
    }
    if let Some(problem) = problem(name, &names(list, None)) {
        return Err(if problem.is_empty() { "Give the collection a name.".to_owned() } else { problem });
    }
    let name = tidy_name(name).unwrap_or_default();
    let id = fresh(list, seed);
    let mut collection = Collection { id, name, folder: folder.map(bytes), ..Collection::default() };
    for path in paths {
        if collection.full() {
            break;
        }
        let _ = collection.add(path);
    }
    list.push(collection);
    Ok(id)
}

pub(crate) fn rename(list: &mut [Collection], id: u64, name: &str) -> Result<String, String> {
    if let Some(problem) = problem(name, &names(list, Some(id))) {
        return Err(if problem.is_empty() { "Give the collection a name.".to_owned() } else { problem });
    }
    let name = tidy_name(name).unwrap_or_default();
    let collection = find_mut(list, id).ok_or("That collection no longer exists")?;
    collection.name = name.clone();
    Ok(name)
}

pub(crate) fn delete(list: &mut Vec<Collection>, id: u64) -> Option<(usize, Collection)> {
    let at = list.iter().position(|collection| collection.id == id)?;
    Some((at, list.remove(at)))
}

pub(crate) fn restore(list: &mut Vec<Collection>, at: usize, collection: Collection) -> bool {
    if let Some(kept) = find_mut(list, collection.id) {
        *kept = collection;
        return true;
    }
    if list.len() >= COLLECTIONS {
        return false;
    }
    list.insert(at.min(list.len()), collection);
    true
}

pub(crate) fn refreshed(list: &mut [Collection], id: u64, folder: &Path, found: &[PathBuf], exists: impl Fn(&Path) -> bool) -> (usize, usize) {
    match find_mut(list, id).filter(|collection| collection.folder().as_deref() == Some(folder)) {
        Some(collection) => collection.refresh(found, exists),
        None => (0, 0),
    }
}

fn unique(list: Vec<Vec<u8>>, cap: usize) -> Vec<Vec<u8>> {
    let mut kept: Vec<Vec<u8>> = Vec::new();
    for item in list {
        if !item.is_empty() && !kept.contains(&item) && kept.len() < cap {
            kept.push(item);
        }
    }
    kept
}

pub(crate) fn sanitized(list: Vec<Collection>) -> Vec<Collection> {
    let mut kept: Vec<Collection> = Vec::new();
    for mut collection in list {
        let Some(name) = tidy_name(&collection.name) else { continue };
        if collection.id == 0 || kept.iter().any(|other| other.id == collection.id) || kept.len() >= COLLECTIONS {
            continue;
        }
        collection.name = suggested(&name, &names(&kept, None));
        collection.folder = collection.folder.filter(|folder| !folder.is_empty());
        collection.paths = unique(collection.paths, MEMBERS);
        let members = collection.paths.clone();
        collection.top = unique(collection.top.into_iter().filter(|kept| members.contains(kept)).collect(), MEMBERS);
        collection.hidden = unique(collection.hidden.into_iter().filter(|hidden| !members.contains(hidden)).collect(), HIDDEN);
        let mut pins = std::collections::BTreeSet::new();
        collection.feature_pins.retain(|name| {
            crate::refs::name_problem(crate::refs::Kind::Branch, name, []).is_none() && pins.insert(name.clone())
        });
        collection.feature_pins.truncate(MEMBERS);
        kept.push(collection);
    }
    kept
}

fn id_of(entry: &Value) -> Option<u64> {
    entry.get("id").and_then(Value::as_u64).filter(|id| *id != 0)
}

fn listed(value: Option<&Value>) -> Vec<Value> {
    value.and_then(Value::as_array).cloned().unwrap_or_default()
}

fn placed(merged: &mut Vec<Value>, ours: &[Value], at: usize, same: impl Fn(&Value, &Value) -> bool) {
    let next = ours[at + 1..].iter().find_map(|later| merged.iter().position(|kept| same(kept, later)));
    merged.insert(next.unwrap_or(merged.len()), ours[at].clone());
}

fn merged_list(before: Option<&Value>, ours: &Value, theirs: Option<&Value>, cap: usize) -> Value {
    let (before, ours, theirs) = (listed(before), listed(Some(ours)), listed(theirs));
    let mut merged: Vec<Value> = theirs.into_iter().filter(|item| !before.contains(item) || ours.contains(item)).collect();
    for (at, item) in ours.iter().enumerate() {
        if !before.contains(item) && !merged.contains(item) {
            placed(&mut merged, &ours, at, |kept, later| kept == later);
        }
    }
    merged.truncate(cap);
    Value::Array(merged)
}

fn merged_entry(before: Option<&Value>, ours: &Value, theirs: &Value) -> Value {
    let (Some(ours), Some(theirs)) = (ours.as_object(), theirs.as_object()) else { return ours.clone() };
    let before = before.and_then(Value::as_object);
    let mut merged = theirs.clone();
    for (key, value) in ours {
        let earlier = before.and_then(|before| before.get(key));
        let value = match key.as_str() {
            "paths" => merged_list(earlier, value, theirs.get(key), MEMBERS),
            "hidden" => merged_list(earlier, value, theirs.get(key), HIDDEN),
            "top" | "feature_pins" => merged_list(earlier, value, theirs.get(key), MEMBERS),
            _ if earlier == Some(value) => theirs.get(key).unwrap_or(value).clone(),
            _ => value.clone(),
        };
        merged.insert(key.clone(), value);
    }
    for key in ["top", "feature_pins"] {
        if !ours.contains_key(key)
            && let Some(earlier) = before.and_then(|before| before.get(key))
        {
            match merged_list(Some(earlier), &Value::Array(Vec::new()), theirs.get(key), MEMBERS) {
                Value::Array(kept) if kept.is_empty() => merged.remove(key),
                kept => merged.insert(key.to_owned(), kept),
            };
        }
    }
    Value::Object(merged)
}

pub(crate) fn merged(ours: &Value, before: Option<&Value>, theirs: &Value) -> Value {
    let (Some(ours), Some(theirs)) = (ours.as_array(), theirs.as_array()) else { return ours.clone() };
    let before = listed(before);
    let of = |list: &[Value], id: Option<u64>| id.and_then(|id| list.iter().find(|entry| id_of(entry) == Some(id)).cloned());
    let mut merged = theirs.clone();
    for old in &before {
        let Some(id) = id_of(old) else { continue };
        if of(ours, Some(id)).is_none() {
            merged.retain(|entry| id_of(entry) != Some(id));
        }
    }
    for (index, entry) in ours.iter().enumerate() {
        let earlier = of(&before, id_of(entry));
        if earlier.as_ref() == Some(entry) {
            continue;
        }
        match merged.iter().position(|other| id_of(other).is_some() && id_of(other) == id_of(entry)) {
            Some(at) => merged[at] = merged_entry(earlier.as_ref(), entry, &merged[at]),
            None => placed(&mut merged, ours, index, |kept, later| id_of(kept).is_some() && id_of(kept) == id_of(later)),
        }
    }
    merged.truncate(COLLECTIONS);
    Value::Array(merged)
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Stamp {
    folder: PathBuf,
    modified: Option<SystemTime>,
}

impl Stamp {
    pub(crate) fn of(folder: &Path) -> Self {
        Self { folder: folder.to_owned(), modified: fs::metadata(folder).and_then(|meta| meta.modified()).ok() }
    }
}

const ADD: Submenu = Submenu { id: "collection.add", title: |_, _| "Add to collection".into(), icon: "plus" };

fn crowded(cx: &App) -> Option<String> {
    settings::memory(cx).is_some_and(|memory| memory.collections.len() >= COLLECTIONS).then(crowded_text)
}

fn chosen(ui: &Ui, target: &Target) -> Option<u64> {
    match target {
        Target::Collection(id) => Some(*id),
        Target::Repo if repos::managing(ui) => ui.repos.shown(),
        _ => None,
    }
}

fn linked(ui: &Ui, target: &Target, cx: &App) -> Option<bool> {
    let id = chosen(ui, target)?;
    let collection = find(&settings::memory(cx)?.collections, id)?;
    Some(collection.folder.is_some())
}

fn repository(ui: &Ui, target: &Target, cx: &App) -> Option<PathBuf> {
    let root = match target {
        Target::Repo if on_repo(ui, target) => ui.root.clone(),
        Target::Tab(index) => tabs::root_at(*index, cx)?,
        _ => return None,
    };
    Some(fs::canonicalize(&root).unwrap_or(root))
}

fn tab_of(target: &Target) -> Option<usize> {
    match target {
        Target::Tab(index) => Some(*index),
        _ => None,
    }
}

pub(crate) const COMMANDS: &[Command] = {
    fn anywhere(_: &Ui, target: &Target, cx: &App) -> Availability {
        if *target != Target::Repo {
            return Availability::Hidden;
        }
        Availability::unless(crowded(cx))
    }
    fn from_tabs(_: &Ui, target: &Target, cx: &App) -> Availability {
        if !matches!(target, Target::Repo | Target::Tab(_)) {
            return Availability::Hidden;
        }
        if tabs::open_roots(cx).is_empty() {
            return Availability::Disabled("Open a repository in a tab first".to_owned());
        }
        Availability::unless(crowded(cx))
    }
    fn from_ticked(ui: &Ui, target: &Target, cx: &App) -> Availability {
        if !matches!(target, Target::Repo | Target::Ticked) || !repos::managing(ui) {
            return Availability::Hidden;
        }
        if ui.repos.picked().is_empty() {
            return Availability::Disabled("Tick the repositories for the collection first".to_owned());
        }
        Availability::unless(crowded(cx))
    }
    fn one(ui: &Ui, target: &Target, cx: &App) -> Availability {
        if repository(ui, target, cx).is_none() {
            return Availability::Hidden;
        }
        Availability::unless(crowded(cx))
    }
    fn named(ui: &Ui, target: &Target, cx: &App) -> Availability {
        if linked(ui, target, cx).is_some() { Availability::Enabled } else { Availability::Hidden }
    }
    fn unlinked(ui: &Ui, target: &Target, cx: &App) -> Availability {
        if linked(ui, target, cx) == Some(false) { Availability::Enabled } else { Availability::Hidden }
    }
    fn following(ui: &Ui, target: &Target, cx: &App) -> Availability {
        if linked(ui, target, cx) == Some(true) { Availability::Enabled } else { Availability::Hidden }
    }
    &[
        Command::new(
            "collection.from-folder",
            Group::Manage,
            |_, _| "New collection from folder…".into(),
            anywhere,
            |_, _| Some(view::Action::Collections(Action::FromFolder)),
        )
        .words(&["group repositories", "workspace", "linked folder", "services", "new clones"])
        .icon("folder"),
        Command::new(
            "collection.from-tabs",
            Group::Manage,
            |_, _| "New collection from open tabs…".into(),
            from_tabs,
            |_, _| Some(view::Action::Collections(Action::FromTabs)),
        )
        .words(&["group repositories", "workspace", "open repositories"])
        .icon("list"),
        Command::new(
            "collection.from-ticked",
            Group::Manage,
            |_, target| {
                if *target == Target::Ticked { "New collection…".into() } else { "New collection from ticked repositories…".into() }
            },
            from_ticked,
            |_, _| Some(view::Action::Collections(Action::FromTicked)),
        )
        .words(&["group repositories", "workspace", "selected repositories"])
        .icon("list"),
        Command::new(
            "collection.add-new",
            Group::Manage,
            |_, _| "New collection…".into(),
            one,
            |_, target| Some(view::Action::Collections(Action::NewFor(tab_of(target)))),
        )
        .under(&ADD)
        .words(&["group repositories", "workspace"])
        .icon("plus"),
        Command::new(
            "collection.rename",
            Group::Manage,
            |_, _| "Rename collection…".into(),
            named,
            |ui, target| chosen(ui, target).map(|id| view::Action::Collections(Action::Rename(id))),
        )
        .words(&["collection name"])
        .icon("pencil"),
        Command::new(
            "collection.link",
            Group::Manage,
            |_, _| "Link collection to folder…".into(),
            unlinked,
            |ui, target| chosen(ui, target).map(|id| view::Action::Collections(Action::Link(id))),
        )
        .words(&["follow a folder", "new clones join"])
        .icon("folder"),
        Command::new(
            "collection.unlink",
            Group::Manage,
            |_, _| "Unlink collection from folder".into(),
            following,
            |ui, target| chosen(ui, target).map(|id| view::Action::Collections(Action::Unlink(id))),
        )
        .words(&["stop following the folder"]),
        Command::new(
            "collection.delete",
            Group::Manage,
            |_, _| "Delete collection".into(),
            named,
            |ui, target| chosen(ui, target).map(|id| view::Action::Collections(Action::Delete(id))),
        )
        .words(&["remove collection", "forget collection"])
        .icon("trash")
        .danger(),
    ]
};

fn add_rows(ui: &Ui, target: &Target, cx: &App) -> Vec<Entry> {
    let (Some(path), Some(memory)) = (repository(ui, target, cx), settings::memory(cx)) else { return Vec::new() };
    let shown = repos::display_name(&path, cx).unwrap_or_else(|| repos::folder_name(&path));
    memory
        .collections
        .iter()
        .map(|collection| {
            let disabled = if collection.contains(&path) {
                Some(format!("{shown} is already in {}", collection.name))
            } else if collection.full() {
                Some(full(&collection.name))
            } else {
                None
            };
            Entry {
                id: "collection.add-to",
                title: collection.name.clone(),
                icon: None,
                group: Group::Manage,
                shortcut: None,
                danger: false,
                action: disabled.is_none().then(|| view::Action::Collections(Action::AddTo(collection.id, tab_of(target)))),
                disabled,
                children: Vec::new(),
                mark: None,
                check: None,
                note: None,
            }
        })
        .collect()
}

fn ticked_rows(ui: &Ui, cx: &App) -> Vec<Entry> {
    let Some(memory) = settings::memory(cx).filter(|_| repos::managing(ui)) else { return Vec::new() };
    let ticked = unique_paths(repos::ticked(ui, cx));
    if ticked.is_empty() {
        return Vec::new();
    }
    memory
        .collections
        .iter()
        .map(|collection| {
            let disabled = if ticked.iter().all(|path| collection.contains(path)) {
                Some(match ticked.as_slice() {
                    [path] => format!("{} is already in {}", shown_name(path, cx), collection.name),
                    _ => format!("The ticked repositories are already in {}", collection.name),
                })
            } else if collection.full() {
                Some(full(&collection.name))
            } else {
                None
            };
            Entry {
                id: "collection.add-ticked",
                title: collection.name.clone(),
                icon: None,
                group: Group::Manage,
                shortcut: None,
                danger: false,
                action: disabled.is_none().then(|| view::Action::Collections(Action::AddTicked(collection.id))),
                disabled,
                children: Vec::new(),
                mark: None,
                check: None,
                note: None,
            }
        })
        .collect()
}

pub(crate) fn extend_menu(ui: &Ui, target: &Target, cx: &App, entries: &mut Vec<Entry>) {
    if let Target::Row(path) = target {
        entries.splice(0..0, repos::row_menu(ui, path, cx));
        return;
    }
    if *target == Target::Ticked {
        let rows = ticked_rows(ui, cx);
        entries.splice(0..0, rows);
        return;
    }
    if *target == Target::Picker {
        entries.splice(0..0, picker_rows(ui, cx));
        return;
    }
    if *target == Target::Projects {
        entries.splice(0..0, projects_rows());
        return;
    }
    let Some(parent) = entries.iter_mut().find(|entry| entry.id == ADD.id) else { return };
    let rows = add_rows(ui, target, cx);
    parent.children.splice(0..0, rows);
}

fn plain(id: &'static str, title: &str, icon: &'static str, group: Group, action: view::Action) -> Entry {
    Entry {
        id,
        title: title.to_owned(),
        icon: Some(icon),
        group,
        shortcut: None,
        danger: false,
        disabled: None,
        action: Some(action),
        children: Vec::new(),
        mark: None,
        check: None,
        note: None,
    }
}

fn picker_rows(ui: &Ui, cx: &App) -> Vec<Entry> {
    let page = ui.repos.page();
    let show = |page: repos::Page| view::Action::Repos(repos::Action::Show(page));
    let mut rows: Vec<Entry> = settings::memory(cx)
        .map(|memory| memory.collections.as_slice())
        .unwrap_or_default()
        .iter()
        .map(|collection| {
            let icon = if collection.folder.is_some() { "folder" } else { "list" };
            let mut row = plain("overview.collection", &collection.name, icon, Group::Repository, show(repos::Page::Collection(collection.id)));
            row.check = Some(page == repos::Page::Collection(collection.id));
            row
        })
        .collect();
    let mut library = plain("overview.library", repos::LIBRARY, "grid", Group::Recent, show(repos::Page::Library(None)));
    library.check = Some(matches!(page, repos::Page::Library(_)));
    rows.push(library);
    rows.push(plain("overview.new", "New collection…", "plus", Group::Create, show(repos::Page::New)));
    rows
}

fn projects_rows() -> Vec<Entry> {
    let act = |action| view::Action::Repos(action);
    vec![
        plain("overview.projects-look", "Look again", "fetch", Group::Manage, act(repos::Action::Rescan)),
        plain("overview.projects-change", "Change…", "folder", Group::Manage, act(repos::Action::ChooseProjects)),
        plain("overview.projects-forget", "Forget", "x", Group::Manage, act(repos::Action::ForgetProjects)),
    ]
}

fn show_row(collection: &Collection) -> Entry {
    Entry {
        id: "collection.show",
        title: format!("Show collection › {}", collection.name),
        icon: Some("list"),
        group: Group::Manage,
        shortcut: None,
        danger: false,
        disabled: None,
        action: Some(view::Action::Collections(Action::Show(Some(collection.id)))),
        children: Vec::new(),
        mark: None,
        check: None,
        note: None,
    }
}

pub(crate) fn palette_rows(ui: &Ui, cx: &App) -> Vec<Entry> {
    let menu = (ADD.title)(ui, &Target::Repo);
    let ticked = match ui.repos.picked().len() {
        1 => "Add 1 ticked repository to collection".to_owned(),
        count => format!("Add {count} ticked repositories to collection"),
    };
    let shown = settings::memory(cx).map(|memory| memory.collections.iter().map(show_row).collect()).unwrap_or_else(Vec::new);
    let titled = |menu: String| {
        move |mut entry: Entry| {
            entry.title = format!("{menu} › {}", entry.title);
            entry
        }
    };
    add_rows(ui, &Target::Repo, cx)
        .into_iter()
        .map(titled(menu))
        .chain(ticked_rows(ui, cx).into_iter().map(titled(ticked)))
        .chain(shown)
        .collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Source {
    Ticked,
    Folder,
    Tabs,
    One,
}

#[derive(Debug)]
pub(crate) enum Purpose {
    New { paths: Vec<PathBuf>, folder: Option<PathBuf>, source: Source, stamp: Option<Stamp>, only: Option<String> },
    Rename(u64),
}

#[derive(Debug)]
pub(crate) struct Ask {
    pub(crate) purpose: Purpose,
    current: String,
    taken: Vec<String>,
}

fn home() -> Option<PathBuf> {
    std::env::var_os("HOME").map(PathBuf::from)
}

pub(crate) fn homely(folder: &Path) -> String {
    crate::start::homely(folder, home().as_deref())
}

pub(crate) fn describe(ask: &Ask) -> Spec {
    let mut spec = match &ask.purpose {
        Purpose::New { paths, folder, source, only, .. } => {
            let kept = match only {
                Some(name) => name.clone(),
                None => format!("the {}", repos::repositories(paths.len().min(MEMBERS))),
            };
            let said = match (source, folder) {
                (Source::Folder, Some(folder)) if paths.is_empty() => format!(
                    "No repositories within three folders of {} yet. Repositories cloned there later join the collection.",
                    homely(folder)
                ),
                (Source::Folder, Some(folder)) => format!(
                    "It holds {kept}{} found within three folders of {}. Repositories cloned there later join it too.",
                    if only.is_some() { "," } else { "" },
                    homely(folder)
                ),
                (Source::Tabs, _) if only.is_some() => format!("It holds {kept}, the one repository open in a tab."),
                (Source::Tabs, _) => format!("It holds {kept} open in tabs."),
                (Source::One, _) => format!("It holds {kept}."),
                (Source::Ticked | Source::Folder, _) if only.is_some() => format!("It holds {kept}, the one repository you ticked."),
                (Source::Ticked | Source::Folder, _) => format!("It holds {kept} you ticked."),
            };
            let mut spec = Spec::new("New collection", "Create").line(said);
            if paths.len() > MEMBERS {
                let out = match paths.len() - MEMBERS {
                    1 => "one is".to_owned(),
                    out => format!("the other {out} are"),
                };
                spec = spec.line(format!("A collection holds at most {MEMBERS} repositories, so {out} left out."));
            }
            spec
        }
        Purpose::Rename(_) => Spec::new("Rename collection", "Rename").line("The repositories in it stay as they are."),
    };
    let taken = ask.taken.clone();
    spec.field = Some(Field {
        label: "Name",
        placeholder: "Name for this collection",
        initial: ask.current.clone(),
        masked: false,
        validate: Box::new(move |text, ui| repos::length(text, ui).or_else(|| problem(text, &taken))),
    });
    spec
}

fn suggested(base: &str, taken: &[String]) -> String {
    let base = tidy_name(base).unwrap_or_else(|| "New collection".to_owned());
    let free = |name: &str| problem(name, taken).is_none();
    if free(&base) {
        return base;
    }
    (2..=taken.len() + 2)
        .map(|n| {
            let suffix = format!(" {n}");
            let stem: String = base.chars().take(settings::NAME_LENGTH - suffix.chars().count()).collect();
            format!("{}{suffix}", stem.trim_end())
        })
        .find(|name| free(name))
        .unwrap_or(base)
}

fn unique_paths(paths: Vec<PathBuf>) -> Vec<PathBuf> {
    let mut kept: Vec<PathBuf> = Vec::new();
    for path in paths {
        let path = fs::canonicalize(&path).unwrap_or(path);
        if !kept.contains(&path) {
            kept.push(path);
        }
    }
    kept
}

fn ask_new(tab: &mut Tab, paths: Vec<PathBuf>, folder: Option<PathBuf>, source: Source, stamp: Option<Stamp>, cx: &mut Context<Tab>) {
    if let Some(reason) = crowded(cx) {
        tab.refuse(reason, cx);
        return;
    }
    if paths.is_empty() && folder.is_none() {
        let reason = match source {
            Source::Tabs => "Open a repository in a tab first",
            _ => "Tick the repositories for the collection first",
        };
        tab.refuse(reason.to_owned(), cx);
        return;
    }
    let taken = settings::memory(cx).map(|memory| names(&memory.collections, None)).unwrap_or_default();
    let base = match (source, &folder) {
        (Source::Folder, Some(folder)) => repos::folder_name(folder),
        (Source::Tabs, _) => "Open tabs".to_owned(),
        _ => "New collection".to_owned(),
    };
    let current = suggested(&base, &taken);
    let paths = unique_paths(paths);
    let only = match paths.as_slice() {
        [path] => Some(shown_name(path, cx)),
        _ => None,
    };
    let purpose = Purpose::New { paths, folder, source, stamp, only };
    prompt::ask(&mut tab.ui, prompt::Kind::Collections(Ask { purpose, current, taken }), cx);
}

fn repository_at(tab: &Tab, at: Option<usize>, cx: &App) -> Option<PathBuf> {
    let root = match at {
        Some(index) => tabs::root_at(index, cx)?,
        None => tab.repo.as_ref()?.root.clone(),
    };
    Some(fs::canonicalize(&root).unwrap_or(root))
}

fn snapshot(cx: &App, id: u64) -> Option<(usize, Collection)> {
    let list = &settings::memory(cx)?.collections;
    let at = list.iter().position(|collection| collection.id == id)?;
    Some((at, list[at].clone()))
}

#[derive(Clone, Debug)]
pub(crate) enum Action {
    Show(Option<u64>),
    FromFolder,
    FolderChosen(PathBuf),
    FromTabs,
    FromTicked,
    NewFor(Option<usize>),
    AddTo(u64, Option<usize>),
    AddTicked(u64),
    AddPath(u64, PathBuf),
    AddDropped(u64, Vec<PathBuf>),
    Remove(u64, PathBuf),
    PutBack(u64, usize, PathBuf),
    Rename(u64),
    Link(u64),
    LinkTo(u64, PathBuf),
    Unlink(u64),
    Look(u64),
    Delete(u64),
    Restore(usize, Collection),
}

pub(crate) fn dispatch(tab: &mut Tab, action: Action, window: &mut Window, cx: &mut Context<Tab>) {
    match action {
        Action::Show(id) => repos::show(tab, id, window, cx),
        Action::FromFolder => {
            if let Some(reason) = crowded(cx) {
                tab.refuse(reason, cx);
                return;
            }
            let ask = chooser::Ask { title: "Make a collection of a folder", button: "Use this folder", want: chooser::Want::Folder, start: None };
            repos::choose_folder(tab, ask, |folder| view::Action::Collections(Action::FolderChosen(folder)), window, cx);
        }
        Action::FolderChosen(folder) => from_folder(tab, folder, cx),
        Action::FromTabs => {
            let paths = tabs::open_roots(cx);
            ask_new(tab, paths, None, Source::Tabs, None, cx);
        }
        Action::FromTicked => {
            let paths = repos::ticked(&tab.ui, cx);
            ask_new(tab, paths, None, Source::Ticked, None, cx);
        }
        Action::NewFor(at) => match repository_at(tab, at, cx) {
            Some(path) => ask_new(tab, vec![path], None, Source::One, None, cx),
            None => tab.refuse("That tab has no repository open".to_owned(), cx),
        },
        Action::AddTo(id, at) => add_to(tab, id, at, cx),
        Action::AddTicked(id) => add_ticked(tab, id, cx),
        Action::AddPath(id, path) => add_path(tab, id, path, cx),
        Action::AddDropped(id, paths) => add_dropped(tab, id, paths, cx),
        Action::Remove(id, path) => remove(tab, id, path, cx),
        Action::PutBack(id, at, path) => {
            let mut put = Err("That collection no longer exists".to_owned());
            Memory::update(cx, |memory| {
                if let Some(collection) = find_mut(&mut memory.collections, id) {
                    put = collection.insert(at, &path);
                }
            });
            if let Err(reason) = put {
                tab.refuse(reason, cx);
            }
        }
        Action::Rename(id) => {
            let Some(memory) = settings::memory(cx) else { return };
            let Some(collection) = find(&memory.collections, id) else { return };
            let ask = Ask { purpose: Purpose::Rename(id), current: collection.name.clone(), taken: names(&memory.collections, Some(id)) };
            prompt::ask(&mut tab.ui, prompt::Kind::Collections(ask), cx);
        }
        Action::Link(id) => {
            let ask = chooser::Ask { title: "Link the collection to a folder", button: "Link to this folder", want: chooser::Want::Folder, start: None };
            repos::choose_folder(tab, ask, move |folder| view::Action::Collections(Action::LinkTo(id, folder)), window, cx);
        }
        Action::LinkTo(id, folder) => link(tab, id, Some(folder), cx),
        Action::Unlink(id) => link(tab, id, None, cx),
        Action::Look(id) => repos::look(tab, id, repos::Look::Asked, cx),
        Action::Delete(id) => delete_collection(tab, id, cx),
        Action::Restore(at, collection) => {
            let mut done = false;
            Memory::update(cx, |memory| done = restore(&mut memory.collections, at, collection));
            if !done {
                tab.refuse(crowded_text(), cx);
            }
        }
    }
    cx.notify();
}

fn from_folder(tab: &mut Tab, folder: PathBuf, cx: &mut Context<Tab>) {
    if let Some(reason) = crowded(cx) {
        tab.refuse(reason, cx);
        return;
    }
    let folder = fs::canonicalize(&folder).unwrap_or(folder);
    if !folder.is_dir() {
        tab.refuse(format!("{} is not a folder", folder.display()), cx);
        return;
    }
    let stamp = Stamp::of(&folder);
    let looked = folder.clone();
    Tab::work(
        cx,
        move || repos::scan(&looked),
        move |tab, found, cx| ask_new(tab, found, Some(folder), Source::Folder, Some(stamp), cx),
    );
}

pub(crate) fn confirm(tab: &mut Tab, ask: Ask, answer: Answer, cx: &mut Context<Tab>) {
    match ask.purpose {
        Purpose::New { paths, folder, stamp, .. } => {
            let seed = seed();
            let mut made = Err("FastKraken could not keep the collection".to_owned());
            Memory::update(cx, |memory| made = make(&mut memory.collections, seed, &answer.text, folder.as_deref(), &paths));
            let id = match made {
                Ok(id) => id,
                Err(reason) => {
                    tab.refuse(reason, cx);
                    return;
                }
            };
            if let Some(stamp) = stamp {
                repos::stamped(tab, id, stamp);
            }
            let Some((_, collection)) = snapshot(cx, id) else { return };
            let mut detail = match &folder {
                Some(folder) => format!(
                    "It holds {} from {}. Repositories cloned there later join it.",
                    repos::repositories(collection.paths.len()),
                    homely(folder)
                ),
                None => format!("It holds {}.", repos::repositories(collection.paths.len())),
            };
            if paths.len() > MEMBERS {
                let out = match paths.len() - MEMBERS {
                    1 => "One more".to_owned(),
                    out => format!("The other {out}"),
                };
                detail.push_str(&format!(" {out} did not fit: a collection holds at most {MEMBERS}."));
            }
            let mut notice = Notice::new(Tone::Success, format!("Created the collection {}", collection.name), detail);
            if repos::managing(&tab.ui) {
                repos::shown_now(tab, Some(id), cx);
            } else if tab.repo.is_none() && tabs::ask(cx, tabs::Request::Overview { page: Some(repos::Page::Collection(id)), toggle: false }) {
                let notice = notice;
                tabs::ask(cx, tabs::Request::Tell(notice));
                cx.notify();
                return;
            } else {
                notice = notice.offer("Show", view::Action::Collections(Action::Show(Some(id))));
            }
            tab.ui.notices.show(notice);
        }
        Purpose::Rename(id) => {
            let mut renamed = Err("That collection no longer exists".to_owned());
            Memory::update(cx, |memory| renamed = rename(&mut memory.collections, id, &answer.text));
            match renamed {
                Ok(name) => {
                    tab.ui.notices.show(Notice::new(Tone::Success, format!("Renamed the collection to {name}"), ""));
                }
                Err(reason) => tab.refuse(reason, cx),
            }
        }
    }
    cx.notify();
}

fn shown_name(path: &Path, cx: &App) -> String {
    repos::display_name(path, cx).unwrap_or_else(|| repos::folder_name(path))
}

fn add_to(tab: &mut Tab, id: u64, at: Option<usize>, cx: &mut Context<Tab>) {
    let Some(path) = repository_at(tab, at, cx) else {
        tab.refuse("That tab has no repository open".to_owned(), cx);
        return;
    };
    add_path(tab, id, path, cx);
}

fn add_path(tab: &mut Tab, id: u64, path: PathBuf, cx: &mut Context<Tab>) {
    let mut added = Err("That collection no longer exists".to_owned());
    Memory::update(cx, |memory| {
        if let Some(collection) = find_mut(&mut memory.collections, id) {
            added = collection.add(&path).map(|added| (added, collection.name.clone()));
        }
    });
    let name = shown_name(&path, cx);
    match added {
        Ok((true, collection)) => {
            tab.ui.notices.show(Notice::new(Tone::Success, format!("Added {name} to {collection}"), ""));
        }
        Ok((false, collection)) => tab.refuse(format!("{name} is already in {collection}"), cx),
        Err(reason) => tab.refuse(reason, cx),
    }
}

fn add_ticked(tab: &mut Tab, id: u64, cx: &mut Context<Tab>) {
    let paths = unique_paths(repos::ticked(&tab.ui, cx));
    if paths.is_empty() {
        tab.refuse("Tick the repositories to add first".to_owned(), cx);
        return;
    }
    add_paths(tab, id, paths, "ticked", cx);
}

fn add_dropped(tab: &mut Tab, id: u64, dropped: Vec<PathBuf>, cx: &mut Context<Tab>) {
    let paths = unique_paths(dropped.into_iter().filter(|path| repos::is_repository(path)).collect());
    if paths.is_empty() {
        tab.refuse("Only a repository's folder can join a collection".to_owned(), cx);
        return;
    }
    add_paths(tab, id, paths, "dropped", cx);
}

fn add_paths(tab: &mut Tab, id: u64, paths: Vec<PathBuf>, which: &str, cx: &mut Context<Tab>) {
    let mut counted = None;
    Memory::update(cx, |memory| {
        if let Some(collection) = find_mut(&mut memory.collections, id) {
            let (mut added, mut already, mut out) = (Vec::new(), 0, 0);
            for path in &paths {
                match collection.add(path) {
                    Ok(true) => added.push(path.clone()),
                    Ok(false) => already += 1,
                    Err(_) => out += 1,
                }
            }
            counted = Some((collection.name.clone(), added, already, out));
        }
    });
    let Some((name, added, already, out)) = counted else {
        tab.refuse("That collection no longer exists".to_owned(), cx);
        return;
    };
    let what = match added.as_slice() {
        [] => {
            let reason = if out > 0 { full(&name) } else { format!("The {which} repositories are already in {name}") };
            tab.refuse(reason, cx);
            return;
        }
        [path] => shown_name(path, cx),
        _ => repos::repositories(added.len()),
    };
    let mut detail = Vec::new();
    match already {
        0 => {}
        1 => detail.push("1 was in it already.".to_owned()),
        already => detail.push(format!("{already} were in it already.")),
    }
    if out > 0 {
        detail.push(format!("{} did not fit: a collection holds at most {MEMBERS}.", repos::repositories(out)));
    }
    tab.ui.notices.show(Notice::new(Tone::Success, format!("Added {what} to {name}"), detail.join(" ")));
}

fn remove(tab: &mut Tab, id: u64, path: PathBuf, cx: &mut Context<Tab>) {
    let Some((_, before)) = snapshot(cx, id) else { return };
    let Some(at) = before.position(&path) else { return };
    let mut removed = false;
    Memory::update(cx, |memory| {
        if let Some(collection) = find_mut(&mut memory.collections, id) {
            removed = collection.remove(&path);
        }
    });
    if !removed {
        return;
    }
    let name = shown_name(&path, cx);
    let detail = match before.folder().filter(|folder| path.starts_with(folder)) {
        Some(folder) => format!("It stays out even though it is in {}. Nothing on disk changes.", homely(&folder)),
        None => "Nothing on disk changes.".to_owned(),
    };
    tab.ui.notices.show(
        Notice::new(Tone::Info, format!("Removed {name} from {}", before.name), detail)
            .offer("Undo", view::Action::Collections(Action::PutBack(id, at, path))),
    );
}

fn link(tab: &mut Tab, id: u64, folder: Option<PathBuf>, cx: &mut Context<Tab>) {
    let folder = folder.map(|folder| fs::canonicalize(&folder).unwrap_or(folder));
    if let Some(folder) = folder.as_ref().filter(|folder| !folder.is_dir()) {
        tab.refuse(format!("{} is not a folder", folder.display()), cx);
        return;
    }
    let mut name = None;
    Memory::update(cx, |memory| {
        if let Some(collection) = find_mut(&mut memory.collections, id) {
            collection.link(folder.as_deref());
            name = Some(collection.name.clone());
        }
    });
    let Some(name) = name else { return };
    let notice = match &folder {
        Some(folder) => Notice::new(
            Tone::Success,
            format!("{name} is linked to {}", homely(folder)),
            "The repositories in it join now, and ones cloned there later join too.",
        ),
        None => Notice::new(Tone::Success, format!("{name} is no longer linked to a folder"), "Its repositories stay in it."),
    };
    tab.ui.notices.show(notice);
    if folder.is_some() {
        repos::look(tab, id, repos::Look::Again, cx);
    }
}

fn delete_collection(tab: &mut Tab, id: u64, cx: &mut Context<Tab>) {
    let mut gone = None;
    Memory::update(cx, |memory| gone = delete(&mut memory.collections, id));
    let Some((at, collection)) = gone else { return };
    if tab.ui.repos.shown() == Some(id) {
        let next = settings::memory(cx)
            .and_then(|memory| memory.collections.get(at).or_else(|| at.checked_sub(1).and_then(|before| memory.collections.get(before))))
            .map(|collection| collection.id);
        repos::show_page(tab, next.map_or(repos::Page::New, repos::Page::Collection), cx);
    }
    let detail = match collection.paths.len() {
        0 => "It was empty.".to_owned(),
        1 => "The repository in it is untouched.".to_owned(),
        _ => format!("The {} in it are untouched.", repos::repositories(collection.paths.len())),
    };
    tab.ui.notices.show(
        Notice::new(Tone::Info, format!("Deleted the collection {}", collection.name), detail)
            .offer("Undo", view::Action::Collections(Action::Restore(at, collection))),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths(names: &[&str]) -> Vec<PathBuf> {
        names.iter().map(PathBuf::from).collect()
    }

    fn named(list: &[Collection]) -> Vec<&str> {
        list.iter().map(|collection| collection.name.as_str()).collect()
    }

    fn hidden(collection: &Collection) -> Vec<PathBuf> {
        collection.hidden.iter().map(|bytes| path_of(bytes)).collect()
    }

    #[test]
    fn one_bad_collection_or_path_does_not_lose_the_rest() {
        let memory: Memory = serde_json::from_str(
            r#"{"collections": [
                {"id": 7, "name": "Cedar platform", "folder": [47, 99], "paths": [[47, 99, 47, 97], "nope", [47, 99, 47, 98], 3, [47, 99, 47, 97]], "hidden": [[47, 99, 47, 122]], "sort": "name"},
                12,
                {"id": 8, "name": 5, "paths": [[47, 120]]},
                {"id": 9, "name": "  Personal\n  work ", "folder": "elsewhere", "paths": {"not": "a list"}},
                {"id": 7, "name": "Twin", "paths": []},
                {"name": "No id"},
                {"id": 10, "name": "Lists", "paths": [[47, 108]], "hidden": [[47, 108], [47, 109]]}
            ]}"#,
        )
        .unwrap();
        let list = sanitized(memory.collections);
        assert_eq!(named(&list), ["Cedar platform", "Personal work", "Lists"]);
        assert_eq!(list[0].paths(), paths(&["/c/a", "/c/b"]));
        assert_eq!(list[0].folder(), Some(PathBuf::from("/c")));
        assert_eq!(hidden(&list[0]), paths(&["/c/z"]));
        assert_eq!((list[1].folder(), list[1].paths.len()), (None, 0));
        assert_eq!(hidden(&list[2]), paths(&["/m"]));
        let damaged: Memory = serde_json::from_str(r#"{"collections": "all of them", "favourites": [[47]]}"#).unwrap();
        assert!(damaged.collections.is_empty());
        assert_eq!(damaged.favourites(), [PathBuf::from("/")]);
    }

    #[test]
    fn names_are_tidied_unique_and_collections_and_members_are_capped() {
        let mut list = Vec::new();
        let cedar = make(&mut list, 5, "  Cedar \n platform ", None, &paths(&["/c/a", "/c/b", "/c/a"])).unwrap();
        assert_eq!((cedar, named(&list)), (5, vec!["Cedar platform"]));
        assert_eq!(list[0].paths(), paths(&["/c/a", "/c/b"]));
        assert_eq!(make(&mut list, 5, "cedar PLATFORM", None, &[]), Err("Another collection is already called Cedar platform.".to_owned()));
        assert_eq!(make(&mut list, 5, "   ", None, &[]), Err("Give the collection a name.".to_owned()));
        let long = make(&mut list, 5, &"x".repeat(80), None, &[]).unwrap();
        assert_eq!(long, 6);
        assert_eq!(find(&list, long).unwrap().name.chars().count(), settings::NAME_LENGTH);
        assert_eq!(problem("Cedar Platform", &names(&list, None)), Some("Another collection is already called Cedar platform.".to_owned()));
        assert_eq!(problem("Cedar Platform", &names(&list, Some(cedar))), None);
        assert_eq!(problem(" ", &[]), Some(String::new()));
        assert_eq!(rename(&mut list, cedar, "CEDAR platform"), Ok("CEDAR platform".to_owned()));
        assert!(rename(&mut list, long, "cedar platform").unwrap_err().contains("already called CEDAR platform"));
        for n in list.len()..COLLECTIONS {
            make(&mut list, 100, &format!("Group {n}"), None, &[]).unwrap();
        }
        assert_eq!(list.len(), COLLECTIONS);
        assert_eq!(make(&mut list, 100, "One more", None, &[]), Err(crowded_text()));
        let mut ids: Vec<u64> = list.iter().map(|collection| collection.id).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), COLLECTIONS);

        let many: Vec<PathBuf> = (0..MEMBERS + 31).map(|n| PathBuf::from(format!("/many/{n}"))).collect();
        let mut list = Vec::new();
        let id = make(&mut list, 1, "Many", None, &many).unwrap();
        let collection = find_mut(&mut list, id).unwrap();
        assert_eq!(collection.paths.len(), MEMBERS);
        assert!(collection.full());
        assert_eq!(collection.add(Path::new("/many/0")), Ok(false));
        assert_eq!(collection.add(Path::new("/one-too-many")), Err(full("Many")));
        assert!(collection.remove(Path::new("/many/5")));
        assert_eq!(collection.add(Path::new("/one-too-many")), Ok(true));
        assert!(collection.hidden.is_empty());
        let loaded = sanitized(vec![Collection { id: 3, name: "Big".into(), paths: many.iter().map(|path| bytes(path)).collect(), ..Collection::default() }]);
        assert_eq!(loaded[0].paths.len(), MEMBERS);
    }

    #[test]
    fn a_deleted_collection_comes_back_where_it_was() {
        let mut list = Vec::new();
        for name in ["Cedar", "Oak", "Elm"] {
            make(&mut list, 1, name, None, &paths(&["/r/a"])).unwrap();
        }
        let oak = list[1].id;
        let (at, gone) = delete(&mut list, oak).unwrap();
        assert_eq!((at, named(&list)), (1, vec!["Cedar", "Elm"]));
        assert!(delete(&mut list, oak).is_none());
        assert!(restore(&mut list, at, gone.clone()));
        assert_eq!(named(&list), ["Cedar", "Oak", "Elm"]);
        assert_eq!(find(&list, oak), Some(&gone));
        find_mut(&mut list, oak).unwrap().paths.clear();
        assert!(restore(&mut list, 0, gone.clone()));
        assert_eq!((named(&list), find(&list, oak)), (vec!["Cedar", "Oak", "Elm"], Some(&gone)));
    }

    #[test]
    fn a_linked_folder_keeps_removed_members_out_and_takes_new_clones() {
        let folder = PathBuf::from("/code/cedar");
        let mut on_disk: Vec<PathBuf> = paths(&["/code/cedar", "/code/cedar/api", "/code/cedar/web", "/code/cedar/team/auth", "/elsewhere/notes"]);
        let exists = |disk: &[PathBuf]| {
            let disk = disk.to_vec();
            move |path: &Path| disk.iter().any(|kept| kept == path)
        };
        let mut list = Vec::new();
        let found = paths(&["/code/cedar/api", "/code/cedar/team/auth", "/code/cedar/web"]);
        let id = make(&mut list, 1, "Cedar", Some(&folder), &found).unwrap();
        let cedar = find_mut(&mut list, id).unwrap();
        assert_eq!(cedar.add(Path::new("/elsewhere/notes")), Ok(true));
        assert!(cedar.remove(Path::new("/code/cedar/web")));
        assert!(cedar.remove(Path::new("/elsewhere/notes")));
        assert_eq!(hidden(&cedar), paths(&["/code/cedar/web"]));
        assert_eq!(cedar.refresh(&found, exists(&on_disk)), (0, 0));
        assert_eq!(cedar.paths(), paths(&["/code/cedar/api", "/code/cedar/team/auth"]));

        on_disk.push(PathBuf::from("/code/cedar/billing"));
        let found = paths(&["/code/cedar/api", "/code/cedar/billing", "/code/cedar/team/auth", "/code/cedar/web"]);
        assert_eq!(cedar.refresh(&found, exists(&on_disk)), (1, 0));
        assert_eq!(cedar.paths(), paths(&["/code/cedar/api", "/code/cedar/team/auth", "/code/cedar/billing"]));
        assert_eq!(hidden(&cedar), paths(&["/code/cedar/web"]));

        on_disk.retain(|path| path != Path::new("/code/cedar/api") && path != Path::new("/code/cedar/web"));
        let found = paths(&["/code/cedar/billing", "/code/cedar/team/auth"]);
        assert_eq!(cedar.refresh(&found, exists(&on_disk)), (0, 1));
        assert_eq!(cedar.paths(), paths(&["/code/cedar/team/auth", "/code/cedar/billing"]));
        assert!(cedar.hidden.is_empty());

        assert_eq!(cedar.add(Path::new("/elsewhere/notes")), Ok(true));
        let unmounted = |path: &Path| !path.starts_with("/code");
        assert_eq!(cedar.refresh(&[], unmounted), (0, 0));
        assert_eq!(cedar.paths.len(), 3);

        assert!(cedar.remove(Path::new("/code/cedar/billing")));
        assert_eq!(cedar.add(Path::new("/code/cedar/billing")), Ok(true));
        assert!(cedar.hidden.is_empty());
        assert!(cedar.remove(Path::new("/code/cedar/billing")));
        cedar.link(None);
        assert!(cedar.hidden.is_empty() && cedar.folder.is_none());
        assert_eq!(cedar.refresh(&found, exists(&on_disk)), (0, 0));
        assert_eq!(refreshed(&mut list, id, &folder, &found, exists(&on_disk)), (0, 0));
        find_mut(&mut list, id).unwrap().link(Some(&folder));
        assert_eq!(refreshed(&mut list, id, Path::new("/code/other"), &found, exists(&on_disk)), (0, 0));
        assert_eq!(refreshed(&mut list, id, &folder, &found, exists(&on_disk)), (1, 0));
    }

    fn json(list: &[Collection]) -> Value {
        serde_json::to_value(list).unwrap()
    }

    fn read(value: Value) -> Vec<Collection> {
        sanitized(serde_json::from_value::<Vec<Collection>>(value).unwrap())
    }

    #[test]
    fn two_instances_editing_different_collections_keep_both_edits() {
        let mut base = Vec::new();
        let cedar = make(&mut base, 1, "Cedar", None, &paths(&["/c/a"])).unwrap();
        let oak = make(&mut base, 2, "Oak", None, &paths(&["/o/a"])).unwrap();
        let mut one = base.clone();
        rename(&mut one, cedar, "Cedar platform").unwrap();
        let elm = make(&mut one, 3, "Elm", None, &[]).unwrap();
        let file = merged(&json(&one), Some(&json(&base)), &json(&base));
        let mut two = base.clone();
        find_mut(&mut two, oak).unwrap().add(Path::new("/o/b")).unwrap();
        delete(&mut two, cedar);
        let file = read(merged(&json(&two), Some(&json(&base)), &file));
        assert_eq!(named(&file), ["Oak", "Elm"]);
        assert_eq!(find(&file, oak).unwrap().paths(), paths(&["/o/a", "/o/b"]));
        assert!(find(&file, elm).is_some());
        let unchanged = merged(&json(&base), Some(&json(&base)), &json(&file));
        assert_eq!(read(unchanged), file);
        let fresh = merged(&json(&base), None, &Value::Array(Vec::new()));
        assert_eq!(read(fresh), base);
    }

    #[test]
    fn two_instances_editing_the_same_collection_keep_each_change_they_made() {
        let mut base = Vec::new();
        let cedar = make(&mut base, 1, "Cedar", Some(Path::new("/c")), &paths(&["/c/a", "/c/b", "/c/c"])).unwrap();
        let mut one = base.clone();
        rename(&mut one, cedar, "Cedar platform").unwrap();
        find_mut(&mut one, cedar).unwrap().remove(Path::new("/c/b"));
        find_mut(&mut one, cedar).unwrap().add(Path::new("/x/one")).unwrap();
        let mut file = json(&one);
        file[0]["sort"] = Value::from("name");
        let mut two = base.clone();
        find_mut(&mut two, cedar).unwrap().add(Path::new("/x/two")).unwrap();
        find_mut(&mut two, cedar).unwrap().remove(Path::new("/c/c"));
        let written = merged(&json(&two), Some(&json(&base)), &file);
        assert_eq!(written[0]["sort"], "name");
        let file = read(written);
        let kept = find(&file, cedar).unwrap();
        assert_eq!(kept.name, "Cedar platform");
        assert_eq!(kept.paths(), paths(&["/c/a", "/x/one", "/x/two"]));
        assert_eq!(hidden(&kept), paths(&["/c/b", "/c/c"]));
        assert_eq!(kept.folder(), Some(PathBuf::from("/c")));

        let mut three = file.clone();
        rename(&mut three, cedar, "Cedar again").unwrap();
        let mut gone = file.clone();
        delete(&mut gone, cedar);
        let deleted = merged(&json(&gone), Some(&json(&file)), &json(&file));
        let kept = read(merged(&json(&three), Some(&json(&file)), &deleted));
        assert_eq!(named(&kept), ["Cedar again"]);
        let untouched = read(merged(&json(&file), Some(&json(&file)), &deleted));
        assert!(untouched.is_empty());
    }

    #[test]
    fn undo_after_a_save_puts_the_member_and_the_collection_back_in_their_places_in_the_file() {
        let mut list = Vec::new();
        let cedar = make(&mut list, 1, "Cedar", None, &paths(&["/r/a", "/r/b", "/r/c"])).unwrap();
        let oak = make(&mut list, 2, "Oak", None, &paths(&["/r/a"])).unwrap();
        make(&mut list, 3, "Elm", None, &[]).unwrap();
        let saved = json(&list);
        let mut cut = list.clone();
        let at = find(&cut, cedar).unwrap().position(Path::new("/r/b")).unwrap();
        assert!(find_mut(&mut cut, cedar).unwrap().remove(Path::new("/r/b")));
        let (index, gone) = delete(&mut cut, oak).unwrap();
        let mut file = merged(&json(&cut), Some(&saved), &saved);
        let mut back = cut.clone();
        assert_eq!(find_mut(&mut back, cedar).unwrap().insert(at, Path::new("/r/b")), Ok(true));
        assert!(restore(&mut back, index, gone));
        assert_eq!(read(merged(&json(&back), Some(&json(&cut)), &file)), back);

        file[0]["paths"].as_array_mut().unwrap().push(serde_json::json!(b"/r/d".to_vec()));
        file.as_array_mut().unwrap().push(serde_json::json!({"id": 9, "name": "Ash", "paths": []}));
        let kept = read(merged(&json(&back), Some(&json(&cut)), &file));
        assert_eq!(named(&kept), ["Cedar", "Oak", "Elm", "Ash"]);
        assert_eq!(find(&kept, cedar).unwrap().paths(), paths(&["/r/a", "/r/b", "/r/c", "/r/d"]));
    }

    #[test]
    fn a_refused_put_back_keeps_the_member_out() {
        let found: Vec<PathBuf> = (0..=MEMBERS).map(|n| PathBuf::from(format!("/c/r{n:03}"))).collect();
        let mut list = Vec::new();
        let id = make(&mut list, 1, "Cedar", Some(Path::new("/c")), &found).unwrap();
        let cedar = find_mut(&mut list, id).unwrap();
        assert!(cedar.remove(Path::new("/c/r005")));
        assert_eq!(cedar.refresh(&found, |_| true), (1, 0));
        assert!(cedar.full());
        assert_eq!(cedar.insert(5, Path::new("/c/r005")), Err(full("Cedar")));
        assert_eq!(hidden(cedar), paths(&["/c/r005"]));
        assert_eq!(cedar.refresh(&found, |_| true), (0, 0));
        assert!(!cedar.contains(Path::new("/c/r005")));
        let removed: Vec<PathBuf> = (0..=MEMBERS).map(|n| PathBuf::from(format!("/c/r{n:03}"))).collect();
        for path in &removed {
            cedar.remove(path);
        }
        assert!(cedar.paths.is_empty() && cedar.hidden.len() == MEMBERS);
        assert!(!cedar.hidden.contains(&bytes(Path::new("/c/r005"))));
    }

    #[test]
    fn a_new_name_is_suggested_when_the_plain_one_is_taken() {
        let taken = vec!["Open tabs".to_owned(), "open tabs 2".to_owned()];
        assert_eq!(suggested("Open tabs", &taken), "Open tabs 3");
        assert_eq!(suggested(" cedar\n", &taken), "cedar");
        assert_eq!(suggested("", &[]), "New collection");
        let long = "x".repeat(settings::NAME_LENGTH);
        let taken = vec![long.clone(), format!("{} 2", "x".repeat(settings::NAME_LENGTH - 2))];
        let offered = suggested(&long, &taken);
        assert_eq!(offered, format!("{} 3", "x".repeat(settings::NAME_LENGTH - 2)));
        let spaced = format!("{} y", "x".repeat(settings::NAME_LENGTH - 2));
        assert_eq!(suggested(&spaced, &[spaced.clone()]), format!("{} 2", "x".repeat(settings::NAME_LENGTH - 2)));
        let crowded: Vec<String> = std::iter::once(long.clone())
            .chain((2..=COLLECTIONS).map(|n| format!("{} {n}", "x".repeat(settings::NAME_LENGTH - 1 - n.to_string().len()))))
            .collect();
        let offered = suggested(&long, &crowded);
        assert!(problem(&offered, &crowded).is_none() && offered.chars().count() == settings::NAME_LENGTH, "{offered}");
        let loaded = sanitized(vec![
            Collection { id: 1, name: "Cedar".into(), ..Collection::default() },
            Collection { id: 2, name: " cedar ".into(), ..Collection::default() },
            Collection { id: 3, name: "Cedar 2".into(), ..Collection::default() },
        ]);
        assert_eq!(named(&loaded), ["Cedar", "cedar 2", "Cedar 2 2"]);
    }

    #[test]
    fn a_removed_member_goes_back_in_its_place_and_relinking_the_same_folder_keeps_it_out() {
        let mut list = Vec::new();
        let id = make(&mut list, 1, "Cedar", Some(Path::new("/c")), &paths(&["/c/a", "/c/b", "/c/c"])).unwrap();
        let cedar = find_mut(&mut list, id).unwrap();
        assert_eq!(cedar.position(Path::new("/c/b")), Some(1));
        assert!(cedar.remove(Path::new("/c/b")));
        assert_eq!(hidden(cedar), paths(&["/c/b"]));
        assert_eq!(cedar.insert(1, Path::new("/c/b")), Ok(true));
        assert_eq!((cedar.paths(), cedar.hidden.len()), (paths(&["/c/a", "/c/b", "/c/c"]), 0));
        assert_eq!(cedar.insert(0, Path::new("/c/b")), Ok(false));
        assert_eq!(cedar.insert(9, Path::new("/elsewhere")), Ok(true));
        assert_eq!(cedar.position(Path::new("/elsewhere")), Some(3));
        assert!(cedar.remove(Path::new("/c/c")));
        cedar.link(Some(Path::new("/c")));
        assert_eq!(hidden(cedar), paths(&["/c/c"]));
        cedar.link(Some(Path::new("/d")));
        assert!(cedar.hidden.is_empty());
        assert_eq!(cedar.folder(), Some(PathBuf::from("/d")));
    }

    fn merged_entry_list(ours: &Collection, before: &Value, theirs: &Value) -> Vec<Collection> {
        serde_json::from_value(merged(&serde_json::to_value(vec![ours.clone()]).unwrap(), Some(before), theirs)).unwrap()
    }

    #[test]
    fn rows_kept_at_the_top_leave_with_their_repository_and_merge_like_members() {
        let mut collection = Collection { id: 4, name: "Ridge".into(), ..Collection::default() };
        let (a, b) = (Path::new("/r/a"), Path::new("/r/b"));
        collection.add(a).unwrap();
        collection.add(b).unwrap();
        assert!(!collection.keep(Path::new("/r/z"), true));
        assert!(collection.keep(b, true) && !collection.keep(b, true));
        assert_eq!(collection.kept(), [b.to_path_buf()]);
        assert!(collection.keeps(b) && !collection.keeps(a));
        collection.remove(b);
        assert!(collection.kept().is_empty());
        collection.add(b).unwrap();
        collection.keep(a, true);
        let before = serde_json::to_value(vec![collection.clone()]).unwrap();
        let mut ours = collection.clone();
        ours.keep(b, true);
        let mut theirs = collection.clone();
        theirs.keep(a, false);
        let merged = merged(&serde_json::to_value(vec![ours]).unwrap(), Some(&before), &serde_json::to_value(vec![theirs]).unwrap());
        let merged: Vec<Collection> = serde_json::from_value(merged).unwrap();
        assert_eq!(merged[0].kept(), [b.to_path_buf()]);
        let saved = serde_json::to_value(vec![merged[0].clone()]).unwrap();
        let mut dropped = merged[0].clone();
        dropped.keep(b, false);
        let file = merged_entry_list(&dropped, &saved, &saved);
        assert!(file[0].kept().is_empty() && file[0].paths == merged[0].paths);
        let mut other = merged[0].clone();
        other.keep(a, true);
        let theirs = serde_json::to_value(vec![other]).unwrap();
        assert_eq!(merged_entry_list(&dropped, &saved, &theirs)[0].kept(), [a.to_path_buf()]);
        let plain = serde_json::to_value(Collection { id: 5, name: "Plain".into(), ..Collection::default() }).unwrap();
        assert!(plain.get("top").is_none());
        let loaded = sanitized(vec![Collection { id: 6, name: "Odd".into(), paths: vec![b"/r/a".to_vec()], top: vec![b"/r/a".to_vec(), b"/r/x".to_vec()], ..Collection::default() }]);
        assert_eq!(loaded[0].kept(), [a.to_path_buf()]);
    }
}
