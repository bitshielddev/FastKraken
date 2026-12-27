use super::{
    Action, Page, State, Trouble, Who,
    courier::{account, lacking},
    office::{Choice, Connection, Health, key_problem, store},
    shared,
    trouble::Kind,
    wire::{endpoint, named},
};
use crate::{
    kit,
    preferences::{group, setting, walkthrough_limit},
    reader::Means,
    theme::{px, *},
    view::{self, Desk, Ui},
};
use gpui::{AnyElement, App, Context, Div, FontWeight, KeyDownEvent, SharedString, Window, div, prelude::*, rgb, svg};
use std::path::Path;

const WIDTH: f32 = 540.;
const WIDER: f32 = 584.;
const SIGN_IN: &str = "Continue with ChatGPT";
const ROW: f32 = 57.;
const AROUND: f32 = 420.;
const NOTE: f32 = 64.;
const USES: &str = "Generating a walkthrough or planning a split uses your ChatGPT plan, or your ChatGPT credits if you allow that. In ChatGPT you can see what is used, set a limit for FastKraken and choose whether it may use credits.";
const NOT_YET: &str = "Connecting sends nothing from your repositories. Text is sent to OpenAI only when you choose Generate walkthrough or Plan the split. The page with that button lists what goes: changes, file names and messages you have not taken out, a few counts and notes, and for a walkthrough the names of the compared branches. The exact text can be read first.";
const ELSEWHERE: &str = "Optional. Fill it in only if your organization reaches OpenAI's models through another service. That service then gets the key and the text of each request.";

fn not_yet(who: &str) -> String {
    NOT_YET.replace("to OpenAI only", &format!("to {who} only"))
}

fn act(action: Action) -> view::Action {
    view::Action::OpenAi(action)
}

fn words(text: impl Into<SharedString>) -> Div {
    div().text_size(px(TEXT_BASE)).line_height(px(19.)).text_color(rgb(palette().text_2)).child(text.into())
}

fn strong(text: impl Into<SharedString>) -> Div {
    words(text).text_color(rgb(palette().text))
}

fn here() -> &'static str {
    if cfg!(target_os = "macos") { "on this Mac" } else { "on this computer" }
}

fn kept() -> String {
    format!("Sign-ins and keys are kept in {} {}, and nowhere else. {NOT_YET}", store(), here())
}

fn alert(text: impl Into<SharedString>) -> Div {
    div()
        .px_3()
        .py_2()
        .flex()
        .items_start()
        .gap_2()
        .rounded(px(RADIUS))
        .bg(rgb(palette().raised))
        .child(div().pt(px(3.)).child(kit::icon("alert").size(px(13.)).text_color(rgb(palette().modified))))
        .child(strong(text).flex_1().min_w_0())
}

fn foot() -> Div {
    div().pt_1().flex().items_center().justify_end().gap_2()
}

pub(super) fn folder(directory: &Path) -> String {
    let named = if directory.ends_with(".git") { directory.parent().unwrap_or(directory) } else { directory };
    named.file_name().map_or_else(|| named.display().to_string(), |name| name.to_string_lossy().into_owned())
}

fn pays(connection: &Connection) -> String {
    match (connection.means, connection.host()) {
        (Means::Plan, _) => "Uses this account's ChatGPT plan, or its credits if allowed in ChatGPT".to_owned(),
        (Means::Key, None) => "Billed to the OpenAI organization that owns the key".to_owned(),
        (Means::Key, Some(host)) => format!("Sent through {host}, and billed to the account that owns the key there"),
    }
}

fn mend(connection: &Connection) -> Option<(&'static str, Action)> {
    let id = connection.id.clone();
    Some(match (connection.means, connection.health) {
        (_, Health::Ready) => return None,
        (Means::Plan, Health::NoPlan) => ("Allow plan use", Action::SignIn(Who::Saved { id, consent: true })),
        (Means::Plan, Health::Barred) => ("Check again", Action::Check(id)),
        (Means::Plan, _) => ("Sign in again", Action::SignIn(Who::Saved { id, consent: false })),
        (Means::Key, _) => ("Paste the key again", Action::SetUpKey(Some(id))),
    })
}

