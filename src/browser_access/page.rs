use super::{Address, Failure, State, address, pose, start, state, stop};
use crate::{
    Tab,
    commands::{Availability, Bar, Command, Group, Target},
    handoff, kit,
    notice::Notice,
    preferences::{self, Section, group, setting},
    settings::{self, Settings},
    tabs,
    theme::{px, *},
    view::{self, Desk, Tone, Ui},
};
use fk_remote_host::{qr::dark_squares, server::DEFAULT_PORT};
use gpui::{
    App, Bounds, Context, Div, FocusHandle, Pixels, Role, SharedString, Subscription, Window, canvas, div, fill, point, prelude::*, rgb, size,
};
use std::{
    ops::Range,
    process::{Command as Program, Stdio},
    rc::Rc,
    time::{Duration, Instant},
};

const ABOUT: &str = "Use FastKraken in Chrome, on this Mac or on another device. Your repositories stay on this Mac. The browser shows its own tabs, starting from the ones open on the Mac, and shares repositories and preferences.";
const FAILED: &str = "Browser access could not start";
const ENDED: &str = "Browser access stopped";
const NOBODY: &str = "No browser is connected.";
const SOMEBODY: &str = "A browser is connected.";
const TUNNEL: &str = "ssh -N -o ServerAliveInterval=15 -o ExitOnForwardFailure=yes";
const ANY_MAC: &str = "you@your-mac.local";
const ROOM: f32 = 1000.;
pub(crate) const DOUBLE_PRESS: Duration = Duration::from_millis(600);
const SQUARE: f32 = 4.;
const BORDER: usize = 4;

const COMMANDS: &[Command] = &[
    Command::new(
        "app.browser",
        Group::Settings,
        |_, _| "Browser access…".into(),
        |_, target, _| offered(*target == Target::Repo),
        |_, _| Some(view::Action::Preferences(preferences::Action::Open(Some(Section::Browser)))),
    )
    .icon("globe")
    .words(&["web", "chrome", "phone", "android", "remote", "ssh", "tunnel", "localhost", "server", "qr"])
    .bar(Bar::App),
    Command::new(
        "app.stop-browser",
        Group::Settings,
        |_, _| "Stop browser access".into(),
        |_, target, cx| offered(*target == Target::Repo && matches!(state(cx), State::Starting | State::On { .. })),
        |_, _| Some(view::Action::BrowserAccess(Action::Stop)),
    )
    .icon("globe")
    .words(&["web", "chrome", "server"]),
    Command::new(
        "app.copy-browser-address",
        Group::Settings,
        |_, _| "Copy the browser address".into(),
        |_, target, cx| offered(*target == Target::Repo && address(cx).is_some()),
        |_, _| Some(view::Action::BrowserAccess(Action::Copy)),
    )
    .icon("copy")
    .words(&["web", "chrome", "url", "localhost"]),
];

pub(crate) fn commands() -> &'static [Command] {
    if settings::serving() { &[] } else { COMMANDS }
}

