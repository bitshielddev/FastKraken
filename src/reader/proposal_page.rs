use super::{
    Action,
    brief::Format,
    limits::Limits,
    material::{Finding, Key, Left, Material, Part, Refused, Spot, plural},
    proposal::{Proposal, Sending, Step},
    places::Side,
    request::Refusal,
    sheet,
    state::Open,
};
use crate::{
    conflict::size,
    kit,
    paging::grouped,
    theme::{px, *},
    view::{self, Desk},
};
use gpui::{AnyElement, Context, Div, FontWeight, SharedString, Window, div, prelude::*, rgb};
use std::ops::Range;

const LANE: f32 = 760.;
const NAMES: f32 = 76.;
const FIRST: usize = 40;
const SPARE: usize = 8;

const NOTHING_YET: &str = "Nothing is sent until you choose Generate walkthrough.";
const NEVER: &str = "Never sent: uncommitted changes, other commits, who wrote them and when, commit IDs, and where this repository is on your Mac.";
const CARE: &str = "Names, messages, deleted lines and the lines around a change can hold private details. Anything that looks like a password or a key is marked and left unticked, but this check cannot find everything. Read the exact text if you are unsure.";
const TOO_LARGE: &str = "That is more than one request holds. Untick some of it below, and the exact text can be read once it fits.";
const PICKED: &str = "Each commit's own changes are sent, so commits you skipped are not.";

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
        rows.push(Row::Heading("Cannot be sent as text".to_owned()));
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
    let parts = [
        (unticked > 0).then(|| format!("{unticked} not ticked below")),
        (!material.left.is_empty()).then(|| format!("{} that cannot be sent as text", plural(material.left.len(), "file"))),
    ];
    let parts: Vec<String> = parts.into_iter().flatten().collect();
    let people = material.parts.iter().filter(|part| proposal.included.contains(&part.key)).map(|part| part.people).sum::<usize>();
    let left = if parts.is_empty() { "Nothing from this selection.".to_owned() } else { format!("{}.", parts.join(", and ")) };
    let people = match people {
        0 => String::new(),
        1 => " 1 line that names someone, at the end of a message.".to_owned(),
        count => format!(" {count} lines that name people, at the end of messages."),
    };
    let left = left[..1].to_uppercase() + &left[1..];
    format!("{left}{people}")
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
        (Sending::Checking, ..) => "Checking that nothing has changed…".to_owned(),
        (Sending::Going, _, Some(account)) => format!("Sending to {}…", account.service),
        (Sending::Sent, _, Some(account)) => format!("Sent to {}.", account.shown()),
        (_, Some(refusal), _) => refusal.text(limits),
        (_, None, Some(account)) => format!("Sends {} to {}.", size(proposal.tally.bytes as u64), account.shown()),
        _ => String::new(),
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

fn format_card<T: Desk>(format: Format, chosen: bool, cx: &Context<T>) -> AnyElement {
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
        .cursor_pointer()
        .hover(|s| s.bg(rgb(palette().hover)))
        .focusable()
        .focus(kit::ring_clear)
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
    kit::pressable(card, act(Step::Write(format)), cx).into_any_element()
}

fn head<T: Desk>(proposal: &Proposal, limits: &Limits, cx: &Context<T>) -> Div {
    let title = div()
        .flex()
        .flex_col()
        .gap_1()
        .child(div().text_size(px(20.)).line_height(px(28.)).font_weight(FontWeight::SEMIBOLD).child("Create walkthrough"))
        .child(words(NOTHING_YET));
    let top = div().pt(px(28.)).pb(px(20.)).flex().flex_col().gap(px(18.)).child(title).children(proposal.told.clone().map(alert));
    if let Some(refused) = &proposal.refused {
        let failed = matches!(refused, Refused::Failed(_));
        let again = div().flex().child(kit::btn("reader-proposal-again", "Try again").on(act(Step::Again), cx));
        return top.child(alert(stopped(refused, limits))).when(failed, |d| d.child(again));
    }
    let Some(material) = &proposal.material else {
        return top.child(div().flex().items_center().gap_2().child(kit::spinner("reader-gathering")).child(kit::muted("Reading the changes…")));
    };
    let exact = kit::link("reader-exact", "Read the exact text", act(Step::Exact(true)), cx);
    let large = matches!(proposal.refusal, Some(Refusal::Large { .. }));
    let account = proposal.account.as_ref();
    let facts = div()
        .flex()
        .flex_col()
        .gap(px(10.))
        .child(fact(
            "Sends",
            div()
                .child(words(sends(proposal, material)).text_color(rgb(if large { palette().modified } else { palette().text })))
                .when(large, |d| d.child(words(TOO_LARGE)))
                .when(material.picked, |d| d.child(words(PICKED)))
                .when(proposal.readable(), |d| d.child(div().flex().child(exact))),
        ))
        .child(fact(
            "To",
            div().child(words(account.map_or_else(|| "No account is connected.".to_owned(), |account| account.shown())).text_color(rgb(palette().text))),
        ))
        .children(account.map(|account| fact("Paid by", div().child(words(account.charge.clone()).text_color(rgb(palette().text))))))
        .child(fact("Left out", div().child(words(leaves(proposal, material)).text_color(rgb(palette().text))).child(words(NEVER))));
    let flagged = proposal.flagged();
    let ticks = div()
        .flex()
        .items_end()
        .gap_1()
        .child(div().text_size(px(TEXT_BASE)).font_weight(FontWeight::SEMIBOLD).child("What is included"))
        .when(flagged > 0, |d| d.child(kit::muted(format!("{flagged} may hold a secret, marked below")).pl(px(8.)).text_color(rgb(palette().modified))))
        .child(kit::grow())
        .child(kit::btn("reader-tick-all", "Tick all").small().ghost().tip("Tick everything that is not marked").on(act(Step::IncludeAll(true)), cx))
        .child(kit::btn("reader-tick-none", "Untick all").small().ghost().on(act(Step::IncludeAll(false)), cx));
    let cards = Format::ALL.map(|format| format_card(format, proposal.format == format, cx));
    top.child(facts)
        .child(
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(div().text_size(px(TEXT_BASE)).font_weight(FontWeight::SEMIBOLD).child("The article"))
                .child(div().flex().flex_wrap().gap_2().children(cards)),
        )
        .child(div().flex().flex_col().gap_2().child(ticks).child(kit::muted(CARE).line_height(px(17.))))
        .pb(px(6.))
}

