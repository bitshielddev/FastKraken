use crate::{
    Tab, kit,
    commands::{self, Group},
    navigate::Action as Key,
    notice::Notice,
    theme::*,
    view::{self, CommitInput, Desk, Tone, Ui},
};
use gpui::{
    Context, Entity, Focusable, FontWeight, Pixels, ScrollHandle, UniformListScrollHandle, Window, div, point, prelude::*, rgb,
    uniform_list,
};
use crate::theme::px;
use std::{ops::Range, path::PathBuf};

pub(crate) const COMMANDS: &[commands::Command] = {
    use commands::{Availability, Bar, Command, Target};
    fn always(target: &Target) -> Availability {
        if *target == Target::Repo { Availability::Enabled } else { Availability::Hidden }
    }
    &[
        Command::new(
            "app.about",
            Group::App,
            |_, _| "About FastKraken".into(),
            |_, target, _| always(target),
            |_, _| Some(view::Action::Help(Action::About)),
        )
        .words(&["version"])
        .bar(Bar::App),
        Command::new(
            "app.shortcuts",
            Group::App,
            |_, _| "Keyboard shortcuts".into(),
            |_, target, _| always(target),
            |_, _| Some(view::Action::Help(Action::Shortcuts)),
        )
        .words(&["hotkeys", "bindings", "keys"])
        .icon("search")
        .keys("cmd-/")
        .bar(Bar::Help),
        Command::new(
            "app.reader-help",
            Group::App,
            |_, _| "Reading changes in Reader".into(),
            |_, target, _| always(target),
            |_, _| Some(view::Action::Help(Action::Reader)),
        )
        .words(&["reader help", "chapters", "read changes locally", "how to", "walkthrough", "explain", "split commit", "openai", "chatgpt"])
        .icon("book")
        .bar(Bar::Help),
    ]
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Sheet {
    About,
    Shortcuts,
    Reader,
}

#[derive(Clone, Debug)]
pub(crate) enum Action {
    About,
    Shortcuts,
    Reader,
    Close,
    RevealLicence,
    RevealNotices,
}

pub(crate) struct State {
    sheet: Option<Sheet>,
    pub filter: Entity<CommitInput>,
    git: Option<Result<String, String>>,
    scroll: UniformListScrollHandle,
    page: ScrollHandle,
}

impl State {
    pub(crate) fn new(cx: &mut Context<Tab>) -> Self {
        let filter = cx.new(|cx| CommitInput::with_placeholder(cx, "Filter shortcuts"));
        cx.observe(&filter, |_, _, cx| cx.notify()).detach();
        Self { sheet: None, filter, git: None, scroll: UniformListScrollHandle::new(), page: ScrollHandle::new() }
    }

    pub(crate) fn open(&self) -> bool {
        self.sheet.is_some()
    }

    pub(crate) fn sheet(&self) -> Option<Sheet> {
        self.sheet
    }

    pub(crate) fn place(&self) -> (f32, f32) {
        (-f32::from(self.page.offset().y), f32::from(self.page.max_offset().y))
    }
}

pub(crate) fn dispatch(tab: &mut Tab, action: Action, window: &mut Window, cx: &mut Context<Tab>) {
    match action {
        Action::About => {
            tab.ui.help.sheet = Some(Sheet::About);
            view::focus(&tab.ui, window, cx);
            if tab.ui.help.git.is_none() {
                Tab::work(cx, crate::repository::bundled_version, |tab, version, cx| {
                    tab.ui.help.git = Some(version);
                    cx.notify();
                });
            }
        }
        Action::Shortcuts if tab.ui.help.sheet == Some(Sheet::Shortcuts) => close(tab, window, cx),
        Action::Shortcuts => {
            tab.ui.help.sheet = Some(Sheet::Shortcuts);
            tab.ui.help.filter.update(cx, |input, cx| input.clear(cx));
            window.focus(&tab.ui.help.filter.focus_handle(cx), cx);
        }
        Action::Reader => {
            tab.ui.help.sheet = Some(Sheet::Reader);
            view::focus(&tab.ui, window, cx);
        }
        Action::Close => close(tab, window, cx),
        Action::RevealLicence => reveal(tab, licence(), "Licence not found", cx),
        Action::RevealNotices => reveal(tab, notices(), "Git notices not found", cx),
    }
    cx.notify();
}

fn reveal(tab: &mut Tab, path: Option<PathBuf>, missing: &'static str, cx: &mut Context<Tab>) {
    match path {
        Some(path) if path.is_file() => cx.reveal_path(&path),
        path => {
            let place = path.map_or_else(|| "the app".to_owned(), |path| path.display().to_string());
            tab.ui.notices.show(Notice::new(Tone::Error, missing, format!("Expected at {place}")));
        }
    }
}

fn close(tab: &mut Tab, window: &mut Window, cx: &mut Context<Tab>) {
    tab.ui.help.sheet = None;
    view::focus(&tab.ui, window, cx);
}

fn notices() -> Option<PathBuf> {
    legal("git-notices.txt", "packaging/macos/git-notices.txt")
}

fn licence() -> Option<PathBuf> {
    legal("FastKraken-LICENSE", "LICENSE")
}

fn legal(bundled: &str, source: &str) -> Option<PathBuf> {
    let binary = std::env::current_exe().ok()?;
    let macos = binary.parent()?;
    match macos.parent() {
        Some(contents) if macos.ends_with("MacOS") && contents.ends_with("Contents") => {
            Some(contents.join("Resources/Licenses").join(bundled))
        }
        _ => Some(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(source)),
    }
}

fn heading(group: Group) -> &'static str {
    match group {
        Group::Repository | Group::Recent | Group::Manage | Group::Remotes => "Repository",
        Group::Sync => "Fetch, pull and push",
        Group::Changes | Group::Stash | Group::Reverse => "Changes and commits",
        Group::Create | Group::Switch => "Branches",
        Group::View | Group::Copy => "View",
        Group::Reader => "Reader",
        Group::Tabs => "Tabs",
        Group::Open => "Open elsewhere",
        Group::App | Group::Settings => "Help",
    }
}

