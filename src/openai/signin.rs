use super::{
    callback::{Door, cancelled},
    identity,
    office::{Connection, Health, Office, now, random, unusable},
    trouble::{Kind, Trouble},
    wire::{Asking, Exchange},
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

const PATIENCE: Duration = Duration::from_secs(15 * 60);

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Who {
    New { client: Option<String> },
    Saved { id: String, consent: bool },
}

pub(crate) enum Heard {
    Open(String),
    Answered,
    Done(Box<Outcome>),
}

pub(crate) struct Outcome {
    pub(crate) ended: Result<(Connection, Option<Trouble>), Trouble>,
    pub(crate) again: Who,
}

pub(crate) struct Attempt(Arc<AtomicBool>);

impl Drop for Attempt {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

pub(super) fn begin(office: Arc<Office>, who: Who) -> (Attempt, async_channel::Receiver<Heard>) {
    begin_for(office, who, PATIENCE)
}

pub(super) fn begin_for(office: Arc<Office>, who: Who, patience: Duration) -> (Attempt, async_channel::Receiver<Heard>) {
    let (say, heard) = async_channel::unbounded();
    let stop = Arc::new(AtomicBool::new(false));
    let attempt = Attempt(stop.clone());
    let mut again = who.clone();
    let spoken = say.clone();
    let spawned = std::thread::Builder::new().name("openai-sign-in".into()).spawn(move || {
        let ended = run(&office, &who, &mut again, &stop, patience, &say);
        let _ = say.send_blocking(Heard::Done(Box::new(Outcome { ended, again })));
    });
    if let Err(error) = spawned {
        let ended = Err(super::trouble::local(format!("The sign-in could not be started ({})", error.kind())));
        let _ = spoken.try_send(Heard::Done(Box::new(Outcome { ended, again: Who::New { client: None } })));
    }
    (attempt, heard)
}

fn run(office: &Office, who: &Who, again: &mut Who, stop: &AtomicBool, patience: Duration, say: &async_channel::Sender<Heard>) -> Result<(Connection, Option<Trouble>), Trouble> {
    let saved = match who {
        Who::Saved { id, .. } => {
            office.look_again();
            Some(office.find(id).ok_or_else(|| Trouble::new(Kind::Ended, "This connection was removed.", "Choose a connection again."))?)
        }
        Who::New { .. } => None,
    };
    let known = match who {
        Who::New { client } => client.clone(),
        Who::Saved { .. } => saved.as_ref().and_then(|saved| saved.client.clone()),
    };
    let secret = || random::<32>().map(|bytes| URL_SAFE_NO_PAD.encode(bytes));
    let (state, nonce, verifier, host) = (secret()?, secret()?, secret()?, office.host()?);
    let challenge = URL_SAFE_NO_PAD.encode(ring::digest::digest(&ring::digest::SHA256, verifier.as_bytes()));
    let door = Door::open()?;
    let redirect = door.redirect();
    let url = office.service.authorize(&Asking {
        client: known.as_deref(),
        host: &host,
        email: saved.as_ref().and_then(|saved| saved.email.as_deref()),
        consent: matches!(who, Who::Saved { consent: true, .. }),
        redirect: &redirect,
        state: &state,
        nonce: &nonce,
        challenge: &challenge,
    })?;
    say.send_blocking(Heard::Open(url)).map_err(|_| cancelled())?;
    let answer = door.wait(&state, stop, patience)?;
    let _ = say.send_blocking(Heard::Answered);
    let client = registered(known, answer.client)?;
    if let Who::New { client: issued } = again {
        *issued = Some(client.clone());
    }
    let (grant, token) = office.service.exchange(&Exchange { client: &client, code: &answer.code, verifier: &verifier, redirect: &redirect }, now())?;
    let give_back = |trouble: Trouble| {
        if saved.is_none() || trouble.kind == Kind::Mismatch {
            let _ = office.service.revoke(&client, &grant.refresh);
        }
        trouble
    };
    let token = token.ok_or_else(|| give_back(nameless()))?;
    let keys = office.service.signing_keys().map_err(give_back)?;
    let identity = identity::verified(&token, &keys, &client, &nonce).map_err(give_back)?;
    if stop.load(Ordering::Relaxed) {
        return Err(give_back(cancelled()));
    }
    let asked = saved.as_ref().map(|saved| saved.id.as_str());
    let connection = office.signed_in(asked, &client, &identity, &grant).map_err(give_back)?;
    *again = Who::Saved { id: connection.id.clone(), consent: connection.health == Health::NoPlan };
    if connection.health != Health::Ready {
        return Err(unusable(&connection));
    }
    let told = office.models(&connection.id).err();
    match told {
        Some(trouble) if matches!(trouble.kind, Kind::NotEligible | Kind::NoPlan) => {
            *again = Who::Saved { id: connection.id.clone(), consent: trouble.kind == Kind::NoPlan };
            Err(trouble)
        }
        told => Ok((connection, told)),
    }
}

fn nameless() -> Trouble {
    Trouble::new(
        Kind::Refused,
        "OpenAI's answer to the sign-in was incomplete. It did not say who signed in, so nothing was saved.",
        "Try again. If it keeps happening, this version of FastKraken may no longer match OpenAI's service.",
    )
}

fn registered(known: Option<String>, issued: Option<String>) -> Result<String, Trouble> {
    let shaped = |id: &String| id.len() <= 200 && id.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"_-.".contains(&byte));
    let odd = || Trouble::new(Kind::Unsafe, "OpenAI's answer was for another registration, so FastKraken did not use it.", "Try again.");
    match (known, issued) {
        (Some(known), Some(issued)) if known != issued => Err(odd()),
        (Some(known), _) => Ok(known),
        (None, Some(issued)) if shaped(&issued) && issued != super::wire::FIRST_CLIENT => Ok(issued),
        (None, Some(_)) => Err(odd()),
        (None, None) => Err(Trouble::new(
            Kind::Refused,
            "OpenAI did not register this FastKraken. Its answer held no client ID, so the sign-in could not be finished.",
            "Try again. If it keeps happening, this version of FastKraken may no longer match OpenAI's service.",
        )),
    }
}
