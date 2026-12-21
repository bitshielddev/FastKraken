use std::path::PathBuf;

pub const USAGE: &str = "Usage: fk_remote_demo [--self-test | --native | --probe | --serve] [--port <n>] [--client <dist folder>]

  no mode               draw without a display and print a line for each frame
  --self-test           check the captured frames and exit
  --native              show the demo in a normal window
  --probe               check the server from inside this program and exit
  --serve               serve the demo to a browser; needs --client
  --port <n>            port on 127.0.0.1 for --serve and --probe (default 8137)
  --client <folder>     built browser client for --serve and --probe
  --help                print this text";

const DEFAULT_PORT: u16 = 8137;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Mode {
    Print,
    SelfTest,
    Native,
    Probe,
    Serve,
    Help,
}

#[derive(Debug, Eq, PartialEq)]
pub struct Options {
    pub mode: Mode,
    pub port: u16,
    pub client: Option<PathBuf>,
}

pub fn parse(arguments: impl IntoIterator<Item = String>) -> Result<Options, String> {
    let mut modes = Vec::new();
    let mut port = None;
    let mut client = None;
    let mut arguments = arguments.into_iter();
    while let Some(argument) = arguments.next() {
        match argument.as_str() {
            "--self-test" => modes.push(Mode::SelfTest),
            "--native" => modes.push(Mode::Native),
            "--probe" => modes.push(Mode::Probe),
            "--serve" => modes.push(Mode::Serve),
            "--help" => modes.push(Mode::Help),
            "--port" => {
                let value = arguments.next().ok_or("--port needs a number")?;
                let number = value.parse::<u16>().ok().filter(|number| *number != 0);
                port = Some(number.ok_or_else(|| format!("{value} is not a port"))?);
            }
            "--client" => client = Some(PathBuf::from(arguments.next().ok_or("--client needs a folder")?)),
            other => return Err(format!("unknown option {other}")),
        }
    }
    let mode = match modes[..] {
        [] => Mode::Print,
        [mode] => mode,
        _ => return Err("choose one mode".into()),
    };
    if !matches!(mode, Mode::Probe | Mode::Serve) && (port.is_some() || client.is_some()) {
        return Err("--port and --client only go with --serve and --probe".into());
    }
    if mode == Mode::Serve && client.is_none() {
        return Err("--serve needs --client".into());
    }
    Ok(Options { mode, port: port.unwrap_or(DEFAULT_PORT), client })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(arguments: &str) -> Result<Options, String> {
        parse(arguments.split_whitespace().map(str::to_owned))
    }

    #[test]
    fn every_mode_can_be_chosen() {
        for (arguments, mode) in [
            ("", Mode::Print),
            ("--self-test", Mode::SelfTest),
            ("--native", Mode::Native),
            ("--probe", Mode::Probe),
            ("--help", Mode::Help),
        ] {
            assert_eq!(read(arguments), Ok(Options { mode, port: 8137, client: None }), "{arguments}");
        }
        assert_eq!(
            read("--port 9000 --client a/dist --serve"),
            Ok(Options { mode: Mode::Serve, port: 9000, client: Some("a/dist".into()) })
        );
    }

    #[test]
    fn mistakes_are_refused() {
        for arguments in [
            "--serve",
            "--serve --client",
            "--serve --client dist --port",
            "--serve --client dist --port 0",
            "--serve --client dist --port 70000",
            "--serve --client dist --probe",
            "--port 9000",
            "--self-test --client dist",
            "--listen 0.0.0.0",
            "dist",
        ] {
            assert!(read(arguments).is_err(), "{arguments}");
        }
    }
}
