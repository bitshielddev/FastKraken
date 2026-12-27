use super::{
    Action,
    approval::{self, CONNECT, HEAD, FINDING, MODEL, Ways, alert, exact_bar, fact, lasted, noted, rounded, said, words},
    brief::Format,
    courier::{Account, Help, Means, Stage},
    limits::Limits,
    material::{Key, Left, Material, Part, Refused, listed, plural},
    proposal::{Proposal, Sending, Step},
    request::Refusal,
    sheet,
    state::Open,
};
use crate::{
    conflict::size,
    kit,
    openai::Action::Connect,
    paging::grouped,
    preferences,
    theme::{px, *},
    view::{self, Desk},
};
use gpui::{AnyElement, Context, Div, FontWeight, Stateful, Window, div, prelude::*, rgb};

#[cfg(test)]
pub(super) use super::approval::marked;

const NOTHING_YET: &str = "Nothing from this repository is sent until you choose Generate walkthrough.";
const WRITING: &str = "This can take a few minutes. The article is shown once it is whole and its sources have been checked.";
const MEANWHILE: &str = "You can read the changes meanwhile, or work in another tab. Closing Reader or opening other changes in it cancels the walkthrough.";
const NEVER: &str = "FastKraken adds no authors, dates, commit IDs or uncommitted changes, and does not say where this repository is on your Mac. Messages are sent as they were written, less any lines counted here, so they can still name people and commits.";
const CARE: &str = "Names, messages, deleted lines and the lines around a change can hold private details. Anything that looks like a password or a key is marked and left unticked, but this check cannot find everything. Read the exact text if you are unsure.";
const SETTINGS: &str = "With it go the model's name and two settings: OpenAI sends the answer as it is written, and does not store it for later retrieval.";
const CAPPED: &str = "With it go the model's name and three settings: OpenAI sends the answer as it is written, does not store it for later retrieval, and stops at a set length.";
const TOO_LARGE: &str = "That is more than one request holds. Untick some of it below, and the exact text can be read once it fits.";
const PICKED: &str = "Each commit's own changes are sent, so commits you skipped are not.";
const MERGED: &str = "Each commit's own changes are sent. A merge sends everything it brought in, so that can include commits you skipped.";

pub(super) enum Row {
    Heading(String),
    Part(usize),
    Left(usize),
}

pub(super) fn rows(material: &Material) -> Vec<Row> {
    let mut rows = Vec::new();
    let mut under = None;
    for (index, part) in material.parts.iter().enumerate() {
        let here = (part.file.is_some(), if part.file.is_some() { part.nth } else { 0 });
        if under.replace(here) != Some(here) {
            rows.push(Row::Heading(match part.file {
                None => "Commit messages".to_owned(),
                Some(_) if material.picked => format!("Files changed by commit {} of {}", part.nth, material.commits),
                Some(_) => "Files".to_owned(),
            }));
        }
        rows.push(Row::Part(index));
    }
    if !material.left.is_empty() {
        rows.push(Row::Heading("Cannot be sent".to_owned()));
        rows.extend((0..material.left.len()).map(Row::Left));
    }
    rows
}

fn counted(messages: usize, files: usize) -> String {
    format!("{} and {}", plural(messages, "message"), plural(files, "file"))
}

pub(super) fn sends(proposal: &Proposal, material: &Material) -> String {
    let tally = &proposal.tally;
    let sized = format!("{}, about {} tokens", size(tally.bytes as u64), rounded(tally.tokens));
    format!("{} from {}. {sized}.", counted(tally.messages, tally.files), material.about)
}

pub(super) fn leaves(proposal: &Proposal, material: &Material) -> String {
    let unticked = proposal.tally.omitted - material.left.len();
    let people = material.parts.iter().filter(|part| proposal.included.contains(&part.key)).map(|part| part.people).sum::<usize>();
    let parts = [
        (unticked > 0).then(|| format!("{unticked} not ticked below")),
        (!material.left.is_empty()).then(|| format!("{} that cannot be sent", plural(material.left.len(), "file"))),
        match people {
            0 => None,
            1 => Some("1 line of a message that names someone".to_owned()),
            count => Some(format!("{count} lines of messages that name people")),
        },
    ];
    let parts: Vec<String> = parts.into_iter().flatten().collect();
    if parts.is_empty() { "Nothing from this selection.".to_owned() } else { format!("{}.", listed(&parts)) }
}

