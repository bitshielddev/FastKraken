use super::{
    asking::{Refusal, State},
    material::{Entry, Material},
    proposal::{Proposal, Step, flagged, limited},
    view::Action,
};
use crate::{
    conflict::size,
    kit,
    notice::short,
    openai::Action::Connect,
    paging::grouped,
    reader::{
        Account, Limits, Means, Sending, Stage,
        approval::{self, CONNECT, FINDING, HEAD, MODEL, Ways, alert, exact_bar, fact, lasted, rounded, said, words},
        material::{listed, plural},
    },
    theme::{px, *},
    view::{self, Desk, Ui},
};
use gpui::{AnyElement, Context, Div, FontWeight, Window, div, prelude::*, rgb};

const PURPOSE: &str = "The model proposes how to group the changes and writes the messages. FastKraken makes the commits, and nothing changes until you have reviewed them.";
const NOTHING_YET: &str = "Nothing is sent until you choose Plan the split. The answer holds only groupings and messages, never code.";
const REPLACES: &str = "A new plan replaces the one you are reviewing, with your changes to it. Until one arrives, Back returns to it as it is.";
const NAMES: &str = "The name of every file is sent too, unless the file is hidden.";
const CARE: &str = "Name only sends the file's name and what happened to it, not its lines, and the file then goes into one commit as a whole. Hidden sends neither, so you place its changes yourself, but the message or another file can still mention it. A file that may hold a password or a key starts by name only, and starts hidden if its name looks like one itself. This check cannot find everything.";
const NEVER: &str = "FastKraken adds no authors, dates, commit IDs or uncommitted changes, and does not say where this repository is on your computer.";
const PLANNING: &str = "This can take a few minutes. The plan is shown for you to review once it is whole and has been checked.";
const MEANWHILE: &str = "You can work in another tab meanwhile. Leaving this page, closing this tab or opening another repository in it cancels the request.";
const TOO_LARGE: &str = "Too much for one request. The exact text can be read once it fits.";
const FIT: &str = "Hide enough files to fit";
const FITTING: &str = "Hides generated files first, then those with the longest names. You place their changes yourself";
const WHOLE: &str = "The model would keep this commit whole.";

