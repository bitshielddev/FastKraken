use crate::storage;
use fk_remote_host::{
    platform::RemotePlatform,
    server::{DEFAULT_PORT, Options, SHOTS_VARIABLE, Server},
};
use gpui::Application;
use std::{
    ffi::OsString,
    path::PathBuf,
    rc::Rc,
    sync::atomic::{AtomicBool, Ordering},
};

pub(crate) const FLAG: &str = "--serve";
pub(crate) const HELP: &str =
    "fastkraken --serve [repository]   Show the window in a web browser, at an address only this Mac can reach";
const USAGE: &str = "Usage: fastkraken --serve [repository]";
const CLIENT: &str = "FASTKRAKEN_REMOTE_CLIENT";
const PORT: &str = "FASTKRAKEN_REMOTE_PORT";

static ACTIVE: AtomicBool = AtomicBool::new(false);

pub(crate) fn active() -> bool {
    ACTIVE.load(Ordering::Relaxed)
}

fn options(args: &[OsString], variable: impl Fn(&str) -> Option<OsString>) -> Result<Option<Options>, String> {
    if !args.iter().any(|arg| arg == FLAG) {
        return Ok(None);
    }
    let alone = match args {
        [first] => first == FLAG,
        [first, second] => first == FLAG && !second.as_encoded_bytes().starts_with(b"--"),
        _ => false,
    };
    if !alone {
        return Err(USAGE.to_owned());
    }
    if variable(storage::STATE_DIR).is_some_and(|folder| !PathBuf::from(folder).is_absolute()) {
        return Err(format!("{} must be an absolute path.", storage::STATE_DIR));
    }
    let Some(client) = variable(CLIENT).filter(|folder| !folder.is_empty()) else {
        return Err(format!("Set {CLIENT} to the folder that holds the web page for {FLAG}."));
    };
    let port = match variable(PORT) {
        None => DEFAULT_PORT,
        Some(port) => port
            .to_str()
            .and_then(|port| port.parse().ok())
            .filter(|port| *port != 0)
            .ok_or_else(|| format!("{PORT} must be a number from 1 to 65535."))?,
    };
    Ok(Some(Options { port, client: client.into(), shots: variable(SHOTS_VARIABLE).map(PathBuf::from) }))
}

pub(crate) fn requested(args: &[OsString]) -> Option<Options> {
    let options = options(args, |name| std::env::var_os(name)).unwrap_or_else(|problem| {
        eprintln!("{problem}");
        std::process::exit(2);
    });
    ACTIVE.store(options.is_some(), Ordering::Relaxed);
    options
}

pub(crate) fn application(options: Options) -> Application {
    let server = Server::start(options).unwrap_or_else(|error| {
        eprintln!("FastKraken could not start serving: {error:#}");
        std::process::exit(1);
    });
    server.announce();
    Application::with_platform(Rc::new(RemotePlatform::serving(server)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(args: &[&str], variables: &[(&str, &str)]) -> Result<Option<Options>, String> {
        let args: Vec<OsString> = args.iter().map(OsString::from).collect();
        options(&args, |name| variables.iter().find(|(known, _)| *known == name).map(|(_, value)| value.into()))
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
        assert!(read(&[FLAG], &READY).unwrap().is_some());
        let options = read(&[FLAG, "/tmp/repo"], &READY).unwrap().unwrap();
        assert_eq!((options.port, options.client, options.shots), (DEFAULT_PORT, PathBuf::from("/tmp/page"), None));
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
        ] {
            assert_eq!(read(args, &READY).err().as_deref(), Some(USAGE), "{args:?}");
        }
    }

    #[test]
    fn serving_shares_the_state_folder_unless_a_full_path_names_another() {
        assert!(read(&[FLAG], &READY[1..]).unwrap().is_some());
        for wrong in ["state", ""] {
            assert!(read(&[FLAG], &[(storage::STATE_DIR, wrong), READY[1]]).err().unwrap().contains(storage::STATE_DIR));
        }
    }

    #[test]
    fn serving_needs_the_page_and_a_port() {
        for page in [&READY[..1], &[READY[0], (CLIENT, "")]] {
            assert!(read(&[FLAG], page).err().unwrap().contains(CLIENT));
        }
        let port = |port| read(&[FLAG], &[READY[0], READY[1], (PORT, port)]);
        assert_eq!(port("8150").unwrap().unwrap().port, 8150);
        for wrong in ["", "0", "65536", "-1", "http"] {
            assert!(port(wrong).err().unwrap().contains(PORT), "{wrong}");
        }
    }
}
