use super::{Program, service};
use crate::{
    agent::{self, Request},
    agent_transport::{self, Listener, TOKEN_ENV, TOLD},
    openai::excerpt,
    reader::{Ended, Flight, Help, Role, Talk, Told, Tools, Usage},
    storage::STATE_DIR,
};
use serde_json::{Value, json};
use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    os::unix::{
        fs::{OpenOptionsExt, PermissionsExt},
        process::CommandExt,
    },
    path::{Path, PathBuf},
    process::{Child, ChildStdin, Command, Stdio},
    sync::{
        Arc, Mutex, MutexGuard, Weak,
        mpsc::{self, Receiver, RecvTimeoutError},
    },
    thread,
    time::{Duration, Instant},
};
use tempfile::TempDir;

const ROOT: &str = "/tmp";
const SERVER: &str = "fastkraken";
const BEAT: Duration = Duration::from_millis(100);
const SILENCE: Duration = Duration::from_secs(600);
const ANSWER: Duration = Duration::from_secs(30);
const WINDING: Duration = Duration::from_secs(20);
const PATIENCE: [Duration; 2] = [Duration::from_secs(3), Duration::from_secs(2)];
const SAID: usize = 400;
const HEARD: usize = 4_096;
const UPDATE: &[u8] = br#"{"type":"message_update""#;
const STOPPED: &str = "The walkthrough was stopped.";
const SIGNED_OUT: [&str; 6] = ["no api key", "/login", "not signed in", "unauthorized", "invalid api key", "authentication"];

static RUNNING: Mutex<Vec<(Weak<Group>, PathBuf)>> = Mutex::new(Vec::new());

#[derive(Debug, PartialEq)]
enum Heard {
    Answered { id: String, answer: Result<Value, String> },
    Used,
    Squeezed(Option<Usage>),
    Spoke { usage: Option<Usage>, failed: Option<String> },
    Settled,
    Stirred,
}

struct Group {
    child: Mutex<Option<Child>>,
    pid: libc::pid_t,
}

pub(super) struct Process {
    group: Arc<Group>,
    input: Option<ChildStdin>,
    heard: Receiver<Heard>,
    complaint: Arc<Mutex<Vec<u8>>>,
    asked: usize,
    held: Option<(Option<Listener>, TempDir)>,
}

pub(super) struct Session {
    process: Process,
    tools: Arc<dyn Tools>,
    service: String,
}

fn guard<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|held| held.into_inner())
}

fn heard(line: &[u8]) -> Option<Heard> {
    if line.starts_with(UPDATE) {
        return Some(Heard::Stirred);
    }
    let record: Value = serde_json::from_slice(line).ok()?;
    let text = |value: &Value| value.as_str().map(str::to_owned);
    let used = |usage: &Value| {
        let count = |name: &str| usage[name].as_u64().unwrap_or(0);
        Some(Usage { taken: count("input") + count("cacheWrite"), held: count("cacheRead"), wrote: count("output") }).filter(|usage| *usage != Usage::default())
    };
    Some(match record["type"].as_str()? {
        "response" => {
            let answer = if record["success"] == true { Ok(record["data"].clone()) } else { Err(text(&record["error"]).unwrap_or_default()) };
            Heard::Answered { id: text(&record["id"]).unwrap_or_default(), answer }
        }
        "tool_execution_end" => Heard::Used,
        "message_end" if record["message"]["role"] == "assistant" => {
            let message = &record["message"];
            let failed = (message["stopReason"] == "error").then(|| text(&message["errorMessage"]).unwrap_or_default());
            Heard::Spoke { usage: used(&message["usage"]), failed }
        }
        "compaction_end" if record["result"].is_object() => Heard::Squeezed(used(&record["result"]["usage"])),
        "agent_settled" => Heard::Settled,
        _ => Heard::Stirred,
    })
}

impl Group {
    fn over(&self) -> bool {
        let mut held = guard(&self.child);
        let over = held.as_mut().is_none_or(|child| !matches!(child.try_wait(), Ok(None)));
        if over {
            *held = None;
        }
        over
    }

