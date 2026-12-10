use crate::{
    operation::{self, Kind},
    repository::{INPUT_LIMIT, Repository, answered, raw_path, unrecorded},
};
use std::{
    collections::HashSet,
    io::Read,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

type Result<T> = std::result::Result<T, String>;

pub(crate) const RECENT: usize = 3;

const STATUS: &[&str] = &["-c", "core.fsmonitor=false", "status", "--porcelain=v2", "--branch", "--show-stash", "--ignore-submodules=dirty", "-z"];
const SLOW_COUNT: Duration = Duration::from_millis(300);
const COUNT_DEADLINE: Duration = Duration::from_secs(2);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Ask {
    pub(crate) untracked: bool,
    pub(crate) count: bool,
    pub(crate) name: bool,
}

impl Default for Ask {
    fn default() -> Self {
        Self { untracked: true, count: true, name: true }
    }
}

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
    pub(crate) stashed: Option<i64>,
    pub(crate) unpublished: bool,
    pub(crate) changes: Changes,
    pub(crate) operation: Option<Operation>,
    pub(crate) commits: Vec<Recent>,
}

pub(crate) struct Probed {
    pub(crate) summary: Summary,
    pub(crate) processes: usize,
    pub(crate) took: Duration,
    pub(crate) counted: bool,
    pub(crate) slow_count: Option<bool>,
}

pub(crate) fn parse(output: &[u8]) -> Result<Summary> {
    let (status, _) = Repository::parse_status(output)?;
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
    let sync = status.upstream.as_ref().and(status.sync);
    Ok(Summary {
        head: status.head,
        place,
        upstream: status.upstream,
        sync,
        stashes: status.stashes,
        stashed: None,
        unpublished: false,
        changes,
        operation: None,
        commits: Vec::new(),
    })
}

pub(crate) fn oldest_stash(common_dir: &Path) -> Option<i64> {
    let mut head = [0; 1024];
    let mut file = std::fs::File::open(common_dir.join("logs/refs/stash")).ok()?;
    let read = file.read(&mut head).ok()?;
    let line = head[..read].split(|&b| b == b'\n').next()?;
    let identity = line.split(|&b| b == b'\t').next()?;
    let identity = String::from_utf8_lossy(identity);
    let mut fields = identity.split_whitespace().rev();
    let _zone = fields.next()?;
    fields.next()?.parse().ok()
}

fn oid(value: &str) -> Option<&str> {
    let value = value.trim();
    (matches!(value.len(), 40 | 64) && value.bytes().all(|byte| byte.is_ascii_hexdigit())).then_some(value)
}

fn packed(common_dir: &Path) -> Vec<(String, String)> {
    let Ok(text) = std::fs::read(common_dir.join("packed-refs")) else { return Vec::new() };
    String::from_utf8_lossy(&text)
        .lines()
        .filter(|line| !line.starts_with('#') && !line.starts_with('^'))
        .filter_map(|line| line.split_once(' '))
        .filter_map(|(id, name)| oid(id).map(|id| (name.trim().to_owned(), id.to_owned())))
        .collect()
}

fn resolved(common_dir: &Path, packed: &[(String, String)], name: &str) -> Option<String> {
    let mut name = name.to_owned();
    for _ in 0..3 {
        let path = Path::new(&name);
        if !path.components().all(|part| matches!(part, std::path::Component::Normal(_))) {
            return None;
        }
        match std::fs::read(common_dir.join(path)) {
            Ok(text) => match super::fingerprint::target(&text) {
                Some(target) => name = target,
                None => return oid(&String::from_utf8_lossy(&text)).map(str::to_owned),
            },
            Err(_) => return packed.iter().find(|(packed, _)| *packed == name).map(|(_, id)| id.clone()),
        }
    }
    None
}

