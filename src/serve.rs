use crate::{browser_access::Address, cli, storage};
use fk_remote_host::{
    platform::{News, RemotePlatform},
    server::{DEFAULT_PORT, Options, SHOTS_VARIABLE, Server, StartError},
};
use gpui::Application;
use serde::{Deserialize, Serialize};
use std::{
    ffi::OsString,
    fs::{File, TryLockError},
    io::{self, Read, Write},
    os::fd::{AsRawFd, FromRawFd, RawFd},
    path::{Path, PathBuf},
    rc::Rc,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{self, RecvTimeoutError},
    },
    thread,
    time::Duration,
};

pub(crate) const FLAG: &str = "--serve";
pub(crate) const FROM_APP: &str = "--from-app";
pub(crate) const HELP: &str =
    "fastkraken --serve [repository]   Show the window in a web browser, at an address only this Mac can reach";
const USAGE: &str = "Usage: fastkraken --serve [repository]";
pub(crate) const CLIENT: &str = "FASTKRAKEN_REMOTE_CLIENT";
pub(crate) const PORT: &str = "FASTKRAKEN_REMOTE_PORT";
const STOPPED: &str = "Browser access was stopped on the Mac.";
const CLAIM: &str = "browser.lock";
const CLAIMED: &str = "Another FastKraken with the same settings already gives access, from its window or from a terminal. Stop it there first.";
const LONGEST_STOP: Duration = Duration::from_secs(5);
const GLANCE: Duration = Duration::from_secs(1);

static ACTIVE: AtomicBool = AtomicBool::new(false);

pub(crate) fn active() -> bool {
    ACTIVE.load(Ordering::Relaxed)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Trouble {
    PortTaken,
    PageMissing,
    Other,
}

#[derive(Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub(crate) enum Line {
    Ready { url: Address },
    Connected,
    Disconnected,
    Stopping,
    Failed { kind: Trouble, text: String },
}

impl From<News> for Line {
    fn from(news: News) -> Self {
        match news {
            News::Connected => Self::Connected,
            News::Disconnected => Self::Disconnected,
            News::Stopping => Self::Stopping,
        }
    }
}

pub(crate) struct Serving {
    options: Options,
    from_app: bool,
}

fn options(
    args: &[OsString],
    variable: impl Fn(&str) -> Option<OsString>,
    bundled: Option<PathBuf>,
) -> Result<Option<Serving>, (Trouble, String)> {
    if !args.iter().any(|arg| arg == FLAG || arg == FROM_APP) {
        return Ok(None);
    }
    let other = |text| (Trouble::Other, text);
    let from_app = match args {
        [first] if first == FLAG => false,
        [first, second] if first == FLAG && second == FROM_APP => true,
        [first, second] if first == FLAG && !second.as_encoded_bytes().starts_with(b"--") => false,
        _ => return Err(other(USAGE.to_owned())),
    };
    if variable(storage::STATE_DIR).is_some_and(|folder| !PathBuf::from(folder).is_absolute()) {
        return Err(other(format!("{} must be an absolute path.", storage::STATE_DIR)));
    }
    let port = match variable(PORT) {
        None => DEFAULT_PORT,
        Some(port) => port
            .to_str()
            .and_then(|port| port.parse().ok())
            .filter(|port| *port != 0)
            .ok_or_else(|| other(format!("{PORT} must be a number from 1 to 65535.")))?,
    };
    let Some(client) = variable(CLIENT).filter(|folder| !folder.is_empty()).map(PathBuf::from).or(bundled) else {
        let text = format!("Set {CLIENT} to the folder that holds the web page for {FLAG}.");
        return Err((Trouble::PageMissing, text));
    };
    let shots = variable(SHOTS_VARIABLE).map(PathBuf::from);
    Ok(Some(Serving { options: Options { port, client, shots }, from_app }))
}

fn bundled_page() -> Option<PathBuf> {
    Some(cli::bundle(&cli::executable().ok()?)?.join("Contents/Resources/Browser"))
}

pub(crate) fn requested(args: &[OsString]) -> Option<Serving> {
    let serving = options(args, |name| std::env::var_os(name), bundled_page()).unwrap_or_else(|(kind, text)| {
        if args.iter().any(|arg| arg == FROM_APP) {
            say(io::stdout(), &Line::Failed { kind, text });
        } else {
            eprintln!("{text}");
        }
        std::process::exit(2);
    });
    ACTIVE.store(serving.is_some(), Ordering::Relaxed);
    serving
}

