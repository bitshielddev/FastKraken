use super::{
    Action, Scope,
    away::Run,
    proposal,
    shelf::{Keeping, Listed, Saved, Shelf},
    state::{self, Due},
    telling,
    walkthrough::Walkthrough,
};
use crate::{
    Tab, kit,
    navigate::{self, Action as Key},
    notice::Notice,
    theme::{px, *},
    view::{self, Desk, Tone, Ui},
};
use gpui::{AnyElement, Context, Div, ScrollStrategy, UniformListScrollHandle, Window, div, prelude::*, rgb, uniform_list};
use std::ops::Range;

const WIDTH: f32 = 600.;
const TALL: f32 = 48.;
const MOST: usize = 8;
const ABOUT: &str = "AI walkthroughs of this repository, saved on this computer when they were written. They quote its code, and only your user account can read them.";
const EMPTY: &str = "No walkthrough of this repository is saved yet. Each one is saved here as soon as it is written.";
const NOWHERE: &str = "FastKraken has no folder for its settings, so walkthroughs cannot be saved.";

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Step {
    Open,
    Close,
    Read(String),
    Ask(Doomed),
    Keep,
    Remove(Doomed),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Doomed {
    One(String),
    All,
}

#[derive(Default)]
pub(crate) struct Shelves {
    open: bool,
    held: Option<Listed>,
    doomed: Option<Doomed>,
    cursor: Option<usize>,
    ticket: u64,
    scroll: UniformListScrollHandle,
}

enum Row<'a> {
    Run(Run),
    Saved(&'a Saved),
}

impl Shelves {
    pub(crate) fn open(&self) -> bool {
        self.open
    }

    pub(crate) fn held(&self) -> Option<&Listed> {
        self.held.as_ref()
    }

    pub(super) fn close(&mut self) {
        (self.open, self.held, self.doomed, self.cursor) = (false, None, None, None);
        self.ticket += 1;
    }
}

impl state::State {
    pub(crate) fn shelves(&self) -> &Shelves {
        &self.shelves
    }
}

fn rows(ui: &Ui) -> Vec<Row<'_>> {
    let saved = ui.reader.shelves.held.iter().flat_map(|held| &held.saved).map(Row::Saved);
    ui.reader.runs().into_iter().map(Row::Run).chain(saved).collect()
}

pub(super) fn dispatch(tab: &mut Tab, step: Step, window: &mut Window, cx: &mut Context<Tab>) {
    match step {
        Step::Open => {
            if tab.repo.is_none() || tab.ui.dialog_open() {
                return;
            }
            tab.ui.menu = None;
            tab.ui.reader.shelves.close();
            tab.ui.reader.shelves.open = true;
            refresh(tab, cx);
            view::focus(&tab.ui, window, cx);
        }
        Step::Close => {
            tab.ui.reader.shelves.close();
            view::focus(&tab.ui, window, cx);
        }
        Step::Read(id) => read(tab, id, window, cx),
        Step::Ask(doomed) => tab.ui.reader.shelves.doomed = Some(doomed),
        Step::Keep => {
            tab.ui.reader.shelves.doomed = None;
            view::focus(&tab.ui, window, cx);
        }
        Step::Remove(doomed) => {
            remove(tab, doomed, window, cx);
            view::focus(&tab.ui, window, cx);
        }
    }
    cx.notify();
}

pub(super) fn refresh(tab: &mut Tab, cx: &mut Context<Tab>) {
    let shelves = &mut tab.ui.reader.shelves;
    if !shelves.open {
        return;
    }
    shelves.ticket += 1;
    let ticket = shelves.ticket;
    let (Some(repo), Some(shelf)) = (tab.repo.clone(), Shelf::of(cx)) else { return };
    Tab::work(cx, move || shelf.list(repo.common_dir()), move |tab, listed, cx| {
        let shelves = &mut tab.ui.reader.shelves;
        if shelves.ticket == ticket {
            shelves.held = Some(listed);
            let count = rows(&tab.ui).len();
            let shelves = &mut tab.ui.reader.shelves;
            shelves.cursor = shelves.cursor.map(|at| at.min(count.saturating_sub(1))).filter(|_| count > 0);
            cx.notify();
        }
    });
}

fn read(tab: &mut Tab, id: String, window: &mut Window, cx: &mut Context<Tab>) {
    tab.ui.reader.shelves.close();
    view::focus(&tab.ui, window, cx);
    let Some(shelf) = Shelf::of(cx) else { return };
    let ticket = tab.ui.reader.shelves.ticket;
    let work = cx.background_executor().spawn(async move { shelf.read(&id) });
    cx.spawn_in(window, async move |tab, cx| {
        let read = work.await;
        let _ = tab.update_in(cx, |tab, window, cx| {
            if tab.ui.reader.shelves.ticket != ticket {
                return;
            }
            match read {
                Ok((saved, told)) => place(tab, saved.scope, told, window, cx),
                Err(why) => {
                    tab.ui.notices.show(Notice::new(Tone::Error, "The walkthrough could not be opened", why));
                }
            }
            cx.notify();
        });
    })
    .detach();
}

