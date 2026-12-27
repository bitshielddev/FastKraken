use super::{
    grant::Grant,
    identity::Identity,
    models::{documented, offered, suggested},
    trouble::{Kind, Trouble, local, stored},
    wire::{self, Model, Renewed, Route, Service, UNCONFIRMED},
};
use crate::{
    auth::secret,
    reader::{Means, Offer},
    storage,
};
use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    ffi::OsStr,
    fs::File,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
    sync::{Mutex, MutexGuard},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const FILE: &str = "openai.json";
const LOCK: &str = "openai.lock";
const WHAT: &str = "OpenAI connections";
const SHORTEST: usize = 20;
const LONGEST: usize = 512;
const NAME: usize = 60;
const TAIL: usize = 4;
const FRESH: Duration = Duration::from_secs(60 * 60);
const WORDLESS: &str = "Its list holds none that can write text.";
const UNLISTED: &str = "This key may not list its models, so these are the ones OpenAI documents. It may not be allowed to use all of them.";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum Health {
    Ready,
    #[default]
    SignedOut,
    Leaving,
    Missing,
    Over,
    NoPlan,
    Barred,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Connection {
    pub(crate) id: String,
    pub(crate) means: Means,
    pub(crate) name: String,
    #[serde(default)]
    pub(crate) health: Health,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) client: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) subject: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) email: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) ending: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) model: Option<Model>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) endpoint: Option<String>,
}

impl Health {
    fn left(self) -> bool {
        matches!(self, Self::SignedOut | Self::Leaving)
    }
}

impl Connection {
    pub(crate) fn title(&self) -> String {
        match &self.ending {
            Some(ending) => format!("{}, ending {ending}", self.name),
            None => self.name.clone(),
        }
    }

    pub(crate) fn host(&self) -> Option<String> {
        self.endpoint.as_deref().filter(|_| self.means == Means::Key).map(wire::named)
    }

    pub(crate) fn service(&self) -> String {
        self.host().unwrap_or_else(|| "OpenAI".to_owned())
    }

    pub(super) fn kept(&self) -> (&'static str, &'static str) {
        match self.means {
            Means::Plan => ("ChatGPT sign-in", "dev.fastkraken.gitclient.openai.plan"),
            Means::Key => ("OpenAI API key", "dev.fastkraken.gitclient.openai.key"),
        }
    }

    pub(crate) fn lacking(&self) -> Option<String> {
        let title = self.title();
        Some(match (self.means, self.health) {
            (_, Health::Ready) => return None,
            (Means::Plan, Health::SignedOut) => format!("{title} is signed out of FastKraken."),
            (Means::Plan, Health::Leaving) => format!("{title} is signed out of FastKraken. Its sign-in is not deleted from {} yet.", store()),
            (Means::Plan, Health::Missing) => format!("The ChatGPT sign-in for {title} is no longer in {}.", store()),
            (Means::Plan, Health::NoPlan) => format!("{title} is signed in, but FastKraken may not use its ChatGPT plan."),
            (Means::Plan, Health::Barred) => format!("OpenAI says that {title} cannot use its ChatGPT plan in other apps."),
            (Means::Plan, _) => format!("The ChatGPT sign-in for {title} has ended."),
            (Means::Key, Health::Missing | Health::SignedOut | Health::Leaving) => format!("The API key {title} is no longer in {}.", store()),
            (Means::Key, _) => format!("OpenAI did not accept the API key {title}."),
        })
    }
}

