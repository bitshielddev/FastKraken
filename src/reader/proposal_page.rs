use super::{
    Action,
    brief::Format,
    courier::{Account, Help, Means, Stage, Told},
    limits::Limits,
    material::{Finding, Key, Left, Material, Part, Refused, Spot, listed, plural},
    proposal::{Proposal, Sending, Step},
    places::Side,
    request::Refusal,
    sheet,
    state::Open,
};
use crate::{
    conflict::size,
    kit,
    openai::Action::{Billing, Connect, Limits as Ceilings, Usage},
    paging::grouped,
    theme::{px, *},
    view::{self, Desk},
};
use gpui::{AnyElement, Context, Div, FocusHandle, FontWeight, Pixels, SharedString, Stateful, Window, div, point, prelude::*, rgb};
use std::{ops::Range, time::Duration};

const LANE: f32 = 760.;
const NAMES: f32 = 76.;
const FIRST: usize = 40;
const SPARE: usize = 8;
const HEAD: usize = 3;
const MODEL: &str = "Model";
const CONNECT: &str = "Connect OpenAI…";

const NOTHING_YET: &str = "Nothing from this repository is sent until you choose Generate walkthrough.";
const WRITING: &str = "This can take a few minutes. The article is shown once it is whole and its sources have been checked.";
const MEANWHILE: &str = "You can read the changes meanwhile, or work in another tab. Closing Reader or opening other changes in it cancels the walkthrough.";
const FINDING: &str = "Asking which models this connection offers…";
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

fn rounded(tokens: usize) -> String {
    let step = if tokens < 1_000 { 10 } else if tokens < 10_000 { 100 } else { 1_000 };
    grouped(tokens.div_ceil(step) * step)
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
        let name = match &account.model {
            Some(model) if proposal.offer.picked || proposal.rehearsed => format!("{}.", model.name),
            Some(model) => format!("{}, suggested by FastKraken.", model.name),
            None if proposal.asking => FINDING.to_owned(),
            None => "None is chosen yet.".to_owned(),
        };
        (MODEL, vec![name])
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
            "These change {} files, and a walkthrough covers {} at most. Compare with a closer branch, or select fewer commits.",
            grouped(*count),
            limits.files
        ),
        Refused::Failed(problem) => format!("The changes could not be read. {}", problem.text()),
    }
}

