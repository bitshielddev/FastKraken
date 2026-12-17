use super::request::Request;
use serde::{Deserialize, Serialize};
use std::{
    sync::{
        Arc, Condvar, Mutex, MutexGuard,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

const PATIENCE: Duration = Duration::from_secs(20);
const TURN: Duration = Duration::from_millis(20);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum Means {
    Plan,
    Key,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Model {
    pub(crate) slug: String,
    pub(crate) name: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Account {
    pub(crate) id: String,
    pub(crate) service: String,
    pub(crate) name: String,
    pub(crate) means: Means,
    pub(crate) charge: String,
    pub(crate) model: Option<Model>,
}

impl Account {
    pub(crate) fn shown(&self) -> String {
        let by = match self.means {
            Means::Plan => "signed in as",
            Means::Key => "with the API key",
        };
        format!("{}, {by} {}", self.service, self.name)
    }

    pub(crate) fn pays_like(&self, other: &Self) -> bool {
        let who = |account: &Self| (account.id.clone(), account.name.clone(), account.means);
        who(self) == who(other)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Offer {
    pub(crate) models: Vec<Model>,
    pub(crate) note: Option<String>,
    pub(crate) picked: bool,
    pub(crate) stale: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Help {
    Usage,
    Billing,
    Limits,
    Connection,
    Model,
    Again,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Told {
    pub(crate) text: String,
    pub(crate) help: Option<Help>,
}

impl Told {
    pub(crate) fn helped(text: impl Into<String>, help: Help) -> Self {
        Self { text: text.into(), help: Some(help) }
    }
}

impl From<String> for Told {
    fn from(text: String) -> Self {
        Self { text, help: None }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Stage {
    #[default]
    Preparing,
    Waiting,
    Writing(usize),
    Landed,
}

type HangUp = Box<dyn FnOnce() + Send>;

struct Air {
    stop: AtomicBool,
    hang_up: Mutex<Option<HangUp>>,
    stage: Mutex<Stage>,
    began: Instant,
}

#[derive(Clone)]
pub(crate) struct Flight(Arc<Air>);

pub(crate) struct Leash(Flight);

fn guard<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|held| held.into_inner())
}

impl Flight {
    pub(crate) fn new() -> Self {
        Self(Arc::new(Air { stop: AtomicBool::new(false), hang_up: Mutex::default(), stage: Mutex::default(), began: Instant::now() }))
    }

    pub(crate) fn stopped(&self) -> bool {
        self.0.stop.load(Ordering::Acquire)
    }

    pub(crate) fn stop_sign(&self) -> &AtomicBool {
        &self.0.stop
    }

    fn stop(&self) {
        self.0.stop.store(true, Ordering::Release);
        let hang_up = guard(&self.0.hang_up).take();
        if let Some(hang_up) = hang_up {
            hang_up();
        }
    }

    pub(crate) fn on_stop(&self, hang_up: impl FnOnce() + Send + 'static) {
        *guard(&self.0.hang_up) = Some(Box::new(hang_up));
        if self.stopped() {
            self.stop();
        }
    }

    pub(crate) fn sent(&self) {
        *guard(&self.0.stage) = Stage::Waiting;
    }

    pub(crate) fn wrote(&self, words: usize) {
        *guard(&self.0.stage) = Stage::Writing(words);
    }

    pub(crate) fn landed(&self) {
        *guard(&self.0.stage) = Stage::Landed;
    }

    pub(crate) fn stage(&self) -> Stage {
        *guard(&self.0.stage)
    }

    pub(crate) fn lasted(&self) -> Duration {
        self.0.began.elapsed()
    }

    pub(crate) fn held(&self) -> Leash {
        Leash(self.clone())
    }
}

impl Leash {
    pub(crate) fn flight(&self) -> &Flight {
        &self.0
    }
}

impl Drop for Leash {
    fn drop(&mut self) {
        self.0.stop();
    }
}

pub(crate) type Answered = Result<Option<String>, Told>;

pub(crate) trait Courier: Send + Sync {
    fn account(&self) -> Option<Account>;

    fn lacking(&self) -> String {
        "No account is connected.".to_owned()
    }

    fn look_again(&self) {}

    fn offer(&self) -> Offer {
        Offer::default()
    }

    fn find_models(&self) -> Result<(), Told> {
        Ok(())
    }

    fn pick(&self, _: &Model) -> Result<(), String> {
        Ok(())
    }

    fn send(&self, request: &Request, flight: &Flight) -> Answered;
}

type Answer = Box<dyn Fn(&Request) -> String + Send>;

pub(crate) struct Rehearsal {
    account: Mutex<Option<Account>>,
    sent: Mutex<Vec<Request>>,
    failure: Mutex<Option<Told>>,
    held: Mutex<bool>,
    wrote: Mutex<usize>,
    answer: Mutex<Option<Answer>>,
    freed: Condvar,
}

impl Rehearsal {
    pub(crate) fn new(account: Option<Account>) -> Self {
        Self {
            account: Mutex::new(account),
            sent: Mutex::default(),
            failure: Mutex::default(),
            held: Mutex::default(),
            wrote: Mutex::default(),
            answer: Mutex::default(),
            freed: Condvar::new(),
        }
    }

    pub(crate) fn pretend(means: Means) -> Account {
        let (id, name, charge) = match means {
            Means::Plan => ("plan", "lena@example.com", "Your plan. It counts towards the plan's own limits."),
            Means::Key => ("key", "ending 4c7e", "The API account, for every token sent and received."),
        };
        let model = Self::models().into_iter().next();
        Account { id: id.to_owned(), service: "Rehearsal".to_owned(), name: name.to_owned(), means, charge: charge.to_owned(), model }
    }

    pub(crate) fn models() -> Vec<Model> {
        [("rehearsal-large", "Rehearsal Large"), ("rehearsal-small", "Rehearsal Small")].map(|(slug, name)| Model { slug: slug.to_owned(), name: name.to_owned() }).to_vec()
    }

    pub(crate) fn switch(&self, account: Option<Account>) {
        *guard(&self.account) = account;
    }

    pub(crate) fn fail(&self, error: Option<&str>) {
        self.refuse(error.map(|error| error.to_owned().into()));
    }

    pub(crate) fn refuse(&self, told: Option<Told>) {
        *guard(&self.failure) = told;
    }

    pub(crate) fn answer(&self, answer: impl Fn(&Request) -> String + Send + 'static) {
        *guard(&self.answer) = Some(Box::new(answer));
    }

    pub(crate) fn hold(&self, held: bool) {
        *guard(&self.held) = held;
        self.freed.notify_all();
    }

    pub(crate) fn write(&self, words: usize) {
        *guard(&self.wrote) = words;
    }

    pub(crate) fn sent(&self) -> Vec<Request> {
        guard(&self.sent).clone()
    }
}

impl Courier for Rehearsal {
    fn account(&self) -> Option<Account> {
        guard(&self.account).clone()
    }

    fn offer(&self) -> Offer {
        Offer { models: Self::models(), ..Offer::default() }
    }

    fn pick(&self, model: &Model) -> Result<(), String> {
        if let Some(account) = guard(&self.account).as_mut() {
            account.model = Some(model.clone());
        }
        Ok(())
    }

    fn send(&self, request: &Request, flight: &Flight) -> Answered {
        guard(&self.sent).push(request.clone());
        flight.sent();
        let until = Instant::now() + PATIENCE;
        let mut held = guard(&self.held);
        while *held && !flight.stopped() && Instant::now() < until {
            let words = *guard(&self.wrote);
            if words > 0 {
                flight.wrote(words);
            }
            held = self.freed.wait_timeout(held, TURN).unwrap_or_else(|held| held.into_inner()).0;
        }
        drop(held);
        flight.landed();
        if let Some(failure) = guard(&self.failure).clone() {
            return Err(failure);
        }
        Ok(guard(&self.answer).as_ref().map(|answer| answer(request)))
    }
}
