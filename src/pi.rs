mod session;
#[cfg(test)]
mod tests;

use crate::{
    Tab, acceptance, environment,
    reader::{Account, Answered, Courier, Flight, Help, Means, Model, Offer, Order, Role, Talk, Told, Way},
    settings::{self, Settings},
};
use gpui::{App, Context, Global};
use serde_json::Value;
use session::{Process, Session};
use std::{
    cmp::Reverse,
    ffi::OsString,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{Arc, Mutex, MutexGuard, OnceLock},
    time::{Duration, Instant},
};

const NAME: &str = "pi";
const LEAST: (u32, u32) = (1, 1);
const ROOMY: u64 = 100_000;
const ASKING: Duration = Duration::from_secs(10);
const FRESH: Duration = Duration::from_secs(60);
pub(crate) const HOME: &str = "https://pi.dev";
const CHARGE: &str = "It counts towards the plan or key that Pi is signed in with. FastKraken does not see that sign-in.";

#[derive(Clone, Debug, PartialEq, Eq)]
struct Program {
    path: PathBuf,
    search: OsString,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Known {
    model: Model,
    provider: String,
    room: Option<usize>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Standing {
    Absent,
    Old(String),
    Unsigned,
    Broken(String),
    Ready { program: Program, version: String, models: Vec<Known>, first: Option<String> },
}

#[derive(Default)]
pub(crate) struct Office {
    standing: Mutex<Option<Standing>>,
    looked: Mutex<Option<Instant>>,
    program: Mutex<Option<Program>>,
    picked: Mutex<Option<String>>,
}

struct Shared(Arc<Office>);

static STAGED: OnceLock<PathBuf> = OnceLock::new();

impl Global for Shared {}

fn guard<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|held| held.into_inner())
}

fn places() -> Vec<PathBuf> {
    match STAGED.get().cloned().or_else(|| acceptance::sandbox().map(|sandbox| sandbox.join("bin"))) {
        Some(bin) => vec![bin],
        None => environment::host_dirs().to_vec(),
    }
}

pub(crate) fn pose(folder: &Path, how: &str) -> std::io::Result<()> {
    let bin = STAGED.get_or_init(|| folder.join("bin"));
    acceptance::pi_mock::pose(bin, folder, how)
}

fn found(dirs: &[PathBuf]) -> Option<Program> {
    let runs = |path: &Path| path.metadata().is_ok_and(|held| held.is_file() && held.permissions().mode() & 0o111 != 0);
    let dir = dirs.iter().find(|dir| runs(&dir.join(NAME)))?;
    let dir = dir.canonicalize().ok()?;
    let search = std::iter::once(dir.clone()).chain(environment::host_dirs().iter().cloned());
    Some(Program { path: dir.join(NAME), search: std::env::join_paths(search).ok()? })
}

impl Program {
    fn command(&self) -> Command {
        let mut command = session::command(&self.path);
        command.env("PATH", &self.search);
        command
    }

