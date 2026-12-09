use crate::{
    auth::{OverviewAccount, OverviewAccounts},
    github::{RunState, overview::{Checks, RepositoryResult, Target, Unavailable}},
    repository::Repository,
};
use std::{
    collections::{BTreeMap, HashMap, HashSet, VecDeque},
    fs,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    sync::{Arc, atomic::{AtomicBool, Ordering}},
    time::{Duration, Instant},
};

pub(super) const EVERY: Duration = Duration::from_secs(5 * 60);
const RUNNING: Duration = Duration::from_secs(60);
const RUNNING_LIMIT: Duration = Duration::from_secs(30 * 60);
pub(super) const AFTER_CHANGE: Duration = Duration::from_secs(10);
const STALE: i64 = 15 * 60;
const NOTICE_LIMIT: usize = 256;

pub(super) struct Input {
    pub(super) repo: Repository,
    pub(super) branch: Option<String>,
    pub(super) upstream: Option<String>,
    pub(super) collections: Vec<u64>,
    pub(super) feature: Option<FeatureTarget>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct FeatureTarget {
    pub(crate) remote: String,
    pub(crate) branch: String,
    pub(crate) oid: Option<String>,
}

#[derive(Clone, Debug)]
pub(crate) struct Observation {
    pub(crate) branch: Option<String>,
    pub(crate) upstream: Option<String>,
    pub(crate) tracking: Option<String>,
    configuration: (Option<Stamp>, Option<Stamp>),
    pub(crate) remote: String,
    pub(crate) at: i64,
    pub(crate) result: RepositoryResult,
}

impl Observation {
    pub(crate) fn tab(repo: &Repository, branch: String, upstream: Option<String>, remote: String, pull: crate::github::overview::Pull) -> Self {
        let tracking = Some(branch.clone());
        Self {
            branch: Some(branch), upstream, tracking, configuration: config(repo),
            remote, at: crate::view::now(),
            result: RepositoryResult { pull: Some(pull), default_branch: None, unavailable: None },
        }
    }

    pub(super) fn matches_config(&self, repo: &Repository) -> bool {
        self.configuration == config(repo)
    }

    pub(crate) fn checks(&self) -> Option<&Checks> {
        self.result.pull.as_ref().and_then(|pull| pull.checks.as_ref()).or_else(|| {
            self.result.default_branch.as_ref().filter(|branch| self.tracking.as_deref() == Some(branch.branch.as_str())).and_then(|branch| branch.checks.as_ref())
        })
    }

    pub(crate) fn sha(&self) -> Option<&str> {
        self.result.pull.as_ref().filter(|pull| pull.checks.is_some()).map(|pull| pull.head_sha.as_str()).or_else(|| {
            self.result.default_branch.as_ref().filter(|branch| self.tracking.as_deref() == Some(branch.branch.as_str())).map(|branch| branch.oid.as_str())
        })
    }

    fn text(checks: &Checks) -> String {
        let total = checks.counts.total();
        match checks.state {
            RunState::Failed if checks.counts.failed == 0 => "Checks failed".to_owned(),
            RunState::Failed => {
                let failed = format!("{} of {total} checks failed", checks.counts.failed);
                if checks.failed_names.is_empty() { failed } else { format!("{failed} · {}", checks.failed_names.join(", ")) }
            }
            RunState::Running if checks.counts.running == 0 => "Checks running".to_owned(),
            RunState::Running => format!("{} of {total} checks running", checks.counts.running),
            RunState::Passed => format!("{} of {total} checks passed", checks.counts.passed),
            RunState::Skipped => "Checks skipped".to_owned(),
        }
    }

    pub(crate) fn checks_text(&self) -> Option<String> {
        self.checks().map(Self::text)
    }

    pub(crate) fn default_text(&self) -> Option<String> {
        let branch = self.result.default_branch.as_ref()?;
        let checks = branch.checks.as_ref()?;
        (self.tracking.as_deref() != Some(branch.branch.as_str())).then(|| format!("{} · {}", branch.branch, Self::text(checks)))
    }

    pub(crate) fn checks_page(&self) -> Option<String> {
        if let Some(pull) = self.result.pull.as_ref().filter(|pull| pull.checks.is_some()) {
            return Some(format!("{}/checks", pull.page));
        }
        if let Some(sha) = self.sha() {
            return Some(format!("https://github.com/{}/commit/{sha}/checks", self.remote));
        }
        self.result.pull.as_ref().map(|pull| format!("{}/checks", pull.page))
    }