pub(super) fn facts(proposal: &Proposal, material: &Material) -> Vec<(&'static str, Vec<String>)> {
    let mut sent = vec![sends(proposal, material)];
    if matches!(proposal.refusal, Some(Refusal::Large { .. })) {
        sent.push(TOO_LARGE.to_owned());
    }
    if material.picked {
        sent.push(if material.merges { MERGED } else { PICKED }.to_owned());
    }
    let account = proposal.account.as_ref();
    let mut facts = vec![("Sends", sent), ("To", vec![account.map_or_else(|| proposal.lacking.clone(), |account| account.shown())])];
    facts.extend(account.map(|account| {
        (MODEL, vec![approval::chosen(account, proposal.offer.picked || proposal.rehearsed, proposal.asking)])
    }));
    facts.extend(account.map(|account| ("Paid by", vec![account.charge.clone()])));
    facts.push(("Left out", vec![leaves(proposal, material), NEVER.to_owned()]));
    facts.extend(account.map(|account| ("Settings", vec![settings(account)])));
    if !material.notes.is_empty() {
        facts.push(("Note", material.notes.clone()));
    }
    facts
}

pub(super) fn stopped(refused: &Refused, limits: &Limits) -> String {
    match refused {
        Refused::Commits(count) => format!(
            "These are {} commits, and a walkthrough covers {} at most. Compare with a closer branch, or select fewer commits.",
            grouped(*count),
            limits.commits
        ),
        Refused::Files(count) => format!(
            "This selection changes {} files. Your current settings allow at most {}. Raise the limit in Preferences → OpenAI or select fewer commits.",
            grouped(*count),
            grouped(limits.files)
        ),
        Refused::Sources(count) => format!(
            "These changes need {} source references. A walkthrough can use at most {}. Each message and each side of a file can need its own reference. Compare with a closer branch or select fewer commits.",
            grouped(*count),
            grouped(super::manifest::ROOM)
        ),
        Refused::Failed(problem) => format!("The changes could not be read. {}", problem.text()),
    }
}

pub(super) fn standing(proposal: &Proposal, limits: &Limits) -> String {
    let account = proposal.account.as_ref();
    match (proposal.sending, &proposal.refusal, account) {
        _ if proposal.reading => "Reading the changes…".to_owned(),
        _ if proposal.material.is_none() => "There is nothing to send.".to_owned(),
        (Sending::Checking, ..) => "Preparing. Checking that nothing has changed…".to_owned(),
        (Sending::Going, _, Some(account)) => going(proposal, account),
        (_, Some(Refusal::Model), _) if proposal.asking => FINDING.to_owned(),
        (Sending::Sent, _, Some(account)) => format!("Sent to {}.", account.shown()),
        (_, Some(refusal), _) => refusal.text(limits),
        (_, None, Some(account)) => {
            let model = account.model.as_ref().map(|model| format!(", for {}", model.name)).unwrap_or_default();
            let sized = size(proposal.tally.bytes as u64);
            if proposal.sending == Sending::Failed {
                format!("No walkthrough was written. The reason is at the top of this page. Trying again sends {sized} to {}{model}.", account.shown())
            } else {
                format!("Sends {sized} to {}{model}.", account.shown())
            }
        }
        _ => String::new(),
    }
}

fn settings(account: &Account) -> String {
    match (account.means, account.service.as_str()) {
        (Means::Key, "OpenAI") => CAPPED.to_owned(),
        (Means::Key, service) => format!("With it go the model's name and three settings: {service} is asked to send the answer as it is written, not to store it for later retrieval, and to stop at a set length."),
        _ => SETTINGS.to_owned(),
    }
}

fn going(proposal: &Proposal, account: &Account) -> String {
    let service = &account.service;
    let writer = account.model.as_ref().map_or(service, |model| &model.name);
    match proposal.flight().map(|flight| flight.stage()).unwrap_or_default() {
        Stage::Preparing | Stage::Sending => format!("Sending the changes to {service}…"),
        Stage::Waiting => format!("Sent. Waiting for {service} to answer…"),
        Stage::Thinking => format!("{service} accepted the request. {writer} is thinking…"),
        Stage::Writing(words) => format!("{writer} is writing, {} so far…", plural(words, "word")),
        Stage::Checking | Stage::Landed => "Checking the article and its sources…".to_owned(),
    }
}

fn act(step: Step) -> view::Action {
    view::Action::Reader(Action::Propose(step))
}