pub(crate) fn store() -> &'static str {
    if cfg!(target_os = "macos") { "Keychain" } else { "your keyring" }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Binding {
    directory: Vec<u8>,
    connection: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct Saved {
    host: String,
    welcomed: bool,
    #[serde(deserialize_with = "storage::lenient_list")]
    connections: Vec<Connection>,
    #[serde(deserialize_with = "storage::lenient_list")]
    repositories: Vec<Binding>,
}

impl Saved {
    fn find(&self, id: &str) -> Option<&Connection> {
        self.connections.iter().find(|connection| connection.id == id)
    }

    fn named(&self, wanted: &str, but: &str) -> String {
        let taken = |name: &str| self.connections.iter().any(|other| other.id != but && other.name == name);
        let free = (2..).map(|count| format!("{wanted} ({count})")).find(|name| !taken(name));
        if taken(wanted) { free.unwrap_or_default() } else { wanted.to_owned() }
    }

    fn assign(&mut self, directory: &Path, id: Option<&str>) {
        let bytes = directory.as_os_str().as_bytes();
        self.repositories.retain(|binding| binding.directory != bytes);
        self.repositories.extend(id.map(|id| Binding { directory: bytes.to_vec(), connection: id.to_owned() }));
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Choice {
    None,
    Gone,
    One(Connection),
}

pub(crate) struct Loan {
    pub(crate) means: Means,
    pub(super) connection: Connection,
    pub(super) service: Service,
    bearer: String,
}

struct Offered {
    models: Vec<Model>,
    note: Option<&'static str>,
    at: Instant,
}

struct Unsaved {
    grant: Grant,
    spent: Grant,
}

impl Loan {
    pub(crate) fn bearer(&self) -> &str {
        &self.bearer
    }
}

pub(super) struct Held(File);

impl Drop for Held {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

pub(crate) struct Office {
    dir: Option<PathBuf>,
    pub(super) service: Service,
    saved: Mutex<Saved>,
    turn: Mutex<()>,
    unsaved: Mutex<BTreeMap<String, Unsaved>>,
    unkept: Mutex<Option<Trouble>>,
    problem: Mutex<Option<String>>,
    offers: Mutex<BTreeMap<String, Offered>>,
}

fn guard<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|held| held.into_inner())
}

pub(super) fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |since| since.as_secs())
}

pub(super) fn random<const N: usize>() -> Result<[u8; N], Trouble> {
    let mut bytes = [0; N];
    SystemRandom::new().fill(&mut bytes).map_err(|_| local("This computer could not provide random numbers for a safe sign-in".to_owned()))?;
    Ok(bytes)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn installation() -> Result<String, Trouble> {
    let mut bytes = random::<16>()?;
    bytes[6] = bytes[6] & 0x0f | 0x40;
    bytes[8] = bytes[8] & 0x3f | 0x80;
    let hex = hex(&bytes);
    Ok(format!("urn:uuid:{}-{}-{}-{}-{}", &hex[..8], &hex[8..12], &hex[12..16], &hex[16..20], &hex[20..]))
}

pub(crate) fn key_problem(key: &str) -> Option<&'static str> {
    let key = key.trim();
    if key.is_empty() {
        Some("Paste an API key first.")
    } else if key.len() < SHORTEST || key.len() > LONGEST || !key.bytes().all(|byte| byte.is_ascii_graphic()) {
        Some("This does not look like an API key. Copy the whole key, which usually starts with sk-.")
    } else {
        None
    }
}

fn gone() -> Trouble {
    Trouble::new(Kind::Ended, "This connection was removed while FastKraken was using it.", "Choose a connection again.")
}

impl Office {
    pub(crate) fn open(dir: Option<PathBuf>, service: Service) -> Self {
        let (saved, problem) = dir.as_ref().map(|dir| storage::load_or_set_aside(dir, FILE)).unwrap_or_default();
        Self::holding(dir, service, saved, problem)
    }

    fn holding(dir: Option<PathBuf>, service: Service, saved: Saved, problem: Option<String>) -> Self {
        Self {
            dir,
            service,
            saved: Mutex::new(saved),
            turn: Mutex::default(),
            unsaved: Mutex::default(),
            unkept: Mutex::default(),
            problem: Mutex::new(problem),
            offers: Mutex::default(),
        }
    }

    pub(crate) fn posed(connections: Vec<Connection>, directory: &Path, chosen: Option<&str>) -> Self {
        let mut saved = Saved { connections, ..Saved::default() };
        saved.assign(directory, chosen);
        let office = Self::holding(None, Service::current(), saved, None);
        office.connections().iter().for_each(|connection| office.learn(&connection.id, documented(), None));
        office
    }

    pub(crate) fn problem(&self) -> Option<String> {
        guard(&self.problem).take()
    }

    pub(crate) fn unkept(&self) -> Option<Trouble> {
        guard(&self.unkept).take()
    }

