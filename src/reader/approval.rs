use super::{
    courier::{Account, Help, Means, Model, Offer, Stage, Told, Way},
    material::{Finding, Spot, plural},
    places::Side,
};
use crate::{
    kit,
    navigate::Action as Keyed,
    openai::Action::{Billing, Connect, Limits as Ceilings, Usage},
    paging::grouped,
    theme::{px, *},
    view::{self, Desk},
};
use gpui::{AnyElement, App, Context, Div, FocusHandle, Pixels, ScrollHandle, SharedString, Stateful, Window, div, point, prelude::*, rgb};
use std::{cell::Cell, ops::Range, rc::Rc, time::Duration};

const LANE: f32 = 760.;
const NAMES: f32 = 76.;
const FIRST: usize = 40;
const SPARE: usize = 8;
const STEP: f32 = 48.;
pub(crate) const HEAD: usize = 4;
const MODELS: usize = 12;
pub(crate) const MODEL: &str = "Model";
pub(crate) const CONNECT: &str = "Connect OpenAI…";
pub(crate) const FINDING: &str = "Asking which models this connection offers…";

pub(crate) struct Roll<const N: usize> {
    pub(crate) scroll: ScrollHandle,
    row: f32,
    stops: Vec<[FocusHandle; N]>,
    followed: Cell<Option<usize>>,
    pressed: Rc<Cell<bool>>,
    kept: Cell<Option<f32>>,
}

impl<const N: usize> Roll<N> {
    pub(crate) fn new(row: f32) -> Self {
        Self { scroll: ScrollHandle::new(), row, stops: Vec::new(), followed: Cell::new(None), pressed: Rc::default(), kept: Cell::new(None) }
    }

    pub(crate) fn hold(&mut self, rows: usize, cx: &mut App) {
        self.stops.resize_with((HEAD + rows).max(self.stops.len()), || std::array::from_fn(|_| cx.focus_handle().tab_stop(true)));
    }

    pub(crate) fn to_top(&self) {
        self.scroll.set_offset(point(Pixels::ZERO, Pixels::ZERO));
    }

    pub(crate) fn scrolled(&self) -> (f32, f32) {
        (-f32::from(self.scroll.offset().y), f32::from(self.scroll.max_offset().y))
    }

    pub(crate) fn key(&self, action: Keyed) {
        let (scroll, most) = (&self.scroll, f32::from(self.scroll.max_offset().y));
        let (top, height) = (-f32::from(scroll.offset().y), f32::from(scroll.bounds().size.height));
        let wanted = match action {
            Keyed::Step(by) => top + by as f32 * STEP,
            Keyed::Page(by) => top + by as f32 * height * 0.9,
            Keyed::Home | Keyed::First => 0.,
            Keyed::End | Keyed::Last => most,
            _ => return,
        };
        scroll.set_offset(point(Pixels::ZERO, Pixels::from(-wanted.clamp(0., most))));
    }

    pub(crate) fn stopping(&self, control: Stateful<Div>, at: usize, beside: usize) -> Stateful<Div> {
        control.when_some(self.stops.get(at).map(|stops| &stops[beside]), |control, handle| control.track_focus(handle))
    }

    fn stop_focused(&self, window: &Window) -> Option<usize> {
        self.stops.iter().position(|stops| stops.iter().any(|stop| stop.is_focused(window)))
    }

    pub(crate) fn focused(&self, window: &Window) -> Option<usize> {
        self.stop_focused(window)?.checked_sub(HEAD)
    }

    fn tall(&self) -> f32 {
        f32::from(whole_px(self.row))
    }

    pub(crate) fn line(&self) -> Div {
        div().w_full().h(whole_px(self.row)).flex_shrink_0().flex().items_center().gap_2()
    }

    fn top_of(&self, index: usize) -> Option<f32> {
        let scroll = &self.scroll;
        Some(f32::from(scroll.bounds_for_item(HEAD)?.top() - scroll.bounds().top()) + index as f32 * self.tall())
    }

