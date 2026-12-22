use super::pace::{GIT, TREE};
use crate::watch::{self, Lease, Signal};
use notify::{
    EventKind,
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
    if crate::watch::inside_module(relative) {
        TREE
    } else if crate::watch::inside_git(relative) != 0 || relative == Path::new("config") || relative == Path::new("FETCH_HEAD") {
        GIT
    } else {
        0
    }
}

fn nested(relative: &Path, git: bool) -> bool {
    if git {
        return crate::watch::inside_module(relative);
    }
    let parts: Vec<_> = relative.components().collect();
    parts.iter().skip(1).position(|part| part.as_os_str() == ".git").is_some_and(|at| {
        let inner: PathBuf = parts[at + 2..].iter().collect();
        inner.as_os_str().is_empty() || crate::watch::inside_git(&inner) != 0
    })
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
    pub(crate) fn new(places: &[Place]) -> Self {
        let mut router = Self::default();
        for (index, place) in places.iter().enumerate() {
            router.keys.push(place.key.clone());
            router.members.push(Member::default());
            router.prefixes.push((place.root.clone(), index, false));
            for git in &place.git {
                router.prefixes.push((git.clone(), index, true));
            }
        }
        router.prefixes.sort_by(|left, right| right.0.components().count().cmp(&left.0.components().count()).then(left.0.cmp(&right.0)));
        router.prefixes.dedup();
        router
    }

    pub(crate) fn reshape(&mut self, places: &[Place]) {
        let mut shaped = Self::new(places);
        let mut inbox = std::mem::take(&mut self.inbox);
        for (index, key) in shaped.keys.iter().enumerate() {
            let Some(at) = self.keys.iter().position(|known| known == key) else { continue };
            shaped.members[index] = std::mem::take(&mut self.members[at]);
            if let Some(stir) = inbox.remove(&at) {
                shaped.inbox.insert(index, stir);
            }
        }
        *self = shaped;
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
        let inside = |prefix: &[u8]| {
            let rest = &bytes[prefix.len()..];
            PathBuf::from(OsStr::from_bytes(rest.strip_prefix(b"/").unwrap_or(rest)))
        };
        let relative = inside(prefix);
        let mut reached: Vec<usize> = matched.iter().map(|(member, _)| *member).collect();
        let mut enclosing = Vec::new();
        for (outer, member, git) in &self.prefixes[at + matched.len()..] {
            let outer = outer.as_os_str().as_bytes();
            if reached.contains(member) || !under(bytes, outer) {
                continue;
            }
            let relative = inside(outer);
            if nested(&relative, *git) {
                reached.push(*member);
                enclosing.push((*member, *git, relative));
            }
        }
        let mut signal = false;
        for (member, git) in matched {
            signal |= self.arrive(member, path, &relative, git, folder, rescan, now);
        }
        for (member, git, relative) in enclosing {
            signal |= self.arrive(member, path, &relative, git, folder, rescan, now);
        }
        signal
    }

    fn arrive(&mut self, index: usize, path: &Path, relative: &Path, git: bool, folder: bool, rescan: bool, now: Instant) -> bool {
        let member = &mut self.members[index];
        member.traffic.events += 1;
        let whole = rescan && !git && relative.as_os_str().is_empty();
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
                    if !rescan {
                        member.heard = Some(now);
                    }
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
        if !rescan && bits & TREE != 0 {
            member.heard = Some(now);
        }
        member.traffic.kept += 1;
        let fresh = stir.bits | bits != stir.bits;
        stir.bits |= bits;
        fresh
    }

    pub(crate) fn everywhere(&mut self, now: Instant) -> bool {
        self.rescan(now, false)
    }

    fn rescan(&mut self, now: Instant, full: bool) -> bool {
        for index in 0..self.members.len() {
            let bits = if full { GIT | TREE } else { self.members[index].rescanned(now) };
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

fn handle(router: &Mutex<Router>, signal: Signal<'_>) -> bool {
    let Ok(mut router) = router.lock() else { return false };
    let now = Instant::now();
    match signal {
        Signal::Rescan => router.rescan(now, true),
        Signal::Event(Ok(event)) if matches!(event.kind, EventKind::Access(_)) => false,
        Signal::Event(Ok(event)) if event.need_rescan() && event.paths.is_empty() => router.everywhere(now),
        Signal::Event(Ok(event)) => {
            let folder = matches!(event.kind, EventKind::Create(CreateKind::Folder) | EventKind::Remove(RemoveKind::Folder));
            let rescan = event.need_rescan();
            event.paths.iter().fold(false, |signal, path| router.route(path, folder, rescan, now) | signal)
        }
        Signal::Event(Err(_)) => router.everywhere(now),
    }
}

pub(crate) struct Watching {
    pub(crate) places: Vec<Place>,
    pub(crate) folders: Vec<PathBuf>,
    pub(crate) router: Arc<Mutex<Router>>,
    _watcher: Lease,
}

pub(crate) fn watch(places: Vec<Place>, previous: Option<&Watching>) -> Result<(Watching, async_channel::Receiver<()>), String> {
    let router = match previous {
        Some(previous) => {
            if let Ok(mut router) = previous.router.lock() {
                router.reshape(&places);
            }
            Arc::clone(&previous.router)
        }
        None => Arc::new(Mutex::new(Router::new(&places))),
    };
    let (send, ready) = async_channel::bounded(1);
    let routing = Arc::clone(&router);
    let paths = places.iter().flat_map(|place| std::iter::once(place.root.clone()).chain(place.git.iter().cloned())).collect();
    let (watcher, folders) = watch::listen(paths, true, move |signal| {
        if handle(&routing, signal) {
            let _ = send.try_send(());
        }
    })?;
    Ok((Watching { places, folders, router, _watcher: watcher }, ready))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::PoisonError;

    static NATIVE_WATCH_TESTS: Mutex<()> = Mutex::new(());
    const PATIENCE: Duration = Duration::from_secs(60);

    fn place(key: &str, root: &str, git: &[&str]) -> Place {
        Place { key: key.into(), root: root.into(), git: git.iter().map(PathBuf::from).collect() }
    }

    fn router() -> Router {
        Router::new(
            &[
                place("/w/app", "/w/app", &["/w/app/.git"]),
                place("/w/app/vendor/lib", "/w/app/vendor/lib", &["/w/app/vendor/lib/.git"]),
                place("/w/review", "/w/review", &["/w/app/.git/worktrees/review", "/w/app/.git"]),
            ])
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
        assert_eq!(shown[0], ("/w/app".to_owned(), GIT | TREE, vec![]));
        assert_eq!(shown[1], ("/w/app/vendor/lib".to_owned(), GIT, vec![]));
        assert_eq!(shown[2], ("/w/review".to_owned(), GIT, vec![]));
        assert!(arrive(&mut router, "/w/app/README"));
        assert!(arrive(&mut router, "/w/review/README"));
        assert_eq!(taken(&mut router), [("/w/app".to_owned(), TREE, vec![]), ("/w/review".to_owned(), TREE, vec![])]);
        let traffic = router.traffic(Path::new("/w/app"));
        assert_eq!((traffic.noise, traffic.kept), (3, 6));
        assert!(arrive(&mut router, "/w/app/vendor/lib/src/lib.rs"));
        assert!(!arrive(&mut router, "/w/app/vendor/lib/.git/objects/ab/cdef"));
        assert_eq!(taken(&mut router), [("/w/app/vendor/lib".to_owned(), 0, vec!["src".to_owned()])]);
    }

    #[test]
    fn a_commit_in_a_submodule_is_a_change_for_the_repository_around_it() {
        let mut router = Router::new(&[
            place("/w/app", "/w/app", &["/w/app/.git"]),
            place("/w/app/maps", "/w/app/maps", &["/w/app/.git/modules/maps"]),
        ]);
        assert!(arrive(&mut router, "/w/app/.git/modules/maps/refs/heads/main"));
        assert_eq!(taken(&mut router), [("/w/app".to_owned(), TREE, vec![]), ("/w/app/maps".to_owned(), GIT, vec![])]);
        assert!(arrive(&mut router, "/w/app/.git/modules/maps/HEAD"));
        assert_eq!(taken(&mut router), [("/w/app".to_owned(), TREE, vec![]), ("/w/app/maps".to_owned(), GIT, vec![])]);
        assert!(!arrive(&mut router, "/w/app/.git/modules/maps/objects/ab/cdef"));
        assert!(!arrive(&mut router, "/w/app/.git/modules/maps/index.lock"));
        assert!(arrive(&mut router, "/w/app/.git/modules/maps/index"));
        assert_eq!(taken(&mut router), [("/w/app/maps".to_owned(), GIT, vec![])]);
        let mut alone = Router::new(&[place("/w/app", "/w/app", &["/w/app/.git"])]);
        assert!(arrive(&mut alone, "/w/app/.git/modules/vendor/lib/refs/heads/main"));
        assert!(!arrive(&mut alone, "/w/app/.git/modules/vendor/lib/objects/pack/pack-1.pack"));
        assert_eq!(taken(&mut alone), [("/w/app".to_owned(), TREE, vec![])]);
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
        router.reshape(&[place("/w/app", "/w/app", &["/w/app/.git"])]);
        let mut rebuilt = router;
        assert!(!arrive(&mut rebuilt, "/w/app/node_modules/left-pad/index.js"));
        assert!(!rebuilt.route(Path::new("/w/app/node_modules/left-pad"), false, true, Instant::now()));
        assert!(rebuilt.route(Path::new("/w/app/anything"), false, true, Instant::now()));
        assert_eq!(taken(&mut rebuilt), [("/w/app".to_owned(), 0, vec!["anything".to_owned()])]);
    }

    #[test]
    fn a_rebuilt_router_keeps_pending_questions_held_edits_and_what_it_had_not_handed_over() {
        let mut router = router();
        let key = Path::new("/w/app");
        assert!(arrive(&mut router, "/w/app/src/main.rs"));
        assert_eq!(taken(&mut router)[0].2, ["src"]);
        assert!(arrive(&mut router, "/w/review/README"));
        router.reshape(&[
            place("/w/new", "/w/new", &["/w/new/.git"]),
            place("/w/review", "/w/review", &["/w/app/.git/worktrees/review", "/w/app/.git"]),
            place("/w/app", "/w/app", &["/w/app/.git"]),
        ]);
        assert_eq!(taken(&mut router), [("/w/review".to_owned(), TREE, vec![])]);
        let answer: HashSet<PathBuf> = HashSet::new();
        assert_eq!(router.learn(key, &[PathBuf::from("src")], Some(&answer)).bits, TREE);
        assert!(arrive(&mut router, "/w/app/src/lib.rs"));
        assert_eq!(taken(&mut router), [("/w/app".to_owned(), TREE, vec![])]);
        assert!(arrive(&mut router, "/w/new/README"));
        assert_eq!(taken(&mut router), [("/w/new".to_owned(), TREE, vec![])]);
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
        assert!(!router.route(Path::new("/w/app/.git/index.lock"), false, false, building));
        assert!(router.route(Path::new("/w/app/.git/index"), false, false, building));
        taken(&mut router);
        let dropped = building + Duration::from_secs(1);
        for root in ["/w/app", "/w/app/vendor/lib", "/w/review"] {
            assert!(router.route(Path::new(root), false, true, dropped));
        }
        assert!(taken(&mut router).iter().all(|(_, bits, _)| *bits == GIT));
        let edited = dropped + Duration::from_secs(1);
        assert!(router.route(Path::new("/w/app/README"), false, false, edited));
        taken(&mut router);
        let dropped = edited + Duration::from_secs(1);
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
        let mut router = Router::new(&[Place { key: root.clone(), root: root.clone(), git: vec![root.join(".git")] }]);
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

    fn reported(router: &Mutex<Router>, clock: &Path, name: &str) -> Vec<(PathBuf, Stir)> {
        let mark = PathBuf::from(name);
        std::fs::create_dir(clock.join(&mark)).unwrap();
        let waited = Instant::now();
        let mut stirs = Vec::new();
        for turn in 0.. {
            if turn % 50 == 0 {
                std::fs::write(clock.join(&mark).join("mark"), "mark\n").unwrap();
            }
            let (marks, others): (Vec<_>, Vec<_>) = router.lock().unwrap().take().into_iter().partition(|(key, _)| key == clock);
            stirs.extend(others);
            if marks.iter().any(|(_, stir)| stir.ask.contains(&mark)) {
                break;
            }
            assert!(waited.elapsed() < PATIENCE, "macOS did not report {name}");
            std::thread::sleep(Duration::from_millis(20));
        }
        stirs
    }

    #[test]
    fn builds_in_a_learned_ignored_folder_wake_no_repository_even_when_the_stream_drops_events() {
        let _isolated = NATIVE_WATCH_TESTS.lock().unwrap_or_else(PoisonError::into_inner);
        let folder = tempfile::tempdir().unwrap();
        let base = std::fs::canonicalize(folder.path()).unwrap();
        let clock = base.join("clock");
        let places: Vec<Place> = (0..12)
            .map(|number| base.join(format!("service-{number:02}")))
            .chain([clock.clone()])
            .map(|root| {
                std::fs::create_dir_all(root.join(".git")).unwrap();
                std::fs::create_dir_all(root.join("target")).unwrap();
                Place { key: root.clone(), root: root.clone(), git: vec![root.join(".git")] }
            })
            .collect();
        let busy = places[0].root.clone();
        let (watching, _ready) = watch(places, None).unwrap();
        reported(&watching.router, &clock, "start");
        {
            let mut router = watching.router.lock().unwrap();
            router.route(&busy.join("target/seed.o"), false, false, Instant::now().checked_sub(RECENT * 2).unwrap_or_else(Instant::now));
            router.take();
            let answer: HashSet<PathBuf> = [PathBuf::from("target")].into();
            router.learn(&busy, &[PathBuf::from("target")], Some(&answer));
        }
        std::thread::sleep(Duration::from_millis(200));
        for round in 0..3 {
            let output = busy.join(format!("target/round-{round}"));
            std::fs::create_dir(&output).unwrap();
            for number in 0..1_000 {
                std::fs::write(output.join(format!("unit-{number:04}.o")), "object\n").unwrap();
            }
            let stirs = reported(&watching.router, &clock, &format!("round-{round}"));
            assert!(stirs.iter().all(|(_, stir)| stir.bits & TREE == 0 && stir.ask.is_empty()), "round {round}: {stirs:?}");
        }
        let traffic = watching.router.lock().unwrap().traffic(&busy);
        assert!(traffic.ignored > 0, "{traffic:?}");
    }

    #[test]
    fn a_watcher_sees_a_file_written_in_a_watched_repository() {
        let _isolated = NATIVE_WATCH_TESTS.lock().unwrap_or_else(PoisonError::into_inner);
        let folder = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(folder.path()).unwrap();
        std::fs::create_dir(root.join(".git")).unwrap();
        let places = vec![Place { key: root.clone(), root: root.clone(), git: vec![root.join(".git")] }];
        let (watching, ready) = watch(places, None).unwrap();
        assert_eq!(watching.folders, [root.clone()]);
        std::thread::sleep(Duration::from_millis(100));
        let waited = Instant::now();
        for turn in 0.. {
            if turn % 100 == 0 {
                std::fs::write(root.join("notes.txt"), "notes\n").unwrap();
            }
            if ready.try_recv().is_ok() || waited.elapsed() >= PATIENCE {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let stirs = watching.router.lock().unwrap().take();
        assert_eq!(stirs.len(), 1, "{stirs:?}");
        assert_eq!(stirs[0].1.bits & TREE, TREE);
        assert!(watching.router.lock().unwrap().traffic(&root).kept >= 1);
    }
}