fn offered(fits: bool) -> Availability {
    if fits { Availability::Enabled } else { Availability::Hidden }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Action {
    Start,
    StartAt(u16),
    Stop,
    Open,
    Copy,
    ToggleCode,
}

type Squares = Rc<Vec<Vec<bool>>>;

pub(crate) struct Page {
    control: FocusHandle,
    code: Option<Squares>,
    destination: Option<String>,
    pressed: Option<(bool, Instant)>,
    _heard: Subscription,
}

impl Page {
    pub(crate) fn new(cx: &mut Context<Tab>) -> Self {
        let heard = cx.observe_global::<super::BrowserAccess>(|tab, cx| {
            let state = state(cx);
            if !matches!(state, State::On { .. }) {
                tab.ui.preferences.browser.close();
            }
            if !matches!(state, State::Ended(_)) {
                let told = tab.ui.notices.items().iter().find(|notice| notice.title == ENDED).map(|notice| notice.id);
                if let Some(id) = told {
                    tab.ui.notices.remove(id);
                }
            }
            cx.notify();
        });
        Self { control: cx.focus_handle().tab_stop(true), code: None, destination: None, pressed: None, _heard: heard }
    }

    pub(crate) fn close(&mut self) {
        self.code = None;
    }

    pub(crate) fn shows_code(&self) -> bool {
        self.code.is_some()
    }

    pub(crate) fn at_control(&self, window: &Window) -> bool {
        self.control.is_focused(window)
    }
}

fn doubled(pressed: &mut Option<(bool, Instant)>, start: bool, now: Instant) -> bool {
    let doubled = pressed.is_some_and(|(before, at)| before != start && now.duration_since(at) < DOUBLE_PRESS);
    *pressed = Some((start != doubled, now));
    doubled
}

pub(crate) fn dispatch(tab: &mut Tab, action: Action, window: &mut Window, cx: &mut Context<Tab>) {
    let start_or_stop = match action {
        Action::Start | Action::StartAt(_) => Some(true),
        Action::Stop => Some(false),
        _ => None,
    };
    let page = &mut tab.ui.preferences.browser;
    if start_or_stop.is_some_and(|start| doubled(&mut page.pressed, start, Instant::now())) {
        return;
    }
    match action {
        Action::Start | Action::StartAt(_) => {
            if let Action::StartAt(port) = action {
                Settings::update(cx, |settings| settings.browser_port = Some(port));
                window.focus(&tab.ui.preferences.browser.control, cx);
            }
            let page = &tab.ui.preferences;
            if !page.open() || page.section() != Section::Browser {
                preferences::dispatch(tab, preferences::Action::Open(Some(Section::Browser)), window, cx);
            }
            start(port(cx), cx);
        }
        Action::Stop => stop(cx),
        Action::Open => {
            if let Some(address) = address(cx).cloned() {
                handoff::open_url(cx, address.reveal());
            }
        }
        Action::Copy => {
            if let Some(address) = address(cx).cloned() {
                view::copy(address.reveal().to_owned(), cx);
                tab.ui.notices.show(Notice::new(Tone::Info, "Copied the address", "Treat it like a password."));
            }
        }
        Action::ToggleCode if tab.ui.preferences.browser.shows_code() => tab.ui.preferences.browser.close(),
        Action::ToggleCode => show_code(tab, cx),
    }
    cx.notify();
}

fn show_code(tab: &mut Tab, cx: &App) {
    let page = &mut tab.ui.preferences;
    page.browser.code = address(cx).and_then(|address| dark_squares(address.reveal())).map(Rc::new);
    page.scroll_to_end();
}

pub(crate) fn pretend(tab: &mut Tab, what: &str, cx: &mut Context<Tab>) {
    let port = DEFAULT_PORT;
    let state = match what {
        "starting" => State::Starting,
        "on" | "code" => State::On { port, attended: false },
        "connected" => State::On { port, attended: true },
        "stopping" => State::Stopping,
        "taken" => State::Failed(Failure::PortTaken { port, free: Some(port + 1) }),
        "missing" => State::Failed(Failure::PageMissing),
        "failed" => State::Failed(Failure::Other("The server ended (exit status: 1).\nThe settings folder cannot be read: Permission denied (os error 13)".to_owned())),
        "ended" => State::Ended("The server ended (signal: 9 (SIGKILL)).".to_owned()),
        _ => State::Off,
    };
    let address = matches!(state, State::On { .. })
        .then(|| Address::new(format!("http://127.0.0.1:{port}/?token={}", "0123456789abcdef".repeat(4))));
    tab.ui.preferences.browser.destination = Some("lena@lenas-mac.local".to_owned());
    if let State::Ended(reason) = &state {
        tell(reason, cx);
    }
    pose(state, address, cx);
    if what == "code" {
        show_code(tab, cx);
    }
}

pub(super) fn tell(reason: &str, cx: &mut App) {
    let (detail, words) = reason.split_once('\n').unwrap_or((reason, ""));
    let mut notice = Notice::new(Tone::Error, ENDED, detail).sticky().offer("Start again", act(Action::Start));
    notice.output = (!words.is_empty()).then(|| words.to_owned());
    tabs::ask(cx, tabs::Request::Tell(notice));
}

pub(crate) fn shown(tab: &mut Tab, cx: &mut Context<Tab>) {
    if tab.ui.preferences.browser.destination.is_some() {
        return;
    }
    Tab::work(cx, this_mac, |tab, found, cx| {
        let page = &mut tab.ui.preferences.browser;
        page.destination = page.destination.take().or(found);
        cx.notify();
    });
}

fn this_mac() -> Option<String> {
    let said = |program: &str, args: &[&str]| {
        let output = Program::new(program).args(args).stdin(Stdio::null()).stderr(Stdio::null()).output().ok()?;
        String::from_utf8(output.stdout).ok()
    };
    destination(&said("/usr/bin/id", &["-un"])?, &said("/usr/sbin/scutil", &["--get", "LocalHostName"])?)
}

fn destination(user: &str, name: &str) -> Option<String> {
    let (user, name) = (user.trim(), name.trim());
    let plain = |word: &str| !word.is_empty() && !word.starts_with('-') && word.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte));
    (plain(user) && plain(name)).then(|| format!("{user}@{name}.local"))
}

