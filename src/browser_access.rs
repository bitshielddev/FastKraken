mod page;

pub(crate) use page::{Action, DOUBLE_PRESS, Page, commands, dispatch, preferences, pretend, shown, sign, toolbar};

use crate::{
    askpass, cli, rewrite,
    serve::{self, Line, Trouble},
    settings,
};
use async_channel::{Receiver, Sender};
use fk_remote_host::server::{SHOTS_VARIABLE, answers};
use gpui::{App, Global};
use serde::{Deserialize, Serialize};
use std::{
    collections::VecDeque,
    fmt,
    io::{self, BufRead, BufReader},
    net::{Ipv4Addr, TcpListener},
    os::unix::process::CommandExt,
    process::{Child, ChildStdin, Command, ExitStatus, Stdio},
    rc::Rc,
    sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, mpsc},
    thread,
    time::Duration,
};

const NOT_FOR_THE_SERVER: [&str; 5] =
    ["FASTKRAKEN_SCENE", SHOTS_VARIABLE, askpass::SOCKET, askpass::TOKEN, rewrite::TODO_FILE];
const LAST_WORDS: usize = 3;
const LONGEST_LINE: usize = 300;
const LONGEST_REST: Duration = Duration::from_secs(1);
const PORTS_TRIED: u16 = 50;

#[derive(Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(transparent)]
pub(crate) struct Address(String);

impl Address {
    pub(crate) fn new(url: String) -> Self {
        Self(url)
    }

