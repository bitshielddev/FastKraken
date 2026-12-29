use super::away;
use crate::{
    Tab,
    prompt::{self, Spec},
    tabs,
    view::{self, Desk, Ui},
};
use gpui::{Context, Window};
use std::fmt;

const USED: &str = "What has been sent may still count toward your usage.";

pub(crate) enum Leaving {
    Tab,
    Open(tabs::Then),
    Quit,
}

pub(crate) struct Ask {
    leaving: Leaving,
    writing: Vec<String>,
}

impl Ask {
    pub(crate) fn new(leaving: Leaving, writing: Vec<String>) -> Self {
        Self { leaving, writing }
    }
}

impl fmt::Debug for Ask {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        let leaving = match self.leaving {
            Leaving::Tab => "Tab",
            Leaving::Open(_) => "Open",
            Leaving::Quit => "Quit",
        };
        out.debug_struct("Ask").field("leaving", &leaving).field("writing", &self.writing).finish()
    }
}

pub(crate) fn writing(ui: &Ui) -> Vec<String> {
    ui.reader.runs().into_iter().map(|run| run.covers).collect()
}

pub(crate) fn describe(ask: &Ask) -> Spec {
    let (doing, confirm, stops) = match ask.leaving {
        Leaving::Tab => ("Close this tab", "Close anyway", "Closing the tab"),
        Leaving::Open(_) => ("Open another repository here", "Open anyway", "Opening another repository"),
        Leaving::Quit => ("Quit", "Quit anyway", "Quitting"),
    };
    match ask.writing.as_slice() {
        [one] => Spec::new(format!("{doing} while a walkthrough is being written?"), confirm)
            .line(format!("It is about {one}."))
            .line(format!("{stops} stops it, and it cannot be continued later. {USED}")),
        all => all
            .iter()
            .fold(Spec::new(format!("{doing} while {} walkthroughs are being written?", all.len()), confirm), |spec, covers| spec.line(covers.clone()))
            .line(format!("{stops} stops them, and they cannot be continued later. {USED}")),
    }
    .danger()
}

pub(crate) fn ask_to_leave(tab: &mut Tab, leaving: Leaving, writing: Vec<String>, cx: &mut Context<Tab>) {
    if tab.ui.prompt.open() {
        tab.refuse("Close the open dialog first".to_owned(), cx);
        return;
    }
    tab.ui.menu = None;
    prompt::ask(&mut tab.ui, prompt::Kind::Walkthrough(Ask::new(leaving, writing)), cx);
}

pub(crate) fn confirm(tab: &mut Tab, ask: Ask, window: &mut Window, cx: &mut Context<Tab>) {
    match ask.leaving {
        Leaving::Quit => return cx.quit(),
        Leaving::Tab => {
            away::drop_all(tab);
            tab.dispatch(view::Action::Tabs(tabs::Action::Close(None)), window, cx);
        }
        Leaving::Open(enter) => {
            away::drop_all(tab);
            enter(tab, cx);
        }
    }
    cx.notify();
}