fn option<T: Desk>(id: impl Into<gpui::ElementId>, chosen: bool, title: String, about: String, action: Option<Action>, cx: &Context<T>) -> gpui::Stateful<Div> {
    let edge = if chosen { palette().accent } else { palette().line };
    let row = div()
        .id(id)
        .px_3()
        .py_2()
        .flex()
        .items_center()
        .gap_3()
        .rounded(px(RADIUS))
        .border_1()
        .border_color(rgb(edge))
        .when(chosen, |d| d.bg(rgb(palette().raised)))
        .child(div().w(px(14.)).flex_shrink_0().when(chosen, |d| d.child(kit::icon("check").size(px(13.)).text_color(rgb(palette().accent)))))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(kit::fit(title).size(TEXT_BASE).color(palette().text))
                .child(kit::muted(about)),
        );
    match action {
        Some(action) => kit::pressable(row.cursor_pointer().hover(|s| s.bg(rgb(palette().hover))).focusable().focus(kit::ring_clear), act(action), cx),
        None => row,
    }
}

fn follow(state: &State, rows: usize, window: &Window) {
    let at = state.stops.iter().take(rows).position(|stops| stops.iter().any(|stop| stop.is_focused(window)));
    let moved = state.followed.replace(at) != at;
    if let (false, true, Some(at)) = (state.pressed.take(), moved, at) {
        state.list.scroll_to_item(at);
    }
}

fn saved_rows<T: Desk>(connections: &[Connection], choice: &Choice, state: &State, cx: &Context<T>) -> Vec<AnyElement> {
    let rows = connections.iter().enumerate().map(|(index, connection)| {
        let chosen = matches!(choice, Choice::One(current) if current.id == connection.id);
        let usable = connection.health == Health::Ready;
        let about = connection.lacking().unwrap_or_else(|| pays(connection));
        let choose = (usable && !chosen).then(|| Action::Choose(Some(connection.id.clone())));
        let stop = |control: gpui::Stateful<Div>, beside: usize| control.when_some(state.stops.get(index), |control, stops| control.track_focus(&stops[beside]));
        let waits = choose.is_some();
        let row = option(("openai-connection", index), chosen, connection.title(), about, choose, cx).flex_shrink_0();
        let row = if waits { stop(row, 0) } else { row };
        let busy = state.busy.contains(&connection.id);
        row.when(busy, |d| d.child(kit::spinner(("openai-busy", index))))
            .children(mend(connection).map(|(label, action)| stop(kit::btn(("openai-mend", index), label).small().enabled(!busy).on(act(action), cx), 1).flex_shrink_0()))
            .into_any_element()
    });
    rows.collect()
}

fn sign_in<T: Desk>(cx: &Context<T>) -> gpui::Stateful<Div> {
    let (ground, ink, mark) = match shade().is_light() {
        true => (0x000000, 0xffffff, "openai/chatgpt-logo-white.svg"),
        false => (0xffffff, 0x000000, "openai/chatgpt-logo-black.svg"),
    };
    let button = div()
        .id("openai-plan")
        .w(px(242.))
        .max_w_full()
        .h(px(45.))
        .flex()
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .gap(px(12.))
        .rounded(px(12.))
        .border_1()
        .border_color(rgb(ground))
        .bg(rgb(ground))
        .text_color(rgb(ink))
        .text_size(px(15.))
        .line_height(px(18.))
        .font_weight(FontWeight::MEDIUM)
        .whitespace_nowrap()
        .cursor_pointer()
        .child(svg().path(mark).size(px(21.)).flex_shrink_0().text_color(rgb(ink)))
        .child(SIGN_IN)
        .focusable()
        .focus(kit::ring);
    kit::pressable(button, act(Action::SignIn(Who::New { client: None })), cx)
}