fn port(cx: &App) -> u16 {
    settings::peek(cx, |settings| settings.browser_port).unwrap_or(DEFAULT_PORT)
}

fn tunnel(port: u16, destination: Option<&str>) -> [String; 2] {
    [TUNNEL.to_owned(), format!("-L {port}:127.0.0.1:{port} {}", destination.unwrap_or(ANY_MAC))]
}

fn act(action: Action) -> view::Action {
    view::Action::BrowserAccess(action)
}

#[derive(Debug, PartialEq, Eq)]
struct Status {
    title: String,
    help: String,
    offers: Vec<(String, Action)>,
}

fn status(state: &State) -> Status {
    let said = |title: &str, help: &str, offers: &[(&str, Action)]| Status {
        title: title.to_owned(),
        help: help.to_owned(),
        offers: offers.iter().map(|(label, action)| ((*label).to_owned(), *action)).collect(),
    };
    match state {
        State::Off => said(
            "Browser access is off",
            "Only this Mac can reach the address. It stays on until you stop it or quit FastKraken.",
            &[("Start", Action::Start)],
        ),
        State::Starting => said("Starting…", "", &[("Stop", Action::Stop)]),
        State::On { attended, .. } => {
            said("Browser access is on", if *attended { SOMEBODY } else { NOBODY }, &[("Stop", Action::Stop)])
        }
        State::Stopping => said("Stopping…", "Finishing what the browser started.", &[]),
        State::Failed(Failure::PortTaken { port, free }) => {
            let mut status = said("", "Another program, or another FastKraken, has it.", &[("Try again", Action::Start)]);
            status.title = format!("Port {port} is in use");
            if let Some(free) = *free {
                status.offers.insert(0, (format!("Use port {free}"), Action::StartAt(free)));
            }
            status
        }
        State::Failed(Failure::PageMissing) => {
            said(FAILED, "This copy of FastKraken lacks the files for the browser. Download FastKraken again.", &[])
        }
        State::Failed(Failure::Other(reason)) => said(FAILED, reason, &[("Try again", Action::Start)]),
        State::Ended(reason) => said(ENDED, reason, &[("Start again", Action::Start)]),
    }
}

fn status_row<T: Desk>(state: &State, page: &Page, cx: &Context<T>) -> Div {
    let Status { title, help, offers } = status(state);
    let waiting = matches!(state, State::Starting | State::Stopping);
    let last = offers.len().checked_sub(1);
    let mut controls = div().flex().items_center().gap_2().when(waiting, |d| d.child(kit::spinner("browser-waiting")));
    if *state == State::Stopping {
        controls = controls.track_focus(&page.control);
    }
    for (index, (label, action)) in offers.into_iter().enumerate() {
        controls = controls.child(if Some(index) == last {
            let button = kit::btn("browser-control", label);
            let button = if *state == State::Off { button.primary() } else { button };
            button.tracked(&page.control, act(action), cx)
        } else {
            kit::btn("browser-other-port", label).on(act(action), cx)
        });
    }
    setting(title, (!help.is_empty()).then(|| help.into()), controls)
}

fn words(text: impl Into<SharedString>) -> Div {
    div().text_size(px(TEXT_BASE)).line_height(px(19.)).text_color(rgb(palette().text_2)).child(text.into())
}

fn step(number: &'static str, content: impl IntoElement) -> Div {
    div()
        .py(px(6.))
        .flex()
        .items_start()
        .gap_2()
        .child(words(number).w(px(14.)).flex_shrink_0().text_color(rgb(palette().text_3)))
        .child(div().flex_1().min_w_0().child(content))
}