    pub(crate) fn request_text(&self) -> Option<String> {
        let pull = self.result.pull.as_ref()?;
        let state = match pull.state {
            crate::github::PullState::Open => match self.checks().map(|checks| checks.state) {
                Some(RunState::Running) => "Running",
                Some(RunState::Failed) => "Failed",
                Some(RunState::Passed) => "Passed",
                _ => "Open",
            },
            crate::github::PullState::Draft => "Draft",
            crate::github::PullState::Merged => "Merged",
            crate::github::PullState::Closed => "Closed",
        };
        Some(format!("#{} {state}", pull.number))
    }

    pub(crate) fn stale(&self, now: i64) -> bool {
        now.saturating_sub(self.at) >= STALE
    }
}

#[derive(Default)]
pub(super) struct Poll {
    sources: HashMap<PathBuf, Sources>,
    retry: HashMap<OverviewAccount, i64>,
    clients: HashMap<OverviewAccount, crate::github::Client>,
}

#[derive(Default)]
pub(super) struct Lane {
    pub(super) replay: bool,
    pub(super) due: Option<Instant>,
    pub(super) running: bool,
    pub(super) round: u64,
    pub(super) cancel: Option<Arc<AtomicBool>>,
    pub(super) poll: Poll,
    watching: Option<Instant>,
    notified: VecDeque<(PathBuf, String)>,
    feature: FeatureLane,
}

#[derive(Default)]
struct FeatureLane {
    name: Option<String>,
    targets: BTreeMap<PathBuf, FeatureTarget>,
    observations: HashMap<PathBuf, Observation>,
    round: u64,
    due: Option<Instant>,
    watching: Option<Instant>,
}

impl Lane {
    pub(super) fn stop(&mut self) {
        self.round += 1;
        if let Some(cancel) = self.cancel.take() {
            cancel.store(true, Ordering::Relaxed);
        }
        self.running = false;
        self.due = None;
        self.watching = None;
        self.poll = Poll::default();
        self.feature = FeatureLane::default();
    }

    pub(super) fn earlier(&mut self, at: Instant) {
        self.due = Some(self.due.map_or(at, |earlier| earlier.min(at)));
    }

    pub(super) fn next_due(&self) -> Option<Instant> {
        self.due.into_iter().chain(self.feature.due).min()
    }

    pub(super) fn clear_due(&mut self) {
        self.due = None;
        self.feature.due = None;
    }

    pub(super) fn watch_feature(&mut self, name: Option<&str>, mut targets: BTreeMap<PathBuf, FeatureTarget>, now: Instant) -> bool {
        if name.is_none() {
            targets.clear();
        }
        let feature = &mut self.feature;
        let changed = feature.name.as_deref() != name;
        if !changed && feature.targets == targets {
            return false;
        }
        if changed {
            feature.round = feature.round.wrapping_add(1);
            feature.name = name.map(str::to_owned);
            feature.observations.clear();
            feature.watching = None;
            feature.due = None;
        } else {
            feature.observations.retain(|path, _| matches!((feature.targets.get(path), targets.get(path)), (Some(old), Some(new)) if old == new));
        }
        if targets.is_empty() {
            feature.due = None;
        } else if changed || targets.iter().any(|(path, target)| feature.targets.get(path) != Some(target)) {
            let due = now + Duration::from_secs(1);
            feature.due = Some(feature.due.map_or(due, |pending| pending.min(due)));
        }
        feature.targets = targets;
        true
    }

    pub(super) fn feature_round(&self) -> u64 {
        self.feature.round
    }

    pub(super) fn feature_target(&self, path: &Path) -> Option<&FeatureTarget> {
        self.feature.targets.get(path)
    }

    pub(super) fn feature_hosting(&self, path: &Path, name: &str) -> Option<&Observation> {
        (self.feature.name.as_deref() == Some(name)).then(|| self.feature.observations.get(path)).flatten()
    }

    pub(super) fn remove_feature(&mut self, path: &Path) {
        self.feature.targets.remove(path);
        self.feature.observations.remove(path);
        if self.feature.targets.is_empty() {
            self.feature.due = None;
        }
    }