    fn version(&self) -> Result<String, String> {
        let mut command = self.command();
        let started = command.arg("--version").stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn();
        let mut child = started.map_err(|error| format!("Pi could not be started. {error}"))?;
        let until = Instant::now() + ASKING;
        while child.try_wait().is_ok_and(|ended| ended.is_none()) {
            if Instant::now() >= until {
                let _ = child.kill();
                let _ = child.wait();
                return Err("Pi did not say which version it is.".to_owned());
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let output = child.wait_with_output().map_err(|error| error.to_string())?;
        let said = String::from_utf8_lossy(&output.stdout).trim().trim_start_matches('v').to_owned();
        if numbers(&said).is_some() { Ok(said) } else { Err("Pi did not say which version it is.".to_owned()) }
    }
}

fn numbers(version: &str) -> Option<(u32, u32)> {
    let mut parts = version.split('.').map(|part| part.parse().ok());
    Some((parts.next()??, parts.next()??))
}

fn service(provider: &str) -> &str {
    match provider {
        "openai" => "OpenAI",
        "openai-codex" => "ChatGPT",
        "anthropic" => "Anthropic",
        "google" => "Google",
        "openrouter" => "OpenRouter",
        "github-copilot" => "GitHub Copilot",
        "mistral" => "Mistral",
        "xai" => "xAI",
        other => other,
    }
}

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Piece {
    Text(String),
    Number(u64),
}

fn pieces(name: &str) -> Vec<Piece> {
    let mut found: Vec<Piece> = Vec::new();
    for run in name.split_inclusive(|c: char| !c.is_ascii_digit()) {
        let digits = run.trim_end_matches(|c: char| !c.is_ascii_digit());
        if let Ok(number) = digits.parse() {
            found.push(Piece::Number(number));
        }
        let rest = &run[digits.len()..];
        match found.last_mut() {
            _ if rest.is_empty() => {}
            Some(Piece::Text(text)) => text.push_str(rest),
            _ => found.push(Piece::Text(rest.to_owned())),
        }
    }
    found
}

fn known(models: &Value, first: Option<&str>) -> Vec<Known> {
    let provider = |slug: &str| slug.split('/').next().unwrap_or_default().to_owned();
    let at_home = first.map(provider);
    let text = |value: &Value| value.as_str().map(str::to_owned);
    let able = |model: &Value| model["reasoning"] == true && model["contextWindow"].as_u64().is_none_or(|room| room >= ROOMY);
    let read = |model: &Value| {
        let (provider, id) = (text(&model["provider"])?, text(&model["id"])?);
        let slug = format!("{provider}/{id}");
        let wanted = able(model) || Some(slug.as_str()) == first;
        let name = text(&model["name"]).unwrap_or(id);
        let name = if at_home.as_ref().is_none_or(|home| *home == provider) { name } else { format!("{name}, {}", service(&provider)) };
        wanted.then_some(Known { model: Model { slug, name }, provider, room: model["contextWindow"].as_u64().map(|room| room as usize) })
    };
    let mut found: Vec<Known> = models.as_array().into_iter().flatten().filter_map(read).collect();
    let family = |slug: &str| slug.chars().take_while(|c| !matches!(c, '-' | '.') && !c.is_ascii_digit()).collect::<String>();
    let akin = first.map(family);
    found.sort_by_cached_key(|known| {
        let slug = &known.model.slug;
        (at_home.as_ref() != Some(&known.provider), known.provider.clone(), akin.as_ref() != Some(&family(slug)), Reverse(pieces(slug)))
    });
    found
}

fn look(dirs: &[PathBuf]) -> Standing {
    let Some(program) = found(dirs) else { return Standing::Absent };
    let version = match program.version() {
        Ok(version) => version,
        Err(error) => return Standing::Broken(error),
    };
    if numbers(&version).is_none_or(|version| version < LEAST) {
        return Standing::Old(version);
    }
    let asked = session::neutral().and_then(|desk| {
        let folder = desk.path().to_owned();
        let mut pi = Process::start(&program, desk, None, &folder, &["--no-tools", "-ne", "--no-approve", "--offline"])?;
        let state = pi.request("get_state")?;
        Ok((state["model"].clone(), pi.request("get_available_models")?["models"].clone()))
    });
    match asked {
        Err(error) => Standing::Broken(error),
        Ok((first, models)) => {
            let first = first["provider"].as_str().zip(first["id"].as_str()).map(|(provider, id)| format!("{provider}/{id}"));
            let models = known(&models, first.as_deref());
            if models.is_empty() { Standing::Unsigned } else { Standing::Ready { program, version, models, first } }
        }
    }
}

impl Office {
    fn chosen(&self) -> Option<(Program, String, Known)> {
        let picked = guard(&self.picked).clone();
        let standing = guard(&self.standing);
        let Some(Standing::Ready { program, version, models, first }) = &*standing else { return None };
        let named = |slug: &Option<String>| models.iter().find(|known| Some(&known.model.slug) == slug.as_ref());
        let known = named(&picked).or_else(|| named(first)).or_else(|| models.first())?;
        Some((program.clone(), version.clone(), known.clone()))
    }

    fn program(&self) -> Result<Program, Told> {
        guard(&self.program).clone().ok_or_else(|| self.lacking().into())
    }

    fn found(&self, standing: Standing) {
        if let Standing::Ready { program, .. } = &standing {
            *guard(&self.program) = Some(program.clone());
        }
        (*guard(&self.standing), *guard(&self.looked)) = (Some(standing), Some(Instant::now()));
    }

    pub(crate) fn absent(&self) -> bool {
        *guard(&self.standing) == Some(Standing::Absent)
    }

    pub(crate) fn forget(&self) {
        (*guard(&self.standing), *guard(&self.looked)) = (None, None);
    }
}

impl Courier for Office {
    fn account(&self) -> Option<Account> {
        let (_, version, known) = self.chosen()?;
        Some(Account {
            id: format!("{NAME}:{}", known.provider),
            service: service(&known.provider).to_owned(),
            name: format!("Pi {version} on this Mac"),
            means: Means::Plan,
            charge: CHARGE.to_owned(),
            model: Some(known.model),
            room: known.room,
            way: Way::Agents,
        })
    }

    fn lacking(&self) -> String {
        match &*guard(&self.standing) {
            None => "Looking for Pi on this Mac…".to_owned(),
            Some(Standing::Absent) => "Pi is not on this Mac, or FastKraken cannot find it. Install it from pi.dev, start it once in Terminal and sign in with /login.".to_owned(),
            Some(Standing::Old(version)) => format!("Pi {version} is too old for this. Run pi update in Terminal. It takes version {}.{} or newer.", LEAST.0, LEAST.1),
            Some(Standing::Unsigned) => "Pi is on this Mac, but it is not signed in to a service. Start pi in Terminal and sign in with /login.".to_owned(),
            Some(Standing::Broken(error)) => error.clone(),
            Some(Standing::Ready { .. }) => "Pi offers no model for this.".to_owned(),
        }
    }

    fn offer(&self) -> Offer {
        let picked = guard(&self.picked).is_some();
        let models = match &*guard(&self.standing) {
            Some(Standing::Ready { models, .. }) => models.iter().map(|known| known.model.clone()).collect(),
            _ => Vec::new(),
        };
        Offer { models, note: None, picked, stale: guard(&self.looked).is_none_or(|at| at.elapsed() > FRESH), formless: false }
    }

    fn find_models(&self) -> Result<(), Told> {
        self.found(look(&places()));
        Ok(())
    }

    fn stands_by(&self, _: &Account) -> bool {
        true
    }

    fn pick(&self, model: &Model) -> Result<(), String> {
        *guard(&self.picked) = Some(model.slug.clone());
        Ok(())
    }

    fn send(&self, _: Order, _: &Flight) -> Answered {
        Err(Told::helped("Pi works in steps and takes no single request.", Help::Connection))
    }

    fn engage(&self, role: Role, flight: &Flight) -> Result<Box<dyn Talk>, Told> {
        let program = self.program()?;
        let helper = std::env::current_exe().map_err(|error| Told::from(format!("FastKraken could not find itself. {error}")))?;
        let session = Session::open(&program, &helper, role, flight)?;
        Ok(Box::new(session))
    }
}

pub(crate) fn leave() {
    session::leave();
}

pub(crate) fn on_this_mac() -> bool {
    found(&places()).is_some()
}

pub(crate) fn office(cx: &mut App) -> Arc<Office> {
    let office = match cx.try_global::<Shared>() {
        Some(shared) => shared.0.clone(),
        None => {
            let office = Arc::new(Office::default());
            cx.set_global(Shared(office.clone()));
            office
        }
    };
    *guard(&office.picked) = settings::peek(cx, |settings: &Settings| settings.walkthrough_model.clone());
    office
}

pub(crate) fn attach(tab: &mut Tab, cx: &mut Context<Tab>) {
    if tab.ui.reader.wants_connection() {
        let office = office(cx);
        if office.absent() && on_this_mac() {
            office.forget();
        }
        tab.ui.reader.hire(office);
    }
}