pub(super) enum Row {
    Heading(&'static str),
    File(usize),
}

pub(super) fn rows(material: &Material) -> Vec<Row> {
    let group = |entry: &Entry| if entry.bar.is_some() { 2 } else { usize::from(!entry.suspect()) };
    let mut rows = Vec::new();
    for (at, title) in ["May hold a secret", "Files", "Cannot be sent in full"].into_iter().enumerate() {
        let files: Vec<usize> = (0..material.files.len()).filter(|file| group(&material.files[*file]) == at).collect();
        if !files.is_empty() {
            rows.push(Row::Heading(title));
            rows.extend(files.into_iter().map(Row::File));
        }
    }
    rows
}

pub(super) fn sends(page: &Proposal) -> String {
    let tally = &page.tally;
    let parts = [(tally.full, "in full"), (tally.named, "by name only"), (tally.hidden, "hidden")];
    let mut counted = parts.into_iter().filter(|(count, _)| *count > 0);
    let first = counted.next().map(|(count, how)| format!("{} {how}", plural(count, "file")));
    let files: Vec<String> = first.into_iter().chain(counted.map(|(count, how)| format!("{} {how}", grouped(count)))).collect();
    format!("{}. {}, about {} tokens with the instruction.", listed(&files), size(tally.bytes as u64), rounded(tally.tokens))
}

pub(super) fn trimmed(page: &Proposal) -> Option<String> {
    let trimmed = page.asking.trimmed();
    let first = crate::reader::material::named(&page.asking.material().files[*trimmed.first()?].path);
    Some(match trimmed.len() {
        1 => format!("To fit one request, {first} started by name only, so it goes into one commit as a whole. You can send it in full in place of others."),
        count => {
            let counted = grouped(count);
            let files = match page.asking.trimmed_generated() {
                0 => format!("the {counted} longest files started by name only"),
                generated if generated == count => format!("{counted} generated files started by name only"),
                _ => format!("{counted} files started by name only, generated ones first and then the longest"),
            };
            format!("To fit one request, {files}, {first} among them. Each of them goes into one commit as a whole. You can choose others.")
        }
    })
}

pub(super) fn people(page: &Proposal) -> Option<String> {
    Some(match page.asking.material().message.people {
        0 => return None,
        1 => "1 line that names someone is not sent. FastKraken puts it on the new commits.".to_owned(),
        count => format!("{} lines that name people are not sent. FastKraken puts them on the new commits.", grouped(count)),
    })
}

fn stays(page: &Proposal) -> String {
    let said = &page.asking.material().message;
    let message = match (page.asking.shows_message(), said.people) {
        (false, _) if !said.empty => Some("the original message".to_owned()),
        (_, 0) => None,
        (_, count) => Some(format!("{} that {}", plural(count, "line"), if count == 1 { "names someone" } else { "name people" })),
    };
    let hidden = (page.tally.hidden > 0).then(|| plural(page.tally.hidden, "hidden file"));
    let stays: Vec<String> = message.into_iter().chain(hidden).collect();
    if stays.is_empty() {
        return "No file is hidden, and no line of the message names people.".to_owned();
    }
    let text = listed(&stays);
    let mut letters = text.chars();
    letters.next().map(|first| format!("{}{}.", first.to_uppercase(), letters.as_str())).unwrap_or_default()
}

pub(super) fn facts(page: &Proposal) -> Vec<(&'static str, Vec<String>)> {
    let mut sent = vec![sends(page), NAMES.to_owned()];
    sent.extend(page.cut.clone());
    let account = page.account.as_ref();
    let mut facts = vec![("Sends", sent), ("To", vec![account.map_or_else(|| page.lacking.clone(), Account::shown)])];
    if let Some(account) = account {
        facts.push((MODEL, vec![approval::chosen(account, page.offer.picked || page.rehearsed, page.finding)]));
        facts.push(("Paid by", vec![account.charge.clone()]));
    }
    facts.push(("Left out", vec![stays(page), NEVER.to_owned()]));
    facts.extend(account.map(|account| ("Settings", vec![settings(account, page.offer.formless)])));
    facts
}

fn settings(account: &Account, formless: bool) -> String {
    let capped = if account.means == Means::Key { ", and to stop at a set length" } else { "" };
    let service = &account.service;
    if formless {
        return format!("With it goes the model's name. {service} is asked to send the answer as it is written and not to store it for later retrieval{capped}. It did not accept the setting for the form of the answer earlier, so that is left out.");
    }
    format!("With it go the model's name and the form the answer has to take. {service} is asked to send the answer as it is written and not to store it for later retrieval{capped}. If it does not know that form, the request is sent once more without it.")
}

fn addressed(account: &Account) -> String {
    let model = account.model.as_ref().map(|model| format!(", for {}", model.name)).unwrap_or_default();
    format!("{}{model}", account.shown())
}

pub(super) fn standing(page: &Proposal, limits: &Limits, held: Option<String>) -> String {
    match (page.sending, &page.refusal, page.account.as_ref()) {
        _ if page.reading => "Reading the commit…".to_owned(),
        (Sending::Checking, ..) => "Preparing. Checking that nothing has changed…".to_owned(),
        (Sending::Going, _, Some(account)) => going(page, account),
        _ if page.stuck.is_some() => "Nothing can be sent.".to_owned(),
        (_, Some(Refusal::Model), _) if page.finding => FINDING.to_owned(),
        (_, Some(refusal), _) => refusal.text(limits),
        _ if held.is_some() => held.unwrap_or_default(),
        (_, None, Some(account)) => {
            let sized = size(page.tally.bytes as u64);
            match page.sending {
                Sending::Failed => format!("No plan was made. The reason is at the top of this page. Trying again sends {sized} to {}.", addressed(account)),
                _ => format!("Sends {sized} to {}.", addressed(account)),
            }
        }
        _ => String::new(),
    }
}

fn going(page: &Proposal, account: &Account) -> String {
    let service = &account.service;
    let writer = account.model.as_ref().map_or(service, |model| &model.name);
    match page.flight().map(|flight| flight.stage()).unwrap_or_default() {
        Stage::Preparing | Stage::Sending => format!("Sending the changes to {service}…"),
        Stage::Waiting => format!("Sent. Waiting for {service} to answer…"),
        Stage::Thinking => format!("{service} accepted the request. {writer} is thinking…"),
        Stage::Writing(_) => format!("{writer} is writing the plan…"),
        Stage::Checking | Stage::Landed => "Checking the plan against the commit…".to_owned(),
    }
}

fn act(step: Step) -> view::Action {
    view::Action::SplitCommit(Action::Ask(step))
}

fn ways() -> Ways {
    Ways { models: act(Step::Models(true)), again: act(Step::FindModels), copy: act(Step::CopyAnswer) }
}

fn titled(page: &Proposal, replaces: bool) -> Div {
    let source = page.asking.source();
    let summary = source.summary.trim();
    let title = if summary.is_empty() { "Split this commit with AI".to_owned() } else { format!("Split “{summary}” with AI") };
    let id = div().flex_shrink_0().font_family(MONO).text_size(px(TEXT_SMALL)).text_color(rgb(palette().text_3)).child(short(&source.commit).to_owned());
    let title = div()
        .flex()
        .items_baseline()
        .gap_2()
        .child(div().min_w_0().text_size(px(20.)).line_height(px(28.)).font_weight(FontWeight::SEMIBOLD).child(title))
        .child(id);
    div().flex().flex_col().gap_1().child(title).child(words(PURPOSE)).child(words(NOTHING_YET)).when(replaces, |d| d.child(words(REPLACES)))
}

fn section(title: &'static str) -> Div {
    div().text_size(px(TEXT_BASE)).font_weight(FontWeight::SEMIBOLD).child(title)
}

fn message<T: Desk>(page: &Proposal, cx: &Context<T>) -> Div {
    let (said, on) = (&page.asking.material().message, page.asking.shows_message());
    let note = approval::marked(&said.findings);
    let label = if said.empty { "Send the original message, which is empty" } else { "Send the original message" };
    let tick = div()
        .id("split-send-message")
        .min_h(px(TARGET))
        .px(px(6.))
        .ml(px(-6.))
        .flex()
        .items_center()
        .gap_2()
        .rounded(px(RADIUS_CHIP))
        .child(kit::checkbox(on))
        .child(kit::fit(label).size(TEXT_BASE).grow())
        .children(note.map(approval::noted))
        .cursor_pointer()
        .hover(|s| s.bg(rgb(palette().hover)))
        .focusable()
        .focus(kit::ring_clear)
        .tooltip(kit::tip("The model is asked to follow the style of the original message"));
    let tick = page.roll.stopping(kit::pressable(tick, act(Step::Message(!on)), cx), 1, 0);
    div().pb(px(18.)).flex().flex_col().gap_1().child(section("The original message")).child(tick).children(people(page).map(|told| kit::muted(told).line_height(px(17.))))
}

fn files(page: &Proposal) -> Div {
    let flagged = flagged(page);
    let marks = (flagged > 0).then(|| kit::muted(format!("{flagged} may hold a secret, marked below")).text_color(rgb(palette().modified)));
    div()
        .pb(px(6.))
        .flex()
        .flex_col()
        .gap_1()
        .child(div().flex().items_end().gap_2().child(section("What is sent about each file")).children(marks))
        .child(kit::muted(CARE).line_height(px(17.)))
}

fn head<T: Desk>(page: &Proposal, replaces: bool, cx: &Context<T>) -> [Div; HEAD] {
    let whole = page.whole.as_ref().map(|reason| {
        let reason = if reason.is_empty() { String::new() } else { format!(" Its reason: {reason}") };
        div().px_3().py_2().rounded(px(RADIUS)).bg(rgb(palette().raised)).child(words(format!("{WHOLE}{reason}")).text_color(rgb(palette().text)))
    });
    let top = div()
        .pt(px(28.))
        .pb(px(18.))
        .flex()
        .flex_col()
        .gap(px(18.))
        .child(titled(page, replaces))
        .children(page.told.as_ref().map(|told| said(told, &ways(), cx)))
        .children(whole);
    if let Some(reason) = &page.stuck {
        let again = kit::btn("split-read-again", "Read it again").enabled(!page.reading).on(act(Step::Again), cx);
        return [top.child(alert(reason.clone())).child(div().flex().child(again)), div(), div(), div()];
    }
    let mut exact = page.readable().then(|| page.roll.stopping(kit::link("split-exact", "Read the exact text", act(Step::Exact(true)), cx), 0, 0));
    let large = matches!(page.refusal, Some(Refusal::Large { .. }));
    let unchosen = page.account.as_ref().is_some_and(|account| account.model.is_none());
    let open = !page.offer.models.is_empty() && (page.picking || unchosen);
    let facts: Vec<Div> = facts(page)
        .into_iter()
        .map(|(name, told)| {
            let first = if name == "Sends" && large { palette().modified } else { palette().text };
            let told = told.into_iter().enumerate().map(|(at, text)| words(text).when(at == 0, |d| d.text_color(rgb(first))));
            let more = match name {
                "Sends" if large => {
                    let fit = matches!(&page.refusal, Some(Refusal::Large { largest, .. }) if largest.is_empty());
                    let fit = fit.then(|| page.roll.stopping(kit::link("split-hide-to-fit", FIT, act(Step::Fit), cx).tooltip(kit::tip(FITTING)), 0, 0));
                    Some(div().id("split-too-large").min_h(px(TARGET)).flex().flex_wrap().items_center().gap_2().child(kit::muted(TOO_LARGE)).children(fit))
                }
                "Sends" => exact.take(),
                MODEL if !open && !page.offer.models.is_empty() => Some(page.roll.stopping(kit::link("split-change-model", "Change…", act(Step::Models(true)), cx), 0, 2)),
                "To" if !page.rehearsed => {
                    let label = if page.account.is_some() { "Change…" } else { CONNECT };
                    Some(page.roll.stopping(kit::link("split-connect", label, view::Action::OpenAi(Connect), cx), 0, 1))
                }
                _ => None,
            };
            let list = (name == MODEL && open).then(|| approval::models(page.account.as_ref(), &page.offer, None, |model| act(Step::Model(model)), cx));
            fact(name, div().children(told).children(more.map(|more| div().flex().child(more))).children(list))
        })
        .collect();
    [top.child(div().flex().flex_col().gap(px(10.)).children(facts)), message(page, cx), files(page), div()]
}

fn choice<T: Desk>(page: &Proposal, row: usize, file: usize, state: State, barred: Option<&str>, cx: &Context<T>) -> AnyElement {
    let (label, beside, tip) = match state {
        State::Full => ("Full text", 0, "Send its changed lines and the lines around them"),
        State::Named => ("Name only", 1, "Send its name and what happened to it, not its lines. The file then goes into one commit as a whole"),
        State::Hidden => ("Hidden", 2, "Send neither its name nor its lines"),
    };
    let id = (gpui::ElementId::from(("split-file-state", file)), label);
    if let Some(reason) = barred.filter(|_| state == State::Full) {
        let off = div().id(id).h(px(TARGET)).px(px(11.)).border_1().border_color(gpui::transparent_black()).flex().items_center().text_size(px(12.5)).text_color(rgb(palette().text_off));
        return off.child(label).tooltip(kit::tip(reason.to_owned())).into_any_element();
    }
    let chosen = page.asking.state(file) == state;
    let segment = kit::segment(id, label, None, chosen, act(Step::Set(file, state)), cx).tooltip(kit::tip(tip));
    page.roll.stopping(segment, HEAD + row, beside).into_any_element()
}

fn suspicion(entry: &Entry) -> Option<String> {
    entry.telling.map(|what| format!("The name looks like it holds {what}")).or_else(|| approval::marked(&entry.findings))
}

pub(super) fn noted(entry: &Entry) -> Option<String> {
    entry.bar.as_ref().filter(|_| entry.suspect()).map(|bar| bar.text()).or_else(|| suspicion(entry))
}

fn noting(page: &Proposal, file: usize, entry: &Entry) -> Option<AnyElement> {
    if let Some(note) = noted(entry) {
        return Some(approval::noted(note).flex_shrink(1.).min_w_0().into_any_element());
    }
    let tied = || {
        let others = page.asking.tied(file).iter().filter(|other| **other != file).count();
        (others > 0).then(|| format!("Moves with {}", plural(others, "other file")))
    };
    let note = page.asking.held_back(file).or_else(tied)?;
    Some(div().min_w_0().max_w(px(260.)).flex().child(kit::fit(note).size(TEXT_SMALL).color(palette().text_3)).into_any_element())
}

pub(super) fn tip(page: &Proposal, file: usize) -> String {
    let entry = &page.asking.material().files[file];
    let named = |file: usize| crate::reader::material::named(&page.asking.material().files[file].path);
    let mut told = vec![named(file)];
    told.extend(suspicion(entry).map(|note| match (entry.telling, &entry.bar) {
        (Some(_), None) => format!("{note}. Name only and Full text both send it."),
        (Some(_), Some(_)) => format!("{note}. Name only sends it."),
        (None, None) => format!("{note}. Its lines are sent only if you choose Full text."),
        (None, Some(_)) => format!("{note}. Its lines are not sent."),
    }));
    told.extend(page.asking.held_back(file));
    let others: Vec<String> = page.asking.tied(file).iter().filter(|other| **other != file).take(3).map(|other| named(*other)).collect();
    if !others.is_empty() {
        told.push(format!("It has to stay in one commit with {}, so hiding one hides them all.", listed(&others)));
    }
    told.join("\n")
}

fn file_row<T: Desk>(page: &Proposal, row: usize, file: usize, cx: &Context<T>) -> Div {
    let entry = &page.asking.material().files[file];
    let hidden = page.asking.state(file) == State::Hidden;
    let label = kit::file_label(("split-file-label", file), super::editor::told(entry.change), &entry.path, entry.from.as_deref());
    let about = div()
        .id(("split-file-about", file))
        .flex_1()
        .min_w_0()
        .h_full()
        .pl(px(6.))
        .flex()
        .items_center()
        .gap_2()
        .child(div().flex_1().min_w(px(120.)).flex().when(hidden, |d| d.opacity(0.6)).child(label))
        .children(noting(page, file, entry))
        .children(entry.bar.is_none().then(|| kit::muted(size(entry.bytes as u64)).flex_shrink_0().whitespace_nowrap()))
        .tooltip(kit::tip(tip(page, file)));
    let barred = entry.bar.as_ref().map(|bar| bar.text());
    let states = [State::Full, State::Named, State::Hidden].map(|state| choice(page, row, file, state, barred.as_deref(), cx));
    page.roll.line().child(about).child(kit::segmented().children(states))
}

fn list<T: Desk>(page: &Proposal, cx: &Context<T>) -> Div {
    page.roll.list(page.order.len(), |at| match &page.order[at] {
        Row::Heading(text) => page.roll.line().items_end().pb(px(4.)).pl(px(6.)).child(kit::label(*text)),
        Row::File(file) => file_row(page, at, *file, cx),
    })
}

fn waiting(page: &Proposal) -> Div {
    let flight = page.flight();
    let time = flight.map(|flight| lasted(flight.lasted())).unwrap_or_default();
    let to = page.account.as_ref().zip(flight).map(|(account, flight)| {
        let made = match flight.sends() {
            0 | 1 => "One request was made".to_owned(),
            2 => "Two requests were made".to_owned(),
            count => format!("{count} requests were made"),
        };
        format!("{made} to {}. {}", addressed(account), account.charge)
    });
    approval::waiting("Planning the split", time, None, [PLANNING.to_owned(), MEANWHILE.to_owned()].into_iter().chain(to))
}

fn foot<T: Desk>(ui: &Ui, page: &Proposal, limits: &Limits, cx: &Context<T>) -> Div {
    let held = crate::commands::operating(ui);
    let busy = page.reading || matches!(page.sending, Sending::Checking | Sending::Going);
    let ready = page.ready() && held.is_none();
    let told = page.told.as_ref().filter(|_| page.exact.is_some());
    let text = told.map_or_else(|| standing(page, limits, held), |told| told.text.clone());
    let leaving = match (page.locked(), ui.split.open()) {
        (true, _) => "Go back, which cancels the request (Esc)",
        (_, true) => "Go back to the plan. Nothing is sent (Esc)",
        _ => "Go back. Nothing is sent (Esc)",
    };
    let next = if page.locked() {
        kit::btn("split-cancel-request", "Cancel").tip("Stop this request and stay on this page").on(act(Step::Cancel), cx)
    } else if page.stuck.is_none() && page.account.is_none() && !page.rehearsed {
        kit::btn("split-connect-first", CONNECT).primary().on(view::Action::OpenAi(Connect), cx)
    } else {
        let button = kit::btn("split-plan", "Plan the split").enabled(ready);
        if limited(page) { button } else { button.primary() }.on(act(Step::Plan), cx)
    };
    let lead = busy.then(|| kit::spinner("split-proposal-busy"));
    approval::foot(lead, text, page.account.as_ref(), kit::btn("split-back", "Back").tip(leaving).on(act(Step::Leave), cx), next, cx)
}

pub(super) fn render<T: Desk>(app: &T, page: &Proposal, window: &Window, cx: &mut Context<T>) -> Div {
    let ui = app.ui();
    let limits = ui.reader.limits();
    let shell = div().flex_1().min_h_0().min_w_0().flex().flex_col().bg(rgb(palette().canvas));
    if let Some(exact) = &page.exact {
        let about = format!("{}, about {} tokens. This is everything that is sent about the commit.", size(page.tally.bytes as u64), rounded(page.tally.tokens));
        return shell.child(exact_bar(about, act(Step::Exact(false)), act(Step::Copy), cx)).child(exact.render(ui, window, cx)).child(foot(ui, page, limits, cx));
    }
    if page.locked() {
        return shell.child(div().id("split-waiting").flex_1().min_h_0().px(px(28.)).overflow_y_scroll().child(waiting(page))).child(foot(ui, page, limits, cx));
    }
    page.roll.follow(window);
    let listed = page.stuck.is_none().then(|| list(page, cx));
    let head = head(page, ui.split.open(), cx);
    shell.child(page.roll.page(["split-proposal", "split-proposal-scrollbar"], head, listed, cx)).child(foot(ui, page, limits, cx))
}
