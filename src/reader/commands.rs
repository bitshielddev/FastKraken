use super::{
    Action, At, Base, Choice, Mode, Problem, Scope, View,
    look::{LARGEST, SMALLEST},
    proposal::{LEAVE, Step},
    push::LOCALLY,
    refusal,
};
use crate::{
    commands::{Availability, Command, Group, Target},
    compare, kit,
    pull_request::branch_of,
    repository::validate_oid,
    view::{self, Desk, Selection, Ui},
};
use gpui::{Context, Div, Stateful};
use std::ffi::OsStr;

fn picks(ui: &Ui, target: &Target) -> Option<(Result<Scope, Problem>, usize)> {
    if let Some(held) = compare::held(ui) {
        let about = match target {
            Target::Commit(oid) => {
                held.keys.iter().any(|rev| rev.oid() == Some(oid)) || ui.selection == Some(Selection::Commit(oid.clone()))
            }
            Target::Commits(oids) => oids == compare::picked_commits(ui),
            Target::Repo => Target::current(ui) == Target::Repo,
            _ => false,
        };
        let oids: Vec<String> = held.keys.iter().filter_map(|rev| rev.oid().map(str::to_owned)).collect();
        let hidden = compare::out_of_sight(ui, oids.iter().map(String::as_str));
        return about.then(|| (Scope::picked(held, &oids), hidden));
    }
    let picked = ui.compare.picked.as_ref().filter(|picked| picked.len() > 1)?;
    match target {
        Target::Commits(oids) if oids == compare::picked_commits(ui) => Some((Scope::picked(picked, oids), 0)),
        _ => None,
    }
}

fn name(ui: &Ui, target: &Target) -> String {
    match picks(ui, target) {
        Some((Ok(Scope::Commits(oids)), hidden)) if hidden > 0 => {
            format!("Read {}", super::screen::selected(oids.len(), hidden))
        }
        _ => "Read selected commits".to_owned(),
    }
}

fn listed(ui: &Ui, branch: &OsStr) -> bool {
    let current = ui.checked_out_branch().is_some_and(|name| OsStr::new(name) == branch);
    ui.refs.local(branch).is_some_and(|item| item.oid.is_some()) || (current && ui.reader.unlisted())
}

fn readable(ui: &Ui, scope: &Result<Scope, Problem>) -> Availability {
    Availability::unless(scope.as_ref().err().map(Problem::text).or_else(|| refusal(ui)))
}

pub(super) const CREATE_WALKTHROUGH: &str = "Create AI walkthrough…";
pub(super) const READ_WALKTHROUGH: &str = "Read AI walkthrough";
pub(super) const CURRENT: &str = "Read current branch";
const KEYED: &str = "Reader && !CommitField";

fn open(ui: &Ui, target: &Target) -> bool {
    *target == Target::Repo && super::showing(ui)
}

fn filed(ui: &Ui, target: &Target, refused: Option<&str>) -> Availability {
    let elsewhere = ui.reader.mode() == Some(Mode::Chapters);
    offered(ui, target, if elsewhere { Some("Switch to Files for this") } else { refused })
}

fn offered(ui: &Ui, target: &Target, refused: Option<&str>) -> Availability {
    always(ui, target, if ui.reader.proposing() { Some(LEAVE) } else { refused })
}

fn always(ui: &Ui, target: &Target, refused: Option<&str>) -> Availability {
    if open(ui, target) { Availability::unless(refused.map(str::to_owned)) } else { Availability::Hidden }
}

fn sized(ui: &Ui, target: &Target, refused: Option<&str>) -> Availability {
    let text = ui.reader.open.as_ref().is_some_and(|open| open.proposing().is_none() || open.exact());
    always(ui, target, if text { refused } else { Some(LEAVE) })
}

fn walkthrough_offered(ui: &Ui, target: &Target, _: &gpui::App) -> Availability {
    let Some(open) = ui.reader.open.as_ref() else { return Availability::Hidden };
    offered(ui, target, super::proposal::offered(open))
}

