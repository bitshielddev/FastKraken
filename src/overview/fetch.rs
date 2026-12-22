use crate::{
    askpass::{self, Question},
    explain::{self, Cause},
    repository::{self, Repository},
    storage,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    cmp::Reverse,
    collections::{HashMap, HashSet},
    fs,
    os::unix::{ffi::OsStrExt, fs::MetadataExt},
    path::{Path, PathBuf},
    process::{Command, Output},
    sync::{Arc, atomic::AtomicBool},
    time::{Duration, Instant},
};

pub(crate) const SPACING: Duration = Duration::from_secs(10);
pub(crate) const PAUSE: Duration = Duration::from_secs(5 * 60);
pub(crate) const IDLE_AFTER: Duration = Duration::from_secs(30 * 60);
pub(crate) const IDLE_SLOWER: u32 = 4;
pub(crate) const OFFLINE_ROW: u32 = 3;
pub(crate) const STALE: i64 = 3_600;
pub(crate) const BEHIND_THE_WINDOW: i64 = 30;
pub(crate) const KEPT: usize = 400;
pub(crate) const QUIET: Duration = Duration::from_secs(10 * 60);
const SAID: usize = 160;

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "need", rename_all = "lowercase")]
pub(crate) enum Asked {
    Passphrase {
        key: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        host: Option<String>,
    },
    Password { address: String, host: String },
    Username { address: String, host: String },
    Refused { host: String },
    #[serde(rename = "hostkey")]
    HostKey { host: String },
    Key { host: String },
    Answer { text: String },
}

impl Asked {
    pub(crate) fn host(&self) -> Option<&str> {
        match self {
            Self::Password { host, .. } | Self::Username { host, .. } | Self::Refused { host } | Self::HostKey { host } | Self::Key { host } => Some(host),
            Self::Passphrase { host, .. } => host.as_deref(),
            Self::Answer { .. } => None,
        }
    }

    pub(crate) fn key(&self) -> Option<&str> {
        match self {
            Self::Passphrase { key, .. } => Some(key),
            _ => None,
        }
    }

    pub(crate) fn reason(&self) -> String {
        match self {
            Self::Passphrase { .. } => "Needs your SSH key passphrase".to_owned(),
            Self::Password { host, .. } | Self::Refused { host } => format!("Needs your password for {host}"),
            Self::Username { host, .. } => format!("Needs a sign-in to {host}"),
            Self::HostKey { host } => format!("Needs you to trust {host}"),
            Self::Key { host } => format!("Needs an SSH key {host} accepts"),
            Self::Answer { .. } => "Needs an answer from you".to_owned(),
        }
    }

