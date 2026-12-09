use super::features;
use crate::{
    branch, guard::Seen, notice, operation, overview::{Place, Summary, probe},
    remotes::{self, Upstream},
    repository::{Repository, Run, checked, raw_path, validate_oid},
};
use std::{
    collections::BTreeSet,
    ffi::{OsStr, OsString},
    fs,
    hash::{DefaultHasher, Hash, Hasher},
    os::unix::{ffi::OsStrExt, fs::MetadataExt},
    path::{Path, PathBuf},
};

type Result<T> = std::result::Result<T, String>;
type Identity = [(u64, u64); 3];

#[derive(Clone, Debug)]
pub(crate) enum Request {
    Pull,
    Push,
    Switch(String),
    Restore(SwitchBack),
    Feature(features::Action, String),
}

#[derive(Clone, Debug)]
pub(crate) struct SwitchBack {
    identity: Identity,
    before: Seen,
    after: Seen,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Destination {
    Local { name: OsString, oid: String },
    Tracking { name: OsString, reference: OsString, oid: String },
    Detached(String),
}

impl Destination {
    fn oid(&self) -> &str {
        match self {
            Self::Local { oid, .. } | Self::Tracking { oid, .. } | Self::Detached(oid) => oid,
        }
    }

    fn after(&self, head: String) -> Seen {
        let head_ref = match self {
            Self::Local { name, .. } | Self::Tracking { name, .. } => Some(branch::full(name)),
            Self::Detached(_) => None,
        };
        Seen { head_ref, head: Some(head) }
    }