    fn change<R>(&self, change: impl FnOnce(&mut Saved) -> Result<R, Trouble>) -> Result<R, Trouble> {
        let Some(dir) = &self.dir else { return change(&mut guard(&self.saved)) };
        let _turn = guard(&self.turn);
        let mut refused = None;
        let mut given = None;
        let written = storage::update(dir, FILE, LOCK, WHAT, |saved: &mut Saved| {
            match change(saved) {
                Ok(value) => given = Some((value, saved.clone())),
                Err(trouble) => {
                    refused = Some(trouble);
                    return Err(String::new());
                }
            }
            Ok(())
        });
        match (refused, written, given) {
            (Some(trouble), ..) => Err(trouble),
            (None, Ok(()), Some((value, saved))) => {
                *guard(&self.saved) = saved;
                Ok(value)
            }
            (None, written, _) => Err(local(written.err().unwrap_or_else(|| format!("Could not save FastKraken’s {WHAT}")))),
        }
    }

    pub(super) fn alter(&self, id: &str, change: impl FnOnce(&mut Connection)) -> Result<Connection, Trouble> {
        self.change(|saved| {
            let connection = saved.connections.iter_mut().find(|connection| connection.id == id).ok_or_else(gone)?;
            change(connection);
            Ok(connection.clone())
        })
    }

    pub(crate) fn look_again(&self) {
        let _turn = guard(&self.turn);
        if let Some(Ok(saved)) = self.dir.as_ref().map(|dir| storage::load(dir, FILE, WHAT)) {
            *guard(&self.saved) = saved;
        }
    }

    pub(crate) fn connections(&self) -> Vec<Connection> {
        guard(&self.saved).connections.clone()
    }

    pub(crate) fn find(&self, id: &str) -> Option<Connection> {
        guard(&self.saved).find(id).cloned()
    }

    pub(super) fn twin(&self, connection: &Connection) -> Option<Connection> {
        let same = |other: &&Connection| other.id != connection.id && other.subject.is_some() && other.subject == connection.subject;
        guard(&self.saved).connections.iter().find(same).cloned()
    }

    pub(crate) fn chosen(&self, directory: &Path) -> Choice {
        let saved = guard(&self.saved);
        let bytes = directory.as_os_str().as_bytes();
        match saved.repositories.iter().find(|binding| binding.directory == bytes) {
            None => Choice::None,
            Some(binding) => saved.find(&binding.connection).cloned().map_or(Choice::Gone, Choice::One),
        }
    }

    fn learn(&self, id: &str, models: Vec<Model>, note: Option<&'static str>) {
        guard(&self.offers).insert(id.to_owned(), Offered { models, note, at: Instant::now() });
    }

    pub(super) fn model(&self, connection: &Connection) -> Option<Model> {
        let offers = guard(&self.offers);
        let Some(offered) = offers.get(&connection.id) else { return connection.model.clone() };
        match &connection.model {
            Some(picked) => offered.models.iter().find(|model| model.slug == picked.slug).cloned(),
            None => suggested(&offered.models).cloned(),
        }
    }

    pub(super) fn offer(&self, connection: &Connection) -> Offer {
        let formless = self.formless(connection);
        let offers = guard(&self.offers);
        let Some(offered) = offers.get(&connection.id) else { return Offer { stale: true, picked: connection.model.is_some(), formless, ..Offer::default() } };
        let listed = |picked: &Model| offered.models.iter().any(|model| model.slug == picked.slug);
        let gone = connection.model.as_ref().filter(|picked| !listed(picked)).map(|picked| format!("{} is no longer offered to this connection. Choose another model.", picked.name));
        Offer {
            models: offered.models.clone(),
            note: gone.or_else(|| offered.note.map(str::to_owned)),
            picked: connection.model.is_some(),
            stale: offered.at.elapsed() > FRESH,
            formless,
        }
    }

    fn formless(&self, connection: &Connection) -> bool {
        let endpoint = connection.endpoint.as_deref().filter(|_| connection.means == Means::Key);
        let (Some(model), Ok(service)) = (self.model(connection), self.service.through(endpoint)) else { return false };
        let route = if service.own.is_none() { Some(Route::Responses) } else { service.route() };
        route.is_some_and(|route| !service.shapes(route, connection.means, &model.slug))
    }

    pub(super) fn pick(&self, id: &str, model: &Model) -> Result<Connection, Trouble> {
        self.alter(id, |connection| connection.model = Some(model.clone()))
    }