fn way(title: &'static str, about: &'static str, button: gpui::Stateful<Div>) -> Div {
    div()
        .flex_1()
        .min_w(px(220.))
        .px_3()
        .py_3()
        .flex()
        .flex_col()
        .gap_2()
        .rounded(px(RADIUS))
        .border_1()
        .border_color(rgb(palette().line_strong))
        .child(div().text_size(px(TEXT_BASE)).font_weight(FontWeight::SEMIBOLD).child(title))
        .child(kit::muted(about).line_height(px(17.)))
        .child(kit::grow())
        .child(button)
}

fn choosing<T: Desk>(ui: &Ui, window: &Window, cx: &Context<T>) -> Div {
    let state = &ui.openai;
    let office = shared(cx);
    let connections = office.map(|office| office.connections()).unwrap_or_default();
    let choice = state.directory.as_ref().zip(office).map_or(Choice::None, |(directory, office)| office.chosen(directory));
    let place = state.directory.as_deref().map(folder);
    let intro = match &place {
        Some(place) => format!("An OpenAI model writes walkthroughs and plans how to split a commit. Choose what pays for that in {place}. Other repositories keep their own choice."),
        None => "Add a connection here, then choose it in each repository that should use it.".to_owned(),
    };
    let standing = state.directory.as_ref().filter(|_| choice == Choice::Gone).and_then(|_| lacking(&choice));
    let listed = state.directory.is_some() && !connections.is_empty();
    let rows = if state.directory.is_some() { saved_rows(&connections, &choice, state, cx) } else { Vec::new() };
    follow(state, rows.len(), window);
    let notes = usize::from(state.told.is_some()) + usize::from(standing.is_some());
    let room = (unzoomed(window.viewport_size().height) - AROUND - NOTE * notes as f32).clamp(ROW * 1.9, ROW * 6.);
    let long = rows.len() as f32 * (ROW + 8.) - 8. > room;
    let pressed = state.pressed.clone();
    let none = option(
        "openai-none",
        choice == Choice::None,
        "No connection".to_owned(),
        "No walkthrough or split can be asked for in this repository".to_owned(),
        (choice != Choice::None).then_some(Action::Choose(None)),
        cx,
    );
    let short = div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_2()
        .child(sign_in(cx))
        .child(kit::btn("openai-key", "Set up API key").on(act(Action::SetUpKey(None)), cx));
    let ways = div()
        .flex()
        .flex_wrap()
        .gap_2()
        .child(way(
            "ChatGPT plan",
            "For ChatGPT Plus and Pro. Sign in with your browser. Requests use your plan's limits, or your ChatGPT credits if you allow that, and are not billed as API usage. FastKraken cannot see your conversations.",
            sign_in(cx),
        ))
        .child(way(
            "OpenAI API key",
            "Paste a key from platform.openai.com. OpenAI bills the organization that owns it for every token. A ChatGPT plan does not cover it.",
            kit::btn("openai-key", "Set up API key").wide().on(act(Action::SetUpKey(None)), cx),
        ));
    kit::dialog("Connect OpenAI", WIDER)
        .child(words(intro))
        .children(state.told.clone().map(alert))
        .children(standing.map(alert))
        .when(listed, |d| {
            d.child(
                div()
                    .relative()
                    .child(
                        div()
                            .id("openai-connections")
                            .capture_any_mouse_down(move |_, window, _| {
                                pressed.set(true);
                                window.refresh();
                            })
                            .max_h(px(room))
                            .when(long, |d| d.pr_3())
                            .overflow_y_scroll()
                            .track_scroll(&state.list)
                            .flex()
                            .flex_col()
                            .gap_2()
                            .children(rows),
                    )
                    .child(kit::scrollbar("openai-connections-scrollbar", &state.list)),
            )
            .child(none)
            .child(kit::label("ADD ANOTHER"))
        })
        .child(if listed { short } else { ways })
        .child(kit::muted(kept()).line_height(px(17.)))
        .child(
            foot()
                .when(!connections.is_empty() && state.directory.is_some(), |d| d.child(kit::link("openai-manage", "Manage connections", act(Action::Manage), cx)).child(kit::grow()))
                .child(kit::btn("openai-close", if choice == Choice::None { "Not now" } else { "Close" }).on(act(Action::Close), cx)),
        )
}

