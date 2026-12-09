use crate::repository::Repository;
use std::{
    fs,
    hash::{DefaultHasher, Hash, Hasher},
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

const POINTERS: &[&str] = &["packed-refs", "reftable/tables.list"];
const SHARED: &[&str] = &["logs/refs/stash", "config"];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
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
    refs: Vec<Option<Stamp>>,
    rest: Vec<Option<Stamp>>,
    tracked: Vec<Option<Stamp>>,
}

fn inside(name: &str) -> Option<&Path> {
    let path = Path::new(name);
    (!name.is_empty() && path.components().all(|part| matches!(part, Component::Normal(_)))).then_some(path)
}

pub(crate) fn target(head: &[u8]) -> Option<String> {
    head.strip_prefix(b"ref: ").map(|target| String::from_utf8_lossy(target).trim().to_owned())
}

pub(crate) fn ref_paths(git_dir: &Path, common_dir: &Path, head: Option<&[u8]>) -> Vec<PathBuf> {
    let mut paths = vec![git_dir.join("HEAD")];
    paths.extend(POINTERS.iter().map(|name| common_dir.join(name)));
    match head.map(|head| (head, target(head))) {
        Some((_, Some(target))) => paths.extend(inside(&target).map(|target| common_dir.join(target))),
        Some((_, None)) => paths.push(common_dir.join("refs/tags")),
        None => {}
    }
    paths
}

pub(crate) fn other_paths(git_dir: &Path, common_dir: &Path) -> Vec<PathBuf> {
    let mut paths: Vec<PathBuf> = ["index"].iter().chain(MARKERS).map(|name| git_dir.join(name)).collect();
    paths.extend(SHARED.iter().map(|name| common_dir.join(name)));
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

fn unquoted(value: &str) -> String {
    let mut said = String::new();
    let mut quoted = false;
    let mut chars = value.trim().chars();
    while let Some(next) = chars.next() {
        match next {
            '"' => quoted = !quoted,
            '\\' => said.extend(chars.next()),
            ';' | '#' if !quoted => break,
            other => said.push(other),
        }
    }
    said.trim().to_owned()
}

fn section(line: &str) -> Option<(String, Option<String>)> {
    let inner = line.trim().strip_prefix('[')?.split_once(']')?.0.trim();
    Some(match inner.split_once(char::is_whitespace) {
        Some((name, sub)) => (name.to_ascii_lowercase(), Some(unquoted(sub))),
        None => match inner.split_once('.') {
            Some((name, sub)) => (name.to_ascii_lowercase(), Some(sub.to_ascii_lowercase())),
            None => (inner.to_ascii_lowercase(), None),
        },
    })
}

pub(crate) fn remotes(config: &str) -> Vec<String> {
    let mut found = Vec::new();
    for line in config.lines() {
        if let Some((name, Some(remote))) = section(line)
            && name == "remote"
            && !remote.is_empty()
            && !found.contains(&remote)
        {
            found.push(remote);
        }
    }
    found
}

pub(crate) fn configured(config: &str, branch: &str) -> Option<String> {
    let mut within = false;
    let (mut remote, mut merge) = (None, None);
    for line in config.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            within = section(line).is_some_and(|(name, sub)| name == "branch" && sub.as_deref() == Some(branch));
            continue;
        }
        let Some((key, value)) = line.split_once('=').filter(|_| within) else { continue };
        match key.trim().to_ascii_lowercase().as_str() {
            "remote" => remote = Some(unquoted(value)),
            "merge" => merge = Some(unquoted(value)),
            _ => {}
        }
    }
    let name = merge?.strip_prefix("refs/heads/")?.to_owned();
    match remote?.as_str() {
        "" => None,
        "." => Some(name),
        remote => Some(format!("{remote}/{name}")),
    }
}

pub(crate) fn upstream_of(repo: &Repository) -> Option<String> {
    let head = fs::read(repo.git_dir().join("HEAD")).ok()?;
    let branch = target(&head)?.strip_prefix("refs/heads/")?.to_owned();
    let config = fs::read(repo.common_dir().join("config")).ok()?;
    configured(&String::from_utf8_lossy(&config), &branch)
}