    pub(super) fn land_feature(&mut self, round: u64, rows: Vec<FeatureResult>, now: Instant, wall: i64, valid: impl Fn(&Path, &Observation) -> bool) {
        let feature = &mut self.feature;
        if feature.round != round || feature.name.is_none() {
            return;
        }
        for FeatureResult { path, target, mut observed } in rows {
            if feature.targets.get(&path) != Some(&target) || !valid(&path, &observed) {
                continue;
            }
            if observed.result.pull.is_none() && observed.result.unavailable == Some(Unavailable::Response) && feature.observations.contains_key(&path) {
                continue;
            }
            observed.result.default_branch = None;
            feature.observations.insert(path, observed);
        }
        let running = feature.observations.values().any(|row| !row.stale(wall) && row.checks().is_some_and(|checks| checks.state == RunState::Running));
        if running && now.saturating_duration_since(*feature.watching.get_or_insert(now)) < RUNNING_LIMIT {
            let due = now + RUNNING;
            feature.due = Some(feature.due.map_or(due, |pending| pending.min(due)));
        } else if !running {
            feature.watching = None;
        }
    }

    pub(super) fn settled(&mut self, now: Instant, running: bool) {
        let every = if running && now.saturating_duration_since(*self.watching.get_or_insert(now)) < RUNNING_LIMIT {
            RUNNING
        } else {
            if !running {
                self.watching = None;
            }
            EVERY
        };
        self.earlier(now + every);
    }

    pub(super) fn first_failure(&mut self, path: &Path, sha: &str) -> bool {
        if self.notified.iter().any(|(repo, noted)| repo == path && noted == sha) {
            return false;
        }
        if self.notified.len() >= NOTICE_LIMIT {
            self.notified.pop_front();
        }
        self.notified.push_back((path.to_owned(), sha.to_owned()));
        true
    }
}

#[derive(Clone, Debug)]
struct Address {
    remote: String,
    url: String,
    owner: String,
    name: String,
}

type Stamp = (i64, i64, u64, u64);

fn stamp(path: &Path) -> Option<Stamp> {
    let meta = fs::metadata(path).ok()?;
    Some((meta.mtime(), meta.mtime_nsec(), meta.size(), meta.ino()))
}

fn config(repo: &Repository) -> (Option<Stamp>, Option<Stamp>) {
    (stamp(&repo.common_dir().join("config")), stamp(&repo.git_dir().join("config.worktree")))
}

struct Pending {
    path: PathBuf,
    target: Target,
    observed: Observation,
    feature: Option<FeatureTarget>,
}

pub(super) struct FeatureResult {
    path: PathBuf,
    target: FeatureTarget,
    observed: Observation,
}

#[derive(Default)]
pub(super) struct Landed {
    pub(super) checkouts: Vec<(PathBuf, Observation)>,
    pub(super) features: Vec<FeatureResult>,
}

impl Landed {
    fn push(&mut self, row: Pending) {
        let Pending { path, observed, feature, .. } = row;
        if let Some(target) = feature {
            self.features.push(FeatureResult { path, target, observed });
        } else {
            self.checkouts.push((path, observed));
        }
    }
}

fn aliases(rows: &[Pending]) -> (Vec<Target>, Vec<usize>) {
    let mut ordered = Vec::new();
    let mut indices = HashMap::new();
    let deliveries = rows.iter().map(|row| {
        let target = &row.target;
        let key = (target.owner.to_ascii_lowercase(), target.name.to_ascii_lowercase(), target.branch.as_deref());
        *indices.entry(key).or_insert_with(|| {
            ordered.push(target.clone());
            ordered.len() - 1
        })
    }).collect();
    (ordered, deliveries)
}

struct Sources {
    stamp: (Option<Stamp>, Option<Stamp>),
    addresses: Vec<Address>,
}

impl Poll {
    fn source(&mut self, repo: &Repository, upstream: Option<&str>, exact: Option<&str>) -> Option<&Address> {
        let dir = repo.git_dir();
        let seen = config(repo);
        let source = self.sources.entry(dir.to_owned()).or_insert_with(|| Sources { stamp: (None, None), addresses: Vec::new() });
        if source.stamp != seen || seen.0.is_none() {
            source.stamp = seen;
            source.addresses = crate::remotes::addresses(repo).unwrap_or_default().into_iter().filter_map(|(remote, address)| {
                let url = address.single()?.to_owned();
                let Target { owner, name, .. } = Target::from_remote(&url, None)?;
                Some(Address { remote, url, owner, name })
            }).collect();
        }
        if let Some(remote) = exact {
            return source.addresses.iter().find(|address| address.remote == remote);
        }
        source.addresses.iter().filter(|address| upstream.is_some_and(|upstream| {
            upstream.strip_prefix(&address.remote).is_some_and(|rest| rest.starts_with('/'))
        })).max_by_key(|address| address.remote.len()).or_else(|| {
            source.addresses.iter().find(|address| address.remote == "origin").or_else(|| {
                (source.addresses.len() == 1).then(|| source.addresses.first()).flatten()
            })
        })
    }