    fn switch(&self, repo: &Repository) -> Result<()> {
        let mut cmd = repo.command();
        cmd.args(["switch", "--no-guess", "--no-overwrite-ignore"]);
        match self {
            Self::Local { name, oid } => {
                repo.expect_ref(&branch::full(name), oid)?;
                cmd.arg("--").arg(name);
            }
            Self::Tracking { name, reference, oid } => {
                repo.expect_ref(reference, oid)?;
                cmd.args(["--track", "-c"]).arg(name).arg(reference);
            }
            Self::Detached(oid) => {
                cmd.args(["--detach", oid]);
            }
        }
        checked(&mut cmd).map(|_| ())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Move {
    Sync { branch: String, upstream: Upstream, tip: String, address: u64 },
    Switch(Destination),
    Feature(features::Plan),
}

#[derive(Clone, Debug)]
pub(crate) struct Prepared {
    request: Request,
    identity: Identity,
    pub(super) common: PathBuf,
    seen: Seen,
    changes: u64,
    moving: Move,
    pub(crate) detail: String,
}

#[derive(Clone, Debug)]
pub(crate) struct Applied {
    pub(crate) detail: String,
    pub(crate) before: String,
    pub(crate) after: String,
    pub(crate) switch_back: Option<SwitchBack>,
    pub(crate) page: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Problem {
    Changed(String),
    Failed(String),
}

impl std::fmt::Display for Problem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Changed(why) => write!(f, "Changed since the check: {why}"),
            Self::Failed(why) => f.write_str(why),
        }
    }
}

fn syncable(request: &Request, summary: &Summary) -> Result<(String, String, usize, usize)> {
    let push = matches!(request, Request::Push);
    let branch = match &summary.place {
        Place::Branch(name) => name,
        Place::Unborn(name) => return Err(format!("{name} has no commits yet.")),
        Place::Detached(tag) => {
            let verb = if push { "push" } else { "pull into" };
            let at = tag.as_ref().map_or_else(String::new, |tag| format!(" at {tag}"));
            return Err(format!("HEAD is detached{at}, so there is no branch to {verb}."));
        }
    };
    let unpublished = || "Not published. Publish it from its tab.".to_owned();
    let Some(upstream) = &summary.upstream else {
        return Err(if push { unpublished() } else { format!("{branch} has no upstream.") });
    };
    let Some((ahead, behind)) = summary.sync else {
        return Err(if push { unpublished() } else { format!("{upstream} no longer exists.") });
    };
    if push && behind > 0 {
        return Err(format!("{upstream} has {} this branch does not. Pull first.", notice::commits(behind)));
    }
    if push && ahead == 0 {
        return Err("Nothing to push.".to_owned());
    }
    if !push && ahead > 0 && behind > 0 {
        return Err(format!(
            "{} here and {} on {upstream} differ. Open it to merge or rebase.",
            notice::commits(ahead), notice::commits(behind),
        ));
    }
    if !push && ahead > 0 {
        return Err(format!("Nothing to pull. {} here still to push.", notice::commits(ahead)));
    }
    Ok((branch.clone(), upstream.clone(), ahead, behind))
}

pub(crate) fn eligible(request: &Request, summary: &Summary) -> bool {
    if summary.operation.is_some() || summary.changes.conflicted > 0 || summary.head.is_none() {
        return false;
    }
    match request {
        Request::Pull | Request::Push => syncable(request, summary).is_ok(),
        Request::Switch(name) => !matches!(&summary.place, Place::Branch(current) if current == name),
        Request::Restore(_) | Request::Feature(_, _) => true,
    }
}

struct Status {
    summary: Summary,
    seen: Seen,
    paths: BTreeSet<PathBuf>,
    stamp: u64,
}

fn status(repo: &Repository) -> Result<Status> {
    let raw = checked(repo.read_command().args([
        "-c", "core.fsmonitor=false", "status", "--porcelain=v2", "--branch", "--ahead-behind",
        "--untracked-files=normal", "--ignore-submodules=none", "-z",
    ]))?;
    let (status, unmerged) = Repository::parse_status(&raw)?;
    if let Some(kind) = operation::detect(repo.git_dir(), || Ok(unmerged))? {
        return Err(format!("{}.", kind.refusal()));
    }
    let summary = probe::parse(&raw)?;
    let seen = Seen { head_ref: status.head_ref, head: status.head };
    let paths: BTreeSet<PathBuf> = status
        .staged
        .into_iter()
        .chain(status.unstaged)
        .flat_map(|file| std::iter::once(file.path).chain(file.from))
        .collect();
    let mut stamp = DefaultHasher::new();
    raw.hash(&mut stamp);
    for path in &paths {
        let meta = fs::symlink_metadata(repo.root.join(path)).ok();
        meta.map(|m| (m.dev(), m.ino(), m.len(), m.mtime(), m.mtime_nsec())).hash(&mut stamp);
    }
    Ok(Status { summary, seen, paths, stamp: stamp.finish() })
}

fn overlap(repo: &Repository, paths: &BTreeSet<PathBuf>, target: &str, reason: &str) -> Result<()> {
    if paths.is_empty() {
        return Ok(());
    }
    let changed = checked(repo.read_command().args(["diff", "--name-only", "--no-renames", "-z", "HEAD", target, "--"]))?;
    let incoming: BTreeSet<PathBuf> = changed.split(|&byte| byte == 0).filter(|p| !p.is_empty()).map(raw_path).collect();
    let blocked: Vec<_> = paths
        .iter()
        .filter(|path| {
            path.ancestors().skip(1).any(|parent| incoming.contains(parent))
                || incoming.range((*path).clone()..).next().is_some_and(|other| other.starts_with(path))
        })
        .collect();
    if blocked.is_empty() {
        return Ok(());
    }
    let shown = blocked.iter().take(3).map(|path| path.to_string_lossy()).collect::<Vec<_>>().join(", ");
    let more = if blocked.len() > 3 { format!(" and {} more", blocked.len() - 3) } else { String::new() };
    Err(format!("{reason}: {shown}{more}."))
}

fn remote_address(repo: &Repository, remote: &OsStr, push: bool) -> Result<u64> {
    let mut hash = DefaultHasher::new();
    if remote != "." {
        let mut command = repo.read_command();
        command.args(["remote", "get-url", "--all"]);
        if push {
            command.arg("--push");
        }
        checked(command.arg("--").arg(remote))?.hash(&mut hash);
    }
    Ok(hash.finish())
}

fn syncing(repo: &Repository, request: &Request, status: &Status, head: &str) -> Result<(Move, String)> {
    let (branch, label, ahead, behind) = syncable(request, &status.summary)?;
    let push = matches!(request, Request::Push);
    let upstream = remotes::checked_branch(repo, &branch, head, true)?.ok_or_else(|| format!("{branch} has no upstream."))?;
    if push && upstream.remote == "." {
        return Err("This branch tracks a local branch. Set a remote upstream in its tab first.".to_owned());
    }
    let tip = repo.resolve(&upstream.tracking_ref)?;
    let address = remote_address(repo, &upstream.remote, push)?;
    let detail = if push {
        format!("Push {} to {label}.", notice::commits(ahead))
    } else if behind == 0 {
        "Fetch, then fast-forward if anything arrived.".to_owned()
    } else {
        overlap(repo, &status.paths, &tip, "Your changes overlap files changed upstream")?;
        format!("Fast-forward {branch} by {} from {label}.", notice::commits(behind))
    };
    Ok((Move::Sync { branch, upstream, tip, address }, detail))
}

fn local(repo: &Repository, name: &OsStr) -> Result<Option<Destination>> {
    let reference = branch::full(name);
    let bytes = checked(repo.read_command().args([
        "for-each-ref", "--count=1", "--format=%(refname)%00%(objectname)%00%(worktreepath)", "--",
    ]).arg(&reference))?;
    let mut fields = bytes.splitn(3, |&byte| byte == 0);
    if fields.next() != Some(reference.as_bytes()) {
        return Ok(None);
    }
    let oid = std::str::from_utf8(fields.next().unwrap_or_default()).map_err(|e| e.to_string())?.to_owned();
    validate_oid(&oid)?;
    if fields.next().is_some_and(|path| path != b"\n") {
        return Err(format!("{} is checked out in another worktree.", name.to_string_lossy()));
    }
    Ok(Some(Destination::Local { name: name.to_owned(), oid }))
}

fn remote(repo: &Repository, name: &str) -> Result<Destination> {
    let names = checked(repo.read_command().arg("remote"))?;
    let mut remotes = String::from_utf8_lossy(&names)
        .lines()
        .map(|remote| (remote.to_owned(), OsString::from(format!("refs/remotes/{remote}/{name}"))))
        .collect::<Vec<_>>();
    if remotes.is_empty() {
        return Err(format!("No branch named {name} here or on a remote."));
    }
    let found = checked(repo.read_command().args([
        "for-each-ref", "--format=%(refname)%00%(objectname)%00%(symref)", "--",
    ]).args(remotes.iter().map(|(_, reference)| reference)))?;
    let mut candidates = Vec::new();
    for row in found.split(|&byte| byte == b'\n') {
        let mut fields = row.split(|&byte| byte == 0);
        let Some(reference) = fields.next() else { continue };
        let Some(id) = fields.next() else { continue };
        let Some(sym) = fields.next() else { continue };
        if !sym.is_empty() {
            continue;
        }
        if let Some(index) = remotes.iter().position(|(_, wanted)| wanted.as_bytes() == reference) {
            let oid = std::str::from_utf8(id).map_err(|e| e.to_string())?.to_owned();
            validate_oid(&oid)?;
            let (remote, reference) = remotes.swap_remove(index);
            candidates.push((remote, reference, oid));
        }
    }
    let (remote, reference, oid) = match candidates.len() {
        0 => return Err(format!("No branch named {name} here or on a remote.")),
        1 => candidates.pop().unwrap(),
        _ => {
            let config = repo.read_command().args(["config", "--get", "checkout.defaultRemote"]).run().map_err(|error| error.to_string())?;
            let default = String::from_utf8_lossy(&config.stdout);
            candidates
                .into_iter()
                .find(|(remote, _, _)| config.status.success() && remote == default.trim_end())
                .ok_or_else(|| format!("{name} exists on several remotes. Choose a remote in its tab."))?
        }
    };
    remotes::validate_name(&remote)?;
    Ok(Destination::Tracking { name: name.into(), reference, oid })
}

fn selecting(repo: &Repository, request: &Request, status: &Status) -> Result<(Move, String)> {
    let (target, detail) = match request {
        Request::Switch(name) => {
            if let Some(problem) = crate::refs::name_problem(crate::refs::Kind::Branch, name, []) {
                return Err(problem);
            }
            let own = branch::full(OsStr::new(name));
            if status.seen.head_ref.as_ref() == Some(&own) {
                return Err(format!("{name} is already checked out."));
            }
            let target = match local(repo, name.as_ref())? {
                Some(local) => local,
                None => remote(repo, name)?,
            };
            let detail = match &target {
                Destination::Tracking { reference, .. } => format!("Create {name} tracking {}.", crate::guard::display(reference)),
                _ => format!("Switch to {name}."),
            };
            (target, detail)
        }
        Request::Restore(back) => {
            if repo.opened_identity() != back.identity || status.seen != back.after {
                return Err("The repository or its checkout changed after the switch.".to_owned());
            }
            let oid = back.before.head.as_deref().ok_or("The previous checkout had no commit.")?;
            let target = match &back.before.head_ref {
                Some(reference) => {
                    let raw = reference.as_bytes().strip_prefix(b"refs/heads/").ok_or("The previous checkout was not a local branch.")?;
                    let name = OsStr::from_bytes(raw);
                    repo.expect_ref(reference, oid)?;
                    local(repo, name)?.ok_or_else(|| format!("{} no longer exists.", name.to_string_lossy()))?
                }
                None => Destination::Detached(oid.to_owned()),
            };
            let label = back.before.head_ref.as_deref().map_or_else(|| notice::short(oid).to_owned(), crate::guard::display);
            (target, format!("Switch back to {label}."))
        }
        Request::Pull | Request::Push | Request::Feature(_, _) => unreachable!(),
    };
    overlap(repo, &status.paths, target.oid(), "Your changes overlap files on the target branch")?;
    Ok((Move::Switch(target), detail))
}

fn prepare(repo: &Repository, request: &Request) -> Result<Prepared> {
    let status = status(repo)?;
    let head = status.seen.head.as_deref().ok_or("Make the first commit before running this action.")?;
    let (moving, detail) = match request {
        Request::Pull | Request::Push => syncing(repo, request, &status, head)?,
        Request::Switch(_) | Request::Restore(_) => selecting(repo, request, &status)?,
        Request::Feature(action, name) => {
            let (plan, detail) = features::prepare(repo, *action, name, head)?;
            (Move::Feature(plan), detail)
        }
    };
    Ok(Prepared {
        request: request.clone(), identity: repo.opened_identity(), common: repo.common_dir().to_owned(),
        seen: status.seen, changes: status.stamp, moving, detail,
    })
}

pub(crate) fn preflight(path: &Path, request: &Request) -> Result<Prepared> {
    prepare(&super::opened(path)?, request)
}

pub(crate) fn execute(path: &Path, plan: &Prepared) -> std::result::Result<Applied, Problem> {
    let repo = super::opened(path).map_err(Problem::Changed)?;
    if repo.opened_identity() != plan.identity {
        return Err(Problem::Changed("The folder now contains a different repository.".to_owned()));
    }
    let current = prepare(&repo, &plan.request).map_err(Problem::Changed)?;
    if current.seen != plan.seen {
        return Err(Problem::Changed("The checked-out branch or its tip moved.".to_owned()));
    }
    if current.moving != plan.moving {
        return Err(Problem::Changed("The upstream, remote address or target branch changed.".to_owned()));
    }
    if current.changes != plan.changes {
        return Err(Problem::Changed("The working files or staged changes changed.".to_owned()));
    }
    let head = current.seen.head.clone().ok_or_else(|| Problem::Changed("HEAD has no commit.".to_owned()))?;
    let (detail, switch_back) = match &current.moving {
        Move::Sync { branch, .. } => {
            let detail = if matches!(current.request, Request::Push) {
                crate::sync::push_checked_out(&repo, branch, &head)
            } else {
                super::pull_from(&repo, branch, &head)
            }.map_err(Problem::Failed)?;
            (detail, None)
        }
        Move::Switch(target) => {
            repo.expect_checkout(&current.seen).and_then(|_| repo.expect_no_operation()).map_err(Problem::Changed)?;
            target.switch(&repo).map_err(Problem::Failed)?;
            (current.detail, Some(target))
        }
        Move::Feature(plan) => {
            let (detail, page) = features::execute(&repo, &current.seen, plan).map_err(Problem::Failed)?;
            let (before, after) = plan.tips();
            return Ok(Applied { detail, before, after, switch_back: None, page });
        }
    };
    let (before, after) = match &current.moving {
        Move::Sync { tip, .. } if matches!(current.request, Request::Push) => (tip.clone(), head),
        _ => {
            let after = repo.resolve(OsStr::new("HEAD")).unwrap_or_else(|_| switch_back.map_or_else(|| head.clone(), |target| target.oid().to_owned()));
            (head, after)
        }
    };
    let switch_back = switch_back.filter(|_| matches!(current.request, Request::Switch(_))).map(|target| SwitchBack {
        identity: current.identity,
        before: current.seen,
        after: target.after(after.clone()),
    });
    Ok(Applied { detail, before, after, switch_back, page: None })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::repository::tests::Fixture;

    fn write(fixture: &Fixture, name: &str, content: &str) {
        fs::write(fixture.dir.join(name), content).unwrap();
    }

    fn commit(fixture: &Fixture, name: &str, content: &str) -> String {
        write(fixture, name, content);
        fixture.git(&["add", "--", name]);
        fixture.git(&["commit", "-qm", name]);
        fixture.repo.resolve(OsStr::new("HEAD")).unwrap()
    }

    fn fork() -> (Fixture, String, String) {
        let fixture = Fixture::new();
        let before = commit(&fixture, "notes", "draft\n");
        fixture.git(&["switch", "-qc", "other"]);
        let after = commit(&fixture, "notes", "finished\n");
        fixture.git(&["switch", "-q", "main"]);
        (fixture, before, after)
    }

    #[test]
    fn switching_skips_overlapping_edits_and_restores_a_detached_checkout_safely() {
        let (fixture, before, after) = fork();
        let request = Request::Switch("other".to_owned());
        write(&fixture, "notes", "my draft\n");
        assert!(preflight(&fixture.dir, &request).unwrap_err().contains("overlap"));
        assert_eq!(fs::read_to_string(fixture.dir.join("notes")).unwrap(), "my draft\n");

        fixture.git(&["restore", "--", "notes"]);
        fixture.git(&["switch", "--detach", &before]);
        write(&fixture, "unrelated", "mine\n");
        let plan = preflight(&fixture.dir, &request).unwrap();
        let moved = execute(&fixture.dir, &plan).unwrap();
        assert_eq!((moved.before, moved.after), (before.clone(), after));
        let back = Request::Restore(moved.switch_back.unwrap());
        let reviewed = preflight(&fixture.dir, &back).unwrap();
        let result = execute(&fixture.dir, &reviewed).unwrap();
        assert_eq!(result.after, before);
        assert!(fixture.repo.status().unwrap().detached);
        assert_eq!(fs::read_to_string(fixture.dir.join("unrelated")).unwrap(), "mine\n");
    }

    #[test]
    fn a_switch_does_not_use_a_target_that_moved_after_confirmation() {
        let (fixture, before, _) = fork();
        let plan = preflight(&fixture.dir, &Request::Switch("other".to_owned())).unwrap();
        fixture.git(&["branch", "-f", "other", &before]);
        let refused = execute(&fixture.dir, &plan).unwrap_err();
        assert!(matches!(refused, Problem::Changed(_)));
        assert_eq!(fixture.repo.status().unwrap().branch, "main");
    }

    #[test]
    fn pulls_check_overlaps_and_pushes_only_use_a_published_ahead_branch() {
        let peer = Fixture::new();
        let base = commit(&peer, "notes", "base\n");
        let fixture = Fixture::new();
        assert!(preflight(&fixture.dir, &Request::Push).is_err());
        let bare = fixture.dir.join("remote.git");
        peer.git(&["clone", "--bare", ".", bare.to_str().unwrap()]);
        fixture.git(&["remote", "add", "origin", bare.to_str().unwrap()]);
        fixture.git(&["fetch", "origin"]);
        fixture.git(&["reset", "--hard", "origin/main"]);
        fixture.git(&["branch", "--set-upstream-to=origin/main"]);
        fixture.git(&["config", "--local", "core.excludesFile", "/dev/null"]);
        fs::write(fixture.repo.git_dir().join("info/exclude"), "/remote.git/\n").unwrap();
        assert_eq!(preflight(&fixture.dir, &Request::Push).unwrap_err(), "Nothing to push.");
        let next = commit(&peer, "notes", "incoming\n");
        peer.git(&["push", bare.to_str().unwrap(), "main"]);
        fixture.git(&["fetch", "origin"]);
        write(&fixture, "notes", "my draft\n");
        assert!(preflight(&fixture.dir, &Request::Pull).unwrap_err().contains("overlap"));
        fixture.git(&["restore", "--", "notes"]);
        let reviewed = preflight(&fixture.dir, &Request::Pull).unwrap();
        let moved = execute(&fixture.dir, &reviewed).unwrap();
        assert_eq!((moved.before, moved.after), (base, next.clone()));

        let head = commit(&fixture, "journal", "local work\n");
        let push = preflight(&fixture.dir, &Request::Push).unwrap();
        fixture.git(&["remote", "set-url", "--push", "origin", "."]);
        assert!(matches!(execute(&fixture.dir, &push), Err(Problem::Changed(_))));
        fixture.git(&["remote", "set-url", "--push", "origin", bare.to_str().unwrap()]);
        let pushed = execute(&fixture.dir, &push).unwrap();
        assert_eq!((pushed.before, pushed.after), (next, head));
    }

    #[test]
    fn a_remote_only_branch_creates_one_tracking_branch_without_stashing() {
        let (fixture, _, after) = fork();
        fixture.git(&["remote", "add", "origin", "/private/tmp/not-contacted.git"]);
        fixture.git(&["update-ref", "refs/remotes/origin/other", &after]);
        fixture.git(&["branch", "-D", "other"]);
        let plan = preflight(&fixture.dir, &Request::Switch("other".to_owned())).unwrap();
        assert_eq!(plan.detail, "Create other tracking origin/other.");
        let applied = execute(&fixture.dir, &plan).unwrap();
        assert_eq!(applied.after, after);
        assert_eq!(fixture.repo.status().unwrap().upstream.as_deref(), Some("origin/other"));
    }
}
