use std::time::{Duration, Instant};

pub(crate) const TREE: u8 = 1;
pub(crate) const GIT: u8 = 2;

pub(crate) const FLOOR: Duration = Duration::from_millis(50);
pub(crate) const ENTRY: Duration = Duration::from_micros(6);
const QUIET_LEAST: Duration = Duration::from_millis(250);
const QUIET_MOST: Duration = Duration::from_secs(4);
const START_LEAST: Duration = Duration::from_secs(2);
const GAP_LEAST: Duration = Duration::from_secs(1);
const IDLE: u32 = 4;
const RETRY_LEAST: Duration = Duration::from_secs(60);
const RETRY_MOST: Duration = Duration::from_secs(30 * 60);
const WEIGHT: f64 = 0.3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Pace {
    pub(crate) sweep: Duration,
    pub(crate) stale: Duration,
    pub(crate) idle_sweep: Duration,
    pub(crate) idle_stale: Duration,
    pub(crate) unwatched: Duration,
    pub(crate) untracked: Duration,
    pub(crate) quiet: Duration,
    pub(crate) repair: Duration,
    pub(crate) lapse: Duration,
    pub(crate) confirm: Duration,
    pub(crate) glimpse: Duration,
}

impl Default for Pace {
    fn default() -> Self {
        Self {
            sweep: Duration::from_secs(60),
            stale: Duration::from_secs(10 * 60),
            idle_sweep: Duration::from_secs(5 * 60),
            idle_stale: Duration::from_secs(30 * 60),
            unwatched: Duration::from_secs(30 * 60),
            untracked: Duration::from_secs(10 * 60),
            quiet: Duration::from_secs(30),
            repair: Duration::from_secs(30 * 60),
            lapse: Duration::from_secs(60),
            confirm: Duration::from_secs(10),
            glimpse: Duration::from_secs(1),
        }
    }
}

impl Pace {
    pub(crate) fn sweep(&self, active: bool) -> Duration {
        if active { self.sweep } else { self.idle_sweep }
    }

    pub(crate) fn stale(&self, active: bool, live: bool) -> Duration {
        match (live, active) {
            (false, _) => self.unwatched,
            (true, true) => self.stale,
            (true, false) => self.idle_stale,
        }
    }
}

pub(crate) fn retry(failures: u32) -> Duration {
    let doubled = 1u32.checked_shl(failures.saturating_sub(1)).unwrap_or(u32::MAX);
    RETRY_LEAST.saturating_mul(doubled).min(RETRY_MOST)
}

fn idle(active: bool) -> u32 {
    if active { 1 } else { IDLE }
}

pub(crate) fn quiet(status: Duration, bits: u8, active: bool) -> Duration {
    let quiet = if bits & TREE == 0 { QUIET_LEAST } else { (status * 4).clamp(QUIET_LEAST, QUIET_MOST) };
    quiet * idle(active)
}

pub(crate) fn start(quiet: Duration) -> Duration {
    START_LEAST.max(quiet * 8)
}

pub(crate) fn gap(status: Duration, active: bool) -> Duration {
    GAP_LEAST.max(status * 10) * idle(active)
}

pub(crate) fn due(first: Instant, last: Instant, started: Option<Instant>, status: Duration, bits: u8, active: bool) -> Instant {
    let quiet = quiet(status, bits, active);
    let ready = (last + quiet).min(first + start(quiet));
    started.map_or(ready, |at| ready.max(at + gap(status, active)))
}

pub(crate) fn overslept(wait: Duration, slept: Duration) -> bool {
    slept > wait * 2 + Duration::from_secs(1)
}