    pub(super) fn gather(&mut self, inputs: Vec<Input>, now: i64, cancel: &AtomicBool) -> Landed {
        let Ok(accounts) = OverviewAccounts::read() else { return Landed::default() };
        let active = accounts.active();
        self.sources.retain(|dir, _| inputs.iter().any(|input| input.repo.git_dir() == dir));
        let mut collected = HashMap::<u64, HashSet<OverviewAccount>>::new();
        let mut targets = Vec::new();
        for input in inputs.into_iter().take_while(|_| !cancel.load(Ordering::Relaxed)) {
            let checkout = self.source(&input.repo, input.upstream.as_deref(), None).cloned();
            let feature = input.feature.as_ref().and_then(|feature| self.source(&input.repo, None, Some(&feature.remote))).cloned();
            let mut destinations = Vec::new();
            for (address, feature) in [(checkout, None), (feature, input.feature.clone())] {
                let Some(address) = address else { continue };
                let account = accounts.bound(&input.repo, &address.remote, &address.url);
                if let Some(account) = &account && feature.is_none() {
                    for id in &input.collections {
                        collected.entry(*id).or_default().insert(account.clone());
                    }
                }
                destinations.push((address, account, feature));
            }
            targets.push((input, destinations));
        }
        let mut batches = HashMap::<OverviewAccount, Vec<Pending>>::new();
        let mut found = Landed::default();
        for (input, destinations) in targets {
            let configuration = config(&input.repo);
            let inferred: HashSet<&OverviewAccount> = input.collections.iter().filter_map(|id| collected.get(id)).flatten().collect();
            let inferred = match inferred.len() {
                0 => active.clone(),
                1 => inferred.into_iter().next().cloned(),
                _ => None,
            };
            for (address, account, feature) in destinations {
                let tracking = if let Some(feature) = &feature {
                    Some(feature.branch.clone())
                } else {
                    input.upstream.as_deref().and_then(|upstream| upstream.strip_prefix(&address.remote)?.strip_prefix('/'))
                        .map(str::to_owned).or_else(|| input.branch.clone())
                };
                let target = Target { owner: address.owner, name: address.name, branch: tracking.clone() };
                let observed = Observation {
                    branch: input.branch.clone(), upstream: input.upstream.clone(), tracking, configuration,
                    remote: format!("{}/{}", target.owner, target.name), at: now,
                    result: RepositoryResult { pull: None, default_branch: None, unavailable: Some(Unavailable::Access) },
                };
                let row = Pending { path: input.repo.root.clone(), target, observed, feature };
                if let Some(account) = account.or_else(|| inferred.clone()) {
                    batches.entry(account).or_default().push(row);
                } else {
                    found.push(row);
                }
            }
        }
        self.clients.retain(|account, _| batches.contains_key(account));
        self.retry.retain(|account, at| *at > now && batches.contains_key(account));
        for (account, rows) in batches {
            if cancel.load(Ordering::Relaxed) {
                break;
            }
            if self.retry.contains_key(&account) {
                continue;
            }
            let (ordered, deliveries) = aliases(&rows);
            let results = match accounts.connect(&account, self.clients.get(&account).cloned()) {
                Ok(Some(connection)) => {
                    self.clients.entry(account.clone()).or_insert_with(|| connection.client.clone());
                    match connection.client.overview(&connection.token, &ordered) {
                        Ok(batch) => {
                            if let Some(retry) = batch.retry_at {
                                self.retry.insert(account, retry.max(now + 60));
                            }
                            batch.repositories
                        }
                        Err(error) => {
                            let unavailable = match error {
                                crate::github::Error::Unauthorized(_) | crate::github::Error::Denied(_) => Unavailable::Access,
                                _ => Unavailable::Response,
                            };
                            vec![RepositoryResult { pull: None, default_branch: None, unavailable: Some(unavailable) }; ordered.len()]
                        }
                    }
                }
                _ => vec![RepositoryResult { pull: None, default_branch: None, unavailable: Some(Unavailable::Access) }; ordered.len()],
            };
            for (mut row, index) in rows.into_iter().zip(deliveries) {
                if let Some(result) = results.get(index).cloned() {
                    row.observed.result = result;
                    found.push(row);
                }
            }
        }
        found
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn read_only_hosting_recognises_github_ssh_and_https() {
        let expected = Some(("cedar".to_owned(), "map".to_owned()));
        for address in ["https://github.com/cedar/map.git", "git@github.com:cedar/map.git", "ssh://git@github.com/cedar/map.git"] {
            assert_eq!(Target::from_remote(address, None).map(|result| (result.owner, result.name)), expected);
        }
        for address in ["git@github.com.example.org:cedar/map.git", "git@github.com:cedar/map?token", "/home/github.com/cedar/map", "ssh://git@github.com/../map"] {
            assert_eq!(Target::from_remote(address, None), None);
        }
    }

    fn feature(branch: &str, oid: &str) -> FeatureTarget {
        FeatureTarget { remote: "origin".into(), branch: branch.into(), oid: Some(oid.into()) }
    }

    fn observed(branch: &str) -> Observation {
        Observation {
            branch: Some("main".into()), upstream: None, tracking: Some(branch.into()),
            configuration: (None, None), remote: "cedar/map".into(), at: 100,
            result: RepositoryResult::default(),
        }
    }

    #[test]
    fn checkout_and_feature_share_a_query_alias_when_they_watch_the_same_branch() {
        let pending = |owner: &str, branch: &str, feature| Pending {
            path: PathBuf::from("/r/map"),
            target: Target { owner: owner.into(), name: "map".into(), branch: Some(branch.into()) },
            observed: observed(branch), feature,
        };
        let rows = [pending("cedar", "main", None), pending("Cedar", "main", Some(feature("main", "one"))), pending("cedar", "feature/map", Some(feature("feature/map", "two")))];
        let (targets, deliveries) = aliases(&rows);
        assert_eq!(targets.len(), 2);
        assert_eq!(deliveries, [0, 0, 1]);
        let mut landed = Landed::default();
        for row in rows {
            landed.push(row);
        }
        assert_eq!(landed.checkouts.len(), 1);
        assert_eq!(landed.features.len(), 2);
    }

    #[test]
    fn switching_features_drops_old_callbacks_and_hiding_cancels_extra_due_work() {
        let mut lane = Lane::default();
        let now = Instant::now();
        let root = PathBuf::from("/r/map");
        let target = feature("feature/map", "one");
        let targets = BTreeMap::from([(root.clone(), target.clone())]);
        let row = || FeatureResult { path: root.clone(), target: target.clone(), observed: observed("feature/map") };
        lane.watch_feature(Some("feature/map"), targets.clone(), now);
        assert_eq!(lane.next_due(), Some(now + Duration::from_secs(1)));
        let old = lane.feature_round();
        lane.watch_feature(Some("different"), BTreeMap::new(), now);
        lane.watch_feature(Some("feature/map"), targets, now);
        lane.land_feature(old, vec![row()], now, 100, |_, _| true);
        assert!(lane.feature_hosting(&root, "feature/map").is_none());
        lane.land_feature(lane.feature_round(), vec![row()], now, 100, |_, _| true);
        assert_eq!(lane.feature_hosting(&root, "feature/map").unwrap().tracking.as_deref(), Some("feature/map"));
        let current = lane.feature_round();
        lane.watch_feature(Some("feature/map"), BTreeMap::from([(root.clone(), feature("feature/map", "two"))]), now);
        lane.land_feature(current, vec![row()], now, 100, |_, _| true);
        assert!(lane.feature_hosting(&root, "feature/map").is_none());
        lane.earlier(now + EVERY);
        lane.watch_feature(None, BTreeMap::new(), now);
        assert!(lane.feature_target(&root).is_none());
        assert_eq!(lane.next_due(), Some(now + EVERY));
    }
}