    pub(super) fn find_models(&self, id: &str) -> Result<(), Trouble> {
        let key = self.find(id).is_some_and(|connection| connection.means == Means::Key);
        match self.models(id) {
            Ok(_) if guard(&self.offers).contains_key(id) => Ok(()),
            Ok(_) => {
                let next = match self.find(id).and_then(|connection| connection.host()) {
                    Some(host) => format!("Ask whoever runs {host} which models the key may use, then ask again, or change the connection."),
                    None => "Check at platform.openai.com which models the key's project may use, then ask again, or change the connection.".to_owned(),
                };
                Err(Trouble::new(Kind::Other, WORDLESS, next))
            }
            Err(trouble) if key && trouble.kind == Kind::Refused => {
                self.learn(id, documented(), Some(UNLISTED));
                Ok(())
            }
            Err(trouble) => Err(trouble),
        }
    }

    pub(crate) fn users(&self, id: &str) -> Vec<PathBuf> {
        let saved = guard(&self.saved);
        saved.repositories.iter().filter(|binding| binding.connection == id).map(|binding| PathBuf::from(OsStr::from_bytes(&binding.directory))).collect()
    }

    pub(crate) fn assign(&self, directory: &Path, id: Option<&str>) -> Result<(), Trouble> {
        self.change(|saved| {
            if id.is_some_and(|id| saved.find(id).is_none()) {
                return Err(gone());
            }
            saved.assign(directory, id);
            Ok(())
        })
    }

    pub(crate) fn welcomed(&self) -> bool {
        guard(&self.saved).welcomed
    }

    pub(crate) fn welcome(&self) -> Result<(), Trouble> {
        self.change(|saved| {
            saved.welcomed = true;
            Ok(())
        })
    }

    pub(super) fn host(&self) -> Result<String, Trouble> {
        let fresh = installation()?;
        self.change(|saved| {
            if saved.host.is_empty() {
                saved.host = fresh;
            }
            Ok(saved.host.clone())
        })
    }

    fn hold(&self, id: &str) -> Result<Held, Trouble> {
        let dir = self.dir.as_ref().ok_or_else(|| local("There is no settings folder to keep this connection in".to_owned()))?;
        storage::lock(dir, &format!("openai-{id}.lock")).map(Held).map_err(local)
    }

    fn read(&self, connection: &Connection) -> Result<Option<Vec<u8>>, Trouble> {
        let (subject, service) = connection.kept();
        secret::get_named(subject, service, &connection.id).map_err(stored)
    }

    fn keep(&self, connection: &Connection, bytes: &[u8]) -> Result<(), Trouble> {
        let (subject, service) = connection.kept();
        secret::put_named(subject, service, &connection.id, bytes).map_err(stored)
    }

    fn drop_secret(&self, connection: &Connection) -> Result<(), Trouble> {
        guard(&self.unsaved).remove(&connection.id);
        let (subject, service) = connection.kept();
        secret::remove_named(subject, service, &connection.id).map_err(stored)
    }

    fn keep_grant(&self, connection: &Connection, grant: &Grant) -> Result<(), Trouble> {
        let bytes = serde_json::to_vec(grant).map_err(|_| local("The ChatGPT sign-in could not be written down".to_owned()))?;
        self.keep(connection, &bytes)?;
        guard(&self.unsaved).remove(&connection.id);
        Ok(())
    }

    fn grant(&self, connection: &Connection) -> Result<Option<Grant>, Trouble> {
        let saved: Result<Option<Grant>, Trouble> = self.read(connection).map(|bytes| serde_json::from_slice(&bytes?).ok());
        let mut unsaved = guard(&self.unsaved);
        let held = unsaved.get(&connection.id).filter(|held| match &saved {
            Ok(saved) => saved.as_ref() == Some(&held.spent),
            Err(_) => true,
        });
        if let Some(held) = held {
            return Ok(Some(held.grant.clone()));
        }
        unsaved.remove(&connection.id);
        saved
    }