pub(crate) fn blend(before: Option<Duration>, took: Duration) -> Duration {
    match before {
        Some(before) => before.mul_f64(1. - WEIGHT) + took.mul_f64(WEIGHT),
        None => took,
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Index {
    #[default]
    Normal,
    Trial,
    Untracked,
    Stale,
    Refreshed,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Health {
    pub(crate) index: Index,
    pub(crate) status: Option<Duration>,
    pub(crate) fastest: Option<Duration>,
    pub(crate) full: Option<Duration>,
    pub(crate) last: Option<Duration>,
    pub(crate) counted: Option<Instant>,
    pub(crate) refreshed: Option<Instant>,
    pub(crate) refreshes: u32,
    pub(crate) entries: Option<u32>,
    slow: u8,
}

impl Health {
    pub(crate) fn slow(&self, took: Duration) -> bool {
        let sized = self.entries.map_or(Duration::ZERO, |entries| ENTRY * entries);
        took >= FLOOR.max(self.fastest.map_or(Duration::ZERO, |fastest| fastest * 3)).max(sized)
    }

    pub(crate) fn status(&self) -> Duration {
        self.status.unwrap_or_default()
    }

    pub(crate) fn untracked(&self, now: Instant, pace: &Pace) -> bool {
        match self.index {
            Index::Trial => false,
            Index::Untracked => self.counted.is_none_or(|at| now.saturating_duration_since(at) >= pace.untracked),
            _ => true,
        }
    }

    pub(crate) fn recount(&self, pace: &Pace) -> Option<Instant> {
        match self.index {
            Index::Untracked => self.counted.map(|at| at + pace.untracked),
            _ => None,
        }
    }

    pub(crate) fn trial(&self) -> bool {
        self.index == Index::Trial
    }

    fn healthy(&mut self, took: Duration) {
        self.slow = 0;
        self.fastest = Some(self.fastest.map_or(took, |fastest| fastest.min(took)));
    }

    pub(crate) fn landed(&mut self, took: Duration, untracked: bool, now: Instant) {
        self.status = Some(blend(self.status, took));
        self.last = Some(took);
        let slow = self.slow(took);
        if untracked {
            self.counted = Some(now);
        }
        match self.index {
            Index::Normal if !slow => self.healthy(took),
            Index::Normal => {
                self.slow += 1;
                if self.slow >= 2 {
                    self.slow = 0;
                    self.index = Index::Trial;
                }
            }
            Index::Trial => {
                let cheaper = self.full.is_some_and(|full| took * 2 <= full);
                self.index = if !slow && cheaper { Index::Untracked } else { Index::Stale };
            }
            Index::Untracked if untracked && !slow => {
                self.index = Index::Normal;
                self.healthy(took);
            }
            Index::Untracked if untracked => {}
            Index::Untracked if slow => {
                self.slow += 1;
                if self.slow >= 2 {
                    self.slow = 0;
                    self.index = Index::Stale;
                }
            }
            Index::Untracked => self.slow = 0,
            Index::Stale if !slow => {
                self.index = Index::Normal;
                self.healthy(took);
            }
            Index::Stale => {}
            Index::Refreshed => {
                self.index = Index::Normal;
                if slow {
                    self.fastest = Some(took);
                    self.slow = 0;
                } else {
                    self.healthy(took);
                }
            }
        }
        if untracked {
            self.full = Some(took);
        }
    }

    pub(crate) fn repair(&self, stirred: Option<Instant>, pace: &Pace, now: Instant) -> Option<Instant> {
        if self.index != Index::Stale {
            return None;
        }
        let quiet = stirred.map_or(now, |at| at + pace.quiet);
        Some(self.refreshed.map_or(quiet, |at| quiet.max(at + pace.repair)))
    }

    pub(crate) fn refreshing(&mut self, now: Instant) {
        self.refreshed = Some(now);
        self.refreshes += 1;
        self.index = Index::Refreshed;
    }

    pub(crate) fn postponed(&mut self, now: Instant) {
        self.refreshed = Some(now);
    }

    pub(crate) fn failed(&mut self) {
        if self.index == Index::Trial {
            self.index = Index::Normal;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(value: u64) -> Duration {
        Duration::from_millis(value)
    }

    #[test]
    fn the_quiet_window_start_deadline_and_gap_follow_the_status_time() {
        assert_eq!(quiet(ms(10), TREE, true), ms(250));
        assert_eq!(quiet(ms(200), TREE, true), ms(800));
        assert_eq!(quiet(ms(3_000), TREE, true), ms(4_000));
        assert_eq!(quiet(ms(3_000), GIT, true), ms(250));
        assert_eq!(quiet(ms(200), TREE, false), ms(3_200));
        assert_eq!(start(ms(250)), ms(2_000));
        assert_eq!(start(ms(800)), ms(6_400));
        assert_eq!(gap(ms(17), true), ms(1_000));
        assert_eq!(gap(ms(400), true), ms(4_000));
        assert_eq!(gap(ms(17), false), ms(4_000));
        let first = Instant::now();
        assert_eq!(due(first, first, None, ms(10), TREE, true), first + ms(250));
        let busy = first + ms(1_900);
        assert_eq!(due(first, busy, None, ms(10), TREE, true), first + ms(2_000));
        assert_eq!(due(first, first, Some(first - ms(100)), ms(10), TREE, true), first + ms(900));
        assert_eq!(due(first, first, Some(first - ms(100)), ms(10), GIT, false), first + ms(3_900));
    }

    #[test]
    fn a_noisy_tree_is_checked_at_most_once_a_gap() {
        let begin = Instant::now();
        let mut started: Option<Instant> = None;
        let mut checks = 0;
        let mut first = None;
        let mut clock = begin;
        while clock < begin + Duration::from_secs(10) {
            let since = *first.get_or_insert(clock);
            if due(since, clock, started, ms(17), TREE, true) <= clock {
                checks += 1;
                started = Some(clock);
                first = None;
            }
            clock += ms(20);
        }
        assert!((4..=6).contains(&checks), "{checks}");
    }

    #[test]
    fn a_failing_status_waits_one_minute_then_doubles_up_to_half_an_hour() {
        let waits: Vec<u64> = [1, 2, 3, 4, 5, 6, 7, 40].into_iter().map(|failures| retry(failures).as_secs() / 60).collect();
        assert_eq!(waits, [1, 2, 4, 8, 16, 30, 30, 30]);
    }

    #[test]
    fn the_status_time_is_blended_and_the_pace_slows_while_inactive() {
        assert_eq!(blend(None, ms(100)), ms(100));
        assert_eq!(blend(Some(ms(100)), ms(200)), ms(130));
        let pace = Pace::default();
        assert_eq!((pace.sweep(true), pace.sweep(false)), (Duration::from_secs(60), Duration::from_secs(300)));
        assert_eq!(pace.stale(true, true), Duration::from_secs(600));
        assert_eq!(pace.stale(false, true), Duration::from_secs(1_800));
        assert_eq!(pace.stale(true, false), Duration::from_secs(1_800));
    }

    #[test]
    fn two_slow_checks_try_without_untracked_files_and_a_fast_trial_counts_them_every_ten_minutes() {
        let pace = Pace::default();
        let now = Instant::now();
        let mut health = Health::default();
        health.landed(ms(12), true, now);
        assert_eq!((health.index, health.fastest), (Index::Normal, Some(ms(12))));
        assert!(!health.slow(ms(35)));
        assert!(health.slow(ms(50)));
        health.landed(ms(340), true, now);
        assert_eq!(health.index, Index::Normal);
        health.landed(ms(20), true, now);
        health.landed(ms(340), true, now);
        assert_eq!(health.index, Index::Normal);
        health.landed(ms(350), true, now);
        assert_eq!(health.index, Index::Trial);
        assert!(!health.untracked(now, &pace));
        health.landed(ms(30), false, now);
        assert_eq!(health.index, Index::Untracked);
        assert!(!health.untracked(now + ms(1_000), &pace));
        assert_eq!(health.recount(&pace), Some(now + pace.untracked));
        assert!(health.untracked(now + pace.untracked, &pace));
        let later = now + pace.untracked;
        health.landed(ms(330), true, later);
        assert_eq!((health.index, health.counted), (Index::Untracked, Some(later)));
        health.landed(ms(28), false, later);
        assert_eq!(health.index, Index::Untracked);
        health.landed(ms(25), true, later + pace.untracked);
        assert_eq!(health.index, Index::Normal);
        assert_eq!(health.repair(Some(now), &pace, now), None);
    }

    #[test]
    fn a_slow_trial_means_a_stale_index_refreshed_once_when_quiet() {
        let pace = Pace::default();
        let now = Instant::now();
        let mut health = Health::default();
        for _ in 0..2 {
            health.landed(ms(110), true, now);
        }
        assert_eq!((health.index, health.fastest), (Index::Trial, None));
        health.landed(ms(105), false, now);
        assert_eq!(health.index, Index::Stale);
        assert!(health.untracked(now, &pace));
        assert_eq!(health.repair(Some(now), &pace, now), Some(now + pace.quiet));
        assert_eq!(health.repair(None, &pace, now), Some(now));
        health.landed(ms(112), true, now);
        assert_eq!(health.index, Index::Stale);
        let quiet = now + pace.quiet;
        health.refreshing(quiet);
        assert_eq!((health.index, health.refreshes), (Index::Refreshed, 1));
        health.landed(ms(16), true, quiet);
        assert_eq!((health.index, health.fastest), (Index::Normal, Some(ms(16))));
        assert!(health.slow(ms(50)) && !health.slow(ms(49)));

        let mut huge = Health::default();
        for _ in 0..2 {
            huge.landed(ms(900), true, now);
        }
        huge.landed(ms(800), false, now);
        huge.refreshing(now);
        huge.landed(ms(880), true, now);
        assert_eq!((huge.index, huge.fastest), (Index::Normal, Some(ms(880))));
        huge.landed(ms(900), true, now);
        huge.landed(ms(910), true, now);
        assert_eq!(huge.index, Index::Normal);
        for _ in 0..2 {
            huge.landed(ms(3_000), true, now);
        }
        huge.landed(ms(2_900), false, now);
        assert_eq!(huge.index, Index::Stale);
        assert_eq!(huge.repair(Some(now), &pace, now), Some(now + pace.repair));
    }

    #[test]
    fn a_large_repository_with_a_sound_index_is_not_taken_for_a_stale_one() {
        let pace = Pace::default();
        let now = Instant::now();
        let mut large = Health { entries: Some(100_000), ..Health::default() };
        for took in [483, 158, 150, 161, 149] {
            large.landed(ms(took), true, now);
        }
        assert_eq!((large.index, large.fastest), (Index::Normal, Some(ms(149))));
        assert_eq!(large.repair(Some(now), &pace, now), None);
        for _ in 0..2 {
            large.landed(ms(5_100), true, now);
        }
        assert_eq!(large.index, Index::Trial);
        large.landed(ms(2_480), false, now);
        assert_eq!(large.index, Index::Stale);

        let mut clone = Health { entries: Some(5_000), ..Health::default() };
        for took in [93, 89] {
            clone.landed(ms(took), true, now);
        }
        assert_eq!(clone.index, Index::Trial);
        clone.landed(ms(85), false, now);
        assert_eq!(clone.index, Index::Stale);
        clone.refreshing(now);
        clone.landed(ms(15), true, now);
        assert_eq!((clone.index, clone.fastest), (Index::Normal, Some(ms(15))));

        let mut costly = Health { entries: Some(4_000), ..Health::default() };
        for took in [347, 352] {
            costly.landed(ms(took), true, now);
        }
        costly.landed(ms(47), false, now);
        assert_eq!(costly.index, Index::Untracked);
    }

    #[test]
    fn a_trial_that_fails_starts_over_and_a_failed_refresh_waits_before_the_next() {
        let pace = Pace::default();
        let now = Instant::now();
        let mut health = Health::default();
        for _ in 0..2 {
            health.landed(ms(120), true, now);
        }
        assert!(health.trial());
        health.failed();
        assert_eq!(health.index, Index::Normal);
        health.landed(ms(120), true, now);
        assert_eq!(health.index, Index::Normal);
        health.landed(ms(120), true, now);
        health.landed(ms(118), false, now);
        assert_eq!(health.index, Index::Stale);
        health.failed();
        assert_eq!(health.index, Index::Stale);
        health.postponed(now);
        assert_eq!((health.index, health.refreshes), (Index::Stale, 0));
        assert_eq!(health.repair(None, &pace, now), Some(now + pace.repair));
    }

    #[test]
    fn a_timer_that_fires_long_after_its_time_means_the_mac_slept() {
        assert!(!overslept(Duration::from_secs(60), Duration::from_secs(61)));
        assert!(!overslept(Duration::from_secs(60), Duration::from_secs(121)));
        assert!(overslept(Duration::from_secs(60), Duration::from_secs(122)));
        assert!(overslept(ms(250), Duration::from_secs(2)));
        assert!(!overslept(ms(250), ms(1_400)));
    }

    #[test]
    fn an_index_fixed_elsewhere_ends_the_episode() {
        let now = Instant::now();
        let mut health = Health::default();
        for took in [120, 118, 115] {
            health.landed(ms(took), took != 115, now);
        }
        assert_eq!(health.index, Index::Stale);
        health.landed(ms(14), true, now);
        assert_eq!((health.index, health.refreshes), (Index::Normal, 0));
        let mut costly = Health::default();
        for took in [300, 320] {
            costly.landed(ms(took), true, now);
        }
        costly.landed(ms(40), false, now);
        assert_eq!(costly.index, Index::Untracked);
        for _ in 0..2 {
            costly.landed(ms(260), false, now);
        }
        assert_eq!(costly.index, Index::Stale);
    }
}