    pub(crate) fn reveal(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Address {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("Address")
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) enum State {
    #[default]
    Off,
    Starting,
    On {
        port: u16,
        attended: bool,
    },
    Stopping,
    Failed(Failure),
    Ended(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Failure {
    PortTaken { port: u16, free: Option<u16> },
    PageMissing,
    Other(String),
}

pub(crate) struct BrowserAccess {
    state: State,
    address: Option<Address>,
    port: u16,
    run: u64,
    server: Option<Server>,
    command: Rc<dyn Fn(u16) -> Result<Command, String>>,
    patience: [Duration; 2],
}

impl Global for BrowserAccess {}

impl Default for BrowserAccess {
    fn default() -> Self {
        Self {
            state: State::Off,
            address: None,
            port: 0,
            run: 0,
            server: None,
            command: Rc::new(command),
            patience: [Duration::from_secs(5), Duration::from_secs(2)],
        }
    }
}

pub(crate) fn state(cx: &App) -> State {
    cx.try_global::<BrowserAccess>().map(|access| access.state.clone()).unwrap_or_default()
}

pub(crate) fn address(cx: &App) -> Option<&Address> {
    cx.try_global::<BrowserAccess>()?.address.as_ref()
}

pub(crate) fn start(port: u16, cx: &mut App) {
    if serve::active() || !cx.default_global::<BrowserAccess>().can_start() {
        return;
    }
    settings::flush(cx);
    let access = cx.default_global::<BrowserAccess>();
    let Some(events) = access.begin(port) else { return };
    let run = access.run;
    cx.spawn(async move |cx| {
        while let Ok(event) = events.recv().await {
            cx.update(|cx| {
                let had_ended = matches!(state(cx), State::Ended(_));
                cx.default_global::<BrowserAccess>().hear(run, event);
                if let State::Ended(reason) = state(cx)
                    && !had_ended
                {
                    page::tell(&reason, cx);
                }
            });
        }
    })
    .detach();
}

pub(crate) fn stop(cx: &mut App) {
    if matches!(state(cx), State::Starting | State::On { .. }) {
        cx.default_global::<BrowserAccess>().end();
    }
}

pub(crate) fn let_go(cx: &mut App) {
    if cx.has_global::<BrowserAccess>() {
        cx.global_mut::<BrowserAccess>().server = None;
    }
}

pub(crate) fn stand_in(command: impl Fn(u16) -> Command + 'static, cx: &mut App) {
    cx.default_global::<BrowserAccess>().command = Rc::new(move |port| Ok(command(port)));
}

pub(crate) fn pose(state: State, address: Option<Address>, cx: &mut App) {
    let access = cx.default_global::<BrowserAccess>();
    let (run, command) = (access.run + 1, access.command.clone());
    *access = BrowserAccess { state, address, run, command, ..BrowserAccess::default() };
}

impl BrowserAccess {
    fn can_start(&self) -> bool {
        matches!(self.state, State::Off | State::Failed(_) | State::Ended(_))
    }

    fn begin(&mut self, port: u16) -> Option<Receiver<Event>> {
        self.run += 1;
        self.port = port;
        self.address = None;
        let (sender, events) = async_channel::unbounded();
        let started = (self.command)(port).and_then(|command| Server::start(command, sender).map_err(|error| error.to_string()));
        match started {
            Ok(server) => {
                self.server = Some(server);
                self.state = State::Starting;
                Some(events)
            }
            Err(text) => {
                self.server = None;
                self.state = State::Failed(Failure::Other(text));
                None
            }
        }
    }

    fn end(&mut self) {
        self.address = None;
        self.state = State::Stopping;
        if let Some(server) = &mut self.server {
            server.stop(self.patience);
        }
    }

    fn hear(&mut self, run: u64, event: Event) {
        if run != self.run {
            return;
        }
        match (event, &mut self.state) {
            (Event::Said(Line::Ready { url }), State::Starting) => {
                self.address = Some(url);
                self.state = State::On { port: self.port, attended: false };
            }
            (Event::Said(Line::Connected), State::On { attended, .. }) => *attended = true,
            (Event::Said(Line::Disconnected), State::On { attended, .. }) => *attended = false,
            (Event::Said(Line::Stopping), State::Starting | State::On { .. }) => self.end(),
            (Event::Said(Line::Failed { kind, text }), State::Starting) => {
                self.end();
                self.state = State::Failed(match kind {
                    Trouble::PortTaken => Failure::PortTaken { port: self.port, free: free_after(self.port) },
                    Trouble::PageMissing => Failure::PageMissing,
                    Trouble::Other => Failure::Other(text),
                });
            }
            (Event::Said(_), _) => {}
            (Event::Ended { orderly, reason }, state) => {
                match state {
                    State::Starting => *state = State::Failed(Failure::Other(reason)),
                    State::On { .. } if !orderly => *state = State::Ended(reason),
                    State::On { .. } | State::Stopping => *state = State::Off,
                    State::Off | State::Failed(_) | State::Ended(_) => {}
                }
                self.address = None;
                self.server = None;
            }
        }
    }
}

fn free_after(port: u16) -> Option<u16> {
    (port.checked_add(1)?..=port.saturating_add(PORTS_TRIED))
        .find(|port| !answers(*port) && TcpListener::bind((Ipv4Addr::LOCALHOST, *port)).is_ok())
}

fn command(port: u16) -> Result<Command, String> {
    let mut command = Command::new(cli::executable()?);
    command.args([serve::FLAG, serve::FROM_APP]).env(serve::PORT, port.to_string());
    Ok(command)
}

#[derive(Debug)]
enum Event {
    Said(Line),
    Ended { orderly: bool, reason: String },
}

struct Server {
    lifeline: Option<ChildStdin>,
    life: Arc<Life>,
}

impl Server {
    fn start(mut command: Command, events: Sender<Event>) -> io::Result<Self> {
        for name in NOT_FOR_THE_SERVER {
            command.env_remove(name);
        }
        withhold_descriptors(&mut command);
        let mut child = command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()?;
        let (lifeline, lines, errors) = (child.stdin.take(), child.stdout.take(), child.stderr.take());
        let life = Arc::new(Life { running: Mutex::new(Some(child.id() as libc::pid_t)), ended: Condvar::new() });
        let words = Arc::new(Mutex::new(VecDeque::new()));
        let (reading, all_read) = mpsc::channel::<()>();
        let (said, also_reading) = (events.clone(), reading.clone());
        thread::spawn(move || {
            let _reading = reading;
            for line in lines.into_iter().flat_map(lines_of) {
                if let Ok(line) = serde_json::from_slice(&line) {
                    said.send_blocking(Event::Said(line)).ok();
                }
            }
        });
        let last_words = words.clone();
        thread::spawn(move || {
            let _reading = also_reading;
            for line in errors.into_iter().flat_map(lines_of) {
                remember(&mut locked(&last_words), &String::from_utf8_lossy(&line));
            }
        });
        let alive = life.clone();
        thread::spawn(move || {
            let (orderly, status) = match alive.wait(child) {
                Ok(status) => (status.success(), status.to_string()),
                Err(error) => (false, error.to_string()),
            };
            all_read.recv_timeout(LONGEST_REST).ok();
            let first = format!("The server ended ({status}).");
            let reason = std::iter::once(first).chain(locked(&words).drain(..)).collect::<Vec<_>>().join("\n");
            events.send_blocking(Event::Ended { orderly, reason }).ok();
        });
        Ok(Self { lifeline, life })
    }

    fn stop(&mut self, patience: [Duration; 2]) {
        if self.lifeline.take().is_some() {
            let life = self.life.clone();
            thread::spawn(move || life.end(patience));
        }
    }
}

struct Life {
    running: Mutex<Option<libc::pid_t>>,
    ended: Condvar,
}

impl Life {
    fn wait(&self, mut child: Child) -> io::Result<ExitStatus> {
        let status = child.wait();
        *locked(&self.running) = None;
        self.ended.notify_all();
        status
    }

    fn end(&self, patience: [Duration; 2]) {
        let mut running = locked(&self.running);
        for (patience, signal) in patience.into_iter().zip([libc::SIGTERM, libc::SIGKILL]) {
            let waited = self.ended.wait_timeout_while(running, patience, |running| running.is_some());
            running = waited.unwrap_or_else(PoisonError::into_inner).0;
            let Some(pid) = *running else { return };
            unsafe { libc::kill(pid, signal) };
        }
    }
}

fn withhold_descriptors(command: &mut Command) {
    let most = unsafe { libc::getdtablesize() };
    unsafe {
        command.pre_exec(move || {
            for descriptor in 3..most {
                libc::fcntl(descriptor, libc::F_SETFD, libc::FD_CLOEXEC);
            }
            Ok(())
        });
    }
}

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn lines_of(pipe: impl io::Read) -> impl Iterator<Item = Vec<u8>> {
    BufReader::new(pipe).split(b'\n').map_while(Result::ok)
}

fn remember(words: &mut VecDeque<String>, line: &str) {
    let line = line.trim();
    if line.is_empty() || line.contains("token=") {
        return;
    }
    if words.len() == LAST_WORDS {
        words.pop_front();
    }
    words.push_back(line.chars().take(LONGEST_LINE).collect());
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::fd::AsRawFd;

    const READY: &str = r#"echo '{"type":"ready","url":"http://127.0.0.1:'$1'/?token=secret"}'"#;
    const PORT: u16 = 8150;

    fn standing_in(script: &str) -> BrowserAccess {
        let script = script.replace("READY", READY);
        let command = move |port: u16| {
            let mut command = Command::new("/bin/sh");
            command.args(["-c", &script, "sh", &port.to_string()]).env("FASTKRAKEN_SCENE", "changes");
            Ok(command)
        };
        BrowserAccess { command: Rc::new(command), patience: [Duration::from_millis(300); 2], ..BrowserAccess::default() }
    }

    fn until(access: &mut BrowserAccess, events: &Receiver<Event>, what: &str, wanted: impl Fn(&State) -> bool) {
        while !wanted(&access.state) {
            let event = events.recv_blocking().unwrap_or_else(|_| panic!("{what}, not {:?}", access.state));
            access.hear(access.run, event);
        }
    }

    fn on(attended: bool) -> impl Fn(&State) -> bool {
        move |state| *state == State::On { port: PORT, attended }
    }

    fn ended(script: &str) -> State {
        let mut access = standing_in(script);
        let events = access.begin(PORT).unwrap();
        while let Ok(event) = events.recv_blocking() {
            access.hear(access.run, event);
        }
        assert!(access.address.is_none() && access.server.is_none());
        access.state
    }

    #[test]
    fn the_state_follows_what_the_server_says() {
        let mut access = standing_in(
            r#"READY; read -r _; echo '{"type":"connected"}'; echo noise; echo '{"type":"unknown"}'
            read -r _; echo '{"type":"disconnected"}'; cat; echo '{"type":"stopping"}'"#,
        );
        let events = access.begin(PORT).unwrap();
        assert_eq!(access.state, State::Starting);
        until(&mut access, &events, "ready", on(false));
        assert_eq!(access.address.as_ref().unwrap().reveal(), "http://127.0.0.1:8150/?token=secret");
        assert!(!format!("{:?} {:?}", access.address, access.state).contains("secret"));
        let go_on = |access: &mut BrowserAccess| {
            let mut lifeline = access.server.as_ref().unwrap().lifeline.as_ref().unwrap();
            io::Write::write_all(&mut lifeline, b"\n").unwrap();
        };
        go_on(&mut access);
        until(&mut access, &events, "connected", on(true));
        go_on(&mut access);
        until(&mut access, &events, "disconnected", on(false));
        assert!(!access.can_start());
        access.end();
        assert_eq!((&access.state, &access.address), (&State::Stopping, &None));
        until(&mut access, &events, "off", |state| *state == State::Off);
        assert!(access.can_start());
        assert!(events.recv_blocking().is_err());
    }

    #[test]
    fn a_server_that_cannot_start_says_why() {
        let failed = |kind| ended(&format!(r#"echo '{{"type":"failed","kind":"{kind}","text":"because"}}'; exit 1"#));
        let taken = failed("port_taken");
        assert!(matches!(taken, State::Failed(Failure::PortTaken { port: PORT, free: Some(free) }) if free > PORT), "{taken:?}");
        assert_eq!(failed("page_missing"), State::Failed(Failure::PageMissing));
        assert_eq!(failed("other"), State::Failed(Failure::Other("because".into())));
        let mut access = BrowserAccess { command: Rc::new(|_| Ok(Command::new("/nowhere"))), ..BrowserAccess::default() };
        assert!(access.begin(PORT).is_none());
        assert!(matches!(&access.state, State::Failed(Failure::Other(text)) if !text.is_empty()), "{:?}", access.state);
        assert!(access.can_start());
    }

    #[test]
    fn the_next_port_that_nobody_holds_is_offered() {
        let held = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let taken = held.local_addr().unwrap().port();
        assert_ne!(free_after(taken - 1), Some(taken));
        assert!(free_after(taken).is_none_or(|free| free > taken && free - taken <= PORTS_TRIED));
        assert_eq!(free_after(u16::MAX), None);
    }

    #[test]
    fn a_server_that_ends_by_itself_leaves_its_last_words_without_the_address() {
        let words = "for word in one two 'http://127.0.0.1:8150/?token=secret' three '' four; do echo \"$word\" >&2; done; exit 3";
        let reason = "The server ended (exit status: 3).\ntwo\nthree\nfour".to_owned();
        assert_eq!(ended(&format!("READY; {words}")), State::Ended(reason.clone()));
        assert_eq!(ended(words), State::Failed(Failure::Other(reason)));
        assert_eq!(ended(r#"READY; echo '{"type":"stopping"}'"#), State::Off);
        assert_eq!(ended("READY"), State::Off);
        let killed = ended("READY; kill -KILL $$");
        assert!(matches!(&killed, State::Ended(reason) if reason.contains("SIGKILL")), "{killed:?}");
    }

    #[test]
    fn a_server_that_does_not_end_is_ended() {
        for hung in [
            "READY; exec sleep 60",
            "READY; kill -STOP $$",
            "trap '' TERM; READY; while :; do sleep 0.05; done",
            r#"trap '' TERM; READY; echo '{"type":"stopping"}'; while :; do sleep 0.05; done"#,
        ] {
            let mut access = standing_in(hung);
            let events = access.begin(PORT).unwrap();
            let pid = locked(&access.server.as_ref().unwrap().life.running).unwrap();
            until(&mut access, &events, "ready", |state| *state != State::Starting);
            access.end();
            until(&mut access, &events, "off", |state| *state == State::Off);
            assert_eq!(unsafe { libc::kill(pid, 0) }, -1, "{hung}");
        }
    }

    #[test]
    fn the_server_gets_only_its_own_pipes_and_none_of_the_scripted_steps() {
        let (open, _writer) = io::pipe().unwrap();
        unsafe { libc::fcntl(open.as_raw_fd(), libc::F_SETFD, 0) };
        let script = format!("[ -e /dev/fd/{} ] && echo open >&2; echo \"${{FASTKRAKEN_SCENE-none}}\" >&2; exit 1", open.as_raw_fd());
        let control = Command::new("/bin/sh").args(["-c", &script]).output().unwrap();
        assert!(String::from_utf8(control.stderr).unwrap().starts_with("open\n"));
        assert_eq!(ended(&script), State::Failed(Failure::Other("The server ended (exit status: 1).\nnone".into())));
    }

    #[test]
    fn news_from_an_earlier_server_changes_nothing() {
        let mut access = standing_in("READY; cat");
        let events = access.begin(PORT).unwrap();
        until(&mut access, &events, "ready", on(false));
        for event in [Event::Said(Line::Connected), Event::Said(Line::Stopping), Event::Ended { orderly: false, reason: String::new() }] {
            access.hear(access.run - 1, event);
            assert_eq!(access.state, State::On { port: PORT, attended: false });
        }
    }

    #[test]
    fn the_server_is_this_program_and_gets_nothing_but_the_port() {
        let command = command(PORT).unwrap();
        assert_eq!(command.get_program(), cli::executable().unwrap());
        assert_eq!(command.get_args().collect::<Vec<_>>(), [serve::FLAG, serve::FROM_APP]);
        assert_eq!(command.get_envs().collect::<Vec<_>>(), [(serve::PORT.as_ref(), Some("8150".as_ref()))]);
    }
}