pub(crate) fn application(serving: Serving) -> Application {
    let Serving { options, from_app } = serving;
    let claimed = storage::directory().ok().map(|settings| claim(&settings).unwrap_or_else(|text| refuse(from_app, Trouble::Other, text)));
    std::mem::forget(claimed);
    let server = Server::start(options).unwrap_or_else(|error| refuse(from_app, kind(&error), error.to_string()));
    if !from_app {
        server.announce();
        return Application::with_platform(Rc::new(RemotePlatform::serving(server)));
    }
    let (input, output) = own(libc::STDIN_FILENO).and_then(|input| Ok((input, own(libc::STDOUT_FILENO)?))).unwrap_or_else(|error| {
        eprintln!("FastKraken could not keep its pipes: {error}");
        std::process::exit(1);
    });
    let (orphaned, stopper) = (orphaned(), server.stopper());
    thread::spawn(move || {
        lifeline(input, orphaned);
        thread::spawn(move || stopper.stop(STOPPED));
        thread::sleep(LONGEST_STOP);
        unsafe { libc::_exit(1) }
    });
    say(&output, &Line::Ready { url: Address::new(server.url()) });
    let platform = RemotePlatform::serving(server).telling(move |news| say(&output, &news.into()));
    Application::with_platform(Rc::new(platform))
}

fn refuse(from_app: bool, kind: Trouble, text: String) -> ! {
    if from_app {
        say(io::stdout(), &Line::Failed { kind, text });
    } else {
        eprintln!("FastKraken could not start serving: {text}");
    }
    std::process::exit(1)
}

fn claim(settings: &Path) -> Result<Option<File>, String> {
    let Ok(file) = storage::lock_file(settings, CLAIM) else { return Ok(None) };
    match file.try_lock() {
        Err(TryLockError::WouldBlock) => Err(CLAIMED.to_owned()),
        _ => Ok(Some(file)),
    }
}

fn kind(error: &StartError) -> Trouble {
    match error {
        StartError::PortTaken(_) => Trouble::PortTaken,
        StartError::PageMissing(_) => Trouble::PageMissing,
        StartError::Other(_) => Trouble::Other,
    }
}

fn say(mut output: impl Write, line: &Line) {
    if let Ok(mut text) = serde_json::to_string(line) {
        text.push('\n');
        output.write_all(text.as_bytes()).ok();
    }
}

fn own(stream: RawFd) -> io::Result<File> {
    let nothing = File::options().read(true).write(true).open("/dev/null")?;
    unsafe {
        let kept = libc::fcntl(stream, libc::F_DUPFD_CLOEXEC, 3);
        if kept == -1 || libc::dup2(nothing.as_raw_fd(), stream) == -1 {
            return Err(io::Error::last_os_error());
        }
        Ok(File::from_raw_fd(kept))
    }
}

fn orphaned() -> impl Fn() -> bool {
    let parent = || unsafe { libc::getppid() };
    let starter = parent();
    move || starter == 1 || parent() != starter
}