    pub(super) fn signed_in(&self, asked: Option<&str>, client: &str, who: &Identity, grant: &Grant) -> Result<Connection, Trouble> {
        self.look_again();
        let same = |connection: &&Connection| connection.means == Means::Plan && connection.subject.as_deref() == Some(&who.subject) && connection.client.as_deref() == Some(client);
        let before = match asked {
            Some(id) => Some(self.find(id).ok_or_else(gone)?),
            None => self.connections().iter().find(same).cloned(),
        };
        if let Some(before) = before.as_ref().filter(|before| before.subject.as_deref() != Some(&who.subject)) {
            let new = who.email.as_deref().unwrap_or("another account");
            let what = format!("You signed in as {new}, but this connection belongs to {}. Nothing was changed.", before.name);
            return Err(Trouble::new(Kind::Mismatch, what, format!("Try again as {}, or connect {new} as another ChatGPT account.", before.name)));
        }
        let health = if grant.plan() { Health::Ready } else { Health::NoPlan };
        let id = before.as_ref().map_or_else(|| random::<16>().map(|bytes| hex(&bytes)), |before| Ok(before.id.clone()))?;
        let _held = self.hold(&id)?;
        let name = who.email.clone().unwrap_or_else(|| "ChatGPT account".to_owned());
        let connection = Connection {
            id: id.clone(),
            means: Means::Plan,
            name: before.as_ref().map_or(name, |before| before.name.clone()),
            health,
            client: Some(client.to_owned()),
            subject: Some(who.subject.clone()),
            email: who.email.clone().or_else(|| before.as_ref().and_then(|before| before.email.clone())),
            ending: None,
            model: before.as_ref().and_then(|before| before.model.clone()),
            endpoint: None,
        };
        self.keep_grant(&connection, grant)?;
        let written = self.change(|saved| match saved.connections.iter_mut().find(|kept| kept.id == id) {
            Some(kept) => {
                *kept = Connection { name: kept.name.clone(), model: kept.model.clone(), ..connection.clone() };
                Ok(kept.clone())
            }
            None if before.is_some() => Err(gone()),
            None => {
                let named = Connection { name: saved.named(&connection.name, &id), ..connection.clone() };
                saved.connections.push(named.clone());
                Ok(named)
            }
        });
        if written.is_err() && self.find(&id).is_none() {
            let _ = self.drop_secret(&connection);
        }
        written
    }

    pub(super) fn try_key(&self, key: &str, endpoint: Option<&str>) -> Result<Option<Trouble>, Trouble> {
        if let Some(problem) = key_problem(key) {
            return Err(Trouble::new(Kind::KeyRefused, problem, ""));
        }
        match self.service.through(endpoint)?.models(Means::Key, key.trim()) {
            Err(trouble) if trouble.kind == Kind::KeyRefused => Err(trouble),
            told => Ok(told.err()),
        }
    }

    pub(super) fn keep_key(&self, replaced: Option<&str>, name: &str, key: &str, endpoint: Option<&str>) -> Result<Connection, Trouble> {
        let key = key.trim();
        if let Some(problem) = key_problem(key) {
            return Err(Trouble::new(Kind::KeyRefused, problem, ""));
        }
        self.service.through(endpoint)?;
        self.look_again();
        let before = replaced.map(|id| self.find(id).filter(|before| before.means == Means::Key).ok_or_else(gone)).transpose()?;
        let id = before.as_ref().map_or_else(|| random::<16>().map(|bytes| hex(&bytes)), |before| Ok(before.id.clone()))?;
        let _held = self.hold(&id)?;
        let shown = name.split_whitespace().collect::<Vec<_>>().join(" ").chars().filter(|c| !crate::reader::unseen(*c)).take(NAME).collect::<String>();
        let shown = if shown.is_empty() { before.as_ref().map_or_else(|| "API key".to_owned(), |before| before.name.clone()) } else { shown };
        let connection = Connection {
            id: id.clone(),
            means: Means::Key,
            name: shown,
            health: Health::Ready,
            client: None,
            subject: None,
            email: None,
            ending: Some(key[key.len() - TAIL..].to_owned()),
            model: before.as_ref().filter(|before| before.endpoint.as_deref() == endpoint).and_then(|before| before.model.clone()),
            endpoint: endpoint.map(str::to_owned),
        };
        guard(&self.offers).remove(&id);
        self.keep(&connection, key.as_bytes())?;
        let written = self.change(|saved| {
            let named = Connection { name: saved.named(&connection.name, &id), ..connection.clone() };
            match saved.connections.iter_mut().find(|kept| kept.id == id) {
                Some(kept) => *kept = named.clone(),
                None if before.is_some() => return Err(gone()),
                None => saved.connections.push(named.clone()),
            }
            Ok(named)
        });
        if written.is_err() && before.is_none() {
            let _ = self.drop_secret(&connection);
        }
        written
    }

