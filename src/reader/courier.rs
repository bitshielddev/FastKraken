use super::{
    crew::{Ledger, Role, Talk},
    request::Request,
};
use crate::split::request::Request as Planning;
use serde::{Deserialize, Serialize};
use std::{
    sync::{
        Arc, Condvar, Mutex, MutexGuard,
        atomic::{AtomicBool, AtomicUsize, Ordering},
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

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum Way {
    Agents,
    #[default]
    Request,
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
    pub(crate) room: Option<usize>,
    pub(crate) way: Way,
}

impl Account {
    pub(crate) fn shown(&self) -> String {
        let by = match (self.way, self.means) {
            (Way::Agents, _) => "through",
            (Way::Request, Means::Plan) => "signed in as",
            (Way::Request, Means::Key) => "with the API key",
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
    pub(crate) formless: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Help {
    Usage,
    Billing,
    Limits,
    Connection,
    Model,
    Again,
    Look,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Told {
    pub(crate) text: String,
    pub(crate) help: Option<Help>,
    pub(crate) answer: Option<Arc<str>>,
}

impl Told {
    pub(crate) fn and(&self, more: &str) -> Self {
        Self { text: format!("{} {more}", self.text), ..self.clone() }
    }

    pub(crate) fn traced(self, flight: &Flight) -> Self {
        let trace = guard(&flight.0.trace).clone();
        if let Some(trace) = trace { self.and(&trace) } else { self }
    }

    pub(crate) fn helped(text: impl Into<String>, help: Help) -> Self {
        Self { text: text.into(), help: Some(help), answer: None }
    }
}

impl From<String> for Told {
    fn from(text: String) -> Self {
        Self { text, help: None, answer: None }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Stage {
    #[default]
    Preparing,
    Sending,
    Waiting,
    Thinking,
    Writing(usize),
    Checking,
    Landed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Task {
    Walkthrough,
    Split,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Shape<'a> {
    Free,
    Described,
    Json { name: &'a str, schema: &'a str },
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Letter<'a> {
    pub(crate) account: &'a Account,
    pub(crate) instruction: &'a str,
    pub(crate) input: &'a str,
    pub(crate) longest: usize,
    pub(crate) task: Task,
    pub(crate) shape: Shape<'a>,
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum Order<'a> {
    Walkthrough(&'a Request),
    Split(&'a Planning),
}

impl<'a> Order<'a> {
    pub(crate) fn letter(self) -> Letter<'a> {
        match self {
            Self::Walkthrough(request) => Letter {
                account: request.identity.account(),
                instruction: &request.instruction,
                input: &request.input,
                longest: request.longest,
                task: Task::Walkthrough,
                shape: Shape::Free,
            },
            Self::Split(request) => request.letter(),
        }
    }
}

type HangUp = Box<dyn FnOnce() + Send>;

struct Air {
    stop: AtomicBool,
    hang_up: Mutex<Option<HangUp>>,
    dismiss: Mutex<Vec<HangUp>>,
    ledger: Ledger,
    stage: Mutex<Stage>,
    trace: Mutex<Option<String>>,
    sends: AtomicUsize,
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
        Self(Arc::new(Air { stop: AtomicBool::new(false), hang_up: Mutex::default(), dismiss: Mutex::default(), ledger: Ledger::default(), stage: Mutex::default(), trace: Mutex::default(), sends: AtomicUsize::new(0), began: Instant::now() }))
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
        let dismissed = std::mem::take(&mut *guard(&self.0.dismiss));
        dismissed.into_iter().for_each(|dismiss| dismiss());
    }

    pub(crate) fn also_on_stop(&self, dismiss: impl FnOnce() + Send + 'static) {
        guard(&self.0.dismiss).push(Box::new(dismiss));
        if self.stopped() {
            self.stop();
        }
    }

    pub(crate) fn ledger(&self) -> &Ledger {
        &self.0.ledger
    }

    pub(crate) fn on_stop(&self, hang_up: impl FnOnce() + Send + 'static) {
        *guard(&self.0.hang_up) = Some(Box::new(hang_up));
        if self.stopped() {
            self.stop();
        }
    }

    fn begin(&self, stage: Stage, after: &[Stage]) {
        let mut now = guard(&self.0.stage);
        if after.contains(&now) {
            *now = stage;
        }
    }

    pub(crate) fn sending(&self) {
        self.begin(Stage::Sending, &[Stage::Preparing]);
    }

    pub(crate) fn sent(&self) {
        *guard(&self.0.stage) = Stage::Waiting;
    }

    pub(crate) fn accepted(&self) {
        self.begin(Stage::Thinking, &[Stage::Preparing, Stage::Sending, Stage::Waiting]);
    }

    pub(crate) fn wrote(&self, words: usize) {
        *guard(&self.0.stage) = Stage::Writing(words);
    }

    pub(crate) fn whole(&self) {
        *guard(&self.0.stage) = Stage::Checking;
    }

    pub(crate) fn landed(&self) {
        *guard(&self.0.stage) = Stage::Landed;
    }

    pub(crate) fn stage(&self) -> Stage {
        *guard(&self.0.stage)
    }

    pub(crate) fn leaves(&self) {
        self.0.sends.fetch_add(1, Ordering::AcqRel);
    }

    pub(crate) fn sends(&self) -> usize {
        self.0.sends.load(Ordering::Acquire)
    }

    pub(crate) fn trace(&self, sentence: String) {
        *guard(&self.0.trace) = Some(sentence);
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

    fn stands_by(&self, approved: &Account) -> bool {
        self.account().is_some_and(|now| approved.pays_like(&now))
    }

    fn offer(&self) -> Offer {
        Offer::default()
    }

    fn find_models(&self) -> Result<(), Told> {
        Ok(())
    }

    fn pick(&self, _: &Model) -> Result<(), String> {
        Ok(())
    }

    fn send(&self, order: Order, flight: &Flight) -> Answered;

    fn engage(&self, _: Role, _: &Flight) -> Result<Box<dyn Talk>, Told> {
        Err(self.lacking().into())
    }
}

type Answer = Box<dyn Fn(&Request) -> String + Send>;
type Plan = Box<dyn Fn(&Planning) -> String + Send>;

pub(crate) struct Rehearsal {
    account: Mutex<Option<Account>>,
    sent: Mutex<Vec<Request>>,
    failure: Mutex<Option<Told>>,
    held: Mutex<bool>,
    wrote: Mutex<usize>,
    answer: Mutex<Option<Answer>>,
    asked: Mutex<Vec<Planning>>,
    plan: Mutex<Option<Plan>>,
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
            asked: Mutex::default(),
            plan: Mutex::default(),
            freed: Condvar::new(),
        }
    }

    pub(crate) fn pretend(means: Means) -> Account {
        let (id, name, charge) = match means {
            Means::Plan => ("plan", "lena@example.com", "Your plan. It counts towards the plan's own limits."),
            Means::Key => ("key", "ending 4c7e", "The API account, for every token sent and received."),
        };
        let model = Self::models().into_iter().next();
        Account { id: id.to_owned(), service: "Rehearsal".to_owned(), name: name.to_owned(), means, charge: charge.to_owned(), model, room: None, way: Way::Request }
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

    pub(crate) fn plan(&self, plan: impl Fn(&Planning) -> String + Send + 'static) {
        *guard(&self.plan) = Some(Box::new(plan));
    }

    pub(crate) fn asked(&self) -> Vec<Planning> {
        guard(&self.asked).clone()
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

    fn send(&self, order: Order, flight: &Flight) -> Answered {
        match order {
            Order::Walkthrough(request) => guard(&self.sent).push(request.clone()),
            Order::Split(request) => guard(&self.asked).push(request.clone()),
        }
        flight.leaves();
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
        if let Some(failure) = guard(&self.failure).clone() {
            flight.landed();
            return Err(failure);
        }
        flight.whole();
        Ok(match order {
            Order::Walkthrough(request) => guard(&self.answer).as_ref().map(|answer| answer(request)),
            Order::Split(request) => guard(&self.plan).as_ref().map(|plan| plan(request)),
        })
    }
}