    pub(crate) fn in_view(&self, index: usize) -> bool {
        let (scroll, row) = (&self.scroll, self.tall());
        self.place_of(index).is_some_and(|top| top >= 0. && top + row <= f32::from(scroll.bounds().size.height))
    }

    pub(crate) fn place_of(&self, index: usize) -> Option<f32> {
        self.top_of(index).map(|top| top + f32::from(self.scroll.offset().y))
    }

    pub(crate) fn stay(&self) {
        self.kept.set(self.place_of(0));
    }

    fn steadied(&self) -> Div {
        let Some(list) = self.scroll.bounds_for_item(HEAD) else { return div() };
        let Some(place) = self.kept.take() else { return div() };
        self.scroll.scroll_to_top_of_item(HEAD + 1);
        let above = gpui::px(-place) - list.size.height;
        div().flex_shrink_0().mt(above).mb(-above)
    }

    pub(crate) fn follow(&self, window: &Window) {
        let at = self.stop_focused(window);
        let moved = self.followed.replace(at) != at;
        if self.pressed.take() || !moved {
            return;
        }
        let (Some(at), scroll) = (at, &self.scroll) else { return };
        let Some(index) = at.checked_sub(HEAD) else { return scroll.scroll_to_item(at) };
        let Some(top) = self.top_of(index) else { return };
        let (row, height, offset) = (self.tall(), f32::from(scroll.bounds().size.height), f32::from(scroll.offset().y));
        let (highest, lowest) = (row - top, height - top - row * 2.);
        scroll.set_offset(point(Pixels::ZERO, gpui::px(offset.clamp(highest, lowest.max(highest)).min(0.))));
    }

    pub(crate) fn visible(&self, count: usize) -> Range<usize> {
        let (scroll, row) = (&self.scroll, self.tall());
        let Some(list) = scroll.bounds_for_item(HEAD).filter(|list| list.size.height > Pixels::ZERO) else { return 0..count.min(FIRST) };
        let from = f32::from(scroll.bounds().top() - list.top()) - f32::from(scroll.offset().y);
        let first = ((from / row).floor().max(0.) as usize).saturating_sub(SPARE).min(count);
        let seen = (f32::from(scroll.bounds().size.height) / row).ceil() as usize + SPARE * 2 + 1;
        first..(first + seen).min(count)
    }

    pub(crate) fn list(&self, count: usize, draw: impl FnMut(usize) -> Div) -> Div {
        let (seen, row) = (self.visible(count), self.tall());
        let space = |count: usize| div().w_full().flex_shrink_0().h(gpui::px(count as f32 * row));
        lane(div().flex().flex_col().child(space(seen.start)).children(seen.clone().map(draw)).child(space(count - seen.end)))
    }

