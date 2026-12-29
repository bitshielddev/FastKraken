use crate::{
    Tab, merge, publish,
    reader::{Action as Read, Base, Format, Scope, Step},
    refs, search, sync,
    view::{Action, Desk, Discard, Menu, Selection, Tone},
};
use gpui::{App, Size, px};
use std::time::Duration;

fn ask(step: Step) -> Action {
    Action::Reader(Read::Propose(step))
}

fn step(tab: &mut Tab, step: &str, window: &mut gpui::Window, cx: &mut gpui::Context<Tab>) {
    let (name, argument) = step.split_once(':').unwrap_or((step, ""));
    let index = argument.parse::<usize>().unwrap_or(0);
    let action = match name {
        "commit" => tab
            .ui
            .history
            .get(index)
            .map(|row| Action::Select(Selection::Commit(row.oid.clone()))),
        "file" => tab
            .ui
            .inspection
            .files
            .get(index)
            .map(|file| Action::Inspect(crate::inspection::Action::OpenFile(file.path.clone()))),
        "cpick" | "crange" => tab.ui.history.get(index).map(|row| {
            let how = if name == "cpick" { crate::picked::How::Toggle } else { crate::picked::How::Range };
            Action::Compare(crate::compare::Action::Pick { rev: crate::compare::Rev::Commit(row.oid.clone()), how })
        }),
        "reword" => tab.ui.history.get(index).map(|row| Action::Rewrite(crate::rewrite::Action::Reword(row.oid.clone()))),
        "irebase" => tab.ui.history.get(index).map(|row| {
            let onto = crate::merge::Source::Commit(row.oid.clone());
            Action::RebaseEditor(crate::rebase_editor::Action::Open { branch: None, onto })
        }),
        "irow" => {
            let choice = match argument.split_once('/').map(|(_, choice)| choice) {
                Some("reword") => crate::rebase_editor::Choice::Reword,
                Some("squash") => crate::rebase_editor::Choice::Squash,
                Some("drop") => crate::rebase_editor::Choice::Drop,
                _ => crate::rebase_editor::Choice::Pick,
            };
            let row = argument.split('/').next().and_then(|row| row.parse().ok()).unwrap_or(0);
            Some(Action::RebaseEditor(crate::rebase_editor::Action::Set(row, choice)))
        }
        "splitplan" => {
            let (index, script) = argument.split_once(':').unwrap_or((argument, ""));
            let commit = index.parse::<usize>().ok().and_then(|index| tab.ui.history.get(index)).map(|row| row.oid.clone());
            match (commit, std::fs::read_to_string(script)) {
                (Some(commit), Ok(script)) => crate::split::rehearsal::pose(tab, commit, script, cx),
                _ => eprintln!("Cannot read the plan: {step}"),
            }
            None
        }
        "splitask" => {
            use crate::reader::{LIMITS, Limits, Means, Rehearsal};
            let words: Vec<&str> = argument.splitn(5, ':').collect();
            let word = |at: usize| words.get(at).copied().unwrap_or_default();
            let account = match word(1) {
                "none" => None,
                "key" => Some(Rehearsal::pretend(Means::Key)),
                _ => Some(Rehearsal::pretend(Means::Plan)),
            };
            let courier = Rehearsal::new(account);
            let script = std::fs::read_to_string(word(4)).unwrap_or_default();
            match word(2) {
                "prose" => courier.plan(|_| "I could not find any changes in what you sent. Could you paste the diff again?".to_owned()),
                _ => courier.plan(move |request| crate::split::rehearsal::reply(request, &script)),
            }
            courier.hold(matches!(word(2), "held" | "writing"));
            courier.write(if word(2) == "writing" { 120 } else { 0 });
            courier.refuse(crate::openai::posed_refusal(word(2)));
            tab.ui.reader.rehearse(std::sync::Arc::new(courier), Limits { request: word(3).parse().unwrap_or(LIMITS.request), ..LIMITS });
            let commit = word(0).parse::<usize>().ok().and_then(|index| tab.ui.history.get(index)).map(|row| row.oid.clone());
            commit.map(|commit| Action::SplitCommit(crate::split::view::Action::Propose(commit)))
        }
        "splitagain" => Some(Action::SplitCommit(crate::split::view::Action::Again)),
        "splitset" => {
            use crate::split::{asking::State, proposal::Step};
            let state = match argument.split_once('/').map(|(_, state)| state) {
                Some("full") => State::Full,
                Some("hide") => State::Hidden,
                _ => State::Named,
            };
            let file = argument.split('/').next().and_then(|file| file.parse().ok()).unwrap_or(0);
            Some(Action::SplitCommit(crate::split::view::Action::Ask(Step::Set(file, state))))
        }
        "splitfit" => Some(Action::SplitCommit(crate::split::view::Action::Ask(crate::split::proposal::Step::Fit))),
        "splitexact" => Some(Action::SplitCommit(crate::split::view::Action::Ask(crate::split::proposal::Step::Exact(argument != "back")))),
        "splitsend" => Some(Action::SplitCommit(crate::split::view::Action::Ask(crate::split::proposal::Step::Plan))),
        "splitrow" => Some(Action::SplitCommit(crate::split::view::Action::Highlight(index))),
        "splitopen" => Some(Action::SplitCommit(crate::split::view::Action::Toggle(index))),
        "splitmenu" => Some(Action::SplitCommit(crate::split::view::Action::Pop { what: crate::split::view::Pop::Move, row: None, at: None })),
        "splitto" => Some(Action::SplitCommit(crate::split::view::Action::Move(match index {
            0 => crate::split::editor::To::New,
            at => crate::split::editor::To::Part(at - 1),
        }))),
        "splitmessage" => Some(Action::SplitCommit(crate::split::view::Action::Edit(None))),
        "splitapply" => Some(Action::SplitCommit(crate::split::view::Action::Apply)),
        "imove" => Some(Action::RebaseEditor(crate::rebase_editor::Action::Shift(if index == 0 { -1 } else { 1 }))),
        "cfile" => tab
            .ui
            .compare
            .files
            .get(index)
            .map(|file| Action::Compare(crate::compare::Action::OpenFile(file.path.clone()))),
        "history" => Some(Action::FileHistory(crate::file_history::Action::OpenHere)),
        "historyentry" => Some(Action::FileHistory(crate::file_history::Action::Choose(index))),
        "blame" => Some(Action::Blame(crate::blame::Action::OpenHere)),
        "blameline" => Some(Action::Blame(crate::blame::Action::Choose(index))),
        "search" => {
            tab.dispatch(Action::Search(search::Action::Open), window, cx);
            tab.ui.search.input.update(cx, |input, cx| input.set_text(argument, cx));
            None
        }
        "searchpick" => Some(Action::Search(search::Action::Pick(None))),
        "searchgraph" => Some(Action::Search(search::Action::ShowInGraph)),
        "changes" => Some(Action::Select(Selection::Changes)),
        "filetree" => Some(Action::FileList(crate::file_list::Action::Show(crate::file_list::Mode::Tree))),
        "filelist" => Some(Action::FileList(crate::file_list::Action::Show(crate::file_list::Mode::List))),
        "filefilter" => {
            if let Some(panel) = crate::file_list::Panel::of(&tab.ui) {
                tab.dispatch(Action::FileList(crate::file_list::Action::Filter(panel)), window, cx);
                let input = tab.ui.file_list.input(panel).clone();
                input.update(cx, |input, cx| input.set_text(argument, cx));
            }
            None
        }
        "browse" => Some(Action::Browse(crate::browse::Action::Open(match &tab.ui.selection {
            Some(Selection::Commit(oid)) => crate::compare::Rev::Commit(oid.clone()),
            _ => crate::compare::Rev::WorkingTree,
        }))),
        "browsefile" => {
            let rev = tab.ui.browse.rev().cloned().unwrap_or(crate::compare::Rev::WorkingTree);
            Some(Action::Browse(crate::browse::Action::Reveal(rev, argument.into())))
        }
        "browsefilter" => {
            let input = tab.ui.browse.filter.clone();
            input.update(cx, |input, cx| input.set_text(argument, cx));
            None
        }
        "findfile" => {
            let goal = crate::palette::Goal::History;
            tab.dispatch(Action::Palette(crate::palette::Action::Open(crate::palette::Mode::Files(goal))), window, cx);
            tab.ui.palette.field.update(cx, |input, cx| input.set_text(argument, cx));
            None
        }
        "identity" => Some(Action::Identity(crate::identity::Action::Edit)),
        "autofetch" => Some(Action::AutoFetch(crate::autofetch::Action::Tick)),
        "wfile" => tab.ui.files.get(index).map(|file| {
            Action::Select(Selection::File {
                path: file.path.clone(),
                staged: file.staged,
            })
        }),
        "wpick" => tab.ui.files.get(index).map(|file| {
            Action::Picked(crate::picked::Action::Click {
                path: file.path.clone(),
                staged: file.staged,
                how: crate::picked::How::Toggle,
            })
        }),
        "stash" => tab
            .ui
            .stash
            .entries
            .get(index)
            .map(|entry| Action::Select(Selection::Stash(entry.oid.clone()))),
        "stashoptions" => Some(Action::Stash(crate::stash::Action::ToggleOptions)),
        "stashmessage" => {
            if let Some(field) = tab.ui.stash.message() {
                field.clone().update(cx, |input, cx| input.set_text(argument, cx));
            }
            None
        }
        "stashstaged" => Some(Action::Stash(crate::stash::Action::ToggleStaged)),
        "stashfiles" => Some(Action::Stash(crate::stash::Action::ToggleFiles)),
        "stashfile" => tab
            .ui
            .stash
            .files
            .get(index)
            .map(|file| Action::Stash(crate::stash::Action::OpenFile(file.path.clone()))),
        "opendiff" => Some(Action::OpenDiff),
        "linepick" => Some(Action::Lines(crate::lines::Action::Press { row: index, how: crate::lines::How::One })),
        "linerange" => Some(Action::Lines(crate::lines::Action::Press { row: index, how: crate::lines::How::Range })),
        "textpick" => Some(Action::Text(crate::diff_select::Action::Press {
            column: crate::diff_select::Column::Unified,
            spot: crate::diff_select::Spot { row: index, at: 0 },
            clicks: 1,
            extend: false,
        })),
        "conflictpick" => Some(Action::Text(crate::diff_select::Action::Press {
            column: crate::diff_select::Column::Resolver(crate::find::Pane::Incoming),
            spot: crate::diff_select::Spot { row: index, at: 4 },
            clicks: 1,
            extend: false,
        })),
        "textto" => Some(Action::Text(crate::diff_select::Action::DragTo {
            spot: crate::diff_select::Spot { row: index, at: 6 },
            edge: crate::diff_select::Edge::Inside,
        })),
        "wholefile" => Some(Action::DiffOptions(crate::diff_options::Action::Set(crate::diff_options::Choice::WholeFile, true))),
        "ignorespace" => Some(Action::DiffOptions(crate::diff_options::Action::Set(crate::diff_options::Choice::IgnoreWhitespace, true))),
        "wrap" => Some(Action::DiffOptions(crate::diff_options::Action::Set(crate::diff_options::Choice::Wrap, true))),
        "nextchange" => Some(Action::DiffOptions(crate::diff_options::Action::Next)),
        "difffind" => {
            tab.dispatch(Action::Find(crate::find::Action::Front), window, cx);
            tab.ui.find.input.update(cx, |input, cx| input.set_text(argument, cx));
            None
        }
        "findnext" => Some(Action::Find(crate::find::Action::Step(1))),
        "image" => Some(Action::Images(crate::image_diff::Action::Show(crate::image_diff::Mode::Image))),
        "fileview" => Some(Action::FileView(crate::file_view::Action::Show(crate::file_view::View::File))),
        "split" => Some(Action::DiffMode(crate::view::DiffMode::Split)),
        "unified" => Some(Action::DiffMode(crate::view::DiffMode::Unified)),
        "fontsize" => Some(Action::DiffText(crate::diff_text::Action::Size(index as u32))),
        "tabwidth" => Some(Action::DiffText(crate::diff_text::Action::Tab(index as u32))),
        "linenumbers" => Some(Action::DiffText(crate::diff_text::Action::ToggleNumbers)),
        "difffont" => Some(Action::DiffText(crate::diff_text::Action::Font(argument.to_owned()))),
        "read" => Some(match argument {
            "" => Action::Run("branch.read"),
            branch => Action::Reader(Read::Open(Scope::Branch { branch: branch.into(), base: Base::Suggested })),
        }),
        "readcommit" => Some(Action::Run("commit.read")),
        "readpicks" => Some(Action::Run("commits.read")),
        "readbases" => Some(Action::Reader(Read::ToggleBases)),
        "readfilter" => {
            tab.ui.reader.filter_bases(argument, cx);
            None
        }
        "readbase" => Some(Action::Reader(Read::Base(Base::Ref(argument.into())))),
        "readtogether" => Some(Action::Reader(Read::Together)),
        "readentry" => tab.ui.reader.commits().get(index).map(|row| Action::Reader(Read::Commit(row.oid.clone()))),
        "readfile" => tab.ui.reader.files().get(index).map(|file| Action::Reader(Read::File(file.path.clone()))),
        "readview" => Some(Action::Reader(Read::Show(match argument {
            "diff" => crate::reader::View::Diff,
            "picture" => crate::reader::View::Picture,
            "preview" => crate::reader::View::Preview,
            _ => crate::reader::View::File,
        }))),
        "readchapters" => Some(Action::Reader(Read::Read(crate::reader::Mode::Chapters))),
        "readfiles" => Some(Action::Reader(Read::Read(crate::reader::Mode::Files))),
        "readfold" => Some(Action::Reader(Read::Follow(crate::reader::To::Fold(index)))),
        "readsource" => Some(Action::Reader(Read::Follow(crate::reader::To::Source(index)))),
        "readback" => Some(Action::Reader(Read::Return)),
        "readslide" => Some(Action::Reader(Read::Slide(argument != "back"))),
        "readhelp" => Some(Action::Run("app.reader-help")),
        "readfollow" => Some(Action::Reader(Read::Follow(argument.into()))),
        "readlink" => Some(Action::Reader(Read::NextLink(argument != "back"))),
        "readsection" => Some(Action::Reader(Read::CopySection(None))),
        "readnextfile" => Some(Action::Reader(Read::NextFile(true))),
        "readnextchange" => Some(Action::Reader(Read::NextChange(true))),
        "readlook" => Some(Action::Reader(Read::ToggleLook)),
        "readsize" => Some(Action::Reader(Read::Size(argument.parse().unwrap_or(0)))),
        "readset" => {
            use crate::reader::Choice;
            let choice = match argument {
                "wrap" => Choice::Wrap,
                "numbers" => Choice::Numbers,
                "marks" => Choice::Marks,
                "body" => Choice::Body,
                "whole" => Choice::Whole,
                _ => Choice::Column,
            };
            Some(Action::Reader(Read::Set(choice, !tab.ui.reader.look().on(choice))))
        }
        "readfocus" => Some(Action::Reader(Read::ToggleFocus)),
        "readcontents" => Some(Action::Reader(Read::ToggleContents)),
        "readclose" => Some(Action::Reader(Read::Close)),
        "askopen" => {
            use crate::reader::{LIMITS, Limits, Means, Rehearsal};
            let mut words = argument.split(':');
            let account = match words.next() {
                Some("none") => None,
                Some("key") => Some(Rehearsal::pretend(Means::Key)),
                _ => Some(Rehearsal::pretend(Means::Plan)),
            };
            let request = words.next().and_then(|most| most.parse().ok()).unwrap_or(LIMITS.request);
            let courier = Rehearsal::new(account);
            let how = words.next().unwrap_or_default();
            match how {
                "other" => courier.answer(crate::reader::other_article),
                "prose" => courier.answer(|_| "I could not find any changes in what you sent. Could you paste the diff again?".to_owned()),
                _ => courier.answer(crate::reader::atlas_article),
            }
            courier.hold(matches!(how, "held" | "writing"));
            courier.write(if how == "writing" { 640 } else { 0 });
            courier.refuse(crate::openai::posed_refusal(how));
            tab.ui.reader.rehearse(std::sync::Arc::new(courier), Limits { request, ..LIMITS });
            Some(ask(Step::Open))
        }
        "openai" => {
            crate::openai::pose(tab, argument, cx);
            None
        }
        #[cfg(feature = "remote")]
        "browser" => {
            crate::browser_access::pretend(tab, argument, cx);
            None
        }
        "agents" => {
            let (folder, how) = argument.split_once(':').unwrap_or((argument, "ready"));
            if let Err(error) = crate::pi::pose(std::path::Path::new(folder), how) {
                eprintln!("Cannot pose Pi: {error}");
            }
            tab.ui.reader.unrehearse();
            Some(ask(Step::Open))
        }
        "askway" => Some(ask(Step::By(if argument == "request" { crate::reader::Way::Request } else { crate::reader::Way::Agents }))),
        "askshow" => Some(ask(Step::Open)),
        "askexact" => Some(ask(Step::Exact(argument != "back"))),
        "asktick" | "askuntick" | "asklook" => {
            let key = tab.ui.reader.preview().and_then(|preview| Some(preview.material()?.parts.get(index)?.key.clone()));
            key.map(|key| ask(if name == "asklook" { Step::Look(key) } else { Step::Include(key, name == "asktick") }))
        }
        "askformat" => Some(ask(Step::Write(if argument == "markdown" { Format::Markdown } else { Format::Html }))),
        "askgenerate" => Some(ask(Step::Generate)),
        "askcancel" => Some(ask(Step::Cancel)),
        "askmodels" => Some(ask(Step::Models(argument != "back"))),
        "tell" => Some(Action::Reader(Read::Tell(argument != "original"))),
        "saved" => Some(Action::Run("reader.saved")),
        "savedask" => {
            use crate::reader::{Doomed, Shelve};
            let saved = tab.ui.reader.shelves().held().and_then(|held| held.saved.get(index)).map(|saved| Doomed::One(saved.id.clone()));
            Some(Action::Reader(Read::Shelf(Shelve::Ask(saved.filter(|_| argument != "all").unwrap_or(Doomed::All)))))
        }
        "quit" => {
            crate::tabs::quit(cx);
            None
        }
        "tellsection" => Some(Action::Reader(Read::Section(index))),
        "tellcite" => Some(Action::Reader(Read::Follow(crate::reader::To::Cite(index)))),
        "tellopen" => Some(Action::Reader(Read::Follow(crate::reader::To::Source(index)))),
        "askleave" => Some(ask(Step::Leave)),
        "branches" => Some(Action::Refs(refs::Action::ToggleList)),
        "find" => {
            tab.ui.refs.find.update(cx, |input, cx| input.set_text(argument, cx));
            None
        }
        "key" => {
            use crate::navigate::Action as Move;
            Some(Action::Navigate(match argument {
                "up" => Move::Step(-1),
                "left" => Move::Left,
                "right" => Move::Right,
                "enter" => Move::Choose,
                "pageup" => Move::Page(-1),
                "pagedown" => Move::Page(1),
                "home" => Move::Home,
                "end" => Move::End,
                "first" => Move::First,
                "last" => Move::Last,
                "parent" => Move::Parent,
                "child" => Move::Child,
                _ => Move::Step(1),
            }))
        }
        "tabfocus" => {
            crate::kit::use_keyboard_focus(true);
            let times = index.max(1);
            window.on_next_frame(move |window, cx| {
                window.draw(cx).clear(cx);
                for _ in 0..times {
                    window.focus_next(cx);
                }
                window.refresh();
            });
            None
        }
        "newbranch" => Some(Action::Refs(refs::Action::New(refs::Kind::Branch))),
        "newworktree" => Some(Action::Worktree(crate::worktree::Action::New(match argument {
            "" => crate::worktree::Start::Head,
            branch => crate::worktree::Start::Branch(branch.into()),
        }))),
        "newtag" => Some(Action::Refs(refs::Action::New(refs::Kind::Tag))),
        "tagname" => {
            tab.ui.refs.input.update(cx, |input, cx| input.set_text(argument, cx));
            None
        }
        "tagmessage" => {
            tab.ui.refs.message.update(cx, |input, cx| input.set_text(argument, cx));
            None
        }
        "cleanup" => Some(Action::Cleanup(crate::cleanup::Action::AskMerged)),
        "drop" => argument.split_once('>').map(|(dragged, onto)| {
            Action::Drag(crate::drag::Action::Drop {
                dragged: crate::commands::Target::Branch(dragged.into()),
                dragged_also: None,
                onto: crate::commands::Target::Branch(onto.into()),
                onto_also: None,
                at: gpui::point(px(520.), px(150.)),
            })
        }),
        "pin" => Some(Action::Pin(crate::pin::Action::Pin(format!("refs/heads/{argument}")))),
        "changescolumn" => Some(Action::Columns(crate::columns::Action::Toggle(crate::columns::Column::Changes))),
        "bodies" => Some(Action::Columns(crate::columns::Action::Bodies)),
        "otherrefs" => Some(Action::GraphView(crate::graph_view::Action::ToggleOtherRefs)),
        "highlight" => tab.ui.history.get(index).map(|row| Action::Highlight(crate::highlight::Action::Show(row.oid.clone()))),
        "pickbranch" => Some(Action::Sidebar(crate::sidebar::Action::Pick {
            name: argument.into(),
            how: Some(crate::picked::How::Toggle),
        })),
        "sectionmenu" => {
            let section = match argument {
                "remotes" => refs::Section::Remotes,
                "tags" => refs::Section::Tags,
                "stashes" => refs::Section::Stashes,
                "worktrees" => refs::Section::Worktrees,
                _ => refs::Section::Branches,
            };
            Some(Action::Menu(Some(Menu::Object {
                target: crate::commands::Target::Section(section),
                at: gpui::point(px(150.), px(80.)),
            })))
        }
        "pull" => Some(Action::Sync(sync::Action::ToggleOptions)),
        "fetch" => Some(Action::Sync(sync::Action::FetchAll)),
        "switch" => Some(Action::Refs(refs::Action::Switch(argument.into()))),
        "push" => Some(Action::Sync(sync::Action::Push)),
        "activity" => {
            tab.dispatch(Action::Activity(crate::activity::Action::Toggle), window, cx);
            (argument == "reads").then_some(Action::Activity(crate::activity::Action::ToggleReads))
        }
        "repo" => Some(Action::Menu(Some(Menu::Repo))),
        "readmenu" => Some(Action::Menu(Some(Menu::Reader))),
        "changesmenu" => Some(Action::Menu(Some(Menu::Changes {
            at: gpui::point(px(520.), px(96.)),
        }))),
        "labels" => tab.ui.history.get(index).map(|row| {
            Action::Menu(Some(Menu::Labels {
                oid: row.oid.clone(),
                at: gpui::point(px(520.), px(120.)),
            }))
        }),
        "menukey" => Some(Action::MenuKey(match argument {
            "up" => crate::commands::Key::Up,
            "left" => crate::commands::Key::Left,
            "right" => crate::commands::Key::Right,
            "enter" => crate::commands::Key::Enter,
            _ => crate::commands::Key::Down,
        })),
        "more" => Some(Action::Menu(Some(Menu::CommitActions))),
        "about" => Some(Action::Help(crate::help::Action::About)),
        "preferences" => {
            use crate::preferences::{Action as P, Section};
            let section = match argument {
                "appearance" => Section::Appearance,
                "accounts" => Section::Accounts,
                "git" => Section::Git,
                "diff" => Section::Diff,
                "tools" => Section::Tools,
                "openai" => Section::OpenAi,
                #[cfg(feature = "remote")]
                "browser" => Section::Browser,
                "shortcuts" => Section::Shortcuts,
                "repository" => Section::Repository,
                _ => Section::General,
            };
            Some(Action::Preferences(P::Open(Some(section))))
        }
        "theme" => {
            use crate::appearance::{Action as Appearance, Choice};
            let choice = match argument {
                "light" => Choice::Light,
                "system" => Choice::System,
                _ => Choice::Dark,
            };
            Some(Action::Appearance(Appearance::Choose(choice)))
        }
        "contrast" => {
            use crate::appearance::{Action as Appearance, Contrast};
            let contrast = match argument {
                "increased" => Contrast::Increased,
                "system" => Contrast::System,
                _ => Contrast::Standard,
            };
            Some(Action::Appearance(Appearance::Contrast(contrast)))
        }
        "zoom" => Some(Action::Zoom(crate::zoom::Action::Set(argument.parse().unwrap_or(crate::zoom::ACTUAL)))),
        "shortcuts" => {
            tab.dispatch(Action::Help(crate::help::Action::Shortcuts), window, cx);
            tab.ui.help.filter.update(cx, |input, cx| input.set_text(argument, cx));
            None
        }
        "palette" => {
            tab.dispatch(Action::Run("app.palette"), window, cx);
            tab.ui.palette.field.update(cx, |input, cx| input.set_text(argument, cx));
            None
        }
        "nosidebar" => Some(Action::ToggleSidebar),
        "nopanel" => Some(Action::TogglePanel),
        "remotes" => Some(Action::Menu(Some(Menu::Remotes {
            at: gpui::point(px(176.), px(290.)),
        }))),
        "reset" => Some(Action::Reverse(crate::reverse::Action::Start(crate::reverse::Operation::SoftReset))),
        "hardreset" => Some(Action::Reverse(crate::reverse::Action::Start(crate::reverse::Operation::HardReset))),
        "discard" => tab
            .ui
            .files
            .get(index)
            .map(|file| Action::AskDiscard(Discard::File(file.path.clone()))),
        "conflict" => tab
            .ui
            .operation
            .conflicted()
            .get(index)
            .map(|path| Action::Merge(merge::Action::Open(path.to_path_buf()))),
        "wholeconflict" => Some(Action::Merge(merge::Action::WholeFile(true))),
        "original" => Some(Action::Merge(merge::Action::ShowOriginal(true))),
        "abort" => Some(Action::Operation(crate::operation::Action::Abort)),
        "choose" => Some(Action::Merge(merge::Action::Choose(
            index,
            merge::Side::Current,
        ))),
        "publish" => Some(Action::Publish(publish::Action::Publish)),
        "remote" => Some(Action::Publish(publish::Action::Add)),
        "remote-list" => Some(Action::Publish(publish::Action::Menu)),
        "rename-remote" => Some(Action::Publish(publish::Action::EditRemote(
            publish::RemoteEdit::Rename(argument.into()),
        ))),
        "remove-remote" => Some(Action::Publish(publish::Action::EditRemote(
            publish::RemoteEdit::Remove(argument.into()),
        ))),
        "remote-name" => {
            tab.ui.publish.name.update(cx, |input, cx| input.set_text(argument, cx));
            None
        }
        "save-remote" => Some(Action::Publish(publish::Action::SaveRemoteEdit)),
        "pushbranch" => Some(Action::Publish(publish::Action::PushBranch)),
        "clone" => Some(Action::Clone(crate::clone::Action::Open)),
        "cloneaddress" => {
            tab.ui.cloning.address.update(cx, |input, cx| input.set_text(argument, cx));
            None
        }
        "cloneinto" => Some(Action::Clone(crate::clone::Action::SetParent(argument.into()))),
        "cloneadvanced" => Some(Action::Clone(crate::clone::Action::ToggleAdvanced)),
        "cloneoption" => {
            use crate::clone::Choice;
            let choice = match argument {
                "single" => Choice::Single,
                "blobless" => Choice::Blobless,
                "sparse" => Choice::Sparse,
                "submodules" => Choice::Submodules,
                _ => Choice::Shallow,
            };
            Some(Action::Clone(crate::clone::Action::Toggle(choice)))
        }
        "sparseunfold" => Some(Action::Sparse(crate::sparse::Action::Unfold(argument.into()))),
        "sparsetick" => Some(Action::Sparse(crate::sparse::Action::Tick(argument.into()))),
        "cloneparent" => Some(Action::Clone(crate::clone::Action::ChooseParent)),
        "folders" => {
            let home = std::path::PathBuf::from(argument);
            let volumes = home.join("Volumes");
            crate::chooser::pose(Some(crate::chooser::folders::Grounds { home: Some(home), volumes }));
            None
        }
        "openfolder" => Some(Action::Open),
        "foldergo" => Some(Action::Chooser(crate::chooser::Action::Go(argument.into()))),
        "folderrow" => Some(Action::Chooser(crate::chooser::Action::Row(argument.into(), 1))),
        "folderhidden" => Some(Action::Chooser(crate::chooser::Action::ToggleHidden)),
        "folderaccept" => Some(Action::Chooser(crate::chooser::Action::Accept)),
        "savepatch" => Some(Action::Patch(crate::patch::Action::Save(crate::patch::Source::Changes(crate::patch::Changes::All)))),
        "foldername" => {
            let input = tab.ui.chooser.name.clone();
            input.update(cx, |input, cx| input.set_text(argument, cx));
            None
        }
        "folderfilter" => {
            let input = tab.ui.chooser.filter.clone();
            input.update(cx, |input, cx| input.set_text(argument, cx));
            None
        }
        "close" => Some(Action::Start(crate::start::Action::Close)),
        "opentab" => {
            crate::tabs::open_elsewhere(argument.into(), |_, _| {}, cx);
            None
        }
        "newtab" => Some(Action::Tabs(crate::tabs::Action::New)),
        "tabname" => {
            tab.name = Some(argument.to_owned());
            None
        }
        "tabmenu" => Some(Action::Menu(Some(Menu::Object {
            target: crate::commands::Target::Tab(index),
            at: gpui::point(px(90. + 160. * index as f32), px(62.)),
        }))),
        "manage" | "library" => Some(Action::Repos(crate::repos::Action::Open)),
        "overview" => (!crate::repos::managing(&tab.ui)).then_some(Action::Repos(crate::repos::Action::Toggle)),
        "overviewnew" => Some(Action::Repos(crate::repos::Action::Show(crate::repos::Page::New))),
        "projects" => Some(Action::Repos(crate::repos::Action::UseProjects(argument.into()))),
        "favourite" => Some(Action::Repos(crate::repos::Action::Favourite(argument.into(), true))),
        "repopick" => Some(Action::Repos(crate::repos::Action::Pick(argument.into()))),
        "repofocus" => Some(Action::Repos(crate::repos::Action::Focus(argument.into()))),
        "repofetch" => Some(Action::Repos(crate::repos::Action::Run(crate::repos::Kind::Fetch))),
        "repofile" => crate::repos::panel::listed(&tab.ui).into_iter().nth(index).map(|file| Action::Repos(crate::repos::Action::File(file))),
        "repopanel" => {
            let window = crate::theme::unzoomed(window.viewport_size().width);
            argument.parse::<f32>().ok().map(|width| Action::Repos(crate::repos::Action::Resize(crate::repos::table::Edge::Panel, window - width)))
        }
        "reposidebar" => argument.parse::<f32>().ok().map(|width| Action::Repos(crate::repos::Action::Resize(crate::repos::table::Edge::Sidebar, width))),
        "promptok" => Some(Action::Prompt(crate::prompt::Action::Confirm)),
        "tickedmenu" => Some(Action::Menu(Some(Menu::Object {
            target: crate::commands::Target::Ticked,
            at: gpui::point(px(argument.parse().unwrap_or(900.)), px(300.)),
        }))),
        "collectfolder" => Some(Action::Collections(crate::collections::Action::FolderChosen(argument.into()))),
        "collection" => crate::settings::memory(cx)
            .and_then(|memory| memory.collections.iter().find(|collection| collection.name == argument).map(|collection| collection.id))
            .map(|id| Action::Collections(crate::collections::Action::Show(Some(id)))),
        "showtab" => Some(Action::Tabs(crate::tabs::Action::Show(index))),
        "startfilter" => {
            tab.ui.start.filter.update(cx, |input, cx| input.set_text(argument, cx));
            None
        }
        "recentpalette" => Some(Action::Palette(crate::palette::Action::Open(crate::palette::Mode::Recent))),
        "init" => Some(Action::Init(crate::init::Action::Open)),
        "initname" => {
            tab.ui.init.name.update(cx, |input, cx| input.set_text(argument, cx));
            None
        }
        "initin" => Some(Action::Init(crate::init::Action::SetParent(argument.into()))),
        "inithere" => Some(Action::Init(crate::init::Action::Here(argument.into()))),
        "amend" => Some(Action::ToggleAmend),
        "commitoptions" => Some(Action::CommitOptions(crate::commit_options::Action::ToggleOpen)),
        "skiphooks" => Some(Action::CommitOptions(crate::commit_options::Action::ToggleSkipHooks)),
        "pushafter" => Some(Action::CommitOptions(crate::commit_options::Action::TogglePush)),
        "coauthors" => Some(Action::CommitOptions(crate::commit_options::Action::OpenCoauthors)),
        "hideref" => Some(Action::GraphView(crate::graph_view::Action::Hide(argument.into()))),
        "soloref" => Some(Action::GraphView(crate::graph_view::Action::Solo(argument.into()))),
        "authors" => Some(Action::GraphView(crate::graph_view::Action::OpenAuthors)),
        "submit" => Some(Action::Commit),
        "description" => {
            tab.ui.description.update(cx, |input, cx| input.set_text(&argument.replace("\\n", "\n"), cx));
            None
        }
        "signin" => {
            if let Some(field) = tab.ui.prompt.field().cloned() {
                field.update(cx, |input, cx| input.set_text(argument, cx));
            }
            if let Some(field) = tab.ui.prompt.second().cloned() {
                field.update(cx, |input, cx| input.set_text("trail-pass", cx));
            }
            None
        }
        "type" => {
            tab.ui
                .input
                .update(cx, |input, cx| input.set_text(argument, cx));
            None
        }
        "fieldmenu" => {
            let (x, y) = argument.split_once('x').unwrap_or(("900", "560"));
            let at = gpui::point(px(x.parse().unwrap_or(900.)), px(y.parse().unwrap_or(560.)));
            let field = tab.ui.input.clone();
            tab.ui.focus_on_open = false;
            window.focus(&gpui::Focusable::focus_handle(field.read(cx), cx), cx);
            field.update(cx, |input, cx| {
                input.choose(crate::view::commit_input::FieldCommand::SelectAll, window, cx);
                input.open_menu(at, window, cx);
            });
            None
        }
        "spellmenu" => {
            let (x, y) = argument.split_once('x').unwrap_or(("900", "560"));
            let at = gpui::point(px(x.parse().unwrap_or(900.)), px(y.parse().unwrap_or(560.)));
            let field = tab.ui.input.clone();
            tab.ui.focus_on_open = false;
            window.focus(&gpui::Focusable::focus_handle(field.read(cx), cx), cx);
            field.update(cx, |input, cx| {
                if input.select_misspelt(0, cx) && !input.misspelt().is_empty() {
                    input.open_menu(at, window, cx);
                }
            });
            None
        }
        "say" => {
            let (tone, text) = argument.split_once(':').unwrap_or(("info", argument));
            tab.ui.say(
                match tone {
                    "error" => Tone::Error,
                    "success" => Tone::Success,
                    "progress" => Tone::Progress,
                    _ => Tone::Info,
                },
                text.replace("\\n", "\n"),
            );
            None
        }
        "output" => tab
            .ui
            .notices
            .items()
            .iter()
            .rev()
            .find(|notice| notice.output.is_some())
            .map(|notice| Action::Notice(crate::notice::Action::ToggleOutput(notice.id))),
        "size" => {
            if let Some((width, height)) = argument.split_once('x')
                && let (Ok(width), Ok(height)) = (width.parse::<f32>(), height.parse::<f32>())
            {
                window.resize(Size::new(px(width), px(height)));
            }
            None
        }
        _ => {
            eprintln!("Unknown scene step: {step}");
            None
        }
    };
    if let Some(action) = action {
        tab.dispatch(action, window, cx);
    }
    cx.notify();
}