fn section(command: &commands::Command) -> &'static str {
    if command.id.starts_with("split-commit.") { "Reviewing a split" } else { heading(command.group) }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Listed {
    pub section: &'static str,
    pub keys: String,
    pub title: String,
}

pub(crate) fn listing(ui: &Ui) -> Vec<Listed> {
    let mut commands: Vec<_> = commands::all()
        .filter(|command| command.shortcut.is_some())
        .collect();
    commands.sort_by_key(|command| heading_order(section(command)));
    let mut listed: Vec<Listed> = commands
        .into_iter()
        .map(|command| Listed {
            section: section(command),
            keys: commands::keys(command.shortcut.unwrap_or_default()),
            title: (command.title)(ui, &commands::Target::Repo),
        })
        .collect();
    listed.extend(view::OTHER_KEYS.iter().map(|(keys, title)| Listed {
        section: "Window and moving around",
        keys: commands::keys(keys),
        title: (*title).to_owned(),
    }));
    listed.extend(crate::view::commit_input::TEXT_KEYS.iter().map(|(keys, title)| Listed {
        section: "Text fields",
        keys: commands::keys(keys),
        title: (*title).to_owned(),
    }));
    listed
}

fn heading_order(section: &str) -> usize {
    [
        "Repository",
        "Fetch, pull and push",
        "Changes and commits",
        "Reviewing a split",
        "Branches",
        "View",
        "Reader",
        "Tabs",
        "Open elsewhere",
        "Help",
    ]
    .iter()
    .position(|s| *s == section)
    .unwrap_or(usize::MAX)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Line {
    Heading(&'static str),
    Shortcut { keys: String, title: String },
}

pub(crate) fn lines(listing: &[Listed], filter: &str) -> Vec<Line> {
    let filter = filter.trim().to_lowercase();
    let glyphs = if filter.contains('-') {
        commands::keys(&filter.replace("option", "alt")).to_lowercase()
    } else {
        String::new()
    };
    let mut lines = Vec::new();
    let mut section = None;
    for item in listing {
        let keys = item.keys.to_lowercase();
        let matched = filter.is_empty()
            || item.title.to_lowercase().contains(&filter)
            || keys.contains(&filter)
            || (!glyphs.is_empty() && keys.contains(&glyphs));
        if !matched {
            continue;
        }
        if section != Some(item.section) {
            section = Some(item.section);
            lines.push(Line::Heading(item.section));
        }
        lines.push(Line::Shortcut { keys: item.keys.clone(), title: item.title.clone() });
    }
    lines
}

pub(crate) fn render<T: Desk>(app: &T, cx: &mut Context<T>) -> Option<impl IntoElement + use<T>> {
    let ui = app.ui();
    let close = view::Action::Help(Action::Close);
    let surface = match ui.help.sheet? {
        Sheet::About => about(ui, cx),
        Sheet::Shortcuts => shortcuts(ui, cx),
        Sheet::Reader => reader(ui, cx),
    };
    Some(kit::modal(surface, Some(close), &ui.modal_focus, cx))
}

pub(crate) const COPYRIGHT: &str = "Copyright © 2026 Dan Ballance";
pub(crate) const LICENCE: &str =
    "FastKraken is free software under the GNU General Public License, version 3 or later. It comes with no warranty.";

pub(crate) const MARKS: &str = "The ChatGPT logo belongs to OpenAI, which neither makes nor endorses FastKraken.";

fn about<T: Desk>(ui: &Ui, cx: &mut Context<T>) -> gpui::Div {
    let git = match &ui.help.git {
        None => "Bundled Git: reading its version…".to_owned(),
        Some(Ok(version)) => format!("Bundled Git {version}"),
        Some(Err(error)) => format!("Bundled Git: {error}"),
    };
    let git = match crate::repository::git_in_use() {
        Some(path) => format!("{git}, not in use: Git runs from {}", path.display()),
        None => git,
    };
    kit::dialog("About FastKraken", 380.)
        .child(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    div()
                        .text_size(px(TEXT_TITLE))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(format!("FastKraken {}", env!("CARGO_PKG_VERSION"))),
                )
                .child(kit::muted("Git for the impatient. One repository, one window."))
                .child(div().text_size(px(TEXT_SMALL)).text_color(rgb(palette().text_2)).child(git)),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .text_size(px(TEXT_SMALL))
                .text_color(rgb(palette().text_2))
                .child(COPYRIGHT)
                .child(LICENCE)
                .child(MARKS),
        )
        .child(
            div()
                .mt_1()
                .flex()
                .justify_end()
                .gap_2()
                .child(
                    kit::btn("about-licence", "Show licence")
                        .icon("folder")
                        .on(view::Action::Help(Action::RevealLicence), cx),
                )
                .child(
                    kit::btn("about-notices", "Show Git notices")
                        .icon("folder")
                        .on(view::Action::Help(Action::RevealNotices), cx),
                )
                .child(kit::btn("about-close", "Close").primary().on(view::Action::Help(Action::Close), cx)),
        )
}

const LIST_HEIGHT: f32 = 380.;
const READER_HEIGHT: f32 = 460.;

const READER_STEP: f32 = 48.;

const READER_COMMANDS: &[(&str, &str)] = &[
    ("view.previous-change", "Previous change in the file"),
    ("view.next-change", "Next change in the file"),
    ("repo.find", "Find words on the page"),
    ("view.find-next", "Next match"),
    ("view.find-previous", "Previous match"),
];

const READER_MOVES: &[(&str, &str)] = &[
    ("enter", "Follow the chosen link, show or hide a file's changes in a chapter, or go from a list to the text"),
    ("up", "Up a few lines, or to the row above in a list"),
    ("down", "Down a few lines, or to the row below in a list"),
    ("left", "From the text to the lists, or the previous file or chapter when no list is shown"),
    ("right", "From the lists to the text, or the next file or chapter when no list is shown"),
    ("space", "Down a page"),
    ("shift-space", "Up a page"),
    ("home", "The top of the page"),
    ("end", "The end of the page"),
    ("escape", "Close what is open, go back after a link or leave Focus, and then close Reader"),
];

pub(crate) fn reader_keys(ui: &Ui) -> Vec<Listed> {
    let section = heading(Group::Reader);
    let named = |(keys, title): (&str, &str)| Listed { section, keys: commands::keys(keys), title: title.to_owned() };
    let elsewhere = READER_COMMANDS.iter().filter_map(|(id, title)| Some((commands::find(id)?.shortcut?, *title)));
    let own = listing(ui).into_iter().filter(|item| item.section == section);
    own.chain(elsewhere.chain(READER_MOVES.iter().copied()).map(named)).collect()
}

pub(crate) fn key(tab: &mut Tab, action: Key, cx: &mut Context<Tab>) {
    if tab.ui.help.sheet != Some(Sheet::Reader) {
        return;
    }
    let page = &tab.ui.help.page;
    let (offset, most) = (page.offset(), page.max_offset().y);
    let screen = page.bounds().size.height - px(READER_STEP);
    let y = match action {
        Key::Step(by) => offset.y - px(READER_STEP) * by as f32,
        Key::Page(by) => offset.y - screen * by as f32,
        Key::Home | Key::First => Pixels::ZERO,
        Key::End | Key::Last => -most,
        _ => return,
    };
    page.set_offset(point(offset.x, y.clamp(-most, Pixels::ZERO)));
    cx.notify();
}

fn reader<T: Desk>(ui: &Ui, cx: &mut Context<T>) -> gpui::Div {
    let told = crate::reader::HELP.iter().map(|(title, text)| {
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(div().text_size(px(TEXT_BASE)).font_weight(FontWeight::SEMIBOLD).child(*title))
            .child(div().text_size(px(TEXT_BASE)).text_color(rgb(palette().text_2)).child(*text))
    });
    let keys = reader_keys(ui).into_iter().map(|item| pair(item.keys, item.title));
    let scroll = &ui.help.page;
    kit::dialog("Reading changes in Reader", 540.)
        .child(
            div().relative().h(px(READER_HEIGHT)).child(
                div()
                    .id("reader-help")
                    .size_full()
                    .pr_3()
                    .overflow_y_scroll()
                    .track_scroll(scroll)
                    .flex()
                    .flex_col()
                    .gap_4()
                    .children(told)
                    .child(div().flex().flex_col().child(div().text_size(px(TEXT_BASE)).font_weight(FontWeight::SEMIBOLD).child("Keys")).children(keys)),
            )
            .child(kit::scrollbar("reader-help-scrollbar", scroll)),
        )
        .child(
            div()
                .mt_1()
                .flex()
                .justify_end()
                .child(kit::btn("reader-help-close", "Close").primary().on(view::Action::Help(Action::Close), cx)),
        )
}

fn pair(keys: String, title: String) -> gpui::Div {
    div()
        .w_full()
        .flex_shrink_0()
        .min_h(px(ROW))
        .flex()
        .items_center()
        .gap_3()
        .child(div().flex_1().min_w_0().text_size(px(TEXT_BASE)).child(title))
        .child(
            div()
                .flex_shrink_0()
                .px_2()
                .rounded(px(RADIUS_CHIP))
                .bg(rgb(palette().raised))
                .text_size(px(TEXT_SMALL))
                .text_color(rgb(palette().text_2))
                .child(keys),
        )
}

fn shortcuts<T: Desk>(ui: &Ui, cx: &mut Context<T>) -> gpui::Div {
    let list = shortcut_list("shortcut-lines", ui, |ui| &ui.help.filter, ui.help.scroll.clone(), Some(LIST_HEIGHT), cx);
    kit::dialog("Keyboard shortcuts", 460.)
        .child(ui.help.filter.clone())
        .child(list)
}

pub(crate) fn shortcut_list<T: Desk>(
    id: &'static str,
    ui: &Ui,
    field: fn(&Ui) -> &Entity<CommitInput>,
    scroll: UniformListScrollHandle,
    height: Option<f32>,
    cx: &mut Context<T>,
) -> gpui::Div {
    let sized = |d: gpui::Div| match height {
        Some(height) => d.h(px(height)),
        None => d.flex_1().min_h_0(),
    };
    let filter = field(ui).read(cx).text().to_owned();
    let count = lines(&listing(ui), &filter).len();
    if count == 0 {
        return sized(div())
            .p_3()
            .child(kit::muted(format!("No shortcut matches “{}”.", filter.trim())));
    }
    sized(div()).flex().flex_col().child(
        uniform_list(
            id,
            count,
            cx.processor(move |app, range: Range<usize>, _, cx| {
                let ui = app.ui();
                let filter = field(ui).read(cx).text().to_owned();
                let lines = lines(&listing(ui), &filter);
                range
                    .filter_map(|index| lines.get(index).cloned().map(|line| (index, line)))
                    .map(|(index, line)| match line {
                        Line::Heading(section) => div()
                            .id(("shortcut-line", index))
                            .w_full()
                            .h(whole_px(ROW))
                            .px_2()
                            .flex()
                            .items_end()
                            .pb_1()
                            .text_size(px(TEXT_TINY))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(palette().text_3))
                            .child(section.to_uppercase()),
                        Line::Shortcut { keys, title } => div()
                            .id(("shortcut-line", index))
                            .w_full()
                            .h(whole_px(ROW))
                            .px_2()
                            .flex()
                            .items_center()
                            .gap_3()
                            .child(kit::fit(title).grow())
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .px_2()
                                    .rounded(px(RADIUS_CHIP))
                                    .bg(rgb(palette().raised))
                                    .text_size(px(TEXT_SMALL))
                                    .text_color(rgb(palette().text_2))
                                    .child(keys),
                            ),
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(&scroll)
        .flex_1()
        .min_h_0(),
    )
    .child(kit::scrollbar(gpui::SharedString::from(format!("{id}-scrollbar")), &scroll))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn listed(section: &'static str, keys: &str, title: &str) -> Listed {
        Listed { section, keys: keys.into(), title: title.into() }
    }

    #[test]
    fn the_filter_keeps_matching_shortcuts_under_their_headings() {
        let listing = [
            listed("Fetch, pull and push", "⌘L", "Fetch all remotes"),
            listed("Fetch, pull and push", "⇧⌘L", "Pull"),
            listed("Changes and commits", "S", "Stage file"),
            listed("Changes and commits", "⇧⌘S", "Stage all"),
        ];
        assert_eq!(lines(&listing, "").len(), 6);
        assert_eq!(
            lines(&listing, "stage"),
            [
                Line::Heading("Changes and commits"),
                Line::Shortcut { keys: "S".into(), title: "Stage file".into() },
                Line::Shortcut { keys: "⇧⌘S".into(), title: "Stage all".into() },
            ]
        );
        let by_keys = |filter| {
            lines(&listing, filter)
                .into_iter()
                .filter_map(|line| match line {
                    Line::Shortcut { title, .. } => Some(title),
                    Line::Heading(_) => None,
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(by_keys("cmd-shift-l"), ["Pull"]);
        assert_eq!(by_keys("⇧⌘"), ["Pull", "Stage all"]);
        assert_eq!(by_keys("PULL"), ["Pull"]);
        assert!(lines(&listing, "rebase").is_empty());
    }

    #[test]
    fn every_command_shortcut_has_a_section_in_order() {
        for command in commands::all().filter(|command| command.shortcut.is_some()) {
            assert_ne!(heading_order(heading(command.group)), usize::MAX, "{}", command.id);
        }
    }

    #[test]
    fn the_licence_shown_in_the_app_is_the_one_it_is_released_under() {
        assert_eq!(env!("CARGO_PKG_LICENSE"), "GPL-3.0-or-later");
        assert!(LICENCE.contains("GNU General Public License, version 3 or later"));
        assert!(COPYRIGHT.starts_with("Copyright ©"));
        let path = licence().expect("a place for the licence");
        let text = std::fs::read_to_string(&path).unwrap_or_else(|error| panic!("{}: {error}", path.display()));
        assert!(text.trim_start().starts_with("GNU GENERAL PUBLIC LICENSE"));
        assert!(text.contains("Version 3, 29 June 2007"));
    }

    #[test]
    fn the_git_notices_are_where_the_bundle_or_the_source_keeps_them() {
        let path = notices().expect("a place for the notices");
        assert!(path.ends_with("git-notices.txt"));
        assert!(path.is_file(), "{} is missing", path.display());
    }
}
