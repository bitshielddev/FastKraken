use super::{
    callback::{Answer, Door, cancelled},
    identity,
    office::{Connection, Health, Office, now, random, unusable},
    trouble::{Kind, Trouble, code},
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
    pub(crate) left: Option<Trouble>,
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
        let mut left = None;
        let ended = run(&office, &who, &mut again, &mut left, &stop, patience, &say);
        let _ = say.send_blocking(Heard::Done(Box::new(Outcome { ended, again, left })));
    });
    if let Err(error) = spawned {
        let ended = Err(super::trouble::local(format!("The sign-in could not be started ({})", error.kind())));
        let _ = spoken.try_send(Heard::Done(Box::new(Outcome { ended, again: Who::New { client: None }, left: None })));
    }
    (attempt, heard)
}

fn run(
    office: &Office,
    who: &Who,
    again: &mut Who,
    left: &mut Option<Trouble>,
    stop: &AtomicBool,
    patience: Duration,
    say: &async_channel::Sender<Heard>,
) -> Result<(Connection, Option<Trouble>), Trouble> {
    let saved = match who {
        Who::Saved { id, .. } => {
            *left = office.finish_leaving(id)?;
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
    let client = registered(known, &answer)?;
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
    let token = token.map_err(give_back)?;
    let keys = office.service.signing_keys().map_err(give_back)?;
    let identity = identity::verified(&token, &keys, &client, &nonce).map_err(give_back)?;
    if stop.load(Ordering::Relaxed) {
        return Err(give_back(cancelled()));
    }
    let asked = saved.as_ref().map(|saved| saved.id.as_str());
    let connection = office.signed_in(asked, &client, &identity, &grant).map_err(give_back)?;
    *again = Who::Saved { id: connection.id.clone(), consent: connection.health == Health::NoPlan };
    if connection.health != Health::Ready {
        return Err(unusable(&connection).answered(grant.allowed()));
    }
    let told = office.models(&connection.id).err();
    let health = office.find(&connection.id).map(|connection| connection.health);
    match told {
        Some(trouble) if health != Some(Health::Ready) => {
            *again = Who::Saved { id: connection.id.clone(), consent: health == Some(Health::NoPlan) };
            Err(trouble)
        }
        told => Ok((connection, told)),
    }
}

fn registered(known: Option<String>, answer: &Answer) -> Result<String, Trouble> {
    let shaped = |id: &String| id.len() <= 200 && id.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"_-.".contains(&byte));
    let shown = |id: &str| code(id).unwrap_or_else(|| "a client ID FastKraken cannot read".to_owned());
    let odd = |told: String| Trouble::new(Kind::Unsafe, "OpenAI's answer was for another registration, so FastKraken did not use it.", "Try again.").answered(told);
    match (known, answer.client.clone()) {
        (Some(known), Some(issued)) if known != issued => Err(odd(format!("It names {}. This registration is {}.", shown(&issued), shown(&known)))),
        (Some(known), _) => Ok(known),
        (None, Some(issued)) if shaped(&issued) && issued != super::wire::FIRST_CLIENT => Ok(issued),
        (None, Some(issued)) => Err(odd(format!("It names {}.", shown(&issued)))),
        (None, None) => {
            let what = "OpenAI did not register this FastKraken. Its answer held no client ID, so the sign-in could not be finished.";
            Err(Trouble::new(Kind::Refused, what, "Try again. If it keeps happening, this version of FastKraken may no longer match OpenAI's service.").answered(answer.held.clone()))
        }
    }
}
