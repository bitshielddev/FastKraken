use crate::{
    operation::{self, Kind},
    repository::{Repository, unrecorded},
};
use std::{
    path::Path,
    time::{Duration, Instant},
};

type Result<T> = std::result::Result<T, String>;

pub(crate) const RECENT: usize = 3;

const STATUS: &[&str] = &[
    "-c",
    "core.fsmonitor=false",
    "status",
    "--porcelain=v2",
    "--branch",
    "--show-stash",
    "--untracked-files=normal",
    "--ignore-submodules=dirty",
    "-z",
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Place {
    Branch(String),
    Unborn(String),
    Detached(Option<String>),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Changes {
    pub(crate) staged: usize,
    pub(crate) unstaged: usize,
    pub(crate) untracked: usize,
    pub(crate) conflicted: usize,
    pub(crate) paths: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Operation {
    pub(crate) kind: Kind,
    pub(crate) branch: Option<String>,
    pub(crate) step: Option<(usize, usize)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Recent {
    pub(crate) oid: String,
    pub(crate) author: String,
    pub(crate) time: i64,
    pub(crate) subject: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Summary {
    pub(crate) head: Option<String>,
    pub(crate) place: Place,
    pub(crate) upstream: Option<String>,
    pub(crate) sync: Option<(usize, usize)>,
    pub(crate) stashes: usize,
    pub(crate) changes: Changes,
    pub(crate) operation: Option<Operation>,
    pub(crate) commits: Vec<Recent>,
}

pub(crate) struct Probed {
    pub(crate) summary: Summary,
    pub(crate) processes: usize,
    pub(crate) took: Duration,
}

fn ahead_behind(counts: &str) -> Option<(usize, usize)> {
    let (ahead, behind) = counts.trim().split_once(' ')?;
    Some((ahead.strip_prefix('+')?.parse().ok()?, behind.strip_prefix('-')?.parse().ok()?))
}

pub(crate) fn parse(output: &[u8]) -> Result<Summary> {
    let (status, _) = Repository::parse_status(output)?;
    let mut sync = None;
    let mut stashes = 0;
    for header in output.split(|&b| b == 0).take_while(|entry| entry.starts_with(b"# ")) {
        let header = String::from_utf8_lossy(header);
        if let Some(counts) = header.strip_prefix("# branch.ab ") {
            sync = ahead_behind(counts);
        } else if let Some(count) = header.strip_prefix("# stash ") {
            stashes = count.trim().parse().unwrap_or(0);
        }
    }
    let conflicted = status.staged.iter().filter(|file| file.status == "Conflicted").count();
    let untracked = status.unstaged.iter().filter(|file| file.status == "Untracked").count();
    let changes = Changes {
        staged: status.staged.len() - conflicted,
        unstaged: status.unstaged.len().saturating_sub(untracked + conflicted),
        untracked,
        conflicted,
        paths: status.changed_paths,
    };
    let place = match status.head_ref {
        None => Place::Detached(None),
        Some(_) if status.head.is_none() => Place::Unborn(status.branch),
        Some(_) => Place::Branch(status.branch),
    };
    let sync = status.upstream.as_ref().and(sync);
    Ok(Summary {
        head: status.head,
        place,
        upstream: status.upstream,
        sync,
        stashes,
        changes,
        operation: None,
        commits: Vec::new(),
    })
}

fn operation(git_dir: &Path, conflicted: bool) -> Result<Option<Operation>> {
    let Some(kind) = operation::detect(git_dir, || Ok(conflicted))? else {
        return Ok(None);
    };
    let rebasing = match kind {
        Kind::Rebase | Kind::Patches => operation::rebasing(git_dir)?,
        _ => None,
    };
    Ok(Some(Operation {
        kind,
        branch: rebasing.as_ref().and_then(|rebasing| rebasing.branch.clone()),
        step: rebasing.and_then(|rebasing| rebasing.step),
    }))
}

fn tagged(decorations: &str) -> Option<String> {
    decorations.split(", ").find_map(|name| name.strip_prefix("tag: ")).map(str::to_owned)
}

fn recent(repo: &Repository, deadline: Instant) -> Result<(Vec<Recent>, Option<String>)> {
    let output = unrecorded(
        repo.read_command().args([
            "log",
            &format!("--max-count={RECENT}"),
            "--no-show-signature",
            "--no-color",
            "--decorate-refs=refs/tags/",
            "-z",
            "--format=%H%x00%an%x00%at%x00%D%x00%s",
            "HEAD",
            "--",
        ]),
        deadline,
    )?;
    let output = output.strip_suffix(&[0]).unwrap_or(&output);
    let fields: Vec<String> = output.split(|&b| b == 0).map(|field| String::from_utf8_lossy(field).into_owned()).collect();
    let mut tag = None;
    let mut commits = Vec::new();
    for (index, record) in fields.chunks_exact(5).enumerate() {
        if index == 0 {
            tag = tagged(&record[3]);
        }
        commits.push(Recent {
            oid: record[0].clone(),
            author: record[1].clone(),
            time: record[2].parse().unwrap_or(0),
            subject: record[4].clone(),
        });
    }
    Ok((commits, tag))
}

pub(crate) fn run(repo: &Repository, before: Option<&Summary>, deadline: Instant) -> Result<Probed> {
    let started = Instant::now();
    let output = unrecorded(repo.read_command().args(STATUS), deadline)?;
    let took = started.elapsed();
    let mut summary = parse(&output)?;
    summary.operation = operation(repo.git_dir(), summary.changes.conflicted > 0)?;
    let mut processes = 1;
    let named = matches!(summary.place, Place::Detached(_)) && summary.operation.is_none();
    let moved = before.is_none_or(|before| before.head != summary.head);
    if summary.head.is_some() && (moved || named) {
        let (commits, tag) = recent(repo, deadline)?;
        processes += 1;
        summary.commits = commits;
        if named {
            summary.place = Place::Detached(tag);
        }
    } else if let Some(before) = before.filter(|_| summary.head.is_some()) {
        summary.commits = before.commits.clone();
    }
    Ok(Probed { summary, processes, took })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::repository::{checked, tests::Fixture};
    use std::{fs, os::unix::fs::MetadataExt, path::PathBuf};

    fn soon() -> Instant {
        Instant::now() + Duration::from_secs(15)
    }

    fn records(entries: &[&[u8]]) -> Vec<u8> {
        entries.iter().flat_map(|entry| entry.iter().copied().chain([0])).collect()
    }

    #[test]
    fn a_status_is_read_into_counts_sync_and_stashes() {
        let output = records(&[
            b"# branch.oid 1111111111111111111111111111111111111111",
            b"# branch.head main",
            b"# branch.upstream origin/main",
            b"# branch.ab +2 -3",
            b"# stash 2",
            b"1 M. N... 100644 100644 100644 aaaa bbbb staged.txt",
            b"1 .M N... 100644 100644 100644 aaaa aaaa edited.txt",
            b"1 MM N... 100644 100644 100644 aaaa bbbb both.txt",
            b"2 R. N... 100644 100644 100644 aaaa aaaa R100 moved.txt",
            b"# branch.ab +9 -9",
            b"u UU N... 100644 100644 100644 100644 aaaa bbbb cccc clash.txt",
            b"? notes/",
        ]);
        let summary = parse(&output).unwrap();
        assert_eq!(summary.place, Place::Branch("main".into()));
        assert_eq!(summary.head.as_deref(), Some("1111111111111111111111111111111111111111"));
        assert_eq!(summary.upstream.as_deref(), Some("origin/main"));
        assert_eq!(summary.sync, Some((2, 3)));
        assert_eq!(summary.stashes, 2);
        assert_eq!(summary.changes, Changes { staged: 3, unstaged: 2, untracked: 1, conflicted: 1, paths: 6 });
    }

    #[test]
    fn a_gone_upstream_an_unborn_branch_and_a_detached_head_are_told_apart() {
        let gone = parse(&records(&[
            b"# branch.oid 1111111111111111111111111111111111111111",
            b"# branch.head topic",
            b"# branch.upstream origin/topic",
        ]))
        .unwrap();
        assert_eq!((gone.upstream.as_deref(), gone.sync), (Some("origin/topic"), None));
        let unborn = parse(&records(&[b"# branch.oid (initial)", b"# branch.head main"])).unwrap();
        assert_eq!((unborn.head, unborn.place), (None, Place::Unborn("main".into())));
        let detached = parse(&records(&[
            b"# branch.oid 2222222222222222222222222222222222222222",
            b"# branch.head (detached)",
            b"# stash 1",
        ]))
        .unwrap();
        assert_eq!((detached.place, detached.upstream, detached.stashes), (Place::Detached(None), None, 1));
        assert_eq!(parse(&records(&[b"# branch.head main", b"1 M."])).unwrap_err(), "Invalid Git status record");
    }

    struct Remote {
        local: Fixture,
        _folder: tempfile::TempDir,
        peer: PathBuf,
    }

    impl Remote {
        fn new() -> Self {
            let local = Fixture::new();
            fs::write(local.dir.join("trail.txt"), "start\n").unwrap();
            local.git(&["add", "trail.txt"]);
            local.git(&["commit", "-qm", "Start the trail"]);
            let folder = tempfile::tempdir().unwrap();
            let bare = folder.path().join("origin.git");
            let peer = folder.path().join("peer");
            local.git(&["init", "-q", "--bare", "-b", "main", bare.to_str().unwrap()]);
            local.git(&["remote", "add", "origin", bare.to_str().unwrap()]);
            local.git(&["push", "-qu", "origin", "main"]);
            local.git(&["clone", "-q", bare.to_str().unwrap(), peer.to_str().unwrap()]);
            Self { local, _folder: folder, peer }
        }

        fn peer(&self, args: &[&str]) {
            checked(self.local.repo.command().current_dir(&self.peer).args(args)).unwrap();
        }
    }

    fn index_stamp(f: &Fixture) -> (u64, i64, i64) {
        let meta = fs::metadata(f.dir.join(".git/index")).unwrap();
        (meta.ino(), meta.mtime(), meta.mtime_nsec())
    }

    #[test]
    fn a_probe_reads_branch_sync_changes_and_stashes_without_writing_the_index() {
        let remote = Remote::new();
        let f = &remote.local;
        for subject in ["Peer one", "Peer two"] {
            fs::write(remote.peer.join("peer.txt"), subject).unwrap();
            remote.peer(&["add", "peer.txt"]);
            remote.peer(&["-c", "user.name=Peer", "-c", "user.email=peer@example.invalid", "commit", "-qm", subject]);
        }
        remote.peer(&["push", "-q", "origin", "main"]);
        f.git(&["fetch", "-q", "origin"]);
        fs::write(f.dir.join("mine.txt"), "mine\n").unwrap();
        f.git(&["add", "mine.txt"]);
        f.git(&["commit", "-qm", "My own work"]);
        fs::write(f.dir.join("stashed.txt"), "stash me\n").unwrap();
        f.git(&["add", "stashed.txt"]);
        f.git(&["stash", "push", "-q", "-m", "Kept aside"]);
        fs::write(f.dir.join("staged.txt"), "staged\n").unwrap();
        f.git(&["add", "staged.txt"]);
        fs::write(f.dir.join("trail.txt"), "edited\n").unwrap();
        fs::create_dir(f.dir.join("sketches")).unwrap();
        fs::write(f.dir.join("sketches/one.txt"), "1\n").unwrap();
        fs::write(f.dir.join("sketches/two.txt"), "2\n").unwrap();
        fs::write(f.dir.join("loose.txt"), "loose\n").unwrap();
        std::thread::sleep(Duration::from_millis(20));
        let index = index_stamp(f);
        let mine = String::from_utf8(f.git(&["rev-parse", "HEAD"])).unwrap().trim().to_owned();

        let first = run(&f.repo, None, soon()).unwrap();
        let summary = &first.summary;
        assert_eq!(first.processes, 2);
        assert_eq!(summary.place, Place::Branch("main".into()));
        assert_eq!(summary.head.as_deref(), Some(mine.as_str()));
        assert_eq!(summary.upstream.as_deref(), Some("origin/main"));
        assert_eq!(summary.sync, Some((1, 2)));
        assert_eq!(summary.stashes, 1);
        assert_eq!(summary.changes, Changes { staged: 1, unstaged: 1, untracked: 2, conflicted: 0, paths: 4 });
        assert_eq!(summary.operation, None);
        let subjects: Vec<_> = summary.commits.iter().map(|commit| commit.subject.as_str()).collect();
        assert_eq!(subjects, ["My own work", "Start the trail"]);
        assert_eq!((summary.commits[0].oid.as_str(), summary.commits[0].author.as_str()), (mine.as_str(), "Cedar"));
        assert!(summary.commits[0].time > 1_600_000_000);
        assert_eq!(index_stamp(f), index);

        let again = run(&f.repo, Some(summary), soon()).unwrap();
        assert_eq!(again.processes, 1);
        assert_eq!(&again.summary, summary);
        assert_eq!(index_stamp(f), index);
    }

    #[test]
    fn a_detached_head_is_named_after_its_tag_and_an_unborn_branch_reads_no_history() {
        let f = Fixture::new();
        let unborn = run(&f.repo, None, soon()).unwrap();
        assert_eq!((unborn.processes, unborn.summary.place.clone()), (1, Place::Unborn("main".into())));
        assert!(unborn.summary.commits.is_empty());
        f.git(&["commit", "--allow-empty", "-qm", "First"]);
        f.git(&["tag", "-a", "-m", "Release", "v1.0"]);
        f.git(&["commit", "--allow-empty", "-qm", "Second"]);
        f.git(&["switch", "-q", "--detach", "v1.0"]);
        let tagged = run(&f.repo, None, soon()).unwrap().summary;
        assert_eq!(tagged.place, Place::Detached(Some("v1.0".into())));
        f.git(&["switch", "-q", "--detach", "main"]);
        let plain = run(&f.repo, Some(&tagged), soon()).unwrap();
        assert_eq!((plain.processes, plain.summary.place), (2, Place::Detached(None)));
        assert_eq!(plain.summary.commits.len(), 2);
    }

    #[test]
    fn a_stopped_rebase_shows_its_branch_and_step_and_a_merge_shows_as_merging() {
        let f = Fixture::new();
        fs::write(f.dir.join("route.txt"), "start\n").unwrap();
        f.git(&["add", "route.txt"]);
        f.git(&["commit", "-qm", "Start"]);
        f.git(&["switch", "-qc", "topic"]);
        for text in ["topic one\n", "topic two\n"] {
            fs::write(f.dir.join("route.txt"), text).unwrap();
            f.git(&["commit", "-qam", text.trim()]);
        }
        f.git(&["switch", "-q", "main"]);
        fs::write(f.dir.join("route.txt"), "main\n").unwrap();
        f.git(&["commit", "-qam", "Main"]);
        f.git(&["switch", "-q", "topic"]);
        let stopped = f.repo.command().args(["rebase", "main"]).output().unwrap();
        assert!(!stopped.status.success());
        let rebasing = run(&f.repo, None, soon()).unwrap().summary;
        assert_eq!(rebasing.place, Place::Detached(None));
        assert_eq!(rebasing.changes.conflicted, 1);
        assert_eq!(rebasing.operation, Some(Operation { kind: Kind::Rebase, branch: Some("topic".into()), step: Some((1, 2)) }));
        fs::write(f.dir.join("route.txt"), "settled\n").unwrap();
        f.git(&["add", "route.txt"]);
        let staged = run(&f.repo, Some(&rebasing), soon()).unwrap();
        assert_eq!((staged.processes, staged.summary.changes.conflicted), (1, 0));
        assert_eq!(staged.summary.commits, rebasing.commits);
        f.git(&["rebase", "--abort"]);

        let merging = f.repo.command().args(["merge", "main"]).output().unwrap();
        assert!(!merging.status.success());
        let merge = run(&f.repo, None, soon()).unwrap().summary;
        assert_eq!(merge.place, Place::Branch("topic".into()));
        assert_eq!(merge.operation, Some(Operation { kind: Kind::Merge, branch: None, step: None }));
        assert_eq!(merge.changes.conflicted, 1);
    }

    #[test]
    fn a_git_that_does_not_answer_is_stopped_at_the_deadline_with_everything_it_started() {
        let folder = tempfile::tempdir().unwrap();
        let said = folder.path().join("group");
        let mut hung = std::process::Command::new("/bin/sh");
        hung.args(["-c", &format!("echo $$ > '{}'; sleep 30 & wait", said.display())]);
        let started = Instant::now();
        assert_eq!(unrecorded(&mut hung, started + Duration::from_millis(300)).unwrap_err(), crate::repository::UNANSWERED);
        assert!(started.elapsed() < Duration::from_secs(3), "{:?}", started.elapsed());
        let group: libc::pid_t = fs::read_to_string(&said).unwrap().trim().parse().unwrap();
        let gone = Instant::now() + Duration::from_secs(3);
        while unsafe { libc::kill(-group, 0) } == 0 && Instant::now() < gone {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_ne!(unsafe { libc::kill(-group, 0) }, 0);

        let mut loud = std::process::Command::new("/bin/sh");
        loud.args(["-c", "head -c 300000 /dev/zero; head -c 100000 /dev/zero >&2"]);
        assert_eq!(unrecorded(&mut loud, soon()).unwrap().len(), 300_000);
        let mut failing = std::process::Command::new("/bin/sh");
        failing.args(["-c", "echo refused >&2; exit 3"]);
        assert_eq!(unrecorded(&mut failing, soon()).unwrap_err(), "refused");
    }
}
