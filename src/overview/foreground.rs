use super::{
    DEADLINE,
    fingerprint::{self, Fingerprint},
    probe::{self, Changes, Operation, Place, Summary},
};
use crate::{
    operation::{self, Kind},
    repository::{Repository, Status, unrecorded},
    view::Ui,
};
use std::{collections::HashSet, time::Instant};

pub(crate) struct Observed {
    pub(crate) summary: Summary,
    pub(crate) fingerprint: Fingerprint,
    pub(crate) started: Instant,
}

pub(crate) struct Tracking {
    pointing: u64,
    head: String,
    upstream: String,
    distance: (usize, usize),
}

pub(crate) fn pointing(repo: &Repository) -> u64 {
    let upstream = fingerprint::upstream_of(repo);
    Fingerprint::read(repo, upstream.as_deref()).pointing()
}

pub(crate) fn tracking(ui: &Ui) -> Option<Tracking> {
    let pointing = ui.refs.overview_pointing?;
    let name = ui.head_ref.as_deref()?.as_encoded_bytes().strip_prefix(b"refs/heads/")?;
    let item = ui.refs.items.iter().find(|item| item.kind == crate::refs::Kind::Branch && item.name.as_encoded_bytes() == name)?;
    let head = item.oid.clone()?;
    let upstream = item.upstream.clone()?;
    (!item.gone).then_some(Tracking { pointing, head, upstream, distance: (item.ahead, item.behind) })
}

impl Tracking {
    fn matching(&self, status: &Status) -> Option<(usize, usize)> {
        (status.head.as_ref() == Some(&self.head) && status.upstream.as_ref() == Some(&self.upstream)).then_some(self.distance)
    }
}

fn untracked(repo: &Repository, status: &Status, deadline: Instant) -> Result<usize, String> {
    let mut roots = HashSet::new();
    let files = status.unstaged.iter().filter(|file| file.status == "Untracked");
    for file in files {
        if let Some(root) = file.path.components().next()
            && !roots.insert(root)
        {
            let mut command = repo.read_command();
            let listed = unrecorded(command.args(["ls-files", "--others", "--exclude-standard", "--directory", "--no-empty-directory", "-z", "--"]), deadline)?;
            return Ok(listed.split(|&byte| byte == 0).filter(|entry| !entry.is_empty()).count());
        }
    }
    Ok(roots.len())
}

fn changes(status: &Status, untracked: usize) -> Changes {
    let staged: HashSet<_> = status.staged.iter().map(|file| &file.path).collect();
    let conflicted = status.staged.iter().filter(|file| file.status == "Conflicted").count();
    let mut unstaged = 0;
    let mut paths = status.changed_paths;
    for file in &status.unstaged {
        if file.status == "Untracked" || (!staged.contains(&file.path) && file.submodule.is_some_and(|link| !link.moved)) {
            paths = paths.saturating_sub(1);
        }
        if !matches!(file.status, "Untracked" | "Conflicted") && file.submodule.is_none_or(|link| link.moved) {
            unstaged += 1;
        }
    }
    Changes {
        staged: status.staged.len().saturating_sub(conflicted),
        unstaged,
        untracked,
        conflicted,
        paths: paths + untracked,
    }
}

fn summary(
    repo: &Repository,
    status: &Status,
    before: Option<&Summary>,
    same_refs: bool,
    sync: Option<(usize, usize)>,
    deadline: Instant,
) -> Result<Summary, String> {
    let changes = changes(status, untracked(repo, status, deadline)?);
    let (mut place, mut commits) = match (status.head_ref.as_ref(), status.head.as_ref()) {
        (None, _) => (Place::Detached(None), Vec::new()),
        (Some(_), None) => (Place::Unborn(status.branch.clone()), Vec::new()),
        (Some(_), Some(_)) => (Place::Branch(status.branch.clone()), Vec::new()),
    };
    let operation = status.operation.map(|kind| {
        let rebase = matches!(kind, Kind::Rebase | Kind::Patches)
            .then(|| operation::rebasing(repo.git_dir()).ok().flatten())
            .flatten();
        Operation {
            kind,
            branch: rebase.as_ref().and_then(|rebase| rebase.branch.clone()),
            step: rebase.and_then(|rebase| rebase.step),
        }
    });
    if let Some(head) = status.head.as_deref() {
        let detached = matches!(place, Place::Detached(_)) && operation.is_none();
        let previous = before.filter(|before| before.head.as_deref() == Some(head) && !before.commits.is_empty());
        let previous = previous.filter(|before| !detached || (same_refs && matches!(before.place, Place::Detached(_))));
        if let Some(previous) = previous {
            commits = previous.commits.clone();
            if let (true, Place::Detached(tag)) = (detached, &previous.place) {
                place = Place::Detached(tag.clone());
            }
        } else {
            let (recent, tag) = probe::recent(repo, head, deadline)?;
            commits = recent;
            if detached {
                place = Place::Detached(tag);
            }
        }
    }
    let mut summary = Summary {
        head: status.head.clone(),
        place,
        upstream: status.upstream.clone(),
        sync: status.upstream.as_ref().and(status.sync.or(sync)),
        stashes: status.stashes,
        stashed: (status.stashes > 0).then(|| probe::oldest_stash(repo.common_dir())).flatten(),
        unpublished: false,
        changes,
        operation,
        commits,
    };
    summary.unpublished = probe::unpublished(repo, &summary);
    Ok(summary)
}