pub(crate) fn preferences<T: Desk>(ui: &Ui, cx: &Context<T>) -> Div {
    let page = &ui.preferences.browser;
    let state = state(cx);
    let content = div().flex().flex_col().child(words(ABOUT).pb_2()).child(status_row(&state, page, cx));
    let State::On { port, .. } = state else { return content };
    let command = tunnel(port, page.destination.as_deref());
    let whole = view::Action::CopyText { text: command.join(" "), what: "the command" };
    let buttons = div()
        .flex()
        .gap_2()
        .child(kit::btn("browser-open", "Open in browser").small().on(act(Action::Open), cx))
        .child(kit::btn("browser-copy", "Copy address").small().on(act(Action::Copy), cx));
    content
        .child(group("ADDRESS"))
        .child(
            setting(
                format!("http://127.0.0.1:{port}/?token=•••"),
                Some("Whoever has this address can use FastKraken as you. It changes each time you start.".into()),
                buttons,
            )
            .id("browser-address")
            .role(Role::Group)
            .aria_label("Address, secret part hidden"),
        )
        .child(group("ON ANOTHER DEVICE"))
        .child(step("1", words("On this Mac, turn on Remote Login in System Settings > General > Sharing.")))
        .child(step(
            "2",
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(words("On the other device, run this and leave it running. On Android, Termux can do it."))
                .child(
                    div()
                        .px_3()
                        .py_2()
                        .flex()
                        .items_center()
                        .gap_3()
                        .rounded(px(RADIUS))
                        .border_1()
                        .border_color(rgb(palette().line))
                        .bg(rgb(palette().well))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .font_family(MONO)
                                .text_size(px(11.5))
                                .line_height(px(17.))
                                .text_color(rgb(palette().text))
                                .children(command),
                        )
                        .child(kit::btn("browser-copy-command", "Copy").small().on(whole, cx)),
                ),
        ))
        .child(
            step(
                "3",
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(words("Open the address there in Chrome, or scan it.").flex_1().min_w_0())
                    .child(
                        kit::btn("browser-code", if page.shows_code() { "Hide QR code" } else { "Show QR code" })
                            .small()
                            .on(act(Action::ToggleCode), cx),
                    ),
            )
            .items_center(),
        )
        .when_some(page.code.clone(), |d, squares| {
            d.child(
                div()
                    .pl(px(22.))
                    .pb_2()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .id("browser-code-picture")
                            .role(Role::Image)
                            .aria_label("QR code with the address for the browser")
                            .flex()
                            .child(picture(squares)),
                    )
                    .child(kit::muted("Works only while the command above is running on that device.")),
            )
        })
        .child(div().pt_2().child(kit::muted("A sleeping Mac cuts the connection.")))
}

fn runs(row: &[bool]) -> Vec<Range<usize>> {
    let mut runs: Vec<Range<usize>> = Vec::new();
    for at in row.iter().enumerate().filter_map(|(at, dark)| dark.then_some(at)) {
        match runs.last_mut() {
            Some(run) if run.end == at => run.end += 1,
            _ => runs.push(at..at + 1),
        }
    }
    runs
}

fn picture(rows: Squares) -> impl IntoElement {
    let side = rows.len() + 2 * BORDER;
    canvas(
        |_, _, _| (),
        move |bounds: Bounds<Pixels>, _, window, _| {
            let scale = window.scale_factor();
            let square = gpui::px((f32::from(bounds.size.width) * scale / side as f32).floor() / scale);
            let paper = square * side as f32;
            window.paint_quad(fill(Bounds::new(bounds.origin, size(paper, paper)), gpui::white()));
            for (down, row) in rows.iter().enumerate() {
                for run in runs(row) {
                    let corner = bounds.origin + point(square * (BORDER + run.start) as f32, square * (BORDER + down) as f32);
                    window.paint_quad(fill(Bounds::new(corner, size(square * run.len() as f32, square)), gpui::black()));
                }
            }
        },
    )
    .size(px(side as f32 * SQUARE))
    .flex_shrink_0()
}

pub(crate) fn sign(cx: &App) -> Option<bool> {
    match state(cx) {
        State::On { attended, .. } => Some(attended),
        _ => None,
    }
}

pub(crate) fn toolbar<T: Desk>(bar: Div, window: &Window, cx: &Context<T>) -> Div {
    let Some(attended) = sign(cx) else { return bar };
    let narrow = unzoomed(window.viewport_size().width) < ROOM;
    let bare = narrow || settings::peek(cx, |settings| settings.toolbar == crate::appearance::Toolbar::Icons);
    let (told, label) = if attended {
        (SOMEBODY, "Browser access is on, a browser is connected")
    } else {
        (NOBODY, "Browser access is on, no browser connected")
    };
    let button = kit::btn("browser-access", "Browser")
        .icon("globe")
        .lit(attended)
        .tip(format!("Browser access is on. {told}"))
        .bare(bare)
        .on(view::Action::Preferences(preferences::Action::Open(Some(Section::Browser))), cx)
        .when(narrow, |button| button.px(px(5.)))
        .role(Role::Button)
        .aria_label(label);
    let place = view::held(button).h_full().flex().items_center().pr(px(10.));
    div()
        .h(px(TOOLBAR))
        .flex_shrink_0()
        .flex()
        .child(bar.flex_1().min_w_0().pr(px(6.)))
        .child(place.bg(rgb(palette().panel)).border_b_1().border_color(rgb(palette().line)))
}