fn waiting<T: Desk>(opened: bool, cx: &Context<T>) -> Div {
    let text = if opened { "Finish signing in on OpenAI's page in your browser. FastKraken continues by itself when you are done." } else { "Opening OpenAI's page in your browser…" };
    kit::dialog(SIGN_IN, WIDTH)
        .child(div().flex().items_start().gap_2().child(div().pt(px(2.)).child(kit::spinner("openai-waiting"))).child(strong(text).flex_1().min_w_0()))
        .child(words("OpenAI asks whether FastKraken may know who you are and use your ChatGPT plan. FastKraken needs both. It never sees your password or your ChatGPT conversations."))
        .child(words("If the page shows an error, FastKraken is not told about it. Take a picture of the page, then choose Cancel."))
        .child(kit::muted(NOT_YET).line_height(px(17.)))
        .child(
            foot()
                .child(kit::btn("openai-copy", "Copy the address").tip("To open the page in another browser").enabled(opened).on(act(Action::CopyPage), cx))
                .child(kit::btn("openai-again", "Open the page again").enabled(opened).on(act(Action::OpenPage), cx))
                .child(kit::btn("openai-cancel", "Cancel").on(act(Action::Close), cx)),
        )
}

fn finishing<T: Desk>(cx: &Context<T>) -> Div {
    kit::dialog(SIGN_IN, WIDTH)
        .child(div().flex().items_center().gap_2().child(kit::spinner("openai-finishing")).child(strong("Checking the sign-in with OpenAI…")))
        .child(foot().child(kit::btn("openai-cancel", "Cancel").on(act(Action::Close), cx)))
}

fn welcome<T: Desk>(cx: &Context<T>) -> Div {
    kit::dialog("You're using your ChatGPT plan", WIDTH)
        .child(words(USES))
        .child(kit::muted(NOT_YET).line_height(px(17.)))
        .child(
            foot()
                .child(kit::btn("openai-usage", "Manage usage").trailing("external").on(act(Action::Usage), cx))
                .child(kit::btn("openai-got-it", "Got it").primary().on(act(Action::Close), cx)),
        )
}

fn unchecked<T: Desk>(trouble: &Trouble, account: &str, cx: &Context<T>) -> Div {
    let limit = trouble.kind == Kind::Limit;
    let title = match trouble.kind {
        Kind::Limit => "A usage limit was reached",
        Kind::Registration => "Signed in, but OpenAI did not accept this app",
        _ => "Signed in, but the plan could not be checked",
    };
    let first = if limit { format!("You are signed in as {account}.") } else { format!("You are signed in as {account}, but OpenAI did not confirm that FastKraken can use its ChatGPT plan.") };
    let usage = kit::btn("openai-usage", "Manage usage").trailing("external");
    kit::dialog(title, WIDTH)
        .child(strong(first))
        .child(words(trouble.what.clone()))
        .children(trouble.answer.clone().map(|answer| kit::muted(answer).line_height(px(17.))))
        .when(!trouble.next.is_empty(), |d| d.child(words(trouble.next.clone())))
        .when(!limit, |d| d.child(words("To ask OpenAI again, choose Check in Preferences, under OpenAI.")))
        .child(kit::muted(USES).line_height(px(17.)))
        .child(
            foot()
                .child(kit::btn("openai-back", "Choose another way").on(act(Action::Back), cx))
                .child(kit::btn("openai-close", "Close").on(act(Action::Close), cx))
                .when(limit, |d| d.child(usage.primary().on(act(Action::Usage), cx))),
        )
}