fn stamps(paths: Vec<PathBuf>) -> Vec<Option<Stamp>> {
    paths.iter().map(|path| stamp(path)).collect()
}

impl Fingerprint {
    pub(crate) fn read(repo: &Repository, upstream: Option<&str>) -> Self {
        let head = fs::read(repo.git_dir().join("HEAD")).ok();
        Self {
            upstream: upstream.map(str::to_owned),
            refs: stamps(ref_paths(repo.git_dir(), repo.common_dir(), head.as_deref())),
            rest: stamps(other_paths(repo.git_dir(), repo.common_dir())),
            tracked: stamps(upstream_paths(repo.common_dir(), upstream)),
        }
    }

    pub(crate) fn tracking(mut self, repo: &Repository, upstream: Option<&str>) -> Self {
        self.upstream = upstream.map(str::to_owned);
        self.tracked = stamps(upstream_paths(repo.common_dir(), upstream));
        self
    }

    pub(crate) fn activity(&self) -> Option<i64> {
        self.refs.iter().take(1).chain(self.rest.iter().take(1 + MARKERS.len())).flatten().map(|stamp| stamp.seconds).max()
    }

    pub(crate) fn same_hosting_refs(&self, other: &Self) -> bool {
        self.upstream == other.upstream
            && self.tracked == other.tracked
            && self.rest.last() == other.rest.last()
            && self.refs.get(1..1 + POINTERS.len()) == other.refs.get(1..1 + POINTERS.len())
    }

    pub(crate) fn pointing(&self) -> u64 {
        let mut hasher = DefaultHasher::new();
        (&self.upstream, &self.refs, &self.tracked).hash(&mut hasher);
        hasher.finish()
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
        let attached = ref_paths(git, common, Some(b"ref: refs/heads/feature/map\n"));
        assert_eq!(attached[0], git.join("HEAD"));
        assert!(attached.contains(&common.join("packed-refs")));
        assert!(attached.contains(&common.join("reftable/tables.list")));
        assert!(attached.contains(&common.join("refs/heads/feature/map")));
        assert!(!attached.contains(&common.join("refs/tags")));
        let other = other_paths(git, common);
        assert_eq!(other[0], git.join("index"));
        assert!(other.contains(&git.join("rebase-merge")));
        assert!(other.contains(&common.join("logs/refs/stash")));
        assert!(other.contains(&common.join("config")));
        let tracked = upstream_paths(common, Some("origin/feature/map"));
        assert_eq!(tracked, [common.join("refs/remotes/origin/feature/map"), common.join("refs/heads/origin/feature/map")]);
        assert!(upstream_paths(common, Some("remotes/origin/main")).contains(&common.join("refs/remotes/origin/main")));
        assert!(upstream_paths(common, Some("heads/origin/main")).contains(&common.join("refs/heads/origin/main")));
        assert!(upstream_paths(common, Some("refs/remotes/origin/main")).contains(&common.join("refs/remotes/origin/main")));
        let detached = ref_paths(git, common, Some(b"1111111111111111111111111111111111111111\n"));
        assert!(detached.contains(&common.join("refs/tags")));
        let escaping = ref_paths(git, common, Some(b"ref: ../../outside\n"));
        assert_eq!(escaping.len(), 1 + POINTERS.len());
        assert!(upstream_paths(common, Some("../origin")).is_empty());
        assert!(upstream_paths(common, None).is_empty());
    }

