use super::{
    Action,
    approval::{self, CONNECT, HEAD, FINDING, MODEL, Ways, alert, exact_bar, fact, lasted, noted, rounded, said, words},
    brief::Format,
    courier::{Account, Help, Means, Stage, Way},
    crew::{Pass, Progress},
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
const MEANWHILE: &str = "You can read the changes meanwhile, close Reader or work in another tab, and will be told when it is ready. Closing this tab or quitting cancels it.";
const NEVER: &str = "FastKraken adds no authors, dates, commit IDs or uncommitted changes, and does not say where this repository is on your Mac. Messages are sent as they were written, less any lines counted here, so they can still name people and commits.";
const CARE: &str = "Names, messages, deleted lines and the lines around a change can hold private details. Anything that looks like a password or a key is marked and left unticked, but this check cannot find everything. Read the exact text if you are unsure.";
const SETTINGS: &str = "With it go the model's name and two settings: OpenAI sends the answer as it is written, and does not store it for later retrieval.";
const CAPPED: &str = "With it go the model's name and three settings: OpenAI sends the answer as it is written, does not store it for later retrieval, and stops at a set length.";
const TOO_LARGE: &str = "That is more than one request holds. Choose agents above to have all of it read, or untick some of it below. The exact text can be read once it fits.";
const PICKED: &str = "Each commit's own changes are sent, so commits you skipped are not.";
const MERGED: &str = "Each commit's own changes are sent. A merge sends everything it brought in, so that can include commits you skipped.";

const TEAMWORK: &str = "A second agent checks the article against the code before it is shown, unless that check fails or the run comes to its cap first. The end of the article says so. A big change takes longer than a small one, because agents go through every file they can read.";
const ALONE: &str = "One agent reads it and writes the article. Another checks the article against the code.";
const WIDER: &str = "Any other file of this project, as it was before or after these changes, when they need it to understand one. So you approve the change as a whole here, and not an exact text. The article ends with what was read, and names what was not.";
const SHUT: &str = "Files that usually hold passwords stay closed, and lines that look like a password or a key are taken out.";
const BOUND: &str = "Pi starts in an empty folder with its own tools, extensions and instructions turned off. The agents can only read, through FastKraken. They cannot change a file or run a command.";
const HELD: &str = "Anything that looks like a password or a key is marked here and held back unless you tick it, but this check cannot find everything. Names, messages and deleted lines can hold private details too.";
const CLEAR: &str = "Nothing here was marked, and every file can be read.";
const SEEKING: &str = "Looking for Pi on this Mac…";
const PI: &str = "The agents run in Pi, which is free, and use the plan or key you sign in with there.";

pub(super) enum Row {
    Heading(String),
    Part(usize),
    Left(usize),
}

pub(super) fn rows(material: &Material, way: Way) -> Vec<Row> {
    let mut rows = Vec::new();
    let mut under = None;
    if way == Way::Agents {
        let marked = || material.parts.iter().enumerate().filter(|(_, part)| !part.findings.is_empty());
        if marked().next().is_some() {
            rows.push(Row::Heading("May hold a secret".to_owned()));
            rows.extend(marked().map(|(index, _)| Row::Part(index)));
        }
        if !material.left.is_empty() {
            rows.push(Row::Heading("Cannot be read".to_owned()));
            rows.extend((0..material.left.len()).map(Row::Left));
        }
        return rows;
    }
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
    let (unticked, agents) = (proposal.tally.omitted - material.left.len(), proposal.way == Way::Agents);
    let people = material.parts.iter().filter(|part| proposal.included.contains(&part.key)).map(|part| part.people).sum::<usize>();
    let parts = [
        (unticked > 0).then(|| if agents { format!("{unticked} marked and not ticked below") } else { format!("{unticked} not ticked below") }),
        (!material.left.is_empty()).then(|| format!("{} that cannot be {}", plural(material.left.len(), "file"), if agents { "read" } else { "sent" })),
        match people {
            0 => None,
            1 => Some("1 line of a message that names someone".to_owned()),
            count => Some(format!("{count} lines of messages that name people")),
        },
    ];
    let parts: Vec<String> = parts.into_iter().flatten().collect();
    if parts.is_empty() { "Nothing from this selection.".to_owned() } else { format!("{}.", listed(&parts)) }
}

fn crewed(proposal: &Proposal, material: &Material) -> Vec<(&'static str, Vec<String>)> {
    let readers = proposal.plan.map_or(0, |plan| plan.readers);
    let how = match readers {
        0 => ALONE.to_owned(),
        _ => format!("That is too much for one agent, so it is shared out. {} read a share each and leave notes, one writes the article from the notes and the code, and another checks it.", plural(readers, "agent")),
    };
    let account = proposal.account.as_ref();
    let to = match account {
        Some(account) => vec![account.shown()],
        None if proposal.asking => vec![SEEKING.to_owned()],
        None => vec![proposal.lacking.clone(), PI.to_owned()],
    };
    let glanced = proposal.plan.map_or(0, |plan| plan.glanced);
    let long = (glanced > 0).then(|| format!("Recorded data and lock files can be very long. Of {} here the agents get the first pages, and open more when they need to. The article says how far they read.", plural(glanced, "such file")));
    let mut facts = vec![("Reads", [sends(proposal, material), how].into_iter().chain(long).collect()), ("May open", vec![WIDER.to_owned(), SHUT.to_owned()]), ("To", to)];
    if let Some(account) = account {
        facts.push((MODEL, vec![approval::chosen(account, true, proposal.asking)]));
        let most = proposal.plan.map(|plan| format!("At most {}. Then it stops.", plan.cap.shown()));
        facts.push(("Uses", most.into_iter().chain([account.charge.clone()]).collect()));
    }
    facts.push(("Left out", vec![leaves(proposal, material), NEVER.to_owned()]));
    facts.push(("Safety", vec![BOUND.to_owned()]));
    if !material.notes.is_empty() {
        facts.push(("Note", material.notes.clone()));
    }
    facts
}

pub(super) fn facts(proposal: &Proposal, material: &Material) -> Vec<(&'static str, Vec<String>)> {
    if proposal.way == Way::Agents {
        return crewed(proposal, material);
    }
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

pub(super) fn stopped(refused: &Refused, way: Way, limits: &Limits) -> String {
    let most = match refused {
        _ if way == Way::Request => None,
        Refused::Commits(count) => Some((*count, limits.commits, "commits")),
        Refused::Files(count) => Some((*count, limits.files, "changed files")),
        Refused::Sources(count) => Some((*count, limits.sources, "source references")),
        Refused::Failed(_) => None,
    };
    if let Some((count, most, what)) = most {
        return format!("These changes come to {} {what}, and FastKraken can lay out {} for agents at most.", grouped(count), grouped(most));
    }
    match refused {
        Refused::Commits(count) => format!(
            "These are {} commits, and one request covers {} at most. Choose agents above to have all of them read, compare with a closer branch, or select fewer commits.",
            grouped(*count),
            limits.commits
        ),
        Refused::Files(count) => format!(
            "This selection changes {} files. For one request your settings allow {} at most. Agents can read far more. Choose them above, raise the limit in Preferences → OpenAI, or select fewer commits.",
            grouped(*count),
            grouped(limits.files)
        ),
        Refused::Sources(count) => format!(
            "These changes need {} source references. One request can use at most {}. Each message and each side of a file can need its own reference. Choose agents above to have all of it read, compare with a closer branch, or select fewer commits.",
            grouped(*count),
            grouped(limits.sources)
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
        (_, Some(Refusal::Account), _) if proposal.way == Way::Agents => if proposal.asking { SEEKING } else { "Pi is not ready yet. Get it ready, or have it written with one request." }.to_owned(),
        (_, Some(Refusal::Nothing), _) if proposal.way == Way::Agents => "There is nothing here that agents could read.".to_owned(),
        (_, Some(Refusal::Model), _) if proposal.asking => FINDING.to_owned(),
        (Sending::Sent, _, Some(account)) => format!("Sent to {}.", account.shown()),
        (_, Some(refusal), _) => refusal.text(limits),
        (_, None, Some(account)) => {
            let model = account.model.as_ref().map(|model| format!(", for {}", model.name)).unwrap_or_default();
            let sized = size(proposal.tally.bytes as u64);
            if proposal.way == Way::Agents {
                let most = proposal.plan.map(|plan| plan.cap.shown()).unwrap_or_default();
                let starts = format!("starts agents on {}{model}, for at most {most}.", account.shown());
                return if proposal.sending == Sending::Failed { format!("No walkthrough was written. The reason is at the top of this page. Trying again {starts}") } else { format!("Generate walkthrough {starts}") };
            }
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Mark {
    Done,
    Now,
    Later,
}

fn progress(proposal: &Proposal) -> Option<Progress> {
    proposal.flight().filter(|_| proposal.way == Way::Agents)?.ledger().progress()
}

pub(super) fn steps(proposal: &Proposal) -> Vec<(Mark, String)> {
    let Some(progress) = progress(proposal) else { return Vec::new() };
    let checking = proposal.flight().is_some_and(|flight| matches!(flight.stage(), Stage::Checking | Stage::Landed));
    let mark = |pass: Pass| match (pass as usize).cmp(&(progress.pass as usize)) {
        _ if checking => Mark::Done,
        std::cmp::Ordering::Less => Mark::Done,
        std::cmp::Ordering::Equal => Mark::Now,
        std::cmp::Ordering::Greater => Mark::Later,
    };
    let mut steps = Vec::new();
    if progress.readers > 0 {
        let (read, files) = (grouped(progress.read), plural(progress.files, "file"));
        let short = if progress.pass > Pass::Reading && progress.read < progress.files { ". Their notes leave out the rest, so the writer is told which files those are" } else { "" };
        steps.push((mark(Pass::Reading), format!("Read the change, shared out to {}. {read} of {files} done{short}", plural(progress.readers, "agent"))));
    }
    steps.push((mark(Pass::Writing), if progress.readers > 0 { "Write the article from their notes and the code" } else { "Read the change and write the article" }.to_owned()));
    steps.push((mark(Pass::Reviewing), "Check the article against the code, by an agent that did not write it".to_owned()));
    let mend = match progress.findings {
        0 => "Go over the article again if the check finds something".to_owned(),
        count => format!("Go over the article again. The check raised {}", plural(count, "point")),
    };
    steps.push((mark(Pass::Mending), mend));
    steps
}

pub(super) fn spent(proposal: &Proposal) -> Option<String> {
    let ledger = proposal.flight().filter(|_| proposal.way == Way::Agents)?.ledger();
    let most = ledger.most().map(|most| format!(", of at most {}", rounded(most as usize))).unwrap_or_default();
    Some(format!("Used so far: {} tokens in {}{most}.", grouped(ledger.usage().fresh() as usize), plural(ledger.asked(), "request")))
}

fn going(proposal: &Proposal, account: &Account) -> String {
    if let Some(progress) = progress(proposal) {
        let now = match progress.pass {
            Pass::Reading => "Agents are reading the change…",
            Pass::Writing => "An agent is writing the article…",
            Pass::Reviewing => "Another agent is checking the article…",
            Pass::Mending => "The writer is going over the article again…",
        };
        return format!("{now} {}", spent(proposal).unwrap_or_default());
    }
    if proposal.way == Way::Agents {
        return "Starting Pi…".to_owned();
    }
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

fn card<T: Desk>(proposal: &Proposal, id: (&'static str, usize), at: usize, name: &'static str, gives: &'static str, chosen: bool, step: Step, cx: &Context<T>) -> AnyElement {
    let edge = if chosen { palette().accent } else { palette().line_strong };
    let card = div()
        .id(id)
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
                .child(div().text_size(px(TEXT_BASE)).font_weight(FontWeight::SEMIBOLD).child(name))
                .child(kit::grow())
                .when(chosen, |d| d.child(kit::icon("check").size(px(13.)).text_color(rgb(palette().accent)))),
        )
        .child(kit::muted(gives).line_height(px(17.)));
    if proposal.locked() {
        return card.opacity(0.7).into_any_element();
    }
    let card = card.cursor_pointer().hover(|s| s.bg(rgb(palette().hover))).focusable().focus(kit::ring_clear);
    proposal.roll.stopping(kit::pressable(card, act(step), cx), at, id.1).into_any_element()
}

fn format_card<T: Desk>(format: Format, proposal: &Proposal, cx: &Context<T>) -> AnyElement {
    card(proposal, ("reader-format", format as usize), 2, format.name(), format.gives(), proposal.format == format, Step::Write(format), cx)
}

fn way_card<T: Desk>(way: Way, proposal: &Proposal, cx: &Context<T>) -> AnyElement {
    let (name, gives) = match way {
        Way::Agents => ("Agents, through Pi", "They read the change in pieces, however long it is, write the article, and check it against the code. Takes longer and uses more of your plan."),
        Way::Request => ("One request", "Everything goes to the model at once, and you can read the exact text first. Quicker, but a big change does not fit."),
    };
    card(proposal, ("reader-way", way as usize), 0, name, gives, proposal.way == way, Step::By(way), cx)
}

fn block(title: &'static str) -> Div {
    div().pb(px(18.)).flex().flex_col().gap_2().child(div().text_size(px(TEXT_BASE)).font_weight(FontWeight::SEMIBOLD).child(title))
}

fn head<T: Desk>(proposal: &Proposal, limits: &Limits, cx: &Context<T>) -> [Div; HEAD] {
    let title = approval::heading("Create AI walkthrough", NOTHING_YET);
    let cards = [Way::Agents, Way::Request].map(|way| way_card(way, proposal, cx));
    let choice = (!proposal.rehearsed).then(|| block("How it is written").pb_0().child(div().flex().flex_wrap().gap_2().children(cards)));
    let top = div().pt(px(28.)).pb(px(20.)).flex().flex_col().gap(px(18.)).child(title).children(proposal.told.as_ref().map(|told| said(told, &ways(), cx))).children(choice);
    if let Some(refused) = &proposal.refused {
        let action = match refused {
            Refused::Failed(_) => Some(kit::btn("reader-proposal-again", "Try again").on(act(Step::Again), cx)),
            Refused::Files(_) if proposal.way == Way::Request => {
                let open = view::Action::Preferences(preferences::Action::Open(Some(preferences::Section::OpenAi)));
                Some(kit::btn("reader-file-limit", "Change file limit…").on(open, cx))
            }
            _ => None,
        };
        return [top.child(alert(stopped(refused, proposal.way, limits))).children(action.map(|button| div().flex().child(button))), div(), div(), div()];
    }
    let Some(material) = &proposal.material else {
        let reading = div().flex().items_center().gap_2().child(kit::spinner("reader-gathering")).child(kit::muted("Reading the changes…"));
        return [top.child(reading), div(), div(), div()];
    };
    let mut exact = proposal.readable().then(|| proposal.roll.stopping(kit::link("reader-exact", "Read the exact text", act(Step::Exact(true)), cx), 1, 0));
    let large = matches!(proposal.refusal, Some(Refusal::Large { .. }));
    let unchosen = proposal.account.as_ref().is_some_and(|account| account.model.is_none());
    let open = !proposal.offer.models.is_empty() && !proposal.locked() && (proposal.picking || unchosen);
    let agents = proposal.way == Way::Agents;
    let facts = facts(proposal, material).into_iter().map(|(name, told)| {
        let sends = name == "Sends";
        let first = if sends && large { palette().modified } else { palette().text };
        let told = told.into_iter().enumerate().map(|(at, text)| words(text).when(at == 0, |d| d.text_color(rgb(first))));
        let more = match name {
            "Sends" => exact.take(),
            MODEL if !proposal.locked() && !open && !proposal.offer.models.is_empty() => {
                Some(kit::link("reader-change-model", "Change…", act(Step::Models(true)), cx))
            }
            "To" if agents => {
                let open = |url: &str| view::Action::Handoff(crate::handoff::Action::OpenUrl(url.to_owned()));
                let get = (proposal.account.is_none() && !proposal.asking).then(|| kit::link("reader-get-pi", "Open pi.dev", open(crate::pi::HOME), cx));
                get.map(|get| proposal.roll.stopping(get, 1, 1))
            }
            "To" if !proposal.rehearsed && !proposal.locked() => {
                let label = if proposal.account.is_some() { "Change…" } else { CONNECT };
                Some(proposal.roll.stopping(kit::link("reader-connect", label, view::Action::OpenAi(Connect), cx), 1, 1))
            }
            _ => None,
        };
        let list = (name == MODEL && open).then(|| approval::models(proposal.account.as_ref(), &proposal.offer, (agents && !proposal.wide).then(|| act(Step::AllModels)), |model| act(Step::Model(model)), cx));
        fact(name, div().children(told).children(more.map(|more| div().flex().child(more))).children(list))
    });
    let facts = div().flex().flex_col().gap(px(10.)).children(facts.collect::<Vec<_>>());
    let facts = div().pb(px(18.)).child(facts);
    let cards = Format::ALL.map(|format| format_card(format, proposal, cx));
    let article = block("The article").child(div().flex().flex_wrap().gap_2().children(cards));
    if agents {
        let clear = rows(material, Way::Agents).is_empty();
        let held = block("Held back").pb(px(6.)).child(kit::muted(if clear { CLEAR } else { HELD }).line_height(px(17.)));
        return [top, facts, article, held];
    }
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
            proposal.roll.stopping(every.on(act(Step::IncludeAll(on)), cx), 3, usize::from(!on))
        }));
    let included = div().pb(px(6.)).flex().flex_col().gap_2().child(ticks).child(kit::muted(CARE).line_height(px(17.)));
    [top, facts, article, included]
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
        Some(note) => format!("{}\n{note}. It is {} only if you tick it.", part.title, if proposal.way == Way::Agents { "read" } else { "sent" }),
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
    let rows = rows(material, proposal.way);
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
    let seeking = proposal.way == Way::Agents && proposal.asking && proposal.account.is_none();
    let busy = proposal.reading || seeking || matches!(proposal.sending, Sending::Checking | Sending::Going);
    let told = proposal.told.as_ref().filter(|_| proposal.exact.is_some());
    let text = told.map_or_else(|| standing(proposal, limits), |told| told.text.clone());
    let (sent, going, agents) = (proposal.sending == Sending::Sent, proposal.locked(), proposal.way == Way::Agents);
    let (leave, leaving) = match proposal.sending {
        Sending::Sent => ("Back to the changes", "Close this without sending anything more"),
        Sending::Going => ("Read meanwhile", "Go back to the changes. The walkthrough is still written (Esc)"),
        _ => ("Not now", "Close this. Nothing is sent"),
    };
    let next = if going {
        kit::btn("reader-cancel", "Cancel").tip(if agents { "Stop the agents" } else { "Stop this request" }).on(act(Step::Cancel), cx)
    } else if agents && proposal.account.is_none() {
        kit::btn("reader-look-for-pi", "Look again").primary().enabled(!proposal.asking && !proposal.reading).on(act(Step::FindModels), cx)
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

fn step_row(mark: Mark, text: String) -> Div {
    let sign = match mark {
        Mark::Done => kit::icon("ok").size(px(14.)).text_color(rgb(palette().added)).into_any_element(),
        Mark::Now => kit::icon("chevron-right").size(px(14.)).text_color(rgb(palette().accent)).into_any_element(),
        Mark::Later => div().size(px(5.)).rounded(px(3.)).bg(rgb(palette().text_off)).into_any_element(),
    };
    let ink = if mark == Mark::Now { palette().text } else { palette().text_2 };
    let sign = div().w(px(16.)).h(px(19.)).flex_shrink_0().flex().items_center().justify_center().child(sign);
    div().flex().items_start().gap_2().child(sign).child(words(text).flex_1().min_w_0().text_color(rgb(ink)))
}

fn waiting(proposal: &Proposal) -> Div {
    let time = proposal.flight().map(|flight| lasted(flight.lasted())).unwrap_or_default();
    if proposal.way == Way::Agents {
        let steps = steps(proposal).into_iter().map(|(mark, text)| step_row(mark, text));
        let steps = div().flex().flex_col().gap(px(6.)).children(steps);
        let to = proposal.account.as_ref().map(|account| {
            let model = account.model.as_ref().map(|model| format!(", with {}", model.name)).unwrap_or_default();
            format!("The agents run on {}{model}. {}", account.shown(), account.charge)
        });
        return approval::waiting("Writing the walkthrough", time, Some(steps), spent(proposal).into_iter().chain([TEAMWORK.to_owned(), MEANWHILE.to_owned()]).chain(to));
    }
    let to = proposal.account.as_ref().map(|account| {
        let model = account.model.as_ref().map(|model| format!(", for {}", model.name)).unwrap_or_default();
        format!("One request was made to {}{model}. {}", account.shown(), account.charge)
    });
    approval::waiting("Writing the walkthrough", time, None, [WRITING.to_owned(), MEANWHILE.to_owned()].into_iter().chain(to))
}

fn exactly<T: Desk>(proposal: &Proposal, cx: &Context<T>) -> Div {
    let tally = &proposal.tally;
    let about = format!("{}, about {} tokens. This is everything that is sent about your changes.", size(tally.bytes as u64), rounded(tally.tokens));
    exact_bar(about, act(Step::Exact(false)), act(Step::Copy), cx)
}

pub(super) fn render<T: Desk>(app: &T, open: &Open, proposal: &Proposal, window: &Window, cx: &mut Context<T>) -> Div {
    let shell = div().flex_1().min_h_0().min_w_0().flex().flex_col();
    let limits = &app.ui().reader.bounds();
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
