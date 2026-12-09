use crate::{
    auth::{OverviewAccount, OverviewAccounts},
    github::{RunState, overview::{Checks, RepositoryResult, Target, Unavailable}},
    repository::Repository,
};
use std::{
    collections::{HashMap, HashSet, VecDeque},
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
    }

    pub(super) fn earlier(&mut self, at: Instant) {
        self.due = Some(self.due.map_or(at, |earlier| earlier.min(at)));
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
}

struct Sources {
    stamp: (Option<Stamp>, Option<Stamp>),
    addresses: Vec<Address>,
}

impl Poll {
    fn source(&mut self, repo: &Repository, upstream: Option<&str>) -> Option<&Address> {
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
        source.addresses.iter().filter(|address| upstream.is_some_and(|upstream| {
            upstream.strip_prefix(&address.remote).is_some_and(|rest| rest.starts_with('/'))
        })).max_by_key(|address| address.remote.len()).or_else(|| {
            source.addresses.iter().find(|address| address.remote == "origin").or_else(|| {
                (source.addresses.len() == 1).then(|| source.addresses.first()).flatten()
            })
        })
    }

    pub(super) fn gather(&mut self, inputs: Vec<Input>, now: i64, cancel: &AtomicBool) -> Vec<(PathBuf, Observation)> {
        let Ok(accounts) = OverviewAccounts::read() else { return Vec::new() };
        let active = accounts.active();
        self.sources.retain(|dir, _| inputs.iter().any(|input| input.repo.git_dir() == dir));
        let mut collected = HashMap::<u64, HashSet<OverviewAccount>>::new();
        let targets: Vec<_> = inputs.into_iter().take_while(|_| !cancel.load(Ordering::Relaxed)).filter_map(|input| {
            let address = self.source(&input.repo, input.upstream.as_deref())?.clone();
            let account = accounts.bound(&input.repo, &address.remote, &address.url);
            if let Some(account) = &account {
                for id in &input.collections {
                    collected.entry(*id).or_default().insert(account.clone());
                }
            }
            Some((input, address, account))
        }).collect();
        let mut batches = HashMap::<OverviewAccount, Vec<Pending>>::new();
        let mut found = Vec::new();
        for (input, address, account) in targets {
            let tracking = input.upstream.as_deref().and_then(|upstream| {
                upstream.strip_prefix(&address.remote)?.strip_prefix('/')
            }).map(str::to_owned).or_else(|| input.branch.clone());
            let target = Target { owner: address.owner, name: address.name, branch: tracking.clone() };
            let remote = format!("{}/{}", target.owner, target.name);
            let configuration = config(&input.repo);
            let inferred: HashSet<&OverviewAccount> = input.collections.iter().filter_map(|id| collected.get(id)).flatten().collect();
            let account = account.or_else(|| match inferred.len() {
                0 => active.clone(),
                1 => inferred.into_iter().next().cloned(),
                _ => None,
            });
            let observed = Observation {
                branch: input.branch, upstream: input.upstream, tracking, configuration, remote, at: now,
                result: RepositoryResult { pull: None, default_branch: None, unavailable: Some(Unavailable::Access) },
            };
            match account {
                Some(account) => batches.entry(account).or_default().push(Pending { path: input.repo.root, target, observed }),
                None => found.push((input.repo.root, observed)),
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
            let mut ordered = Vec::<Target>::new();
            let mut indices = HashMap::<Target, usize>::new();
            for Pending { target, .. } in &rows {
                indices.entry(target.clone()).or_insert_with(|| {
                    ordered.push(target.clone());
                    ordered.len() - 1
                });
            }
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
            for Pending { path, target, mut observed } in rows {
                if let Some(result) = indices.get(&target).and_then(|index| results.get(*index)).cloned() {
                    observed.result = result;
                    found.push((path, observed));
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
}