    pub(crate) fn said(&self) -> String {
        match self {
            Self::Passphrase { key, .. } => format!("ssh asked for the passphrase for key '{}'.", super::rank::homely(Path::new(key))),
            Self::Password { address, .. } => format!("Git asked for the password for '{address}'."),
            Self::Username { address, .. } => format!("Git asked for a username and password for '{address}'."),
            Self::Refused { host } => format!("{host} refused the saved password."),
            Self::HostKey { host } => format!("ssh met a new host key for {host} and asked whether to trust it."),
            Self::Key { host } => format!("{host} accepted none of the SSH keys ssh offered."),
            Self::Answer { text } => format!("Git asked: {text}"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub(crate) enum Trouble {
    #[serde(rename = "signin")]
    SignIn { asked: Asked },
    Offline {
        #[serde(default)]
        host: Option<String>,
    },
    Failed { said: String },
}

impl Trouble {
    pub(crate) fn asked(&self) -> Option<&Asked> {
        match self {
            Self::SignIn { asked } => Some(asked),
            _ => None,
        }
    }

    pub(crate) fn same_kind(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::SignIn { asked }, Self::SignIn { asked: other }) => asked == other,
            (Self::Offline { .. }, Self::Offline { .. }) | (Self::Failed { .. }, Self::Failed { .. }) => true,
            _ => false,
        }
    }

    pub(crate) fn reason(&self) -> String {
        match self {
            Self::SignIn { asked } => asked.reason(),
            Self::Offline { host: Some(host) } => format!("Can't reach {host}"),
            Self::Offline { host: None } => "Can't reach the remote".to_owned(),
            Self::Failed { said } => format!("Fetch keeps failing: {said}"),
        }
    }

    pub(crate) fn sentence(&self) -> String {
        match self {
            Self::SignIn { asked } => asked.said(),
            Self::Offline { host: Some(host) } => format!("The last fetch could not reach {host}."),
            Self::Offline { host: None } => "The last fetch could not reach the remote.".to_owned(),
            Self::Failed { said } => format!("The last fetch failed: {said}"),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Fetched {
    pub(crate) dir: Vec<u8>,
    #[serde(deserialize_with = "storage::lenient")]
    pub(crate) at: Option<i64>,
    #[serde(deserialize_with = "storage::lenient")]
    pub(crate) tried: Option<i64>,
    #[serde(deserialize_with = "storage::lenient", skip_serializing_if = "Option::is_none")]
    pub(crate) trouble: Option<Trouble>,
    #[serde(deserialize_with = "storage::lenient")]
    pub(crate) failures: u32,
    #[serde(deserialize_with = "storage::lenient")]
    pub(crate) noted: i64,
}

impl Fetched {
    pub(crate) fn new(dir: &Path) -> Self {
        Self { dir: dir.as_os_str().as_bytes().to_vec(), ..Self::default() }
    }

    pub(crate) fn path(&self) -> PathBuf {
        PathBuf::from(std::ffi::OsStr::from_bytes(&self.dir))
    }

    pub(crate) fn last(&self) -> Option<i64> {
        self.tried.max(self.at)
    }

    pub(crate) fn needs_sign_in(&self) -> bool {
        matches!(self.trouble, Some(Trouble::SignIn { .. }))
    }

    pub(crate) fn stale(&self, now: i64) -> bool {
        self.trouble.is_some() || self.at.is_some_and(|at| now - at > STALE)
    }

    pub(crate) fn note(&mut self, result: Result<(), Trouble>, wall: i64) -> bool {
        self.tried = Some(wall);
        self.noted = wall;
        match result {
            Ok(()) => {
                self.at = Some(wall);
                self.failures = 0;
                self.trouble.take().is_some()
            }
            Err(trouble) => {
                self.failures = self.failures.saturating_add(1);
                let changed = self.trouble.as_ref().is_none_or(|before| !before.same_kind(&trouble));
                self.trouble = Some(trouble);
                changed
            }
        }
    }

    pub(crate) fn outside(&mut self, mtime: i64, wall: i64) -> bool {
        if mtime > wall || self.tried.is_some_and(|tried| mtime <= tried) || self.at.is_some_and(|at| mtime <= at) {
            return false;
        }
        self.at = Some(mtime);
        self.noted = wall;
        self.failures = 0;
        self.trouble.take().is_some()
    }
}

fn local_day_and_clock(time: i64) -> Option<((i32, i32), String)> {
    let seconds = time as libc::time_t;
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    if unsafe { libc::localtime_r(&seconds, &mut tm) }.is_null() {
        return None;
    }
    Some(((tm.tm_year, tm.tm_yday), format!("{:02}:{:02}", tm.tm_hour, tm.tm_min)))
}

pub(crate) fn as_of(entry: Option<&Fetched>, now: i64) -> Option<String> {
    let entry = entry?;
    let Some(at) = entry.at else {
        return entry.trouble.is_some().then(|| "but no fetch has reached the remote yet".to_owned());
    };
    match (local_day_and_clock(at), local_day_and_clock(now)) {
        (Some((day, clock)), Some((today, _))) if day == today => Some(format!("as of the fetch at {clock}")),
        _ => Some(format!("as of the fetch on {}", crate::dates::short(at))),
    }
}

pub(crate) fn unfetched(entry: Option<&Fetched>) -> bool {
    entry.is_some_and(|entry| entry.at.is_none() && super::rank::troubled(Some(entry)).is_some())
}

pub(crate) fn listed(history: &HashMap<PathBuf, Arc<Fetched>>) -> Vec<Fetched> {
    let mut list: Vec<Fetched> = history.values().map(|entry| Fetched::clone(entry)).collect();
    list.sort_by(|one, other| other.noted.cmp(&one.noted).then_with(|| one.dir.cmp(&other.dir)));
    list.truncate(KEPT);
    list
}

pub(crate) fn merged(ours: &Value, theirs: &Value) -> Value {
    let (Some(ours), Some(theirs)) = (ours.as_array(), theirs.as_array()) else { return ours.clone() };
    let noted = |entry: &Value| entry.get("noted").and_then(Value::as_i64).unwrap_or(0);
    let mut kept: Vec<Value> = Vec::new();
    for entry in theirs.iter().chain(ours) {
        let Some(dir) = entry.get("dir").filter(|dir| dir.is_array()) else { continue };
        match kept.iter().position(|other| other.get("dir") == Some(dir)) {
            Some(at) if noted(&kept[at]) > noted(entry) => {}
            Some(at) => kept[at] = entry.clone(),
            None => kept.push(entry.clone()),
        }
    }
    kept.sort_by_key(|entry| Reverse(noted(entry)));
    kept.truncate(KEPT);
    Value::Array(kept)
}

fn marked(said: &str, host: Option<String>) -> Option<Asked> {
    let prefix = askpass::DECLINED.trim_end();
    said.lines().filter_map(|line| line.trim().strip_prefix(prefix)).map(str::trim).find(|asked| !asked.is_empty()).map(|question| asked(question, host))
}

fn asked(question: &str, host: Option<String>) -> Asked {
    let text = question.trim().to_owned();
    match Question::parse(question) {
        Question::Passphrase { key } => Asked::Passphrase { key, host },
        Question::SignIn { protocol, host, username: Some(user) } => Asked::Password { address: format!("{protocol}://{user}@{host}"), host },
        Question::SignIn { protocol, host, username: None } => Asked::Username { address: format!("{protocol}://{host}"), host },
        Question::HostKey { host, .. } => Asked::HostKey { host },
        Question::Other { text } => match text.trim_end().strip_suffix("'s password:") {
            Some(login) if !login.is_empty() => {
                let host = login.rsplit_once('@').map_or(login, |(_, host)| host).to_owned();
                Asked::Password { address: format!("ssh://{login}"), host }
            }
            _ => Asked::Answer { text },
        },
        Question::Confirm { .. } | Question::NewPassphrase { .. } | Question::RepeatPassphrase => Asked::Answer { text },
    }
}

fn quoted(said: &str, start: &str) -> Option<String> {
    let at = said.find(start)? + start.len();
    let rest = &said[at..];
    let found = &rest[..rest.find('\'')?];
    (!found.is_empty() && !found.contains('\n')).then(|| found.to_owned())
}

fn credential(said: &str, host: Option<String>) -> Asked {
    if let Some(address) = quoted(said, "could not read Username for '") {
        let host = explain::host_of(&address).or(host).unwrap_or_default();
        return Asked::Username { address, host };
    }
    if let Some(address) = quoted(said, "could not read Password for '") {
        let host = explain::host_of(&address).or(host).unwrap_or_default();
        return Asked::Password { address, host };
    }
    let host = quoted(said, "Authentication failed for '").and_then(|url| explain::host_of(&url)).or(host).unwrap_or_default();
    Asked::Refused { host }
}

pub(crate) fn went_quiet() -> String {
    format!("Git sent nothing for {} minutes, so the fetch was stopped", QUIET.as_secs() / 60)
}

pub(crate) fn first(said: &str) -> String {
    let lines: Vec<&str> = said
        .lines()
        .flat_map(|line| line.split('\r'))
        .map(str::trim)
        .filter(|line| {
            !line.is_empty()
                && !line.starts_with(askpass::DECLINED.trim_end())
                && !crate::jobs::is_progress(line)
                && !["Fetching ", "From ", "hint:", "Please make sure", "and the repository exists"].iter().any(|start| line.starts_with(start))
        })
        .collect();
    let chosen = lines.iter().find(|line| line.starts_with("fatal:") || line.starts_with("error:")).or(lines.first());
    let line = chosen.map_or("Git gave no reason", |line| line.trim_start_matches("fatal:").trim_start_matches("error:").trim());
    match line.char_indices().nth(SAID) {
        Some((end, _)) => format!("{}…", &line[..end]),
        None => line.to_owned(),
    }
}

pub(crate) fn classify(said: &str, hosts: &[String]) -> Trouble {
    let host = explain::host_in(said).or_else(|| hosts.first().cloned());
    if let Some(asked) = marked(said, host.clone()) {
        return Trouble::SignIn { asked };
    }
    if said.contains(repository::UNANSWERED) {
        return Trouble::Failed { said: went_quiet() };
    }
    match explain::classify(said) {
        Some(Cause::SignIn | Cause::Lapsed) => Trouble::SignIn { asked: credential(said, host) },
        Some(Cause::PublicKey) => Trouble::SignIn { asked: Asked::Key { host: host.unwrap_or_else(|| "the remote".to_owned()) } },
        Some(Cause::UnknownHost) => Trouble::SignIn { asked: Asked::HostKey { host: host.unwrap_or_else(|| "the remote".to_owned()) } },
        Some(Cause::Unreachable | Cause::Stalled) => Trouble::Offline { host },
        _ => Trouble::Failed { said: first(said) },
    }
}

pub(crate) fn period(every: Duration, members: usize, spacing: Duration) -> Duration {
    every.max(spacing.saturating_mul(u32::try_from(members).unwrap_or(u32::MAX)))
}

pub(crate) fn slowed(period: Duration, idle: Option<Instant>, now: Instant, after: Duration) -> Duration {
    match idle {
        Some(since) if now.saturating_duration_since(since) >= after => period.saturating_mul(IDLE_SLOWER),
        _ => period,
    }
}

pub(crate) fn gap(period: Duration, members: usize) -> Duration {
    period / u32::try_from(members.max(1)).unwrap_or(u32::MAX)
}

pub(crate) fn wait(period: Duration, failures: u32, every: Duration) -> Duration {
    let longest = every.max(Duration::from_secs(u64::from(crate::autofetch::BACKOFF_MINUTES) * 60));
    crate::autofetch::doubled(period, failures, longest)
}

pub(crate) fn due(last: Option<i64>, wait: Duration) -> i64 {
    last.map_or(i64::MIN, |last| last.saturating_add(i64::try_from(wait.as_secs()).unwrap_or(i64::MAX)))
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Row {
    offline: u32,
    pub(crate) until: Option<Instant>,
}

impl Row {
    pub(crate) fn note(&mut self, offline: bool, now: Instant, pause: Duration) -> bool {
        if !offline {
            self.offline = 0;
            return false;
        }
        self.offline += 1;
        if self.offline < OFFLINE_ROW {
            return false;
        }
        self.offline = 0;
        self.until = Some(now + pause);
        true
    }

    pub(crate) fn paused(&self, now: Instant) -> bool {
        self.until.is_some_and(|until| until > now)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Timing {
    pub(crate) spacing: Duration,
    pub(crate) pause: Duration,
    pub(crate) idle: Duration,
}

impl Default for Timing {
    fn default() -> Self {
        Self { spacing: SPACING, pause: PAUSE, idle: IDLE_AFTER }
    }
}

#[derive(Default)]
pub(crate) struct Lane {
    pub(crate) history: HashMap<PathBuf, Arc<Fetched>>,
    pub(crate) setups: HashMap<PathBuf, Setup>,
    pub(crate) running: Option<PathBuf>,
    pub(crate) stop: Option<Arc<AtomicBool>>,
    pub(crate) signing: Option<PathBuf>,
    pub(crate) started: Option<Instant>,
    pub(crate) retry: HashSet<PathBuf>,
    pub(crate) row: Row,
    pub(crate) idle: Option<Instant>,
    pub(crate) every: Option<Duration>,
    pub(crate) pinned: bool,
    pub(crate) on: bool,
    pub(crate) fetches: u64,
    pub(crate) timing: Timing,
    pub(crate) loaded: bool,
    pub(crate) dirty: bool,
    pub(crate) wake: Option<Instant>,
}

impl Lane {
    pub(crate) fn load(&mut self, saved: &[Fetched], wall: i64) {
        self.loaded = true;
        for entry in saved {
            let path = entry.path();
            match self.history.get(&path) {
                Some(kept) if kept.noted >= entry.noted => {}
                _ => {
                    let mut entry = entry.clone();
                    entry.at = entry.at.map(|at| at.min(wall));
                    entry.tried = entry.tried.map(|tried| tried.min(wall));
                    entry.noted = entry.noted.min(wall);
                    self.history.insert(path, Arc::new(entry));
                }
            }
        }
    }

    pub(crate) fn entry(&mut self, common: &Path) -> &mut Fetched {
        Arc::make_mut(self.history.entry(common.to_owned()).or_insert_with(|| Arc::new(Fetched::new(common))))
    }
}

pub(crate) fn filled(repo: &Repository) -> Option<i64> {
    [repo.git_dir(), repo.common_dir()]
        .into_iter()
        .filter_map(|dir| {
            let meta = dir.join("FETCH_HEAD").metadata().ok()?;
            (meta.len() > 0).then(|| meta.mtime())
        })
        .max()
}

pub(crate) fn instant(due: i64, wall: i64, now: Instant) -> Instant {
    match u64::try_from(due.saturating_sub(wall)) {
        Ok(ahead) if ahead > 0 => now + Duration::from_secs(ahead),
        _ => now,
    }
}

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

fn shared_configs() -> Vec<PathBuf> {
    let variable = |name: &str| std::env::var_os(name).filter(|value| !value.is_empty()).map(PathBuf::from);
    let mut paths = vec![variable("GIT_CONFIG_SYSTEM").unwrap_or_else(|| PathBuf::from("/etc/gitconfig"))];
    if let Some(global) = variable("GIT_CONFIG_GLOBAL") {
        paths.push(global);
    } else {
        let home = variable("HOME");
        let xdg = variable("XDG_CONFIG_HOME").or_else(|| home.as_ref().map(|home| home.join(".config")));
        paths.extend(home.map(|home| home.join(".gitconfig")));
        paths.extend(xdg.map(|xdg| xdg.join("git/config")));
    }
    paths
}

type Stamps = (Stamp, u64);

fn stamps(repo: &Repository) -> Option<Stamps> {
    use std::hash::{Hash, Hasher};
    let own = stamp(&repo.common_dir().join("config"))?;
    let mut shared = std::hash::DefaultHasher::new();
    for path in shared_configs() {
        stamp(&path).hash(&mut shared);
    }
    stamp(&repo.git_dir().join("config.worktree")).hash(&mut shared);
    Some((own, shared.finish()))
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Setup {
    pub(crate) remotes: Vec<String>,
    pub(crate) hosts: Vec<String>,
    pub(crate) tracking: bool,
    pub(crate) own_ssh: bool,
    stamp: Option<Stamps>,
}

impl Setup {
    pub(crate) fn current(&self, repo: &Repository) -> bool {
        self.stamp.is_some() && self.stamp == stamps(repo)
    }

    pub(crate) fn read(repo: &Repository, run: impl FnOnce(&mut Command) -> Result<Output, String>) -> Result<Self, String> {
        let stamp = stamps(repo);
        let mut command = repo.read_command();
        command.args(["config", "--includes", "--null", "--get-regexp", r"^(remote\..+\.(url|fetch)|core\.sshcommand|include\.path|includeif\..+\.path)$"]);
        let output = run(&mut command)?;
        match output.status.code() {
            Some(0 | 1) => Ok(Self::parse(&output.stdout, stamp)),
            _ => Err(repository::git_error(&output.stderr, output.status)),
        }
    }

    fn parse(listed: &[u8], stamp: Option<Stamps>) -> Self {
        let mut setup = Self { tracking: true, stamp, ..Self::default() };
        let mut refspecs: Vec<(String, String)> = Vec::new();
        for entry in listed.split(|&byte| byte == 0) {
            let entry = String::from_utf8_lossy(entry);
            let (key, value) = entry.split_once('\n').unwrap_or((&entry, ""));
            if key.eq_ignore_ascii_case("core.sshcommand") {
                setup.own_ssh = true;
                continue;
            }
            if key == "include.path" || key.starts_with("includeif.") {
                setup.stamp = None;
            }
            let Some((name, field)) = key.strip_prefix("remote.").and_then(|rest| rest.rsplit_once('.')) else { continue };
            if name.is_empty() {
                continue;
            }
            if !setup.remotes.iter().any(|remote| remote == name) {
                setup.remotes.push(name.to_owned());
            }
            match field {
                "url" => {
                    if let Some(host) = explain::host_of(value.trim()).map(|host| host.to_ascii_lowercase()).filter(|host| !setup.hosts.contains(host)) {
                        setup.hosts.push(host);
                    }
                }
                "fetch" => refspecs.push((name.to_owned(), value.to_owned())),
                _ => {}
            }
        }
        setup.tracking = refspecs.iter().all(|(_, refspec)| crate::sync::prunes_tracking_only(refspec));
        setup.remotes.shrink_to_fit();
        setup.hosts.shrink_to_fit();
        setup
    }
}

pub(crate) fn fetch(
    repo: &Repository,
    setup: &Setup,
    prune: bool,
    background: bool,
    run: impl FnOnce(&mut Command) -> Result<Output, String>,
) -> Result<String, Trouble> {
    let mut command = repo.network_command_with(setup.own_ssh).map_err(|error| Trouble::Failed { said: first(&error) })?;
    command.args(["fetch", "--all", "--porcelain", "--progress"]);
    if background {
        command.arg("--no-auto-maintenance").env(askpass::MARK, "1");
    }
    command.args(["--jobs=1", crate::sync::pruning(prune && setup.tracking), "--no-prune-tags"]);
    let output = run(&mut command).map_err(|error| classify(&error, &setup.hosts))?;
    if output.status.success() {
        return Ok(crate::sync::fetch_summary(&output.stdout));
    }
    let mut trouble = classify(&String::from_utf8_lossy(&output.stderr), &setup.hosts);
    if let Trouble::SignIn { asked: Asked::Passphrase { key, .. } } = &mut trouble {
        *key = askpass::passphrase_key(&repo.root, key).to_string_lossy().into_owned();
    }
    Err(trouble)
}

pub(crate) enum Outcome {
    Done(Result<(), Trouble>),
    Nowhere,
    Stopped,
}

pub(crate) struct Landed {
    pub(crate) setup: Option<Setup>,
    pub(crate) outcome: Outcome,
    pub(crate) processes: usize,
}

pub(crate) fn background(repo: &Repository, known: Option<Setup>, prune: bool, quiet: Duration, stop: &AtomicBool) -> Landed {
    let heard = |command: &mut Command| repository::heard(command, quiet, stop);
    let stopped = || stop.load(std::sync::atomic::Ordering::SeqCst);
    let mut processes = 0;
    let setup = match known.filter(|setup| setup.current(repo)) {
        Some(setup) => setup,
        None => {
            processes += 1;
            match Setup::read(repo, heard) {
                Ok(setup) => setup,
                Err(_) if stopped() => return Landed { setup: None, outcome: Outcome::Stopped, processes },
                Err(error) => return Landed { setup: None, outcome: Outcome::Done(Err(classify(&error, &[]))), processes },
            }
        }
    };
    if setup.remotes.is_empty() {
        return Landed { setup: Some(setup), outcome: Outcome::Nowhere, processes };
    }
    if stopped() {
        return Landed { setup: Some(setup), outcome: Outcome::Stopped, processes };
    }
    processes += 1;
    let result = fetch(repo, &setup, prune, true, heard).map(|_| ());
    let outcome = if result.is_err() && stopped() { Outcome::Stopped } else { Outcome::Done(result) };
    Landed { setup: Some(setup), outcome, processes }
}

pub(crate) fn by_hand(repo: &Repository, prune: bool) -> (Option<Setup>, Result<String, Trouble>) {
    let recorded = |command: &mut Command| repository::run(command).map_err(|error| error.to_string());
    let setup = match Setup::read(repo, recorded) {
        Ok(setup) => setup,
        Err(error) => return (None, Err(classify(&error, &[]))),
    };
    if setup.remotes.is_empty() {
        return (Some(setup), Err(Trouble::Failed { said: "No remotes are configured for this repository.".to_owned() }));
    }
    let result = fetch(repo, &setup, prune, false, recorded);
    (Some(setup), result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::repository::tests::Fixture;

    fn hosts(names: &[&str]) -> Vec<String> {
        names.iter().map(|name| (*name).to_owned()).collect()
    }

    fn sign_in(said: &str) -> Asked {
        match classify(said, &hosts(&["github.com"])) {
            Trouble::SignIn { asked } => asked,
            other => panic!("{said:?} was read as {other:?}"),
        }
    }

    #[test]
    fn a_declined_question_names_what_was_asked() {
        let passphrase = format!(
            "{}\ngit@github.com: Permission denied (publickey).\r\nfatal: Could not read from remote repository.\n\nPlease make sure you have the correct access rights\nand the repository exists.\n",
            askpass::marker("Enter passphrase for key '/Users/cedar/.ssh/id_ed25519': ")
        );
        assert_eq!(sign_in(&passphrase), Asked::Passphrase { key: "/Users/cedar/.ssh/id_ed25519".into(), host: Some("github.com".into()) });
        let username = format!(
            "{}\nerror: unable to read askpass response from '/Applications/FastKraken.app/Contents/MacOS/fastkraken'\nfatal: could not read Username for 'https://github.com': terminal prompts disabled\n",
            askpass::marker("Username for 'https://github.com': ")
        );
        assert_eq!(sign_in(&username), Asked::Username { address: "https://github.com".into(), host: "github.com".into() });
        let password = askpass::marker("Password for 'http://cedar@127.0.0.1:8081': ");
        assert_eq!(sign_in(&password), Asked::Password { address: "http://cedar@127.0.0.1:8081".into(), host: "127.0.0.1:8081".into() });
        let host = askpass::marker(
            "The authenticity of host 'git.example.invalid (10.0.0.4)' can't be established.\nED25519 key fingerprint is SHA256:abc.\nAre you sure you want to continue connecting (yes/no/[fingerprint])? ",
        );
        assert!(!host.contains('\n'));
        assert_eq!(sign_in(&format!("{host}\nHost key verification failed.\n")), Asked::HostKey { host: "git.example.invalid".into() });
        assert_eq!(
            sign_in(&askpass::marker("git@git.example.invalid's password: ")),
            Asked::Password { address: "ssh://git@git.example.invalid".into(), host: "git.example.invalid".into() }
        );
        let twice = format!("{}\n{}", askpass::marker("Enter passphrase for key '/k/id_trail': "), askpass::marker("git@trail's password: "));
        assert_eq!(sign_in(&twice), Asked::Passphrase { key: "/k/id_trail".into(), host: Some("github.com".into()) }, "the first question is the one named");
        assert_eq!(Asked::Passphrase { key: "/k/id_trail".into(), host: None }.reason(), "Needs your SSH key passphrase");
    }

    #[test]
    fn git_and_ssh_texts_without_a_question_are_still_classified() {
        assert_eq!(
            sign_in("fatal: could not read Username for 'https://github.com': terminal prompts disabled"),
            Asked::Username { address: "https://github.com".into(), host: "github.com".into() }
        );
        let refused = sign_in("remote: Invalid username or password.\nfatal: Authentication failed for 'https://github.com/cedar/web.git/'");
        assert_eq!(refused, Asked::Refused { host: "github.com".into() });
        assert_eq!((refused.reason(), refused.said()), ("Needs your password for github.com".to_owned(), "github.com refused the saved password.".to_owned()));
        assert_eq!(
            sign_in("git@gitlab.com: Permission denied (publickey).\r\nfatal: Could not read from remote repository.\n"),
            Asked::Key { host: "gitlab.com".into() }
        );
        assert_eq!(sign_in("Host key verification failed.\r\nfatal: Could not read from remote repository.\n"), Asked::HostKey { host: "github.com".into() });
        let offline = |said: &str| classify(said, &hosts(&["github.com"]));
        for (said, host) in [
            ("ssh: Could not resolve hostname github.com: nodename nor servname provided, or not known\r\nfatal: Could not read from remote repository.", "github.com"),
            ("ssh: connect to host gitlab.com port 22: Network is unreachable\r\nfatal: Could not read from remote repository.", "gitlab.com"),
            ("ssh: connect to host github.com port 22: Operation timed out\r\nfatal: Could not read from remote repository.", "github.com"),
            ("fatal: unable to access 'https://github.com/cedar/web.git/': Could not resolve host: github.com", "github.com"),
            ("fatal: unable to access 'http://127.0.0.1:9/x.git/': Failed to connect to 127.0.0.1 port 9 after 0 ms: Couldn't connect to server", "127.0.0.1"),
            ("fatal: unable to access 'https://bitbucket.org/c/w.git/': Operation timed out after 300012 milliseconds with 0 out of 0 bytes received", "bitbucket.org"),
            ("error: RPC failed; curl 28 Operation too slow. Less than 1000 bytes/sec transferred the last 30 seconds", "github.com"),
        ] {
            assert_eq!(offline(said), Trouble::Offline { host: Some(host.into()) }, "{said}");
        }
        let quiet = offline(repository::UNANSWERED);
        assert_eq!(quiet, Trouble::Failed { said: "Git sent nothing for 10 minutes, so the fetch was stopped".into() }, "a fetch that went quiet is not offline");
        assert_eq!(classify("ssh: connect to host trail port 22: Connection refused", &[]), Trouble::Offline { host: Some("trail".into()) });
        assert_eq!(
            classify("Fetching origin\nfatal: '/srv/git/gone.git' does not appear to be a git repository\nfatal: Could not read from remote repository.\n\nPlease make sure you have the correct access rights\nand the repository exists.\nerror: could not fetch origin\n", &[]),
            Trouble::Failed { said: "'/srv/git/gone.git' does not appear to be a git repository".into() }
        );
        assert_eq!(
            classify("remote: Repository not found.\nfatal: repository 'https://github.com/cedar/gone.git/' not found", &hosts(&["github.com"])),
            Trouble::Failed { said: "repository 'https://github.com/cedar/gone.git/' not found".into() }
        );
        assert_eq!(classify("", &[]), Trouble::Failed { said: "Git gave no reason".into() });
        assert_eq!(classify(&"x".repeat(400), &[]), Trouble::Failed { said: format!("{}…", "x".repeat(SAID)) });
    }

    #[test]
    fn repositories_are_spread_over_the_interval_and_back_off_up_to_half_an_hour_or_the_setting() {
        let minutes = |m: u64| Duration::from_secs(m * 60);
        assert_eq!(period(minutes(5), 30, SPACING), minutes(5));
        assert_eq!(gap(period(minutes(5), 30, SPACING), 30), Duration::from_secs(10), "30 repositories at 5 minutes start every 10 s");
        assert_eq!(period(minutes(5), 60, SPACING), minutes(10), "60 repositories need 10 minutes at one every 10 s");
        assert_eq!(gap(period(minutes(5), 60, SPACING), 60), Duration::from_secs(10));
        assert_eq!(period(minutes(5), 3, SPACING), minutes(5));
        assert_eq!(gap(minutes(5), 3), Duration::from_secs(100));
        assert_eq!(gap(minutes(5), 0), minutes(5));
        let now = Instant::now();
        assert_eq!(slowed(minutes(5), None, now, IDLE_AFTER), minutes(5));
        assert_eq!(slowed(minutes(5), Some(now - minutes(29)), now, IDLE_AFTER), minutes(5), "the interval holds for half an hour");
        assert_eq!(slowed(minutes(5), Some(now - minutes(30)), now, IDLE_AFTER), minutes(20), "then slows to four times it");
        assert_eq!(wait(minutes(5), 0, minutes(5)), minutes(5));
        assert_eq!(wait(minutes(5), 1, minutes(5)), minutes(10));
        assert_eq!(wait(minutes(5), 3, minutes(5)), minutes(30));
        assert_eq!(wait(minutes(5), 9, minutes(5)), minutes(30));
        assert_eq!(wait(minutes(45), 2, minutes(45)), minutes(45), "never shorter than the setting");
        assert_eq!(wait(minutes(10), 4, minutes(5)), minutes(30), "a stretched period doubles up to half an hour");
        assert_eq!(wait(minutes(40), 1, minutes(5)), minutes(40), "and never shrinks");
        assert_eq!(due(None, minutes(5)), i64::MIN);
        assert_eq!(due(Some(1_000), minutes(5)), 1_300);
    }

    #[test]
    fn three_offline_results_in_a_row_pause_every_fetch_for_five_minutes() {
        let now = Instant::now();
        let mut row = Row::default();
        assert!(!row.note(true, now, PAUSE));
        assert!(!row.note(true, now, PAUSE));
        assert!(!row.note(false, now, PAUSE), "a fetch that reached its host starts the count again");
        assert!(!row.note(true, now, PAUSE));
        assert!(!row.note(true, now, PAUSE));
        assert!(!row.paused(now));
        assert!(row.note(true, now, PAUSE));
        assert!(row.paused(now) && row.paused(now + Duration::from_secs(299)));
        assert!(!row.paused(now + PAUSE), "five minutes later fetching goes on");
        assert!(!row.note(true, now + PAUSE, PAUSE), "the count starts again after a pause");
    }

    #[test]
    fn the_history_keeps_the_last_success_while_failures_come_and_go() {
        let mut entry = Fetched::new(Path::new("/r/a/.git"));
        assert!(!entry.note(Ok(()), 1_000));
        assert_eq!((entry.at, entry.tried, entry.failures), (Some(1_000), Some(1_000), 0));
        let offline = Trouble::Offline { host: Some("github.com".into()) };
        assert!(entry.note(Err(offline.clone()), 1_300), "trouble starting is written");
        assert!(!entry.note(Err(Trouble::Offline { host: None }), 1_900), "the same kind again is not");
        assert_eq!((entry.at, entry.tried, entry.failures), (Some(1_000), Some(1_900), 2));
        assert!(entry.stale(1_901));
        let asked = Trouble::SignIn { asked: Asked::Passphrase { key: "/k/id".into(), host: None } };
        assert!(entry.note(Err(asked), 2_000), "a different kind is written");
        assert!(entry.needs_sign_in());
        assert!(!entry.outside(1_950, 2_100), "a FETCH_HEAD older than the last attempt is that attempt");
        assert!(entry.outside(2_050, 2_100), "a newer filled FETCH_HEAD is a fetch elsewhere that worked");
        assert_eq!((entry.at, entry.trouble.clone(), entry.failures, entry.noted), (Some(2_050), None, 0, 2_100));
        assert!(!entry.stale(2_050 + STALE) && entry.stale(2_051 + STALE));
    }

    #[test]
    fn remote_facts_say_which_fetch_they_come_from() {
        let now = 1_800_001_800;
        let mut entry = Fetched::new(Path::new("/r/a/.git"));
        assert_eq!(as_of(None, now), None);
        assert_eq!(as_of(Some(&entry), now), None, "nothing known, nothing said");
        entry.note(Err(Trouble::Offline { host: None }), now - 90);
        assert_eq!(as_of(Some(&entry), now).as_deref(), Some("but no fetch has reached the remote yet"));
        assert!(!unfetched(Some(&entry)), "one failure is not trouble yet");
        entry.note(Err(Trouble::Offline { host: None }), now - 75);
        assert!(unfetched(Some(&entry)));
        entry.note(Ok(()), now - 60);
        let (_, clock) = local_day_and_clock(now - 60).unwrap();
        assert_eq!(as_of(Some(&entry), now), Some(format!("as of the fetch at {clock}")));
        assert!(!unfetched(Some(&entry)));
        entry.at = Some(now - 3 * 86_400);
        assert_eq!(as_of(Some(&entry), now), Some(format!("as of the fetch on {}", crate::dates::short(now - 3 * 86_400))));
    }

    #[test]
    fn fetch_histories_merge_by_folder_and_the_newer_note_wins() {
        let entry = |dir: &str, at: i64, noted: i64| {
            let mut entry = Fetched::new(Path::new(dir));
            entry.at = Some(at);
            entry.noted = noted;
            serde_json::to_value(entry).unwrap()
        };
        let ours = Value::Array(vec![entry("/r/a/.git", 100, 100), entry("/r/b/.git", 300, 300)]);
        let theirs = Value::Array(vec![entry("/r/a/.git", 200, 200), entry("/r/b/.git", 250, 250), entry("/r/c/.git", 50, 50), serde_json::json!({"noted": 9})]);
        let merged = merged(&ours, &theirs);
        let read: Vec<Fetched> = serde_json::from_value(merged).unwrap();
        let seen: Vec<(PathBuf, Option<i64>)> = read.iter().map(|entry| (entry.path(), entry.at)).collect();
        assert_eq!(
            seen,
            vec![(PathBuf::from("/r/b/.git"), Some(300)), (PathBuf::from("/r/a/.git"), Some(200)), (PathBuf::from("/r/c/.git"), Some(50))]
        );
        let many = Value::Array((0..KEPT as i64 + 5).map(|at| entry(&format!("/r/{at}/.git"), at, at)).collect());
        let capped = super::merged(&many, &Value::Array(Vec::new()));
        assert_eq!(capped.as_array().map(Vec::len), Some(KEPT));
        assert_eq!(capped[0]["noted"], serde_json::json!(KEPT as i64 + 4), "the newest are kept");
        let mut kept = HashMap::new();
        for at in 0..KEPT as i64 + 3 {
            let mut entry = Fetched::new(Path::new(&format!("/r/{at}/.git")));
            entry.noted = at;
            kept.insert(entry.path(), Arc::new(entry));
        }
        assert_eq!(listed(&kept).len(), KEPT);
        let mut lane = Lane::default();
        let mut newer = Fetched::new(Path::new("/r/1/.git"));
        newer.noted = 900;
        lane.history.insert(newer.path(), Arc::new(newer.clone()));
        lane.load(&listed(&kept), 2_000);
        assert_eq!(lane.history.get(Path::new("/r/1/.git")).map(|entry| entry.noted), Some(900), "what this window knows is newer");
        let ahead = Fetched { dir: b"/r/ahead/.git".to_vec(), at: Some(9_000), tried: Some(9_500), noted: 9_500, ..Fetched::default() };
        lane.load(&[ahead], 2_000);
        let clamped = lane.history.get(Path::new("/r/ahead/.git")).map(|entry| (entry.at, entry.tried, entry.noted));
        assert_eq!(clamped, Some((Some(2_000), Some(2_000), 2_000)), "times from the future are read as now");
        let trouble = Fetched { trouble: Some(Trouble::SignIn { asked: Asked::Passphrase { key: "/k/id".into(), host: None } }), ..newer };
        let text = serde_json::to_string(&trouble).unwrap();
        assert!(text.contains(r#""trouble":{"kind":"signin","asked":{"need":"passphrase","key":"/k/id"}}"#), "{text}");
        assert_eq!(serde_json::from_str::<Fetched>(&text).unwrap(), trouble);
        let odd: Fetched = serde_json::from_str(r#"{"dir":[47],"at":"soon","trouble":{"kind":"lost"},"failures":-1}"#).unwrap();
        assert_eq!((odd.at, odd.trouble, odd.failures), (None, None, 0));
    }

    #[test]
    fn the_setup_names_remotes_hosts_and_whether_pruning_is_safe_from_one_listing() {
        let listed = b"remote.origin.url\ngit@github.com:cedar/web.git\0remote.origin.fetch\n+refs/heads/*:refs/remotes/origin/*\0remote.my.fork.url\nhttps://cedar@GitLab.com/c/w.git\0remote.local.url\n/srv/git/w.git\0core.sshcommand\nssh -i ~/.ssh/id_work\0";
        let setup = Setup::parse(listed, None);
        assert_eq!(setup.remotes, ["origin", "my.fork", "local"]);
        assert_eq!(setup.hosts, ["github.com", "gitlab.com"]);
        assert!(setup.tracking && setup.own_ssh);
        let mirror = Setup::parse(b"remote.origin.url\n/srv/w.git\0remote.origin.fetch\n+refs/heads/*:refs/heads/*\0", None);
        assert!(!mirror.tracking && !mirror.own_ssh && mirror.hosts.is_empty());
        assert!(Setup::parse(b"", None).remotes.is_empty());
        let fixture = Fixture::new();
        let stamp = stamps(&fixture.repo);
        assert!(stamp.is_some());
        let included = Setup::parse(b"includeif.gitdir:/work/.path\n/work/settings\0", stamp);
        assert!(!included.current(&fixture.repo));
    }

    #[test]
    fn a_background_fetch_reads_its_setup_once_and_then_runs_one_quiet_process() {
        let dir = tempfile::tempdir().unwrap();
        let bare = dir.path().join("origin.git");
        let peer = Fixture::new();
        peer.git(&["commit", "--allow-empty", "-qm", "Start the trail"]);
        peer.git(&["init", "-q", "--bare", "-b", "main", bare.to_str().unwrap()]);
        peer.git(&["push", "-q", bare.to_str().unwrap(), "main"]);
        let local = Fixture::new();
        local.git(&["remote", "add", "origin", bare.to_str().unwrap()]);
        let going = AtomicBool::new(false);
        let quiet = Duration::from_secs(30);
        let first = background(&local.repo, None, true, quiet, &going);
        assert!(matches!(first.outcome, Outcome::Done(Ok(()))));
        assert_eq!(first.processes, 2);
        let setup = first.setup.unwrap();
        assert_eq!(setup.remotes, ["origin"]);
        assert!(local.git(&["rev-parse", "refs/remotes/origin/main"]).len() > 40);
        let again = background(&local.repo, Some(setup.clone()), true, quiet, &going);
        assert!(matches!(again.outcome, Outcome::Done(Ok(()))));
        assert_eq!(again.processes, 1, "a known setup costs no listing");
        std::fs::rename(&bare, bare.with_extension("moved")).unwrap();
        let stopped = AtomicBool::new(true);
        assert!(matches!(background(&local.repo, Some(setup.clone()), true, quiet, &stopped).outcome, Outcome::Stopped), "a stopped lane starts nothing");
        let gone = background(&local.repo, Some(setup), true, quiet, &going);
        match gone.outcome {
            Outcome::Done(Err(Trouble::Failed { said })) => assert!(said.contains("does not appear to be a git repository"), "{said}"),
            _ => panic!("a remote that went is a failure"),
        }
        local.git(&["remote", "remove", "origin"]);
        assert!(matches!(background(&local.repo, None, true, quiet, &going).outcome, Outcome::Nowhere));
    }

    #[test]
    fn only_a_background_fetch_skips_maintenance_and_names_what_was_asked() {
        let f = Fixture::new();
        let setup = Setup { remotes: vec!["origin".into()], tracking: true, ..Setup::default() };
        let seen = |background: bool| {
            let mut seen = (Vec::new(), false);
            let _ = fetch(&f.repo, &setup, true, background, |command| {
                seen.0 = command.get_args().map(|arg| arg.to_string_lossy().into_owned()).collect();
                seen.1 = command.get_envs().any(|(name, value)| name == askpass::MARK && value.is_some());
                Err("not run".to_owned())
            });
            seen
        };
        let (args, marked) = seen(true);
        assert!(args.iter().any(|arg| arg == "--no-auto-maintenance") && args.iter().any(|arg| arg == "--progress") && marked, "{args:?}");
        let (args, marked) = seen(false);
        assert!(!args.iter().any(|arg| arg == "--no-auto-maintenance") && !marked, "{args:?}");
    }
}