#[cfg(test)]
mod tests {
    use super::*;

    const PORT: u16 = 8150;

    fn labels(state: State) -> Vec<String> {
        status(&state).offers.into_iter().map(|(label, _)| label).collect()
    }

    #[test]
    fn each_state_has_its_words_and_its_buttons() {
        assert_eq!(status(&State::Off).title, "Browser access is off");
        assert_eq!(labels(State::Off), ["Start"]);
        assert_eq!(labels(State::Starting), ["Stop"]);
        for (attended, help) in [(false, "No browser is connected."), (true, "A browser is connected.")] {
            let on = status(&State::On { port: PORT, attended });
            assert_eq!((on.title.as_str(), on.help.as_str()), ("Browser access is on", help));
            assert_eq!(on.offers, [("Stop".to_owned(), Action::Stop)]);
        }
        assert!(labels(State::Stopping).is_empty());
        assert!(labels(State::Failed(Failure::PageMissing)).is_empty());
        let failed = status(&State::Failed(Failure::Other("because".to_owned())));
        assert_eq!((failed.title.as_str(), failed.help.as_str()), ("Browser access could not start", "because"));
        assert_eq!(failed.offers, [("Try again".to_owned(), Action::Start)]);
        assert_eq!(labels(State::Ended("because".to_owned())), ["Start again"]);
    }

    #[test]
    fn a_taken_port_is_named_and_another_one_is_only_offered() {
        let taken = |free| status(&State::Failed(Failure::PortTaken { port: PORT, free }));
        assert_eq!(taken(None).title, "Port 8150 is in use");
        assert_eq!(taken(None).offers, [("Try again".to_owned(), Action::Start)]);
        assert_eq!(
            taken(Some(8152)).offers,
            [("Use port 8152".to_owned(), Action::StartAt(8152)), ("Try again".to_owned(), Action::Start)]
        );
    }

    #[test]
    fn the_second_press_of_a_double_press_does_not_undo_the_first() {
        let began = Instant::now();
        let mut pressed = None;
        let mut meant = |start, after| !doubled(&mut pressed, start, began + Duration::from_millis(after));
        assert!(meant(true, 0));
        assert!(meant(true, 100), "the same again changes nothing and is let through");
        assert!(!meant(false, 350));
        assert!(!meant(false, 900), "a row of presses is one");
        assert!(meant(false, 1500));
        assert!(!meant(true, 1700));
        assert!(meant(true, 2300));
    }

    #[test]
    fn the_command_names_this_mac_or_says_what_to_fill_in() {
        assert_eq!(destination("lena\n", "Lenas-Mac\n").as_deref(), Some("lena@Lenas-Mac.local"));
        for (user, name) in [("", "Lenas-Mac"), ("lena", "\n"), ("a b", "Lenas-Mac"), ("lena;ls", "Lenas-Mac"), ("-lena", "Lenas-Mac")] {
            assert_eq!(destination(user, name), None, "{user:?} {name:?}");
        }
        assert_eq!(
            tunnel(PORT, Some("lena@Lenas-Mac.local")).join(" "),
            "ssh -N -o ServerAliveInterval=15 -o ExitOnForwardFailure=yes -L 8150:127.0.0.1:8150 lena@Lenas-Mac.local"
        );
        assert!(tunnel(PORT, None)[1].ends_with(" you@your-mac.local"));
    }

    #[test]
    fn dark_squares_side_by_side_are_one_run() {
        let row = |text: &str| text.bytes().map(|byte| byte == b'#').collect::<Vec<_>>();
        assert_eq!(runs(&row("##.#..###")), [0..2, 3..4, 6..9]);
        assert!(runs(&row("....")).is_empty() && runs(&[]).is_empty());
    }

    #[test]
    fn only_opening_the_page_is_in_the_menu_bar() {
        let listed: Vec<_> = commands().iter().map(|command| (command.id, command.bar)).collect();
        assert_eq!(listed, [("app.browser", Some(Bar::App)), ("app.stop-browser", None), ("app.copy-browser-address", None)]);
        assert_eq!(crate::commands::bar_index(Bar::App, "app.browser"), Some(4));
    }

    #[test]
    fn a_window_shown_in_the_browser_offers_none_of_this() {
        settings::tests::while_serving(|| {
            assert!(commands().is_empty());
            assert!(!preferences::sections(true).contains(&Section::Browser));
            assert_eq!(crate::commands::bar_index(Bar::App, "app.browser"), None);
        });
        assert!(preferences::sections(true).contains(&Section::Browser));
    }
}
