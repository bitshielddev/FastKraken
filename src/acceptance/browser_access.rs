use super::{Replay, Result, init, record};
use crate::{
    browser_access::{self, Action as Access, DOUBLE_PRESS, Failure, State},
    cli, commands, handoff, notice,
    preferences::{self, Section},
    serve, settings,
    view::{Action, Tone},
};
use fk_remote_host::protocol::{host_proof, page_proof};
use gpui::{AppContext, ClipboardItem};
use std::{
    fs,
    io::{ErrorKind, Read, Write},
    net::{Ipv4Addr, Shutdown, TcpListener, TcpStream},
    path::Path,
    process::Command,
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

const PATIENCE: Duration = Duration::from_secs(20);
const HELLO: &str = r#"{"type":"hello","width":1280,"height":800,"scale":1,"mac":true,"touch":false}"#;
const LEFT: &str = r#"echo '{"type":"ready","url":"http://127.0.0.1:'$1'/?token=secret"}'; echo 'The page was lost.' >&2; exit 3"#;

fn free_port() -> Result<u16> {
    Ok(TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?.local_addr()?.port())
}

fn token(address: &str) -> Result<&str> {
    let found = address.split_once("/?token=").map(|(_, token)| token);
    Ok(found.filter(|token| token.len() == 64 && token.bytes().all(|byte| byte.is_ascii_hexdigit())).ok_or("The address has another form")?)
}

fn link(port: u16) -> Result<TcpStream> {
    let link = TcpStream::connect((Ipv4Addr::LOCALHOST, port))?;
    link.set_read_timeout(Some(PATIENCE))?;
    Ok(link)
}

fn ask(port: u16, request: &str) -> Result<String> {
    let mut link = link(port)?;
    write!(link, "{request} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: http://127.0.0.1:{port}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")?;
    let mut answer = String::new();
    link.read_to_string(&mut answer)?;
    Ok(answer)
}

struct Visitor {
    link: TcpStream,
    heard: JoinHandle<Vec<u8>>,
}

impl Visitor {
    fn admitted(port: u16, token: &str) -> Result<(TcpStream, String)> {
        let number = "5".repeat(64);
        let answer = ask(port, &format!("POST /challenge?page={number}"))?;
        let body: serde_json::Value = serde_json::from_str(answer.split_once("\r\n\r\n").ok_or("An answer without a body")?.1)?;
        let (Some(nonce), Some(proof)) = (body["nonce"].as_str(), body["proof"].as_str()) else {
            return Err("The challenge has another form".into());
        };
        let knows = proof == host_proof(token, &number, nonce);
        let mut link = link(port)?;
        write!(
            link,
            "GET /ws?nonce={nonce}&proof={} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: http://127.0.0.1:{port}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Key: MDEyMzQ1Njc4OWFiY2RlZg==\r\n\r\n",
            page_proof(token, "/ws", nonce)
        )?;
        let (mut head, mut byte) = (Vec::new(), [0]);
        while !head.ends_with(b"\r\n\r\n") {
            link.read_exact(&mut byte)?;
            head.push(byte[0]);
        }
        let status = String::from_utf8(head)?.split(' ').nth(1).unwrap_or_default().to_owned();
        Ok((link, if knows { status } else { format!("{status}, and the server does not know the token") }))
    }

    fn connect(port: u16, token: &str) -> Result<Self> {
        let (mut link, status) = Self::admitted(port, token)?;
        if status != "101" {
            return Err(format!("The page was answered with {status}").into());
        }
        let mask = [1, 2, 3, 4];
        let mut frame = vec![0x81, 0x80 | HELLO.len() as u8];
        frame.extend(mask);
        frame.extend(HELLO.bytes().zip(mask.into_iter().cycle()).map(|(byte, mask)| byte ^ mask));
        link.write_all(&frame)?;
        let mut reading = link.try_clone()?;
        let heard = thread::spawn(move || {
            let (mut heard, mut part) = (Vec::new(), [0; 65536]);
            while let Ok(count @ 1..) = reading.read(&mut part) {
                heard.extend_from_slice(&part[..count]);
            }
            heard
        });
        Ok(Self { link, heard })
    }

    fn close(self) -> Result<String> {
        self.link.shutdown(Shutdown::Both).ok();
        let heard = self.heard.join().map_err(|_| "The page's reader failed")?;
        Ok(String::from_utf8_lossy(&heard).into_owned())
    }

    fn farewell(self) -> Result<String> {
        let heard = self.heard.join().map_err(|_| "The page's reader failed")?;
        Ok(String::from_utf8_lossy(&heard).into_owned())
    }
}

fn server(program: &Path, port: u16) -> Command {
    let mut command = Command::new(program);
    command.args([serve::FLAG, serve::FROM_APP]).env(serve::PORT, port.to_string());
    command
}

fn act(action: Access) -> Action {
    Action::BrowserAccess(action)
}

impl Replay<'_> {
    fn access(&mut self) -> State {
        self.cx.update(|cx| browser_access::state(cx))
    }

    fn address(&mut self) -> Option<String> {
        self.cx.update(|cx| browser_access::address(cx).map(|address| address.reveal().to_owned()))
    }

    async fn access_is(&mut self, what: &str, wanted: impl Fn(&State) -> bool) -> Result<()> {
        let start = Instant::now();
        loop {
            self.cx.update_window(self.tab.into(), |_, window, cx| window.draw(cx).clear(cx))?;
            let state = self.access();
            if wanted(&state) {
                return Ok(());
            }
            if start.elapsed() > PATIENCE {
                return Err(format!("Waited for {what}, but browser access is {state:?}").into());
            }
            self.cx.background_executor().timer(Duration::from_millis(12)).await;
        }
    }

    async fn access_on(&mut self, port: u16, attended: bool) -> Result<()> {
        self.access_is(&format!("the port {port}, attended: {attended}"), |state| *state == State::On { port, attended }).await?;
        let sign = self.cx.update(|cx| browser_access::sign(cx));
        if sign != Some(attended) {
            return Err(format!("The toolbar's sign is {sign:?}, attended: {attended}").into());
        }
        Ok(())
    }

    fn stand_in(&mut self, command: impl Fn(u16) -> Command + 'static) {
        self.cx.update(|cx| browser_access::stand_in(command, cx));
    }

    fn use_port(&mut self, port: Option<u16>) {
        self.cx.update(|cx| settings::Settings::update(cx, |settings| settings.browser_port = port));
    }

    fn offered_commands(&mut self) -> Result<Vec<&'static str>> {
        Ok(self.tab.read_with(self.cx, |tab, cx| {
            let ours = commands::menu(&tab.ui, &commands::Target::Repo, cx).into_iter().map(|entry| entry.id);
            ours.filter(|id| id.contains("browser")).filter(|id| id.starts_with("app.")).collect()
        })?)
    }

    fn at_control(&mut self) -> Result<bool> {
        Ok(self.tab.update(self.cx, |tab, window, _| tab.ui.preferences.browser.at_control(window))?)
    }

    async fn to_control(&mut self) -> Result<()> {
        for _ in 0..40 {
            if self.at_control()? {
                return Ok(());
            }
            self.key("tab")?;
        }
        Err("Tab does not reach the button that starts and stops".into())
    }

    async fn press_apart(&mut self, action: Action) -> Result<()> {
        self.cx.background_executor().timer(DOUBLE_PRESS).await;
        self.action(action)
    }

    fn page_open(&mut self) -> Result<bool> {
        Ok(self.tab.read_with(self.cx, |tab, _| tab.ui.preferences.open() && tab.ui.preferences.section() == Section::Browser)?)
    }

    fn end_notice(&mut self) -> Result<Option<u64>> {
        Ok(self.tab.read_with(self.cx, |tab, _| {
            let told = tab.ui.notices.items().iter().find(|notice| notice.title == "Browser access stopped");
            told.map(|notice| notice.id)
        })?)
    }

    async fn lost(&mut self) -> Result<u64> {
        self.stand_in(|port| {
            let mut command = Command::new("/bin/sh");
            command.args(["-c", LEFT, "sh", &port.to_string()]);
            command
        });
        self.press_apart(act(Access::Start)).await?;
        self.access_is("the end of the server", |state| matches!(state, State::Ended(_))).await?;
        self.action(Action::Preferences(preferences::Action::Close))?;
        self.until("the notice about the end", |tab| {
            tab.ui.notices.items().iter().any(|notice| {
                notice.title == "Browser access stopped"
                    && notice.tone == Tone::Error
                    && notice.output.as_deref() == Some("The page was lost.")
                    && notice.actions.iter().map(|(label, _)| label.as_ref()).eq(["Start again"])
            })
        })
        .await?;
        let program = cli::executable()?;
        self.stand_in(move |port| server(&program, port));
        Ok(self.end_notice()?.ok_or("The notice about the end went by itself")?)
    }

    pub(super) async fn browser(&mut self, dir: &Path) -> Result<()> {
        self.start("BRW01");
        let root = init(dir, "Harbour")?;
        record(&root, "README.md", "# Harbour\n", "Start Harbour")?;
        self.open(&root)?;
        self.until("Harbour open", |tab| tab.ui.repo == "Harbour").await?;
        let offered = self.offered_commands()?;
        if offered != ["app.browser"] || self.access() != State::Off || self.cx.update(|cx| browser_access::sign(cx)).is_some() {
            return Err(format!("Before anything was started: {offered:?}, {:?}", self.access()).into());
        }
        let rows = self.palette_choose("ssh", |row| row.id == "app.browser").await?;
        if !rows.iter().any(|row| row.title == "Browser access…") {
            return Err("The palette does not find Browser access by the word ssh".into());
        }
        if !self.page_open()? || self.access() != State::Off {
            return Err("The command did not just open the page".into());
        }
        self.key("up")?;
        self.key("down")?;
        if !self.page_open()? {
            return Err("The arrow keys do not reach the page".into());
        }
        self.pass();

        self.start("BRW02");
        let port = free_port()?;
        self.use_port(Some(port));
        self.to_control().await?;
        self.key("enter")?;
        self.key("enter")?;
        if self.access() != State::Starting {
            return Err(format!("After Enter twice on Start browser access is {:?}", self.access()).into());
        }
        self.action(act(Access::Start))?;
        self.access_on(port, false).await?;
        let address = self.address().ok_or("No address while browser access is on")?;
        self.action(act(Access::Start))?;
        if self.address().as_ref() != Some(&address) || !address.starts_with(&format!("http://127.0.0.1:{port}/?token=")) {
            return Err("Starting twice changed the address".into());
        }
        if !self.at_control()? {
            return Err("The focus was lost when Start became Stop".into());
        }
        let page = ask(port, "GET /")?;
        if !page.starts_with("HTTP/1.1 200") || !page.contains("<html") {
            return Err(format!("The server answered {:?}", page.lines().next()).into());
        }
        let offered = self.offered_commands()?;
        if offered != ["app.browser", "app.stop-browser", "app.copy-browser-address"] {
            return Err(format!("While browser access is on, the commands are {offered:?}").into());
        }
        self.pass();

        self.start("BRW03");
        let visitor = Visitor::connect(port, token(&address)?)?;
        self.access_on(port, true).await?;
        visitor.close()?;
        self.access_on(port, false).await?;
        self.pass();

        self.start("BRW04");
        let saved = self.cx.update(|cx| cx.read_from_clipboard());
        let copy = self.action(act(Access::Copy));
        let copied = self.cx.update(|cx| cx.read_from_clipboard().and_then(|item| item.text()));
        self.cx.update(|cx| cx.write_to_clipboard(saved.unwrap_or_else(|| ClipboardItem::new_string(String::new()))));
        copy?;
        if copied.as_ref() != Some(&address) {
            return Err("Copy address did not copy the address".into());
        }
        let told = self.tab.read_with(self.cx, |tab, _| tab.ui.notices.text())?;
        if told != "Copied the address — Treat it like a password." {
            return Err(format!("After the copy the notice was {told:?}").into());
        }
        self.action(act(Access::Open))?;
        if handoff::opened().last() != Some(&address) {
            return Err("Open in browser did not open the address".into());
        }
        self.action(act(Access::ToggleCode))?;
        self.until("the QR code", |tab| tab.ui.preferences.browser.shows_code()).await?;
        self.action(Action::Preferences(preferences::Action::Show(Section::Shortcuts)))?;
        self.action(Action::Preferences(preferences::Action::Show(Section::Browser)))?;
        if self.tab.read_with(self.cx, |tab, _| tab.ui.preferences.browser.shows_code())? {
            return Err("The QR code was still shown after the page had been left".into());
        }
        self.cx.update(|cx| settings::flush(cx));
        let secret = token(&address)?.to_owned();
        for folder in [dir.join("state"), dir.to_owned()] {
            for entry in fs::read_dir(folder)?.flatten().filter(|entry| entry.path().is_file()) {
                if fs::read(entry.path())?.windows(secret.len()).any(|part| part == secret.as_bytes()) {
                    return Err(format!("The token is in {:?}", entry.file_name()).into());
                }
            }
        }
        self.pass();

        self.start("BRW05");
        let visitor = Visitor::connect(port, &secret)?;
        self.access_on(port, true).await?;
        let rows = self.palette_choose("stop browser", |row| row.id == "app.stop-browser").await?;
        if !rows.iter().any(|row| row.id == "app.stop-browser") || !self.page_open()? {
            return Err("Stopping from the palette is not offered or leaves the page".into());
        }
        self.press_apart(act(Access::Stop)).await?;
        self.access_is("off", |state| *state == State::Off).await?;
        let farewell = visitor.farewell()?;
        if !farewell.contains("Browser access was stopped on the Mac.") {
            return Err("The page was not told that browser access was stopped".into());
        }
        let refused = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).err().map(|error| error.kind());
        let offered = self.offered_commands()?;
        let sign = self.cx.update(|cx| browser_access::sign(cx));
        self.action(act(Access::Start))?;
        if self.access() != State::Off {
            return Err("The second press of a double press on Stop started browser access again".into());
        }
        if refused != Some(ErrorKind::ConnectionRefused) || offered != ["app.browser"] || sign.is_some() || self.address().is_some() {
            return Err(format!("After Stop: {refused:?}, {offered:?}, {sign:?}").into());
        }
        self.pass();

        self.start("BRW06");
        self.press_apart(act(Access::Start)).await?;
        self.access_on(port, false).await?;
        let renewed = self.address().ok_or("No address after the second start")?;
        let (_, old) = Visitor::admitted(port, &secret)?;
        if renewed == address || !old.starts_with("401") {
            return Err(format!("The old address was answered with {old}").into());
        }
        let second = Visitor::connect(port, token(&renewed)?)?;
        self.access_on(port, true).await?;
        second.close()?;
        self.access_on(port, false).await?;
        self.press_apart(Action::Run("app.stop-browser")).await?;
        self.access_is("off", |state| *state == State::Off).await?;
        if !self.page_open()? {
            return Err("The command that stops browser access closed Preferences".into());
        }
        self.pass();

        self.start("BRW07");
        let held = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        let taken = held.local_addr()?.port();
        self.use_port(Some(taken));
        self.press_apart(act(Access::Start)).await?;
        self.access_is("the taken port", |state| matches!(state, State::Failed(Failure::PortTaken { port, .. }) if *port == taken)).await?;
        let State::Failed(Failure::PortTaken { free: Some(free), .. }) = self.access() else {
            return Err("No other port was offered".into());
        };
        let kept = self.cx.update(|cx| settings::settings(cx).browser_port);
        if kept != Some(taken) || free == taken {
            return Err(format!("The port was changed silently to {kept:?}").into());
        }
        self.to_control().await?;
        self.key("shift-tab")?;
        if self.at_control()? {
            return Err("Shift-Tab does not reach the button for another port".into());
        }
        self.key("enter")?;
        self.access_on(free, false).await?;
        if !self.at_control()? {
            return Err("The focus was lost after another port had been chosen".into());
        }
        if self.cx.update(|cx| settings::settings(cx).browser_port) != Some(free) {
            return Err("The chosen port was not kept".into());
        }
        self.press_apart(act(Access::Stop)).await?;
        self.access_is("off", |state| *state == State::Off).await?;
        self.use_port(Some(taken));
        self.press_apart(act(Access::Start)).await?;
        self.access_is("the port still taken", |state| matches!(state, State::Failed(Failure::PortTaken { .. }))).await?;
        drop(held);
        self.press_apart(act(Access::Start)).await?;
        self.access_on(taken, false).await?;
        self.press_apart(act(Access::Stop)).await?;
        self.access_is("off", |state| *state == State::Off).await?;
        self.pass();

        self.start("BRW08");
        self.use_port(Some(port));
        let empty = dir.join("without-a-page");
        fs::create_dir(&empty)?;
        let program = cli::executable()?;
        self.stand_in(move |port| {
            let mut command = server(&program, port);
            command.env(serve::CLIENT, &empty);
            command
        });
        self.press_apart(act(Access::Start)).await?;
        self.access_is("the missing page", |state| *state == State::Failed(Failure::PageMissing)).await?;
        self.pass();

        self.start("BRW09");
        self.lost().await?;
        self.press_apart(act(Access::Start)).await?;
        self.access_on(port, false).await?;
        if self.end_notice()?.is_some() || !self.page_open()? {
            return Err("Starting again left the notice about the end or did not open the page".into());
        }
        self.press_apart(act(Access::Stop)).await?;
        self.access_is("off", |state| *state == State::Off).await?;
        let notice = self.lost().await?;
        self.press_apart(Action::Notice(notice::Action::Take(notice, 0))).await?;
        self.access_on(port, false).await?;
        if self.end_notice()?.is_some() || !self.page_open()? {
            return Err("Start again in the notice left it or did not open the page".into());
        }
        self.pass();

        self.start("BRW10");
        let address = self.address().ok_or("No address before the end")?;
        let visitor = Visitor::connect(port, token(&address)?)?;
        self.access_on(port, true).await?;
        self.cx.update(browser_access::let_go);
        if !visitor.farewell()?.contains("Browser access was stopped on the Mac.") {
            return Err("The page was not told that the application goes".into());
        }
        let end = Instant::now() + PATIENCE;
        while TcpStream::connect((Ipv4Addr::LOCALHOST, port)).is_ok() {
            if Instant::now() > end {
                return Err("The server stayed after the application had let go".into());
            }
            self.cx.background_executor().timer(Duration::from_millis(20)).await;
        }
        self.pass();
        Ok(())
    }
}
