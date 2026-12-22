#[cfg(any(target_os = "macos", test))]
mod dock;
pub(crate) mod fetch;
pub(crate) mod foreground;
pub(crate) mod hosted;
pub(crate) mod fingerprint;
pub(crate) mod notifications;
pub(crate) mod pace;
pub(crate) mod probe;
pub(crate) mod rank;
pub(crate) mod watcher;

use crate::{operation::Kind, repository::Repository};
use fingerprint::Fingerprint;
use gpui::{App, AppContext, Context, Entity, Global, Subscription, Task, WeakEntity};
pub(crate) use pace::{Index, Pace};
use pace::{Health, TREE};
pub(crate) use probe::{Operation, Place, Summary};
pub(crate) use rank::{Attention, Condition, Section, Verdict};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    fs,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant, SystemTime},
};
pub(crate) use watcher::Traffic;
use watcher::{ASKED, Stir, Watching};

pub(crate) const LIMIT: usize = 3;
pub(crate) const IDLE_LIMIT: usize = 1;
pub(crate) const LIVE: usize = 60;
pub(crate) const DEADLINE: Duration = Duration::from_secs(15);
const MENDING: Duration = Duration::from_secs(60);
const GRACE: Duration = Duration::from_secs(2);
const REWATCH: Duration = Duration::from_millis(100);
pub(crate) const HOLD: Duration = Duration::from_millis(300);

