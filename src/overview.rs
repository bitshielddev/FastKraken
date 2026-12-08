pub(crate) mod fingerprint;
pub(crate) mod probe;

use crate::{operation::Kind, repository::Repository};
use fingerprint::Fingerprint;
use gpui::{App, AppContext, Context, Entity, Global, Subscription};
pub(crate) use probe::{Operation, Place, Summary};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    fs,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    rc::{Rc, Weak},
    time::{Duration, Instant},
};

pub(crate) const LIMIT: usize = 3;
pub(crate) const STALE: Duration = Duration::from_secs(10 * 60);

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum State {
    Missing,
    Unopenable(String),
    Failed(String),
    Ready(Summary),
}

#[derive(Default)]
pub(crate) struct Record {
    pub(crate) state: Option<State>,
    pub(crate) fetched: Option<i64>,
    pub(crate) took: Option<Duration>,
    pub(crate) probes: u32,
    pub(crate) checks: u32,
    pub(crate) turn: u64,
    repo: Option<Repository>,
    fingerprint: Option<Fingerprint>,
    probed: Option<Instant>,
    seen: Option<u64>,
    queued: bool,
    flying: bool,
    again: bool,
}

impl Record {
    pub(crate) fn summary(&self) -> Option<&Summary> {
        match &self.state {
            Some(State::Ready(summary)) => Some(summary),
            _ => None,
        }
    }
}

pub(crate) struct Limiter {
    cap: usize,
    running: usize,
    peak: usize,
}

impl Default for Limiter {
    fn default() -> Self {
        Self { cap: LIMIT, running: 0, peak: 0 }
    }
}

impl Limiter {
    fn take(&mut self) -> bool {
        if self.running >= self.cap {
            return false;
        }
        self.running += 1;
        self.peak = self.peak.max(self.running);
        true
    }

    fn give(&mut self) {
        self.running = self.running.saturating_sub(1);
    }

    pub(crate) fn running(&self) -> usize {
        self.running
    }

    pub(crate) fn peak(&self) -> usize {
        self.peak
    }
}

struct Known {
    repo: Option<Repository>,
    fingerprint: Option<Fingerprint>,
    summary: Option<Summary>,
    probed: Option<Instant>,
}

#[derive(Default)]
struct Checked {
    state: Option<State>,
    repo: Option<Repository>,
    fingerprint: Option<Fingerprint>,
    fetched: Option<i64>,
    took: Option<Duration>,
    processes: usize,
    probed: bool,
}

fn same_folder(path: &Path, repo: &Repository) -> bool {
    fs::metadata(path).is_ok_and(|meta| (meta.dev(), meta.ino()) == repo.opened_identity()[0])
}

fn check(path: &Path, known: Known, now: Instant, open: impl FnOnce(&Path) -> Result<Repository, String>) -> Checked {
    let mut checked = Checked::default();
    if !path.is_dir() {
        checked.state = Some(State::Missing);
        return checked;
    }
    let repo = match known.repo.filter(|repo| same_folder(path, repo)) {
        Some(repo) => repo,
        None => {
            checked.processes += 1;
            match open(path) {
                Ok(repo) => repo,
                Err(error) => {
                    checked.state = Some(State::Unopenable(error));
                    return checked;
                }
            }
        }
    };
    let hint = known.summary.as_ref().and_then(|summary| summary.upstream.clone());
    let before = Fingerprint::read(&repo, hint.as_deref());
    checked.fetched = crate::autofetch::fetched_at(&repo);
    let fresh = known.probed.is_some_and(|at| now.saturating_duration_since(at) < STALE);
    if fresh && known.summary.is_some() && known.fingerprint.as_ref() == Some(&before) {
        checked.fingerprint = Some(before);
        checked.repo = Some(repo);
        return checked;
    }
    checked.probed = true;
    match probe::run(&repo, known.summary.as_ref()) {
        Ok(probed) => {
            checked.processes += probed.processes;
            checked.took = Some(probed.took);
            let upstream = probed.summary.upstream.as_deref();
            checked.fingerprint = Some(if upstream == hint.as_deref() { before } else { Fingerprint::read(&repo, upstream) });
            checked.state = Some(State::Ready(probed.summary));
        }
        Err(error) => {
            checked.processes += 1;
            checked.state = Some(State::Failed(error));
        }
    }
    checked.repo = Some(repo);
    checked
}