fn ways() -> Ways {
    Ways { models: act(Step::Models(true)), again: act(Step::FindModels), copy: act(Step::CopyAnswer) }
}

fn format_card<T: Desk>(format: Format, proposal: &Proposal, cx: &Context<T>) -> AnyElement {
    let (chosen, locked) = (proposal.format == format, proposal.locked());
    let edge = if chosen { palette().accent } else { palette().line_strong };
    let card = div()
        .id(("reader-format", format as usize))
        .flex_1()
        .min_w(px(200.))
        .px_3()
        .py_2()
        .flex()
        .flex_col()
        .gap_1()
        .rounded(px(RADIUS))
        .border_1()
        .border_color(rgb(edge))
        .when(chosen, |d| d.bg(rgb(palette().raised)))
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(div().text_size(px(TEXT_BASE)).font_weight(FontWeight::SEMIBOLD).child(format.name()))
                .child(kit::grow())
                .when(chosen, |d| d.child(kit::icon("check").size(px(13.)).text_color(rgb(palette().accent)))),
        )
        .child(kit::muted(format.gives()));
    if locked {
        return card.opacity(0.7).into_any_element();
    }
    let card = card.cursor_pointer().hover(|s| s.bg(rgb(palette().hover))).focusable().focus(kit::ring_clear);
    proposal.roll.stopping(kit::pressable(card, act(Step::Write(format)), cx), 1, format as usize).into_any_element()
}

fn head<T: Desk>(proposal: &Proposal, limits: &Limits, cx: &Context<T>) -> [Div; HEAD] {
    let title = approval::heading("Create AI walkthrough", NOTHING_YET);
    let top = div().pt(px(28.)).pb(px(20.)).flex().flex_col().gap(px(18.)).child(title).children(proposal.told.as_ref().map(|told| said(told, &ways(), cx)));
    if let Some(refused) = &proposal.refused {
        let action = match refused {
            Refused::Failed(_) => Some(kit::btn("reader-proposal-again", "Try again").on(act(Step::Again), cx)),
            Refused::Files(_) => {
                let open = view::Action::Preferences(preferences::Action::Open(Some(preferences::Section::OpenAi)));
                Some(kit::btn("reader-file-limit", "Change file limit…").on(open, cx))
            }
            _ => None,
        };
        return [top.child(alert(stopped(refused, limits))).children(action.map(|button| div().flex().child(button))), div(), div()];
    }
    let Some(material) = &proposal.material else {
        let reading = div().flex().items_center().gap_2().child(kit::spinner("reader-gathering")).child(kit::muted("Reading the changes…"));
        return [top.child(reading), div(), div()];
    };
    let mut exact = proposal.readable().then(|| proposal.roll.stopping(kit::link("reader-exact", "Read the exact text", act(Step::Exact(true)), cx), 0, 0));
    let large = matches!(proposal.refusal, Some(Refusal::Large { .. }));
    let unchosen = proposal.account.as_ref().is_some_and(|account| account.model.is_none());
    let open = !proposal.offer.models.is_empty() && !proposal.locked() && (proposal.picking || unchosen);
    let facts = facts(proposal, material).into_iter().map(|(name, told)| {
        let sends = name == "Sends";
        let first = if sends && large { palette().modified } else { palette().text };
        let told = told.into_iter().enumerate().map(|(at, text)| words(text).when(at == 0, |d| d.text_color(rgb(first))));
        let more = match name {
            "Sends" => exact.take(),
            MODEL if !proposal.locked() && !open && !proposal.offer.models.is_empty() => {
                Some(kit::link("reader-change-model", "Change…", act(Step::Models(true)), cx))
            }
            "To" if !proposal.rehearsed && !proposal.locked() => {
                let label = if proposal.account.is_some() { "Change…" } else { CONNECT };
                Some(proposal.roll.stopping(kit::link("reader-connect", label, view::Action::OpenAi(Connect), cx), 0, 1))
            }
            _ => None,
        };
        let list = (name == MODEL && open).then(|| approval::models(proposal.account.as_ref(), &proposal.offer, |model| act(Step::Model(model)), cx));
        fact(name, div().children(told).children(more.map(|more| div().flex().child(more))).children(list))
    });
    let facts = div().flex().flex_col().gap(px(10.)).children(facts.collect::<Vec<_>>());
    let flagged = proposal.flagged();
    let ticks = div()
        .flex()
        .items_end()
        .gap_1()
        .child(div().text_size(px(TEXT_BASE)).font_weight(FontWeight::SEMIBOLD).child("What is included"))
        .when(flagged > 0, |d| d.child(kit::muted(format!("{flagged} may hold a secret, marked below")).pl(px(8.)).text_color(rgb(palette().modified))))
        .child(kit::grow())
        .children([("reader-tick-all", "Tick all", "Tick everything that is not marked", true), ("reader-tick-none", "Untick all", "Untick everything", false)].map(|(id, label, tip, on)| {
            let every = kit::btn(id, label).small().ghost().enabled(!proposal.locked()).tip(tip);
            proposal.roll.stopping(every.on(act(Step::IncludeAll(on)), cx), 2, usize::from(!on))
        }));
    let cards = Format::ALL.map(|format| format_card(format, proposal, cx));
    let article = div()
        .pb(px(18.))
        .flex()
        .flex_col()
        .gap_2()
        .child(div().text_size(px(TEXT_BASE)).font_weight(FontWeight::SEMIBOLD).child("The article"))
        .child(div().flex().flex_wrap().gap_2().children(cards));
    let included = div().pb(px(6.)).flex().flex_col().gap_2().child(ticks).child(kit::muted(CARE).line_height(px(17.)));
    [top.child(facts).pb(px(18.)), article, included]
}