fn place(tab: &mut Tab, scope: Scope, told: Walkthrough, window: &mut Window, cx: &mut Context<Tab>) {
    if tab.ui.reader.scope() != Some(&scope) {
        state::open(tab, scope.clone(), window, cx);
    }
    let reader = &mut tab.ui.reader;
    let Some(open) = reader.open.as_mut().filter(|open| open.scope == scope) else { return };
    if open.walkthrough.as_ref().is_none_or(|held| held.kept != told.kept) {
        let telling = std::mem::take(&mut open.telling);
        let unsaved = open.walkthrough.take().filter(|held| !matches!(held.kept, Keeping::Here(_)));
        open.forget_told();
        if telling {
            open.text.renew(super::steer::Landing::Top);
        }
        reader.lay_by(scope.clone(), unsaved);
        telling::restore(tab, told);
    }
    proposal::hide(&mut tab.ui);
    state::see(tab, scope, Due::Article, window, cx);
}

fn remove(tab: &mut Tab, doomed: Doomed, window: &mut Window, cx: &mut Context<Tab>) {
    let shelves = &mut tab.ui.reader.shelves;
    shelves.doomed = None;
    let ids: Vec<String> = match (doomed, &shelves.held) {
        (Doomed::One(id), _) => vec![id],
        (Doomed::All, Some(held)) => held.saved.iter().map(|saved| saved.id.clone()).chain(held.unread.iter().cloned()).collect(),
        (Doomed::All, None) => return,
    };
    let Some(shelf) = Shelf::of(cx) else { return };
    let reading = |open: &state::Open| open.walkthrough.as_ref().is_some_and(|told| matches!(&told.kept, Keeping::Here(id) if ids.contains(id)));
    if tab.ui.reader.open.as_ref().is_some_and(reading) {
        telling::tell(tab, false, window, cx);
        if let Some(open) = tab.ui.reader.open.as_mut() {
            open.walkthrough = None;
            open.forget_told();
        }
    }
    let work = move || ids.iter().filter_map(|id| shelf.remove(id).err()).collect::<Vec<_>>();
    Tab::work(cx, work, |tab, failed, cx| {
        if let Some(why) = failed.first() {
            let title = if failed.len() == 1 { "A walkthrough could not be deleted".to_owned() } else { format!("{} walkthroughs could not be deleted", failed.len()) };
            tab.ui.notices.show(Notice::new(Tone::Error, title, why.clone()));
        }
        refresh(tab, cx);
        cx.notify();
    });
}

pub(crate) fn key(tab: &mut Tab, action: Key, window: &mut Window, cx: &mut Context<Tab>) {
    let rows = rows(&tab.ui);
    let cursor = tab.ui.reader.shelves.cursor;
    if action == Key::Choose {
        let chosen = cursor.and_then(|at| rows.get(at)).map(opens);
        return chosen.into_iter().for_each(|chosen| tab.dispatch(view::Action::Reader(chosen), window, cx));
    }
    let Some(how) = navigate::how(action, MOST - 1) else { return };
    let cursor = navigate::moved(cursor, rows.len(), how);
    let shelves = &mut tab.ui.reader.shelves;
    shelves.cursor = cursor;
    if let Some(at) = cursor {
        shelves.scroll.scroll_to_item(at, ScrollStrategy::Nearest);
    }
    cx.notify();
}

fn opens(row: &Row) -> Action {
    match row {
        Row::Run(run) => Action::See(run.scope.clone(), Due::Preview),
        Row::Saved(saved) => Action::Shelf(Step::Read(saved.id.clone())),
    }
}

fn shelf(step: Step) -> view::Action {
    view::Action::Reader(Action::Shelf(step))
}

fn told(title: String, detail: String) -> Div {
    div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .child(kit::fit(title))
        .child(kit::fit(detail).size(TEXT_SMALL).color(palette().text_3))
}

fn written(saved: &Saved, now: i64) -> String {
    let when = view::when(saved.written, &crate::dates::short(saved.written), now);
    [saved.covers.clone(), saved.counted(), saved.writer.clone(), when].into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join(" · ")
}