#[derive(Default)]
pub(crate) struct Cache {
    records: HashMap<PathBuf, Record>,
    queue: VecDeque<PathBuf>,
    limiter: Limiter,
    showing: u64,
    turns: u64,
    processes: u64,
}

impl Cache {
    pub(crate) fn record(&self, path: &Path) -> Option<&Record> {
        self.records.get(path)
    }

    pub(crate) fn limiter(&self) -> &Limiter {
        &self.limiter
    }

    pub(crate) fn processes(&self) -> u64 {
        self.processes
    }

    pub(crate) fn pending(&self) -> usize {
        self.queue.len() + self.limiter.running
    }

    fn show(&mut self) {
        self.showing += 1;
    }

    fn want(&mut self, paths: impl IntoIterator<Item = PathBuf>, first: bool) {
        let showing = self.showing;
        let mut front = Vec::new();
        for path in paths {
            let record = self.records.entry(path.clone()).or_default();
            if record.flying || record.seen == Some(showing) {
                continue;
            }
            if first {
                record.queued = true;
                front.push(path);
            } else if !record.queued {
                record.queued = true;
                self.queue.push_back(path);
            }
        }
        if front.is_empty() {
            return;
        }
        let moved: HashSet<&PathBuf> = front.iter().collect();
        self.queue.retain(|path| !moved.contains(path));
        for path in front.into_iter().rev() {
            self.queue.push_front(path);
        }
    }

    fn refresh(&mut self, path: &Path) {
        let Some(record) = self.records.get_mut(path) else { return };
        if record.flying {
            record.again = true;
        } else {
            record.seen = None;
        }
    }

    fn next(&mut self) -> Option<(PathBuf, Known)> {
        if self.queue.is_empty() || !self.limiter.take() {
            return None;
        }
        let path = self.queue.pop_front()?;
        self.turns += 1;
        let record = self.records.entry(path.clone()).or_default();
        record.queued = false;
        record.flying = true;
        record.turn = self.turns;
        let known = Known {
            repo: record.repo.clone(),
            fingerprint: record.fingerprint.clone(),
            summary: record.summary().cloned(),
            probed: record.probed,
        };
        Some((path, known))
    }

    fn land(&mut self, path: &Path, checked: Checked, now: Instant) {
        self.limiter.give();
        self.processes += checked.processes as u64;
        let showing = self.showing;
        let Some(record) = self.records.get_mut(path) else { return };
        record.flying = false;
        record.seen = Some(showing);
        record.checks += 1;
        record.repo = checked.repo;
        record.fingerprint = checked.fingerprint;
        record.fetched = checked.fetched;
        if let Some(state) = checked.state {
            record.state = Some(state);
        }
        if checked.probed {
            record.probed = Some(now);
            record.probes += 1;
            record.took = checked.took;
        }
        if std::mem::take(&mut record.again) {
            record.seen = None;
            record.queued = true;
            self.queue.push_front(path.to_owned());
        }
    }

    fn clear(&mut self) {
        for path in self.queue.drain(..) {
            if let Some(record) = self.records.get_mut(&path) {
                record.queued = false;
            }
        }
    }
}

#[derive(Default)]
pub(crate) struct Overview {
    cache: Cache,
    viewers: Vec<Weak<()>>,
}

struct Shared(Entity<Overview>);

impl Global for Shared {}

