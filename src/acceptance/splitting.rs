use super::*;
use crate::{
    commands::{self, Availability, Target},
    compare,
    diff_options::{self, Choice},
    find,
    navigate::Zone,
    prompt,
    split::{
        editor::{Editor, Row, To},
        plan::Mended,
        rehearsal,
        view::{self as split, Pop},
    },
    tabs,
};

const RETURN: &str = if cfg!(target_os = "macos") { "cmd-enter" } else { "ctrl-enter" };
pub(super) const PLAN: &str = r#"[
    {"summary": "Rename the notes", "reason": "The new name stands alone.", "units": ["field.txt"]},
    {"summary": "Open the gates", "body": "Two of them.", "units": ["gates.txt#1", "gates.txt#2"]},
    {"summary": "Add the map", "units": ["gates.txt#3", "map.txt"]}
]"#;

pub(super) fn gates(edits: &[(usize, &str)]) -> String {
    (1..=60)
        .map(|n| match edits.iter().find(|(at, _)| *at == n) {
            Some((_, text)) => format!("{text}\n"),
            None => format!("gate {n} is shut\n"),
        })
        .collect()
}

fn whole() -> String {
    gates(&[(4, "gate 4 is open"), (30, "gate 30 is open"), (55, "gate 55 is on the map")])
}

pub(super) fn series(root: &Path) -> Result<String> {
    git(root, &["log", "--reverse", "--format=%s"])
}

fn placed(root: &Path) -> Result<String> {
    Ok([git(root, &["ls-files", "--stage"])?, git(root, &["status", "--porcelain=v1", "--untracked-files=all"])?].join("\n"))
}

fn editor(tab: &Tab) -> Option<&Editor> {
    tab.ui.split.editor()
}

pub(super) fn summaries(tab: &Tab) -> Vec<String> {
    editor(tab).map(|editor| editor.plan().parts.iter().map(|part| part.summary.clone()).collect()).unwrap_or_default()
}

fn rows(tab: &Tab) -> Vec<String> {
    let Some(editor) = editor(tab) else { return Vec::new() };
    let name = |row: &Row| match row {
        Row::Unplaced => "Not placed".to_owned(),
        Row::Part(at) => format!("{} {}", at + 1, editor.plan().parts[*at].summary),
        Row::File(file) => format!("- {} {}/{}", file.path.display(), file.here, file.changes),
        Row::Change { lines, text, .. } => format!("-- {lines} {text}"),
    };
    editor.rows().iter().map(name).collect()
}

pub(super) fn previewed(tab: &Tab) -> bool {
    tab.ui.split.settled() && split::shows_diff(&tab.ui) && !split::updating(&tab.ui)
}

pub(super) fn act(action: split::Action) -> Action {
    Action::SplitCommit(action)
}