pub(super) fn marked(findings: &[Finding]) -> Option<String> {
    let one = |found: &Finding| match found.spot {
        Spot::Name => format!("May be {}", found.what),
        Spot::Line(place) if place.side == Side::Old => format!("Looks like {}, deleted line {}", found.what, place.line),
        Spot::Line(place) => format!("Looks like {}, line {}", found.what, place.line),
    };
    let first = one(findings.first()?);
    Some(if findings.len() > 1 { format!("{first}, and {} more", findings.len() - 1) } else { first })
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

pub(super) fn lasted(time: Duration) -> String {
    match time.as_secs() {
        seconds @ 0..60 => plural(seconds as usize, "second"),
        seconds => format!("{} min {:02} s", seconds / 60, seconds % 60),
    }
}

fn act(step: Step) -> view::Action {
    view::Action::Reader(Action::Propose(step))
}

fn lane(inner: Div) -> Div {
    div().w_full().flex().flex_shrink_0().justify_center().child(inner.w_full().max_w(px(LANE)).min_w_0())
}

fn words(text: impl Into<SharedString>) -> Div {
    div().text_size(px(TEXT_BASE)).line_height(px(19.)).text_color(rgb(palette().text_2)).child(text.into())
}

fn fact(name: &'static str, value: Div) -> Div {
    div()
        .flex()
        .items_start()
        .gap_3()
        .child(div().w(px(NAMES)).flex_shrink_0().pt(px(1.)).text_size(px(TEXT_BASE)).line_height(px(19.)).text_color(rgb(palette().text_3)).child(name))
        .child(value.flex_1().min_w_0().flex().flex_col().gap_1())
}

fn aid<T: Desk>(help: Help, cx: &Context<T>) -> Stateful<Div> {
    let (label, action) = match help {
        Help::Usage => ("Manage usage", view::Action::OpenAi(Usage)),
        Help::Billing => ("Open billing", view::Action::OpenAi(Billing)),
        Help::Limits => ("Open limits", view::Action::OpenAi(Ceilings)),
        Help::Connection => ("Change connection…", view::Action::OpenAi(Connect)),
        Help::Model => ("Choose another model", act(Step::Models(true))),
        Help::Again => ("Ask again", act(Step::FindModels)),
    };
    let button = kit::btn("reader-help-with-it", label).small();
    if help == Help::Usage { button.primary() } else { button }.on(action, cx)
}

fn said<T: Desk>(told: &Told, cx: &Context<T>) -> Div {
    let aid = told.help.map(|help| aid(help, cx));
    let copy = told.answer.as_ref().map(|_| kit::btn("reader-copy-answer", "Copy the answer").small().icon("copy").on(act(Step::CopyAnswer), cx));
    let buttons = (aid.is_some() || copy.is_some()).then(|| div().flex().gap_2().children(aid).children(copy));
    div().flex().flex_col().gap_2().child(alert(told.text.clone())).children(buttons)
}

fn models<T: Desk>(proposal: &Proposal, cx: &Context<T>) -> Div {
    let chosen = proposal.account.as_ref().and_then(|account| account.model.as_ref());
    let each = proposal.offer.models.iter().enumerate().map(|(at, model)| {
        let on = chosen.is_some_and(|chosen| chosen.slug == model.slug);
        let one = kit::btn(("reader-model", at), model.name.clone()).small().selected(on).tip(model.slug.clone());
        one.on(act(Step::Model(model.clone())), cx)
    });
    div().flex().flex_col().gap_2().child(div().flex().flex_wrap().gap_1().children(each)).children(proposal.offer.note.clone().map(words))
}

fn alert(text: String) -> Div {
    div()
        .px_3()
        .py_2()
        .flex()
        .items_start()
        .gap_2()
        .rounded(px(RADIUS))
        .bg(rgb(palette().raised))
        .child(div().pt(px(3.)).child(kit::icon("alert").size(px(13.)).text_color(rgb(palette().modified))))
        .child(words(text).flex_1().min_w_0().text_color(rgb(palette().text)))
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
    stopping(kit::pressable(card, act(Step::Write(format)), cx), proposal, 1, format as usize).into_any_element()
}

pub(super) fn stops(material: &Material) -> usize {
    HEAD + rows(material).len()
}

fn stopping(control: Stateful<Div>, proposal: &Proposal, at: usize, beside: usize) -> Stateful<Div> {
    let handle: Option<&FocusHandle> = proposal.stops.get(at).map(|stops| &stops[beside]);
    control.when_some(handle, |control, handle| control.track_focus(handle))
}

fn stop_focused(proposal: &Proposal, window: &Window) -> Option<usize> {
    proposal.stops.iter().position(|stops| stops.iter().any(|stop| stop.is_focused(window)))
}

pub(super) fn focused(proposal: &Proposal, window: &Window) -> Option<usize> {
    stop_focused(proposal, window)?.checked_sub(HEAD)
}

fn top_of(proposal: &Proposal, index: usize) -> Option<f32> {
    let (scroll, row) = (&proposal.scroll, f32::from(whole_px(ROW)));
    Some(f32::from(scroll.bounds_for_item(HEAD)?.top() - scroll.bounds().top()) + index as f32 * row)
}

pub(super) fn in_view(proposal: &Proposal, index: usize) -> bool {
    let (scroll, row) = (&proposal.scroll, f32::from(whole_px(ROW)));
    let top = top_of(proposal, index).map(|top| top + f32::from(scroll.offset().y));
    top.is_some_and(|top| top >= 0. && top + row <= f32::from(scroll.bounds().size.height))
}

fn follow(proposal: &Proposal, window: &Window) {
    let at = stop_focused(proposal, window);
    let moved = proposal.followed.replace(at) != at;
    if proposal.pressed.take() || !moved {
        return;
    }
    let (Some(at), scroll) = (at, &proposal.scroll) else { return };
    let Some(index) = at.checked_sub(HEAD) else { return scroll.scroll_to_item(at) };
    let Some(top) = top_of(proposal, index) else { return };
    let (row, height, offset) = (f32::from(whole_px(ROW)), f32::from(scroll.bounds().size.height), f32::from(scroll.offset().y));
    let (highest, lowest) = (row - top, height - top - row * 2.);
    scroll.set_offset(point(Pixels::ZERO, gpui::px(offset.clamp(highest, lowest.max(highest)).min(0.))));
}

fn head<T: Desk>(proposal: &Proposal, limits: &Limits, cx: &Context<T>) -> [Div; HEAD] {
    let title = div()
        .flex()
        .flex_col()
        .gap_1()
        .child(div().text_size(px(20.)).line_height(px(28.)).font_weight(FontWeight::SEMIBOLD).child("Create AI walkthrough"))
        .child(words(NOTHING_YET));
    let top = div().pt(px(28.)).pb(px(20.)).flex().flex_col().gap(px(18.)).child(title).children(proposal.told.as_ref().map(|told| said(told, cx)));
    if let Some(refused) = &proposal.refused {
        let failed = matches!(refused, Refused::Failed(_));
        let again = div().flex().child(kit::btn("reader-proposal-again", "Try again").on(act(Step::Again), cx));
        return [top.child(alert(stopped(refused, limits))).when(failed, |d| d.child(again)), div(), div()];
    }
    let Some(material) = &proposal.material else {
        let reading = div().flex().items_center().gap_2().child(kit::spinner("reader-gathering")).child(kit::muted("Reading the changes…"));
        return [top.child(reading), div(), div()];
    };
    let mut exact = proposal.readable().then(|| stopping(kit::link("reader-exact", "Read the exact text", act(Step::Exact(true)), cx), proposal, 0, 0));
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
                Some(stopping(kit::link("reader-connect", label, view::Action::OpenAi(Connect), cx), proposal, 0, 1))
            }
            _ => None,
        };
        let list = (name == MODEL && open).then(|| models(proposal, cx));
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
            stopping(every.on(act(Step::IncludeAll(on)), cx), proposal, 2, usize::from(!on))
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
    stopping(look.on(act(Step::Look(key.clone())), cx), proposal, HEAD + row, 1)
}

