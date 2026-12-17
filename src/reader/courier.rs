use super::request::Request;
use serde::{Deserialize, Serialize};
use std::{
    sync::{Condvar, Mutex},
    time::Duration,
};

const PATIENCE: Duration = Duration::from_secs(20);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum Means {
    Plan,
    Key,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Account {
    pub(crate) id: String,
    pub(crate) service: String,
    pub(crate) name: String,
    pub(crate) means: Means,
    pub(crate) charge: String,
}

impl Account {
    pub(crate) fn shown(&self) -> String {
        let by = match self.means {
            Means::Plan => "signed in as",
            Means::Key => "with the API key",
        };
        format!("{}, {by} {}", self.service, self.name)
    }
}

pub(crate) trait Courier: Send + Sync {
    fn account(&self) -> Option<Account>;

    fn lacking(&self) -> String {
        "No account is connected.".to_owned()
    }

    fn look_again(&self) {}

    fn send(&self, request: &Request) -> Result<Option<String>, String>;
}

type Answer = Box<dyn Fn(&Request) -> String + Send>;

pub(crate) struct Rehearsal {
    account: Mutex<Option<Account>>,
    sent: Mutex<Vec<Request>>,
    failure: Mutex<Option<String>>,
    held: Mutex<bool>,
    answer: Mutex<Option<Answer>>,
    freed: Condvar,
}

impl Rehearsal {
    pub(crate) fn new(account: Option<Account>) -> Self {
        Self { account: Mutex::new(account), sent: Mutex::default(), failure: Mutex::default(), held: Mutex::default(), answer: Mutex::default(), freed: Condvar::new() }
    }

    pub(crate) fn pretend(means: Means) -> Account {
        let (id, name, charge) = match means {
            Means::Plan => ("plan", "lena@example.com", "Your plan. It counts towards the plan's own limits."),
            Means::Key => ("key", "ending 4c7e", "The API account, for every token sent and received."),
        };
        Account { id: id.to_owned(), service: "Rehearsal".to_owned(), name: name.to_owned(), means, charge: charge.to_owned() }
    }

    pub(crate) fn switch(&self, account: Option<Account>) {
        *self.account.lock().unwrap_or_else(|held| held.into_inner()) = account;
    }

    pub(crate) fn fail(&self, error: Option<&str>) {
        *self.failure.lock().unwrap_or_else(|held| held.into_inner()) = error.map(str::to_owned);
    }

    pub(crate) fn answer(&self, answer: impl Fn(&Request) -> String + Send + 'static) {
        *self.answer.lock().unwrap_or_else(|held| held.into_inner()) = Some(Box::new(answer));
    }

    pub(crate) fn hold(&self, held: bool) {
        *self.held.lock().unwrap_or_else(|held| held.into_inner()) = held;
        self.freed.notify_all();
    }

    pub(crate) fn sent(&self) -> Vec<Request> {
        self.sent.lock().unwrap_or_else(|held| held.into_inner()).clone()
    }
}

impl Courier for Rehearsal {
    fn account(&self) -> Option<Account> {
        self.account.lock().unwrap_or_else(|held| held.into_inner()).clone()
    }

    fn send(&self, request: &Request) -> Result<Option<String>, String> {
        self.sent.lock().unwrap_or_else(|held| held.into_inner()).push(request.clone());
        let held = self.held.lock().unwrap_or_else(|held| held.into_inner());
        drop(self.freed.wait_timeout_while(held, PATIENCE, |held| *held));
        if let Some(failure) = self.failure.lock().unwrap_or_else(|held| held.into_inner()).clone() {
            return Err(failure);
        }
        Ok(self.answer.lock().unwrap_or_else(|held| held.into_inner()).as_ref().map(|answer| answer(request)))
    }
}