    fn signal(&self, signal: libc::c_int) {
        let mut held = guard(&self.child);
        if held.as_mut().is_some_and(|child| matches!(child.try_wait(), Ok(None))) {
            unsafe { libc::kill(-self.pid, signal) };
        } else {
            *held = None;
        }
    }

    fn gone_within(&self, time: Duration) -> bool {
        let until = Instant::now() + time;
        while !self.over() {
            if Instant::now() >= until {
                return false;
            }
            thread::sleep(Duration::from_millis(20));
        }
        true
    }

    fn see_off(&self) {
        for (time, signal) in PATIENCE.into_iter().zip([libc::SIGTERM, libc::SIGKILL]) {
            if self.gone_within(time) {
                return;
            }
            self.signal(signal);
        }
        self.gone_within(PATIENCE[0]);
    }
}

impl Process {
    pub(super) fn start(program: &Program, desk: TempDir, listener: Option<Listener>, folder: &Path, args: &[&str]) -> Result<Self, String> {
        let mut command = program.command();
        command.args(["--mode", "rpc", "--no-session", "--no-skills", "--no-context-files", "--no-prompt-templates", "--no-themes"]).args(args);
        command.current_dir(folder).process_group(0).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut child = command.spawn().map_err(|error| format!("Pi could not be started. {error}"))?;
        let (input, output, errors) = (child.stdin.take(), child.stdout.take(), child.stderr.take());
        let pid = child.id() as libc::pid_t;
        let group = Arc::new(Group { child: Mutex::new(Some(child)), pid });
        let mut running = guard(&RUNNING);
        running.retain(|(group, _)| group.strong_count() > 0);
        running.push((Arc::downgrade(&group), desk.path().to_owned()));
        drop(running);
        let (say, heard_by) = mpsc::channel();
        if let Some(output) = output {
            thread::spawn(move || {
                let (mut output, mut line) = (BufReader::new(output), Vec::new());
                while output.read_until(b'\n', &mut line).is_ok_and(|read| read > 0) {
                    if heard(&line).is_some_and(|heard| say.send(heard).is_err()) {
                        return;
                    }
                    line.clear();
                }
            });
        }
        let complaint = Arc::new(Mutex::new(Vec::new()));
        if let Some(mut errors) = errors {
            let kept = complaint.clone();
            thread::spawn(move || {
                let mut buffer = [0; 1_024];
                while let Ok(read @ 1..) = errors.read(&mut buffer) {
                    let mut kept = guard(&kept);
                    kept.extend_from_slice(&buffer[..read]);
                    let over = kept.len().saturating_sub(HEARD);
                    kept.drain(..over);
                }
            });
        }
        Ok(Self { group, input, heard: heard_by, complaint, asked: 0, held: Some((listener, desk)) })
    }

    fn say(&mut self, mut record: Value) -> Option<String> {
        self.asked += 1;
        let id = format!("fk-{}", self.asked);
        record["id"] = json!(id);
        let input = self.input.as_mut()?;
        (writeln!(input, "{record}").is_ok() && input.flush().is_ok()).then_some(id)
    }

    pub(super) fn request(&mut self, kind: &str) -> Result<Value, String> {
        let Some(asked) = self.say(json!({"type": kind})) else { return Err(self.lost()) };
        let until = Instant::now() + ANSWER;
        loop {
            match self.heard.recv_timeout(until.saturating_duration_since(Instant::now())) {
                Ok(Heard::Answered { id, answer }) if id == asked => return answer,
                Ok(_) => {}
                Err(RecvTimeoutError::Timeout) => return Err("Pi started, but it did not answer.".to_owned()),
                Err(RecvTimeoutError::Disconnected) => return Err(self.lost()),
            }
        }
    }

    fn lost(&self) -> String {
        self.group.gone_within(Duration::from_secs(1));
        let said = guard(&self.complaint).clone();
        let said = String::from_utf8_lossy(&said).lines().rev().find(|line| !line.trim().is_empty()).map(|line| excerpt(line, SAID)).unwrap_or_default();
        if said.is_empty() { "Pi ended before it was done.".to_owned() } else { format!("Pi ended before it was done. It said: {said}") }
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        self.input = None;
        let (group, held) = (self.group.clone(), self.held.take());
        let left = thread::Builder::new().name("pi-leaves".into()).spawn(move || {
            group.see_off();
            drop(held);
        });
        if left.is_err() {
            self.group.signal(libc::SIGKILL);
        }
    }
}

