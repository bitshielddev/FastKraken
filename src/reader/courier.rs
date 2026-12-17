use super::request::Request;
use std::{
    sync::{Condvar, Mutex},
    time::Duration,
};

const PATIENCE: Duration = Duration::from_secs(20);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Means {
    Plan,
    Key,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Account {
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

    fn send(&self, request: &Request) -> Result<(), String>;
}

pub(crate) struct Rehearsal {
    account: Mutex<Option<Account>>,
    sent: Mutex<Vec<Request>>,
    failure: Mutex<Option<String>>,
    held: Mutex<bool>,
    freed: Condvar,
}

impl Rehearsal {
    pub(crate) fn new(account: Option<Account>) -> Self {
        Self { account: Mutex::new(account), sent: Mutex::default(), failure: Mutex::default(), held: Mutex::default(), freed: Condvar::new() }
    }

    pub(crate) fn pretend(means: Means) -> Account {
        let (name, charge) = match means {
            Means::Plan => ("lena@example.com", "Your plan. It counts towards the plan's own limits."),
            Means::Key => ("ending 4c7e", "The API account, for every token sent and received."),
        };
        Account { service: "Rehearsal".to_owned(), name: name.to_owned(), means, charge: charge.to_owned() }
    }

    pub(crate) fn switch(&self, account: Option<Account>) {
        *self.account.lock().unwrap_or_else(|held| held.into_inner()) = account;
    }

    pub(crate) fn fail(&self, error: Option<&str>) {
        *self.failure.lock().unwrap_or_else(|held| held.into_inner()) = error.map(str::to_owned);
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

    fn send(&self, request: &Request) -> Result<(), String> {
        self.sent.lock().unwrap_or_else(|held| held.into_inner()).push(request.clone());
        let held = self.held.lock().unwrap_or_else(|held| held.into_inner());
        drop(self.freed.wait_timeout_while(held, PATIENCE, |held| *held));
        self.failure.lock().unwrap_or_else(|held| held.into_inner()).clone().map_or(Ok(()), Err)
    }
}