    pub(crate) fn page<T: Desk>(&self, names: [&'static str; 2], head: [Div; HEAD], listed: Option<Div>, cx: &mut Context<T>) -> Div {
        let desk = cx.entity().downgrade();
        let unmeasured = listed.is_some() && self.scroll.bounds_for_item(HEAD).is_none();
        let measured = if unmeasured {
            div().on_children_prepainted(move |_, _, cx| {
                let _ = desk.update(cx, |_, cx| cx.notify());
            })
        } else {
            div()
        };
        let pressed = self.pressed.clone();
        let steadied = listed.is_some().then(|| self.steadied());
        let page = measured
            .id(names[0])
            .capture_any_mouse_down(move |_, window, _| {
                pressed.set(true);
                window.refresh();
            })
            .size_full()
            .px(px(28.))
            .flex()
            .flex_col()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .children(head.map(lane))
            .children(listed)
            .children(steadied)
            .child(div().h(px(48.)).flex_shrink_0());
        div().flex_1().min_h_0().relative().child(page).child(kit::scrollbar(names[1], &self.scroll))
    }
}

pub(crate) fn rounded(tokens: usize) -> String {
    let step = if tokens < 1_000 { 10 } else if tokens < 10_000 { 100 } else { 1_000 };
    grouped(tokens.div_ceil(step) * step)
}

pub(crate) fn marked(findings: &[Finding]) -> Option<String> {
    let one = |found: &Finding| match found.spot {
        Spot::Name => format!("May be {}", found.what),
        Spot::Line(place) if place.side == Side::Old => format!("Looks like {}, deleted line {}", found.what, place.line),
        Spot::Line(place) => format!("Looks like {}, line {}", found.what, place.line),
    };
    let first = one(findings.first()?);
    Some(if findings.len() > 1 { format!("{first}, and {} more", findings.len() - 1) } else { first })
}

pub(crate) fn lasted(time: Duration) -> String {
    match time.as_secs() {
        seconds @ 0..60 => plural(seconds as usize, "second"),
        seconds => format!("{} min {:02} s", seconds / 60, seconds % 60),
    }
}

pub(crate) fn broken_off(why: &str, stage: Stage, service: &str) -> String {
    match stage {
        Stage::Preparing => format!("{why} Nothing was sent."),
        Stage::Sending => format!("{why} Part of the changes may already have reached {service}."),
        _ => format!("{why} {service} may still count what it had written toward your usage."),
    }
}

pub(crate) fn chosen(account: &Account, picked: bool, asking: bool) -> String {
    match &account.model {
        Some(model) if picked => format!("{}.", model.name),
        Some(model) => format!("{}, suggested by FastKraken.", model.name),
        None if asking => FINDING.to_owned(),
        None => "None is chosen yet.".to_owned(),
    }
}

pub(crate) fn lane(inner: Div) -> Div {
    div().w_full().flex().flex_shrink_0().justify_center().child(inner.w_full().max_w(px(LANE)).min_w_0())
}

pub(crate) fn words(text: impl Into<SharedString>) -> Div {
    div().text_size(px(TEXT_BASE)).line_height(px(19.)).text_color(rgb(palette().text_2)).child(text.into())
}

pub(crate) fn fact(name: &'static str, value: Div) -> Div {
    div()
        .flex()
        .items_start()
        .gap_3()
        .child(div().w(px(NAMES)).flex_shrink_0().pt(px(1.)).text_size(px(TEXT_BASE)).line_height(px(19.)).text_color(rgb(palette().text_3)).child(name))
        .child(value.flex_1().min_w_0().flex().flex_col().gap_1())
}

pub(crate) fn alert(text: impl Into<SharedString>) -> Div {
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

pub(crate) struct Ways {
    pub(crate) models: view::Action,
    pub(crate) again: view::Action,
    pub(crate) copy: view::Action,
}

fn aid<T: Desk>(help: Help, ways: &Ways, cx: &Context<T>) -> Stateful<Div> {
    let (label, action) = match help {
        Help::Usage => ("Manage usage", view::Action::OpenAi(Usage)),
        Help::Billing => ("Open billing", view::Action::OpenAi(Billing)),
        Help::Limits => ("Open limits", view::Action::OpenAi(Ceilings)),
        Help::Connection => ("Change connection…", view::Action::OpenAi(Connect)),
        Help::Model => ("Choose another model", ways.models.clone()),
        Help::Again => ("Ask again", ways.again.clone()),
        Help::Look => ("Look again", ways.again.clone()),
    };
    let button = kit::btn("reader-help-with-it", label).small();
    if help == Help::Usage { button.primary() } else { button }.on(action, cx)
}

pub(crate) fn said<T: Desk>(told: &Told, ways: &Ways, cx: &Context<T>) -> Div {
    let aid = told.help.map(|help| aid(help, ways, cx));
    let copy = told.answer.as_ref().map(|_| kit::btn("reader-copy-answer", "Copy the answer").small().icon("copy").on(ways.copy.clone(), cx));
    let buttons = (aid.is_some() || copy.is_some()).then(|| div().flex().gap_2().children(aid).children(copy));
    div().flex().flex_col().gap_2().child(alert(told.text.clone())).children(buttons)
}

pub(crate) fn models<T: Desk>(account: Option<&Account>, offer: &Offer, more: Option<view::Action>, pick: impl Fn(Model) -> view::Action, cx: &Context<T>) -> Div {
    let chosen = account.and_then(|account| account.model.as_ref());
    let is = |model: &Model| chosen.is_some_and(|chosen| chosen.slug == model.slug);
    let most = if more.is_some() && offer.models.len() > MODELS + 1 { MODELS } else { usize::MAX };
    let more = more.filter(|_| most < usize::MAX).map(|more| kit::btn("reader-more-models", "More…").small().ghost().on(more, cx));
    let each = offer.models.iter().enumerate().filter(|(at, model)| *at < most || is(model)).map(|(at, model)| {
        let on = is(model);
        let one = kit::btn(("reader-model", at), model.name.clone()).small().selected(on).tip(model.slug.clone());
        one.on(pick(model.clone()), cx)
    });
    div().flex().flex_col().gap_2().child(div().flex().flex_wrap().gap_1().children(each).children(more)).children(offer.note.clone().map(words))
}

pub(crate) fn noted(note: String) -> Div {
    div()
        .flex_shrink_0()
        .max_w(px(300.))
        .flex()
        .items_center()
        .gap_1()
        .child(kit::icon("alert").size(px(12.)).text_color(rgb(palette().modified)))
        .child(kit::fit(note).size(TEXT_SMALL).color(palette().modified))
}

pub(crate) fn heading(title: &'static str, text: &'static str) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_1()
        .child(div().text_size(px(20.)).line_height(px(28.)).font_weight(gpui::FontWeight::SEMIBOLD).child(title))
        .child(words(text))
}

fn paying<T: Desk>(account: Option<&Account>, cx: &Context<T>) -> Option<Div> {
    let account = account?;
    let (text, plan) = match (account.way, account.means) {
        (Way::Agents, _) => ("Counts towards the plan or key that Pi is signed in with", false),
        (Way::Request, Means::Plan) => ("Using ChatGPT plan", true),
        (Way::Request, Means::Key) => ("Billed to the organization that owns this API key", false),
    };
    let usage = plan.then(|| kit::link("reader-usage", "Manage usage", view::Action::OpenAi(Usage), cx));
    Some(div().flex().items_center().gap_2().child(kit::muted(text)).children(usage))
}

pub(crate) fn foot<T: Desk>(lead: Option<AnyElement>, text: String, account: Option<&Account>, leave: Stateful<Div>, next: Stateful<Div>, cx: &Context<T>) -> Div {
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
        .children(lead)
        .child(div().flex_1().min_w_0().flex().flex_col().child(words(text)).children(paying(account, cx)))
        .child(leave.flex_shrink_0())
        .child(next.flex_shrink_0())
}

pub(crate) fn waiting(title: &'static str, time: String, steps: Option<Div>, told: impl IntoIterator<Item = String>) -> Div {
    let title = div()
        .flex()
        .items_center()
        .gap_3()
        .child(kit::spinner("reader-writing"))
        .child(div().text_size(px(20.)).line_height(px(28.)).font_weight(gpui::FontWeight::SEMIBOLD).child(title))
        .child(kit::muted(time));
    lane(div().pt(px(48.)).flex().flex_col().gap(px(14.)).child(title).children(steps).children(told.into_iter().map(words)))
}

pub(crate) fn exact_bar<T: Desk>(about: String, back: view::Action, copy: view::Action, cx: &Context<T>) -> Div {
    div()
        .h(px(40.))
        .flex_shrink_0()
        .px_3()
        .flex()
        .items_center()
        .gap_2()
        .border_b_1()
        .border_color(rgb(palette().line))
        .child(kit::btn("reader-exact-back", "Back to the preview").small().ghost().icon("chevron-left").tip("Back to the choices (Esc)").on(back, cx))
        .child(kit::fit(about).size(TEXT_SMALL).color(palette().text_2).grow())
        .child(kit::btn("reader-exact-copy", "Copy").small().icon("copy").tip("Copy the whole text").on(copy, cx))
}