pub(super) fn leave() {
    for (group, desk) in guard(&RUNNING).drain(..) {
        if let Some(group) = group.upgrade() {
            group.signal(libc::SIGTERM);
            let _ = fs::remove_dir_all(desk);
        }
    }
}

pub(super) fn servers(home: Option<PathBuf>, own: Value) -> Value {
    let read = || serde_json::from_str::<Value>(fs::read_to_string(home?.join("mcp.json")).ok()?.trim_start_matches('\u{feff}')).ok();
    let theirs = read().and_then(|held| held["mcpServers"].as_object().map(|servers| servers.keys().cloned().collect::<Vec<_>>())).unwrap_or_default();
    let mut servers: serde_json::Map<String, Value> = theirs.into_iter().map(|name| (name, json!({"enabled": false}))).collect();
    servers.insert(SERVER.to_owned(), own);
    json!({"autoEnableCodemode": false, "mcpServers": servers})
}

fn agent_home() -> Option<PathBuf> {
    let home = std::env::home_dir()?;
    Some(match std::env::var_os("PI_CODING_AGENT_DIR").filter(|dir| !dir.is_empty()).map(PathBuf::from) {
        Some(dir) => dir.strip_prefix("~").map(|rest| home.join(rest)).unwrap_or(dir),
        None => home.join(".pi/agent"),
    })
}

fn serve(tools: &dyn Tools, request: Request) -> agent::Result<Value> {
    match request {
        Request::List => {
            let offered = tools.offered().into_iter().map(|tool| json!({"name": tool.name, "description": tool.told, "inputSchema": tool.takes, "annotations": {"readOnlyHint": true}}));
            Ok(offered.collect())
        }
        Request::Call { name, arguments } => tools.call(&name, &arguments).map(Value::String).map_err(|told| agent::Error::new(TOLD, &told)),
    }
}

fn private(path: &Path, text: &str) -> std::io::Result<()> {
    fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(path)?.write_all(text.as_bytes())
}

pub(super) fn neutral() -> Result<TempDir, String> {
    tempfile::Builder::new().prefix("walkthrough-").permissions(fs::Permissions::from_mode(0o700)).tempdir_in(ROOT).map_err(|error| format!("A folder for the run could not be made. {error}"))
}

fn secret() -> Result<String, String> {
    let mut bytes = [0; 32];
    fs::File::open("/dev/urandom").and_then(|mut file| file.read_exact(&mut bytes)).map_err(|error| format!("This Mac could not provide random numbers. {error}"))?;
    Ok(hex::encode(bytes))
}

impl Session {
    pub(super) fn open(program: &Program, helper: &Path, role: Role, flight: &Flight) -> Result<Self, String> {
        let (desk, token) = (neutral()?, secret()?);
        let (tools, held) = (role.tools.clone(), token.clone());
        let listener = agent_transport::listen(desk.path(), move |given, request| {
            if given == held { serve(&*tools, request) } else { Err(agent::Error::new("access_denied", "Access denied.")) }
        })?;
        let folder = desk.path().join("work");
        let server = json!({"command": helper, "args": ["--mcp"], "exposure": "direct", "timeout": 120, "env": {STATE_DIR: desk.path(), TOKEN_ENV: token}});
        let servers = servers(agent_home(), server).to_string();
        let instruction = desk.path().join("instruction.txt");
        fs::create_dir_all(folder.join(".pi"))
            .and_then(|()| private(&folder.join(".pi/mcp.json"), &servers))
            .and_then(|()| private(&instruction, &role.instruction))
            .map_err(|error| format!("The run could not be prepared. {error}"))?;
        let (instruction, only) = (instruction.to_string_lossy().into_owned(), format!("mcp__{SERVER}__*"));
        let args = ["--model", &role.model.slug, "--thinking", "medium", "--approve", "--tools", &only, "-ne", "-e", "builtin:mcp", "--system-prompt", &instruction, "--append-system-prompt", ""];
        let process = Process::start(program, desk, Some(listener), &folder, &args)?;
        let group = process.group.clone();
        flight.also_on_stop(move || group.signal(libc::SIGTERM));
        let service = service(role.model.slug.split('/').next().unwrap_or_default()).to_owned();
        Ok(Self { process, tools: role.tools, service })
    }