pub(super) fn unpublished(repo: &Repository, summary: &Summary) -> bool {
    let Place::Branch(name) = &summary.place else { return false };
    let Some(head) = summary.head.as_deref().filter(|_| summary.upstream.is_none()) else { return false };
    let common = repo.common_dir();
    if common.join("reftable").is_dir() {
        return false;
    }
    let Ok(config) = std::fs::read(common.join("config")) else { return false };
    let remotes = super::fingerprint::remotes(&String::from_utf8_lossy(&config));
    let Some(remote) = remotes.iter().find(|remote| *remote == "origin").or(remotes.first()) else { return false };
    let packed = packed(common);
    if remotes.iter().any(|remote| resolved(common, &packed, &format!("refs/remotes/{remote}/{name}")).is_some()) {
        return false;
    }
    let prefix = format!("refs/remotes/{remote}/");
    let default = std::fs::read(common.join("refs/remotes").join(remote).join("HEAD"))
        .ok()
        .and_then(|head| super::fingerprint::target(&head))
        .and_then(|target| target.strip_prefix(&prefix).map(str::to_owned));
    let defaults: Vec<String> = match default {
        Some(default) => vec![default],
        None => vec!["main".to_owned(), "master".to_owned()],
    };
    if defaults.contains(name) {
        return false;
    }
    !defaults.iter().any(|default| {
        [format!("refs/remotes/{remote}/{default}"), format!("refs/heads/{default}")]
            .iter()
            .any(|tip| resolved(common, &packed, tip).is_some_and(|tip| tip.eq_ignore_ascii_case(head)))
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

pub(super) fn recent(repo: &Repository, head: &str, deadline: Instant) -> Result<(Vec<Recent>, Option<String>)> {
    let output = unrecorded(
        repo.read_command().args([
            "log",
            &format!("--max-count={RECENT}"),
            "--no-show-signature",
            "--no-color",
            "--decorate-refs=refs/tags/",
            "-z",
            "--format=%H%x00%an%x00%at%x00%D%x00%s",
            head,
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

fn uncounted(output: &[u8]) -> bool {
    output.split(|&b| b == 0).take_while(|entry| entry.starts_with(b"# ")).any(|header| header.starts_with(b"# branch.ab +?"))
}

fn status(repo: &Repository, untracked: bool, count: bool, deadline: Instant) -> Result<Vec<u8>> {
    let mut command = repo.read_command();
    command.args(STATUS).arg(if untracked { "--untracked-files=normal" } else { "--untracked-files=no" });
    if !count {
        command.arg("--no-ahead-behind");
    }
    unrecorded(&mut command, deadline)
}

fn measure_count(repo: &Repository, summary: &Summary, took: Duration, deadline: Instant, processes: &mut usize) -> bool {
    let now = Instant::now();
    if took < SLOW_COUNT || summary.operation.is_some() || summary.sync.is_none_or(|sync| sync == (0, 0))
        || now + COUNT_DEADLINE + Duration::from_secs(1) >= deadline || crate::maintenance::has_commit_graph(repo)
    {
        return false;
    }
    // Time only the revision walk. Slow index or untracked-file reads can also slow down status.
    let mut command = repo.read_command();
    command.args(["rev-list", "--left-right", "--count", "HEAD...@{upstream}", "--"]);
    *processes += 1;
    let Ok(output) = unrecorded(&mut command, now + COUNT_DEADLINE) else { return false };
    if now.elapsed() < SLOW_COUNT {
        return false;
    }
    let said = String::from_utf8_lossy(&output);
    let mut counts = said.split_whitespace().map(|part| part.parse::<usize>().ok());
    let measured = counts.next().flatten().zip(counts.next().flatten());
    counts.next().is_none() && measured == summary.sync
}

pub(crate) fn run(repo: &Repository, before: Option<&Summary>, ask: Ask, deadline: Instant) -> Result<Probed> {
    let known = before.and_then(|before| before.sync);
    let mut count = ask.count || known.is_none();
    let started = Instant::now();
    let mut output = status(repo, ask.untracked, count, deadline)?;
    let mut took = started.elapsed();
    let mut processes = 1;
    let mut summary = parse(&output)?;
    let retargeted = before.is_some_and(|before| before.upstream != summary.upstream);
    if !count && uncounted(&output) && (known == Some((0, 0)) || retargeted) {
        count = true;
        let again = Instant::now();
        output = status(repo, ask.untracked, count, deadline)?;
        took = again.elapsed();
        processes += 1;
        summary = parse(&output)?;
    }
    if !count && summary.upstream.is_some() && summary.sync.is_none() && uncounted(&output) {
        summary.sync = known;
    }
    if !ask.untracked {
        let kept = before.map_or(0, |before| before.changes.untracked);
        summary.changes.untracked = kept;
        summary.changes.paths += kept;
    }
    summary.operation = operation(repo.git_dir(), summary.changes.conflicted > 0)?;
    let moved = before.is_none_or(|before| before.head != summary.head);
    let detached = matches!(summary.place, Place::Detached(_)) && summary.operation.is_none();
    let named = detached && (moved || ask.name);
    if let Some(head) = summary.head.as_deref().filter(|_| moved || named) {
        let (commits, tag) = recent(repo, head, deadline)?;
        processes += 1;
        summary.commits = commits;
        if named {
            summary.place = Place::Detached(tag);
        }
    } else if let Some(before) = before.filter(|_| summary.head.is_some()) {
        summary.commits = before.commits.clone();
        if let (true, Place::Detached(tag)) = (detached, &before.place) {
            summary.place = Place::Detached(tag.clone());
        }
    }
    summary.stashed = if summary.stashes > 0 { oldest_stash(repo.common_dir()) } else { None };
    summary.unpublished = unpublished(repo, &summary);
    let counted = count && summary.upstream.is_some();
    let slow_count = counted.then(|| measure_count(repo, &summary, took, deadline, &mut processes));
    Ok(Probed { summary, processes, took, counted, slow_count })
}

pub(crate) fn entries(repo: &Repository) -> Option<u32> {
    let mut header = [0; 12];
    std::fs::File::open(repo.git_dir().join("index")).ok()?.read_exact(&mut header).ok()?;
    let (signature, rest) = header.split_at(4);
    (signature == b"DIRC").then(|| u32::from_be_bytes([rest[4], rest[5], rest[6], rest[7]]))
}

pub(crate) fn ignored(repo: &Repository, folders: &[PathBuf], deadline: Instant) -> Result<HashSet<PathBuf>> {
    let mut input = Vec::new();
    for folder in folders {
        let bytes = folder.as_os_str().as_bytes();
        if input.len() + bytes.len() + 2 > INPUT_LIMIT {
            break;
        }
        input.extend_from_slice(bytes);
        input.extend_from_slice(b"/\0");
    }
    if input.is_empty() {
        return Ok(HashSet::new());
    }
    let output = answered(repo.command().args(["--no-optional-locks", "check-ignore", "--stdin", "-z"]), &input, deadline)?;
    if !output.status.success() && output.status.code() != Some(1) {
        return Err(crate::repository::git_error(&output.stderr, output.status));
    }
    Ok(output
        .stdout
        .split(|&b| b == 0)
        .filter(|entry| !entry.is_empty())
        .map(|entry| raw_path(entry.strip_suffix(b"/").unwrap_or(entry)))
        .collect())
}

pub(crate) fn refresh(repo: &Repository, deadline: Instant) -> Result<()> {
    if repo.git_dir().join("index.lock").exists() {
        return Err("Another Git command is using the index".to_owned());
    }
    if operation::detect(repo.git_dir(), || Ok(false))?.is_some() {
        return Err("An operation is in progress".to_owned());
    }
    unrecorded(repo.command().args(["-c", "core.fsmonitor=false", "update-index", "-q", "--refresh"]), deadline).map(|_| ())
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
    fn the_oldest_stash_time_and_an_unpublished_branch_are_read_without_asking_git() {
        let f = Fixture::new();
        f.git(&["commit", "--allow-empty", "-qm", "Lay out the trail map"]);
        let main = run(&f.repo, None, Ask::default(), soon()).unwrap().summary;
        assert!(main.stashed.is_none() && !main.unpublished);
        f.git(&["remote", "add", "origin", "https://example.invalid/trail.git"]);
        f.git(&["switch", "-qc", "ridge"]);
        fs::write(f.dir.join("camp.txt"), "camp\n").unwrap();
        f.git(&["add", "camp.txt"]);
        f.git(&["stash", "push", "-q", "-m", "Camp aside"]);
        let log = f.dir.join(".git/logs/refs/stash");
        let line = fs::read_to_string(&log).unwrap();
        let (head, message) = line.split_once('\t').unwrap();
        let mut fields: Vec<&str> = head.split(' ').collect();
        let at = fields.len() - 2;
        fields[at] = "1700000000";
        fs::write(&log, format!("{}\t{message}", fields.join(" "))).unwrap();
        let ridge = run(&f.repo, None, Ask::default(), soon()).unwrap().summary;
        assert_eq!((ridge.stashes, ridge.stashed, ridge.unpublished), (1, Some(1_700_000_000), false));
        f.git(&["commit", "--allow-empty", "-qm", "Pitch the tent"]);
        assert!(run(&f.repo, None, Ask::default(), soon()).unwrap().summary.unpublished);
        f.git(&["update-ref", "refs/remotes/origin/ridge", "HEAD"]);
        assert!(!run(&f.repo, None, Ask::default(), soon()).unwrap().summary.unpublished);
        f.git(&["pack-refs", "--all"]);
        assert!(!f.dir.join(".git/refs/remotes/origin/ridge").exists());
        assert!(!run(&f.repo, None, Ask::default(), soon()).unwrap().summary.unpublished);
        f.git(&["update-ref", "-d", "refs/remotes/origin/ridge"]);
        assert!(run(&f.repo, None, Ask::default(), soon()).unwrap().summary.unpublished);
        f.git(&["switch", "-qc", "fresh", "main"]);
        assert!(!run(&f.repo, None, Ask::default(), soon()).unwrap().summary.unpublished);
        f.git(&["switch", "-q", "main"]);
        let back = run(&f.repo, None, Ask::default(), soon()).unwrap().summary;
        assert!(!back.unpublished);
        assert_eq!(oldest_stash(Path::new("/nowhere")), None);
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

        let first = run(&f.repo, None, Ask::default(), soon()).unwrap();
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

        let again = run(&f.repo, Some(summary), Ask::default(), soon()).unwrap();
        assert_eq!(again.processes, 1);
        assert_eq!(&again.summary, summary);
        assert_eq!(index_stamp(f), index);
    }

    #[test]
    fn a_detached_head_is_named_after_its_tag_and_an_unborn_branch_reads_no_history() {
        let f = Fixture::new();
        let unborn = run(&f.repo, None, Ask::default(), soon()).unwrap();
        assert_eq!((unborn.processes, unborn.summary.place.clone()), (1, Place::Unborn("main".into())));
        assert!(unborn.summary.commits.is_empty());
        f.git(&["commit", "--allow-empty", "-qm", "First"]);
        f.git(&["tag", "-a", "-m", "Release", "v1.0"]);
        f.git(&["commit", "--allow-empty", "-qm", "Second"]);
        f.git(&["switch", "-q", "--detach", "v1.0"]);
        let tagged = run(&f.repo, None, Ask::default(), soon()).unwrap().summary;
        assert_eq!(tagged.place, Place::Detached(Some("v1.0".into())));
        f.git(&["switch", "-q", "--detach", "main"]);
        let plain = run(&f.repo, Some(&tagged), Ask::default(), soon()).unwrap();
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
        let rebasing = run(&f.repo, None, Ask::default(), soon()).unwrap().summary;
        assert_eq!(rebasing.place, Place::Detached(None));
        assert_eq!(rebasing.changes.conflicted, 1);
        assert_eq!(rebasing.operation, Some(Operation { kind: Kind::Rebase, branch: Some("topic".into()), step: Some((1, 2)) }));
        fs::write(f.dir.join("route.txt"), "settled\n").unwrap();
        f.git(&["add", "route.txt"]);
        let staged = run(&f.repo, Some(&rebasing), Ask::default(), soon()).unwrap();
        assert_eq!((staged.processes, staged.summary.changes.conflicted), (1, 0));
        assert_eq!(staged.summary.commits, rebasing.commits);
        f.git(&["rebase", "--abort"]);

        let merging = f.repo.command().args(["merge", "main"]).output().unwrap();
        assert!(!merging.status.success());
        let merge = run(&f.repo, None, Ask::default(), soon()).unwrap().summary;
        assert_eq!(merge.place, Place::Branch("topic".into()));
        assert_eq!(merge.operation, Some(Operation { kind: Kind::Merge, branch: None, step: None }));
        assert_eq!(merge.changes.conflicted, 1);
    }

    #[test]
    fn ahead_and_behind_are_kept_while_the_refs_stand_still_and_counted_again_when_asked() {
        let remote = Remote::new();
        let f = &remote.local;
        fs::write(remote.peer.join("peer.txt"), "peer\n").unwrap();
        remote.peer(&["add", "peer.txt"]);
        remote.peer(&["-c", "user.name=Peer", "-c", "user.email=peer@example.invalid", "commit", "-qm", "Peer"]);
        remote.peer(&["push", "-q", "origin", "main"]);
        f.git(&["fetch", "-q", "origin"]);
        f.git(&["commit", "--allow-empty", "-qm", "Mine"]);
        let first = run(&f.repo, None, Ask::default(), soon()).unwrap();
        assert_eq!((first.summary.sync, first.counted), (Some((1, 1)), true));
        let quick = Ask { count: false, ..Ask::default() };
        fs::write(f.dir.join("draft.txt"), "draft\n").unwrap();
        let kept = run(&f.repo, Some(&first.summary), quick, soon()).unwrap();
        assert_eq!((kept.summary.sync, kept.counted, kept.processes), (Some((1, 1)), false, 1));
        assert_eq!(kept.summary.changes.untracked, 1);
        let mut level = first.summary.clone();
        level.sync = Some((0, 0));
        let doubted = run(&f.repo, Some(&level), quick, soon()).unwrap();
        assert_eq!((doubted.summary.sync, doubted.counted, doubted.processes), (Some((1, 1)), true, 2));
        f.git(&["reset", "-q", "--hard", "origin/main"]);
        let even = run(&f.repo, Some(&kept.summary), quick, soon()).unwrap();
        assert_eq!(even.summary.sync, Some((0, 0)));
    }

    #[test]
    fn a_new_upstream_is_counted_again_even_while_the_refs_stand_still() {
        let f = Fixture::new();
        f.git(&["commit", "--allow-empty", "-qm", "Start"]);
        f.git(&["branch", "base"]);
        f.git(&["switch", "-qc", "other"]);
        for subject in ["North", "Ridge", "Valley"] {
            f.git(&["commit", "--allow-empty", "-qm", subject]);
        }
        f.git(&["switch", "-q", "main"]);
        for subject in ["Camp", "Ford"] {
            f.git(&["commit", "--allow-empty", "-qm", subject]);
        }
        f.git(&["branch", "-q", "--set-upstream-to=base"]);
        let first = run(&f.repo, None, Ask::default(), soon()).unwrap();
        assert_eq!((first.summary.upstream.as_deref(), first.summary.sync), (Some("base"), Some((2, 0))));
        let quick = Ask { count: false, ..Ask::default() };
        let still = run(&f.repo, Some(&first.summary), quick, soon()).unwrap();
        assert_eq!((still.summary.sync, still.counted, still.processes), (Some((2, 0)), false, 1));
        f.git(&["branch", "-q", "--set-upstream-to=other"]);
        let moved = run(&f.repo, Some(&still.summary), quick, soon()).unwrap();
        assert_eq!((moved.summary.upstream.as_deref(), moved.summary.sync), (Some("other"), Some((2, 3))));
        assert_eq!((moved.counted, moved.processes), (true, 2));
        f.git(&["branch", "-q", "--unset-upstream"]);
        let none = run(&f.repo, Some(&moved.summary), quick, soon()).unwrap();
        assert_eq!((none.summary.upstream, none.summary.sync, none.processes), (None, None, 1));
    }

    #[test]
    fn a_probe_without_untracked_files_keeps_the_last_count_of_them() {
        let f = Fixture::new();
        f.git(&["commit", "--allow-empty", "-qm", "Start"]);
        fs::create_dir(f.dir.join("sketches")).unwrap();
        fs::write(f.dir.join("sketches/one.txt"), "1\n").unwrap();
        fs::write(f.dir.join("loose.txt"), "loose\n").unwrap();
        let full = run(&f.repo, None, Ask::default(), soon()).unwrap().summary;
        assert_eq!((full.changes.untracked, full.changes.paths), (2, 2));
        fs::write(f.dir.join("staged.txt"), "staged\n").unwrap();
        f.git(&["add", "staged.txt"]);
        fs::write(f.dir.join("later.txt"), "later\n").unwrap();
        let quick = run(&f.repo, Some(&full), Ask { untracked: false, ..Ask::default() }, soon()).unwrap();
        assert_eq!(quick.summary.changes, Changes { staged: 1, unstaged: 0, untracked: 2, conflicted: 0, paths: 3 });
        let counted = run(&f.repo, Some(&quick.summary), Ask::default(), soon()).unwrap();
        assert_eq!(counted.summary.changes.untracked, 3);
    }

    #[test]
    fn a_detached_head_keeps_its_tag_without_reading_history_until_the_refs_change() {
        let f = Fixture::new();
        f.git(&["commit", "--allow-empty", "-qm", "First"]);
        f.git(&["tag", "-a", "-m", "Release", "v1.0"]);
        f.git(&["switch", "-q", "--detach", "v1.0"]);
        let tagged = run(&f.repo, None, Ask::default(), soon()).unwrap();
        assert_eq!((tagged.processes, tagged.summary.place.clone()), (2, Place::Detached(Some("v1.0".into()))));
        fs::write(f.dir.join("draft.txt"), "draft\n").unwrap();
        let still = Ask { name: false, ..Ask::default() };
        let edited = run(&f.repo, Some(&tagged.summary), still, soon()).unwrap();
        assert_eq!((edited.processes, edited.summary.place.clone()), (1, Place::Detached(Some("v1.0".into()))));
        assert_eq!(edited.summary.commits, tagged.summary.commits);
        f.git(&["tag", "-d", "v1.0"]);
        let renamed = run(&f.repo, Some(&edited.summary), Ask::default(), soon()).unwrap();
        assert_eq!((renamed.processes, renamed.summary.place), (2, Place::Detached(None)));
    }

    #[test]
    fn ignored_folders_are_answered_by_one_process_and_a_folder_with_tracked_files_is_not_ignored() {
        let f = Fixture::new();
        fs::write(f.dir.join(".gitignore"), "target/\nnode_modules\n*.log\n").unwrap();
        fs::create_dir_all(f.dir.join("web")).unwrap();
        fs::write(f.dir.join("web/.gitignore"), "dist/\n").unwrap();
        fs::create_dir_all(f.dir.join("vendored/target")).unwrap();
        fs::write(f.dir.join("vendored/target/kept.txt"), "kept\n").unwrap();
        f.git(&["add", ".gitignore", "web/.gitignore"]);
        f.git(&["add", "-f", "vendored/target/kept.txt"]);
        f.git(&["commit", "-qm", "Ignore build output"]);
        let asked: Vec<PathBuf> = ["target", "web", "web/node_modules", "web/dist", "src", "gone", "vendored/target", "logs.log"].iter().map(PathBuf::from).collect();
        let answer = ignored(&f.repo, &asked, soon()).unwrap();
        let mut said: Vec<_> = answer.iter().map(|path| path.display().to_string()).collect();
        said.sort();
        assert_eq!(said, ["logs.log", "target", "web/dist", "web/node_modules"]);
        assert!(ignored(&f.repo, &[PathBuf::from("src")], soon()).unwrap().is_empty());
        assert!(ignored(&f.repo, &[], soon()).unwrap().is_empty());
    }

    #[test]
    fn the_index_refresh_rewrites_the_index_once_and_leaves_a_locked_index_alone() {
        let f = Fixture::new();
        for name in ["one.txt", "two.txt"] {
            fs::write(f.dir.join(name), name).unwrap();
        }
        f.git(&["add", "one.txt", "two.txt"]);
        f.git(&["commit", "-qm", "Start"]);
        let porcelain = f.git(&["status", "--porcelain=v1"]);
        std::thread::sleep(Duration::from_millis(20));
        let before = index_stamp(&f);
        let touched = std::time::SystemTime::now() - Duration::from_secs(10);
        fs::File::options().write(true).open(f.dir.join("one.txt")).unwrap().set_modified(touched).unwrap();
        fs::write(f.dir.join(".git/index.lock"), "").unwrap();
        assert!(refresh(&f.repo, soon()).unwrap_err().contains("using the index"));
        assert_eq!(index_stamp(&f), before);
        fs::remove_file(f.dir.join(".git/index.lock")).unwrap();
        refresh(&f.repo, soon()).unwrap();
        assert_ne!(index_stamp(&f), before);
        assert_eq!(f.git(&["status", "--porcelain=v1"]), porcelain);
        fs::write(f.dir.join(".git/MERGE_HEAD"), "").unwrap();
        assert!(refresh(&f.repo, soon()).unwrap_err().contains("in progress"));
    }

    #[test]
    fn an_index_refresh_stopped_at_its_deadline_leaves_no_lock_behind() {
        let f = Fixture::new();
        fs::write(f.dir.join("slow.txt"), "slow\n").unwrap();
        f.git(&["add", "slow.txt"]);
        f.git(&["commit", "-qm", "Start"]);
        fs::create_dir_all(f.dir.join(".git/info")).unwrap();
        fs::write(f.dir.join(".git/info/attributes"), "slow.txt filter=slow\n").unwrap();
        f.git(&["config", "filter.slow.clean", "sleep 20; cat"]);
        let touched = std::time::SystemTime::now() - Duration::from_secs(10);
        fs::File::options().write(true).open(f.dir.join("slow.txt")).unwrap().set_modified(touched).unwrap();
        let started = Instant::now();
        assert_eq!(refresh(&f.repo, started + Duration::from_millis(400)).unwrap_err(), crate::repository::UNANSWERED);
        assert!(started.elapsed() < Duration::from_secs(3), "{:?}", started.elapsed());
        assert!(!f.dir.join(".git/index.lock").exists());
        f.git(&["config", "--unset", "filter.slow.clean"]);
        refresh(&f.repo, soon()).unwrap();
        assert!(f.git(&["status", "--porcelain=v1"]).is_empty());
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

        let lock = folder.path().join("index.lock");
        let mut holding = std::process::Command::new("/bin/sh");
        holding.args(["-c", &format!("touch '{0}'; trap 'rm -f \"{0}\"; exit 1' TERM; sleep 30 & wait", lock.display())]);
        let started = Instant::now();
        assert_eq!(unrecorded(&mut holding, started + Duration::from_millis(300)).unwrap_err(), crate::repository::UNANSWERED);
        assert!(!lock.exists());
        assert!(started.elapsed() < Duration::from_secs(2), "{:?}", started.elapsed());

        let deaf = folder.path().join("deaf");
        let mut stubborn = std::process::Command::new("/bin/sh");
        stubborn.args(["-c", &format!("trap '' TERM; echo $$ > '{}'; sleep 30", deaf.display())]);
        let started = Instant::now();
        assert_eq!(unrecorded(&mut stubborn, started + Duration::from_millis(300)).unwrap_err(), crate::repository::UNANSWERED);
        assert!(started.elapsed() < Duration::from_secs(4), "{:?}", started.elapsed());
        let group: libc::pid_t = fs::read_to_string(&deaf).unwrap().trim().parse().unwrap();
        let gone = Instant::now() + Duration::from_secs(3);
        while unsafe { libc::kill(-group, 0) } == 0 && Instant::now() < gone {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_ne!(unsafe { libc::kill(-group, 0) }, 0);
    }
}