impl Replay<'_> {
    pub(super) async fn splitting(&mut self, dir: &Path) -> Result<()> {
        self.review_a_plan(dir).await?;
        self.edit_and_split(dir).await?;
        self.undo_and_redo_the_split().await?;
        self.wait_for_a_moved_branch(dir).await?;
        self.keep_unsaved_work(dir).await?;
        self.ask_before_discarding(dir).await?;
        self.move_tied_changes(dir).await?;
        self.hold_until_everything_is_placed(dir).await?;
        self.leave_the_rest_alone(dir).await?;
        self.keep_the_plan_after_a_failure(dir).await?;
        self.planning(dir).await
    }

    pub(super) fn trail(&mut self, dir: &Path, name: &str) -> Result<(PathBuf, String)> {
        let root = init(dir, name)?;
        fs::write(root.join("notes.txt"), "first note\nsecond note\nthird note\n")?;
        fs::write(root.join("camp.txt"), "camp\n")?;
        record(&root, "gates.txt", &gates(&[]), "Start the trail")?;
        git(&root, &["add", "--all"])?;
        git(&root, &["commit", "-qm", "Write the notes"])?;
        fs::rename(root.join("notes.txt"), root.join("field.txt"))?;
        fs::write(root.join("gates.txt"), whole())?;
        fs::write(root.join("map.txt"), "north\nsouth\n")?;
        git(&root, &["add", "--all"])?;
        git(&root, &["commit", "-qm", "Rework the trail\n\nFixes #7"])?;
        let commit = oid(&root, "HEAD")?;
        record(&root, "camp.txt", "camp\nfire\n", "Light a fire")?;
        Ok((root, commit))
    }

    pub(super) async fn arrive(&mut self, root: &Path, commit: &str) -> Result<()> {
        let name = root.file_name().unwrap_or_default().to_string_lossy().into_owned();
        self.open(root)?;
        self.until("the repository open", |tab| {
            tab.ui.repo == name && tab.ui.head_ref.is_some() && tab.ui.history.iter().any(|row| row.oid == commit) && !tab.loading_status && !tab.loading_page
        })
        .await
    }

    async fn planned(&mut self, root: &Path, commit: &str, script: &str) -> Result<()> {
        self.arrive(root, commit).await?;
        self.plan_again(commit, script).await
    }

    pub(super) async fn reread(&mut self) -> Result<()> {
        self.action(Action::Refresh)?;
        self.until("the repository read again", |tab| !tab.loading_status && !tab.loading_page && !tab.ui.loading_diff()).await
    }

    pub(super) async fn plan_again(&mut self, commit: &str, script: &str) -> Result<()> {
        let (commit, script) = (commit.to_owned(), script.to_owned());
        self.tab.update(self.cx, |tab, _, cx| rehearsal::pose(tab, commit, script, cx))?;
        self.until("the proposed split shown", |tab| split::showing(&tab.ui) && previewed(tab)).await
    }

    fn row(&mut self, wanted: &str) -> Result<usize> {
        let rows = self.tab.read_with(self.cx, |tab, _| rows(tab))?;
        rows.iter().position(|row| row == wanted).ok_or_else(|| format!("No row reads {wanted:?} in {rows:?}").into())
    }

    async fn highlight(&mut self, wanted: &str) -> Result<()> {
        let row = self.row(wanted)?;
        self.action(act(split::Action::Highlight(row)))?;
        self.until("the preview of the selected row", previewed).await
    }

    fn expect_rows(&mut self, wanted: &[&str]) -> Result<()> {
        let rows = self.tab.read_with(self.cx, |tab, _| rows(tab))?;
        if rows != wanted {
            return Err(format!("The plan lists {rows:?}, not {wanted:?}").into());
        }
        Ok(())
    }

    fn expect_diff(&mut self, there: &[&str], absent: &[&str]) -> Result<()> {
        let wrong = self.tab.read_with(self.cx, |tab, _| {
            let missing = there.iter().find(|line| !tab.ui.diff.has(line)).map(|line| format!("lacks {line}"));
            missing.or_else(|| absent.iter().find(|line| tab.ui.diff.has(line)).map(|line| format!("still holds {line}")))
        })?;
        wrong.map_or(Ok(()), |wrong| Err(format!("The preview {wrong}").into()))
    }

    pub(super) fn refused(&mut self) -> Result<Option<String>> {
        Ok(self.tab.read_with(self.cx, |tab, _| split::refusal(&tab.ui))?)
    }

    pub(super) fn offered(&mut self, id: &str) -> Result<Availability> {
        let command = commands::find(id).ok_or_else(|| format!("No command {id}"))?;
        Ok(self.tab.read_with(self.cx, |tab, cx| (command.when)(&tab.ui, &Target::Repo, cx))?)
    }

    pub(super) async fn finished(&mut self, title: &str) -> Result<()> {
        self.until("the split made and the view closed", |tab| !tab.ui.split.open() && !tab.ui.busy()).await?;
        self.noticed(title).await?;
        Ok(())
    }

    async fn review_a_plan(&mut self, dir: &Path) -> Result<()> {
        self.start("SPL01");
        let (root, commit) = self.trail(dir, "Split-trail")?;
        self.arrive(&root, &commit).await?;
        self.focus_desk()?;
        self.key("left")?;
        self.until("the keyboard in the sidebar", |tab| tab.ui.navigate.zone(&tab.ui) == Zone::Sidebar).await?;
        self.plan_again(&commit, PLAN).await?;
        let (heading, summary, panel) = self.tab.read_with(self.cx, |tab, _| {
            let editor = editor(tab);
            (
                editor.map(Editor::heading).unwrap_or_default(),
                editor.map(Editor::summary).unwrap_or_default(),
                tab.ui.shown().panel,
            )
        })?;
        if (heading.as_str(), summary.as_str(), panel) != ("Split “Rework the trail”", "3 commits from 5 changes in 3 files", false) {
            return Err(format!("The view is headed {heading:?}, {summary:?}, with the panel shown: {panel}").into());
        }
        self.expect_rows(&["1 Rename the notes", "- field.txt 1/1", "2 Open the gates", "3 Add the map"])?;
        self.key("down")?;
        self.key("j")?;
        self.until("the second commit", previewed).await?;
        self.expect_rows(&["1 Rename the notes", "2 Open the gates", "- gates.txt 2/3", "3 Add the map"])?;
        self.expect_diff(&["+gate 4 is open", "+gate 30 is open"], &["+gate 55 is on the map", "+north"])?;
        self.highlight("3 Add the map").await?;
        self.expect_diff(&["+gate 55 is on the map", "+north"], &["+gate 4 is open"])?;
        self.highlight("- gates.txt 1/3").await?;
        self.expect_diff(&["+gate 55 is on the map"], &["+north"])?;
        self.key("right")?;
        self.expect_rows(&["1 Rename the notes", "2 Open the gates", "3 Add the map", "- gates.txt 1/3", "-- 55 gate 55 is on the map", "- map.txt 1/1"])?;
        let facts = self.tab.read_with(self.cx, |tab, _| split::facts(&tab.ui))?;
        if facts.first().map(|(text, _)| text.as_str()) != Some("1 later commit will be rewritten.") {
            return Err(format!("The footer tells {facts:?}").into());
        }
        let added = self.tab.read_with(self.cx, |tab, _| editor(tab).map(|editor| (editor.added_lines(0), editor.added_lines(2))))?;
        if added != Some((Vec::new(), vec!["Fixes #7".to_owned()])) {
            return Err(format!("FastKraken says it adds {added:?}").into());
        }
        self.pass();
        Ok(())
    }

    async fn edit_and_split(&mut self, dir: &Path) -> Result<()> {
        self.start("SPL02");
        self.highlight("2 Open the gates").await?;
        self.expect_diff(&["+gate 4 is open", "+gate 30 is open"], &[])?;
        let (gate, map) = (self.row("-- 30 gate 30 is open")?, self.row("3 Add the map")?);
        self.action(act(split::Action::Drop { row: gate, onto: map }))?;
        if self.tab.read_with(self.cx, |tab, _| previewed(tab) || !split::updating(&tab.ui))? {
            return Err("The diff of the older plan passes for the current one".into());
        }
        self.until("the preview without the moved change", previewed).await?;
        self.expect_diff(&["+gate 4 is open"], &["+gate 30 is open"])?;
        self.key("cmd-z")?;
        self.until("the preview with the change back", previewed).await?;
        self.expect_diff(&["+gate 4 is open", "+gate 30 is open"], &[])?;
        self.key("enter")?;
        self.asked_about("Edit commit message").await?;
        self.answer_split("Open two gates", "Both were shut.").await?;
        self.highlight("3 Add the map").await?;
        self.highlight("- gates.txt 1/3").await?;
        self.key("m")?;
        let choices = self.tab.read_with(self.cx, |tab, cx| {
            tab.ui.menu.as_ref().map(|menu| commands::entries_of(&tab.ui, menu, cx).into_iter().map(|entry| (entry.title, entry.disabled.is_none())).collect::<Vec<_>>())
        })?;
        let wanted = [("1  Rename the notes", true), ("2  Open two gates", true), ("3  Add the map", false), ("New commit", true), ("Not placed", true)];
        if choices.as_deref().unwrap_or_default().iter().map(|(title, on)| (title.as_str(), *on)).ne(wanted) {
            return Err(format!("The menu for moving offers {choices:?}").into());
        }
        let at = self.tab.read_with(self.cx, |tab, _| match tab.ui.menu {
            Some(view::Menu::Split { at, .. }) => Some((f32::from(at.x), f32::from(at.y))),
            _ => None,
        })?;
        if at.is_none_or(|(x, y)| x < 100. || y < 200.) {
            return Err(format!("The menu for moving opened at {at:?}, away from the selected row").into());
        }
        self.key("escape")?;
        self.action(act(split::Action::Move(To::New)))?;
        self.until("the new commit", previewed).await?;
        if self.refused()?.as_deref() != Some("Commit 4 has no summary.") {
            return Err(format!("With a commit unnamed, splitting is held by {:?}", self.refused()?).into());
        }
        self.key("e")?;
        self.asked_about("Edit commit message").await?;
        self.answer_split("Mark a gate on the map", "").await?;
        self.key("alt-up")?;
        self.until("the commit moved up", previewed).await?;
        let named = self.tab.read_with(self.cx, |tab, _| summaries(tab))?;
        if named != ["Rename the notes", "Open two gates", "Mark a gate on the map", "Add the map"] {
            return Err(format!("After the edits the plan is {named:?}").into());
        }
        self.key("s")?;
        self.until("the two commits joined", |tab| previewed(tab) && summaries(tab).len() == 3).await?;
        self.expect_diff(&["+gate 4 is open", "+gate 55 is on the map"], &["+north"])?;
        self.key("cmd-z")?;
        self.until("the joined commits apart again", |tab| previewed(tab) && summaries(tab).len() == 4).await?;
        self.key("cmd-shift-z")?;
        self.until("the two commits joined again", |tab| previewed(tab) && summaries(tab).len() == 3).await?;
        self.key("cmd-z")?;
        self.until("the joined commits apart once more", |tab| previewed(tab) && summaries(tab).len() == 4).await?;
        git_is(&dir.join("Split-trail"), &["rev-list", "--count", "HEAD"], "4\n")?;
        self.pass();

        self.start("SPL03");
        let root = dir.join("Split-trail");
        let tree = git(&root, &["rev-parse", "HEAD^{tree}"])?;
        self.key(RETURN)?;
        self.finished("Split one commit into 4").await?;
        git_is(
            &root,
            &["log", "--reverse", "--format=%s"],
            "Start the trail\nWrite the notes\nRename the notes\nOpen two gates\nMark a gate on the map\nAdd the map\nLight a fire\n",
        )?;
        git_is(&root, &["log", "-1", "--format=%b", "HEAD~1"], "Fixes #7\n\n")?;
        git_is(&root, &["rev-parse", "HEAD^{tree}"], &tree)?;
        git_is(&root, &["status", "--porcelain=v1"], "")?;
        let last = oid(&root, "HEAD~1")?;
        self.until("the last commit of the series selected", |tab| {
            tab.ui.selection == Some(Selection::Commit(last.clone()))
                && tab.ui.history.iter().any(|row| row.oid == last)
                && view::centre(&tab.ui) == view::Centre::History
        })
        .await?;
        self.pass();
        Ok(())
    }

    async fn answer_split(&mut self, summary: &str, body: &str) -> Result<()> {
        let (first, second) = (summary.to_owned(), body.to_owned());
        self.tab.update(self.cx, move |tab, _, cx| {
            for (field, text) in [(tab.ui.prompt.field().cloned(), first), (tab.ui.prompt.second().cloned(), second)] {
                if let Some(field) = field {
                    field.update(cx, |field, cx| field.set_text(&text, cx));
                }
            }
        })?;
        self.action(Action::Prompt(prompt::Action::Confirm))?;
        let summary = summary.to_owned();
        self.until("the message kept", |tab| !tab.ui.prompt.open() && editor(tab).and_then(Editor::part).is_some_and(|part| part.summary == summary))
            .await
    }

    async fn undo_and_redo_the_split(&mut self) -> Result<()> {
        self.start("SPL04");
        let root = PathBuf::from(self.tab.read_with(self.cx, |tab, _| tab.ui.root.clone())?);
        let after = oid(&root, "HEAD")?;
        self.focus_desk()?;
        self.key("cmd-z")?;
        self.until("the split undone", |tab| !tab.ui.busy() && tab.ui.head.as_deref().is_some_and(|head| head != after)).await?;
        if series(&root)? != "Start the trail\nWrite the notes\nRework the trail\nLight a fire\n" {
            return Err(format!("Undoing the split left {:?}", series(&root)?).into());
        }
        git_is(&root, &["status", "--porcelain=v1"], "")?;
        self.key("cmd-shift-z")?;
        self.until("the split made again", |tab| !tab.ui.busy() && tab.ui.head.as_deref() == Some(after.as_str())).await?;
        git_is(&root, &["status", "--porcelain=v1"], "")?;
        self.pass();
        Ok(())
    }

    async fn wait_for_a_moved_branch(&mut self, dir: &Path) -> Result<()> {
        self.start("SPL05");
        let (root, commit) = self.trail(dir, "Moved-trail")?;
        self.planned(&root, &commit, PLAN).await?;
        self.highlight("2 Open the gates").await?;
        self.action(act(split::Action::Shift(1)))?;
        let tip = oid(&root, "HEAD")?;
        record(&root, "camp.txt", "camp\nfire\ntent\n", "Pitch a tent")?;
        self.action(Action::Refresh)?;
        self.until("the moved branch noticed", |tab| tab.ui.head.as_deref().is_some_and(|head| head != tip)).await?;
        let reason = "main moved since this split was planned. Plan it again to go on.";
        if self.refused()?.as_deref() != Some(reason) {
            return Err(format!("After main moved, splitting is held by {:?}", self.refused()?).into());
        }
        self.key(RETURN)?;
        if self.tab.read_with(self.cx, |tab, _| tab.ui.split.applying())? {
            return Err("A plan for an older tip was applied".into());
        }
        git(&root, &["switch", "-q", "-c", "side", &tip])?;
        self.action(Action::Refresh)?;
        self.until("the other branch noticed", |tab| tab.ui.branch == "side").await?;
        if self.refused()?.as_deref() != Some("main is no longer checked out. Switch back to it to go on.") {
            return Err(format!("On another branch, splitting is held by {:?}", self.refused()?).into());
        }
        git(&root, &["switch", "-q", "main"])?;
        git(&root, &["reset", "-q", "--hard", &tip])?;
        self.action(Action::Refresh)?;
        self.until("main back at its tip", |tab| tab.ui.branch == "main" && tab.ui.head.as_deref() == Some(tip.as_str())).await?;
        let kept = self.tab.read_with(self.cx, |tab, _| (split::showing(&tab.ui), summaries(tab)))?;
        if self.refused()?.is_some() || kept != (true, ["Rename the notes", "Add the map", "Open the gates"].map(str::to_owned).to_vec()) {
            return Err(format!("With main back, splitting is held by {:?} and the plan is {kept:?}", self.refused()?).into());
        }
        self.action(act(split::Action::Apply))?;
        self.finished("Split one commit into 3").await?;
        self.pass();
        Ok(())
    }

    async fn keep_unsaved_work(&mut self, dir: &Path) -> Result<()> {
        self.start("SPL06");
        let (root, commit) = self.trail(dir, "Busy-trail")?;
        fs::write(root.join("map.txt"), "north\nsouth\neast\n")?;
        git(&root, &["add", "--", "map.txt"])?;
        fs::write(root.join("map.txt"), "north\nsouth\neast\nwest\n")?;
        fs::write(root.join("camp.txt"), "camp\nfire\nunsaved\n")?;
        fs::write(root.join("loose.txt"), "loose\n")?;
        let before = placed(&root)?;
        self.planned(&root, &commit, PLAN).await?;
        self.action(act(split::Action::Apply))?;
        self.finished("Split one commit into 3").await?;
        if placed(&root)? != before {
            return Err(format!("The split changed staged or unsaved work: {:?}", placed(&root)?).into());
        }
        if fs::read_to_string(root.join("map.txt"))? != "north\nsouth\neast\nwest\n"
            || fs::read_to_string(root.join("camp.txt"))? != "camp\nfire\nunsaved\n"
        {
            return Err("The split changed a file on disk".into());
        }
        self.pass();
        Ok(())
    }

    async fn declined(&mut self, way: &str) -> Result<()> {
        let (lines, danger) = self.asked_about("Discard this split?").await?;
        if !danger || lines != ["The plan and your changes to it will be lost. The repository is not affected."] {
            return Err(format!("{way} asks {lines:?}").into());
        }
        self.key("escape")?;
        self.until(&format!("the plan kept after {way}"), |tab| !tab.ui.prompt.open() && split::showing(&tab.ui) && summaries(tab).len() == 3).await
    }

    async fn ask_before_discarding(&mut self, dir: &Path) -> Result<()> {
        self.start("SPL07");
        let (root, commit) = self.trail(dir, "Leaving-trail")?;
        let other = init(dir, "Other-trail")?;
        record(&other, "other.txt", "other\n", "Start the other trail")?;
        self.arrive(&root, &commit).await?;
        let start = Selection::Commit(oid(&root, "HEAD~3")?);
        self.action(Action::Select(start.clone()))?;
        self.until("the first commit selected", |tab| tab.ui.selection.as_ref() == Some(&start) && !tab.ui.loading_diff()).await?;
        self.plan_again(&commit, PLAN).await?;
        self.focus_desk()?;
        self.action(act(split::Action::Cancel))?;
        self.declined("Cancel").await?;
        self.key("escape")?;
        self.declined("Escape").await?;
        self.key("cmd-w")?;
        self.declined("Command-W").await?;
        self.action(Action::Tabs(tabs::Action::Close(Some(0))))?;
        self.declined("closing the tab").await?;
        self.open(&other)?;
        self.declined("opening another repository").await?;
        self.open(&dir.join("Nowhere"))?;
        self.until("the missing folder told and the plan kept", |tab| {
            tab.ui.notices.newest().is_some_and(|notice| notice.title == "Nowhere no longer exists")
                && split::showing(&tab.ui)
                && !tab.ui.prompt.open()
        })
        .await?;
        git_is(&root, &["rev-list", "--count", "HEAD"], "4\n")?;

        self.reread().await?;
        let held = self.tab.read_with(self.cx, |tab, _| editor(tab).map(|editor| (editor.source().clone(), editor.plan().clone())))?;
        self.key("escape")?;
        self.asked_about("Discard this split?").await?;
        self.key(RETURN)?;
        self.until("the commit selected before the split", |tab| {
            !tab.ui.split.open() && tab.ui.selection.as_ref() == Some(&start) && !tab.ui.loading_diff()
        })
        .await?;
        git_is(&root, &["rev-list", "--count", "HEAD"], "4\n")?;

        let (source, plan) = held.ok_or("No plan was open")?;
        let beyond = other.clone();
        self.tab.update(self.cx, |tab, _, cx| {
            tab.open(beyond, cx);
            split::show(tab, source, plan, Mended::default(), cx);
        })?;
        self.declined("a plan shown while a repository opens").await?;
        if self.tab.read_with(self.cx, |tab, _| tab.ui.repo.clone())? != "Leaving-trail" {
            return Err("The repository changed under a plan that was kept".into());
        }
        self.key("escape")?;
        self.asked_about("Discard this split?").await?;
        self.key(RETURN)?;
        self.until("the view closed", |tab| !tab.ui.split.open() && !tab.ui.loading_diff()).await?;

        self.plan_again(&commit, PLAN).await?;
        let beside = other.clone();
        self.cx.update(|cx| tabs::open_elsewhere(beside, |_, _| {}, cx));
        self.until("the other repository in a tab of its own", |tab| tab.ui.repo == "Other-trail").await?;
        self.action(Action::Tabs(tabs::Action::CloseOthers(None)))?;
        self.during("the tab with the split kept", |tab| {
            tab.ui.notices.newest().is_some_and(|notice| notice.title == "1 tab is in the middle of a split, so it stayed open")
        })
        .await?;
        self.action(Action::Tabs(tabs::Action::Close(Some(0))))?;
        self.declined("closing the tab from another one").await?;
        self.action(Action::Tabs(tabs::Action::Close(None)))?;
        self.asked_about("Discard this split?").await?;
        self.key(RETURN)?;
        self.until("only the other repository left", |tab| tab.ui.repo == "Other-trail").await?;

        self.open(&root)?;
        self.until("the first repository again", |tab| tab.ui.repo == "Leaving-trail" && tab.ui.head_ref.is_some() && !tab.loading_status && !tab.loading_page)
            .await?;
        self.plan_again(&commit, PLAN).await?;
        self.open(&other)?;
        self.asked_about("Discard this split?").await?;
        self.key(RETURN)?;
        self.until("the other repository open", |tab| tab.ui.repo == "Other-trail" && !tab.ui.split.open()).await?;
        self.pass();
        Ok(())
    }

    async fn move_tied_changes(&mut self, dir: &Path) -> Result<()> {
        self.start("SPL08");
        let root = init(dir, "Tied-trail")?;
        record(&root, "den", "a plain file\n", "Dig a den")?;
        fs::remove_file(root.join("den"))?;
        fs::create_dir(root.join("den"))?;
        fs::write(root.join("den/fox.txt"), "fox\n")?;
        fs::write(root.join("map.txt"), "north\n")?;
        git(&root, &["add", "--all"])?;
        git(&root, &["commit", "-qm", "Let the fox in"])?;
        let commit = oid(&root, "HEAD")?;
        let script = r#"[{"summary": "Make room", "units": ["den", "den/fox.txt"]}, {"summary": "Add the map", "units": ["map.txt"]}]"#;
        self.planned(&root, &commit, script).await?;
        self.highlight("- den 1/1").await?;
        self.action(act(split::Action::Move(To::Part(1))))?;
        self.until("both files moved", previewed).await?;
        let (note, units) = self.tab.read_with(self.cx, |tab, _| {
            let editor = editor(tab);
            (
                editor.and_then(Editor::note).map(str::to_owned),
                editor.map(|editor| editor.plan().parts.iter().map(|part| part.units.len()).collect::<Vec<_>>()),
            )
        })?;
        let told = "1 tied change moved too, because the files only fit together that way.";
        if note.as_deref() != Some(told) || units != Some(vec![0, 3]) {
            return Err(format!("Moving a tied file left {units:?} and said {note:?}").into());
        }
        if self.refused()?.as_deref() != Some("Commit 1 holds no changes. Move a change into it or remove it.") {
            return Err(format!("With a commit empty, splitting is held by {:?}", self.refused()?).into());
        }
        self.pass();
        Ok(())
    }

    async fn hold_until_everything_is_placed(&mut self, dir: &Path) -> Result<()> {
        self.start("SPL09");
        self.action(act(split::Action::Cancel))?;
        self.asked_about("Discard this split?").await?;
        self.key(RETURN)?;
        self.until("the view closed", |tab| !tab.ui.split.open()).await?;
        let (root, commit) = self.trail(dir, "Loose-trail")?;
        let script = r#"[{"summary": "Rename the notes", "units": ["field.txt"]}, {"summary": "Open the gates", "units": ["gates.txt#1", "gates.txt#2"]}]"#;
        self.planned(&root, &commit, script).await?;
        self.expect_rows(&["Not placed", "- gates.txt 1/3", "- map.txt 1/1", "1 Rename the notes", "2 Open the gates"])?;
        self.expect_diff(&["+gate 55 is on the map", "+north"], &["+gate 4 is open"])?;
        let held = self.refused()?;
        if held.as_deref() != Some("2 changes are not placed yet. Move them into a commit first.") || !matches!(self.offered("split-commit.apply")?, Availability::Disabled(_)) {
            return Err(format!("With changes left over, splitting is held by {held:?}").into());
        }
        self.focus_desk()?;
        self.key(RETURN)?;
        git_is(&root, &["rev-list", "--count", "HEAD"], "4\n")?;
        let (gate, second) = (self.row("- gates.txt 1/3")?, self.row("2 Open the gates")?);
        self.action(act(split::Action::Drop { row: gate, onto: second }))?;
        self.until("the gate placed", previewed).await?;
        self.highlight("- map.txt 1/1").await?;
        self.action(act(split::Action::Pop { what: Pop::Move, row: None, at: None }))?;
        self.key("down")?;
        self.key("enter")?;
        self.until("everything placed", |tab| previewed(tab) && editor(tab).is_some_and(|editor| editor.plan().unplaced.is_empty())).await?;
        if let Some(reason) = self.refused()? {
            return Err(format!("With everything placed, splitting is held by {reason:?}").into());
        }
        self.action(act(split::Action::Apply))?;
        self.finished("Split one commit into 2").await?;
        git_is(&root, &["show", "--name-only", "--no-renames", "--format=", "HEAD~2"], "field.txt\nmap.txt\nnotes.txt\n")?;
        self.pass();
        Ok(())
    }

    async fn leave_the_rest_alone(&mut self, dir: &Path) -> Result<()> {
        self.start("SPL10");
        let (root, commit) = self.trail(dir, "Guarded-trail")?;
        git(&root, &["switch", "-q", "-c", "rain", "HEAD~1"])?;
        record(&root, "camp.txt", "camp\nrain\n", "Feel the rain")?;
        git(&root, &["switch", "-q", "main"])?;
        self.planned(&root, &commit, PLAN).await?;
        self.highlight("3 Add the map").await?;
        let head = oid(&root, "HEAD")?;
        let targets = self.tab.read_with(self.cx, |tab, _| commands::targets(&tab.ui))?;
        if targets != [Target::Repo] {
            return Err(format!("Commands would act on {targets:?} behind the split").into());
        }
        let (rev, path) = (compare::Rev::Commit(head.clone()), PathBuf::from("camp.txt"));
        for action in [
            Action::Select(Selection::Commit(head.clone())),
            Action::ViewChanges,
            Action::FocusSummary,
            Action::Search(crate::search::Action::Open),
            Action::TogglePanel,
            Action::Compare(compare::Action::Show {
                from: compare::Rev::Commit(commit.clone()),
                to: rev.clone(),
                since_fork: false,
                names: None,
            }),
            Action::Reveal(crate::reveal::Action::Commit(head.clone())),
            Action::Blame(crate::blame::Action::OpenHere),
            Action::Browse(crate::browse::Action::Open(rev)),
            Action::FileHistory(crate::file_history::Action::OpenHere),
            Action::Reader(crate::reader::Action::Compare(None)),
            Action::RebaseEditor(crate::rebase_editor::Action::Open { branch: None, onto: crate::merge::Source::Commit(commit.clone()) }),
            Action::Merge(crate::merge::Action::Open(path)),
        ] {
            self.tab.update(self.cx, |tab, _, _| tab.ui.notices = Default::default())?;
            let told = format!("{action:?}");
            self.action(action)?;
            let kept = self.tab.read_with(self.cx, |tab, _| {
                split::showing(&tab.ui) && split::shows_diff(&tab.ui) && tab.ui.selection.is_none() && !tab.ui.shown().panel
            })?;
            if !kept || self.said()?.is_none_or(|said| said.1 != "Finish or cancel the split first") {
                return Err(format!("{told} reached behind the split and said {:?}", self.said()?).into());
            }
        }
        let reader = self.tab.read_with(self.cx, |tab, _| crate::reader::refusal(&tab.ui))?;
        if reader.as_deref() != Some("Finish or cancel the split first") {
            return Err(format!("Reader is held back by {reader:?}").into());
        }
        let hidden = Selection::Commit(head.clone());
        self.tab.update(self.cx, |tab, _, cx| tab.load_selected_patch(hidden, None, cx))?;
        self.until("the preview left in place", previewed).await?;
        self.expect_diff(&["+gate 55 is on the map", "+north"], &["+fire"])?;
        if git(&root, &["merge", "-q", "rain"]).is_ok() {
            return Err("The merge was expected to stop at a conflict".into());
        }
        self.reread().await?;
        self.until("the merge noticed", |tab| tab.ui.operation.kind() == Some(crate::operation::Kind::Merge)).await?;
        let held = self.refused()?;
        if held.as_deref() != Some("A merge is in progress. Abort it, or cancel the split to finish it.") {
            return Err(format!("During a merge, splitting is held by {held:?}").into());
        }
        self.action(Action::Merge(crate::merge::Action::Open(PathBuf::from("camp.txt"))))?;
        if self.tab.read_with(self.cx, |tab, _| tab.ui.merge.editing().is_some() || !split::showing(&tab.ui))? {
            return Err("The conflict opened behind the split".into());
        }
        git(&root, &["merge", "--abort"])?;
        self.reread().await?;
        self.until("the merge gone", |tab| tab.ui.operation.kind().is_none()).await?;
        if let Some(reason) = self.refused()? {
            return Err(format!("With the merge gone, splitting is held by {reason:?}").into());
        }
        fs::write(root.join("camp.txt"), "camp\nfire\nchanged\n")?;
        self.action(Action::Refresh)?;
        self.until("the changed file noticed", |tab| tab.ui.files.len() == 1).await?;
        self.expect_diff(&["+gate 55 is on the map", "+north"], &["+changed"])?;
        self.action(Action::DiffOptions(diff_options::Action::Set(Choice::WholeFile, true)))?;
        self.until("whole files in the preview", |tab| previewed(tab) && tab.ui.diff.has(" gate 20 is shut")).await?;
        self.action(Action::DiffOptions(diff_options::Action::Set(Choice::WholeFile, false)))?;
        self.until("only the changes again", |tab| previewed(tab) && !tab.ui.diff.has(" gate 20 is shut")).await?;
        for (choice, on) in [(Choice::IgnoreWhitespace, true), (Choice::Wrap, true), (Choice::Wrap, false), (Choice::IgnoreWhitespace, false)] {
            self.action(Action::DiffOptions(diff_options::Action::Set(choice, on)))?;
            self.until("the preview shown another way", previewed).await?;
            self.expect_diff(&["+gate 55 is on the map", "+north"], &["+gate 4 is open"])?;
        }
        for _ in 0..2 {
            self.action(Action::Syntax(crate::syntax::Action::Toggle))?;
            self.until("the preview coloured another way", previewed).await?;
            self.expect_diff(&["+gate 55 is on the map", "+north"], &["+gate 4 is open"])?;
        }
        self.action(Action::Find(find::Action::Front))?;
        self.until("the find bar over the preview", |tab| find::shown(&tab.ui) == Some(find::Surface::Diff)).await?;
        self.key("escape")?;
        self.until("the find bar closed and the plan kept", |tab| find::shown(&tab.ui).is_none() && split::showing(&tab.ui) && !tab.ui.prompt.open())
            .await?;
        self.pass();
        Ok(())
    }

    async fn keep_the_plan_after_a_failure(&mut self, _: &Path) -> Result<()> {
        self.start("SPL11");
        let root = PathBuf::from(self.tab.read_with(self.cx, |tab, _| tab.ui.root.clone())?);
        let before = series(&root)?;
        let lock = root.join(".git/refs/heads/main.lock");
        fs::write(&lock, "")?;
        self.action(act(split::Action::Apply))?;
        self.until("the failure told", |tab| !tab.ui.busy() && tab.ui.notices.newest().is_some_and(|notice| notice.tone == crate::view::Tone::Error))
            .await?;
        let kept = self.tab.read_with(self.cx, |tab, _| split::showing(&tab.ui) && !tab.ui.split.applying() && summaries(tab).len() == 3)?;
        if !kept || series(&root)? != before {
            return Err("A failed split did not leave the plan and the branch as they were".into());
        }
        fs::remove_file(&lock)?;
        self.action(act(split::Action::Apply))?;
        self.finished("Split one commit into 3").await?;
        self.pass();
        Ok(())
    }
}