pub(crate) fn model(cx: &mut App) -> Entity<Overview> {
    if let Some(shared) = cx.try_global::<Shared>() {
        return shared.0.clone();
    }
    let model = cx.new(|_| Overview::default());
    cx.set_global(Shared(model.clone()));
    model
}

pub(crate) fn shared(cx: &App) -> Option<Entity<Overview>> {
    cx.try_global::<Shared>().map(|shared| shared.0.clone())
}

pub(crate) struct Viewer {
    _alive: Rc<()>,
    _watching: Subscription,
}

pub(crate) fn view<T: 'static>(cx: &mut Context<T>) -> Viewer {
    let model = model(cx);
    let alive = Rc::new(());
    model.update(cx, |overview, _| {
        overview.viewers.push(Rc::downgrade(&alive));
        overview.cache.show();
    });
    let watching = cx.observe(&model, |_, _, cx| cx.notify());
    Viewer { _alive: alive, _watching: watching }
}

pub(crate) fn want(paths: Vec<PathBuf>, first: bool, cx: &mut App) {
    if paths.is_empty() {
        return;
    }
    model(cx).update(cx, |overview, cx| {
        overview.cache.want(paths, first);
        overview.pump(cx);
    });
}

pub(crate) fn refresh(path: &Path, cx: &mut App) {
    let Some(model) = shared(cx) else { return };
    model.update(cx, |overview, cx| {
        overview.cache.refresh(path);
        overview.cache.want([path.to_owned()], true);
        overview.pump(cx);
    });
}

impl Overview {
    pub(crate) fn cache(&self) -> &Cache {
        &self.cache
    }

    fn pump(&mut self, cx: &mut Context<Self>) {
        self.viewers.retain(|viewer| viewer.strong_count() > 0);
        if self.viewers.is_empty() {
            self.cache.clear();
            return;
        }
        while let Some((path, known)) = self.cache.next() {
            let looked = path.clone();
            let task = cx
                .background_executor()
                .spawn(async move { check(&looked, known, Instant::now(), crate::repos::opened) });
            cx.spawn(async move |overview, cx| {
                let checked = task.await;
                let _ = overview.update(cx, |overview, cx| {
                    overview.cache.land(&path, checked, Instant::now());
                    overview.pump(cx);
                    cx.notify();
                });
            })
            .detach();
        }
    }
}

impl Operation {
    pub(crate) fn title(&self) -> String {
        let step = self.step.map(|(at, of)| format!(" {at} of {of}")).unwrap_or_default();
        match self.kind {
            Kind::Rebase => format!("Rebasing{step}"),
            Kind::Patches => format!("Applying patches{step}"),
            Kind::Merge => "Merging".to_owned(),
            Kind::CherryPick => "Cherry-picking".to_owned(),
            Kind::Revert => "Reverting".to_owned(),
            Kind::Bisect => "Bisecting".to_owned(),
            Kind::Applied => "Conflicted".to_owned(),
        }
    }

    pub(crate) fn sentence(&self) -> String {
        let step = self.step.map(|(at, of)| format!(", stopped at step {at} of {of}")).unwrap_or_default();
        match (self.kind, &self.branch) {
            (Kind::Rebase, Some(branch)) => format!("Rebasing {branch}{step}"),
            (Kind::Applied, _) => "A stash or patch left conflicted files".to_owned(),
            (kind, _) => format!("A {} is in progress{step}", kind.noun()),
        }
    }
}

impl Summary {
    pub(crate) fn branch(&self) -> String {
        match (&self.place, &self.operation) {
            (Place::Detached(_), Some(Operation { branch: Some(branch), .. })) => branch.clone(),
            (Place::Branch(name), _) => name.clone(),
            (Place::Unborn(name), _) => format!("{name}, no commits yet"),
            (Place::Detached(Some(tag)), _) => format!("Detached at {tag}"),
            (Place::Detached(None), _) => match self.head.as_deref().and_then(|oid| oid.get(..8)) {
                Some(short) => format!("Detached at {short}"),
                None => "Detached HEAD".to_owned(),
            },
        }
    }