fn failed<T: Desk>(trouble: &Trouble, again: &Who, cx: &Context<T>) -> Div {
    let title = match trouble.kind {
        Kind::Declined => "Not connected",
        Kind::NoPlan => "Signed in, but without plan use",
        Kind::Mismatch => "That is a different account",
        Kind::NotEligible => "This account's plan cannot be used",
        _ => "The sign-in did not finish",
    };
    let retry = |label: &'static str, who: Who| kit::btn("openai-retry", label).primary().on(act(Action::SignIn(who)), cx);
    let first = match trouble.kind {
        Kind::NotEligible => kit::btn("openai-key-instead", "Set up API key").primary().on(act(Action::SetUpKey(None)), cx),
        Kind::NoPlan => retry("Allow plan use", again.clone()),
        _ => retry("Try again", again.clone()),
    };
    kit::dialog(title, WIDTH)
        .child(strong(trouble.what.clone()))
        .children(trouble.answer.clone().map(|answer| kit::muted(answer).line_height(px(17.))))
        .when(!trouble.next.is_empty(), |d| d.child(words(trouble.next.clone())))
        .child(
            foot()
                .child(kit::btn("openai-close", "Close").on(act(Action::Close), cx))
                .child(kit::btn("openai-back", "Choose another way").on(act(Action::Back), cx))
                .child(first),
        )
}

fn entering<T: Desk>(state: &State, saving: bool, told: Option<&Trouble>, replaced: Option<&str>, cx: &mut Context<T>) -> Div {
    let typed = !state.key.read(cx).text().trim().is_empty();
    let reached = endpoint(state.endpoint.read(cx).text());
    let ready = key_problem(state.key.read(cx).text()).is_none() && reached.is_ok();
    let host = reached.as_ref().ok().cloned().flatten().map(|base| named(&base));
    let (intro, who) = match &host {
        Some(host) => (format!("Paste a key that {host} accepts. The account that owns it there is billed for every token, separately from any ChatGPT plan."), host.clone()),
        None => ("Make a key at platform.openai.com and paste it here. OpenAI bills the organization that owns it for every token, separately from any ChatGPT plan.".to_owned(), "OpenAI".to_owned()),
    };
    let through = match (&reached, &host) {
        (Err(problem), _) => (*problem).to_owned(),
        (Ok(_), Some(host)) => format!("The key and the text of each request go to {host} instead of OpenAI."),
        (Ok(_), None) => ELSEWHERE.to_owned(),
    };
    let submit = cx.listener(|app: &mut T, event: &KeyDownEvent, window: &mut Window, cx| {
        if event.keystroke.key == "enter" && event.keystroke.modifiers == Default::default() {
            app.dispatch(act(Action::SaveKey), window, cx);
            cx.stop_propagation();
        }
    });
    let odd = (typed && !ready).then(|| key_problem(state.key.read(cx).text()).unwrap_or_default().into());
    let title = if replaced.is_some() { "Replace the API key" } else { "Set up API key" };
    kit::dialog(title, WIDTH)
        .child(words(intro))
        .child(
            div()
                .on_key_down(submit)
                .flex()
                .flex_col()
                .gap_3()
                .child(kit::field("Name", state.name.clone(), Some("Only to tell your keys apart.".into())))
                .child(kit::field("API key", state.key.clone(), odd))
                .child(kit::field("Endpoint", state.endpoint.clone(), Some(through.into()))),
        )
        .children(told.map(|told| alert(told.text())))
        .child(kit::muted(format!("The key is kept in {} {}. FastKraken checks it by asking {who} for its list of models. {}", store(), here(), not_yet(&who))).line_height(px(17.)))
        .child(
            foot()
                .when(saving, |d| d.child(kit::spinner("openai-saving")).child(kit::muted("Checking the key…")).child(kit::grow()))
                .child(kit::btn("openai-back", "Back").on(act(Action::Back), cx))
                .child(kit::btn("openai-save-key", "Save key").primary().enabled(ready && !saving).on(act(Action::SaveKey), cx)),
        )
}