fn lifeline(mut input: impl Read + Send + 'static, orphaned: impl Fn() -> bool) {
    let (ended, end) = mpsc::channel();
    thread::spawn(move || {
        io::copy(&mut input, &mut io::sink()).ok();
        ended.send(()).ok();
    });
    while end.recv_timeout(GLANCE) == Err(RecvTimeoutError::Timeout) && !orphaned() {}
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{os::unix::net::UnixStream, time::Instant};

    fn read(args: &[&str], variables: &[(&str, &str)]) -> Result<Option<Serving>, (Trouble, String)> {
        let args: Vec<OsString> = args.iter().map(OsString::from).collect();
        let variable = |name: &str| variables.iter().find(|(known, _)| *known == name).map(|(_, value)| value.into());
        options(&args, variable, None)
    }

    fn refused(args: &[&str], variables: &[(&str, &str)]) -> String {
        read(args, variables).err().unwrap().1
    }

    const READY: [(&str, &str); 2] = [(storage::STATE_DIR, "/tmp/state"), (CLIENT, "/tmp/page")];

    #[test]
    fn serving_is_off_unless_it_is_asked_for() {
        for args in [&[][..], &["/tmp/repo"], &["--measure", "/tmp/repo"]] {
            assert!(read(args, &READY).unwrap().is_none(), "{args:?}");
        }
        assert!(!active());
    }

    #[test]
    fn serving_takes_a_repository_and_no_other_option() {
        assert!(!read(&[FLAG], &READY).unwrap().unwrap().from_app);
        let Serving { options, from_app } = read(&[FLAG, "/tmp/repo"], &READY).unwrap().unwrap();
        assert_eq!((options.port, options.client, options.shots), (DEFAULT_PORT, PathBuf::from("/tmp/page"), None));
        assert!(!from_app);
        for args in [
            &["/tmp/repo", FLAG][..],
            &["--measure", FLAG],
            &["--measure", "/tmp/repo", FLAG],
            &["--measure-edits-offscreen", FLAG],
            &["--acceptance-wave-1", FLAG],
            &[FLAG, "--measure"],
            &[FLAG, "--measure-offscreen", "/tmp/repo"],
            &[FLAG, "/tmp/repo", "--hold"],
            &[FLAG, "/tmp/repo", "/tmp/other"],
            &[FLAG, FLAG],
            &[FROM_APP],
            &[FROM_APP, FLAG],
            &[FLAG, FROM_APP, "/tmp/repo"],
            &[FLAG, "/tmp/repo", FROM_APP],
        ] {
            assert_eq!(refused(args, &READY), USAGE, "{args:?}");
        }
    }

    #[test]
    fn the_app_asks_for_its_own_way_of_serving() {
        assert!(read(&[FLAG, FROM_APP], &READY).unwrap().unwrap().from_app);
        assert!(!HELP.contains(FROM_APP));
    }

    #[test]
    fn serving_shares_the_state_folder_unless_a_full_path_names_another() {
        assert!(read(&[FLAG], &READY[1..]).unwrap().is_some());
        for wrong in ["state", ""] {
            assert!(refused(&[FLAG], &[(storage::STATE_DIR, wrong), READY[1]]).contains(storage::STATE_DIR));
        }
    }

    #[test]
    fn serving_needs_the_page_and_a_port() {
        for page in [&READY[..1], &[READY[0], (CLIENT, "")]] {
            let (kind, text) = read(&[FLAG], page).err().unwrap();
            assert!(kind == Trouble::PageMissing && text.contains(CLIENT));
        }
        let port = |port| read(&[FLAG], &[READY[0], READY[1], (PORT, port)]);
        assert_eq!(port("8150").unwrap().unwrap().options.port, 8150);
        for wrong in ["", "0", "65536", "-1", "http"] {
            assert!(port(wrong).err().unwrap().1.contains(PORT), "{wrong}");
        }
    }

    #[test]
    fn the_page_comes_from_the_app_unless_a_folder_is_named() {
        let page = |variables: &[(&str, &str)]| {
            let variable = |name: &str| variables.iter().find(|(known, _)| *known == name).map(|(_, value)| value.into());
            options(&[FLAG.into()], variable, Some("/tmp/bundled".into())).ok().flatten().unwrap().options.client
        };
        assert_eq!(page(&[]), PathBuf::from("/tmp/bundled"));
        assert_eq!(page(&[(CLIENT, "")]), PathBuf::from("/tmp/bundled"));
        assert_eq!(page(&READY), PathBuf::from("/tmp/page"));
    }

    #[test]
    fn one_settings_folder_is_served_once_at_a_time() {
        let (one, other) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let first = claim(one.path()).unwrap();
        assert!(first.is_some());
        assert_eq!(claim(one.path()).unwrap_err(), CLAIMED);
        assert!(claim(other.path()).unwrap().is_some());
        drop(first);
        assert!(claim(one.path()).unwrap().is_some());
        let file = one.path().join(CLAIM);
        assert!(claim(&file).unwrap().is_none(), "a folder that cannot be written is served as before");
    }

    #[test]
    fn each_change_is_one_line() {
        let url = "http://127.0.0.1:8150/?token=abc";
        for (line, text) in [
            (Line::Ready { url: Address::new(url.into()) }, r#"{"type":"ready","url":"http://127.0.0.1:8150/?token=abc"}"#),
            (News::Connected.into(), r#"{"type":"connected"}"#),
            (News::Disconnected.into(), r#"{"type":"disconnected"}"#),
            (News::Stopping.into(), r#"{"type":"stopping"}"#),
            (
                Line::Failed { kind: Trouble::PortTaken, text: "two\nlines".into() },
                r#"{"type":"failed","kind":"port_taken","text":"two\nlines"}"#,
            ),
            (Line::Failed { kind: Trouble::PageMissing, text: String::new() }, r#"{"type":"failed","kind":"page_missing","text":""}"#),
            (Line::Failed { kind: Trouble::Other, text: String::new() }, r#"{"type":"failed","kind":"other","text":""}"#),
        ] {
            let mut said = Vec::new();
            say(&mut said, &line);
            assert_eq!(said, format!("{text}\n").into_bytes());
            assert_eq!(serde_json::from_slice::<Line>(&said).unwrap(), line);
            assert!(!format!("{line:?}").contains("abc"));
        }
    }

    #[test]
    fn the_lifeline_ends_with_its_input_or_with_the_starter() {
        let (starter, server) = UnixStream::pair().unwrap();
        let (ended, end) = mpsc::channel();
        thread::spawn(move || {
            lifeline(server, || false);
            ended.send(()).unwrap();
        });
        (&starter).write_all(b"anything").unwrap();
        assert_eq!(end.recv_timeout(GLANCE + GLANCE / 2), Err(RecvTimeoutError::Timeout));
        drop(starter);
        end.recv_timeout(LONGEST_STOP).unwrap();

        let (_starter, server) = UnixStream::pair().unwrap();
        let began = Instant::now();
        lifeline(server, || true);
        assert!(began.elapsed() < LONGEST_STOP);
        assert!(!orphaned()());
    }
}
