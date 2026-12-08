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
    tracked: Vec<Option<Stamp>>,
}

fn inside(name: &str) -> Option<&Path> {
    let path = Path::new(name);
    (!name.is_empty() && path.components().all(|part| matches!(part, Component::Normal(_)))).then_some(path)
}

pub(crate) fn paths(git_dir: &Path, common_dir: &Path, head: Option<&[u8]>) -> Vec<PathBuf> {
    let mut paths: Vec<PathBuf> = ["HEAD", "index"].iter().chain(MARKERS).map(|name| git_dir.join(name)).collect();
    paths.extend(SHARED.iter().map(|name| common_dir.join(name)));
    let target = head.and_then(|head| head.strip_prefix(b"ref: ")).map(|target| String::from_utf8_lossy(target).trim().to_owned());
    match target {
        Some(target) => paths.extend(inside(&target).map(|target| common_dir.join(target))),
        None if head.is_some() => paths.push(common_dir.join("refs/tags")),
        None => {}
    }
    paths
}

pub(crate) fn upstream_paths(common_dir: &Path, upstream: Option<&str>) -> Vec<PathBuf> {
    let Some(upstream) = upstream.and_then(inside) else { return Vec::new() };
    let mut paths = vec![common_dir.join("refs/remotes").join(upstream), common_dir.join("refs/heads").join(upstream)];
    if upstream.starts_with("remotes") || upstream.starts_with("heads") {
        paths.push(common_dir.join("refs").join(upstream));
    } else if upstream.starts_with("refs") {
        paths.push(common_dir.join(upstream));
    }
    paths
}

fn stamps(paths: Vec<PathBuf>) -> Vec<Option<Stamp>> {
    paths.iter().map(|path| stamp(path)).collect()
}

impl Fingerprint {
    pub(crate) fn read(repo: &Repository, upstream: Option<&str>) -> Self {
        let head = fs::read(repo.git_dir().join("HEAD")).ok();
        Self {
            upstream: upstream.map(str::to_owned),
            stamps: stamps(paths(repo.git_dir(), repo.common_dir(), head.as_deref())),
            tracked: stamps(upstream_paths(repo.common_dir(), upstream)),
        }
    }

    pub(crate) fn tracking(mut self, repo: &Repository, upstream: Option<&str>) -> Self {
        self.upstream = upstream.map(str::to_owned);
        self.tracked = stamps(upstream_paths(repo.common_dir(), upstream));
        self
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
        let attached = paths(git, common, Some(b"ref: refs/heads/feature/map\n"));
        assert_eq!(attached[0], git.join("HEAD"));
        assert_eq!(attached[1], git.join("index"));
        assert!(attached.contains(&git.join("rebase-merge")));
        assert!(attached.contains(&common.join("packed-refs")));
        assert!(attached.contains(&common.join("logs/refs/stash")));
        assert!(attached.contains(&common.join("refs/heads/feature/map")));
        assert!(!attached.contains(&common.join("refs/tags")));
        let tracked = upstream_paths(common, Some("origin/feature/map"));
        assert_eq!(tracked, [common.join("refs/remotes/origin/feature/map"), common.join("refs/heads/origin/feature/map")]);
        assert!(upstream_paths(common, Some("remotes/origin/main")).contains(&common.join("refs/remotes/origin/main")));
        assert!(upstream_paths(common, Some("heads/origin/main")).contains(&common.join("refs/heads/origin/main")));
        assert!(upstream_paths(common, Some("refs/remotes/origin/main")).contains(&common.join("refs/remotes/origin/main")));
        let detached = paths(git, common, Some(b"1111111111111111111111111111111111111111\n"));
        assert!(detached.contains(&common.join("refs/tags")));
        let escaping = paths(git, common, Some(b"ref: ../../outside\n"));
        assert_eq!(escaping.len(), 2 + MARKERS.len() + SHARED.len());
        assert!(upstream_paths(common, Some("../origin")).is_empty());
        assert!(upstream_paths(common, None).is_empty());
    }

    #[test]
    fn a_shadowed_upstream_is_still_stamped_and_tracking_keeps_the_earlier_stamps() {
        let f = Fixture::new();
        f.git(&["commit", "--allow-empty", "-qm", "Start"]);
        let start = String::from_utf8(f.git(&["rev-parse", "HEAD"])).unwrap().trim().to_owned();
        f.git(&["remote", "add", "origin", "https://example.invalid/origin.git"]);
        f.git(&["update-ref", "refs/remotes/origin/main", &start]);
        f.git(&["branch", "origin/main"]);
        f.git(&["branch", "--set-upstream-to=refs/remotes/origin/main", "main"]);
        let shown = super::super::probe::run(&f.repo, None, std::time::Instant::now() + std::time::Duration::from_secs(15)).unwrap();
        assert_eq!(shown.summary.upstream.as_deref(), Some("remotes/origin/main"));
        f.git(&["commit", "--allow-empty", "-qm", "Next"]);
        let next = String::from_utf8(f.git(&["rev-parse", "HEAD"])).unwrap().trim().to_owned();
        let mut seen = Fingerprint::read(&f.repo, Some("remotes/origin/main"));
        let earlier = seen.clone();
        f.git(&["update-ref", "refs/remotes/origin/main", &next]);
        assert!(changed(&f, &mut seen));
        f.git(&["commit", "--allow-empty", "-qm", "Later"]);
        let kept = earlier.clone().tracking(&f.repo, Some("origin/elsewhere"));
        assert_eq!(kept.stamps, earlier.stamps);
        assert_eq!(kept.upstream.as_deref(), Some("origin/elsewhere"));
        assert_ne!(kept, Fingerprint::read(&f.repo, Some("origin/elsewhere")));
    }

    #[test]
    fn work_tree_edits_and_probes_leave_it_alone_and_git_changes_move_it() {
        let f = Fixture::new();
        f.git(&["commit", "--allow-empty", "-qm", "Start"]);
        let mut seen = Fingerprint::read(&f.repo, None);
        assert!(!changed(&f, &mut seen));
        fs::write(f.dir.join("draft.txt"), "draft\n").unwrap();
        assert!(!changed(&f, &mut seen));
        super::super::probe::run(&f.repo, None, std::time::Instant::now() + std::time::Duration::from_secs(15)).unwrap();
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
