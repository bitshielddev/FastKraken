use super::pace::{GIT, TREE};
use notify::{
    EventKind, RecommendedWatcher, RecursiveMode, Watcher,
    event::{CreateKind, RemoveKind},
};
use std::{
    collections::{HashMap, HashSet},
    ffi::OsStr,
    fs,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

const DEPTH: usize = 3;
const HELD: usize = 256;
const LEARNED: usize = 512;
pub(crate) const ASKED: usize = 64;
const RECENT: Duration = Duration::from_secs(5);

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Place {
    pub(crate) key: PathBuf,
    pub(crate) root: PathBuf,
    pub(crate) git: Vec<PathBuf>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Stir {
    pub(crate) bits: u8,
    pub(crate) ask: Vec<PathBuf>,
    pub(crate) stirred: Option<Instant>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Traffic {
    pub(crate) events: u64,
    pub(crate) kept: u64,
    pub(crate) ignored: u64,
    pub(crate) noise: u64,
}

#[derive(Default)]
struct Member {
    learned: HashMap<PathBuf, bool>,
    asked: HashMap<PathBuf, u64>,
    held: Vec<Vec<PathBuf>>,
    era: u64,
    heard: Option<Instant>,
    traffic: Traffic,
}

enum Verdict {
    Ignored,
    Kept,
    Unknown(Vec<PathBuf>),
}

#[derive(Default)]
pub(crate) struct Router {
    keys: Vec<PathBuf>,
    members: Vec<Member>,
    prefixes: Vec<(PathBuf, usize, bool)>,
    inbox: HashMap<usize, Stir>,
}

fn folders(relative: &Path, folder: bool) -> Vec<PathBuf> {
    let parts: Vec<_> = relative.components().collect();
    let within = if folder { parts.len() } else { parts.len().saturating_sub(1) };
    (1..=within.min(DEPTH)).map(|count| parts[..count].iter().collect()).collect()
}

fn under(path: &[u8], prefix: &[u8]) -> bool {
    path.starts_with(prefix) && path.get(prefix.len()).is_none_or(|byte| *byte == b'/')
}

fn git_bits(relative: &Path) -> u8 {
    if crate::watch::inside_git(relative) != 0 || relative == Path::new("config") || relative == Path::new("FETCH_HEAD") {
        GIT
    } else {
        0
    }
}

impl Member {
    fn verdict(&self, chain: &[PathBuf]) -> Verdict {
        let mut unknown = Vec::new();
        for folder in chain {
            match self.learned.get(folder) {
                Some(true) => return Verdict::Ignored,
                Some(false) => {}
                None => unknown.push(folder.clone()),
            }
        }
        if unknown.is_empty() { Verdict::Kept } else { Verdict::Unknown(unknown) }
    }

    fn ask(&mut self, unknown: Vec<PathBuf>, stir: &mut Stir) {
        for folder in unknown {
            if !self.asked.contains_key(&folder) {
                self.asked.insert(folder.clone(), self.era);
                stir.ask.push(folder);
            }
        }
    }

    fn forget(&mut self) {
        self.learned.clear();
        self.era += 1;
    }

    fn rescanned(&self, now: Instant) -> u8 {
        let busy = self.heard.is_some_and(|at| now.saturating_duration_since(at) <= RECENT);
        if busy { TREE | GIT } else { GIT }
    }
}

impl Router {
    pub(crate) fn new(places: &[Place], previous: Option<&Router>) -> Self {
        let mut router = Self::default();
        for (index, place) in places.iter().enumerate() {
            let kept = previous.and_then(|previous| previous.keys.iter().position(|key| *key == place.key));
            let member = match kept {
                Some(at) => Member {
                    learned: previous.map(|previous| previous.members[at].learned.clone()).unwrap_or_default(),
                    traffic: previous.map(|previous| previous.members[at].traffic).unwrap_or_default(),
                    ..Member::default()
                },
                None => Member::default(),
            };
            router.keys.push(place.key.clone());
            router.members.push(member);
            router.prefixes.push((place.root.clone(), index, false));
            for git in &place.git {
                router.prefixes.push((git.clone(), index, true));
            }
        }
        router.prefixes.sort_by(|left, right| right.0.components().count().cmp(&left.0.components().count()).then(left.0.cmp(&right.0)));
        router.prefixes.dedup();
        router
    }

    pub(crate) fn traffic(&self, key: &Path) -> Traffic {
        self.keys.iter().position(|known| known == key).map_or_else(Traffic::default, |at| self.members[at].traffic)
    }

    pub(crate) fn route(&mut self, path: &Path, folder: bool, rescan: bool, now: Instant) -> bool {
        let bytes = path.as_os_str().as_bytes();
        let Some(at) = self.prefixes.iter().position(|(prefix, _, _)| under(bytes, prefix.as_os_str().as_bytes())) else { return false };
        let prefix = self.prefixes[at].0.as_os_str().as_bytes();
        let matched: Vec<(usize, bool)> = self.prefixes[at..]
            .iter()
            .take_while(|(other, _, _)| other.as_os_str().as_bytes() == prefix)
            .map(|(_, member, git)| (*member, *git))
            .collect();
        let rest = &bytes[prefix.len()..];
        let relative = Path::new(OsStr::from_bytes(rest.strip_prefix(b"/").unwrap_or(rest)));
        let mut signal = false;
        for (member, git) in matched {
            signal |= self.arrive(member, path, relative, git, folder, rescan, now);
        }
        signal
    }

    fn arrive(&mut self, index: usize, path: &Path, relative: &Path, git: bool, folder: bool, rescan: bool, now: Instant) -> bool {
        let member = &mut self.members[index];
        member.traffic.events += 1;
        let whole = rescan && !git && relative.as_os_str().is_empty();
        if !rescan {
            member.heard = Some(now);
        }
        let bits = if whole {
            member.rescanned(now)
        } else if git {
            if relative == Path::new("info/exclude") {
                member.forget();
                TREE
            } else {
                git_bits(relative)
            }
        } else if let Some(at) = relative.components().position(|part| part.as_os_str() == ".git") {
            let inner: PathBuf = relative.components().skip(at + 1).collect();
            if inner.as_os_str().is_empty() || crate::watch::inside_git(&inner) != 0 { TREE } else { 0 }
        } else if relative.file_name().is_some_and(|name| name == ".gitignore") {
            member.forget();
            TREE
        } else {
            let folder = folder || rescan;
            let mut chain = folders(relative, folder);
            let mut verdict = member.verdict(&chain);
            if !folder
                && !matches!(verdict, Verdict::Ignored)
                && relative.components().count() <= DEPTH
                && fs::symlink_metadata(path).is_ok_and(|meta| meta.is_dir())
            {
                chain = folders(relative, true);
                verdict = member.verdict(&chain);
            }
            match verdict {
                Verdict::Ignored => {
                    member.traffic.ignored += 1;
                    return false;
                }
                Verdict::Kept => TREE,
                Verdict::Unknown(_) if member.held.len() >= HELD => TREE,
                Verdict::Unknown(unknown) => {
                    let stir = self.inbox.entry(index).or_default();
                    stir.stirred = Some(now);
                    if !member.held.contains(&chain) {
                        member.held.push(chain);
                    }
                    let asked = stir.ask.len();
                    member.ask(unknown, stir);
                    return stir.ask.len() > asked;
                }
            }
        };
        let stir = self.inbox.entry(index).or_default();
        stir.stirred = Some(now);
        if bits == 0 {
            member.traffic.noise += 1;
            return false;
        }
        member.traffic.kept += 1;
        let fresh = stir.bits | bits != stir.bits;
        stir.bits |= bits;
        fresh
    }

    pub(crate) fn everywhere(&mut self, now: Instant) -> bool {
        for index in 0..self.members.len() {
            let bits = self.members[index].rescanned(now);
            let stir = self.inbox.entry(index).or_default();
            stir.bits |= bits;
            stir.stirred = Some(now);
        }
        !self.members.is_empty()
    }

    pub(crate) fn take(&mut self) -> Vec<(PathBuf, Stir)> {
        self.inbox.drain().map(|(index, stir)| (self.keys[index].clone(), stir)).collect()
    }

    pub(crate) fn learn(&mut self, key: &Path, asked: &[PathBuf], answer: Option<&HashSet<PathBuf>>) -> Stir {
        let mut stir = Stir::default();
        let Some(index) = self.keys.iter().position(|known| known == key) else { return stir };
        let member = &mut self.members[index];
        for folder in asked {
            let era = member.asked.remove(folder);
            if let (Some(answer), Some(era)) = (answer, era)
                && era == member.era
            {
                if member.learned.len() >= LEARNED {
                    member.learned.clear();
                }
                member.learned.insert(folder.clone(), answer.contains(folder));
            }
        }
        let held = std::mem::take(&mut member.held);
        for chain in held {
            match member.verdict(&chain) {
                Verdict::Ignored => member.traffic.ignored += 1,
                Verdict::Kept => {
                    member.traffic.kept += 1;
                    stir.bits |= TREE;
                }
                Verdict::Unknown(_) if answer.is_none() => stir.bits |= TREE,
                Verdict::Unknown(unknown) => {
                    member.ask(unknown, &mut stir);
                    member.held.push(chain);
                }
            }
        }
        stir
    }
}

pub(crate) fn handle(router: &Mutex<Router>, event: notify::Result<notify::Event>) -> bool {
    let Ok(mut router) = router.lock() else { return false };
    let now = Instant::now();
    match event {
        Ok(event) if matches!(event.kind, EventKind::Access(_)) => false,
        Ok(event) if event.need_rescan() && event.paths.is_empty() => router.everywhere(now),
        Ok(event) => {
            let folder = matches!(event.kind, EventKind::Create(CreateKind::Folder) | EventKind::Remove(RemoveKind::Folder));
            let rescan = event.need_rescan();
            event.paths.iter().fold(false, |signal, path| router.route(path, folder, rescan, now) | signal)
        }
        Err(_) => router.everywhere(now),
    }
}

pub(crate) fn outermost(places: &[Place]) -> Vec<PathBuf> {
    let mut all: Vec<PathBuf> = places.iter().flat_map(|place| std::iter::once(place.root.clone()).chain(place.git.iter().cloned())).collect();
    all.sort();
    all.dedup();
    all.iter().filter(|path| !all.iter().any(|outer| outer != *path && path.starts_with(outer))).cloned().collect()
}

pub(crate) struct Watching {
    pub(crate) places: Vec<Place>,
    pub(crate) folders: Vec<PathBuf>,
    pub(crate) router: Arc<Mutex<Router>>,
    _watcher: RecommendedWatcher,
}

pub(crate) fn watch(places: Vec<Place>, previous: Option<&Watching>) -> Result<(Watching, async_channel::Receiver<()>), String> {
    let router = {
        let before = previous.and_then(|previous| previous.router.lock().ok());
        Router::new(&places, before.as_deref())
    };
    let router = Arc::new(Mutex::new(router));
    let (send, ready) = async_channel::bounded(1);
    let routing = Arc::clone(&router);
    let mut watcher = notify::recommended_watcher(move |event| {
        if handle(&routing, event) {
            let _ = send.try_send(());
        }
    })
    .map_err(|error| error.to_string())?;
    let mut folders = Vec::new();
    let mut adding = watcher.paths_mut();
    for folder in outermost(&places) {
        if adding.add(&folder, RecursiveMode::Recursive).is_ok() {
            folders.push(folder);
        }
    }
    adding.commit().map_err(|error| error.to_string())?;
    Ok((Watching { places, folders, router, _watcher: watcher }, ready))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn place(key: &str, root: &str, git: &[&str]) -> Place {
        Place { key: key.into(), root: root.into(), git: git.iter().map(PathBuf::from).collect() }
    }

    fn router() -> Router {
        Router::new(
            &[
                place("/w/app", "/w/app", &["/w/app/.git"]),
                place("/w/app/vendor/lib", "/w/app/vendor/lib", &["/w/app/vendor/lib/.git"]),
                place("/w/review", "/w/review", &["/w/app/.git/worktrees/review", "/w/app/.git"]),
            ],
            None,
        )
    }

    fn taken(router: &mut Router) -> Vec<(String, u8, Vec<String>)> {
        let mut taken: Vec<_> = router
            .take()
            .into_iter()
            .map(|(key, stir)| (key.display().to_string(), stir.bits, stir.ask.iter().map(|path| path.display().to_string()).collect()))
            .collect();
        taken.sort();
        taken
    }

    fn arrive(router: &mut Router, path: &str) -> bool {
        router.route(Path::new(path), false, false, Instant::now())
    }

    #[test]
    fn events_go_to_the_innermost_repository_and_git_noise_is_dropped() {
        let mut router = router();
        assert!(arrive(&mut router, "/w/app/.git/index"));
        assert!(!arrive(&mut router, "/w/app/.git/index.lock"));
        assert!(!arrive(&mut router, "/w/app/.git/objects/ab/cdef"));
        assert!(!arrive(&mut router, "/w/app/.git/logs/HEAD"));
        assert!(!arrive(&mut router, "/w/elsewhere/file.txt"));
        assert_eq!(taken(&mut router), [("/w/app".to_owned(), GIT, vec![]), ("/w/review".to_owned(), GIT, vec![])]);
        assert!(arrive(&mut router, "/w/app/.git/FETCH_HEAD"));
        arrive(&mut router, "/w/app/.git/config");
        arrive(&mut router, "/w/app/.git/reftable/tables.list");
        arrive(&mut router, "/w/app/vendor/lib/.git/refs/heads/main");
        arrive(&mut router, "/w/app/.git/worktrees/review/HEAD");
        let shown = taken(&mut router);
        assert_eq!(shown[0], ("/w/app".to_owned(), GIT, vec![]));
        assert_eq!(shown[1], ("/w/app/vendor/lib".to_owned(), GIT, vec![]));
        assert_eq!(shown[2], ("/w/review".to_owned(), GIT, vec![]));
        assert!(arrive(&mut router, "/w/app/README"));
        assert!(arrive(&mut router, "/w/review/README"));
        assert_eq!(taken(&mut router), [("/w/app".to_owned(), TREE, vec![]), ("/w/review".to_owned(), TREE, vec![])]);
        let traffic = router.traffic(Path::new("/w/app"));
        assert_eq!((traffic.noise, traffic.kept), (3, 5));
    }

    #[test]
    fn a_build_in_an_ignored_folder_is_asked_about_once_and_then_dropped() {
        let mut router = router();
        let key = Path::new("/w/app");
        assert!(arrive(&mut router, "/w/app/target/debug/build/a.o"));
        assert!(!arrive(&mut router, "/w/app/target/debug/build/b.o"));
        assert!(!arrive(&mut router, "/w/app/target/debug/c.o"));
        assert!(arrive(&mut router, "/w/app/src/main.rs"));
        let asked = taken(&mut router);
        assert_eq!(asked, [("/w/app".to_owned(), 0, ["target", "target/debug", "target/debug/build", "src"].map(str::to_owned).to_vec())]);
        let folders: Vec<PathBuf> = ["target", "target/debug", "target/debug/build", "src"].iter().map(PathBuf::from).collect();
        let answer: HashSet<PathBuf> = [PathBuf::from("target"), PathBuf::from("target/debug"), PathBuf::from("target/debug/build")].into();
        let learned = router.learn(key, &folders, Some(&answer));
        assert_eq!((learned.bits, learned.ask.len()), (TREE, 0));
        for number in 0..1_000 {
            assert!(!arrive(&mut router, &format!("/w/app/target/debug/deps/file-{number}.rlib")));
        }
        assert!(taken(&mut router).is_empty());
        let traffic = router.traffic(key);
        assert_eq!((traffic.ignored, traffic.kept), (1_002, 1));
        assert!(arrive(&mut router, "/w/app/src/lib.rs"));
        assert_eq!(taken(&mut router), [("/w/app".to_owned(), TREE, vec![])]);
        assert!(arrive(&mut router, "/w/app/web/.gitignore"));
        taken(&mut router);
        assert!(arrive(&mut router, "/w/app/target/debug/x.o"));
        assert_eq!(taken(&mut router)[0].2, ["target", "target/debug"]);
    }

    #[test]
    fn answers_from_before_the_ignore_rules_changed_are_not_learned_and_failures_count_as_changes() {
        let mut router = router();
        let key = Path::new("/w/app");
        arrive(&mut router, "/w/app/dist/bundle.js");
        taken(&mut router);
        arrive(&mut router, "/w/app/.git/info/exclude");
        let answer: HashSet<PathBuf> = [PathBuf::from("dist")].into();
        let learned = router.learn(key, &[PathBuf::from("dist")], Some(&answer));
        assert_eq!((learned.bits, learned.ask.clone()), (0, vec![PathBuf::from("dist")]));
        let failed = router.learn(key, &[PathBuf::from("dist")], None);
        assert_eq!(failed.bits, TREE);
        assert!(arrive(&mut router, "/w/app/dist/again.js"));
        assert_eq!(taken(&mut router).first().map(|entry| entry.2.clone()), Some(vec!["dist".to_owned()]));
    }

    #[test]
    fn a_new_folder_is_asked_about_and_a_rebuilt_router_keeps_what_it_learned() {
        let mut router = router();
        let key = Path::new("/w/app");
        assert!(router.route(Path::new("/w/app/node_modules"), true, false, Instant::now()));
        let asked = taken(&mut router);
        assert_eq!(asked[0].2, ["node_modules"]);
        let answer: HashSet<PathBuf> = [PathBuf::from("node_modules")].into();
        assert_eq!(router.learn(key, &[PathBuf::from("node_modules")], Some(&answer)).bits, 0);
        let rebuilt = Router::new(&[place("/w/app", "/w/app", &["/w/app/.git"])], Some(&router));
        let mut rebuilt = rebuilt;
        assert!(!arrive(&mut rebuilt, "/w/app/node_modules/left-pad/index.js"));
        assert!(!rebuilt.route(Path::new("/w/app/node_modules/left-pad"), false, true, Instant::now()));
        assert!(rebuilt.route(Path::new("/w/app/anything"), false, true, Instant::now()));
        assert_eq!(taken(&mut rebuilt), [("/w/app".to_owned(), 0, vec!["anything".to_owned()])]);
    }

    #[test]
    fn a_dropped_stream_probes_only_the_repositories_that_were_busy() {
        let mut router = router();
        let start = Instant::now();
        let answer: HashSet<PathBuf> = [PathBuf::from("target")].into();
        router.route(Path::new("/w/app/target/debug/a.o"), false, false, start);
        taken(&mut router);
        router.learn(Path::new("/w/app"), &[PathBuf::from("target")], Some(&answer));
        let building = start + Duration::from_secs(10);
        assert!(!router.route(Path::new("/w/app/target/debug/b.o"), false, false, building));
        let dropped = building + Duration::from_secs(1);
        for root in ["/w/app", "/w/app/vendor/lib", "/w/review"] {
            assert!(router.route(Path::new(root), false, true, dropped));
        }
        assert_eq!(
            taken(&mut router),
            [("/w/app".to_owned(), TREE | GIT, vec![]), ("/w/app/vendor/lib".to_owned(), GIT, vec![]), ("/w/review".to_owned(), GIT, vec![])]
        );
        assert!(!router.route(Path::new("/w/app/target/debug"), false, true, dropped));
        assert!(router.route(Path::new("/w/app/.git/refs/remotes"), false, true, dropped));
        assert_eq!(taken(&mut router), [("/w/app".to_owned(), GIT, vec![]), ("/w/review".to_owned(), GIT, vec![])]);
        assert!(router.everywhere(dropped + RECENT * 2));
        assert!(taken(&mut router).iter().all(|(_, bits, _)| *bits == GIT));
        assert!(router.everywhere(dropped));
        assert!(taken(&mut router).iter().any(|(key, bits, _)| key == "/w/app" && *bits == TREE | GIT));
    }

    #[test]
    fn a_change_to_an_ignored_folder_itself_is_dropped_like_the_files_in_it() {
        let folder = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(folder.path()).unwrap();
        std::fs::create_dir_all(root.join("target/debug")).unwrap();
        let mut router = Router::new(&[Place { key: root.clone(), root: root.clone(), git: vec![root.join(".git")] }], None);
        assert!(router.route(&root.join("target"), false, false, Instant::now()));
        assert_eq!(router.take()[0].1.ask, [PathBuf::from("target")]);
        let answer: HashSet<PathBuf> = [PathBuf::from("target")].into();
        assert_eq!(router.learn(&root, &[PathBuf::from("target")], Some(&answer)).bits, 0);
        assert!(!router.route(&root.join("target"), false, false, Instant::now()));
        assert!(!router.route(&root.join("target/debug"), false, false, Instant::now()));
        assert!(router.take().is_empty());
        assert!(router.route(&root.join("Cargo.toml"), false, false, Instant::now()));
        assert_eq!(router.traffic(&root).ignored, 3);
    }

    #[test]
    fn only_the_outermost_folders_are_watched() {
        let places = [
            place("/w/app", "/w/app", &["/w/app/.git"]),
            place("/w/app/vendor/lib", "/w/app/vendor/lib", &["/w/app/vendor/lib/.git"]),
            place("/w/review", "/w/review", &["/w/app/.git/worktrees/review", "/w/app/.git"]),
        ];
        assert_eq!(outermost(&places), [PathBuf::from("/w/app"), PathBuf::from("/w/review")]);
    }

    #[test]
    fn a_watcher_sees_a_file_written_in_a_watched_repository() {
        let folder = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(folder.path()).unwrap();
        std::fs::create_dir(root.join(".git")).unwrap();
        let places = vec![Place { key: root.clone(), root: root.clone(), git: vec![root.join(".git")] }];
        let (watching, ready) = watch(places, None).unwrap();
        assert_eq!(watching.folders, [root.clone()]);
        std::thread::sleep(std::time::Duration::from_millis(100));
        std::fs::write(root.join("notes.txt"), "notes\n").unwrap();
        let waited = Instant::now();
        while ready.try_recv().is_err() && waited.elapsed() < std::time::Duration::from_secs(5) {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let stirs = watching.router.lock().unwrap().take();
        assert_eq!(stirs.len(), 1, "{stirs:?}");
        assert_eq!(stirs[0].1.bits & TREE, TREE);
        assert!(watching.router.lock().unwrap().traffic(&root).kept >= 1);
    }
}
