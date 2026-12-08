use crate::repository::Repository;
use std::{
    fs,
    os::unix::fs::MetadataExt,
    path::{Component, Path, PathBuf},
};

const MARKERS: &[&str] = &[
    "MERGE_HEAD",
    "CHERRY_PICK_HEAD",
    "REVERT_HEAD",
    "REBASE_HEAD",
    "BISECT_LOG",
    "rebase-merge",
    "rebase-apply",
    "sequencer",
];

const SHARED: &[&str] = &["packed-refs", "logs/refs/stash", "reftable/tables.list", "config"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Stamp {
    seconds: i64,
    nanos: i64,
    size: u64,
    inode: u64,
}

fn stamp(path: &Path) -> Option<Stamp> {
    let meta = fs::metadata(path).ok()?;
    Some(Stamp { seconds: meta.mtime(), nanos: meta.mtime_nsec(), size: meta.size(), inode: meta.ino() })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Fingerprint {
    upstream: Option<String>,
    stamps: Vec<Option<Stamp>>,
}

fn inside(name: &str) -> Option<&Path> {
    let path = Path::new(name);
    (!name.is_empty() && path.components().all(|part| matches!(part, Component::Normal(_)))).then_some(path)
}

pub(crate) fn paths(git_dir: &Path, common_dir: &Path, head: Option<&[u8]>, upstream: Option<&str>) -> Vec<PathBuf> {
    let mut paths: Vec<PathBuf> = ["HEAD", "index"].iter().chain(MARKERS).map(|name| git_dir.join(name)).collect();
    paths.extend(SHARED.iter().map(|name| common_dir.join(name)));
    let target = head.and_then(|head| head.strip_prefix(b"ref: ")).map(|target| String::from_utf8_lossy(target).trim().to_owned());
    match target {
        Some(target) => paths.extend(inside(&target).map(|target| common_dir.join(target))),
        None if head.is_some() => paths.push(common_dir.join("refs/tags")),
        None => {}
    }
    if let Some(upstream) = upstream.and_then(inside) {
        paths.push(common_dir.join("refs/remotes").join(upstream));
        paths.push(common_dir.join("refs/heads").join(upstream));
    }
    paths
}

impl Fingerprint {
    pub(crate) fn read(repo: &Repository, upstream: Option<&str>) -> Self {
        let head = fs::read(repo.git_dir().join("HEAD")).ok();
        let stamps = paths(repo.git_dir(), repo.common_dir(), head.as_deref(), upstream).iter().map(|path| stamp(path)).collect();
        Self { upstream: upstream.map(str::to_owned), stamps }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::repository::tests::Fixture;

    fn changed(f: &Fixture, before: &mut Fingerprint) -> bool {
        let now = Fingerprint::read(&f.repo, before.upstream.as_deref());
        let changed = now != *before;
        *before = now;
        changed
    }

    #[test]
    fn the_paths_follow_the_checked_out_branch_its_upstream_and_a_detached_head() {
        let (git, common) = (Path::new("/w/.git/worktrees/review"), Path::new("/w/.git"));
        let attached = paths(git, common, Some(b"ref: refs/heads/feature/map\n"), Some("origin/feature/map"));
        assert_eq!(attached[0], git.join("HEAD"));
        assert_eq!(attached[1], git.join("index"));
        assert!(attached.contains(&git.join("rebase-merge")));
        assert!(attached.contains(&common.join("packed-refs")));
        assert!(attached.contains(&common.join("logs/refs/stash")));
        assert!(attached.contains(&common.join("refs/heads/feature/map")));
        assert!(attached.contains(&common.join("refs/remotes/origin/feature/map")));
        assert!(!attached.contains(&common.join("refs/tags")));
        let detached = paths(git, common, Some(b"1111111111111111111111111111111111111111\n"), None);
        assert!(detached.contains(&common.join("refs/tags")));
        let escaping = paths(git, common, Some(b"ref: ../../outside\n"), Some("../origin"));
        assert_eq!(escaping.len(), 2 + MARKERS.len() + SHARED.len());
    }

    #[test]
    fn work_tree_edits_and_probes_leave_it_alone_and_git_changes_move_it() {
        let f = Fixture::new();
        f.git(&["commit", "--allow-empty", "-qm", "Start"]);
        let mut seen = Fingerprint::read(&f.repo, None);
        assert!(!changed(&f, &mut seen));
        fs::write(f.dir.join("draft.txt"), "draft\n").unwrap();
        assert!(!changed(&f, &mut seen));
        super::super::probe::run(&f.repo, None).unwrap();
        assert!(!changed(&f, &mut seen));
        f.git(&["add", "draft.txt"]);
        assert!(changed(&f, &mut seen));
        f.git(&["commit", "-qm", "Draft"]);
        assert!(changed(&f, &mut seen));
        fs::write(f.dir.join("draft.txt"), "more\n").unwrap();
        f.git(&["stash", "push", "-q"]);
        assert!(changed(&f, &mut seen));
        fs::write(f.dir.join(".git/FETCH_HEAD"), "").unwrap();
        assert!(!changed(&f, &mut seen));
        fs::write(f.dir.join(".git/MERGE_HEAD"), "").unwrap();
        assert!(changed(&f, &mut seen));
        fs::remove_file(f.dir.join(".git/MERGE_HEAD")).unwrap();
        assert!(changed(&f, &mut seen));
        f.git(&["switch", "-qc", "topic"]);
        assert!(changed(&f, &mut seen));
        f.git(&["switch", "-q", "--detach"]);
        assert!(changed(&f, &mut seen));
        f.git(&["tag", "marker"]);
        assert!(changed(&f, &mut seen));
        f.git(&["config", "branch.topic.remote", "origin"]);
        assert!(changed(&f, &mut seen));
    }
}