fn line() -> Div {
    div().w_full().h(whole_px(ROW)).flex_shrink_0().flex().items_center().gap_2()
}

fn part_row<T: Desk>(proposal: &Proposal, row: usize, index: usize, part: &Part, cx: &Context<T>) -> Div {
    let on = proposal.included.contains(&part.key);
    let noted = marked(&part.findings);
    let name = match &part.file {
        Some(file) => kit::file_label(("reader-part-label", index), file.status, &file.path, file.from.as_deref()).into_any_element(),
        None => kit::fit(part.title.clone()).size(TEXT_BASE).grow().into_any_element(),
    };
    let tip = match &noted {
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
        .children(noted.map(|note| {
            div()
                .flex_shrink_0()
                .max_w(px(300.))
                .flex()
                .items_center()
                .gap_1()
                .child(kit::icon("alert").size(px(12.)).text_color(rgb(palette().modified)))
                .child(kit::fit(note).size(TEXT_SMALL).color(palette().modified))
        }))
        .child(kit::muted(size(part.text.len() as u64)).flex_shrink_0().whitespace_nowrap())
        .tooltip(kit::tip(tip));
    let toggle = if proposal.locked() {
        toggle
    } else {
        let toggle = toggle.cursor_pointer().hover(|s| s.bg(rgb(palette().hover))).focusable().focus(kit::ring_clear);
        stopping(kit::pressable(toggle, act(Step::Include(part.key.clone(), !on)), cx), proposal, HEAD + row, 0)
    };
    line().child(toggle).child(looked(proposal, row, &part.key, cx))
}

fn left_row<T: Desk>(proposal: &Proposal, row: usize, index: usize, left: &Left, cx: &Context<T>) -> Div {
    let file = &left.file;
    line()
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

pub(super) fn visible(proposal: &Proposal, count: usize) -> Range<usize> {
    let (scroll, row) = (&proposal.scroll, f32::from(whole_px(ROW)));
    let Some(list) = scroll.bounds_for_item(HEAD).filter(|list| list.size.height > gpui::Pixels::ZERO) else { return 0..count.min(FIRST) };
    let from = f32::from(scroll.bounds().top() - list.top()) - f32::from(scroll.offset().y);
    let first = ((from / row).floor().max(0.) as usize).saturating_sub(SPARE).min(count);
    let seen = (f32::from(scroll.bounds().size.height) / row).ceil() as usize + SPARE * 2 + 1;
    first..(first + seen).min(count)
}

fn list<T: Desk>(proposal: &Proposal, material: &Material, cx: &Context<T>) -> Div {
    let (rows, row) = (rows(material), f32::from(whole_px(ROW)));
    let seen = visible(proposal, rows.len());
    let space = |count: usize| div().w_full().flex_shrink_0().h(gpui::px(count as f32 * row));
    let drawn = seen.clone().zip(&rows[seen.clone()]).map(|(at, row)| match row {
        Row::Heading(text) => line().items_end().pb(px(4.)).pl(px(6.)).child(kit::label(text.clone())),
        Row::Part(index) => part_row(proposal, at, *index, &material.parts[*index], cx),
        Row::Left(index) => left_row(proposal, at, *index, &material.left[*index], cx),
    });
    lane(div().flex().flex_col().child(space(seen.start)).children(drawn).child(space(rows.len() - seen.end)))
}

fn paying<T: Desk>(proposal: &Proposal, cx: &Context<T>) -> Option<Div> {
    let account = proposal.account.as_ref()?;
    let (text, plan) = match account.means {
        Means::Plan => ("Using ChatGPT plan", true),
        Means::Key => ("Billed to the organization that owns this API key", false),
    };
    let usage = plan.then(|| kit::link("reader-usage", "Manage usage", view::Action::OpenAi(Usage), cx));
    Some(div().flex().items_center().gap_2().child(kit::muted(text)).children(usage))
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
    div()
        .min_h(px(48.))
        .flex_shrink_0()
        .px_3()
        .py_2()
        .flex()
        .items_center()
        .gap_2()
        .bg(rgb(palette().panel))
        .border_t_1()
        .border_color(rgb(palette().line))
        .when(busy, |d| d.child(kit::spinner("reader-proposal-busy")))
        .when(sent, |d| d.child(kit::icon("ok").size(px(14.)).text_color(rgb(palette().added))))
        .child(div().flex_1().min_w_0().flex().flex_col().child(words(text)).children(paying(proposal, cx)))
        .child(kit::btn("reader-not-now", leave).tip(leaving).on(act(Step::Leave), cx).flex_shrink_0())
        .child(next.flex_shrink_0())
}

fn waiting(proposal: &Proposal) -> Div {
    let time = proposal.flight().map(|flight| lasted(flight.lasted())).unwrap_or_default();
    let to = proposal.account.as_ref().map(|account| {
        let model = account.model.as_ref().map(|model| format!(", for {}", model.name)).unwrap_or_default();
        format!("One request was made to {}{model}. {}", account.shown(), account.charge)
    });
    let title = div()
        .flex()
        .items_center()
        .gap_3()
        .child(kit::spinner("reader-writing"))
        .child(div().text_size(px(20.)).line_height(px(28.)).font_weight(FontWeight::SEMIBOLD).child("Writing the walkthrough"))
        .child(kit::muted(time));
    lane(div().pt(px(48.)).flex().flex_col().gap(px(14.)).child(title).child(words(WRITING)).child(words(MEANWHILE)).children(to.map(words)))
}

fn exactly<T: Desk>(proposal: &Proposal, cx: &Context<T>) -> Div {
    let tally = &proposal.tally;
    let about = format!("{}, about {} tokens. This is everything that is sent about your changes.", size(tally.bytes as u64), rounded(tally.tokens));
    div()
        .h(px(40.))
        .flex_shrink_0()
        .px_3()
        .flex()
        .items_center()
        .gap_2()
        .border_b_1()
        .border_color(rgb(palette().line))
        .child(kit::btn("reader-exact-back", "Back to the preview").small().ghost().icon("chevron-left").tip("Back to the choices (Esc)").on(act(Step::Exact(false)), cx))
        .child(kit::fit(about).size(TEXT_SMALL).color(palette().text_2).grow())
        .child(kit::btn("reader-exact-copy", "Copy").small().icon("copy").tip("Copy the whole text").on(act(Step::Copy), cx))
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
    follow(proposal, window);
    let desk = cx.entity().downgrade();
    let listed = proposal.material.as_ref().map(|material| list(proposal, material, cx));
    let unmeasured = listed.is_some() && proposal.scroll.bounds_for_item(HEAD).is_none();
    let measured = if unmeasured {
        div().on_children_prepainted(move |_, _, cx| {
            let _ = desk.update(cx, |_, cx| cx.notify());
        })
    } else {
        div()
    };
    let pressed = proposal.pressed.clone();
    let page = measured
        .id("reader-proposal")
        .capture_any_mouse_down(move |_, window, _| {
            pressed.set(true);
            window.refresh();
        })
        .size_full()
        .px(px(28.))
        .flex()
        .flex_col()
        .overflow_y_scroll()
        .track_scroll(&proposal.scroll)
        .children(head(proposal, limits, cx).map(lane))
        .children(listed)
        .child(div().h(px(48.)).flex_shrink_0());
    shell
        .child(div().flex_1().min_h_0().relative().child(page).child(kit::scrollbar("reader-proposal-scrollbar", &proposal.scroll)))
        .child(foot(proposal, limits, cx))
}