fn looked<T: Desk>(proposal: &Proposal, row: usize, key: &Key, cx: &Context<T>) -> Stateful<Div> {
    let look = kit::btn(("reader-look-at", row), "Look").small().ghost().tip("Open this in Reader. Back returns here");
    proposal.roll.stopping(look.on(act(Step::Look(key.clone())), cx), HEAD + row, 1)
}

fn part_row<T: Desk>(proposal: &Proposal, row: usize, index: usize, part: &Part, cx: &Context<T>) -> Div {
    let on = proposal.included.contains(&part.key);
    let note = approval::marked(&part.findings);
    let name = match &part.file {
        Some(file) => kit::file_label(("reader-part-label", index), file.status, &file.path, file.from.as_deref()).into_any_element(),
        None => kit::fit(part.title.clone()).size(TEXT_BASE).grow().into_any_element(),
    };
    let tip = match &note {
        Some(note) => format!("{}\n{note}. It is sent only if you tick it.", part.title),
        None => part.title.clone(),
    };
    let toggle = div()
        .id(("reader-part", index))
        .flex_1()
        .min_w_0()
        .h_full()
        .px(px(6.))
        .flex()
        .items_center()
        .gap_2()
        .rounded(px(RADIUS_CHIP))
        .child(kit::checkbox(on))
        .child(div().flex_1().min_w_0().flex().items_center().gap_2().when(!on, |d| d.opacity(0.7)).child(name))
        .children(note.map(noted))
        .child(kit::muted(size(part.text.len() as u64)).flex_shrink_0().whitespace_nowrap())
        .tooltip(kit::tip(tip));
    let toggle = if proposal.locked() {
        toggle
    } else {
        let toggle = toggle.cursor_pointer().hover(|s| s.bg(rgb(palette().hover))).focusable().focus(kit::ring_clear);
        proposal.roll.stopping(kit::pressable(toggle, act(Step::Include(part.key.clone(), !on)), cx), HEAD + row, 0)
    };
    proposal.roll.line().child(toggle).child(looked(proposal, row, &part.key, cx))
}

fn left_row<T: Desk>(proposal: &Proposal, row: usize, index: usize, left: &Left, cx: &Context<T>) -> Div {
    let file = &left.file;
    proposal.roll.line()
        .child(
            div()
                .flex_1()
                .min_w_0()
                .h_full()
                .px(px(6.))
                .flex()
                .items_center()
                .gap_2()
                .child(div().w(px(14.)).flex_shrink_0().flex().justify_center().child(kit::icon("minus").size(px(12.)).text_color(rgb(palette().text_off))))
                .child(kit::file_label(("reader-left-label", index), file.status, &file.path, file.from.as_deref()))
                .child(kit::fit(left.why.text()).size(TEXT_SMALL).color(palette().text_3)),
        )
        .child(looked(proposal, row, &left.key, cx))
}