    #[test]
    fn the_upstream_is_read_from_the_branch_section_of_the_configuration() {
        let config = "[core]\n\tbare = false\n[remote \"origin\"]\n\turl = https://example.invalid/a.git\n\
                      [branch \"main\"]\n\tremote = origin\n\tmerge = refs/heads/main\n\
                      [branch \"feature/map\"] ; the map\n\tRemote = \"upstream\" # where\n\tmerge = refs/heads/maps/v2\n\
                      [branch \"local\"]\n\tremote = .\n\tmerge = refs/heads/main\n\
                      [branch \"odd\"]\n\tremote = origin\n\tmerge = refs/tags/v1\n\
                      [branch.legacy]\n\tremote = origin\n\tmerge = refs/heads/legacy\n";
        assert_eq!(configured(config, "main").as_deref(), Some("origin/main"));
        assert_eq!(configured(config, "feature/map").as_deref(), Some("upstream/maps/v2"));
        assert_eq!(configured(config, "local").as_deref(), Some("main"));
        assert_eq!(configured(config, "odd"), None);
        assert_eq!(configured(config, "legacy").as_deref(), Some("origin/legacy"));
        assert_eq!(configured(config, "missing"), None);
        assert_eq!(configured("[branch \"main\"]\n\tmerge = refs/heads/main\n", "main"), None);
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
        let shown = super::super::probe::run(&f.repo, None, Default::default(), std::time::Instant::now() + std::time::Duration::from_secs(15)).unwrap();
        assert_eq!(shown.summary.upstream.as_deref(), Some("remotes/origin/main"));
        f.git(&["commit", "--allow-empty", "-qm", "Next"]);
        let next = String::from_utf8(f.git(&["rev-parse", "HEAD"])).unwrap().trim().to_owned();
        let mut seen = Fingerprint::read(&f.repo, Some("remotes/origin/main"));
        let earlier = seen.clone();
        f.git(&["update-ref", "refs/remotes/origin/main", &next]);
        assert!(changed(&f, &mut seen));
        f.git(&["commit", "--allow-empty", "-qm", "Later"]);
        let kept = earlier.clone().tracking(&f.repo, Some("origin/elsewhere"));
        assert_eq!((&kept.refs, &kept.rest), (&earlier.refs, &earlier.rest));
        assert_eq!(kept.upstream.as_deref(), Some("origin/elsewhere"));
        assert_ne!(kept, Fingerprint::read(&f.repo, Some("origin/elsewhere")));
    }

    #[test]
    fn the_configured_upstream_is_stamped_before_the_first_probe_and_pointing_ignores_the_index() {
        let f = Fixture::new();
        f.git(&["commit", "--allow-empty", "-qm", "Start"]);
        let start = String::from_utf8(f.git(&["rev-parse", "HEAD"])).unwrap().trim().to_owned();
        f.git(&["remote", "add", "origin", "https://example.invalid/origin.git"]);
        f.git(&["update-ref", "refs/remotes/origin/main", &start]);
        assert_eq!(upstream_of(&f.repo), None);
        f.git(&["branch", "--set-upstream-to=origin/main", "main"]);
        let upstream = upstream_of(&f.repo);
        assert_eq!(upstream.as_deref(), Some("origin/main"));
        let mut seen = Fingerprint::read(&f.repo, upstream.as_deref());
        let pointing = seen.pointing();
        fs::write(f.dir.join("draft.txt"), "draft\n").unwrap();
        f.git(&["add", "draft.txt"]);
        assert!(changed(&f, &mut seen));
        assert_eq!(seen.pointing(), pointing);
        f.git(&["commit", "--allow-empty", "-qm", "Moved"]);
        let moved = String::from_utf8(f.git(&["rev-parse", "HEAD"])).unwrap().trim().to_owned();
        assert!(changed(&f, &mut seen));
        let pointing = seen.pointing();
        std::thread::sleep(std::time::Duration::from_millis(5));
        fs::write(f.dir.join(".git/refs/remotes/origin/main"), format!("{moved}\n")).unwrap();
        assert!(changed(&f, &mut seen));
        assert_ne!(seen.pointing(), pointing);
    }

    #[test]
    fn work_tree_edits_and_probes_leave_it_alone_and_git_changes_move_it() {
        let f = Fixture::new();
        f.git(&["commit", "--allow-empty", "-qm", "Start"]);
        let mut seen = Fingerprint::read(&f.repo, None);
        assert!(!changed(&f, &mut seen));
        fs::write(f.dir.join("draft.txt"), "draft\n").unwrap();
        assert!(!changed(&f, &mut seen));
        super::super::probe::run(&f.repo, None, Default::default(), std::time::Instant::now() + std::time::Duration::from_secs(15)).unwrap();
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
        let detached = seen.pointing();
        f.git(&["tag", "marker"]);
        assert!(changed(&f, &mut seen));
        assert_ne!(seen.pointing(), detached);
        f.git(&["config", "branch.topic.remote", "origin"]);
        assert!(changed(&f, &mut seen));
    }
}