const CHECK: u8 = 1;
const ASK: u8 = 2;
const REFRESH: u8 = 4;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum State {
    Missing,
    Unopenable(String),
    Failed(String),
    Unanswered,
    Ready(Summary),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Urgency {
    User,
    Question,
    Visible,
    Rest,
}

#[derive(Default)]
pub(crate) struct Record {
    pub(crate) state: Option<State>,
    pub(crate) fetched: Option<i64>,
    pub(crate) took: Option<Duration>,
    pub(crate) probes: u32,
    pub(crate) checks: u32,
    pub(crate) counts: u32,
    pub(crate) questions: u32,
    pub(crate) failures: u32,
    pub(crate) turn: u64,
    pub(crate) live: bool,
    pub(crate) health: Health,
    pub(crate) activity: Option<i64>,
    pub(crate) attention: Attention,
    pub(crate) fetch: Option<Arc<fetch::Fetched>>,
    pub(crate) fetching: bool,
    slow_count: bool,
    hosting: Option<Box<hosted::Observation>>,
    repo: Option<Repository>,
    fingerprint: Option<Fingerprint>,
    pointing: Option<u64>,
    probed: Option<Instant>,
    checked: Option<Instant>,
    seen: Option<u64>,
    pub(crate) listed: bool,
    library: bool,
    work: u8,
    probe: bool,
    urgent: bool,
    queued: Option<(Urgency, u64)>,
    flying: Option<Instant>,
    pondering: bool,
    stuck: bool,
    dirty: u8,
    first: Option<Instant>,
    last: Option<Instant>,
    started: Option<Instant>,
    check_superseded: bool,
    stirred: Option<Instant>,
    asking: Vec<PathBuf>,
    asked: Option<Instant>,
    lapsed: Option<Instant>,
    deferred: Option<Instant>,
}

impl Record {
    pub(crate) fn probed(&self) -> Option<Instant> {
        self.probed
    }

    pub(crate) fn repository(&self) -> Option<&Repository> {
        self.repo.as_ref()
    }

    pub(crate) fn network_volume(&self) -> bool {
        self.repo.as_ref().is_some_and(Repository::network_volume)
    }

    pub(crate) fn offer_commit_graph(&self) -> bool {
        self.slow_count && self.summary().is_some_and(|summary| summary.operation.is_none())
    }

    pub(crate) fn summary(&self) -> Option<&Summary> {
        match &self.state {
            Some(State::Ready(summary)) => Some(summary),
            _ => None,
        }
    }

    pub(crate) fn hosted(&self) -> Option<&hosted::Observation> {
        let observed = self.hosting.as_deref()?;
        let summary = self.summary()?;
        (hosting_branch(summary) == observed.branch.as_deref() && summary.upstream == observed.upstream).then_some(observed)
    }

    pub(crate) fn verdict(&self, path: &Path, missing: bool, now: i64) -> Option<Verdict> {
        let ordinary = rank::judge(path, self.state.as_ref(), missing, self.fetch.as_deref(), now);
        rank::checks(ordinary, self.hosted(), now)
    }

    fn confirming(&self, pace: &Pace) -> Option<Instant> {
        if self.work & CHECK != 0 || !matches!(self.state, Some(State::Ready(_) | State::Missing | State::Unopenable(_))) {
            return None;
        }
        self.attention.pending(pace.confirm)
    }

    pub(crate) fn slow(&self) -> Option<&'static str> {
        match self.health.index {
            Index::Untracked => Some("Status is slow here: untracked files are counted every 10 minutes"),
            Index::Trial => Some("Status is slow here: checking whether counting untracked files is the cost"),
            Index::Stale => Some("Status is slow here: the index looks stale and is refreshed once the repository is quiet and no tab has it open"),
            Index::Refreshed => Some("Status was slow here: the index was just refreshed, and the next check shows whether that helped"),
            Index::Normal => None,
        }
    }

    fn wake(&mut self, now: Instant, pace: &Pace) {
        if self.lapsed.take().is_some_and(|at| now.saturating_duration_since(at) >= pace.lapse) {
            self.probe = true;
        }
    }

    fn questioning(&self) -> bool {
        !self.asking.is_empty() || self.work & ASK != 0 || self.pondering
    }

    fn answering(&self) -> bool {
        self.failures == 0 && self.summary().is_some()
    }

    pub(crate) fn notes(&self, now: Instant, pace: &Pace) -> Vec<String> {
        let mut notes = Vec::new();
        if self.network_volume() {
            notes.push("Network volume: checked periodically because changes from another computer may not send file events.".to_owned());
        } else if self.listed && !self.live && self.library {
            notes.push("Not watched live: the Library is checked each time it is shown. Add it to a collection to watch it live.".to_owned());
        } else if self.listed && !self.live {
            notes.push(format!(
                "Not watched live: only {LIVE} repositories in collections are. Checked each time it is shown, and every {} minutes.",
                pace.unwatched.as_secs() / 60
            ));
        }
        if self.health.index == Index::Untracked {
            let minutes = self.health.counted.map_or(0, |at| now.saturating_duration_since(at).as_secs() / 60);
            let ago = match minutes {
                0 => "under a minute ago".to_owned(),
                1 => "1 minute ago".to_owned(),
                minutes => format!("{minutes} minutes ago"),
            };
            notes.push(format!(
                "Finding untracked files is slow here, so they are counted every {} minutes; last counted {ago}.",
                pace.untracked.as_secs() / 60
            ));
        }
        if let Some(took) = self.health.last.filter(|took| *took >= Duration::from_secs(1)) {
            notes.push(format!("Checking its status takes {:.1} s.", took.as_secs_f64()));
        }
        notes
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
    fn free(&self) -> bool {
        self.running < self.cap
    }

    fn take(&mut self) {
        self.running += 1;
        self.peak = self.peak.max(self.running);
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

    pub(crate) fn cap(&self) -> usize {
        self.cap
    }
}

struct Known {
    repo: Option<Repository>,
    fingerprint: Option<Fingerprint>,
    summary: Option<Summary>,
    pointing: Option<u64>,
    probe: bool,
    untracked: bool,
    failed: bool,
    slow_count: bool,
}

#[derive(Default)]
struct Checked {
    state: Option<State>,
    repo: Option<Repository>,
    fingerprint: Option<Fingerprint>,
    fetched: Option<i64>,
    filled: Option<i64>,
    took: Option<Duration>,
    processes: usize,
    probed: bool,
    untracked: bool,
    pointing: Option<u64>,
    entries: Option<u32>,
    activity: Option<i64>,
    slow_count: Option<bool>,
}

enum Work {
    Check(Known),
    Ask(Repository, Vec<PathBuf>),
    Refresh(Repository),
}

struct Job {
    path: PathBuf,
    work: Work,
    deadline: Instant,
}

fn patience(record: &Record, pace: &Pace, active: bool) -> Duration {
    if record.failures > 0 { pace::retry(record.failures) } else { pace.stale(active, record.live) }
}

fn same_repository(path: &Path, repo: &Repository) -> bool {
    let identity = |path: &Path| fs::metadata(path).ok().map(|meta| (meta.dev(), meta.ino()));
    let [root, git_dir, common_dir] = repo.opened_identity();
    identity(path) == Some(root) && identity(repo.git_dir()) == Some(git_dir) && identity(repo.common_dir()) == Some(common_dir)
}

fn check(path: &Path, known: Known, deadline: Instant, open: impl FnOnce(&Path) -> Result<Repository, String>) -> Checked {
    let mut checked = Checked::default();
    if !path.is_dir() {
        checked.state = Some(State::Missing);
        return checked;
    }
    let late = || Instant::now() >= deadline;
    let repo = match known.repo.filter(|repo| same_repository(path, repo)) {
        Some(repo) => repo,
        None => {
            checked.processes += 1;
            match open(path) {
                Ok(repo) => repo,
                Err(error) => {
                    checked.state = Some(if late() { State::Unanswered } else { State::Unopenable(error) });
                    return checked;
                }
            }
        }
    };
    let hint = match &known.summary {
        Some(summary) => summary.upstream.clone(),
        None => fingerprint::upstream_of(&repo),
    };
    let before = Fingerprint::read(&repo, hint.as_deref());
    checked.fetched = crate::autofetch::fetched_at(&repo);
    checked.filled = fetch::filled(&repo);
    checked.activity = before.activity();
    if known.slow_count && crate::maintenance::has_commit_graph(&repo) {
        checked.slow_count = Some(false);
    }
    let seen = known.fingerprint.as_ref();
    if !known.probe && (known.summary.is_some() || known.failed) && seen == Some(&before) {
        checked.fingerprint = Some(before);
        checked.repo = Some(repo);
        return checked;
    }
    checked.probed = true;
    let ask = probe::Ask {
        untracked: known.untracked,
        count: known.pointing != Some(before.pointing()),
        name: seen.is_none_or(|seen| seen.pointing() != before.pointing()),
    };
    match probe::run(&repo, known.summary.as_ref(), ask, deadline) {
        Ok(probed) => {
            checked.processes += probed.processes;
            checked.took = Some(probed.took);
            checked.slow_count = probed.slow_count.or(checked.slow_count);
            checked.untracked = known.untracked;
            checked.entries = probe::entries(&repo);
            let upstream = probed.summary.upstream.as_deref();
            let fingerprint = if upstream == hint.as_deref() { before } else { before.tracking(&repo, upstream) };
            if probed.counted {
                checked.pointing = Some(fingerprint.pointing());
            }
            checked.fingerprint = Some(fingerprint);
            checked.state = Some(State::Ready(probed.summary));
        }
        Err(error) => {
            checked.processes += 1;
            checked.fingerprint = Some(before);
            checked.state = Some(if late() { State::Unanswered } else { State::Failed(error) });
        }
    }
    checked.repo = Some(repo);
    checked
}

#[derive(Default)]
pub(crate) struct Cache {
    records: HashMap<PathBuf, Box<Record>>,
    members: Vec<PathBuf>,
    live: usize,
    boundary: usize,
    visible: HashSet<PathBuf>,
    glancing: HashSet<PathBuf>,
    queue: BTreeSet<(Urgency, u64, PathBuf)>,
    limiter: Limiter,
    running: bool,
    showing: u64,
    listed: u64,
    seq: u64,
    turns: u64,
    processes: u64,
    swept: Option<Instant>,
    foreground: Option<PathBuf>,
    recheck_foreground: Option<Instant>,
    pub(crate) lane: fetch::Lane,
    hosting: hosted::Lane,
}

impl Cache {
    pub(crate) fn record(&self, path: &Path) -> Option<&Record> {
        self.records.get(path).map(Box::as_ref)
    }

    pub(crate) fn feature_hosting(&self, path: &Path, name: &str) -> Option<&hosted::Observation> {
        self.record(path).filter(|record| record.listed && !record.library)?;
        self.hosting.feature_hosting(path, name)
    }

    pub(crate) fn limiter(&self) -> &Limiter {
        &self.limiter
    }

    pub(crate) fn listed_paths(&self) -> &[PathBuf] {
        &self.members
    }

    pub(crate) fn processes(&self) -> u64 {
        self.processes
    }

    pub(crate) fn pending(&self) -> usize {
        self.queue.len() + self.limiter.running
    }

    pub(crate) fn running(&self) -> bool {
        self.running
    }

    pub(crate) fn settled(&self) -> bool {
        self.queue.is_empty()
            && self.limiter.running == 0
            && self.records.values().all(|record| record.dirty == 0 && record.asking.is_empty() && !record.pondering && record.flying.is_none())
    }

    fn show(&mut self, now: Instant, pace: &Pace) {
        self.running = true;
        self.showing += 1;
        self.swept = Some(now);
        for record in self.records.values_mut().filter(|record| record.listed) {
            record.wake(now, pace);
        }
    }

    fn stop(&mut self, now: Instant) {
        self.running = false;
        self.foreground = None;
        self.recheck_foreground = None;
        self.hosting.stop();
        self.queue.clear();
        self.visible.clear();
        self.glancing.clear();
        for record in self.records.values_mut() {
            record.attention.unview();
            record.hosting = None;
            record.queued = None;
            record.work = 0;
            record.urgent = false;
            record.dirty = 0;
            record.first = None;
            record.last = None;
            record.asking.clear();
            record.asked = None;
            record.deferred = None;
            if record.live && record.repo.is_some() {
                record.lapsed = Some(now);
            }
        }
    }

    #[cfg(test)]
    fn members(&mut self, paths: Vec<PathBuf>, now: Instant, pace: &Pace) -> bool {
        let live = paths.len();
        self.list(paths, live, now, pace)
    }

    fn same_listing(&self, paths: &[PathBuf], live: usize) -> bool {
        paths == self.members && live == self.boundary && self.listed == self.showing
    }

    fn list(&mut self, paths: Vec<PathBuf>, live: usize, now: Instant, pace: &Pace) -> bool {
        if self.same_listing(&paths, live) {
            return false;
        }
        let limit = live.min(LIVE);
        let before: Vec<PathBuf> = self.members.iter().take(self.live).cloned().collect();
        let listed: HashSet<PathBuf> = self.members.iter().cloned().collect();
        let watched: HashSet<&PathBuf> = before.iter().collect();
        let staying: HashSet<&PathBuf> = paths.iter().take(limit).collect();
        let rewatch = staying != watched;
        let kept: HashSet<&PathBuf> = paths.iter().collect();
        let running = self.running;
        for path in self.members.iter().filter(|path| !kept.contains(path)) {
            if let Some(record) = self.records.get_mut(path) {
                if let Some((urgency, seq)) = record.queued.take() {
                    self.queue.remove(&(urgency, seq, path.clone()));
                }
                record.work = 0;
                record.urgent = false;
                record.dirty = 0;
                record.first = None;
                record.last = None;
                record.asking.clear();
                record.asked = None;
            }
        }
        for path in &self.members {
            if let Some(record) = self.records.get_mut(path) {
                if running && record.live && record.repo.is_some() && !staying.contains(path) {
                    record.lapsed.get_or_insert(now);
                }
                record.listed = false;
                if !kept.contains(path) {
                    record.hosting = None;
                    self.hosting.remove_feature(path);
                }
                record.live = false;
                record.library = false;
            }
        }
        for (at, path) in paths.iter().enumerate() {
            let record = self.records.entry(path.clone()).or_default();
            record.listed = true;
            record.live = at < limit;
            record.library = at >= live;
            if record.library {
                self.hosting.remove_feature(path);
            }
            if running && record.live && !watched.contains(path) {
                record.wake(now, pace);
            }
        }
        self.members = paths;
        self.live = limit;
        self.boundary = live;
        self.listed = self.showing;
        let showing = self.showing;
        let unseen: Vec<PathBuf> = self
            .members
            .iter()
            .filter(|path| !listed.contains(*path) || self.records.get(*path).is_some_and(|record| record.seen != Some(showing)))
            .cloned()
            .collect();
        for path in unseen {
            self.want(&path, CHECK);
        }
        rewatch
    }

    fn glance(&mut self, paths: &[PathBuf], now: Instant, pace: &Pace) {
        self.glancing.clear();
        for path in paths {
            if !self.records.get(path).is_some_and(|record| record.listed && !record.live) {
                continue;
            }
            self.glancing.insert(path.clone());
            self.want(path, CHECK);
        }
        let shown: Vec<PathBuf> = self.visible.iter().cloned().collect();
        self.glanced(&shown, now, pace);
    }

    fn glanced(&mut self, paths: &[PathBuf], now: Instant, pace: &Pace) {
        for path in paths {
            if !self.glancing.remove(path) {
                continue;
            }
            let Some(record) = self.records.get_mut(path).filter(|record| record.listed && !record.live) else { continue };
            if record.probed.is_none_or(|at| now.saturating_duration_since(at) >= pace.lapse) {
                record.probe = true;
                self.want(path, CHECK);
            }
        }
    }

    fn viewing(&mut self, paths: &[PathBuf], now: Instant, active: bool) {
        if !active {
            for record in self.records.values_mut() {
                record.attention.unview();
            }
            return;
        }
        for path in paths {
            if let Some(record) = self.records.get_mut(path) {
                record.attention.view(now);
            }
        }
    }

    fn visible(&mut self, paths: Vec<PathBuf>) {
        self.visible = paths.iter().cloned().collect();
        for path in paths {
            let showing = self.showing;
            let Some(record) = self.records.get(&path) else { continue };
            if record.queued.is_some_and(|(urgency, _)| urgency == Urgency::Rest) {
                self.enqueue(&path);
            } else if record.seen != Some(showing) && record.queued.is_none() {
                self.want(&path, CHECK);
            }
        }
    }

    fn force(&mut self, paths: Vec<PathBuf>) {
        for path in paths {
            let record = self.records.entry(path.clone()).or_default();
            record.probe = true;
            record.urgent = true;
            self.want(&path, CHECK);
        }
    }

    fn refresh(&mut self, path: &Path) {
        let Some(record) = self.records.get_mut(path) else { return };
        record.urgent = true;
        self.want(path, CHECK);
    }

    fn set_foreground(&mut self, path: Option<&Path>) {
        let path = path.filter(|path| self.running && self.records.get(*path).is_some_and(|record| record.listed));
        if path == self.foreground.as_deref() {
            return;
        }
        let previous = std::mem::replace(&mut self.foreground, path.map(Path::to_owned));
        self.recheck_foreground = None;
        if let Some(previous) = previous
            && let Some(record) = self.records.get_mut(&previous).filter(|record| record.listed)
        {
            record.probe |= record.dirty != 0 || record.summary().is_none();
            self.want(&previous, CHECK);
        }
        if let Some(path) = path
            && let Some(record) = self.records.get_mut(path)
        {
            record.work &= ASK;
            record.urgent = false;
            record.deferred = None;
            if let Some((urgency, seq)) = record.queued.take() {
                self.queue.remove(&(urgency, seq, path.to_owned()));
            }
            self.enqueue(path);
        }
    }

    fn see_foreground(&mut self, active: bool) -> bool {
        if active && let Some(record) = self.foreground.as_ref().and_then(|path| self.records.get_mut(path))
            && record.listed && record.attention.unseen()
        {
            record.attention.look();
            return true;
        }
        false
    }

    fn want(&mut self, path: &Path, mut work: u8) {
        if self.foreground.as_deref() == Some(path) {
            work &= ASK;
        }
        if !self.running || work == 0 {
            return;
        }
        let Some(record) = self.records.get_mut(path) else { return };
        if record.stuck {
            return;
        }
        record.work |= work;
        if record.flying.is_none() {
            self.enqueue(path);
        }
    }

    fn urgency(&self, path: &Path, record: &Record) -> Urgency {
        if record.urgent {
            Urgency::User
        } else if record.work & ASK != 0 {
            Urgency::Question
        } else if self.visible.contains(path) {
            Urgency::Visible
        } else {
            Urgency::Rest
        }
    }

    fn enqueue(&mut self, path: &Path) {
        let Some(record) = self.records.get(path) else { return };
        if record.work == 0 || record.flying.is_some() {
            return;
        }
        let urgency = self.urgency(path, record);
        if record.queued.is_some_and(|(queued, _)| queued <= urgency) {
            return;
        }
        if let Some((queued, seq)) = record.queued {
            self.queue.remove(&(queued, seq, path.to_owned()));
        }
        self.seq += 1;
        self.queue.insert((urgency, self.seq, path.to_owned()));
        if let Some(record) = self.records.get_mut(path) {
            record.queued = Some((urgency, self.seq));
        }
    }

    fn next(&mut self, now: Instant, pace: &Pace) -> Option<Job> {
        if !self.running || !self.limiter.free() {
            return None;
        }
        let entry = self.queue.pop_first()?;
        let path = entry.2;
        let showing = self.showing;
        let record = self.records.get_mut(&path)?;
        record.queued = None;
        if self.foreground.as_deref() == Some(path.as_path()) {
            record.work &= ASK;
        }
        let work = if record.work & ASK != 0 && !record.asking.is_empty() {
            record.work &= !ASK;
            let repo = record.repo.clone();
            let count = record.asking.len().min(ASKED);
            let folders: Vec<PathBuf> = record.asking.drain(..count).collect();
            record.asked = (!record.asking.is_empty()).then_some(now);
            match repo {
                Some(repo) => {
                    record.pondering = true;
                    record.questions += 1;
                    Work::Ask(repo, folders)
                }
                None => {
                    record.dirty |= TREE;
                    record.first.get_or_insert(now);
                    record.last = Some(now);
                    self.enqueue(&path);
                    return self.next(now, pace);
                }
            }
        } else if record.work & REFRESH != 0 && record.repo.is_some() {
            record.work &= !REFRESH;
            let repo = record.repo.clone()?;
            let deadline = now + MENDING;
            record.flying = Some(deadline + GRACE);
            self.limiter.take();
            return Some(Job { path, work: Work::Refresh(repo), deadline });
        } else if record.work & CHECK != 0 {
            record.work &= !(CHECK | ASK | REFRESH);
            if record.seen != Some(showing) {
                self.turns += 1;
                record.turn = self.turns;
            }
            record.started = Some(now);
            record.check_superseded = false;
            let known = Known {
                repo: record.repo.clone(),
                fingerprint: record.fingerprint.clone(),
                summary: record.summary().cloned(),
                pointing: record.pointing,
                probe: std::mem::take(&mut record.probe) || record.health.trial(),
                untracked: record.health.untracked(now, pace) || (record.urgent && !record.health.trial()),
                failed: record.failures > 0,
                slow_count: record.slow_count,
            };
            record.urgent = false;
            Work::Check(known)
        } else {
            record.work = 0;
            return self.next(now, pace);
        };
        let deadline = now + DEADLINE;
        record.flying = Some(deadline + GRACE);
        self.limiter.take();
        Some(Job { path, work, deadline })
    }

    fn finish(&mut self, path: &Path, now: Instant) -> bool {
        let Some(record) = self.records.get_mut(path) else {
            self.limiter.give();
            return false;
        };
        if !std::mem::take(&mut record.stuck) {
            self.limiter.give();
        }
        record.flying = None;
        record.checked = Some(now);
        self.enqueue(path);
        true
    }

    fn land(&mut self, path: &Path, checked: Checked, now: Instant) {
        self.processes += checked.processes as u64;
        let outdated = self.records.get(path).is_some_and(|record| record.check_superseded);
        if !outdated {
            self.store_check(path, checked, now, true);
        }
        self.finish(path, now);
    }

    fn report(&mut self, repo: &Repository, observed: foreground::Observed, now: Instant) {
        let path = &repo.root;
        let Some(record) = self.records.get_mut(path).filter(|record| record.listed) else { return };
        record.checked = Some(now);
        record.probed = Some(now);
        record.failures = 0;
        record.probe = false;
        record.check_superseded |= record.flying.is_some() || record.stuck;
        if record.last.is_none_or(|last| last <= observed.started) {
            record.dirty = 0;
            record.first = None;
            record.last = None;
        }
        let checked = Checked {
            pointing: Some(observed.fingerprint.pointing()),
            state: Some(State::Ready(observed.summary)),
            repo: Some(repo.clone()),
            activity: observed.fingerprint.activity(),
            fingerprint: Some(observed.fingerprint),
            fetched: crate::autofetch::fetched_at(repo),
            filled: fetch::filled(repo),
            ..Checked::default()
        };
        self.store_check(path, checked, now, false);
    }

    fn store_check(&mut self, path: &Path, checked: Checked, now: Instant, counted: bool) {
        let showing = self.showing;
        if let Some(record) = self.records.get_mut(path) {
            record.seen = Some(showing);
            record.checks += u32::from(counted);
            record.slow_count = checked.slow_count.unwrap_or_else(|| {
                record.slow_count && checked.repo.is_some() && checked.state.as_ref().is_none_or(|state| match (record.summary(), state) {
                    (Some(before), State::Ready(after)) => before.head == after.head && before.upstream == after.upstream && before.sync == after.sync,
                    _ => false,
                })
            });
            record.repo = checked.repo;
            let refs_changed = record.fingerprint.as_ref().zip(checked.fingerprint.as_ref())
                .is_some_and(|(before, after)| !before.same_hosting_refs(after));
            record.fingerprint = checked.fingerprint;
            if record.hosting.as_ref().zip(record.repo.as_ref()).is_some_and(|(row, repo)| !row.matches_config(repo)) {
                record.hosting = None;
            }
            record.fetched = checked.fetched;
            record.activity = checked.activity.or(record.activity);
            let branch_before = record.summary().and_then(hosting_branch).map(str::to_owned);
            if let Some(state) = checked.state {
                if !matches!(state, State::Ready(_)) {
                    record.health.failed();
                }
                record.state = Some(state);
            }
            let wall = crate::view::now();
            if let Some(common) = record.repo.as_ref().map(|repo| repo.common_dir().to_owned()) {
                if let Some(mtime) = checked.filled {
                    if self.lane.entry(&common).outside(mtime, wall) {
                        self.lane.dirty = true;
                        self.lane.retry.remove(&common);
                    }
                }
                record.fetch = self.lane.history.get(&common).cloned();
            }
            if record.summary().and_then(hosting_branch).map(str::to_owned) != branch_before || refs_changed {
                self.hosting.earlier(now + hosted::AFTER_CHANGE);
            }
            let verdict = record.verdict(path, false, wall);
            record.attention.observe(verdict.as_ref(), now);
            let trial = record.health.trial();
            if checked.probed {
                record.probed = Some(now);
                record.probes += 1;
                record.failures = if record.summary().is_some() { 0 } else { record.failures.saturating_add(1) };
                record.took = checked.took;
                if checked.entries.is_some() {
                    record.health.entries = checked.entries;
                }
                if let Some(took) = checked.took {
                    record.health.landed(took, checked.untracked, now);
                }
            }
            if let Some(pointing) = checked.pointing {
                record.pointing = Some(pointing);
                record.counts += u32::from(counted);
            }
            if record.health.trial() && !trial && self.running {
                record.work |= CHECK;
            }
        }
    }

    fn learned(&mut self, path: &Path, stir: Stir, now: Instant) {
        if let Some(record) = self.records.get_mut(path) {
            record.pondering = false;
        }
        self.finish(path, now);
        self.stir(path, stir, now);
    }

    fn repaired(&mut self, path: &Path, ran: Result<bool, String>, processes: usize, now: Instant, pace: &Pace) {
        self.processes += processes as u64;
        if let Some(record) = self.records.get_mut(path) {
            match ran {
                Ok(false) => record.deferred = Some(now + pace.quiet),
                Ok(true) => {
                    record.health.refreshing(now);
                    record.probe = true;
                    if self.running {
                        record.work |= CHECK;
                    }
                }
                Err(_) => record.health.postponed(now),
            }
        }
        self.finish(path, now);
    }

    fn stir(&mut self, path: &Path, stir: Stir, now: Instant) {
        if !self.running {
            return;
        }
        let Some(record) = self.records.get_mut(path) else { return };
        if let Some(at) = stir.stirred {
            record.stirred = Some(record.stirred.map_or(at, |before| before.max(at)));
        }
        if stir.bits != 0 {
            record.dirty |= stir.bits;
            record.first.get_or_insert(now);
            record.last = Some(now);
        }
        if !stir.ask.is_empty() {
            for folder in stir.ask {
                if !record.asking.contains(&folder) {
                    record.asking.push(folder);
                }
            }
            record.asked.get_or_insert(now);
        }
    }

    fn sweep(&mut self, now: Instant) {
        self.swept = Some(now);
        let watched: Vec<PathBuf> =
            self.members.iter().filter(|path| self.records.get(*path).is_some_and(|record| record.live && record.repo.is_some())).cloned().collect();
        for path in watched {
            self.want(&path, CHECK);
        }
    }

    fn recheck(&mut self, paths: &[PathBuf]) {
        for path in paths {
            self.want(path, CHECK);
        }
    }

    fn places(&self) -> Vec<watcher::Place> {
        let mut places: Vec<watcher::Place> = self
            .members
            .iter()
            .take(self.live)
            .filter_map(|path| {
                let repo = self.records.get(path)?.repo.as_ref()?;
                if repo.network_volume() {
                    return None;
                }
                let mut git = vec![repo.git_dir().to_owned(), repo.common_dir().to_owned()];
                git.dedup();
                Some(watcher::Place { key: path.clone(), root: repo.root.clone(), git })
            })
            .collect();
        places.sort_by(|one, other| one.key.cmp(&other.key));
        places
    }

    fn foreground_check_due(&self, record: &Record, pace: &Pace, active: bool) -> Option<Instant> {
        let periodic = record.probed.filter(|_| record.network_volume()).map(|at| at + pace.sweep(active));
        let due = record.confirming(pace).into_iter().chain(periodic).min()?;
        Some(self.recheck_foreground.map_or(due, |retry| retry.max(due)))
    }

    fn due(&self, path: &Path, record: &Record, now: Instant, pace: &Pace, active: bool) -> Option<Instant> {
        if let Some(expires) = record.flying {
            return Some(expires);
        }
        if record.stuck {
            return None;
        }
        let status = record.health.status();
        let mut due: Vec<Instant> = Vec::new();
        if !record.asking.is_empty() && record.work & ASK == 0 {
            due.push(record.asked.unwrap_or(now) + pace::quiet(status, TREE, active));
        }
        due.extend(record.attention.seen_at(pace.glimpse));
        if self.foreground.as_deref() == Some(path) {
            due.extend(self.foreground_check_due(record, pace, active));
            return due.into_iter().min();
        }
        if let (Some(first), Some(last)) = (record.first, record.last)
            && record.dirty != 0
            && !record.questioning()
        {
            due.push(pace::due(first, last, record.started, status, record.dirty, active));
        }
        if record.work & CHECK == 0 {
            match (&record.repo, record.probed) {
                (Some(_), Some(at)) => due.push(at + patience(record, pace, active)),
                (None, _) => due.extend(record.checked.map(|at| at + pace.unwatched)),
                _ => {}
            }
            if record.answering() {
                due.extend(record.health.recount(pace));
            }
        }
        if record.work & REFRESH == 0
            && record.answering()
            && let Some(at) = record.health.repair(record.stirred.max(record.probed), pace, now)
        {
            due.push(record.deferred.map_or(at, |deferred| at.max(deferred)));
        }
        due.extend(record.confirming(pace));
        due.into_iter().min()
    }

    fn wake(&self, now: Instant, pace: &Pace, active: bool) -> Option<Instant> {
        if !self.running {
            return None;
        }
        let flying = self.records.values().filter_map(|record| record.flying);
        let members = self.members.iter().filter_map(|path| self.due(path, self.records.get(path)?, now, pace, active));
        let sweep = self.swept.map(|at| at + pace.sweep(active));
        flying.chain(members).chain(sweep).min()
    }

    fn tick(&mut self, now: Instant, pace: &Pace, active: bool, open: &[PathBuf]) {
        if !self.running {
            return;
        }
        let stuck: Vec<PathBuf> = self
            .records
            .iter()
            .filter(|(_, record)| record.flying.is_some_and(|expires| expires <= now))
            .map(|(path, _)| path.clone())
            .collect();
        for path in stuck {
            self.expire(&path);
        }
        if self.swept.is_none_or(|at| at + pace.sweep(active) <= now) {
            self.sweep(now);
        }
        for path in self.members.clone() {
            let Some(record) = self.records.get(&path) else { continue };
            if record.flying.is_some() || record.stuck {
                continue;
            }
            let status = record.health.status();
            let seen = record.attention.seen_at(pace.glimpse).is_some_and(|at| at <= now);
            if self.foreground.as_ref() == Some(&path) {
                let ask = !record.asking.is_empty() && record.work & ASK == 0
                    && record.asked.is_none_or(|at| at + pace::quiet(status, TREE, active) <= now);
                if seen && let Some(record) = self.records.get_mut(&path) {
                    record.attention.look();
                }
                if ask {
                    self.want(&path, ASK);
                }
                continue;
            }
            let mut work = 0;
            let mut probe = false;
            let mut defer = None;
            if record.dirty != 0
                && !record.questioning()
                && record.first.zip(record.last).is_some_and(|(first, last)| pace::due(first, last, record.started, status, record.dirty, active) <= now)
            {
                work |= CHECK;
                probe |= record.dirty & TREE != 0;
            }
            if !record.asking.is_empty() && record.work & ASK == 0 && record.asked.is_none_or(|at| at + pace::quiet(status, TREE, active) <= now) {
                work |= ASK;
            }
            let stale = match (&record.repo, record.probed) {
                (Some(_), Some(at)) => at + patience(record, pace, active) <= now,
                (None, _) => record.checked.is_some_and(|at| at + pace.unwatched <= now),
                _ => false,
            };
            if stale || (record.answering() && record.health.recount(pace).is_some_and(|at| at <= now)) {
                work |= CHECK;
                probe = true;
            }
            if record.confirming(pace).is_some_and(|at| at <= now) {
                work |= CHECK;
            }
            if record.answering()
                && let Some(at) = record.health.repair(record.stirred.max(record.probed), pace, now)
                && record.work & REFRESH == 0
                && at <= now
                && record.deferred.is_none_or(|deferred| deferred <= now)
            {
                let busy = record.repo.as_ref().is_some_and(|repo| {
                    open.iter().any(|root| *root == repo.root) || repo.git_dir().join("index.lock").exists()
                }) || record.summary().is_some_and(|summary| summary.operation.is_some());
                if busy || record.repo.is_none() {
                    defer = Some(now + pace.quiet);
                } else {
                    work |= REFRESH;
                }
            }
            let Some(record) = self.records.get_mut(&path) else { continue };
            if seen {
                record.attention.look();
            }
            if work & CHECK != 0 && record.dirty != 0 {
                record.dirty = 0;
                record.first = None;
                record.last = None;
            }
            record.probe |= probe;
            if defer.is_some() {
                record.deferred = defer;
            }
            if work != 0 {
                self.want(&path, work);
            }
        }
    }

    fn fetch_targets(&self) -> Vec<(PathBuf, PathBuf)> {
        let mut seen = HashSet::new();
        self.members
            .iter()
            .take(self.boundary)
            .filter_map(|path| {
                let record = self.records.get(path)?;
                let repo = record.repo.as_ref().filter(|_| !matches!(record.state, Some(State::Missing)))?;
                let common = repo.common_dir().to_owned();
                seen.insert(common.clone()).then(|| (common, path.clone()))
            })
            .collect()
    }

    fn includes_common_dir(&self, common: &Path) -> bool {
        self.members.iter().take(self.boundary).any(|path| {
            self.records.get(path).is_some_and(|record| {
                !matches!(record.state, Some(State::Missing)) && record.repo.as_ref().is_some_and(|repo| repo.common_dir() == common)
            })
        })
    }

    pub(crate) fn covers(&self, common: &Path) -> bool {
        self.running && self.lane.on && self.lane.every.is_some() && self.includes_common_dir(common)
    }

    pub(crate) fn fetched(&self, path: &Path) -> Option<&fetch::Fetched> {
        let repo = self.records.get(path)?.repo.as_ref()?;
        self.lane.history.get(repo.common_dir()).map(|entry| &**entry)
    }

    fn holds(record: &Record, common: &Path, path: &Path, held: &[PathBuf]) -> bool {
        record.summary().is_some_and(|summary| summary.operation.is_some())
            || held.iter().any(|place| place == common || place == path || record.repo.as_ref().is_some_and(|repo| *place == repo.root))
    }

    fn fetch_next(&self, now: Instant, wall: i64, held: &[PathBuf]) -> (Option<(PathBuf, PathBuf)>, Option<Instant>) {
        let lane = &self.lane;
        if !self.running || !lane.on || lane.running.is_some() {
            return (None, None);
        }
        let Some(every) = lane.every else { return (None, None) };
        if lane.row.paused(now) {
            return (None, lane.row.until);
        }
        let targets = self.fetch_targets();
        if targets.is_empty() {
            return (None, None);
        }
        let period = fetch::slowed(fetch::period(every, targets.len(), lane.timing.spacing), lane.idle, now, lane.timing.idle);
        let spread = lane.started.map_or(now, |at| at + fetch::gap(period, targets.len()));
        let mut best: Option<(Instant, PathBuf, PathBuf)> = None;
        for (common, path) in targets {
            let Some(record) = self.records.get(&path) else { continue };
            let retry = lane.retry.contains(&common);
            let entry = lane.history.get(&common);
            if lane.signing.as_ref() == Some(&common) || (entry.is_some_and(|entry| entry.needs_sign_in()) && !retry) {
                continue;
            }
            let at = if retry {
                now
            } else {
                let recorded = entry.and_then(|entry| entry.last()).filter(|last| *last <= wall);
                let last = recorded.max(record.fetched.filter(|fetched| *fetched <= wall));
                let due = fetch::due(last, fetch::wait(period, entry.map_or(0, |entry| entry.failures), every));
                let behind = if crate::settings::serving() { fetch::BEHIND_THE_WINDOW } else { 0 };
                fetch::instant(due.saturating_add(behind), wall, now).max(spread)
            };
            if at <= now && Self::holds(record, &common, &path, held) {
                continue;
            }
            if best.as_ref().is_none_or(|(when, _, _)| at < *when) {
                best = Some((at, common, path));
            }
        }
        match best {
            Some((at, common, path)) if at <= now => (Some((common, path)), None),
            Some((at, _, _)) => (None, Some(at)),
            None => (None, None),
        }
    }

    fn mark_fetching(&mut self, common: &Path, on: bool) {
        for record in self.records.values_mut() {
            if record.repo.as_ref().is_some_and(|repo| repo.common_dir() == common) {
                record.fetching = on;
            }
        }
    }

    fn share(&mut self, common: &Path, now: Instant) -> Vec<PathBuf> {
        let entry = self.lane.history.get(common).cloned();
        let wall = crate::view::now();
        let mut shared = Vec::new();
        for (path, record) in self.records.iter_mut() {
            if record.repo.as_ref().is_some_and(|repo| repo.common_dir() == common) {
                record.fetch = entry.clone();
                let verdict = record.verdict(path, false, wall);
                record.attention.observe(verdict.as_ref(), now);
                shared.push(path.clone());
            }
        }
        shared
    }

    fn note_fetch(&mut self, common: &Path, result: Result<(), fetch::Trouble>, now: Instant, wall: i64) {
        let offline = matches!(result, Err(fetch::Trouble::Offline { .. }));
        self.lane.row.note(offline, now, self.lane.timing.pause);
        self.lane.retry.remove(common);
        if self.lane.entry(common).note(result, wall) {
            self.lane.dirty = true;
        }
        for path in self.share(common, now) {
            self.want(&path, CHECK);
        }
    }

    fn fetch_landed(&mut self, common: &Path, landed: fetch::Landed, now: Instant, wall: i64) {
        self.lane.running = None;
        self.lane.stop = None;
        self.lane.fetches += 1;
        self.processes += landed.processes as u64;
        if let Some(setup) = landed.setup {
            self.lane.setups.insert(common.to_owned(), setup);
        }
        self.mark_fetching(common, false);
        match landed.outcome {
            fetch::Outcome::Done(result) => self.note_fetch(common, result, now, wall),
            fetch::Outcome::Nowhere => self.lane.entry(common).tried = Some(wall),
            fetch::Outcome::Stopped => {}
        }
    }

    fn signed_in(&mut self, common: &Path, asked: Option<&fetch::Asked>, added: &[PathBuf]) {
        let hosts: Vec<String> = self
            .lane
            .setups
            .get(common)
            .into_iter()
            .flat_map(|setup| setup.hosts.iter().cloned())
            .chain(asked.and_then(fetch::Asked::host).map(str::to_owned))
            .collect();
        let key = asked.and_then(fetch::Asked::key).map(Path::new);
        let setups = &self.lane.setups;
        let retry: Vec<PathBuf> = self
            .lane
            .history
            .iter()
            .filter(|(other, entry)| other.as_path() != common && entry.needs_sign_in())
            .filter(|(other, entry)| {
                let asked = entry.trouble.as_ref().and_then(fetch::Trouble::asked);
                let same_key = asked.and_then(fetch::Asked::key).map(Path::new).is_some_and(|other| key == Some(other) || added.iter().any(|added| added == other));
                let same_host = asked.and_then(fetch::Asked::host).is_some_and(|host| hosts.iter().any(|known| known == host))
                    || setups.get(*other).is_some_and(|setup| setup.hosts.iter().any(|host| hosts.contains(host)));
                same_key || same_host
            })
            .map(|(other, _)| other.clone())
            .collect();
        self.lane.retry.extend(retry);
    }

    fn expire(&mut self, path: &Path) -> bool {
        let showing = self.showing;
        let Some(record) = self.records.get_mut(path) else { return false };
        if record.flying.is_none() || record.stuck {
            return false;
        }
        record.flying = None;
        record.pondering = false;
        record.stuck = true;
        record.work = 0;
        record.seen = Some(showing);
        if !record.check_superseded {
            record.state = Some(State::Unanswered);
            let verdict = record.verdict(path, false, crate::view::now());
            record.attention.observe(verdict.as_ref(), Instant::now());
        }
        self.limiter.give();
        true
    }
}

pub(crate) struct Showing;

pub(crate) struct Overview {
    cache: Cache,
    pace: Pace,
    active: bool,
    viewers: Vec<WeakEntity<Showing>>,
    watching: Option<Watching>,
    listening: Option<Task<()>>,
    timer: Option<(Instant, Task<()>)>,
    rewatch: Option<Instant>,
    held: Option<Instant>,
    pumping: bool,
}

impl Default for Overview {
    fn default() -> Self {
        let mut cache = Cache::default();
        cache.lane.on = !cfg!(test) && !crate::acceptance::replaying();
        Self {
            cache,
            pace: Pace::default(),
            active: true,
            viewers: Vec::new(),
            watching: None,
            listening: None,
            timer: None,
            rewatch: None,
            held: None,
            pumping: false,
        }
    }
}

struct Shared(Entity<Overview>);

impl Global for Shared {}

pub(crate) fn model(cx: &mut App) -> Entity<Overview> {
    if let Some(shared) = cx.try_global::<Shared>() {
        return shared.0.clone();
    }
    let model = cx.new(|_| Overview::default());
    #[cfg(all(target_os = "macos", not(test)))]
    dock::watch(cx, &model);
    cx.set_global(Shared(model.clone()));
    model
}

pub(crate) fn shared(cx: &App) -> Option<Entity<Overview>> {
    cx.try_global::<Shared>().map(|shared| shared.0.clone())
}

pub(crate) struct Viewer {
    _showing: Entity<Showing>,
    _watching: Subscription,
}

pub(crate) fn view<T: 'static>(cx: &mut Context<T>) -> Viewer {
    let model = model(cx);
    let showing = cx.new(|_| Showing);
    model.update(cx, |overview, cx| {
        overview.viewers.retain(|viewer| viewer.upgrade().is_some());
        overview.viewers.push(showing.downgrade());
        cx.observe_release(&showing, |overview, _, cx| overview.released(cx)).detach();
        if !overview.cache.running {
            overview.start(cx);
        }
    });
    let watching = cx.observe(&model, |_, _, cx| cx.notify());
    Viewer { _showing: showing, _watching: watching }
}

fn later(model: &Entity<Overview>, cx: &mut App) {
    let idle = model.update(cx, |overview, _| !std::mem::replace(&mut overview.pumping, true));
    if idle {
        let model = model.clone();
        cx.defer(move |cx| model.update(cx, |overview, cx| overview.pump(cx)));
    }
}

pub(crate) fn front_changed(cx: &mut App) {
    if let Some(model) = shared(cx).filter(|model| model.read(cx).cache.running) {
        later(&model, cx);
    }
}

pub(crate) fn before_report(path: &Path, cx: &App) -> Option<Option<(Summary, Option<u64>)>> {
    let model = shared(cx)?;
    let cache = &model.read(cx).cache;
    let record = cache.record(path).filter(|record| cache.running && record.listed)?;
    Some(record.summary().map(|summary| (summary.clone(), record.pointing)))
}

pub(crate) fn report(repo: &Repository, observed: foreground::Observed, cx: &mut App) {
    let Some(model) = shared(cx) else { return };
    model.update(cx, |overview, cx| {
        if !overview.cache.running || crate::tabs::foreground_root(cx) != Some(repo.root.as_path()) {
            return;
        }
        overview.cache.set_foreground(Some(&repo.root));
        overview.cache.report(repo, observed, Instant::now());
        overview.cache.see_foreground(overview.active);
        overview.remember(cx);
        overview.settle();
        overview.arm(cx);
        cx.notify();
    });
}

fn hosting_branch(summary: &Summary) -> Option<&str> {
    match &summary.place {
        Place::Branch(branch) => Some(branch.as_str()),
        _ => None,
    }
}

pub(crate) fn report_hosting(repo: &Repository, mut observed: hosted::Observation, cx: &mut App) {
    if !covers_hosting(repo, cx) || crate::tabs::foreground_root(cx) != Some(repo.root.as_path()) {
        return;
    }
    let Some(model) = shared(cx) else { return };
    model.update(cx, |overview, cx| {
        if let Some(previous) = overview.cache.record(&repo.root).and_then(Record::hosted).filter(|row| row.remote == observed.remote) {
            observed.result.default_branch = previous.result.default_branch.clone();
            if let (Some(previous), Some(current)) = (&previous.result.pull, &mut observed.result.pull)
                && previous.head_sha == current.head_sha
                && previous.checks.as_ref().is_some_and(|prior| current.checks.as_ref().is_none_or(|checks| checks.counts.total() < prior.counts.total()))
            {
                return;
            }
        }
        overview.hosting_landed(vec![(repo.root.clone(), observed)], cx);
    });
}

pub(crate) fn replay_hosting(cx: &mut App) -> bool {
    if !crate::acceptance::replaying() || crate::github::replay_api().is_none() {
        return false;
    }
    let Some(model) = shared(cx) else { return false };
    model.update(cx, |overview, cx| {
        if !overview.cache.running {
            return false;
        }
        let now = Instant::now();
        overview.cache.hosting.replay = true;
        overview.cache.hosting.earlier(now);
        overview.poll_hosting(now, cx);
        overview.arm(cx);
        true
    })
}

pub(crate) fn watch_feature(name: Option<&str>, targets: BTreeMap<PathBuf, hosted::FeatureTarget>, cx: &mut App) {
    let Some(model) = shared(cx) else { return };
    model.update(cx, |overview, cx| {
        if overview.cache.hosting.watch_feature(name, targets, Instant::now()) {
            overview.arm(cx);
            cx.notify();
        }
    });
}

pub(crate) fn covers_hosting(repo: &Repository, cx: &App) -> bool {
    shared(cx).is_some_and(|model| {
        let cache = &model.read(cx).cache;
        cache.running && (cache.record(&repo.root).is_some_and(|record| record.listed && !record.library)
            || cache.includes_common_dir(repo.common_dir()))
    })
}

pub(crate) fn listing(paths: Vec<PathBuf>, live: usize, cx: &mut App) {
    let model = model(cx);
    model.update(cx, |overview, cx| {
        if overview.cache.same_listing(&paths, live) {
            return;
        }
        if overview.cache.list(paths, live, Instant::now(), &overview.pace) {
            overview.rewatch.get_or_insert(Instant::now());
        }
        cx.notify();
    });
    later(&model, cx);
}

pub(crate) fn glance(paths: &[PathBuf], cx: &mut App) {
    let Some(model) = shared(cx) else { return };
    model.update(cx, |overview, _| {
        let pace = overview.pace;
        overview.cache.glance(paths, Instant::now(), &pace);
    });
    later(&model, cx);
}

pub(crate) fn hold(cx: &mut App) {
    let Some(model) = shared(cx) else { return };
    model.update(cx, |overview, _| {
        if overview.cache.running {
            overview.held = Some(Instant::now() + HOLD);
        }
    });
}

pub(crate) fn release(cx: &mut App) {
    let Some(model) = shared(cx) else { return };
    if model.read(cx).held.is_none() {
        return;
    }
    model.update(cx, |overview, cx| {
        overview.held = None;
        overview.pump(cx);
    });
}

pub(crate) fn visible(paths: Vec<PathBuf>, cx: &mut App) {
    let model = model(cx);
    model.update(cx, |overview, _| {
        let now = Instant::now();
        let pace = overview.pace;
        let active = overview.active;
        overview.cache.glanced(&paths, now, &pace);
        overview.cache.viewing(&paths, now, active);
        overview.cache.visible(paths);
    });
    later(&model, cx);
}

pub(crate) fn hide(cx: &mut App) {
    let Some(model) = shared(cx) else { return };
    model.update(cx, |overview, _| overview.cache.viewing(&[], Instant::now(), false));
}

pub(crate) fn mute(path: &Path, on: bool, cx: &mut App) {
    let Some(model) = shared(cx) else { return };
    model.update(cx, |overview, cx| {
        if let Some(record) = overview.cache.records.get_mut(path) {
            record.attention.mute(on);
            cx.notify();
        }
    });
}

pub(crate) fn force(paths: Vec<PathBuf>, cx: &mut App) {
    let Some(model) = shared(cx) else { return };
    model.update(cx, |overview, cx| {
        overview.cache.force(paths);
        cx.notify();
    });
    later(&model, cx);
}

pub(crate) fn commit_graph_written(common: &Path, cx: &mut App) {
    let Some(model) = shared(cx) else { return };
    model.update(cx, |overview, cx| {
        for record in overview.cache.records.values_mut() {
            if record.slow_count && record.repo.as_ref().is_some_and(|repo| repo.common_dir() == common) {
                record.slow_count = false;
            }
        }
        cx.notify();
    });
}

pub(crate) fn refresh(path: &Path, cx: &mut App) {
    let Some(model) = shared(cx) else { return };
    model.update(cx, |overview, cx| {
        overview.cache.refresh(path);
        overview.pump(cx);
    });
}

pub(crate) fn activated(active: bool, cx: &mut App) {
    let Some(model) = shared(cx) else { return };
    model.update(cx, |overview, cx| overview.activate(active, cx));
}

pub(crate) struct Covered {
    pub(crate) at: Option<i64>,
    pub(crate) running: bool,
    pub(crate) trouble: Option<fetch::Trouble>,
}

pub(crate) fn covering(repo: &Repository, cx: &App) -> Option<Covered> {
    let overview = shared(cx)?;
    let cache = &overview.read(cx).cache;
    let common = repo.common_dir();
    if !cache.covers(common) {
        return None;
    }
    let entry = cache.lane.history.get(common);
    let running = cache.lane.running.as_deref() == Some(common) || cache.lane.signing.as_deref() == Some(common);
    Some(Covered { at: entry.and_then(|entry| entry.at), running, trouble: entry.and_then(|entry| entry.trouble.clone()) })
}

pub(crate) fn signing(cx: &App) -> bool {
    shared(cx).is_some_and(|overview| overview.read(cx).cache.lane.signing.is_some())
}

pub(crate) fn begin_sign_in(path: &Path, cx: &mut App) -> Result<(Repository, PathBuf, Option<fetch::Asked>), String> {
    let model = model(cx);
    model.update(cx, |overview, cx| {
        let lane = &overview.cache.lane;
        if lane.signing.is_some() {
            return Err("Wait for the sign-in under way to finish".to_owned());
        }
        let repo = overview.cache.records.get(path).and_then(|record| record.repo.clone()).ok_or_else(|| "Wait for the first check of this repository".to_owned())?;
        let common = repo.common_dir().to_owned();
        if lane.running.as_ref() == Some(&common) {
            return Err("Wait for the background fetch of this repository to finish".to_owned());
        }
        let asked = lane.history.get(&common).and_then(|entry| entry.trouble.as_ref()).and_then(fetch::Trouble::asked).cloned();
        overview.cache.lane.signing = Some(common.clone());
        overview.cache.mark_fetching(&common, true);
        cx.notify();
        Ok((repo, common, asked))
    })
}

pub(crate) fn end_sign_in(
    common: &Path,
    setup: Option<fetch::Setup>,
    result: Option<Result<(), fetch::Trouble>>,
    asked: Option<&fetch::Asked>,
    added: &[PathBuf],
    cx: &mut App,
) {
    let Some(model) = shared(cx) else { return };
    model.update(cx, |overview, cx| {
        let now = Instant::now();
        overview.cache.lane.signing = None;
        overview.cache.mark_fetching(common, false);
        if let Some(result) = result {
            let worked = result.is_ok();
            if let Some(setup) = setup {
                overview.cache.lane.setups.insert(common.to_owned(), setup);
            }
            overview.cache.note_fetch(common, result, now, crate::view::now());
            if worked {
                overview.cache.signed_in(common, asked, added);
            }
        }
        overview.remember(cx);
        overview.pump(cx);
        cx.notify();
    });
}

pub(crate) fn report_fetch(path: &Path, result: Result<(), String>, cx: &mut App) {
    let Some(model) = shared(cx) else { return };
    model.update(cx, |overview, cx| {
        let Some(record) = overview.cache.records.get(path) else { return };
        let Some(common) = record.repo.as_ref().map(|repo| repo.common_dir().to_owned()) else { return };
        let hosts = overview.cache.lane.setups.get(&common).map(|setup| setup.hosts.clone()).unwrap_or_default();
        let known = overview.cache.lane.history.get(&common).and_then(|entry| entry.trouble.clone());
        let result = result.map_err(|said| match (fetch::classify(&said, &hosts), known) {
            (fetch::Trouble::SignIn { .. }, Some(known @ fetch::Trouble::SignIn { .. })) => known,
            (trouble, _) => trouble,
        });
        overview.cache.note_fetch(&common, result, Instant::now(), crate::view::now());
        overview.cache.see_foreground(overview.active);
        overview.remember(cx);
        cx.notify();
    });
}

pub(crate) fn remember(cx: &mut App) {
    let Some(model) = shared(cx) else { return };
    model.update(cx, |overview, cx| {
        if overview.cache.lane.loaded {
            overview.cache.lane.dirty = true;
        }
        overview.remember(cx);
    });
}

impl Overview {
    pub(crate) fn cache(&self) -> &Cache {
        &self.cache
    }

    pub(crate) fn pace(&self) -> &Pace {
        &self.pace
    }

    pub(crate) fn set_pace(&mut self, pace: Pace) {
        self.pace = pace;
    }

    pub(crate) fn set_fetching(&mut self, on: bool, every: Option<Duration>, timing: fetch::Timing, cx: &mut Context<Self>) {
        let lane = &mut self.cache.lane;
        lane.on = on;
        lane.pinned = true;
        lane.every = every;
        lane.timing = timing;
        lane.row = fetch::Row::default();
        lane.started = None;
        self.pump(cx);
    }

    fn remember(&mut self, cx: &mut App) {
        if !std::mem::take(&mut self.cache.lane.dirty) {
            return;
        }
        let list = fetch::listed(&self.cache.lane.history);
        crate::settings::Memory::update(cx, |memory| memory.fetched = list);
    }

    fn load(&mut self, cx: &App) {
        if self.cache.lane.loaded {
            return;
        }
        let saved = crate::settings::memory(cx).map(|memory| memory.fetched.clone()).unwrap_or_default();
        self.cache.lane.load(&saved, crate::view::now());
    }

    fn pace_fetching(&mut self, cx: &App) {
        if self.cache.lane.pinned {
            return;
        }
        let minutes = crate::settings::peek(cx, |settings| settings.fetch_minutes());
        self.cache.lane.every = (minutes > 0).then(|| Duration::from_secs(u64::from(minutes) * 60));
    }

    pub(crate) fn active(&self) -> bool {
        self.active
    }

    pub(crate) fn watched(&self) -> &[PathBuf] {
        self.watching.as_ref().map_or(&[], |watching| &watching.folders)
    }

    pub(crate) fn armed(&self) -> bool {
        self.timer.is_some()
    }

    pub(crate) fn listening(&self) -> bool {
        self.listening.is_some()
    }

    pub(crate) fn settled(&self) -> bool {
        self.rewatch.is_none() && self.cache.settled()
    }

    pub(crate) fn held(&self) -> bool {
        self.held.is_some()
    }

    pub(crate) fn needs(&self, paths: &[PathBuf]) -> (usize, bool) {
        let confirm = self.pace.confirm;
        let counted: Vec<&Record> = paths.iter().filter_map(|path| self.cache.record(path)).filter(|record| record.attention.counted(confirm)).collect();
        (counted.len(), counted.iter().any(|record| record.attention.unseen()))
    }

    pub(crate) fn traffic(&self, path: &Path) -> Traffic {
        self.watching.as_ref().and_then(|watching| watching.router.lock().ok().map(|router| router.traffic(path))).unwrap_or_default()
    }

    fn start(&mut self, cx: &mut Context<Self>) {
        self.load(cx);
        let now = Instant::now();
        self.cache.limiter.cap = if self.active { LIMIT } else { IDLE_LIMIT };
        self.cache.show(now, &self.pace);
        self.cache.hosting.earlier(now + Duration::from_secs(1));
        self.rewatch = Some(now);
        cx.notify();
    }

    fn stop(&mut self) {
        self.cache.stop(Instant::now());
        notifications::clear();
        self.watching = None;
        self.listening = None;
        self.timer = None;
        self.rewatch = None;
        self.held = None;
    }

    fn released(&mut self, cx: &mut Context<Self>) {
        self.viewers.retain(|viewer| viewer.upgrade().is_some());
        if self.viewers.is_empty() && self.cache.running {
            self.stop();
            if let Some(stop) = &self.cache.lane.stop {
                stop.store(true, Ordering::SeqCst);
            }
            if let Some(common) = self.cache.lane.signing.take() {
                self.cache.mark_fetching(&common, false);
            }
            self.cache.lane.dirty |= self.cache.lane.loaded;
            self.remember(cx);
            cx.notify();
        }
    }

    fn activate(&mut self, active: bool, cx: &mut Context<Self>) {
        let woke = active && !self.active;
        self.active = active;
        if !active {
            self.cache.viewing(&[], Instant::now(), false);
        }
        self.cache.lane.idle = match (active, self.cache.lane.idle) {
            (true, _) => None,
            (false, idle) => Some(idle.unwrap_or_else(Instant::now)),
        };
        self.cache.limiter.cap = if active { LIMIT } else { IDLE_LIMIT };
        if !self.cache.running {
            return;
        }
        if woke {
            notifications::clear();
            self.cache.sweep(Instant::now());
        }
        self.pump(cx);
    }

    fn pump(&mut self, cx: &mut Context<Self>) {
        self.pumping = false;
        if !self.cache.running {
            return;
        }
        let now = Instant::now();
        if self.held.is_some_and(|at| at > now) {
            self.arm(cx);
            return;
        }
        self.held = None;
        self.cache.set_foreground(crate::tabs::foreground_root(cx));
        if self.cache.see_foreground(self.active) {
            cx.notify();
        }
        if self.rewatch.is_some_and(|at| at <= now) {
            self.rebuild(cx);
        }
        while let Some(job) = self.cache.next(now, &self.pace) {
            self.launch(job, cx);
        }
        self.pace_fetching(cx);
        let held = crate::tabs::held(cx);
        let (job, wake) = self.cache.fetch_next(now, crate::view::now(), &held);
        self.cache.lane.wake = wake;
        if let Some((common, path)) = job {
            self.fetch(common, path, cx);
        }
        self.poll_hosting(now, cx);
        self.arm(cx);
    }

    fn poll_hosting(&mut self, now: Instant, cx: &mut Context<Self>) {
        if self.cache.hosting.running || self.cache.hosting.next_due().is_none_or(|at| at > now) || (crate::acceptance::replaying() && !self.cache.hosting.replay) {
            return;
        }
        self.cache.hosting.clear_due();
        let memory = crate::settings::memory(cx);
        let mut memberships = HashMap::<PathBuf, Vec<u64>>::new();
        if let Some(memory) = memory {
            for collection in &memory.collections {
                for path in collection.paths() {
                    memberships.entry(path).or_default().push(collection.id);
                }
            }
        }
        let inputs: Vec<_> = self.cache.members.iter().take(self.cache.boundary).filter_map(|path| {
            let record = self.cache.record(path)?;
            let summary = record.summary()?;
            Some(hosted::Input {
                repo: record.repository()?.clone(),
                branch: hosting_branch(summary).map(str::to_owned),
                upstream: summary.upstream.clone(),
                collections: memberships.remove(path).unwrap_or_default(),
                feature: self.cache.hosting.feature_target(path).cloned(),
            })
        }).collect();
        if inputs.is_empty() {
            self.cache.hosting.earlier(now + hosted::EVERY);
            return;
        }
        let round = self.cache.hosting.round;
        let feature_round = self.cache.hosting.feature_round();
        self.cache.hosting.running = true;
        let cancel = Arc::new(AtomicBool::new(false));
        self.cache.hosting.cancel = Some(cancel.clone());
        let mut poll = std::mem::take(&mut self.cache.hosting.poll);
        let task = cx.background_executor().spawn(async move {
            let found = poll.gather(inputs, crate::view::now(), &cancel);
            (poll, found)
        });
        cx.spawn(async move |overview, cx| {
            let (poll, found) = task.await;
            let _ = overview.update(cx, |overview, cx| {
                if overview.cache.hosting.round != round || !overview.cache.running {
                    return;
                }
                overview.cache.hosting.running = false;
                overview.cache.hosting.cancel = None;
                overview.cache.hosting.poll = poll;
                let records = &overview.cache.records;
                overview.cache.hosting.land_feature(feature_round, found.features, Instant::now(), crate::view::now(), |path, observed| {
                    records.get(path).filter(|record| record.listed && !record.library).and_then(|record| record.repository())
                        .is_some_and(|repo| observed.matches_config(repo))
                });
                overview.hosting_landed(found.checkouts, cx);
            });
        }).detach();
    }

    fn hosting_landed(&mut self, found: Vec<(PathBuf, hosted::Observation)>, cx: &mut Context<Self>) {
        let now = Instant::now();
        let wall = crate::view::now();
        let (toasts, alerts) = crate::settings::peek(cx, |settings| {
            (settings.overview_checks_notices, settings.overview_system_alerts)
        });
        let showing_overview = crate::tabs::strip(cx).is_some_and(|strip| strip.front == 0 && crate::tabs::pinned(cx));
        let mut alert_items = Vec::new();
        for (path, found) in found {
            let Some(record) = self.cache.records.get_mut(&path).filter(|record| record.listed && !record.library) else { continue };
            if record.summary().is_none_or(|summary| hosting_branch(summary) != found.branch.as_deref() || summary.upstream != found.upstream)
                || record.repository().is_none_or(|repo| !found.matches_config(repo))
            {
                continue;
            }
            if let Some(previous) = record.hosted() {
                if previous.at > found.at {
                    continue;
                }
                if found.result.pull.is_none() && found.result.default_branch.is_none()
                    && matches!(found.result.unavailable, Some(crate::github::overview::Unavailable::Response))
                {
                    continue;
                }
            }
            let failed = found.checks().is_some_and(|checks| checks.state == crate::github::RunState::Failed);
            if failed && let Some(sha) = found.sha() {
                let first = self.cache.hosting.first_failure(&path, sha);
                let toast = toasts && self.active && !showing_overview && crate::tabs::foreground_root(cx) != Some(path.as_path());
                let alert = alerts && !self.active;
                if first && (toast || alert) {
                    let name = crate::settings::memory(cx).and_then(|memory| memory.name_of(&path))
                        .map(str::to_owned).unwrap_or_else(|| path.file_name().unwrap_or_default().to_string_lossy().into_owned());
                    let detail = found.checks_text().unwrap_or_default();
                    if toast {
                        let notice = crate::notice::Notice::new(crate::view::Tone::Error, format!("Checks failed in {name}"), detail);
                        crate::tabs::ask(cx, crate::tabs::Request::Tell(notice));
                    } else {
                        alert_items.push((name, detail));
                    }
                }
            }
            record.hosting = Some(Box::new(found));
            let verdict = record.verdict(&path, false, wall);
            record.attention.observe(verdict.as_ref(), now);
        }
        notifications::post(&alert_items);
        self.cache.see_foreground(self.active);
        let running = self.cache.records.values().any(|record| record.hosted().is_some_and(|row| {
            !row.stale(wall) && row.checks().is_some_and(|checks| checks.state == crate::github::RunState::Running)
        }));
        self.cache.hosting.settled(now, running);
        self.arm(cx);
        cx.notify();
    }

    fn fetch(&mut self, common: PathBuf, path: PathBuf, cx: &mut Context<Self>) {
        let Some(record) = self.cache.records.get(&path) else { return };
        let Some(repo) = record.repo.clone() else { return };
        let setup = self.cache.lane.setups.get(&common).cloned();
        let prune = crate::settings::peek(cx, |settings| settings.prune_on_fetch);
        let now = Instant::now();
        let stop = Arc::new(AtomicBool::new(false));
        self.cache.lane.running = Some(common.clone());
        self.cache.lane.stop = Some(stop.clone());
        self.cache.lane.started = Some(now);
        self.cache.lane.retry.remove(&common);
        self.cache.mark_fetching(&common, true);
        let task = cx.background_executor().spawn(async move { fetch::background(&repo, setup, prune, fetch::QUIET, &stop) });
        cx.spawn(async move |overview, cx| {
            let landed = task.await;
            let _ = overview.update(cx, |overview, cx| {
                overview.cache.fetch_landed(&common, landed, Instant::now(), crate::view::now());
                overview.remember(cx);
                overview.pump(cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn launch(&mut self, job: Job, cx: &mut Context<Self>) {
        let Job { path, work, deadline } = job;
        match work {
            Work::Check(known) => {
                let looked = path.clone();
                let task = cx.background_executor().spawn(async move {
                    check(&looked, known, deadline, |path| crate::repos::opened_quietly(path, deadline))
                });
                cx.spawn(async move |overview, cx| {
                    let checked = task.await;
                    let _ = overview.update(cx, |overview, cx| {
                        overview.cache.land(&path, checked, Instant::now());
                        overview.settle();
                        overview.pump(cx);
                        cx.notify();
                    });
                })
                .detach();
            }
            Work::Ask(repo, folders) => {
                let asked = folders.clone();
                let task = cx.background_executor().spawn(async move { probe::ignored(&repo, &asked, deadline) });
                cx.spawn(async move |overview, cx| {
                    let answer = task.await;
                    let _ = overview.update(cx, |overview, cx| {
                        let now = Instant::now();
                        overview.cache.processes += 1;
                        let stir = overview
                            .watching
                            .as_ref()
                            .and_then(|watching| watching.router.lock().ok().map(|mut router| router.learn(&path, &folders, answer.as_ref().ok())))
                            .unwrap_or_default();
                        overview.cache.learned(&path, stir, now);
                        overview.pump(cx);
                    });
                })
                .detach();
            }
            Work::Refresh(repo) => {
                let task = cx.background_executor().spawn(async move {
                    let tried = repo.git_dir().join("index.lock").exists() || crate::operation::detect(repo.git_dir(), || Ok(false)).ok().flatten().is_some();
                    if tried {
                        return (Ok(false), 0);
                    }
                    (probe::refresh(&repo, deadline).map(|_| true), 1)
                });
                cx.spawn(async move |overview, cx| {
                    let (ran, processes) = task.await;
                    let _ = overview.update(cx, |overview, cx| {
                        let pace = overview.pace;
                        overview.cache.repaired(&path, ran, processes, Instant::now(), &pace);
                        overview.pump(cx);
                        cx.notify();
                    });
                })
                .detach();
            }
        }
    }

    fn settle(&mut self) {
        if !self.cache.running || self.rewatch.is_some() {
            return;
        }
        let places = self.cache.places();
        let watched = self.watching.as_ref().map_or(&[][..], |watching| &watching.places[..]);
        if places != watched {
            self.rewatch = Some(Instant::now() + REWATCH);
        }
    }

    fn rebuild(&mut self, cx: &mut Context<Self>) {
        self.rewatch = None;
        let places = self.cache.places();
        if self.watching.as_ref().is_some_and(|watching| watching.places == places) {
            return;
        }
        let before: HashSet<PathBuf> = self.watching.as_ref().map(|watching| watching.places.iter().map(|place| place.key.clone()).collect()).unwrap_or_default();
        if places.is_empty() {
            self.watching = None;
            self.listening = None;
            return;
        }
        let added: Vec<PathBuf> = places.iter().filter(|place| !before.contains(&place.key)).map(|place| place.key.clone()).collect();
        match watcher::watch(places, self.watching.as_ref()) {
            Ok((watching, ready)) => {
                self.watching = Some(watching);
                self.listening = Some(cx.spawn(async move |overview, cx| {
                    while ready.recv().await.is_ok() {
                        if overview.update(cx, |overview, cx| overview.drain(cx)).is_err() {
                            break;
                        }
                    }
                }));
                self.gather(Instant::now());
                self.cache.recheck(&added);
            }
            Err(_) => {
                self.watching = None;
                self.listening = None;
                self.rewatch = Some(Instant::now() + self.pace.sweep);
            }
        }
    }

    fn gather(&mut self, now: Instant) {
        let Some(watching) = &self.watching else { return };
        let stirs = watching.router.lock().map(|mut router| router.take()).unwrap_or_default();
        for (path, stir) in stirs {
            self.cache.stir(&path, stir, now);
        }
    }

    fn drain(&mut self, cx: &mut Context<Self>) {
        self.gather(Instant::now());
        self.pump(cx);
    }

    fn arm(&mut self, cx: &mut Context<Self>) {
        let now = Instant::now();
        let due = match self.held {
            Some(at) => Some(at),
            None => self.cache.wake(now, &self.pace, self.active).into_iter()
                .chain(self.rewatch)
                .chain(self.cache.lane.wake.filter(|_| self.cache.running))
                .chain(self.cache.hosting.next_due().filter(|_| self.cache.running && !self.cache.hosting.running && (!crate::acceptance::replaying() || self.cache.hosting.replay)))
                .min(),
        };
        let Some(at) = due else {
            self.timer = None;
            return;
        };
        if self.timer.as_ref().is_some_and(|(armed, _)| *armed == at) {
            return;
        }
        let wait = at.saturating_duration_since(now);
        let wall = SystemTime::now();
        let task = cx.spawn(async move |overview, cx| {
            cx.background_executor().timer(wait).await;
            let _ = overview.update(cx, |overview, cx| overview.tick(wait, wall, cx));
        });
        self.timer = Some((at, task));
    }

    pub(crate) fn tick(&mut self, wait: Duration, wall: SystemTime, cx: &mut Context<Self>) {
        if let Some((_, task)) = self.timer.take() {
            task.detach();
        }
        if !self.cache.running {
            return;
        }
        let now = Instant::now();
        let slept = SystemTime::now().duration_since(wall).unwrap_or_default();
        if pace::overslept(wait, slept) {
            self.cache.sweep(now);
        }
        self.gather(now);
        let open = crate::tabs::open_roots(cx);
        let pace = self.pace;
        self.cache.tick(now, &pace, self.active, &open);
        if let Some(path) = self.cache.foreground.as_deref()
            && let Some(record) = self.cache.record(path)
            && self.cache.foreground_check_due(record, &pace, self.active).is_some_and(|at| at <= now)
        {
            crate::tabs::ask(cx, crate::tabs::Request::CheckForeground(path.to_owned()));
            let retry = if record.network_volume() { pace.sweep(self.active) } else { pace.sweep };
            self.cache.recheck_foreground = Some(now + retry);
        }
        self.pump(cx);
        cx.notify();
    }
}

impl Operation {
    pub(crate) fn title(&self) -> String {
        let step = self.step.map(|(at, of)| format!(" {at}/{of}")).unwrap_or_default();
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

    pub(crate) fn checked_out(&self) -> Option<String> {
        if self.operation.as_ref().is_some_and(|operation| operation.branch.is_some()) {
            return None;
        }
        Some(match &self.place {
            Place::Branch(name) => format!("On branch {name}"),
            Place::Unborn(name) => format!("On branch {name}, with no commits yet"),
            Place::Detached(_) => self.branch(),
        })
    }

    pub(crate) fn gone(&self) -> bool {
        self.upstream.is_some() && self.sync.is_none() && !matches!(self.place, Place::Unborn(_))
    }

    pub(crate) fn sync(&self) -> String {
        match self.sync {
            Some((0, 0)) => "Up to date".to_owned(),
            Some((ahead, 0)) => format!("↑{ahead}"),
            Some((0, behind)) => format!("↓{behind}"),
            Some((ahead, behind)) => format!("↑{ahead} ↓{behind}"),
            None if self.gone() => "Upstream gone".to_owned(),
            None if self.upstream.is_none() && !matches!(self.place, Place::Detached(_)) => "No upstream".to_owned(),
            None => "—".to_owned(),
        }
    }

    pub(crate) fn tracking(&self) -> String {
        if let (Place::Unborn(_), Some(upstream)) = (&self.place, &self.upstream) {
            return format!("Tracks {upstream}. Nothing is committed here yet");
        }
        let (ahead, behind) = self.sync.unwrap_or_default();
        crate::tracking::sentence(self.upstream.as_deref(), self.gone(), ahead, behind)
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
            said.push_str(" (a new folder counts once)");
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
        lines.extend(self.checked_out());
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
    use pace::GIT;
    use probe::Changes;
    use std::{
        alloc::{GlobalAlloc, Layout, System},
        cell::Cell,
    };

    struct Counting;

    thread_local! {
        static HELD: Cell<isize> = const { Cell::new(0) };
    }

    fn count(bytes: isize) {
        let _ = HELD.try_with(|held| held.set(held.get() + bytes));
    }

    fn held() -> isize {
        HELD.with(Cell::get)
    }

    unsafe impl GlobalAlloc for Counting {
        unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
            count(layout.size() as isize);
            unsafe { System.alloc(layout) }
        }

        unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
            count(layout.size() as isize);
            unsafe { System.alloc_zeroed(layout) }
        }

        unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
            count(-(layout.size() as isize));
            unsafe { System.dealloc(ptr, layout) }
        }

        unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, size: usize) -> *mut u8 {
            count(size as isize - layout.size() as isize);
            unsafe { System.realloc(ptr, layout, size) }
        }
    }

    #[global_allocator]
    static COUNTING: Counting = Counting;

    fn summary() -> Summary {
        Summary {
            head: Some("1234567890abcdef1234567890abcdef12345678".into()),
            place: Place::Branch("main".into()),
            upstream: Some("origin/main".into()),
            sync: Some((0, 0)),
            stashes: 0,
            stashed: None,
            unpublished: false,
            changes: Changes::default(),
            operation: None,
            commits: Vec::new(),
        }
    }

    fn paths(names: &[&str]) -> Vec<PathBuf> {
        names.iter().map(PathBuf::from).collect()
    }

    fn shown(now: Instant) -> Cache {
        let mut cache = Cache::default();
        cache.show(now, &Pace::default());
        cache
    }

    fn started_at(cache: &mut Cache, now: Instant) -> Vec<Job> {
        std::iter::from_fn(|| cache.next(now, &Pace::default())).collect()
    }

    fn started(cache: &mut Cache) -> Vec<PathBuf> {
        started_at(cache, Instant::now()).into_iter().map(|job| job.path).collect()
    }

    fn soon() -> Instant {
        Instant::now() + DEADLINE
    }

    fn probed(took: u64) -> Checked {
        Checked { state: Some(State::Ready(summary())), probed: true, took: Some(Duration::from_millis(took)), untracked: true, ..Checked::default() }
    }

    fn known_of(job: Job) -> Known {
        match job.work {
            Work::Check(known) => known,
            _ => panic!("{} was not a check", job.path.display()),
        }
    }

    #[test]
    fn a_stopped_merge_is_checked_again_after_the_confirming_wait_and_then_counts() {
        let pace = Pace::default();
        let begun = Instant::now();
        let mut cache = shown(begun);
        let all = paths(&["/tangle"]);
        cache.list(all.clone(), 1, begun, &pace);
        let mut stopped = summary();
        stopped.operation = Some(Operation { kind: Kind::Merge, branch: None, step: None });
        stopped.changes.conflicted = 1;
        stopped.changes.paths = 1;
        while let Some(job) = cache.next(begun, &pace) {
            cache.land(&job.path, Checked { state: Some(State::Ready(stopped.clone())), probed: true, ..Checked::default() }, begun);
        }
        let record = cache.record(Path::new("/tangle")).unwrap();
        assert!(record.attention.needs() && !record.attention.counted(pace.confirm));
        assert_eq!(cache.due(Path::new("/tangle"), record, begun, &pace, true).filter(|at| *at <= begun + pace.confirm), Some(begun + pace.confirm));
        let later = begun + pace.confirm;
        cache.tick(later, &pace, true, &[]);
        let job = cache.next(later, &pace).expect("a confirming check");
        cache.land(&job.path, Checked::default(), later);
        assert!(cache.record(Path::new("/tangle")).unwrap().attention.counted(pace.confirm));
    }

    #[test]
    fn an_unopenable_folder_is_checked_again_after_the_confirming_wait_and_then_counts() {
        let pace = Pace::default();
        let begun = Instant::now();
        let mut cache = shown(begun);
        cache.list(paths(&["/odd"]), 1, begun, &pace);
        let odd = || Checked { state: Some(State::Unopenable("not a git repository".into())), ..Checked::default() };
        while let Some(job) = cache.next(begun, &pace) {
            cache.land(&job.path, odd(), begun);
        }
        let record = cache.record(Path::new("/odd")).unwrap();
        assert!(record.attention.needs() && !record.attention.counted(pace.confirm));
        assert_eq!(cache.due(Path::new("/odd"), record, begun, &pace, true), Some(begun + pace.confirm));
        let later = begun + pace.confirm;
        cache.tick(later, &pace, true, &[]);
        let job = cache.next(later, &pace).expect("a confirming check");
        cache.land(&job.path, odd(), later);
        assert!(cache.record(Path::new("/odd")).unwrap().attention.counted(pace.confirm));
    }

    #[test]
    fn a_tab_observation_wins_over_an_in_flight_check_and_blur_resumes_the_queue() {
        let fixture = Fixture::new();
        let path = &fixture.repo.root;
        let now = Instant::now();
        let pace = Pace::default();
        let mut cache = shown(now);
        cache.list(vec![path.clone()], 1, now, &pace);
        let _ = cache.next(now, &pace).expect("a queued status check started");
        cache.set_foreground(Some(path));
        let summary = Summary { changes: probe::Changes { untracked: 2, paths: 2, ..Default::default() }, ..summary() };
        let fingerprint = Fingerprint::read(&fixture.repo, summary.upstream.as_deref());
        cache.report(&fixture.repo, foreground::Observed { summary, fingerprint, started: now }, now);
        cache.land(path, probed(12), now);
        let record = cache.record(path).unwrap();
        assert_eq!(record.summary().unwrap().changes.paths, 2);
        assert_eq!(record.probes, 0);
        assert_eq!(cache.pending(), 0);
        cache.refresh(path);
        assert!(cache.next(now, &pace).is_none());
        cache.set_foreground(None);
        assert!(cache.next(now, &pace).is_some());
    }

    #[test]
    fn a_network_foreground_repository_uses_its_tab_for_periodic_checks() {
        let fixture = Fixture::new();
        let repo = fixture.repo.clone().test_network_volume();
        let path = &repo.root;
        let now = Instant::now();
        let pace = Pace::default();
        let mut cache = shown(now);
        cache.list(vec![path.clone()], 1, now, &pace);
        cache.set_foreground(Some(path));
        let summary = summary();
        let fingerprint = Fingerprint::read(&repo, summary.upstream.as_deref());
        cache.report(&repo, foreground::Observed { summary, fingerprint, started: now }, now);

        let record = cache.record(path).unwrap();
        assert!(cache.places().is_empty());
        assert!(record.notes(now, &pace)[0].starts_with("Network volume"));
        assert_eq!(cache.foreground_check_due(record, &pace, true), Some(now + pace.sweep));
        assert_eq!(cache.foreground_check_due(record, &pace, false), Some(now + pace.idle_sweep));
        cache.tick(now + pace.sweep, &pace, true, std::slice::from_ref(path));
        assert!(cache.next(now + pace.sweep, &pace).is_none());
    }

    #[test]
    fn collections_are_live_and_the_library_after_them_is_only_listed_and_glanced_at() {
        let mut cache = shown(Instant::now());
        let all = paths(&["/a", "/b", "/c", "/d"]);
        assert!(cache.list(all.clone(), 2, Instant::now(), &Pace::default()));
        let flags: Vec<(bool, bool, bool)> =
            all.iter().map(|path| cache.record(path).map(|record| (record.listed, record.live, record.library)).unwrap()).collect();
        assert_eq!(flags, [(true, true, false), (true, true, false), (true, false, true), (true, false, true)]);
        assert!(!cache.list(all.clone(), 2, Instant::now(), &Pace::default()));
        while !started(&mut cache).is_empty() {
            for path in &all {
                cache.land(path, Checked::default(), Instant::now());
            }
        }
        assert_eq!(cache.pending(), 0);
        cache.glance(&all, Instant::now(), &Pace::default());
        assert_eq!(started(&mut cache), paths(&["/c", "/d"]));
        assert!(cache.list(all.clone(), 3, Instant::now(), &Pace::default()));
        assert!(cache.record(Path::new("/c")).is_some_and(|record| record.live && !record.library));
        let crowd: Vec<PathBuf> = (0..LIVE + 5).map(|number| PathBuf::from(format!("/r{number}"))).collect();
        cache.list(crowd.clone(), crowd.len(), Instant::now(), &Pace::default());
        let live = crowd.iter().filter(|path| cache.record(path).is_some_and(|record| record.live)).count();
        let library = crowd.iter().filter(|path| cache.record(path).is_some_and(|record| record.library)).count();
        assert_eq!((live, library, cache.live), (LIVE, 0, LIVE));
    }

    #[test]
    fn a_reordered_list_keeps_the_watcher_and_a_wider_boundary_moves_the_library_mark() {
        let pace = Pace::default();
        let mut cache = shown(Instant::now());
        assert!(cache.list(paths(&["/a", "/b"]), 2, Instant::now(), &pace));
        assert!(!cache.list(paths(&["/b", "/a"]), 2, Instant::now(), &pace));
        assert_eq!(cache.listed_paths(), paths(&["/b", "/a"]));
        let all: Vec<PathBuf> = (0..LIVE + 11).map(|number| PathBuf::from(format!("/r{number:02}"))).collect();
        assert!(cache.list(all.clone(), LIVE + 10, Instant::now(), &pace));
        let last = &all[LIVE + 10];
        assert!(cache.record(last).is_some_and(|record| record.library && !record.live));
        assert!(!cache.list(all.clone(), LIVE + 11, Instant::now(), &pace));
        assert!(cache.record(last).is_some_and(|record| record.listed && !record.library && !record.live));
    }

    #[test]
    fn a_glance_probes_a_row_last_probed_a_minute_ago_and_trusts_the_fingerprint_sooner() {
        let pace = Pace::default();
        let begun = Instant::now();
        let mut cache = shown(begun);
        let all = paths(&["/live", "/shelf"]);
        cache.list(all.clone(), 1, begun, &pace);
        while let Some(job) = cache.next(begun, &pace) {
            cache.land(&job.path, probed(5), begun);
        }
        let soon = begun + Duration::from_secs(10);
        cache.glance(&all, soon, &pace);
        let jobs = started_at(&mut cache, soon);
        assert_eq!(jobs.iter().map(|job| job.path.clone()).collect::<Vec<_>>(), paths(&["/shelf"]));
        assert!(!jobs.into_iter().next().map(known_of).is_some_and(|known| known.probe));
        cache.land(Path::new("/shelf"), Checked::default(), soon);
        let later = begun + pace.lapse;
        cache.glance(&all, later, &pace);
        let job = cache.next(later, &pace).unwrap();
        assert!(job.path == Path::new("/shelf") && !known_of(job).probe);
        cache.land(Path::new("/shelf"), Checked::default(), later);
        cache.glance(&all, later, &pace);
        cache.glanced(&all, later, &pace);
        let job = cache.next(later, &pace).unwrap();
        assert!(job.path == Path::new("/shelf") && known_of(job).probe);
        assert!(cache.next(later, &pace).is_none());
    }

    #[test]
    fn a_repository_that_leaves_the_list_drops_its_queued_check() {
        let pace = Pace::default();
        let mut cache = shown(Instant::now());
        cache.list(paths(&["/a", "/b"]), 1, Instant::now(), &pace);
        assert_eq!(cache.pending(), 2);
        cache.list(paths(&["/a"]), 1, Instant::now(), &pace);
        assert_eq!(cache.pending(), 1);
        assert_eq!(started(&mut cache), paths(&["/a"]));
    }

    #[test]
    fn a_repository_that_leaves_the_list_stops_waiting_for_its_changes() {
        let mut cache = shown(Instant::now());
        let all = paths(&["/a", "/b"]);
        cache.list(all.clone(), 2, Instant::now(), &Pace::default());
        while !started(&mut cache).is_empty() {
            for path in &all {
                cache.land(path, Checked::default(), Instant::now());
            }
        }
        let gone = PathBuf::from("/b");
        cache.stir(&gone, Stir { bits: TREE, ask: paths(&["target"]), ..Stir::default() }, Instant::now());
        assert!(!cache.settled());
        cache.list(paths(&["/a"]), 1, Instant::now(), &Pace::default());
        assert!(cache.settled());
        cache.list(all, 2, Instant::now(), &Pace::default());
        assert_eq!(started(&mut cache), paths(&["/b"]));
    }

    #[test]
    fn visible_rows_go_first_and_no_more_than_three_run_at_once() {
        let mut cache = shown(Instant::now());
        let all = paths(&["/a", "/b", "/c", "/d", "/e", "/f", "/g"]);
        cache.members(all.clone(), Instant::now(), &Pace::default());
        cache.visible(paths(&["/e", "/f"]));
        assert_eq!(cache.pending(), 7);
        assert_eq!(started(&mut cache), paths(&["/e", "/f", "/a"]));
        assert_eq!((cache.limiter().running(), cache.limiter().peak()), (LIMIT, LIMIT));
        cache.visible(paths(&["/g"]));
        assert_eq!(started(&mut cache), Vec::<PathBuf>::new());
        cache.land(Path::new("/f"), Checked::default(), Instant::now());
        assert_eq!(started(&mut cache), paths(&["/g"]));
        cache.land(Path::new("/e"), Checked::default(), Instant::now());
        assert_eq!(started(&mut cache), paths(&["/b"]));
        assert!(cache.limiter().peak() <= LIMIT);
        cache.stop(Instant::now());
        cache.land(Path::new("/a"), Checked::default(), Instant::now());
        assert_eq!(started(&mut cache), Vec::<PathBuf>::new());
        assert_eq!(cache.pending(), 2);
        cache.limiter.cap = IDLE_LIMIT;
        cache.show(Instant::now(), &Pace::default());
        cache.members(all, Instant::now(), &Pace::default());
        cache.land(Path::new("/g"), Checked::default(), Instant::now());
        cache.land(Path::new("/b"), Checked::default(), Instant::now());
        assert_eq!(started(&mut cache).len(), 1);
    }

    #[test]
    fn a_checked_row_waits_for_the_next_showing_unless_it_is_refreshed() {
        let mut cache = shown(Instant::now());
        cache.members(paths(&["/a"]), Instant::now(), &Pace::default());
        let path = started(&mut cache).remove(0);
        cache.refresh(&path);
        cache.land(&path, Checked { state: Some(State::Missing), processes: 2, ..Checked::default() }, Instant::now());
        assert_eq!(cache.processes(), 2);
        assert_eq!(cache.record(&path).and_then(|record| record.state.clone()), Some(State::Missing));
        assert_eq!(started(&mut cache), paths(&["/a"]));
        cache.land(&path, Checked::default(), Instant::now());
        cache.members(paths(&["/a"]), Instant::now(), &Pace::default());
        cache.visible(paths(&["/a"]));
        assert_eq!(started(&mut cache), Vec::<PathBuf>::new());
        cache.show(Instant::now(), &Pace::default());
        cache.members(paths(&["/a"]), Instant::now(), &Pace::default());
        assert_eq!(started(&mut cache), paths(&["/a"]));
        cache.land(&path, Checked::default(), Instant::now());
        cache.refresh(&path);
        assert_eq!(started(&mut cache), paths(&["/a"]));
        assert_eq!(cache.record(&path).and_then(|record| record.state.clone()), Some(State::Missing));
    }

    fn known(record: Option<&Record>, probe: bool) -> Known {
        Known {
            repo: record.and_then(|record| record.repo.clone()),
            fingerprint: record.and_then(|record| record.fingerprint.clone()),
            summary: record.and_then(Record::summary).cloned(),
            pointing: record.and_then(|record| record.pointing),
            probe,
            untracked: true,
            failed: record.is_some_and(|record| record.failures > 0),
            slow_count: record.is_some_and(|record| record.slow_count),
        }
    }

    fn checked_now(f: &Fixture, record: &mut Record, probe: bool) -> usize {
        let checked = check(&f.dir, known(Some(record), probe), soon(), |_| Ok(f.repo.clone()));
        let processes = checked.processes;
        let mut cache = Cache::default();
        cache.records.insert(f.dir.clone(), Box::new(std::mem::take(record)));
        cache.limiter.running = 1;
        cache.land(&f.dir, checked, Instant::now());
        *record = *cache.records.remove(&f.dir).unwrap();
        processes
    }

    #[test]
    fn an_unchanged_repository_starts_no_process_until_it_changes_or_must_be_probed() {
        let f = Fixture::new();
        f.git(&["commit", "--allow-empty", "-qm", "Start"]);
        f.git(&["branch", "base"]);
        f.git(&["branch", "-q", "--set-upstream-to=base"]);
        let mut record = Record::default();
        assert_eq!(checked_now(&f, &mut record, false), 3);
        assert_eq!((record.probes, record.counts), (1, 1));
        assert_eq!(record.summary().map(Summary::branch).as_deref(), Some("main"));
        assert_eq!(checked_now(&f, &mut record, false), 0);
        assert_eq!(checked_now(&f, &mut record, false), 0);
        assert_eq!(record.probes, 1);
        fs::write(f.dir.join("draft.txt"), "draft\n").unwrap();
        f.git(&["add", "draft.txt"]);
        assert_eq!(checked_now(&f, &mut record, false), 1);
        assert_eq!(record.summary().map(|summary| summary.changes.staged), Some(1));
        assert_eq!(record.counts, 1);
        f.git(&["commit", "-qm", "Draft"]);
        assert_eq!(checked_now(&f, &mut record, false), 2);
        assert_eq!(record.summary().and_then(|summary| summary.commits.first()).map(|commit| commit.subject.as_str()), Some("Draft"));
        assert_eq!(record.counts, 2);
        assert_eq!(checked_now(&f, &mut record, true), 1);
        assert_eq!((record.probes, record.counts), (4, 2));
        let other = Fixture::new();
        let elsewhere = check(&other.dir, known(Some(&record), false), soon(), |_| Err("Not a repository".into()));
        assert_eq!((elsewhere.processes, elsewhere.state), (1, Some(State::Unopenable("Not a repository".into()))));
        let gone = check(&f.dir.join("gone"), known(Some(&record), false), soon(), |_| unreachable!());
        assert_eq!((gone.processes, gone.state), (0, Some(State::Missing)));
    }

    #[test]
    fn a_forced_check_sees_edited_files_and_a_lost_git_folder_reopens_the_repository() {
        let f = Fixture::new();
        f.git(&["commit", "--allow-empty", "-qm", "Start"]);
        let mut record = Record::default();
        assert_eq!(checked_now(&f, &mut record, false), 3);
        fs::write(f.dir.join("draft.txt"), "draft\n").unwrap();
        assert_eq!(checked_now(&f, &mut record, false), 0);
        assert_eq!(record.summary().map(Summary::changed).as_deref(), Some("Clean"));
        let mut cache = shown(Instant::now());
        cache.records.insert(f.dir.clone(), Box::new(record));
        cache.force(vec![f.dir.clone()]);
        let job = started_at(&mut cache, Instant::now()).remove(0);
        let path = job.path.clone();
        let forced = known_of(job);
        assert!(forced.probe && forced.untracked);
        let checked = check(&path, forced, soon(), |_| unreachable!());
        assert_eq!(checked.processes, 1);
        cache.land(&path, checked, Instant::now());
        assert_eq!(cache.record(&path).and_then(Record::summary).map(|summary| summary.changes.untracked), Some(1));

        let inner = f.dir.join("inner");
        fs::create_dir(&inner).unwrap();
        let named = ["-c", "user.name=Cedar", "-c", "user.email=cedar@example.invalid"];
        f.git(&["-C", inner.to_str().unwrap(), "init", "-q", "-b", "trunk"]);
        f.git(&[&named[..], &["-C", inner.to_str().unwrap(), "commit", "--allow-empty", "-qm", "Inner"]].concat());
        let open = |path: &Path| {
            let repo = f.open(path);
            crate::repos::own_root(&repo, path).map(|_| repo)
        };
        let first = check(&inner, known(None, false), soon(), open);
        let repo = first.repo.clone();
        assert_eq!(first.state.as_ref().and_then(|state| match state {
            State::Ready(summary) => Some(summary.branch()),
            _ => None,
        }), Some("trunk".to_owned()));
        fs::remove_dir_all(inner.join(".git")).unwrap();
        let stale = Known { repo, fingerprint: first.fingerprint, summary: None, pointing: None, probe: false, untracked: true, failed: false, slow_count: false };
        let after = check(&inner, stale, soon(), open);
        assert_eq!(after.processes, 1);
        assert!(matches!(after.state, Some(State::Unopenable(ref error)) if error.contains("not a repository of its own")), "{:?}", after.state);
    }

    #[test]
    fn a_check_that_never_answers_gives_its_place_back_once_and_waits_until_it_lands() {
        let begun = Instant::now();
        let mut cache = shown(begun);
        cache.members(paths(&["/a", "/b", "/c", "/d"]), Instant::now(), &Pace::default());
        assert_eq!(started(&mut cache), paths(&["/a", "/b", "/c"]));
        let a = PathBuf::from("/a");
        assert_eq!(cache.wake(begun, &Pace::default(), true), cache.record(&a).and_then(|record| record.flying));
        assert!(cache.record(&a).and_then(|record| record.flying).is_some_and(|expires| expires >= begun + DEADLINE + GRACE));
        cache.tick(begun + DEADLINE, &Pace::default(), true, &[]);
        assert_eq!(cache.limiter().running(), 3);
        cache.tick(begun + DEADLINE + GRACE + Duration::from_secs(1), &Pace::default(), true, &[]);
        assert_eq!(cache.record(&a).and_then(|record| record.state.clone()), Some(State::Unanswered));
        assert!(!cache.expire(&a));
        assert_eq!(cache.limiter().running(), 0);
        assert_eq!(started(&mut cache), paths(&["/d"]));
        let edited = begun + DEADLINE + GRACE + Duration::from_secs(2);
        cache.stir(&a, Stir { bits: TREE, ..Stir::default() }, edited);
        assert_eq!(cache.record(&a).and_then(|record| cache.due(&a, record, edited, &Pace::default(), true)), None);
        cache.show(Instant::now(), &Pace::default());
        cache.members(paths(&["/a", "/b", "/c", "/d"]), Instant::now(), &Pace::default());
        cache.force(paths(&["/a"]));
        assert!(!started(&mut cache).contains(&a));
        let running = cache.limiter().running();
        cache.land(&a, Checked { state: Some(State::Missing), ..Checked::default() }, Instant::now());
        assert_eq!(cache.limiter().running(), running);
        assert_eq!(cache.record(&a).and_then(|record| record.state.clone()), Some(State::Missing));
        cache.force(paths(&["/a"]));
        assert!(started(&mut cache).contains(&a));
        assert!(cache.limiter().peak() <= LIMIT);
    }

    #[test]
    fn a_failing_status_keeps_its_fingerprint_and_is_retried_after_a_growing_wait() {
        let pace = Pace::default();
        let begun = Instant::now();
        let f = Fixture::new();
        f.git(&["commit", "--allow-empty", "-qm", "Start"]);
        let start = String::from_utf8(f.git(&["rev-parse", "HEAD"])).unwrap().trim().to_owned();
        f.git(&["commit", "--allow-empty", "-qm", "Next"]);
        let object = f.dir.join(".git/objects").join(&start[..2]).join(&start[2..]);
        let saved = fs::read(&object).unwrap();
        fs::remove_file(&object).unwrap();
        let mut cache = shown(begun);
        cache.members(vec![f.dir.clone()], Instant::now(), &Pace::default());
        cache.swept = Some(begun + Duration::from_secs(3_600));
        let first = check(&f.dir, known_of(cache.next(begun, &pace).unwrap()), soon(), |_| Ok(f.repo.clone()));
        assert!(matches!(first.state, Some(State::Failed(_))), "{:?}", first.state);
        cache.land(&f.dir, first, begun);
        assert_eq!(cache.record(&f.dir).map(|record| (record.probes, record.failures)), Some((1, 1)));
        assert_eq!(cache.wake(begun, &pace, true), Some(begun + Duration::from_secs(60)));

        let swept_at = begun + Duration::from_secs(30);
        cache.sweep(swept_at);
        cache.swept = Some(begun + Duration::from_secs(3_600));
        let swept = known_of(cache.next(swept_at, &pace).unwrap());
        assert!(!swept.probe && swept.failed);
        let unchanged = check(&f.dir, swept, soon(), |_| unreachable!());
        assert_eq!((unchanged.processes, unchanged.probed), (0, false));
        cache.land(&f.dir, unchanged, swept_at);
        assert!(matches!(cache.record(&f.dir).and_then(|record| record.state.clone()), Some(State::Failed(_))));

        let retry = begun + Duration::from_secs(60);
        cache.tick(retry - Duration::from_secs(1), &pace, true, &[]);
        assert_eq!(cache.pending(), 0);
        cache.tick(retry, &pace, true, &[]);
        let retried = known_of(cache.next(retry, &pace).unwrap());
        assert!(retried.probe);
        let failed = check(&f.dir, retried, soon(), |_| unreachable!());
        cache.land(&f.dir, failed, retry);
        assert_eq!(cache.record(&f.dir).map(|record| (record.probes, record.failures)), Some((2, 2)));
        assert_eq!(cache.wake(retry, &pace, true), Some(retry + Duration::from_secs(120)));

        fs::write(&object, saved).unwrap();
        cache.force(vec![f.dir.clone()]);
        let fixed = check(&f.dir, known_of(cache.next(retry, &pace).unwrap()), soon(), |_| unreachable!());
        cache.land(&f.dir, fixed, retry);
        let record = cache.record(&f.dir).unwrap();
        assert_eq!((record.failures, record.summary().map(|summary| summary.commits.len())), (0, Some(2)));
        assert_eq!(cache.wake(retry, &pace, true), Some(retry + pace.stale));
    }

    fn landed_once(cache: &mut Cache, path: &Path, now: Instant, took: u64) {
        let job = cache.next(now, &Pace::default()).expect("a check");
        assert_eq!(job.path, path);
        cache.land(path, probed(took), now);
    }

    #[test]
    fn a_work_tree_change_waits_for_quiet_and_probes_while_a_git_change_only_compares_the_fingerprint() {
        let pace = Pace::default();
        let begun = Instant::now();
        let a = PathBuf::from("/a");
        let mut cache = shown(begun);
        cache.members(vec![a.clone()], Instant::now(), &Pace::default());
        landed_once(&mut cache, &a, begun, 10);
        let quiet = Duration::from_millis(250);
        let edited = begun + Duration::from_secs(2);
        cache.stir(&a, Stir { bits: TREE, ..Stir::default() }, edited);
        assert_eq!(cache.wake(edited, &pace, true), Some(edited + quiet));
        cache.tick(edited + quiet / 2, &pace, true, &[]);
        assert_eq!(cache.pending(), 0);
        cache.tick(edited + quiet, &pace, true, &[]);
        let job = cache.next(edited + quiet, &pace).unwrap();
        assert!(known_of(job).probe);
        let probe_started = edited + quiet;
        cache.land(&a, probed(10), probe_started);
        let moved = probe_started + Duration::from_millis(100);
        cache.stir(&a, Stir { bits: GIT, ..Stir::default() }, moved);
        assert_eq!(cache.wake(moved, &pace, true), Some(probe_started + Duration::from_secs(1)));
        cache.tick(probe_started + Duration::from_secs(1), &pace, true, &[]);
        assert!(!known_of(cache.next(probe_started + Duration::from_secs(1), &pace).unwrap()).probe);
        cache.land(&a, Checked::default(), probe_started + Duration::from_secs(1));

        let noisy = probe_started + Duration::from_secs(5);
        let mut clock = noisy;
        while clock < noisy + Duration::from_millis(1_900) {
            cache.stir(&a, Stir { bits: TREE, ..Stir::default() }, clock);
            cache.tick(clock, &pace, true, &[]);
            assert_eq!(cache.pending(), 0, "checked during the burst at {:?}", clock - noisy);
            clock += Duration::from_millis(100);
        }
        cache.tick(noisy + Duration::from_secs(2), &pace, true, &[]);
        assert_eq!(cache.pending(), 1);
    }

    #[test]
    fn the_fetch_lane_spreads_members_one_at_a_time_and_skips_the_library_held_repositories_and_sign_ins() {
        let pace = Pace::default();
        let begun = Instant::now();
        let wall = 1_800_000_000;
        let (a, b, library) = (Fixture::new(), Fixture::new(), Fixture::new());
        let mut cache = shown(begun);
        cache.list(vec![a.dir.clone(), b.dir.clone(), library.dir.clone()], 2, begun, &pace);
        while cache.next(begun, &pace).is_some() {}
        for f in [&a, &b, &library] {
            cache.land(&f.dir, Checked { repo: Some(f.repo.clone()), ..probed(12) }, begun);
        }
        let (common_a, common_b) = (a.repo.common_dir().to_owned(), b.repo.common_dir().to_owned());
        assert_eq!(cache.fetch_next(begun, wall, &[]), (None, None), "nothing is fetched until fetching is on");
        cache.lane.on = true;
        cache.lane.every = Some(Duration::from_secs(300));
        assert_eq!(cache.fetch_next(begun, wall, &[]), (Some((common_a.clone(), a.dir.clone())), None));
        cache.lane.running = Some(common_a.clone());
        cache.lane.started = Some(begun);
        assert_eq!(cache.fetch_next(begun, wall, &[]), (None, None), "one fetch at a time");
        cache.lane.running = None;
        cache.note_fetch(&common_a, Ok(()), begun, wall);
        let spread = begun + Duration::from_secs(150);
        assert_eq!(cache.fetch_next(begun, wall, &[]), (None, Some(spread)), "two repositories every five minutes start 150 s apart");
        let later = begun + Duration::from_secs(300);
        let (job, recheck) = cache.fetch_next(spread, wall + 150, &[b.dir.clone()]);
        assert_eq!((job, recheck), (None, Some(later)), "a repository held by a tab waits without waking the engine early");
        let merging = Summary { operation: Some(Operation { kind: Kind::Merge, branch: None, step: None }), ..summary() };
        let state = std::mem::replace(&mut cache.records.get_mut(&b.dir).unwrap().state, Some(State::Ready(merging)));
        assert_eq!(cache.fetch_next(spread, wall + 150, &[]), (None, Some(later)), "a stopped merge waits for its end, which the watcher reports");
        cache.records.get_mut(&b.dir).unwrap().state = state;
        cache.records.get_mut(&b.dir).unwrap().fetched = Some(wall + 1_000);
        assert_eq!(
            cache.fetch_next(spread, wall + 150, &[]).0,
            Some((common_b.clone(), b.dir.clone())),
            "a future filesystem timestamp does not delay a repository on every scheduler wake",
        );
        let asked = fetch::Trouble::SignIn { asked: fetch::Asked::Passphrase { key: "/k/id".into(), host: None } };
        cache.note_fetch(&common_b, Err(asked), spread, wall + 150);
        assert!(cache.record(&b.dir).is_some_and(|record| record.attention.counted(pace.confirm)), "a sign-in needs you at once");
        assert_eq!(cache.fetch_next(spread, wall + 150, &[]), (None, Some(begun + Duration::from_secs(300))), "only Library rows and a sign-in are left");
        cache.lane.retry.insert(common_b.clone());
        assert_eq!(cache.fetch_next(spread, wall + 150, &[]).0, Some((common_b.clone(), b.dir.clone())), "a retry after a sign-in goes at once");
        cache.lane.retry.clear();
        for _ in 0..3 {
            cache.note_fetch(&common_a, Err(fetch::Trouble::Offline { host: None }), spread, wall + 150);
        }
        assert_eq!(cache.fetch_next(spread, wall + 150, &[]), (None, Some(spread + fetch::PAUSE)), "three offline results pause fetching");
        assert!(library.dir.join(".git/FETCH_HEAD").metadata().is_err() && cache.fetched(&library.dir).is_none());
    }

    #[test]
    fn the_browser_s_server_leaves_a_fetch_that_is_due_on_both_sides_to_the_window() {
        let begun = Instant::now();
        let wall = 1_800_000_000;
        let trail = Fixture::new();
        let mut cache = shown(begun);
        cache.list(vec![trail.dir.clone()], 1, begun, &Pace::default());
        while cache.next(begun, &Pace::default()).is_some() {}
        cache.land(&trail.dir, Checked { repo: Some(trail.repo.clone()), ..probed(12) }, begun);
        cache.lane.on = true;
        cache.lane.every = Some(Duration::from_secs(60));
        let job = Some((trail.repo.common_dir().to_owned(), trail.dir.clone()));
        assert_eq!(crate::settings::tests::while_serving(|| cache.fetch_next(begun, wall, &[])), (job.clone(), None), "a repository never fetched goes at once");
        cache.records.get_mut(&trail.dir).unwrap().fetched = Some(wall);
        let later = |seconds| begun + Duration::from_secs(seconds);
        assert_eq!(cache.fetch_next(later(60), wall + 60, &[]), (job.clone(), None));
        assert_eq!(crate::settings::tests::while_serving(|| cache.fetch_next(later(60), wall + 60, &[])), (None, Some(later(90))));
        assert_eq!(crate::settings::tests::while_serving(|| cache.fetch_next(later(90), wall + 90, &[])), (job, None), "without a fetch of the window it is the server's turn");
        cache.records.get_mut(&trail.dir).unwrap().fetched = Some(wall + 61);
        assert_eq!(crate::settings::tests::while_serving(|| cache.fetch_next(later(90), wall + 90, &[])), (None, Some(later(151))), "the window's fetch counts for the server");
    }

    #[test]
    fn one_wake_time_covers_the_sweep_the_ten_minute_probe_and_slows_while_inactive() {
        let pace = Pace::default();
        let begun = Instant::now();
        let f = Fixture::new();
        f.git(&["commit", "--allow-empty", "-qm", "Start"]);
        let mut cache = shown(begun);
        cache.members(vec![f.dir.clone()], Instant::now(), &Pace::default());
        cache.next(begun, &pace).unwrap();
        cache.land(&f.dir, Checked { repo: Some(f.repo.clone()), ..probed(12) }, begun);
        assert_eq!(cache.places().len(), 1);
        assert_eq!(cache.wake(begun, &pace, true), Some(begun + pace.sweep));
        assert_eq!(cache.wake(begun, &pace, false), Some(begun + pace.idle_sweep));
        cache.tick(begun + pace.sweep, &pace, true, &[]);
        let swept = known_of(cache.next(begun + pace.sweep, &pace).unwrap());
        assert!(!swept.probe);
        cache.land(&f.dir, Checked { repo: Some(f.repo.clone()), ..Checked::default() }, begun + pace.sweep);
        cache.swept = Some(begun + pace.stale);
        assert_eq!(cache.wake(begun + pace.sweep, &pace, true), Some(begun + pace.stale));
        cache.tick(begun + pace.stale, &pace, true, &[]);
        assert!(known_of(cache.next(begun + pace.stale, &pace).unwrap()).probe);
        cache.land(&f.dir, Checked { repo: Some(f.repo.clone()), ..probed(12) }, begun + pace.stale);
        cache.swept = Some(begun + pace.idle_stale * 2);
        assert_eq!(cache.wake(begun + pace.stale, &pace, false), Some(begun + pace.stale + pace.idle_stale));
        cache.stop(begun + pace.stale);
        assert_eq!(cache.wake(begun + pace.stale, &pace, true), None);
    }

    #[test]
    fn a_new_showing_after_a_minute_unwatched_probes_again_and_a_quick_one_trusts_the_fingerprint() {
        let pace = Pace::default();
        let begun = Instant::now();
        let f = Fixture::new();
        let mut cache = shown(begun);
        cache.members(vec![f.dir.clone()], Instant::now(), &Pace::default());
        cache.next(begun, &pace).unwrap();
        cache.land(&f.dir, Checked { repo: Some(f.repo.clone()), ..probed(12) }, begun);
        cache.stop(begun);
        cache.show(begun + Duration::from_secs(30), &pace);
        cache.members(vec![f.dir.clone()], Instant::now(), &Pace::default());
        assert!(!known_of(cache.next(begun, &pace).unwrap()).probe);
        cache.land(&f.dir, Checked { repo: Some(f.repo.clone()), ..Checked::default() }, begun);
        cache.stop(begun + Duration::from_secs(40));
        cache.show(begun + Duration::from_secs(40) + pace.lapse, &pace);
        cache.members(vec![f.dir.clone()], Instant::now(), &Pace::default());
        assert!(known_of(cache.next(begun, &pace).unwrap()).probe);
    }

    #[test]
    fn a_repository_back_in_the_list_after_a_minute_elsewhere_probes_again_and_a_quick_return_trusts_the_fingerprint() {
        let pace = Pace::default();
        let begun = Instant::now();
        let (f, other) = (Fixture::new(), Fixture::new());
        let mut cache = shown(begun);
        cache.members(vec![f.dir.clone()], begun, &pace);
        cache.next(begun, &pace).unwrap();
        cache.land(&f.dir, Checked { repo: Some(f.repo.clone()), ..probed(12) }, begun);
        let away = begun + Duration::from_secs(5);
        cache.members(vec![other.dir.clone()], away, &pace);
        cache.next(away, &pace).unwrap();
        cache.land(&other.dir, Checked { repo: Some(other.repo.clone()), ..probed(12) }, away);
        assert!(cache.record(&f.dir).is_some_and(|record| !record.listed && record.lapsed == Some(away)));
        let back = away + Duration::from_secs(20);
        cache.members(vec![f.dir.clone(), other.dir.clone()], back, &pace);
        assert!(!known_of(cache.next(back, &pace).unwrap()).probe);
        cache.land(&f.dir, Checked { repo: Some(f.repo.clone()), ..Checked::default() }, back);
        assert_eq!(cache.next(back, &pace).map(|job| job.path), None);
        cache.members(vec![other.dir.clone()], back, &pace);
        cache.stop(back + Duration::from_secs(10));
        cache.show(back + Duration::from_secs(20), &pace);
        cache.members(vec![other.dir.clone()], back + Duration::from_secs(20), &pace);
        let job = cache.next(back + Duration::from_secs(20), &pace).unwrap();
        assert!(job.path == other.dir && !known_of(job).probe);
        cache.land(&other.dir, Checked { repo: Some(other.repo.clone()), ..Checked::default() }, back);
        let later = back + pace.lapse;
        cache.members(vec![other.dir.clone(), f.dir.clone()], later, &pace);
        let job = cache.next(later, &pace).unwrap();
        assert!(job.path == f.dir && known_of(job).probe);
    }

    #[test]
    fn two_slow_checks_bring_a_trial_without_untracked_files_and_a_stale_index_is_refreshed_once_when_safe() {
        let pace = Pace::default();
        let begun = Instant::now();
        let f = Fixture::new();
        f.git(&["commit", "--allow-empty", "-qm", "Start"]);
        let mut cache = shown(begun);
        cache.members(vec![f.dir.clone()], Instant::now(), &Pace::default());
        cache.swept = Some(begun + pace.stale);
        let land = |cache: &mut Cache, took: u64, untracked: bool, at: Instant| {
            let checked = Checked { repo: Some(f.repo.clone()), untracked, ..probed(took) };
            cache.land(&f.dir, checked, at);
        };
        cache.next(begun, &pace).unwrap();
        land(&mut cache, 120, true, begun);
        assert_eq!(cache.pending(), 0);
        cache.force(vec![f.dir.clone()]);
        cache.next(begun, &pace).unwrap();
        land(&mut cache, 118, true, begun);
        let trial = known_of(cache.next(begun, &pace).expect("a trial"));
        assert!(trial.probe && !trial.untracked);
        land(&mut cache, 110, false, begun);
        assert_eq!(cache.record(&f.dir).map(|record| record.health.index), Some(Index::Stale));
        let stirred = begun + Duration::from_secs(1);
        cache.stir(&f.dir, Stir { stirred: Some(stirred), ..Stir::default() }, stirred);
        assert_eq!(cache.wake(stirred, &pace, true), Some(stirred + pace.quiet));
        cache.tick(stirred + pace.quiet / 2, &pace, true, &[]);
        assert_eq!(cache.pending(), 0);
        let quiet = stirred + pace.quiet;
        cache.tick(quiet, &pace, true, std::slice::from_ref(&f.repo.root));
        assert_eq!(cache.pending(), 0);
        assert_eq!(cache.wake(quiet, &pace, true), Some(quiet + pace.quiet));
        fs::write(f.dir.join(".git/index.lock"), "").unwrap();
        cache.tick(quiet + pace.quiet, &pace, true, &[]);
        assert_eq!(cache.pending(), 0);
        fs::remove_file(f.dir.join(".git/index.lock")).unwrap();
        let later = quiet + pace.quiet * 2;
        cache.tick(later, &pace, true, &[]);
        let job = cache.next(later, &pace).expect("an index refresh");
        assert!(matches!(job.work, Work::Refresh(_)));
        assert_eq!(job.deadline, later + MENDING);
        assert_eq!(cache.wake(later, &pace, true), Some(later + MENDING + GRACE));
        cache.repaired(&f.dir, Err(crate::repository::UNANSWERED.to_owned()), 1, later, &pace);
        let record = cache.record(&f.dir).unwrap();
        assert_eq!((record.health.index, record.health.refreshes), (Index::Stale, 0));
        cache.tick(later + pace.quiet, &pace, true, &[]);
        assert_eq!(cache.pending(), 0);
        let again = later + pace.repair;
        cache.tick(again, &pace, true, &[]);
        let job = cache.next(again, &pace).expect("the refresh tried again");
        assert!(matches!(job.work, Work::Refresh(_)));
        cache.repaired(&f.dir, Ok(true), 1, again, &pace);
        let after = known_of(cache.next(again, &pace).expect("a check after the refresh"));
        assert!(after.probe && after.untracked);
        land(&mut cache, 15, true, again);
        let record = cache.record(&f.dir).unwrap();
        assert_eq!((record.health.index, record.health.refreshes, record.health.fastest), (Index::Normal, 1, Some(Duration::from_millis(15))));
        assert_eq!(cache.processes(), 2);
    }

    fn slow_twice(cache: &mut Cache, f: &Fixture, begun: Instant, trial: Option<u64>) {
        let pace = Pace::default();
        let land = |cache: &mut Cache, took: u64, untracked: bool| {
            let local = Summary { upstream: None, sync: None, ..summary() };
            let checked = Checked { repo: Some(f.repo.clone()), untracked, state: Some(State::Ready(local)), ..probed(took) };
            cache.land(&f.dir, checked, begun);
        };
        cache.next(begun, &pace).unwrap();
        land(cache, 120, true);
        cache.force(vec![f.dir.clone()]);
        cache.next(begun, &pace).unwrap();
        land(cache, 118, true);
        if let Some(took) = trial {
            cache.next(begun, &pace).expect("a trial");
            land(cache, took, false);
        }
    }

    fn broken(f: &Fixture, begun: Instant, trial: Option<u64>) -> Cache {
        f.git(&["commit", "--allow-empty", "-qm", "Start"]);
        let mut cache = shown(begun);
        cache.members(vec![f.dir.clone()], Instant::now(), &Pace::default());
        cache.swept = Some(begun + Duration::from_secs(3_600 * 24));
        slow_twice(&mut cache, f, begun, trial);
        cache
    }

    #[test]
    fn a_failing_check_in_untracked_mode_or_in_the_trial_waits_for_its_retry() {
        let pace = Pace::default();
        let begun = Instant::now();
        let f = Fixture::new();
        let mut cache = broken(&f, begun, Some(20));
        assert_eq!(cache.record(&f.dir).map(|record| record.health.index), Some(Index::Untracked));
        fs::write(f.dir.join(".git/index"), b"garbage").unwrap();
        let mut clock = begun + pace.untracked;
        for round in 1..=3 {
            cache.tick(clock, &pace, true, &[]);
            let job = cache.next(clock, &pace).expect("a check");
            let checked = check(&job.path.clone(), known_of(job), soon(), |_| unreachable!());
            assert!(matches!(checked.state, Some(State::Failed(_))), "{:?}", checked.state);
            cache.land(&f.dir, checked, clock);
            let wait = pace::retry(round);
            assert_eq!(cache.wake(clock, &pace, true), Some(clock + wait));
            cache.tick(clock + Duration::from_millis(5), &pace, true, &[]);
            assert_eq!(cache.pending(), 0);
            clock += wait;
        }
        assert_eq!(cache.processes(), 3);

        let gone = Fixture::new();
        let mut cache = broken(&gone, begun, Some(20));
        fs::remove_dir_all(gone.dir.join(".git")).unwrap();
        let clock = begun + pace.untracked;
        cache.tick(clock, &pace, true, &[]);
        let job = cache.next(clock, &pace).expect("the recount");
        let checked = check(&job.path.clone(), known_of(job), soon(), |_| Err("Not a repository".into()));
        assert!(matches!(checked.state, Some(State::Unopenable(_))), "{:?}", checked.state);
        cache.land(&gone.dir, checked, clock);
        assert_eq!(cache.wake(clock, &pace, true), Some(clock + pace.confirm));
        cache.tick(clock + Duration::from_millis(5), &pace, true, &[]);
        assert_eq!(cache.pending(), 0);
        let confirming = clock + pace.confirm;
        cache.tick(confirming, &pace, true, &[]);
        let job = cache.next(confirming, &pace).expect("the confirming check");
        let checked = check(&job.path.clone(), known_of(job), soon(), |_| Err("Not a repository".into()));
        cache.land(&gone.dir, checked, confirming);
        assert_eq!(cache.wake(confirming, &pace, true), Some(confirming + pace.unwatched));
        cache.tick(confirming + Duration::from_millis(5), &pace, true, &[]);
        assert_eq!(cache.pending(), 0);

        let trial = Fixture::new();
        let mut cache = broken(&trial, begun, None);
        assert_eq!(cache.record(&trial.dir).map(|record| record.health.index), Some(Index::Trial));
        fs::write(trial.dir.join(".git/index"), b"garbage").unwrap();
        let job = cache.next(begun, &pace).expect("the trial");
        let checked = check(&job.path.clone(), known_of(job), soon(), |_| unreachable!());
        cache.land(&trial.dir, checked, begun);
        assert!(cache.next(begun, &pace).is_none());
        assert_eq!(cache.record(&trial.dir).map(|record| record.health.index), Some(Index::Normal));
        assert_eq!(cache.wake(begun, &pace, true), Some(begun + pace::retry(1)));
        let swept = begun + Duration::from_secs(30);
        cache.sweep(swept);
        let job = known_of(cache.next(swept, &pace).expect("a sweep"));
        assert!(!job.probe && job.failed);
        assert_eq!(check(&trial.dir, job, soon(), |_| unreachable!()).processes, 0);
    }

    #[test]
    fn a_new_upstream_is_counted_against_the_new_one() {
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
        let mut record = Record::default();
        checked_now(&f, &mut record, false);
        assert_eq!(record.summary().and_then(|summary| summary.sync), Some((2, 0)));
        std::thread::sleep(Duration::from_millis(20));
        f.git(&["branch", "-q", "--set-upstream-to=other"]);
        assert_eq!(checked_now(&f, &mut record, false), 2);
        let summary = record.summary().unwrap();
        assert_eq!((summary.upstream.as_deref(), summary.sync, summary.sync()), (Some("other"), Some((2, 3)), "↑2 ↓3".to_owned()));
        assert_eq!(checked_now(&f, &mut record, false), 0);
    }

    #[test]
    fn questions_about_ignored_folders_wait_one_quiet_window_and_hold_back_the_check() {
        let pace = Pace::default();
        let begun = Instant::now();
        let f = Fixture::new();
        let mut cache = shown(begun);
        cache.members(vec![f.dir.clone()], Instant::now(), &Pace::default());
        cache.next(begun, &pace).unwrap();
        cache.land(&f.dir, Checked { repo: Some(f.repo.clone()), ..probed(10) }, begun);
        let built = begun + Duration::from_secs(3);
        cache.stir(&f.dir, Stir { ask: paths(&["target"]), stirred: Some(built), ..Stir::default() }, built);
        cache.stir(&f.dir, Stir { bits: TREE, ask: paths(&["target", "web"]), ..Stir::default() }, built);
        let quiet = Duration::from_millis(250);
        assert_eq!(cache.wake(built, &pace, true), Some(built + quiet));
        cache.tick(built + quiet, &pace, true, &[]);
        let job = cache.next(built + quiet, &pace).expect("a question");
        match job.work {
            Work::Ask(_, folders) => assert_eq!(folders, paths(&["target", "web"])),
            _ => panic!("expected a question first"),
        }
        assert_eq!(cache.record(&f.dir).map(|record| record.questions), Some(1));
        let answered = built + quiet + Duration::from_millis(10);
        cache.tick(answered + Duration::from_secs(5), &pace, true, &[]);
        assert_eq!(cache.pending(), 1);
        cache.learned(&f.dir, Stir::default(), answered);
        cache.tick(answered, &pace, true, &[]);
        assert!(known_of(cache.next(answered, &pace).expect("the held check")).probe);
    }

    #[test]
    fn signing_in_retries_saved_hosts_and_the_keys_unlocked_during_the_fetch() {
        let common = Path::new("/r/first/.git");
        let same_host = PathBuf::from("/r/same-host/.git");
        let same_key = PathBuf::from("/r/same-key/.git");
        let unrelated = PathBuf::from("/r/unrelated/.git");
        let mut cache = Cache::default();
        let waiting = |path: &Path, host: &str, key: &str| {
            let mut entry = fetch::Fetched::new(path);
            entry.note(Err(fetch::Trouble::SignIn { asked: fetch::Asked::Passphrase { key: key.into(), host: Some(host.into()) } }), 10);
            entry
        };
        let saved = [
            waiting(&same_host, "github.com", "/keys/other"),
            waiting(&same_key, "git.example", "/keys/shared"),
            waiting(&unrelated, "git.example", "/keys/other"),
        ];
        let saved = serde_json::from_value::<Vec<fetch::Fetched>>(serde_json::to_value(saved).unwrap()).unwrap();
        cache.lane.load(&saved, 20);
        let asked = fetch::Asked::HostKey { host: "github.com".into() };
        cache.signed_in(common, Some(&asked), &[PathBuf::from("/keys/shared")]);
        assert_eq!(cache.lane.retry, HashSet::from([same_host, same_key]));
    }

    #[test]
    fn thirty_checked_repositories_and_their_routes_hold_little_memory() {
        let fixtures: Vec<Fixture> = (0..30)
            .map(|_| {
                let f = Fixture::new();
                for subject in ["Lay out the trail map", "Mark the river crossings", "Add the ridge campsites"] {
                    f.git(&["commit", "--allow-empty", "-qm", subject]);
                }
                f
            })
            .collect();
        let pace = Pace::default();
        let now = Instant::now();
        let mut cache = shown(now);
        cache.members(fixtures.iter().map(|f| f.dir.clone()).collect(), Instant::now(), &Pace::default());
        while cache.pending() > 0 {
            let jobs = started_at(&mut cache, now);
            for job in jobs {
                let f = fixtures.iter().find(|f| f.dir == job.path).unwrap();
                let checked = check(&f.dir, known_of(job), soon(), |_| Ok(f.repo.clone()));
                cache.land(&f.dir, checked, now);
            }
        }
        assert!(cache.records.values().all(|record| record.summary().is_some_and(|summary| summary.commits.len() == 3)));
        assert_eq!(cache.wake(now, &pace, true), Some(now + pace.sweep));
        let listing = b"remote.origin.url\ngit@github.com:cedar/trail.git\0remote.origin.fetch\n+refs/heads/*:refs/remotes/origin/*\0".to_vec();
        for (index, f) in fixtures.iter().enumerate() {
            use std::os::unix::process::ExitStatusExt;
            let common = f.repo.common_dir().to_owned();
            let read = |_: &mut std::process::Command| Ok(std::process::Output { status: std::process::ExitStatus::from_raw(0), stdout: listing.clone(), stderr: Vec::new() });
            cache.lane.setups.insert(common.clone(), fetch::Setup::read(&f.repo, read).unwrap());
            let asked = fetch::Asked::Passphrase { key: "/Users/cedar/.ssh/id_ed25519".into(), host: Some("github.com".into()) };
            let result = if index % 3 == 0 { Err(fetch::Trouble::SignIn { asked }) } else { Ok(()) };
            cache.note_fetch(&common, result, now, 1_800_000_000);
        }
        assert!(cache.records.values().all(|record| record.fetch.is_some()) && cache.lane.history.len() == 30);
        let router = watcher::Router::new(&cache.places());
        let before = held();
        drop(cache);
        let records = before - held();
        let before = held();
        drop(router);
        let routes = before - held();
        assert!(records + routes < 30 * 5 * 1024, "{records} bytes for 30 fetched records and {routes} bytes for their routes");
    }

    #[test]
    fn the_row_texts_name_the_branch_sync_changes_and_operation() {
        let mut shown = summary();
        assert_eq!((shown.branch(), shown.sync(), shown.changed()), ("main".to_owned(), "Up to date".to_owned(), "Clean".to_owned()));
        assert_eq!(shown.tracking(), "Tracks origin/main, and matches it");
        assert_eq!(shown.detail(0)[..2], ["On branch main".to_owned(), "Tracks origin/main, and matches it".to_owned()]);
        shown.sync = Some((2, 0));
        assert_eq!(shown.sync(), "↑2");
        shown.sync = Some((1, 3));
        assert_eq!(shown.sync(), "↑1 ↓3");
        assert_eq!(shown.tracking(), "Tracks origin/main. 1 commit ahead and 3 commits behind");
        shown.sync = None;
        assert!(shown.gone());
        assert_eq!(shown.sync(), "Upstream gone");
        shown.place = Place::Unborn("main".into());
        assert!(!shown.gone());
        assert_eq!((shown.sync(), shown.tracking()), ("—".to_owned(), "Tracks origin/main. Nothing is committed here yet".to_owned()));
        shown.upstream = None;
        assert_eq!((shown.sync(), shown.tracking()), ("No upstream".to_owned(), "Tracks no remote branch".to_owned()));
        shown.place = Place::Branch("main".into());
        assert_eq!(shown.sync(), "No upstream");
        shown.changes = Changes { staged: 1, unstaged: 2, untracked: 1, conflicted: 0, paths: 4 };
        assert_eq!(shown.changed(), "4 changed");
        assert_eq!(shown.changes(), "1 staged, 2 unstaged and 1 untracked (a new folder counts once)");
        shown.changes.conflicted = 2;
        assert_eq!(shown.changed(), "2 conflicts");
        shown.place = Place::Detached(None);
        assert_eq!((shown.branch(), shown.sync()), ("Detached at 12345678".to_owned(), "—".to_owned()));
        shown.place = Place::Detached(Some("v2.3.0".into()));
        assert_eq!(shown.branch(), "Detached at v2.3.0");
        shown.place = Place::Unborn("main".into());
        assert_eq!(shown.branch(), "main, no commits yet");
        shown.place = Place::Detached(None);
        shown.operation = Some(Operation { kind: Kind::Rebase, branch: Some("fix/token-expiry".into()), step: Some((2, 5)) });
        assert_eq!(shown.branch(), "fix/token-expiry");
        assert_eq!(shown.checked_out(), None);
        let operation = shown.operation.clone().unwrap();
        assert_eq!(operation.title(), "Rebasing 2/5");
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

    #[test]
    fn the_notes_say_why_a_row_is_not_live_and_when_untracked_files_were_counted() {
        let now = Instant::now();
        let pace = Pace::default();
        let mut record = Record { listed: true, ..Record::default() };
        assert_eq!(
            record.notes(now, &pace),
            vec![format!("Not watched live: only {LIVE} repositories in collections are. Checked each time it is shown, and every 30 minutes.")]
        );
        record.library = true;
        assert_eq!(
            record.notes(now, &pace),
            vec!["Not watched live: the Library is checked each time it is shown. Add it to a collection to watch it live.".to_owned()]
        );
        record.library = false;
        record.live = true;
        record.health.index = Index::Untracked;
        record.health.counted = Some(now - Duration::from_secs(150));
        record.health.last = Some(Duration::from_millis(1_240));
        assert_eq!(
            record.notes(now, &pace),
            vec![
                "Finding untracked files is slow here, so they are counted every 10 minutes; last counted 2 minutes ago.".to_owned(),
                "Checking its status takes 1.2 s.".to_owned(),
            ]
        );
    }
}