fn file_offered(ui: &Ui, target: &Target, forward: bool) -> Availability {
    if ui.reader.telling() {
        let there = ui.reader.open.as_ref().is_some_and(|open| open.onwards(forward));
        let end = if forward { "This is the last section" } else { "This is the first section" };
        return offered(ui, target, (!there).then_some(end));
    }
    let chapters = ui.reader.mode() == Some(Mode::Chapters);
    let beside = ui.reader.open.as_ref().is_some_and(|open| if chapters { open.chapter_beside(forward).is_some() } else { open.beside(forward).is_some() });
    let end = match (chapters, forward) {
        (true, true) => "This is the last chapter",
        (true, false) => "This is the first chapter",
        (false, true) => "This is the last file",
        (false, false) => "This is the first file",
    };
    offered(ui, target, (!beside).then_some(end))
}

fn beside(ui: &Ui, [section, chapter, file]: [&'static str; 3]) -> &'static str {
    match ui.reader.mode() {
        _ if ui.reader.telling() => section,
        Some(Mode::Chapters) => chapter,
        _ => file,
    }
}

fn link_offered(ui: &Ui, target: &Target, _: &gpui::App) -> Availability {
    let there = ui.reader.open.as_ref().and_then(|open| open.prose()).is_some_and(|prose| prose.links().next().is_some());
    offered(ui, target, (!there).then_some("There are no links to follow here"))
}

fn revision_offered(ui: &Ui, target: &Target, earlier: bool) -> Availability {
    let there = ui.reader.open.as_ref().is_some_and(|open| open.revision(earlier).is_some());
    let end = if earlier { "No earlier commit here changes this file" } else { "No later commit here changes this file" };
    filed(ui, target, (!there).then_some(end))
}

fn slide_offered(ui: &Ui, target: &Target, _: &gpui::App) -> Availability {
    offered(ui, target, (!super::steer::slides(ui)).then_some("Nothing here is wider than the page"))
}

pub(crate) const COMMANDS: &[Command] = &[
    Command::new(
        "reader.compare",
        Group::Reader,
        |_, _| "Compare branches in Reader…".into(),
        |ui, target, _| {
            if !crate::commands::on_repo(ui, target) || super::showing(ui) {
                return Availability::Hidden;
            }
            let any = ui.refs.items.iter().any(|item| item.kind == crate::refs::Kind::Branch && item.oid.is_some());
            Availability::unless(refusal(ui).or_else(|| (!any).then(|| "A local branch with commits is needed".to_owned())))
        },
        |ui, _| {
            let branch = branch_of(ui, &Target::Repo).filter(|name| listed(ui, name)).map(OsStr::to_owned);
            Some(view::Action::Reader(Action::Compare(branch)))
        },
    )
    .words(&["compare branches", "branch comparison", "review branch", "compare with", "compare in reading mode", "compare in reading view"])
    .icon("branch"),
    Command::new(
        "reader.saved",
        Group::Reader,
        |_, _| "Saved walkthroughs…".into(),
        |ui, target, _| if *target == Target::Repo && !ui.repo.is_empty() { Availability::Enabled } else { Availability::Hidden },
        |_, _| Some(view::Action::Reader(Action::Shelf(super::Shelve::Open))),
    )
    .words(&["saved walkthroughs", "saved articles", "past walkthroughs", "walkthrough history", "delete walkthrough", "find walkthrough", "library"])
    .icon("history"),
    Command::new(
        "branch.read",
        Group::Sync,
        |_, target| if *target == Target::Repo { CURRENT } else { LOCALLY }.into(),
        |ui, target, _| match branch_of(ui, target) {
            Some(branch) if listed(ui, branch) => Availability::unless(refusal(ui)),
            _ => Availability::Hidden,
        },
        |ui, target| {
            let branch = branch_of(ui, target)?.to_owned();
            Some(view::Action::Reader(Action::Open(Scope::Branch { branch, base: Base::Suggested })))
        },
    )
    .words(&[
        "reader", "reading mode", "reading view", "read changes locally", "read branch", "review changes",
        "unpushed commits", "walkthrough", "create ai walkthrough", "explain",
    ])
    .icon("book"),
    Command::new(
        "commit.read",
        Group::View,
        |_, _| "Read commit".into(),
        |ui, target, _| match target {
            Target::Commit(oid) if validate_oid(oid).is_ok() => Availability::unless(refusal(ui)),
            _ => Availability::Hidden,
        },
        |_, target| match target {
            Target::Commit(oid) => Some(view::Action::Reader(Action::Open(Scope::Commit(oid.clone())))),
            _ => None,
        },
    )
    .words(&["reader", "reading mode", "reading view", "read changes", "read message", "review commit", "walkthrough", "create ai walkthrough", "explain"])
    .icon("book"),
    Command::new(
        "commits.read",
        Group::View,
        name,
        |ui, target, _| match picks(ui, target) {
            Some((scope, _)) => readable(ui, &scope),
            None => Availability::Hidden,
        },
        |ui, target| Some(view::Action::Reader(Action::Open(picks(ui, target)?.0.ok()?))),
    )
    .words(&["reader", "reading mode", "reading view", "read changes", "review commits", "walkthrough", "create ai walkthrough", "explain"])
    .icon("book"),
    Command::new(
        "reader.chapters",
        Group::Reader,
        |ui, _| if ui.reader.mode() == Some(Mode::Chapters) { "Read file by file" } else { "Read the commits as chapters" }.into(),
        |ui, target, _| {
            let there = ui.reader.resolved().is_some_and(|found| !found.commits.is_empty());
            offered(ui, target, (!there).then_some("There are no commits to read"))
        },
        |ui, _| {
            let mode = if ui.reader.mode() == Some(Mode::Chapters) { Mode::Files } else { Mode::Chapters };
            Some(view::Action::Reader(Action::Read(mode)))
        },
    )
    .words(&["reader", "original commits", "messages", "story", "files"])
    .icon("book")
    .scope(KEYED)
    .keys("b"),
    Command::new(
        "reader.return",
        Group::Reader,
        |ui, _| ui.reader.back_to().unwrap_or("Back").into(),
        |ui, target, _| offered(ui, target, (ui.reader.steps_back() == 0).then_some("You have not followed a link")),
        |_, _| Some(view::Action::Reader(Action::Return)),
    )
    .words(&["reader", "return", "link", "paragraph"]),
    Command::new(
        "reader.view",
        Group::Reader,
        |ui, _| match ui.reader.view() {
            Some(View::Diff) if ui.reader.prose_there() => "Leave the diff",
            Some(View::Diff) => "Show the file",
            _ => "Show the diff",
        }
        .into(),
        |ui, target, _| filed(ui, target, ui.reader.page().is_none().then_some("No file is open in Reader")),
        |ui, _| {
            Some(view::Action::Reader(Action::Show(if ui.reader.view() == Some(View::Diff) { ui.reader.reading_view() } else { View::Diff })))
        },
    )
    .words(&["reader", "unified", "diff", "whole file"])
    .scope(KEYED)
    .keys("v"),
    Command::new(
        "reader.preview",
        Group::Reader,
        |ui, _| if ui.reader.view() == Some(View::Preview) { "Show the source" } else { "Show the preview" }.into(),
        |ui, target, _| filed(ui, target, (!ui.reader.prose_there()).then_some("This file has no preview")),
        |ui, _| {
            let wanted = if ui.reader.view() == Some(View::Preview) { View::File } else { View::Preview };
            Some(view::Action::Reader(Action::Show(wanted)))
        },
    )
    .words(&["reader", "markdown", "rendered", "source", "formatted"])
    .scope(KEYED)
    .keys("p"),
    Command::new(
        "reader.next-link",
        Group::Reader,
        |_, _| "Next link in the document".into(),
        link_offered,
        |_, _| Some(view::Action::Reader(Action::NextLink(true))),
    )
    .words(&["reader", "follow", "reference", "markdown"])
    .scope(KEYED)
    .keys("n"),
    Command::new(
        "reader.previous-link",
        Group::Reader,
        |_, _| "Previous link in the document".into(),
        link_offered,
        |_, _| Some(view::Action::Reader(Action::NextLink(false))),
    )
    .words(&["reader", "follow", "reference", "markdown"])
    .scope(KEYED)
    .keys("shift-n"),
    Command::new(
        "reader.copy-section",
        Group::Reader,
        |ui, _| if ui.reader.mode() == Some(Mode::Chapters) && !ui.reader.telling() { "Copy the whole message" } else { "Copy section" }.into(),
        |ui, target, _| {
            let there = ui.reader.mode() == Some(Mode::Chapters) || ui.reader.view() == Some(View::Preview);
            offered(ui, target, (!there).then_some("Sections are copied from the preview of a document"))
        },
        |_, _| Some(view::Action::Reader(Action::CopySection(None))),
    )
    .words(&["reader", "clipboard", "markdown", "heading"])
    .icon("copy")
    .scope(KEYED)
    .keys("shift-cmd-c"),
    Command::new(
        "reader.slide-right",
        Group::Reader,
        |_, _| "Slide a wide table right".into(),
        slide_offered,
        |_, _| Some(view::Action::Reader(Action::Slide(true))),
    )
    .words(&["reader", "scroll sideways", "long lines"])
    .scope(KEYED)
    .keys("shift-right"),
    Command::new(
        "reader.slide-left",
        Group::Reader,
        |_, _| "Slide a wide table left".into(),
        slide_offered,
        |_, _| Some(view::Action::Reader(Action::Slide(false))),
    )
    .words(&["reader", "scroll sideways", "long lines"])
    .scope(KEYED)
    .keys("shift-left"),
    Command::new(
        "reader.next-file",
        Group::Reader,
        |ui, _| beside(ui, ["Next section", "Next chapter", "Next file"]).into(),
        |ui, target, _| file_offered(ui, target, true),
        |_, _| Some(view::Action::Reader(Action::NextFile(true))),
    )
    .words(&["reader"])
    .scope(KEYED)
    .keys("alt-right"),
    Command::new(
        "reader.previous-file",
        Group::Reader,
        |ui, _| beside(ui, ["Previous section", "Previous chapter", "Previous file"]).into(),
        |ui, target, _| file_offered(ui, target, false),
        |_, _| Some(view::Action::Reader(Action::NextFile(false))),
    )
    .words(&["reader"])
    .scope(KEYED)
    .keys("alt-left"),
    Command::new(
        "reader.earlier",
        Group::Reader,
        |_, _| "Earlier commit that changes this file".into(),
        |ui, target, _| revision_offered(ui, target, true),
        |_, _| Some(view::Action::Reader(Action::Earlier(true))),
    )
    .words(&["reader", "revision", "history", "older"])
    .scope(KEYED)
    .keys("["),
    Command::new(
        "reader.later",
        Group::Reader,
        |_, _| "Later commit that changes this file".into(),
        |ui, target, _| revision_offered(ui, target, false),
        |_, _| Some(view::Action::Reader(Action::Earlier(false))),
    )
    .words(&["reader", "revision", "history", "newer"])
    .scope(KEYED)
    .keys("]"),
    Command::new(
        "reader.all",
        Group::Reader,
        |_, _| "All changes".into(),
        |ui, target, _| {
            let there = ui.reader.open.as_ref().is_some_and(|open| open.together());
            let refused = match ui.reader.at() {
                _ if !there => Some("There is one commit to read"),
                Some(At::Together) => Some("All changes are already shown"),
                _ => None,
            };
            filed(ui, target, refused)
        },
        |_, _| Some(view::Action::Reader(Action::Together)),
    )
    .words(&["reader", "net result", "together", "back"])
    .scope(KEYED)
    .keys("a"),
    Command::new(
        "reader.message",
        Group::Reader,
        |ui, _| if ui.reader.look().body { "Fold the commit message" } else { "Read the whole commit message" }.into(),
        |ui, target, _| {
            let refused = (!ui.reader.message_drawn()).then_some("No commit message is shown here");
            filed(ui, target, refused)
        },
        |ui, _| Some(view::Action::Reader(Action::Set(Choice::Body, !ui.reader.look().body))),
    )
    .words(&["reader", "body", "description"])
    .scope(KEYED)
    .keys("m"),
    Command::new(
        "reader.focus",
        Group::Reader,
        |ui, _| if ui.reader.quiet() { "Leave Focus" } else { "Focus on the text" }.into(),
        |ui, target, _| offered(ui, target, None),
        |_, _| Some(view::Action::Reader(Action::ToggleFocus)),
    )
    .words(&["reader", "hide", "distraction"])
    .scope(KEYED)
    .keys("f"),
    Command::new(
        "reader.contents",
        Group::Reader,
        |ui, _| if ui.reader.mode() == Some(Mode::Chapters) { "Show or hide the contents" } else { "Show or hide files and commits" }.into(),
        |ui, target, _| offered(ui, target, None),
        |_, _| Some(view::Action::Reader(Action::ToggleContents)),
    )
    .words(&["reader", "contents", "column", "list"])
    .scope(KEYED)
    .keys("c"),
    Command::new(
        "reader.larger",
        Group::Reader,
        |_, _| "Larger text in Reader".into(),
        |ui, target, _| sized(ui, target, (ui.reader.look().size >= LARGEST).then_some("The text is as large as it goes")),
        |_, _| Some(view::Action::Reader(Action::Size(1))),
    )
    .words(&["reader", "type size", "font", "bigger"])
    .scope(KEYED)
    .keys("alt-="),
    Command::new(
        "reader.smaller",
        Group::Reader,
        |_, _| "Smaller text in Reader".into(),
        |ui, target, _| sized(ui, target, (ui.reader.look().size <= SMALLEST).then_some("The text is as small as it goes")),
        |_, _| Some(view::Action::Reader(Action::Size(-1))),
    )
    .words(&["reader", "type size", "font"])
    .scope(KEYED)
    .keys("alt--"),
    Command::new(
        "reader.walkthrough",
        Group::Reader,
        |ui, _| if ui.reader.writing() { "See the walkthrough being written" } else { CREATE_WALKTHROUGH }.into(),
        walkthrough_offered,
        |_, _| Some(view::Action::Reader(Action::Propose(Step::Open))),
    )
    .words(&["reader", "article", "explain changes", "summary", "openai", "chatgpt", "ai", "ai walkthrough", "create walkthrough"])
    .icon("pencil"),
    Command::new(
        "reader.read-walkthrough",
        Group::Reader,
        |_, _| READ_WALKTHROUGH.into(),
        |ui, target, _| if ui.reader.untold() { offered(ui, target, None) } else { Availability::Hidden },
        |_, _| Some(view::Action::Reader(Action::Tell(true))),
    )
    .words(&["reader", "article", "open walkthrough", "saved walkthrough"])
    .icon("pencil"),
    Command::new(
        "reader.cancel-walkthrough",
        Group::Reader,
        |_, _| "Cancel the walkthrough being written".into(),
        |ui, target, _| if ui.reader.writing() { offered(ui, target, None) } else { Availability::Hidden },
        |_, _| Some(view::Action::Reader(Action::Propose(Step::Cancel))),
    )
    .words(&["reader", "stop", "openai", "chatgpt"])
    .icon("x"),
];

pub(crate) struct Offer {
    pub(crate) label: String,
    pub(crate) tip: String,
    pub(crate) scope: Result<Scope, String>,
}

fn button<T: Desk>(id: &'static str, offer: Offer, cx: &Context<T>) -> Stateful<Div> {
    let enabled = offer.scope.is_ok();
    let action = offer.scope.map_or(view::Action::Dismiss, |scope| view::Action::Reader(Action::Open(scope)));
    kit::btn(id, offer.label).small().icon("book").enabled(enabled).tip(offer.tip).on(action, cx)
}

pub(crate) fn commit_offer(ui: &Ui, oid: &str) -> Offer {
    let scope = refusal(ui).map_or_else(|| Ok(Scope::Commit(oid.to_owned())), Err);
    let tip = scope.as_ref().err().cloned().unwrap_or_else(|| "Read this commit's message and changes in Reader".to_owned());
    Offer { label: "Read commit".to_owned(), tip, scope }
}

pub(crate) fn picked_offer(ui: &Ui) -> Option<Offer> {
    let target = match &ui.selection {
        Some(Selection::Commit(oid)) => Target::Commit(oid.clone()),
        Some(Selection::Compare { .. } | Selection::Commits) => Target::Commits(compare::picked_commits(ui).to_vec()),
        _ => return None,
    };
    let (scope, hidden) = picks(ui, &target)?;
    let full = name(ui, &target);
    let label = match &scope {
        Ok(Scope::Commits(oids)) if hidden > 0 => format!("Read {} commits, {hidden} not shown", oids.len()),
        _ => full.clone(),
    };
    let scope = scope.map_err(|problem| problem.text()).and_then(|scope| refusal(ui).map_or(Ok(scope), Err));
    let tip = scope.as_ref().err().cloned().unwrap_or_else(|| match hidden {
        0 => "Read the messages and changes of these commits in Reader".to_owned(),
        _ => full,
    });
    Some(Offer { label, tip, scope })
}

pub(crate) fn commit_button<T: Desk>(ui: &Ui, oid: &str, cx: &Context<T>) -> Stateful<Div> {
    button("read-commit", commit_offer(ui, oid), cx)
}

pub(crate) fn picked_button<T: Desk>(ui: &Ui, cx: &Context<T>) -> Option<Stateful<Div>> {
    Some(button("read-picked", picked_offer(ui)?, cx))
}