    pub(crate) fn lend(&self, id: &str) -> Result<Loan, Trouble> {
        self.lend_after(id, None)
    }

    pub(crate) fn lend_anew(&self, refused: &Loan) -> Result<Loan, Trouble> {
        self.lend_after(&refused.connection.id, Some(&refused.bearer))
    }

    fn lend_after(&self, id: &str, refused: Option<&str>) -> Result<Loan, Trouble> {
        let _held = self.hold(id)?;
        self.look_again();
        let connection = self.find(id).ok_or_else(gone)?;
        if !matches!(connection.health, Health::Ready | Health::Barred) {
            return Err(unusable(&connection));
        }
        match connection.means {
            Means::Key => {
                let service = self.service.through(connection.endpoint.as_deref())?;
                match self.read(&connection)?.and_then(|bytes| String::from_utf8(bytes).ok()).filter(|key| key_problem(key).is_none()) {
                    Some(bearer) => Ok(Loan { means: Means::Key, connection, service, bearer }),
                    None => Err(self.ended(id, Health::Missing)),
                }
            }
            Means::Plan => self.lend_plan(&connection, refused),
        }
    }

    fn ended(&self, id: &str, health: Health) -> Trouble {
        self.alter(id, |connection| connection.health = health).map_or_else(|trouble| trouble, |connection| unusable(&connection))
    }

    fn lend_plan(&self, connection: &Connection, refused: Option<&str>) -> Result<Loan, Trouble> {
        let id = &connection.id;
        let (Some(grant), Some(client)) = (self.grant(connection)?, &connection.client) else { return Err(self.ended(id, Health::Missing)) };
        let lent = |grant: &Grant| Loan { means: Means::Plan, connection: connection.clone(), service: self.service.clone(), bearer: grant.access.clone() };
        if !grant.plan() {
            return Err(self.ended(id, Health::NoPlan).answered(grant.allowed()));
        }
        if !grant.stale(now()) && refused != Some(&grant.access) {
            let waiting = guard(&self.unsaved).contains_key(id);
            if waiting {
                let _ = self.keep_grant(connection, &grant);
            }
            return Ok(lent(&grant));
        }
        let renewed = match self.service.renew(client, &grant, now())? {
            Renewed::Fresh(renewed) => renewed,
            Renewed::Over(said) => {
                let _ = self.drop_secret(connection);
                return Err(self.ended(id, Health::Over).answered(said.text()));
            }
        };
        let spent = guard(&self.unsaved).remove(id).map_or(grant, |held| held.spent);
        guard(&self.unsaved).insert(id.clone(), Unsaved { grant: renewed.clone(), spent });
        if let Err(why) = self.keep_grant(connection, &renewed) {
            *guard(&self.unkept) = Some(unsaved(connection, why));
        }
        self.look_again();
        match self.find(id) {
            None => Err(gone()),
            Some(now) if now.health.left() => Err(unusable(&now)),
            Some(_) if !renewed.plan() => Err(self.ended(id, Health::NoPlan).answered(renewed.allowed())),
            Some(_) => Ok(lent(&renewed)),
        }
    }

    pub(crate) fn models(&self, id: &str) -> Result<Vec<Model>, Trouble> {
        let loan = self.lend(id)?;
        let mut found = loan.service.models(loan.means, loan.bearer());
        if found.as_ref().is_err_and(|trouble| trouble.kind == Kind::Doubted) {
            let renewed = self.lend_anew(&loan)?;
            found = renewed.service.models(renewed.means, renewed.bearer());
        }
        if let Ok(models) = &found {
            let models = offered(loan.means, models);
            if models.is_empty() {
                guard(&self.offers).remove(id);
            } else {
                self.learn(id, models, None);
            }
        }
        let health = match &found {
            Ok(_) => Health::Ready,
            Err(trouble) => match trouble.kind {
                Kind::NotEligible => Health::Barred,
                Kind::KeyRefused => Health::Over,
                _ => return found,
            },
        };
        if self.find(id).is_some_and(|connection| connection.health != health && !connection.health.left()) {
            self.alter(id, |connection| connection.health = health)?;
        }
        found
    }