pub(crate) fn dialog<T: Desk>(app: &T, window: &Window, cx: &mut Context<T>) -> Option<impl IntoElement + use<T>> {
    let ui = app.ui();
    let state = &ui.openai;
    let surface = match &state.page {
        Page::Closed => return None,
        Page::Choose => choosing(ui, window, cx),
        Page::Waiting(url) => waiting(!url.is_empty(), cx),
        Page::Finishing => finishing(cx),
        Page::Welcome => welcome(cx),
        Page::Unchecked(trouble, account) => unchecked(trouble, account, cx),
        Page::Failed(trouble, again) => failed(trouble, again, cx),
        Page::Key { replaced, saving, told } => entering(state, *saving, told.as_ref(), replaced.as_deref(), cx),
    };
    let dismiss = matches!(state.page, Page::Choose).then(|| act(Action::Close));
    Some(kit::modal(surface, dismiss, &ui.modal_focus, cx))
}

fn used(count: usize) -> String {
    match count {
        0 => "No repository uses it".to_owned(),
        1 => "Used by 1 repository".to_owned(),
        count => format!("Used by {count} repositories"),
    }
}

fn managed<T: Desk>(index: usize, connection: &Connection, users: usize, busy: bool, cx: &Context<T>) -> Div {
    let about = match connection.lacking() {
        Some(lacking) => format!("{lacking} {}.", used(users)),
        None => format!("{}. {}.", pays(connection), used(users)),
    };
    let id = || connection.id.clone();
    let mut controls = div().flex().items_center().gap_2().when(busy, |d| d.child(kit::spinner(("openai-managed-busy", index))));
    let mut push = |label: &'static str, action: Action| {
        let place = match label {
            "Remove" => 1,
            "Disconnect" => 2,
            _ => 3,
        };
        let button = kit::btn(SharedString::from(format!("openai-managed-{index}-{place}")), label).small().enabled(!busy).on(act(action), cx);
        controls = std::mem::replace(&mut controls, div()).child(button);
    };
    match mend(connection) {
        Some((label, action)) => push(label, action),
        None => push("Check", Action::Check(id())),
    }
    match (connection.means, connection.health) {
        (Means::Plan, Health::Ready | Health::NoPlan | Health::Barred | Health::Leaving) => push("Disconnect", Action::Disconnect(id())),
        (Means::Key, Health::Ready) => push("Replace key", Action::SetUpKey(Some(id()))),
        _ => {}
    }
    push("Remove", Action::Remove(id()));
    setting(connection.title(), Some(about.into()), controls)
}

fn chosen_here(cx: &App, directory: &Path) -> (String, String) {
    match super::uses(cx, directory) {
        Choice::One(connection) if connection.health == Health::Ready => {
            (account(&connection, None).shown(), format!("{}.", pays(&connection)))
        }
        choice => ("No connection".to_owned(), lacking(&choice).unwrap_or_default()),
    }
}

pub(crate) fn preferences<T: Desk>(ui: &Ui, cx: &Context<T>) -> Div {
    let office = shared(cx);
    let connections = office.map(|office| office.connections()).unwrap_or_default();
    let rows = connections.iter().enumerate().map(|(index, connection)| {
        let users = office.map_or(0, |office| office.users(&connection.id).len());
        managed(index, connection, users, ui.openai.busy.contains(&connection.id), cx)
    });
    let here = ui.openai.home.as_deref().map(|directory| {
        let (title, about) = chosen_here(cx, directory);
        div().child(group("THIS REPOSITORY")).child(setting(title, Some(about.into()), kit::btn("openai-change", "Change…").small().on(act(Action::Connect), cx)))
    });
    div()
        .flex()
        .flex_col()
        .child(words("An OpenAI model can write a walkthrough of a change in Reader, or plan how to split a commit. Each repository remembers which connection it uses, and FastKraken never switches to another one by itself."))
        .child(group("AI WALKTHROUGHS"))
        .child(walkthrough_limit(ui, cx))
        .child(group("CONNECTIONS"))
        .children(rows.collect::<Vec<_>>())
        .when(connections.is_empty(), |d| d.child(div().py_2().child(kit::muted("Nothing is connected."))))
        .child(div().pt_2().flex().child(kit::btn("openai-add", "Add a connection…").small().on(act(Action::Add), cx)))
        .children(here)
        .child(div().pt_4().child(kit::muted(kept()).line_height(px(17.))))
}