fn list<T: Desk>(proposal: &Proposal, material: &Material, cx: &Context<T>) -> Div {
    let rows = rows(material);
    proposal.roll.list(rows.len(), |at| match &rows[at] {
        Row::Heading(text) => proposal.roll.line().items_end().pb(px(4.)).pl(px(6.)).child(kit::label(text.clone())),
        Row::Part(index) => part_row(proposal, at, *index, &material.parts[*index], cx),
        Row::Left(index) => left_row(proposal, at, *index, &material.left[*index], cx),
    })
}

fn unconnected(proposal: &Proposal) -> bool {
    proposal.material.is_some() && proposal.account.is_none() && !proposal.rehearsed
}

pub(super) fn limited(proposal: &Proposal) -> bool {
    proposal.exact.is_none() && proposal.told.as_ref().is_some_and(|told| told.help == Some(Help::Usage))
}

fn foot<T: Desk>(proposal: &Proposal, limits: &Limits, cx: &Context<T>) -> Div {
    let busy = proposal.reading || matches!(proposal.sending, Sending::Checking | Sending::Going);
    let told = proposal.told.as_ref().filter(|_| proposal.exact.is_some());
    let text = told.map_or_else(|| standing(proposal, limits), |told| told.text.clone());
    let (sent, going) = (proposal.sending == Sending::Sent, proposal.locked());
    let (leave, leaving) = match proposal.sending {
        Sending::Sent => ("Back to the changes", "Close this without sending anything more"),
        Sending::Going => ("Read meanwhile", "Go back to the changes. The walkthrough is still written (Esc)"),
        _ => ("Not now", "Close this. Nothing is sent"),
    };
    let next = if going {
        kit::btn("reader-cancel", "Cancel").tip("Stop this request").on(act(Step::Cancel), cx)
    } else if unconnected(proposal) {
        kit::btn("reader-connect-first", CONNECT).primary().on(view::Action::OpenAi(Connect), cx)
    } else {
        let button = kit::btn("reader-generate", "Generate walkthrough").enabled(proposal.ready());
        if limited(proposal) { button } else { button.primary() }.on(act(Step::Generate), cx)
    };
    let lead = if busy {
        Some(kit::spinner("reader-proposal-busy"))
    } else {
        sent.then(|| kit::icon("ok").size(px(14.)).text_color(rgb(palette().added)).into_any_element())
    };
    approval::foot(lead, text, proposal.account.as_ref(), kit::btn("reader-not-now", leave).tip(leaving).on(act(Step::Leave), cx), next, cx)
}

fn waiting(proposal: &Proposal) -> Div {
    let time = proposal.flight().map(|flight| lasted(flight.lasted())).unwrap_or_default();
    let to = proposal.account.as_ref().map(|account| {
        let model = account.model.as_ref().map(|model| format!(", for {}", model.name)).unwrap_or_default();
        format!("One request was made to {}{model}. {}", account.shown(), account.charge)
    });
    approval::waiting("Writing the walkthrough", time, [WRITING.to_owned(), MEANWHILE.to_owned()].into_iter().chain(to))
}

fn exactly<T: Desk>(proposal: &Proposal, cx: &Context<T>) -> Div {
    let tally = &proposal.tally;
    let about = format!("{}, about {} tokens. This is everything that is sent about your changes.", size(tally.bytes as u64), rounded(tally.tokens));
    exact_bar(about, act(Step::Exact(false)), act(Step::Copy), cx)
}

pub(super) fn render<T: Desk>(app: &T, open: &Open, proposal: &Proposal, window: &Window, cx: &mut Context<T>) -> Div {
    let shell = div().flex_1().min_h_0().min_w_0().flex().flex_col();
    let limits = &app.ui().reader.limits;
    if let Some(prose) = &proposal.exact {
        let find = crate::find::bar(app, crate::find::Surface::Reader, cx);
        return shell
            .child(exactly(proposal, cx))
            .children(find)
            .child(sheet::whole(app.ui(), open, prose, window, cx))
            .child(foot(proposal, limits, cx));
    }
    if proposal.locked() {
        return shell.child(div().id("reader-waiting").flex_1().min_h_0().px(px(28.)).overflow_y_scroll().child(waiting(proposal))).child(foot(proposal, limits, cx));
    }
    proposal.roll.follow(window);
    let listed = proposal.material.as_ref().map(|material| list(proposal, material, cx));
    let head = head(proposal, limits, cx);
    shell.child(proposal.roll.page(["reader-proposal", "reader-proposal-scrollbar"], head, listed, cx)).child(foot(proposal, limits, cx))
}