    pub(super) fn refused(&self, id: &str, kind: Kind) {
        let health = match kind {
            Kind::NotEligible => Health::Barred,
            Kind::KeyRefused => Health::Over,
            _ => return,
        };
        if self.find(id).is_some_and(|connection| !connection.health.left()) {
            let _ = self.alter(id, |connection| connection.health = health);
        }
    }

    pub(crate) fn disconnect(&self, id: &str) -> Result<Option<Trouble>, Trouble> {
        self.leave(id, false)
    }

    fn leave(&self, id: &str, forget: bool) -> Result<Option<Trouble>, Trouble> {
        self.alter(id, |connection| connection.health = Health::Leaving)?;
        let _held = self.hold(id)?;
        self.end(id, forget)
    }

    fn end(&self, id: &str, forget: bool) -> Result<Option<Trouble>, Trouble> {
        let connection = self.find(id).ok_or_else(gone)?;
        let revoked = match (self.grant(&connection), &connection.client) {
            (Ok(Some(grant)), Some(client)) => self.service.revoke(client, &grant.refresh),
            (Err(trouble), _) if !forget => return Err(trouble),
            (Err(trouble), _) => Err(trouble),
            _ => Ok(()),
        };
        self.drop_secret(&connection)?;
        self.alter(id, |connection| connection.health = Health::SignedOut)?;
        Ok(revoked.err().map(unconfirmed))
    }

    pub(super) fn begin_leaving(&self, id: &str) {
        let _ = self.alter(id, |connection| connection.health = Health::Leaving);
    }

    pub(super) fn finish_leaving(&self, id: &str) -> Result<Option<Trouble>, Trouble> {
        let _held = self.hold(id)?;
        self.look_again();
        if self.find(id).is_some_and(|connection| connection.health == Health::Leaving) { self.end(id, false) } else { Ok(None) }
    }

    pub(crate) fn remove(&self, id: &str) -> Result<Option<Trouble>, Trouble> {
        self.look_again();
        let connection = self.find(id).ok_or_else(gone)?;
        let told = match connection.means {
            Means::Plan => self.leave(id, true)?,
            Means::Key => {
                let _held = self.hold(id)?;
                self.drop_secret(&connection)?;
                None
            }
        };
        self.change(|saved| {
            saved.connections.retain(|connection| connection.id != id);
            Ok(())
        })?;
        Ok(told)
    }
}

pub(crate) fn unusable(connection: &Connection) -> Trouble {
    let (kind, next) = match (connection.means, connection.health) {
        (Means::Plan, Health::NoPlan) => (Kind::NoPlan, "Choose Allow plan use to ask OpenAI for that permission again."),
        (Means::Plan, Health::Barred) => (Kind::NotEligible, "Signing in again will not change that. Use another ChatGPT account, or an OpenAI API key."),
        (Means::Plan, _) => (Kind::Ended, "Sign in again to use it. FastKraken does not switch to another connection."),
        (Means::Key, _) => (Kind::Ended, "Paste the key again to use it. FastKraken does not switch to another connection."),
    };
    Trouble::new(kind, connection.lacking().unwrap_or_else(|| "This connection cannot be used now.".to_owned()), next)
}

fn unconfirmed(why: Trouble) -> Trouble {
    let more = if why.what == UNCONFIRMED { String::new() } else { format!(" {}", why.what) };
    let what = format!("You are signed out on this computer, but OpenAI did not confirm it.{more}");
    let next = "To be sure, open ChatGPT, go to Settings, and disconnect FastKraken there.";
    Trouble { kind: why.kind, what, answer: why.answer, next: next.to_owned() }
}

fn unsaved(connection: &Connection, why: Trouble) -> Trouble {
    let what = format!("OpenAI renewed the sign-in for {}, but it could not be saved. FastKraken holds it until you quit, and tries to save it each time it is used. If you quit before that, sign in again. {}", connection.title(), why.what);
    Trouble { what, ..why }
}