pub fn drive(handle: crate::tabs::Front, scene: String, cx: &App) {
    cx.spawn(async move |cx| {
        let pause = async |cx: &mut gpui::AsyncApp, millis| {
            cx.background_executor()
                .timer(Duration::from_millis(millis))
                .await
        };
        let settled = |tab: &Tab, cx: &App| {
            let ready = match tab.repo {
                Some(_) => true,
                None => crate::repos::managing(&tab.ui) && crate::overview::shared(cx).is_none_or(|model| model.read(cx).settled()),
            };
            ready
                && tab.settled()
                && !tab.ui.chooser.reading()
                && !tab.ui.loading_diff()
                && !tab.loading_status
                && !tab.loading_page
                && !tab.ui.search.loading()
                && !tab.ui.blame.reading()
                && tab.ui.split.settled()
                && (!tab.ui.reader.open() || tab.ui.reader.settled())
                && !tab.ui.amend.as_ref().is_some_and(|amend| amend.original.is_none())
        };
        let present = |cx: &mut gpui::AsyncApp, nudge: f32| {
            let _ = handle.update(cx, |_, window, cx| {
                let size = window.viewport_size();
                window.resize(Size::new(size.width + px(nudge), size.height));
                window.refresh();
                cx.notify();
            });
        };
        for _ in 0..200 {
            pause(cx, 50).await;
            if handle.read_with(cx, |tab, cx| settled(tab, cx)).unwrap_or(false) {
                break;
            }
        }
        pause(cx, 300).await;
        for part in scene.split(',').filter(|part| !part.is_empty()) {
            if part == "frame" {
                for by in [1., -1.] {
                    present(cx, by);
                    pause(cx, 150).await;
                }
                continue;
            }
            if part == "readtime" {
                crate::perf::reading(handle, cx);
                continue;
            }
            let _ = handle.update(cx, |tab, window, cx| step(tab, part, window, cx));
            for _ in 0..100 {
                pause(cx, 50).await;
                if handle.read_with(cx, |tab, cx| settled(tab, cx)).unwrap_or(true) {
                    break;
                }
            }
            pause(cx, 250).await;
        }
        for round in 0..40 {
            present(cx, if round % 2 == 0 { 1. } else { -1. });
            pause(cx, 150).await;
        }
    })
    .detach();
}
