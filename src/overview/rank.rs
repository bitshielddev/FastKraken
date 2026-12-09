use super::{
    Place, State, Summary,
    fetch::{Fetched, Trouble},
};
use crate::operation::Kind;
use std::{
    cmp::Ordering,
    hash::{Hash, Hasher},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

pub(crate) const OLD_STASH: i64 = 14 * 86_400;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum Condition {
    Conflicted,
    Paused,
    ChecksFailed,
    SignIn,
    Offline,
    FetchFailed,
    Missing,
    Unopenable,
    Failed,
    Unanswered,
    Diverged,
    Gone,
    Ahead,
    Unpublished,
    Behind,
    BehindChanged,
    ChecksRunning,
    Changed,
    Stashed,
    Detached,
    Quiet,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum Section {
    Needs,
    Worth,
    Quiet,
    Unread,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Tint {
    Stopped,
    Broken,
    Decide,
    Push,
    Behind,
    Changed,
    Faint,
    Quiet,
}

impl Section {
    pub(crate) fn title(self) -> &'static str {
        match self {
            Self::Needs => "Needs you",
            Self::Worth => "Worth a look",
            Self::Quiet => "All quiet",
            Self::Unread => "Checking",
        }
    }

    pub(crate) fn subtitle(self) -> &'static str {
        match self {
            Self::Needs => "Stopped, broken or out of reach",
            Self::Worth => "Your move, but safe to leave",
            Self::Quiet => "Clean and in sync",
            Self::Unread => "Not read yet",
        }
    }
}

impl Condition {
    pub(crate) fn section(self) -> Section {
        match self {
            Self::Conflicted
            | Self::Paused
            | Self::ChecksFailed
            | Self::SignIn
            | Self::Offline
            | Self::FetchFailed
            | Self::Missing
            | Self::Unopenable
            | Self::Failed
            | Self::Unanswered => Section::Needs,
            Self::Quiet => Section::Quiet,
            _ => Section::Worth,
        }
    }

    pub(crate) fn tint(self) -> Tint {
        match self {
            Self::Conflicted | Self::Paused => Tint::Stopped,
            Self::ChecksFailed | Self::SignIn | Self::Offline | Self::FetchFailed | Self::Missing | Self::Unopenable | Self::Failed | Self::Unanswered => Tint::Broken,
            Self::Diverged | Self::Gone => Tint::Decide,
            Self::Ahead | Self::Unpublished => Tint::Push,
            Self::Behind | Self::BehindChanged => Tint::Behind,
            Self::ChecksRunning => Tint::Push,
            Self::Changed => Tint::Changed,
            Self::Stashed | Self::Detached => Tint::Faint,
            Self::Quiet => Tint::Quiet,
        }
    }

    pub(crate) fn dot(self) -> Option<Tint> {
        match self {
            Self::Conflicted
            | Self::Paused
            | Self::SignIn
            | Self::Offline
            | Self::FetchFailed
            | Self::Missing
            | Self::Unopenable
            | Self::Failed
            | Self::ChecksFailed
            | Self::Unanswered => Some(Tint::Broken),
            Self::Diverged | Self::Gone => Some(Tint::Decide),
            Self::Behind => Some(Tint::Behind),
            _ => None,
        }
    }

    pub(crate) fn icon(self) -> Option<&'static str> {
        match self {
            Self::ChecksFailed => Some("alert"),
            Self::ChecksRunning => Some("history"),
            Self::SignIn => Some("lock"),
            Self::Offline | Self::FetchFailed => Some("cloud"),
            _ => None,
        }
    }

    pub(crate) fn immediate(self) -> bool {
        self == Self::SignIn
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Verdict {
    pub(crate) condition: Condition,
    pub(crate) reason: String,
    stamp: u64,
}

fn stamp(facts: impl Hash) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    facts.hash(&mut hasher);
    hasher.finish() | 1
}

impl Verdict {
    pub(crate) fn new(condition: Condition, reason: impl Into<String>) -> Self {
        let reason = reason.into();
        let stamp = stamp((condition, &reason));
        Self { condition, reason, stamp }
    }

    fn lasting(condition: Condition, reason: String, facts: impl Hash) -> Self {
        Self { condition, reason, stamp: stamp((condition, facts)) }
    }

    pub(crate) fn section(&self) -> Section {
        self.condition.section()
    }

    pub(crate) fn stamp(&self) -> u64 {
        self.stamp
    }
}

fn plural(count: usize, one: &str, many: &str) -> String {
    if count == 1 { format!("1 {one}") } else { format!("{count} {many}") }
}

pub(crate) fn age(seconds: i64) -> String {
    let days = seconds.max(0) / 86_400;
    match days {
        0 => "under a day".to_owned(),
        1 => "1 day".to_owned(),
        2..14 => format!("{days} days"),
        14..60 => format!("{} weeks", days / 7),
        60..730 => format!("{} months", days / 30),
        _ => format!("{} years", days / 365),
    }
}

pub(crate) fn short_age(seconds: i64) -> String {
    let seconds = seconds.max(0);
    match seconds {
        0..60 => "now".to_owned(),
        60..3_600 => format!("{}m", seconds / 60),
        3_600..86_400 => format!("{}h", seconds / 3_600),
        86_400..1_209_600 => format!("{}d", seconds / 86_400),
        1_209_600..5_184_000 => format!("{}w", seconds / 604_800),
        5_184_000..63_072_000 => format!("{}mo", seconds / 2_592_000),
        _ => format!("{}y", seconds / 31_536_000),
    }
}

fn first_line(text: &str) -> String {
    let line = text.lines().map(str::trim).find(|line| !line.is_empty()).unwrap_or("no message");
    match line.char_indices().nth(120) {
        Some((end, _)) => format!("{}…", &line[..end]),
        None => line.to_owned(),
    }
}

fn stopped(summary: &Summary) -> Option<Verdict> {
    let operation = summary.operation.as_ref()?;
    let step = operation.step.map(|(at, of)| format!(" · step {at} of {of}")).unwrap_or_default();
    let paused = operation.step.map(|(at, of)| format!(" at step {at} of {of}")).unwrap_or_default();
    if summary.changes.conflicted > 0 {
        let reason = match operation.kind {
            Kind::Rebase => format!("Rebase stopped on a conflict{step}"),
            Kind::Patches => format!("Applying patches stopped on a conflict{step}"),
            Kind::Merge => "Merge stopped on a conflict".to_owned(),
            Kind::CherryPick => "Cherry-pick stopped on a conflict".to_owned(),
            Kind::Revert => "Revert stopped on a conflict".to_owned(),
            Kind::Applied => "A stash or patch left conflicted files".to_owned(),
            Kind::Bisect => "Bisecting, with conflicted files".to_owned(),
        };
        return Some(Verdict::new(Condition::Conflicted, reason));
    }
    let reason = match operation.kind {
        Kind::Rebase => format!("Rebase paused{paused}"),
        Kind::Patches => format!("Applying patches paused{paused}"),
        Kind::Merge => "Merge waiting to be committed".to_owned(),
        Kind::CherryPick => "Cherry-pick waiting to be committed".to_owned(),
        Kind::Revert => "Revert waiting to be committed".to_owned(),
        Kind::Applied => "A stash or patch left conflicted files".to_owned(),
        Kind::Bisect => "Bisecting".to_owned(),
    };
    Some(Verdict::new(Condition::Paused, reason))
}

fn changed(summary: &Summary) -> String {
    let changes = &summary.changes;
    let files = plural(changes.paths, "file changed", "files changed");
    match changes.staged {
        0 => files,
        staged => format!("{files}, {staged} staged"),
    }
}

fn judged(summary: &Summary, now: i64) -> Verdict {
    if let Some(verdict) = stopped(summary) {
        return verdict;
    }
    let (ahead, behind) = summary.sync.unwrap_or_default();
    let local = summary.changes.staged + summary.changes.unstaged + summary.changes.conflicted;
    if ahead > 0 && behind > 0 {
        return Verdict::new(Condition::Diverged, format!("Diverged: {ahead} to push, {behind} to pull"));
    }
    if summary.gone() {
        return Verdict::new(Condition::Gone, "Upstream branch was deleted");
    }
    if ahead > 0 {
        return Verdict::new(Condition::Ahead, format!("{} to push", plural(ahead, "commit", "commits")));
    }
    if summary.unpublished {
        return Verdict::new(Condition::Unpublished, "Not published yet");
    }
    if behind > 0 && local == 0 {
        return Verdict::new(Condition::Behind, format!("{behind} behind, clean: safe to pull"));
    }
    if behind > 0 {
        return Verdict::new(Condition::BehindChanged, format!("{behind} behind, with local changes"));
    }
    if summary.changes.paths > 0 {
        return Verdict::new(Condition::Changed, changed(summary));
    }
    if let Some(oldest) = summary.stashed.filter(|oldest| now - oldest >= OLD_STASH && summary.stashes > 0) {
        let reason = match summary.stashes {
            1 => format!("1 stash, {} old", age(now - oldest)),
            count => format!("{count} stashes, oldest {} old", age(now - oldest)),
        };
        return Verdict::lasting(Condition::Stashed, reason, (summary.stashes, oldest));
    }
    if let Place::Detached(tag) = &summary.place {
        let reason = match (tag, summary.head.as_deref().and_then(|oid| oid.get(..8))) {
            (Some(tag), _) => format!("Detached at tag {tag}"),
            (None, Some(short)) => format!("Detached at {short}"),
            (None, None) => "Detached HEAD".to_owned(),
        };
        return Verdict::new(Condition::Detached, reason);
    }
    let reason = match (&summary.place, &summary.upstream) {
        (Place::Unborn(_), _) => "No commits yet",
        (_, Some(_)) => "Clean and up to date",
        (_, None) => "Clean, no upstream",
    };
    Verdict::new(Condition::Quiet, reason)
}

pub(crate) fn homely(path: &Path) -> String {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    crate::start::homely(path, home.as_deref())
}

pub(crate) fn troubled(fetched: Option<&Fetched>) -> Option<Verdict> {
    let fetched = fetched?;
    let trouble = fetched.trouble.as_ref()?;
    match trouble {
        Trouble::SignIn { asked } => Some(Verdict::lasting(Condition::SignIn, trouble.reason(), asked)),
        Trouble::Offline { host } if fetched.failures >= 2 => Some(Verdict::lasting(Condition::Offline, trouble.reason(), host)),
        Trouble::Failed { said } if fetched.failures >= 2 => Some(Verdict::lasting(Condition::FetchFailed, trouble.reason(), said)),
        _ => None,
    }
}

pub(crate) fn judge(path: &Path, state: Option<&State>, missing: bool, fetched: Option<&Fetched>, now: i64) -> Option<Verdict> {
    if missing {
        return Some(Verdict::new(Condition::Missing, format!("No longer at {}", homely(path))));
    }
    if let Some(State::Ready(summary)) = state
        && stopped(summary).is_none()
        && let Some(verdict) = troubled(fetched)
    {
        return Some(verdict);
    }
    Some(match state? {
        State::Missing => Verdict::new(Condition::Missing, format!("No longer at {}", homely(path))),
        State::Unopenable(error) => Verdict::new(Condition::Unopenable, first_line(error)),
        State::Failed(error) => Verdict::new(Condition::Failed, format!("Couldn't read status: {}", first_line(error))),
        State::Unanswered => Verdict::new(Condition::Unanswered, "Not answering"),
        State::Ready(summary) => judged(summary, now),
    })
}

pub(crate) fn checks(before: Option<Verdict>, row: Option<&super::hosted::Observation>, wall: i64) -> Option<Verdict> {
    let Some(row) = row.filter(|row| !row.stale(wall)) else { return before };
    let Some(checks) = row.checks() else { return before };
    let condition = before.as_ref()?.condition;
    let may_report = match checks.state {
        crate::github::RunState::Failed => !matches!(condition, Condition::Conflicted | Condition::Paused | Condition::Missing | Condition::Unopenable | Condition::Failed | Condition::Unanswered),
        crate::github::RunState::Running => condition >= Condition::Changed,
        _ => false,
    };
    if !may_report {
        return before;
    }
    let reason = row.checks_text()?;
    let condition = if checks.state == crate::github::RunState::Failed { Condition::ChecksFailed } else { Condition::ChecksRunning };
    Some(Verdict::lasting(condition, reason, row.sha()))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Placed {
    pub(crate) section: Section,
    pub(crate) condition: Condition,
    pub(crate) kept: bool,
    pub(crate) muted: bool,
    pub(crate) activity: i64,
    pub(crate) name: String,
}

pub(crate) fn order(one: &Placed, other: &Placed) -> Ordering {
    one.section
        .cmp(&other.section)
        .then(one.muted.cmp(&other.muted))
        .then(other.kept.cmp(&one.kept))
        .then(one.condition.cmp(&other.condition))
        .then(other.activity.cmp(&one.activity))
        .then_with(|| one.name.to_lowercase().cmp(&other.name.to_lowercase()))
        .then_with(|| one.name.cmp(&other.name))
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Attention {
    condition: Option<Condition>,
    held: u32,
    stamp: u64,
    looked: u64,
    muted: u64,
    since: Option<Instant>,
    viewed: Option<Instant>,
}

impl Attention {
    pub(crate) fn observe(&mut self, verdict: Option<&Verdict>, now: Instant) {
        let Some(verdict) = verdict else { return };
        if self.condition != Some(verdict.condition) {
            self.condition = Some(verdict.condition);
            self.since = Some(now);
        }
        let held = self.since.map_or(Duration::ZERO, |since| now.saturating_duration_since(since));
        self.held = u32::try_from(held.as_millis()).unwrap_or(u32::MAX);
        let stamped = verdict.stamp();
        if self.looked == 0 && verdict.section() != Section::Needs {
            self.looked = stamped;
        }
        if self.muted != 0 && self.muted != stamped {
            self.muted = 0;
        }
        if self.stamp != stamped {
            self.viewed = None;
        }
        self.stamp = stamped;
    }

    pub(crate) fn condition(&self) -> Option<Condition> {
        self.condition
    }

    pub(crate) fn needs(&self) -> bool {
        self.condition.is_some_and(|condition| condition.section() == Section::Needs)
    }

    pub(crate) fn confirmed(&self, confirm: Duration) -> bool {
        self.since.is_some() && (self.condition.is_some_and(Condition::immediate) || u128::from(self.held) >= confirm.as_millis())
    }

    pub(crate) fn pending(&self, confirm: Duration) -> Option<Instant> {
        (self.needs() && !self.confirmed(confirm)).then(|| self.since.map(|since| since + confirm)).flatten()
    }

    pub(crate) fn counted(&self, confirm: Duration) -> bool {
        self.needs() && self.confirmed(confirm) && !self.muted()
    }

    pub(crate) fn unseen(&self) -> bool {
        self.stamp != 0 && self.looked != self.stamp
    }

    pub(crate) fn muted(&self) -> bool {
        self.muted != 0 && self.muted == self.stamp
    }

    pub(crate) fn mute(&mut self, on: bool) {
        self.muted = if on { self.stamp } else { 0 };
    }

    pub(crate) fn look(&mut self) {
        self.looked = self.stamp;
        self.viewed = None;
    }

    pub(crate) fn view(&mut self, now: Instant) {
        if self.unseen() {
            self.viewed.get_or_insert(now);
        }
    }

    pub(crate) fn unview(&mut self) {
        self.viewed = None;
    }

    pub(crate) fn seen_at(&self, glimpse: Duration) -> Option<Instant> {
        self.viewed.filter(|_| self.unseen()).map(|at| at + glimpse)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::overview::probe::{Changes, Operation, Recent};

    const NOW: i64 = 1_800_000_000;

    fn summary() -> Summary {
        Summary {
            head: Some("1111111111111111111111111111111111111111".into()),
            place: Place::Branch("main".into()),
            upstream: Some("origin/main".into()),
            sync: Some((0, 0)),
            stashes: 0,
            stashed: None,
            unpublished: false,
            changes: Changes::default(),
            operation: None,
            commits: vec![Recent { oid: "1".repeat(40), author: "Ada".into(), time: NOW - 60, subject: "Start".into() }],
        }
    }

    fn verdict(summary: Summary) -> (Condition, String) {
        let verdict = judge(Path::new("/r/a"), Some(&State::Ready(summary)), false, None, NOW).unwrap();
        (verdict.condition, verdict.reason)
    }

    fn with(edit: impl FnOnce(&mut Summary)) -> (Condition, String) {
        let mut summary = summary();
        edit(&mut summary);
        verdict(summary)
    }

    #[test]
    fn each_local_condition_takes_its_place_and_says_why() {
        let conflict = |summary: &mut Summary| summary.changes = Changes { conflicted: 1, paths: 1, ..Changes::default() };
        let rebase = Operation { kind: Kind::Rebase, branch: Some("topic".into()), step: Some((2, 5)) };
        assert_eq!(
            with(|s| {
                conflict(s);
                s.operation = Some(rebase.clone());
            }),
            (Condition::Conflicted, "Rebase stopped on a conflict · step 2 of 5".into())
        );
        assert_eq!(
            with(|s| {
                conflict(s);
                s.operation = Some(Operation { kind: Kind::Merge, branch: None, step: None });
            }),
            (Condition::Conflicted, "Merge stopped on a conflict".into())
        );
        assert_eq!(
            with(|s| s.operation = Some(Operation { step: Some((3, 5)), ..rebase.clone() })),
            (Condition::Paused, "Rebase paused at step 3 of 5".into())
        );
        assert_eq!(
            with(|s| s.operation = Some(Operation { kind: Kind::Bisect, branch: None, step: None })),
            (Condition::Paused, "Bisecting".into())
        );
        assert_eq!(with(|s| s.sync = Some((1, 3))), (Condition::Diverged, "Diverged: 1 to push, 3 to pull".into()));
        assert_eq!(with(|s| s.sync = None), (Condition::Gone, "Upstream branch was deleted".into()));
        assert_eq!(with(|s| s.sync = Some((2, 0))), (Condition::Ahead, "2 commits to push".into()));
        assert_eq!(with(|s| s.sync = Some((1, 0))), (Condition::Ahead, "1 commit to push".into()));
        assert_eq!(
            with(|s| {
                s.place = Place::Branch("topic".into());
                s.upstream = None;
                s.sync = None;
                s.unpublished = true;
            }),
            (Condition::Unpublished, "Not published yet".into())
        );
        assert_eq!(with(|s| s.sync = Some((0, 5))), (Condition::Behind, "5 behind, clean: safe to pull".into()));
        assert_eq!(
            with(|s| {
                s.sync = Some((0, 5));
                s.changes = Changes { untracked: 2, paths: 2, ..Changes::default() };
            }),
            (Condition::Behind, "5 behind, clean: safe to pull".into())
        );
        assert_eq!(
            with(|s| {
                s.sync = Some((0, 3));
                s.changes = Changes { unstaged: 1, paths: 1, ..Changes::default() };
            }),
            (Condition::BehindChanged, "3 behind, with local changes".into())
        );
        assert_eq!(
            with(|s| s.changes = Changes { staged: 1, unstaged: 2, paths: 3, ..Changes::default() }),
            (Condition::Changed, "3 files changed, 1 staged".into())
        );
        assert_eq!(with(|s| s.changes = Changes { untracked: 1, paths: 1, ..Changes::default() }), (Condition::Changed, "1 file changed".into()));
        assert_eq!(
            with(|s| {
                s.stashes = 2;
                s.stashed = Some(NOW - 21 * 86_400);
            }),
            (Condition::Stashed, "2 stashes, oldest 3 weeks old".into())
        );
        assert_eq!(
            with(|s| {
                s.stashes = 1;
                s.stashed = Some(NOW - 3 * 86_400);
            }),
            (Condition::Quiet, "Clean and up to date".into())
        );
        assert_eq!(
            with(|s| {
                s.place = Place::Detached(Some("v2.3.0".into()));
                s.upstream = None;
                s.sync = None;
            }),
            (Condition::Detached, "Detached at tag v2.3.0".into())
        );
        assert_eq!(
            with(|s| {
                s.place = Place::Detached(None);
                s.upstream = None;
                s.sync = None;
            }),
            (Condition::Detached, "Detached at 11111111".into())
        );
        assert_eq!(verdict(summary()), (Condition::Quiet, "Clean and up to date".into()));
        assert_eq!(
            with(|s| {
                s.upstream = None;
                s.sync = None;
            }),
            (Condition::Quiet, "Clean, no upstream".into())
        );
        assert_eq!(
            with(|s| {
                s.place = Place::Unborn("main".into());
                s.head = None;
                s.upstream = None;
                s.sync = None;
            }),
            (Condition::Quiet, "No commits yet".into())
        );
    }

    #[test]
    fn a_missing_folder_an_unopenable_one_a_failed_status_and_a_hung_one_need_you() {
        let path = Path::new("/nowhere/cedar/api");
        let judged = |state: Option<State>, missing: bool| judge(path, state.as_ref(), missing, None, NOW).map(|verdict| (verdict.condition, verdict.reason));
        assert_eq!(judged(None, false), None);
        assert_eq!(judged(None, true), Some((Condition::Missing, "No longer at /nowhere/cedar/api".into())));
        assert_eq!(judged(Some(State::Missing), false), Some((Condition::Missing, "No longer at /nowhere/cedar/api".into())));
        assert_eq!(
            judged(Some(State::Failed("fatal: bad object HEAD\nmore".into())), false),
            Some((Condition::Failed, "Couldn't read status: fatal: bad object HEAD".into()))
        );
        assert_eq!(judged(Some(State::Unopenable("\n  not a repository\n".into())), false), Some((Condition::Unopenable, "not a repository".into())));
        assert_eq!(judged(Some(State::Unanswered), false), Some((Condition::Unanswered, "Not answering".into())));
        for condition in [Condition::Conflicted, Condition::Paused, Condition::Missing, Condition::Unopenable, Condition::Failed, Condition::Unanswered] {
            assert_eq!(condition.section(), Section::Needs);
        }
        for condition in [Condition::Diverged, Condition::Gone, Condition::Ahead, Condition::Unpublished, Condition::Behind, Condition::Changed, Condition::Stashed, Condition::Detached] {
            assert_eq!(condition.section(), Section::Worth);
        }
        assert_eq!(Condition::Quiet.section(), Section::Quiet);
    }

    #[test]
    fn rows_sort_by_section_then_kept_then_condition_then_activity_then_name_and_muted_ones_go_last() {
        let placed = |name: &str, condition: Condition, kept: bool, muted: bool, activity: i64| Placed {
            section: condition.section(),
            condition,
            kept,
            muted,
            activity,
            name: name.into(),
        };
        let mut rows = vec![
            placed("inventory", Condition::Quiet, false, false, 9),
            placed("docs", Condition::Detached, false, false, 1),
            placed("orders", Condition::Diverged, false, false, 1),
            placed("infra", Condition::Conflicted, false, false, 10),
            placed("auth", Condition::Conflicted, false, false, 20),
            placed("gateway", Condition::Ahead, false, false, 5),
            placed("notifications", Condition::Stashed, true, false, 0),
            placed("billing", Condition::Changed, false, true, 50),
            placed("Cedar-web", Condition::Behind, false, false, 5),
            placed("cart", Condition::Behind, false, false, 5),
        ];
        rows.sort_by(order);
        let names: Vec<&str> = rows.iter().map(|row| row.name.as_str()).collect();
        assert_eq!(names, ["auth", "infra", "notifications", "orders", "gateway", "cart", "Cedar-web", "docs", "billing", "inventory"]);
    }

    #[test]
    fn a_need_counts_once_it_held_for_two_checks_ten_seconds_apart_and_a_mute_lasts_until_it_changes() {
        let confirm = Duration::from_secs(10);
        let start = Instant::now();
        let conflict = Verdict::new(Condition::Conflicted, "Merge stopped on a conflict");
        let mut attention = Attention::default();
        attention.observe(Some(&Verdict::new(Condition::Quiet, "Clean and up to date")), start);
        assert!(!attention.unseen() && !attention.needs() && attention.pending(confirm).is_none());
        attention.observe(Some(&conflict), start + Duration::from_secs(1));
        assert!(attention.unseen() && attention.needs() && !attention.counted(confirm));
        assert_eq!(attention.pending(confirm), Some(start + Duration::from_secs(11)));
        attention.observe(Some(&conflict), start + Duration::from_secs(5));
        assert!(!attention.counted(confirm), "two checks four seconds apart are not enough");
        attention.observe(Some(&conflict), start + Duration::from_secs(11));
        assert!(attention.counted(confirm) && attention.pending(confirm).is_none());
        attention.mute(true);
        assert!(attention.muted() && !attention.counted(confirm));
        attention.observe(Some(&conflict), start + Duration::from_secs(70));
        assert!(attention.muted(), "the same reason keeps the mute");
        let step = Verdict::new(Condition::Conflicted, "Rebase stopped on a conflict · step 3 of 5");
        attention.observe(Some(&step), start + Duration::from_secs(80));
        assert!(!attention.muted() && attention.counted(confirm), "a new reason ends the mute and the condition still holds");
        attention.observe(Some(&Verdict::new(Condition::Quiet, "Clean and up to date")), start + Duration::from_secs(90));
        attention.observe(Some(&conflict), start + Duration::from_secs(95));
        assert!(!attention.counted(confirm), "a condition that went away starts over");
    }

    #[test]
    fn a_change_is_unseen_until_its_row_has_been_in_view_for_a_moment() {
        let glimpse = Duration::from_secs(1);
        let start = Instant::now();
        let mut attention = Attention::default();
        attention.view(start);
        assert_eq!(attention.seen_at(glimpse), None);
        attention.observe(Some(&Verdict::new(Condition::Quiet, "Clean and up to date")), start);
        assert!(!attention.unseen(), "the first reading is where looking starts");
        attention.observe(Some(&Verdict::new(Condition::Ahead, "1 commit to push")), start);
        assert!(attention.unseen());
        attention.view(start + Duration::from_millis(100));
        attention.view(start + Duration::from_millis(600));
        assert_eq!(attention.seen_at(glimpse), Some(start + Duration::from_millis(1100)));
        attention.observe(Some(&Verdict::new(Condition::Ahead, "2 commits to push")), start + Duration::from_millis(900));
        assert_eq!(attention.seen_at(glimpse), None, "a new reason has to be looked at afresh");
        attention.view(start + Duration::from_secs(2));
        attention.unview();
        assert_eq!(attention.seen_at(glimpse), None);
        attention.view(start + Duration::from_secs(3));
        attention.look();
        assert!(!attention.unseen() && attention.seen_at(glimpse).is_none());
    }

    #[test]
    fn a_need_present_at_the_first_reading_is_unseen_and_an_aging_stash_keeps_its_mute() {
        let start = Instant::now();
        let mut first = Attention::default();
        first.observe(Some(&Verdict::new(Condition::Missing, "No longer at ~/r/a")), start);
        assert!(first.unseen() && first.needs());
        first.view(start);
        assert_eq!(first.seen_at(Duration::from_secs(1)), Some(start + Duration::from_secs(1)));
        first.look();
        assert!(!first.unseen());
        let stashed = |days: i64| {
            let verdict = judge(
                Path::new("/r/a"),
                Some(&State::Ready(Summary { stashes: 1, stashed: Some(NOW - 15 * 86_400), ..summary() })),
                false,
                None,
                NOW + (days - 15) * 86_400,
            );
            verdict.unwrap()
        };
        let (two, three) = (stashed(15), stashed(22));
        assert_eq!((two.reason.as_str(), three.reason.as_str()), ("1 stash, 2 weeks old", "1 stash, 3 weeks old"));
        let mut attention = Attention::default();
        attention.observe(Some(&Verdict::new(Condition::Quiet, "Clean and up to date")), start);
        attention.observe(Some(&two), start);
        attention.view(start);
        attention.look();
        attention.mute(true);
        attention.observe(Some(&three), start + Duration::from_secs(60));
        assert!(attention.muted() && !attention.unseen());
        attention.observe(Some(&Verdict::new(Condition::Stashed, "2 stashes, oldest 3 weeks old")), start + Duration::from_secs(90));
        assert!(!attention.muted() && attention.unseen());
    }

    #[test]
    fn ages_read_as_words_in_reasons_and_as_short_marks_in_cells() {
        assert_eq!(age(21 * 86_400), "3 weeks");
        assert_eq!(age(3 * 86_400), "3 days");
        assert_eq!(age(90 * 86_400), "3 months");
        assert_eq!(short_age(30), "now");
        assert_eq!(short_age(25 * 60), "25m");
        assert_eq!(short_age(3 * 3_600), "3h");
        assert_eq!(short_age(2 * 86_400), "2d");
        assert_eq!(short_age(21 * 86_400), "3w");
        assert_eq!(short_age(100 * 86_400), "3mo");
        assert_eq!(short_age(800 * 86_400), "2y");
    }

    #[test]
    fn fetch_trouble_needs_you_and_a_sign_in_counts_at_once() {
        use crate::overview::fetch::Asked;
        let path = Path::new("/r/a");
        let ready = State::Ready(summary());
        let mut fetched = Fetched::new(Path::new("/r/a/.git"));
        let judged = |fetched: &Fetched| judge(path, Some(&ready), false, Some(fetched), NOW).map(|verdict| (verdict.condition, verdict.reason));
        assert_eq!(judged(&fetched), Some((Condition::Quiet, "Clean and up to date".into())));
        fetched.note(Err(Trouble::Offline { host: Some("github.com".into()) }), NOW);
        assert_eq!(judged(&fetched).map(|(condition, _)| condition), Some(Condition::Quiet), "one offline fetch is not trouble yet");
        fetched.note(Err(Trouble::Offline { host: Some("github.com".into()) }), NOW + 60);
        assert_eq!(judged(&fetched), Some((Condition::Offline, "Can't reach github.com".into())));
        fetched.note(Err(Trouble::Failed { said: "bad object".into() }), NOW + 120);
        assert_eq!(judged(&fetched), Some((Condition::FetchFailed, "Fetch keeps failing: bad object".into())));
        fetched.note(Err(Trouble::SignIn { asked: Asked::Passphrase { key: "/k/id".into(), host: None } }), NOW + 180);
        assert_eq!(judged(&fetched), Some((Condition::SignIn, "Needs your SSH key passphrase".into())));
        assert_eq!(Condition::SignIn.section(), Section::Needs);
        assert_eq!((Condition::SignIn.icon(), Condition::Offline.icon()), (Some("lock"), Some("cloud")));
        let stopped = State::Ready(Summary { operation: Some(Operation { kind: Kind::Merge, branch: None, step: None }), ..summary() });
        assert_eq!(judge(path, Some(&stopped), false, Some(&fetched), NOW).map(|verdict| verdict.condition), Some(Condition::Paused));
        let start = Instant::now();
        let mut attention = Attention::default();
        attention.observe(judge(path, Some(&ready), false, Some(&fetched), NOW).as_ref(), start);
        assert!(attention.counted(Duration::from_secs(10)), "a sign-in is counted without the wait");
        fetched.note(Ok(()), NOW + 240);
        let mut offline = Fetched::new(Path::new("/r/a/.git"));
        offline.note(Err(Trouble::Offline { host: None }), NOW);
        offline.note(Err(Trouble::Offline { host: None }), NOW + 1);
        let mut attention = Attention::default();
        attention.observe(judge(path, Some(&ready), false, Some(&offline), NOW).as_ref(), start);
        assert!(!attention.counted(Duration::from_secs(10)), "other trouble waits for the second check");
        assert_eq!(judge(path, Some(&ready), false, Some(&fetched), NOW).map(|verdict| verdict.condition), Some(Condition::Quiet));
    }
}