    fn failed(&self, said: &str) -> Ended {
        let lower = said.to_ascii_lowercase();
        if SIGNED_OUT.iter().any(|sign| lower.contains(sign)) {
            let text = format!("Pi is not signed in to {} any more, or the key it has is refused. Start pi in Terminal, sign in with /login, and then look again.", self.service);
            return Ended::Failed(Told::helped(text, Help::Look));
        }
        let help = if ["usage limit", "usage_limit"].iter().any(|limit| lower.contains(limit)) && matches!(&*self.service, "OpenAI" | "ChatGPT") {
            Some(Help::Usage)
        } else {
            lower.contains("model").then_some(Help::Model)
        };
        let said = excerpt(said, SAID);
        let text = if said.is_empty() { format!("Pi's request to {} failed, and no reason was given.", self.service) } else { format!("Pi's request to {} failed: {said}", self.service) };
        Ended::Failed(Told { help, ..text.into() })
    }
}

impl Talk for Session {
    fn ask(&mut self, prompt: &str, flight: &Flight) -> Ended {
        while self.process.heard.try_recv().is_ok() {}
        let Some(asked) = self.process.say(json!({"type": "prompt", "message": prompt})) else { return Ended::Failed(self.process.lost().into()) };
        let (mut failed, mut handed, mut spent, mut winding, mut stirred) = (None, false, false, None, Instant::now());
        flight.sent();
        loop {
            if flight.stopped() {
                return Ended::Failed(STOPPED.to_owned().into());
            }
            if winding.is_none() && (handed || flight.ledger().spent()) {
                spent = !handed;
                winding = Some(Instant::now() + WINDING);
                self.process.say(json!({"type": "abort"}));
            }
            if winding.is_some_and(|until| Instant::now() >= until) {
                break;
            }
            match self.process.heard.recv_timeout(BEAT) {
                Ok(heard) => {
                    stirred = Instant::now();
                    match heard {
                        Heard::Answered { id, answer: Err(said) } if id == asked => return self.failed(&said),
                        Heard::Spoke { usage, failed: said } => {
                            flight.accepted();
                            failed = said;
                            usage.into_iter().for_each(|usage| flight.ledger().add(usage));
                        }
                        Heard::Squeezed(usage) => {
                            flight.ledger().squeeze();
                            usage.into_iter().for_each(|usage| flight.ledger().add(usage));
                        }
                        Heard::Used => handed = self.tools.settled(),
                        Heard::Settled => break,
                        _ => {}
                    }
                }
                Err(RecvTimeoutError::Timeout) if stirred.elapsed() >= SILENCE => {
                    return Ended::Failed(format!("Pi heard nothing from {} for {} minutes, so it was stopped.", self.service, SILENCE.as_secs() / 60).into());
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) if flight.stopped() => return Ended::Failed(STOPPED.to_owned().into()),
                Err(RecvTimeoutError::Disconnected) => return Ended::Failed(self.process.lost().into()),
            }
        }
        match failed {
            _ if self.tools.settled() => Ended::Settled,
            _ if spent => Ended::Spent,
            Some(said) => self.failed(&said),
            None => Ended::Quiet,
        }
    }
}

pub(super) fn command(program: &Path) -> Command {
    let mut command = Command::new(program);
    for (name, _) in std::env::vars_os().filter(|(name, _)| name.to_string_lossy().starts_with("FASTKRAKEN_")) {
        command.env_remove(name);
    }
    command.env("PI_SKIP_VERSION_CHECK", "1").env("PI_TELEMETRY", "0");
    command
}