pub(crate) fn read(
    repo: &Repository,
    before: Option<(Summary, Option<u64>)>,
    tracking: Option<Tracking>,
) -> (Result<Status, String>, Option<Observed>) {
    let started = Instant::now();
    let hint = fingerprint::upstream_of(repo);
    let fingerprint = Fingerprint::read(repo, hint.as_deref());
    let pointing = fingerprint.pointing();
    let tracking = tracking.filter(|item| item.pointing == pointing && Some(item.upstream.as_str()) == hint.as_deref());
    let cached = before.as_ref().filter(|(summary, at)| *at == Some(pointing) && summary.upstream == hint && summary.sync.is_some());
    let status = repo.status_for_overview(tracking.is_none() && cached.is_none());
    let observed = status.as_ref().ok().and_then(|status| {
        let same = status.upstream == hint;
        let sync = tracking.as_ref().and_then(|item| item.matching(status)).or_else(|| {
            let (summary, _) = cached?;
            (summary.head == status.head && same).then_some(summary.sync).flatten()
        });
        let fingerprint = if same { fingerprint } else { fingerprint.tracking(repo, status.upstream.as_deref()) };
        let same_refs = before.as_ref().is_some_and(|(_, at)| *at == Some(fingerprint.pointing()));
        let before = before.as_ref().map(|(summary, _)| summary);
        let summary = summary(repo, status, before, same_refs, sync, started + DEADLINE).ok()?;
        (fingerprint == Fingerprint::read(repo, status.upstream.as_deref())).then_some(Observed { summary, fingerprint, started })
    });
    (status, observed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::repository::tests::Fixture;

    #[test]
    fn counts_untracked_folders_without_losing_individual_tab_files() {
        let fixture = Fixture::new();
        for path in ["mixed/kept", "mixed/new/a", "mixed/new/b", "mixed/free", "new/deeper/a", "new/deeper/b", "root"] {
            let path = fixture.repo.root.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, "note").unwrap();
        }
        fixture.git(&["add", "mixed/kept"]);
        let (status, report) = read(&fixture.repo, None, None);
        let status = status.unwrap();
        let report = report.unwrap().summary;
        assert_eq!(status.unstaged.len(), 6);
        assert_eq!(report.changes.untracked, 4);
        assert_eq!(report.changes.paths, 5);
        assert_eq!(report.changes.staged, 1);
        assert_eq!(report.changes, probe::run(&fixture.repo, None, Default::default(), Instant::now() + DEADLINE).unwrap().summary.changes);
    }

    #[test]
    fn head_commits_and_stashes_are_independent_of_other_refs() {
        let fixture = Fixture::new();
        for subject in ["one", "two", "three"] {
            fixture.git(&["commit", "--allow-empty", "-qm", subject]);
        }
        let branch = fixture.git(&["branch", "--show-current"]);
        let branch = std::str::from_utf8(&branch).unwrap().trim();
        fixture.git(&["switch", "-qc", "elsewhere"]);
        fixture.git(&["commit", "--allow-empty", "-qm", "elsewhere"]);
        fixture.git(&["switch", "-q", branch]);
        std::fs::write(fixture.repo.root.join("untracked"), "remember").unwrap();
        fixture.git(&["stash", "push", "--include-untracked", "-qm", "remember"]);
        let (_, report) = read(&fixture.repo, None, None);
        let report = report.unwrap().summary;
        assert_eq!(report.commits.iter().map(|commit| commit.subject.as_str()).collect::<Vec<_>>(), ["three", "two", "one"]);
        assert_eq!(report.stashes, 1);
        assert!(report.stashed.is_some());
    }

    #[test]
    fn reused_tracking_counts_follow_upstream_moves_and_gone_refs() {
        let fixture = Fixture::new();
        fixture.git(&["commit", "--allow-empty", "-qm", "base"]);
        fixture.git(&["branch", "base"]);
        fixture.git(&["branch", "--set-upstream-to=base", "main"]);
        fixture.git(&["commit", "--allow-empty", "-qm", "ahead"]);
        let (_, observed) = read(&fixture.repo, None, None);
        let observed = observed.unwrap();
        assert_eq!(observed.summary.sync, Some((1, 0)));
        let kept = Some((observed.summary, Some(observed.fingerprint.pointing())));
        let (_, observed) = read(&fixture.repo, kept.clone(), None);
        assert_eq!(observed.unwrap().summary.sync, Some((1, 0)));

        fixture.git(&["branch", "-f", "base", "HEAD"]);
        let (_, observed) = read(&fixture.repo, kept, None);
        let observed = observed.unwrap();
        assert_eq!(observed.summary.sync, Some((0, 0)));
        let kept = Some((observed.summary, Some(observed.fingerprint.pointing())));
        fixture.git(&["branch", "-D", "base"]);
        let (_, observed) = read(&fixture.repo, kept, None);
        assert_eq!(observed.unwrap().summary.sync, None);
    }

}
