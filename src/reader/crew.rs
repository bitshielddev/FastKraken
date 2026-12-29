use super::courier::{Flight, Model, Told};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Tool {
    pub(crate) name: &'static str,
    pub(crate) told: &'static str,
    pub(crate) takes: Value,
}

pub(crate) trait Tools: Send + Sync {
    fn offered(&self) -> Vec<Tool>;

    fn call(&self, name: &str, given: &Value) -> Result<String, String>;

    fn settled(&self) -> bool;

    fn begin(&self) {}
}

pub(crate) struct Role {
    pub(crate) instruction: String,
    pub(crate) model: Model,
    pub(crate) tools: Arc<dyn Tools>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Ended {
    Settled,
    Quiet,
    Spent,
    Failed(Told),
}

pub(crate) trait Talk: Send {
    fn ask(&mut self, prompt: &str, flight: &Flight) -> Ended;
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Pass {
    #[default]
    Reading,
    Writing,
    Reviewing,
    Mending,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Progress {
    pub(crate) pass: Pass,
    pub(crate) readers: usize,
    pub(crate) read: usize,
    pub(crate) files: usize,
    pub(crate) findings: usize,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Usage {
    pub(crate) taken: u64,
    pub(crate) held: u64,
    pub(crate) wrote: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Cap {
    pub(crate) tokens: u64,
    pub(crate) time: Duration,
}

#[derive(Default)]
pub(crate) struct Ledger {
    taken: AtomicU64,
    held: AtomicU64,
    wrote: AtomicU64,
    asked: AtomicUsize,
    squeezed: AtomicUsize,
    cap: Mutex<Option<(u64, Instant)>>,
    kept: Mutex<Option<Cap>>,
    progress: Mutex<Option<Progress>>,
}

impl Usage {
    pub(crate) fn fresh(self) -> u64 {
        self.taken + self.wrote
    }
}

impl Ledger {
    fn cap(&self) -> Option<(u64, Instant)> {
        *self.cap.lock().unwrap_or_else(|held| held.into_inner())
    }

    pub(crate) fn within(&self, cap: Cap) {
        *self.cap.lock().unwrap_or_else(|held| held.into_inner()) = Some((cap.tokens, Instant::now() + cap.time));
    }

    pub(crate) fn add(&self, usage: Usage) {
        self.taken.fetch_add(usage.taken, Ordering::AcqRel);
        self.held.fetch_add(usage.held, Ordering::AcqRel);
        self.wrote.fetch_add(usage.wrote, Ordering::AcqRel);
        self.asked.fetch_add(1, Ordering::AcqRel);
    }

    pub(crate) fn usage(&self) -> Usage {
        Usage { taken: self.taken.load(Ordering::Acquire), held: self.held.load(Ordering::Acquire), wrote: self.wrote.load(Ordering::Acquire) }
    }

    pub(crate) fn asked(&self) -> usize {
        self.asked.load(Ordering::Acquire)
    }

    pub(crate) fn squeeze(&self) {
        self.squeezed.fetch_add(1, Ordering::AcqRel);
    }

    pub(crate) fn squeezed(&self) -> usize {
        self.squeezed.load(Ordering::Acquire)
    }

    pub(crate) fn most(&self) -> Option<u64> {
        self.cap().map(|(tokens, _)| tokens)
    }

    pub(crate) fn keep(&self, kept: Option<Cap>) {
        *self.kept.lock().unwrap_or_else(|held| held.into_inner()) = kept;
    }

    pub(crate) fn spent(&self) -> bool {
        let kept = self.kept.lock().unwrap_or_else(|held| held.into_inner()).unwrap_or(Cap { tokens: 0, time: Duration::ZERO });
        self.cap().is_some_and(|(tokens, until)| self.usage().fresh() + kept.tokens >= tokens || Instant::now() + kept.time >= until)
    }

    pub(crate) fn progress(&self) -> Option<Progress> {
        *self.progress.lock().unwrap_or_else(|held| held.into_inner())
    }

    pub(crate) fn note(&self, change: impl FnOnce(&mut Progress)) {
        change(self.progress.lock().unwrap_or_else(|held| held.into_inner()).get_or_insert_default());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_run_is_spent_by_new_tokens_or_by_time_and_not_by_what_the_service_still_held() {
        let ledger = Ledger::default();
        ledger.add(Usage { taken: 900, held: 50_000, wrote: 90 });
        assert!(!ledger.spent(), "there is no cap yet");
        ledger.within(Cap { tokens: 1_000, time: Duration::from_secs(60) });
        assert!(!ledger.spent());
        ledger.add(Usage { taken: 0, held: 0, wrote: 10 });
        assert!(ledger.spent());
        assert_eq!((ledger.usage(), ledger.asked()), (Usage { taken: 900, held: 50_000, wrote: 100 }, 2));
        let reading = Ledger::default();
        reading.within(Cap { tokens: 1_000, time: Duration::from_secs(60) });
        reading.keep(Some(Cap { tokens: 400, time: Duration::from_secs(10) }));
        reading.add(Usage { taken: 600, held: 0, wrote: 0 });
        assert!(reading.spent(), "the readers leave something for the writer");
        reading.keep(None);
        assert!(!reading.spent());
        let late = Ledger::default();
        late.within(Cap { tokens: u64::MAX, time: Duration::ZERO });
        assert!(late.spent());
    }

    #[test]
    fn progress_is_unknown_until_the_first_note() {
        let ledger = Ledger::default();
        assert_eq!(ledger.progress(), None);
        ledger.note(|progress| (progress.files, progress.read) = (308, 40));
        ledger.note(|progress| progress.pass = Pass::Writing);
        assert_eq!(ledger.progress(), Some(Progress { pass: Pass::Writing, files: 308, read: 40, ..Progress::default() }));
    }
}
