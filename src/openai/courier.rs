use super::{
    generate::{Asked, cancelled, patience},
    office::{Choice, Connection, Health, Office, unusable},
    trouble::{Kind, Trouble},
};
use crate::reader::{Account, Answered, Courier, Flight, Help, Means, Model, Offer, Request, Told};
use std::{path::PathBuf, sync::Arc};

pub(super) struct Connected {
    pub(super) office: Arc<Office>,
    pub(super) directory: PathBuf,
}

pub(super) const PLAN_CHARGE: &str = "Your ChatGPT plan. It counts towards the plan's own limits, or uses your ChatGPT credits if you allow that in ChatGPT.";
const CHANGED: &str = "The connection for this repository changed.";
const UNSENT: &str = "Nothing was sent.";
const REFUSED: &str = "The changes had been sent to OpenAI by then, but it turned the request away and wrote nothing.";
const SWITCHED: &str = "The model for this connection changed.";
pub(super) const KEY_CHARGE: &str = "The OpenAI organization that owns this key, for every token sent and received. This is separate from any ChatGPT plan.";

pub(super) fn lacking(choice: &Choice) -> Option<String> {
    match choice {
        Choice::None => Some("No connection is chosen for this repository.".to_owned()),
        Choice::Gone => Some("The connection this repository used was removed. Choose which one to use now.".to_owned()),
        Choice::One(connection) => connection.lacking(),
    }
}

fn help(kind: Kind) -> Option<Help> {
    Some(match kind {
        Kind::Limit => Help::Usage,
        Kind::Funds => Help::Billing,
        Kind::Spend => Help::Limits,
        Kind::Model | Kind::Large => Help::Model,
        Kind::NoPlan | Kind::Ended | Kind::NotEligible | Kind::Registration | Kind::Doubted | Kind::KeyRefused | Kind::Refused => Help::Connection,
        _ => return None,
    })
}

pub(super) fn told(trouble: &Trouble) -> Told {
    Told { text: trouble.text(), help: help(trouble.kind), answer: None }
}

fn told_for(connection: &Connection, trouble: &Trouble) -> Told {
    let told = told(trouble);
    let elsewhere = connection.host().is_some() && matches!(told.help, Some(Help::Billing | Help::Limits));
    if elsewhere { Told { help: None, ..told } } else { told }
}

fn ending(told: Told, refused: bool) -> Told {
    told.and(if refused { REFUSED } else { UNSENT })
}

pub(super) fn account(connection: &Connection, model: Option<Model>) -> Account {
    let charge = match (connection.means, connection.host()) {
        (Means::Plan, _) => PLAN_CHARGE.to_owned(),
        (Means::Key, None) => KEY_CHARGE.to_owned(),
        (Means::Key, Some(host)) => format!("The account that owns this key at {host}, for every token sent and received. This is separate from any ChatGPT plan."),
    };
    Account { id: connection.id.clone(), service: connection.service(), name: connection.title(), means: connection.means, charge, model }
}

impl Connected {
    pub(super) fn account_of(&self, connection: &Connection) -> Account {
        account(connection, self.office.model(connection))
    }

    fn chosen(&self) -> Option<Connection> {
        match self.office.chosen(&self.directory) {
            Choice::One(connection) if connection.health == Health::Ready => Some(connection),
            _ => None,
        }
    }

    fn same(&self, connection: &Connection, approved: &Account) -> Result<(), Told> {
        let now = self.account_of(connection);
        if now == *approved {
            return Ok(());
        }
        let what = if now.pays_like(approved) { SWITCHED } else { CHANGED };
        Err(what.to_owned().into())
    }

    fn stands(&self, approved: &Account) -> Result<(), Told> {
        match self.office.chosen(&self.directory) {
            Choice::One(connection) if connection.id == approved.id && connection.health != Health::Ready => Err(told(&unusable(&connection))),
            Choice::One(connection) => self.same(&connection, approved),
            _ => Err(CHANGED.to_owned().into()),
        }
    }

    fn written(&self, request: &Request, flight: &Flight) -> Result<String, Told> {
        let approved = request.identity.account();
        let Some(model) = &approved.model else { return Err(Told::helped("No model is chosen. Nothing was sent.", Help::Model)) };
        self.stands(approved).map_err(|told| ending(told, false))?;
        let mut loan = self.office.lend(&approved.id).map_err(|trouble| ending(told(&trouble), false))?;
        let mut renewed = false;
        loop {
            self.same(&loan.connection, approved).and_then(|()| self.stands(approved)).map_err(|told| ending(told, renewed))?;
            if flight.stopped() {
                return Err(told(&cancelled()));
            }
            let asked = Asked { means: loan.means, bearer: loan.bearer(), model, instruction: &request.instruction, input: &request.input, longest: request.longest };
            let trouble = match loan.service.generate(&asked, &patience(), flight) {
                Ok(text) => {
                    flight.whole();
                    return Ok(text);
                }
                Err(trouble) => trouble,
            };
            if trouble.kind == Kind::Doubted && !renewed {
                loan = self.office.lend_anew(&loan).map_err(|trouble| ending(told(&trouble), true))?;
                renewed = true;
                continue;
            }
            flight.landed();
            if trouble.kind != Kind::Cancelled {
                self.office.refused(&approved.id, trouble.kind);
            }
            return Err(told_for(&loan.connection, &trouble));
        }
    }
}

impl Courier for Connected {
    fn account(&self) -> Option<Account> {
        self.chosen().map(|connection| self.account_of(&connection))
    }

    fn lacking(&self) -> String {
        lacking(&self.office.chosen(&self.directory)).unwrap_or_default()
    }

    fn look_again(&self) {
        self.office.look_again();
    }

    fn offer(&self) -> Offer {
        self.chosen().map(|connection| self.office.offer(&connection)).unwrap_or_default()
    }

    fn find_models(&self) -> Result<(), Told> {
        let Some(connection) = self.chosen() else { return Ok(()) };
        self.office.find_models(&connection.id).map_err(|trouble| {
            let help = told_for(&connection, &trouble).help.unwrap_or(Help::Again);
            Told::helped(format!("FastKraken asked {} which models this connection offers. {}", connection.service(), trouble.text()), help)
        })
    }

    fn pick(&self, model: &Model) -> Result<(), String> {
        let Some(connection) = self.chosen() else { return Err(self.lacking()) };
        self.office.pick(&connection.id, model).map(drop).map_err(|trouble| trouble.text())
    }

    fn send(&self, request: &Request, flight: &Flight) -> Answered {
        self.written(request, flight).map(Some)
    }
}
