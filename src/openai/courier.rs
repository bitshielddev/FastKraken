use super::office::{Choice, Connection, Health, Office, unusable};
use crate::reader::{Account, Courier, Means, Request};
use std::{path::PathBuf, sync::Arc};

pub(super) struct Connected {
    pub(super) office: Arc<Office>,
    pub(super) directory: PathBuf,
}

pub(super) const PLAN_CHARGE: &str = "Your ChatGPT plan. It counts towards the plan's own limits, or uses your ChatGPT credits if you allow that in ChatGPT.";
const CHANGED: &str = "The connection for this repository changed.";
pub(super) const KEY_CHARGE: &str = "The OpenAI organization that owns this key, for every token sent and received. This is separate from any ChatGPT plan.";

pub(super) fn account(connection: &Connection) -> Account {
    let charge = match connection.means {
        Means::Plan => PLAN_CHARGE,
        Means::Key => KEY_CHARGE,
    };
    Account { id: connection.id.clone(), service: "OpenAI".to_owned(), name: connection.title(), means: connection.means, charge: charge.to_owned() }
}

pub(super) fn lacking(choice: &Choice) -> Option<String> {
    match choice {
        Choice::None => Some("No connection is chosen for this repository.".to_owned()),
        Choice::Gone => Some("The connection this repository used was removed. Choose which one to use now.".to_owned()),
        Choice::One(connection) => connection.lacking(),
    }
}

impl Courier for Connected {
    fn account(&self) -> Option<Account> {
        match self.office.chosen(&self.directory) {
            Choice::One(connection) if connection.health == Health::Ready => Some(account(&connection)),
            _ => None,
        }
    }

    fn lacking(&self) -> String {
        lacking(&self.office.chosen(&self.directory)).unwrap_or_default()
    }

    fn look_again(&self) {
        self.office.look_again();
    }

    fn send(&self, request: &Request) -> Result<Option<String>, String> {
        let unsent = |text: String| format!("{text} Nothing was sent.");
        let approved = request.identity.account();
        let stands = || match self.office.chosen(&self.directory) {
            Choice::One(connection) if connection.id == approved.id && connection.health != Health::Ready => Err(unsent(unusable(&connection).text())),
            Choice::One(connection) if account(&connection) == *approved => Ok(()),
            _ => Err(unsent(CHANGED.to_owned())),
        };
        stands()?;
        let loan = self.office.lend(&approved.id).map_err(|trouble| unsent(trouble.text()))?;
        if account(&loan.connection) != *approved {
            return Err(unsent(CHANGED.to_owned()));
        }
        stands()?;
        Err(unsent("This version of FastKraken cannot write walkthroughs yet.".to_owned()))
    }
}