fn row<T: Desk>(ui: &Ui, index: usize, row: &Row, now: i64, cx: &mut Context<T>) -> AnyElement {
    let shelves = &ui.reader.shelves;
    let base = kit::cursor(kit::row(("saved-walkthrough", index), false), shelves.cursor == Some(index)).h(whole_px(TALL)).px_2().gap_3();
    match row {
        Row::Run(run) => {
            let shown = kit::pressable(base, view::Action::Reader(opens(row)), cx);
            let stop = view::Action::Reader(Action::Stop(run.scope.clone()));
            kit::any(
                shown
                    .child(kit::spinner(("walkthrough-writing", index)))
                    .child(told(format!("Writing: {}", run.covers), run.said.clone()))
                    .child(kit::btn(("walkthrough-stop", index), "Cancel").small().on(stop, cx)),
            )
        }
        Row::Saved(saved) if shelves.doomed == Some(Doomed::One(saved.id.clone())) => kit::any(
            base.child(kit::icon("trash").text_color(rgb(palette().text_3)))
                .child(told("Delete this walkthrough?".to_owned(), saved.title.clone()))
                .child(kit::btn(("walkthrough-keep", index), "Keep").small().on(shelf(Step::Keep), cx))
                .child(kit::btn(("walkthrough-delete", index), "Delete").small().destructive().on(shelf(Step::Remove(Doomed::One(saved.id.clone()))), cx)),
        ),
        Row::Saved(saved) => kit::any(
            kit::pressable(base, view::Action::Reader(opens(row)), cx)
                .child(kit::icon("pencil").text_color(rgb(palette().text_3)))
                .child(told(saved.title.clone(), written(saved, now)))
                .child(kit::icon_btn(("walkthrough-ask", index), "trash", "Delete this walkthrough…", shelf(Step::Ask(Doomed::One(saved.id.clone()))), cx)),
        ),
    }
}

fn foot<T: Desk>(ui: &Ui, saveable: bool, cx: &mut Context<T>) -> Div {
    let shelves = &ui.reader.shelves;
    let count = shelves.held.as_ref().map_or(0, |held| held.saved.len() + held.unread.len());
    let foot = div().mt_1().flex().items_center().gap_2();
    if shelves.doomed == Some(Doomed::All) {
        let asked = if count == 1 { "Delete the saved walkthrough?".to_owned() } else { format!("Delete all {count} saved walkthroughs?") };
        return foot
            .child(kit::grow().text_size(px(TEXT_BASE)).child(asked))
            .child(kit::btn("walkthroughs-keep", "Keep").on(shelf(Step::Keep), cx))
            .child(kit::btn("walkthroughs-delete", "Delete all").destructive().on(shelf(Step::Remove(Doomed::All)), cx));
    }
    foot.when(count > 0 && saveable, |d| d.child(kit::btn("walkthroughs-ask", "Delete all…").ghost().on(shelf(Step::Ask(Doomed::All)), cx)))
        .child(kit::grow())
        .child(kit::btn("walkthroughs-close", "Close").primary().on(shelf(Step::Close), cx))
}

fn strangers(count: usize) -> Option<String> {
    let those = match count {
        0 => return None,
        1 => "1 walkthrough was saved by another version of FastKraken and cannot be shown here.".to_owned(),
        count => format!("{count} walkthroughs were saved by another version of FastKraken and cannot be shown here."),
    };
    Some(format!("{those} Delete all also deletes {}.", if count == 1 { "it" } else { "them" }))
}

pub(crate) fn dialog<T: Desk>(app: &T, cx: &mut Context<T>) -> Option<impl IntoElement + use<T>> {
    let ui = app.ui();
    let shelves = ui.reader.shelves.open.then_some(&ui.reader.shelves)?;
    let saveable = Shelf::of(cx).is_some();
    let count = rows(ui).len();
    let body = if count > 0 {
        let list = uniform_list(
            "saved-walkthroughs",
            count,
            cx.processor(move |app, range: Range<usize>, _, cx| {
                let ui = app.ui();
                let (rows, now) = (rows(ui), view::now());
                range.filter_map(|index| Some(row(ui, index, rows.get(index)?, now, cx))).collect::<Vec<_>>()
            }),
        )
        .track_scroll(&shelves.scroll)
        .size_full();
        div().relative().h(whole_px(TALL) * count.min(MOST) as f32).child(list).child(kit::scrollbar("saved-walkthroughs-scrollbar", &shelves.scroll))
    } else {
        let text = if !saveable { NOWHERE } else if shelves.held.is_none() { "Reading the list…" } else { EMPTY };
        div().py_3().child(kit::muted(text))
    };
    let strangers = shelves.held.as_ref().and_then(|held| strangers(held.unread.len()));
    let surface = kit::dialog("Saved walkthroughs", WIDTH)
        .child(kit::muted(ABOUT))
        .child(body)
        .children(strangers.map(kit::muted))
        .child(foot(ui, saveable, cx));
    Some(kit::modal(surface, Some(shelf(Step::Close)), &ui.modal_focus, cx))
}