    pub(crate) fn sync(&self) -> Option<String> {
        self.upstream.as_ref()?;
        match self.sync {
            None => Some("Upstream gone".to_owned()),
            Some((0, 0)) => None,
            Some((ahead, 0)) => Some(format!("↑{ahead}")),
            Some((0, behind)) => Some(format!("↓{behind}")),
            Some((ahead, behind)) => Some(format!("↑{ahead} ↓{behind}")),
        }
    }

    pub(crate) fn tracking(&self) -> String {
        let (ahead, behind) = self.sync.unwrap_or_default();
        crate::tracking::sentence(self.upstream.as_deref(), self.sync.is_none(), ahead, behind)
    }

    pub(crate) fn changed(&self) -> String {
        let changes = &self.changes;
        match (changes.conflicted, changes.paths) {
            (0, 0) => "Clean".to_owned(),
            (0, paths) => format!("{paths} changed"),
            (1, _) => "1 conflict".to_owned(),
            (conflicts, _) => format!("{conflicts} conflicts"),
        }
    }

    pub(crate) fn changes(&self) -> String {
        let changes = &self.changes;
        let parts: Vec<String> = [
            (changes.conflicted, "conflicted"),
            (changes.staged, "staged"),
            (changes.unstaged, "unstaged"),
            (changes.untracked, "untracked"),
        ]
        .into_iter()
        .filter(|(count, _)| *count > 0)
        .map(|(count, what)| format!("{count} {what}"))
        .collect();
        let mut said = match parts.as_slice() {
            [] => return "No uncommitted changes".to_owned(),
            [one] => one.clone(),
            [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
        };
        if changes.untracked > 0 {
            said.push_str(". A new folder counts once");
        }
        said
    }

    pub(crate) fn stashed(&self) -> Option<String> {
        match self.stashes {
            0 => None,
            1 => Some("1 stash".to_owned()),
            count => Some(format!("{count} stashes")),
        }
    }

    pub(crate) fn last_commit(&self, now: i64) -> Option<String> {
        let commit = self.commits.first()?;
        let when = crate::view::when(commit.time, &crate::view::date_of(commit.time), now);
        Some(format!("Last commit: {} · {} · {when}", commit.subject, commit.author))
    }

    pub(crate) fn detail(&self, now: i64) -> Vec<String> {
        let mut lines = Vec::new();
        if let Some(operation) = &self.operation {
            lines.push(operation.sentence());
        }
        if !matches!(self.place, Place::Detached(_)) || self.upstream.is_some() {
            lines.push(self.tracking());
        }
        lines.push(self.changes());
        lines.extend(self.stashed());
        lines.extend(self.last_commit(now));
        lines
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::repository::tests::Fixture;
    use probe::Changes;

    fn summary() -> Summary {
        Summary {
            head: Some("1234567890abcdef1234567890abcdef12345678".into()),
            place: Place::Branch("main".into()),
            upstream: Some("origin/main".into()),
            sync: Some((0, 0)),
            stashes: 0,
            changes: Changes::default(),
            operation: None,
            commits: Vec::new(),
        }
    }

    fn paths(names: &[&str]) -> Vec<PathBuf> {
        names.iter().map(PathBuf::from).collect()
    }

    fn started(cache: &mut Cache) -> Vec<PathBuf> {
        std::iter::from_fn(|| cache.next().map(|(path, _)| path)).collect()
    }

    #[test]
    fn visible_rows_go_first_and_no_more_than_three_run_at_once() {
        let mut cache = Cache::default();
        cache.show();
        let all = paths(&["/a", "/b", "/c", "/d", "/e", "/f", "/g"]);
        cache.want(all.clone(), false);
        cache.want(paths(&["/e", "/f"]), true);
        assert_eq!(cache.pending(), 7);
        assert_eq!(started(&mut cache), paths(&["/e", "/f", "/a"]));
        assert_eq!((cache.limiter().running(), cache.limiter().peak()), (LIMIT, LIMIT));
        cache.want(all.clone(), true);
        assert_eq!(started(&mut cache), Vec::<PathBuf>::new());
        cache.land(Path::new("/f"), Checked::default(), Instant::now());
        cache.want(all.clone(), false);
        assert_eq!(started(&mut cache), paths(&["/b"]));
        cache.want(paths(&["/g"]), true);
        cache.land(Path::new("/e"), Checked::default(), Instant::now());
        assert_eq!(started(&mut cache), paths(&["/g"]));
        assert!(cache.limiter().peak() <= LIMIT);
        cache.clear();
        cache.land(Path::new("/a"), Checked::default(), Instant::now());
        assert_eq!(started(&mut cache), Vec::<PathBuf>::new());
        assert_eq!(cache.pending(), 2);
    }

    #[test]
    fn a_checked_row_waits_for_the_next_showing_unless_it_is_refreshed() {
        let mut cache = Cache::default();
        cache.show();
        cache.want(paths(&["/a"]), false);
        let (path, _) = cache.next().unwrap();
        cache.refresh(&path);
        cache.land(&path, Checked { state: Some(State::Missing), processes: 2, ..Checked::default() }, Instant::now());
        assert_eq!(cache.processes(), 2);
        assert_eq!(cache.record(&path).and_then(|record| record.state.clone()), Some(State::Missing));
        assert_eq!(started(&mut cache), paths(&["/a"]));
        cache.land(&path, Checked::default(), Instant::now());
        cache.want(paths(&["/a"]), true);
        cache.want(paths(&["/a"]), false);
        assert_eq!(started(&mut cache), Vec::<PathBuf>::new());
        cache.show();
        cache.want(paths(&["/a"]), false);
        assert_eq!(started(&mut cache), paths(&["/a"]));
        cache.land(&path, Checked::default(), Instant::now());
        cache.refresh(&path);
        cache.want(paths(&["/a"]), true);
        assert_eq!(started(&mut cache), paths(&["/a"]));
        assert_eq!(cache.record(&path).and_then(|record| record.state.clone()), Some(State::Missing));
    }

    fn known(record: Option<&Record>) -> Known {
        Known {
            repo: record.and_then(|record| record.repo.clone()),
            fingerprint: record.and_then(|record| record.fingerprint.clone()),
            summary: record.and_then(Record::summary).cloned(),
            probed: record.and_then(|record| record.probed),
        }
    }

    fn checked_now(f: &Fixture, record: &mut Record, at: Instant) -> usize {
        let checked = check(&f.dir, known(Some(record)), at, |_| Ok(f.repo.clone()));
        let processes = checked.processes;
        let mut cache = Cache::default();
        cache.records.insert(f.dir.clone(), std::mem::take(record));
        cache.land(&f.dir, checked, at);
        *record = cache.records.remove(&f.dir).unwrap();
        processes
    }

    #[test]
    fn an_unchanged_repository_starts_no_process_until_it_changes_or_grows_old() {
        let f = Fixture::new();
        f.git(&["commit", "--allow-empty", "-qm", "Start"]);
        let mut record = Record::default();
        let now = Instant::now();
        assert_eq!(checked_now(&f, &mut record, now), 3);
        assert_eq!(record.probes, 1);
        assert_eq!(record.summary().map(Summary::branch).as_deref(), Some("main"));
        assert_eq!(checked_now(&f, &mut record, now), 0);
        assert_eq!(checked_now(&f, &mut record, now), 0);
        assert_eq!(record.probes, 1);
        fs::write(f.dir.join("draft.txt"), "draft\n").unwrap();
        f.git(&["add", "draft.txt"]);
        assert_eq!(checked_now(&f, &mut record, now), 1);
        assert_eq!(record.summary().map(|summary| summary.changes.staged), Some(1));
        f.git(&["commit", "-qm", "Draft"]);
        assert_eq!(checked_now(&f, &mut record, now), 2);
        assert_eq!(record.summary().and_then(|summary| summary.commits.first()).map(|commit| commit.subject.as_str()), Some("Draft"));
        assert_eq!(checked_now(&f, &mut record, now + STALE), 1);
        assert_eq!(record.probes, 4);
        let other = Fixture::new();
        let elsewhere = check(&other.dir, known(Some(&record)), now, |_| Err("Not a repository".into()));
        assert_eq!((elsewhere.processes, elsewhere.state), (1, Some(State::Unopenable("Not a repository".into()))));
        let gone = check(&f.dir.join("gone"), known(Some(&record)), now, |_| unreachable!());
        assert_eq!((gone.processes, gone.state), (0, Some(State::Missing)));
    }

    #[test]
    fn the_row_texts_name_the_branch_sync_changes_and_operation() {
        let mut shown = summary();
        assert_eq!((shown.branch(), shown.sync(), shown.changed()), ("main".to_owned(), None, "Clean".to_owned()));
        assert_eq!(shown.tracking(), "Tracks origin/main, and matches it");
        shown.sync = Some((2, 0));
        assert_eq!(shown.sync().as_deref(), Some("↑2"));
        shown.sync = Some((1, 3));
        assert_eq!(shown.sync().as_deref(), Some("↑1 ↓3"));
        assert_eq!(shown.tracking(), "Tracks origin/main. 1 commit ahead and 3 commits behind");
        shown.sync = None;
        assert_eq!(shown.sync().as_deref(), Some("Upstream gone"));
        shown.upstream = None;
        assert_eq!((shown.sync(), shown.tracking()), (None, "Tracks no remote branch".to_owned()));
        shown.changes = Changes { staged: 1, unstaged: 2, untracked: 1, conflicted: 0, paths: 4 };
        assert_eq!(shown.changed(), "4 changed");
        assert_eq!(shown.changes(), "1 staged, 2 unstaged and 1 untracked. A new folder counts once");
        shown.changes.conflicted = 2;
        assert_eq!(shown.changed(), "2 conflicts");
        shown.place = Place::Detached(None);
        assert_eq!(shown.branch(), "Detached at 12345678");
        shown.place = Place::Detached(Some("v2.3.0".into()));
        assert_eq!(shown.branch(), "Detached at v2.3.0");
        shown.place = Place::Unborn("main".into());
        assert_eq!(shown.branch(), "main, no commits yet");
        shown.place = Place::Detached(None);
        shown.operation = Some(Operation { kind: Kind::Rebase, branch: Some("fix/token-expiry".into()), step: Some((2, 5)) });
        assert_eq!(shown.branch(), "fix/token-expiry");
        let operation = shown.operation.clone().unwrap();
        assert_eq!(operation.title(), "Rebasing 2 of 5");
        assert_eq!(operation.sentence(), "Rebasing fix/token-expiry, stopped at step 2 of 5");
        let merge = Operation { kind: Kind::Merge, branch: None, step: None };
        assert_eq!((merge.title(), merge.sentence()), ("Merging".to_owned(), "A merge is in progress".to_owned()));
        shown.stashes = 2;
        shown.commits = vec![probe::Recent { oid: "1".into(), author: "Cedar".into(), time: 1_000, subject: "Plant".into() }];
        let detail = shown.detail(1_030);
        assert_eq!(detail.first().map(String::as_str), Some("Rebasing fix/token-expiry, stopped at step 2 of 5"));
        assert!(detail.contains(&"2 stashes".to_owned()), "{detail:?}");
        assert_eq!(detail.last().map(String::as_str), Some("Last commit: Plant · Cedar · now"));
    }
}
