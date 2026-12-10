use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};

use async_channel::Receiver;
use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher};

const WORK: u8 = 1;
const REFS: u8 = 2;

#[derive(Clone, Copy)]
pub(crate) enum Signal<'a> {
    Event(&'a notify::Result<notify::Event>),
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    Rescan,
}

type Callback = Arc<dyn Fn(Signal<'_>) + Send + Sync>;

pub(crate) struct Lease {
    _watcher: Backend,
}

enum Backend {
    Standalone { _watcher: RecommendedWatcher },
    #[cfg(target_os = "macos")]
    Shared { _lease: shared::Registration },
}

fn outermost_on(mut paths: Vec<PathBuf>, device: impl Fn(&Path) -> Option<u64>) -> Vec<PathBuf> {
    paths.sort();
    paths.dedup();
    let mut watched: Vec<PathBuf> = Vec::new();
    for path in paths {
        if !watched.iter().any(|outer| {
            path.starts_with(outer) && device(outer).is_some_and(|volume| device(&path) == Some(volume))
        }) {
            watched.push(path);
        }
    }
    watched
}

fn outermost(paths: Vec<PathBuf>) -> Vec<PathBuf> {
    use std::os::unix::fs::MetadataExt;
    outermost_on(paths, |path| std::fs::metadata(path).ok().map(|metadata| metadata.dev()))
}

fn start(
    paths: &[PathBuf], partial: bool, callback: Callback,
) -> Result<(RecommendedWatcher, Vec<PathBuf>), String> {
    let mut watcher = notify::recommended_watcher(move |event| callback(Signal::Event(&event)))
        .map_err(|error| error.to_string())?;
    let mut adding = watcher.paths_mut();
    let mut watched = Vec::new();
    for path in paths {
        match adding.add(path, RecursiveMode::Recursive) {
            Ok(()) => watched.push(path.clone()),
            Err(_) if partial => {}
            Err(error) => return Err(error.to_string()),
        }
    }
    adding.commit().map_err(|error| error.to_string())?;
    Ok((watcher, watched))
}

pub(crate) fn listen(
    paths: Vec<PathBuf>, partial: bool, callback: impl Fn(Signal<'_>) + Send + Sync + 'static,
) -> Result<(Lease, Vec<PathBuf>), String> {
    let folders = outermost(paths.clone());
    let callback: Callback = Arc::new(callback);
    #[cfg(target_os = "macos")]
    if let Some(lease) = shared::Registration::new(paths, Arc::clone(&callback)) {
        return Ok((Lease { _watcher: Backend::Shared { _lease: lease } }, folders));
    }
    start(&folders, partial, callback).map(|(watcher, watched)| {
        (Lease { _watcher: Backend::Standalone { _watcher: watcher } }, watched)
    })
}

#[cfg(target_os = "macos")]
mod shared {
    use super::*;
    use std::{collections::BTreeMap, sync::{LazyLock, Mutex}};

    static WATCH: LazyLock<Mutex<Stream>> = LazyLock::new(|| Mutex::new(Stream::default()));

    struct Listener {
        paths: Vec<PathBuf>,
        callback: Callback,
    }

    impl Listener {
        fn send(&self, signal: Signal<'_>) {
            if let Signal::Event(Ok(event)) = signal && !event.paths.is_empty() {
                if event.need_rescan() && event.paths.iter().any(|path| {
                    self.paths.iter().any(|root| root != path && root.starts_with(path))
                }) {
                    (self.callback)(Signal::Rescan);
                    return;
                }
                if !event.paths.iter().any(|path| self.paths.iter().any(|root| path.starts_with(root))) {
                    return;
                }
            }
            (self.callback)(signal);
        }
    }

    #[derive(Default)]
    struct Stream {
        watcher: Option<RecommendedWatcher>,
        folders: Vec<PathBuf>,
        listeners: Arc<Mutex<BTreeMap<u64, Listener>>>,
        next: u64,
    }

    impl Stream {
        fn folders(&self, extra: &[PathBuf]) -> Vec<PathBuf> {
            let listeners = self.listeners.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            outermost(listeners.values().flat_map(|listener| &listener.paths).chain(extra).cloned().collect())
        }

        fn set_folders(&mut self, folders: Vec<PathBuf>, partial: bool) -> Result<(), String> {
            if folders == self.folders {
                return Ok(());
            }
            if folders.is_empty() {
                self.watcher = None;
                self.folders.clear();
                return Ok(());
            }
            let listeners = Arc::clone(&self.listeners);
            let callback: Callback = Arc::new(move |event| {
                let listeners = listeners.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                for listener in listeners.values() {
                    listener.send(event);
                }
            });
            let (watcher, watched) = start(&folders, partial, callback)?;
            self.folders = watched;
            let previous = self.watcher.replace(watcher);
            if previous.is_some() {
                drop(previous);
                let listeners = self.listeners.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                for listener in listeners.values() {
                    listener.send(Signal::Rescan);
                }
            }
            Ok(())
        }

        fn add(&mut self, paths: Vec<PathBuf>, callback: Callback) -> Result<u64, String> {
            self.set_folders(self.folders(&paths), false)?;
            self.next += 1;
            let id = self.next;
            self.listeners.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
                .insert(id, Listener { paths, callback });
            Ok(id)
        }

        fn remove(&mut self, id: u64) {
            self.listeners.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).remove(&id);
            let _ = self.set_folders(self.folders(&[]), true);
        }
    }

    pub(super) struct Registration(u64);

    impl Registration {
        pub(super) fn new(paths: Vec<PathBuf>, callback: Callback) -> Option<Self> {
            WATCH.lock().ok()?.add(paths, callback).ok().map(Self)
        }
    }

    impl Drop for Registration {
        fn drop(&mut self) {
            WATCH.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).remove(self.0);
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use std::sync::atomic::AtomicUsize;

        #[test]
        fn overlapping_leases_keep_one_stream_and_failed_additions_leave_it_live() {
            let folder = tempfile::tempdir().unwrap();
            let root = folder.path().canonicalize().unwrap();
            let outer = root.join("outer");
            let inner = outer.join("inner");
            std::fs::create_dir_all(&inner).unwrap();
            let rescans = Arc::new(AtomicUsize::new(0));
            let counted = Arc::clone(&rescans);
            let mut stream = Stream::default();
            let child = stream.add(vec![inner.clone()], Arc::new(move |signal| {
                if matches!(signal, Signal::Rescan) {
                    counted.fetch_add(1, Ordering::Relaxed);
                }
            })).unwrap();
            assert_eq!(stream.folders, [inner.clone()]);
            assert!(stream.add(vec![root.join("missing")], Arc::new(|_| {})).is_err());
            assert_eq!(stream.folders, [inner.clone()]);
            assert_eq!(rescans.load(Ordering::Relaxed), 0);
            let parent = stream.add(vec![outer.clone()], Arc::new(|_| {})).unwrap();
            assert_eq!(stream.folders, [outer]);
            assert!(rescans.load(Ordering::Relaxed) > 0);
            stream.remove(parent);
            assert_eq!(stream.folders, [inner]);
            assert!(stream.watcher.is_some());
            stream.remove(child);
            assert!(stream.folders.is_empty());
            assert!(stream.watcher.is_none());
        }

        #[test]
        fn events_stay_within_each_lease_and_ancestor_rescans_reach_it() {
            let (send, ready) = async_channel::unbounded();
            let listener = Listener {
                paths: vec![PathBuf::from("/repos/outer/nested")],
                callback: Arc::new(move |signal| {
                    send.try_send(matches!(signal, Signal::Rescan)).unwrap();
                }),
            };
            let elsewhere = notify::Event::new(EventKind::Any).add_path("/repos/outer/elsewhere".into());
            listener.send(Signal::Event(&Ok(elsewhere)));
            assert!(ready.try_recv().is_err());
            let within = notify::Event::new(EventKind::Any).add_path("/repos/outer/nested/notes".into());
            listener.send(Signal::Event(&Ok(within)));
            assert_eq!(ready.try_recv(), Ok(false));
            let rescan = notify::Event::new(EventKind::Other).add_path("/repos/outer".into()).set_flag(notify::event::Flag::Rescan);
            listener.send(Signal::Event(&Ok(rescan)));
            assert_eq!(ready.try_recv(), Ok(true));
        }
    }
}

pub struct Changes {
    pub ready: Receiver<()>,
    flags: Arc<AtomicU8>,
}

impl Changes {
    pub fn take(&self) -> bool {
        while self.ready.try_recv().is_ok() {}
        self.flags.swap(0, Ordering::AcqRel) & REFS != 0
    }
}

fn operation_marker(relative: &Path) -> bool {
    [
        "MERGE_HEAD",
        "CHERRY_PICK_HEAD",
        "REVERT_HEAD",
        "REBASE_HEAD",
        "AUTO_MERGE",
        "BISECT_LOG",
    ]
    .iter()
    .any(|name| relative == Path::new(name))
        || ["rebase-merge", "rebase-apply", "sequencer"].iter().any(|dir| relative.starts_with(dir))
}

fn other_worktree(relative: &Path) -> bool {
    let Ok(inside) = relative.strip_prefix("worktrees") else { return false };
    let parts: Vec<_> = inside.components().collect();
    parts.len() <= 1 || (parts.len() == 2 && ["HEAD", "locked", "gitdir"].iter().any(|name| parts[1].as_os_str() == *name))
}

pub(crate) fn inside_module(relative: &Path) -> bool {
    relative.starts_with("modules")
        && (relative.file_name().is_some_and(|name| name == "HEAD" || name == "packed-refs")
            || relative.components().any(|part| part.as_os_str() == "refs"))
}

pub(crate) fn inside_git(relative: &Path) -> u8 {
    if relative == Path::new("index") {
        return WORK;
    }
    if relative.as_os_str().is_empty()
        || relative == Path::new("HEAD")
        || relative == Path::new("packed-refs")
        || relative == Path::new("logs/refs/stash")
        || relative.starts_with("refs")
        || (relative.starts_with("reftable") && relative.extension().is_none_or(|kind| kind != "lock"))
        || operation_marker(relative)
        || other_worktree(relative)
    {
        return WORK | REFS;
    }
    if inside_module(relative) {
        return WORK;
    }
    0
}

fn changed_path(path: &Path, metadata: &[PathBuf]) -> u8 {
    for dir in metadata {
        if let Ok(relative) = path.strip_prefix(dir) {
            return inside_git(relative);
        }
    }
    WORK
}

pub(crate) fn subscribe(
    root: &Path,
    paths: Vec<PathBuf>,
) -> Result<(Lease, Changes), String> {
    let (send, ready) = async_channel::bounded(1);
    let flags = Arc::new(AtomicU8::new(0));
    let event_flags = Arc::clone(&flags);
    let mut metadata: Vec<_> = paths.iter().filter(|p| *p != root).cloned().collect();
    metadata.sort_by_key(|path| std::cmp::Reverse(path.components().count()));
    let (watcher, _) = listen(paths, false, move |result| {
        let bits = match result {
            Signal::Rescan | Signal::Event(Err(_)) => WORK | REFS,
            Signal::Event(Ok(event)) if event.need_rescan() => WORK | REFS,
            Signal::Event(Ok(event)) if matches!(event.kind, EventKind::Access(_)) => 0,
            Signal::Event(Ok(event)) => event
                .paths
                .iter()
                .fold(0, |bits, path| bits | changed_path(path, &metadata)),
        };
        if bits != 0 {
            event_flags.fetch_or(bits, Ordering::Release);
            let _ = send.try_send(());
        }
    })?;
    Ok((watcher, Changes { ready, flags }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_known_same_device_descendants_share_a_watched_folder() {
        let paths = ["/w/app", "/w/app/.git", "/w/app/vendor/lib", "/w/app/vendor/lib/.git", "/w/review", "/w/app/missing"];
        let mounted = Path::new("/w/app/vendor/lib");
        let watched = outermost_on(paths.map(PathBuf::from).into(), |path| {
            if path.ends_with("missing") { None } else { Some(u64::from(path.starts_with(mounted))) }
        });
        assert_eq!(watched, [PathBuf::from("/w/app"), PathBuf::from("/w/app/missing"), mounted.into(), PathBuf::from("/w/review")]);
    }

    #[test]
    fn classifies_index_and_refs_in_a_linked_worktree() {
        let common = PathBuf::from("/fixture/.git");
        let linked = common.join("worktrees/review");
        let roots = vec![linked.clone(), common.clone()];
        assert_eq!(changed_path(&linked.join("index"), &roots), WORK);
        for marker in [
            "MERGE_HEAD",
            "REVERT_HEAD",
            "CHERRY_PICK_HEAD",
            "REBASE_HEAD",
            "AUTO_MERGE",
            "BISECT_LOG",
            "rebase-merge",
            "rebase-merge/msgnum",
            "rebase-apply/next",
            "sequencer/todo",
        ] {
            assert_eq!(changed_path(&linked.join(marker), &roots), WORK | REFS, "{marker}");
            assert_eq!(changed_path(&common.join(marker), &roots), WORK | REFS, "{marker}");
        }
        assert_eq!(changed_path(&linked.join("rebase-merged"), &roots), 0);
        assert_eq!(changed_path(&linked.join("MERGE_MSG"), &roots), 0);
        assert_eq!(changed_path(&linked.join("HEAD"), &roots), WORK | REFS);
        assert_eq!(
            changed_path(&common.join("refs/heads/main"), &roots),
            WORK | REFS
        );
        assert_eq!(
            changed_path(&common.join("logs/refs/stash"), &roots),
            WORK | REFS
        );
        assert_eq!(changed_path(&common.join("index.lock"), &roots), 0);
        assert_eq!(
            changed_path(&common.join("objects/pack/pack-file"), &roots),
            0
        );
        assert_eq!(changed_path(Path::new("/working/notes.txt"), &roots), WORK);
        assert_eq!(changed_path(&common.join("reftable/tables.list"), &roots), WORK | REFS);
        assert_eq!(changed_path(&common.join("reftable/0x01-0x02-abcd.ref"), &roots), WORK | REFS);
        assert_eq!(changed_path(&common.join("reftable/tables.list.lock"), &roots), 0);
    }

    #[test]
    fn a_submodule_moving_or_committing_reloads_the_status_but_its_objects_do_not() {
        let common = PathBuf::from("/fixture/.git");
        let roots = vec![common.clone()];
        for moved in ["modules/maps/HEAD", "modules/maps/refs/heads/main", "modules/maps/packed-refs", "modules/maps/modules/inner/HEAD"] {
            assert_eq!(changed_path(&common.join(moved), &roots), WORK, "{moved}");
        }
        for quiet in ["modules/maps/objects/ab/cdef", "modules/maps/index.lock", "modules/maps/FETCH_HEAD", "modules/maps/config"] {
            assert_eq!(changed_path(&common.join(quiet), &roots), 0, "{quiet}");
        }
    }

    #[test]
    fn another_worktree_appearing_switching_or_going_refreshes_the_list() {
        let common = PathBuf::from("/fixture/.git");
        let roots = vec![common.clone()];
        for changed in ["worktrees", "worktrees/ridge", "worktrees/ridge/HEAD", "worktrees/ridge/locked", "worktrees/ridge/gitdir"] {
            assert_eq!(changed_path(&common.join(changed), &roots), WORK | REFS, "{changed}");
        }
        for quiet in ["worktrees/ridge/index", "worktrees/ridge/logs/HEAD", "worktrees/ridge/ORIG_HEAD", "worktreesx/HEAD"] {
            assert_eq!(changed_path(&common.join(quiet), &roots), 0, "{quiet}");
        }
    }
}