fn looked<T: Desk>(id: usize, key: &Key, cx: &Context<T>) -> AnyElement {
    kit::btn(("reader-look-at", id), "Look").small().ghost().tip("Open this in Reader. Back returns here").on(act(Step::Look(key.clone())), cx).into_any_element()
}

fn line() -> Div {
    div().w_full().h(whole_px(ROW)).flex_shrink_0().flex().items_center().gap_2()
}

fn part_row<T: Desk>(proposal: &Proposal, index: usize, part: &Part, cx: &Context<T>) -> Div {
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
        .cursor_pointer()
        .hover(|s| s.bg(rgb(palette().hover)))
        .focusable()
        .focus(kit::ring_clear)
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
    line().child(kit::pressable(toggle, act(Step::Include(part.key.clone(), !on)), cx)).child(looked(index, &part.key, cx))
}

fn left_row<T: Desk>(index: usize, left: &Left, cx: &Context<T>) -> Div {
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
        .child(looked(usize::MAX - index, &left.key, cx))
}

pub(super) fn visible(proposal: &Proposal, count: usize) -> Range<usize> {
    let (scroll, row) = (&proposal.scroll, f32::from(whole_px(ROW)));
    let Some(list) = scroll.bounds_for_item(1).filter(|list| list.size.height > gpui::Pixels::ZERO) else { return 0..count.min(FIRST) };
    let from = f32::from(scroll.bounds().top() - list.top()) - f32::from(scroll.offset().y);
    let first = ((from / row).floor().max(0.) as usize).saturating_sub(SPARE).min(count);
    let seen = (f32::from(scroll.bounds().size.height) / row).ceil() as usize + SPARE * 2 + 1;
    first..(first + seen).min(count)
}

fn list<T: Desk>(proposal: &Proposal, material: &Material, cx: &Context<T>) -> Div {
    let (rows, row) = (rows(material), f32::from(whole_px(ROW)));
    let seen = visible(proposal, rows.len());
    let space = |count: usize| div().w_full().flex_shrink_0().h(gpui::px(count as f32 * row));
    let drawn = rows[seen.clone()].iter().map(|row| match row {
        Row::Heading(text) => line().items_end().pb(px(4.)).pl(px(6.)).child(kit::label(text.clone())),
        Row::Part(index) => part_row(proposal, *index, &material.parts[*index], cx),
        Row::Left(index) => left_row(*index, &material.left[*index], cx),
    });
    lane(div().flex().flex_col().child(space(seen.start)).children(drawn).child(space(rows.len() - seen.end)))
}

fn foot<T: Desk>(proposal: &Proposal, limits: &Limits, cx: &Context<T>) -> Div {
    let busy = proposal.reading || matches!(proposal.sending, Sending::Checking | Sending::Going);
    let told = proposal.told.is_some() && proposal.exact.is_some();
    let text = if told { proposal.told.clone().unwrap_or_default() } else { standing(proposal, limits) };
    let sent = proposal.sending == Sending::Sent;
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
        .child(words(text).flex_1().min_w_0())
        .child(kit::btn("reader-not-now", if sent { "Back to the changes" } else { "Not now" }).tip("Close this without sending anything more").on(act(Step::Leave), cx).flex_shrink_0())
        .child(kit::btn("reader-generate", "Generate walkthrough").primary().enabled(proposal.ready()).on(act(Step::Generate), cx).flex_shrink_0())
}

fn exactly<T: Desk>(proposal: &Proposal, cx: &Context<T>) -> Div {
    let tally = &proposal.tally;
    let about = format!("{}, about {} tokens. This is everything that is sent.", size(tally.bytes as u64), rounded(tally.tokens));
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
    let desk = cx.entity().downgrade();
    let listed = proposal.material.as_ref().map(|material| list(proposal, material, cx));
    let unmeasured = listed.is_some() && proposal.scroll.bounds_for_item(1).is_none();
    let measured = if unmeasured {
        div().on_children_prepainted(move |_, _, cx| {
            let _ = desk.update(cx, |_, cx| cx.notify());
        })
    } else {
        div()
    };
    let page = measured
        .id("reader-proposal")
        .size_full()
        .px(px(28.))
        .flex()
        .flex_col()
        .overflow_y_scroll()
        .track_scroll(&proposal.scroll)
        .child(lane(head(proposal, limits, cx)))
        .children(listed)
        .child(div().h(px(48.)).flex_shrink_0());
    shell
        .child(div().flex_1().min_h_0().relative().child(page).child(kit::scrollbar("reader-proposal-scrollbar", &proposal.scroll)))
        .child(foot(proposal, limits, cx))
}
