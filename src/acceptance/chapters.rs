use super::{
    reader::{kept, lines, same},
    *,
};
use crate::{
    diff_select, notice,
    reader::{Action as Read, At, Base, Choice, Mode, Scope, View, atlas::{Atlas, Edit, FEATURE}},
    tabs,
};

const NORTH: &str = "survey/north.txt";
const NOTES: &str = "docs/survey.md";
const BRANCH: &str = "survey/north";

fn heights(edits: &[(u32, &str)]) -> String {
    let named = |row: u32| edits.iter().find(|(at, _)| *at == row).map_or("as surveyed", |(_, said)| said);
    (1..=300).map(|row| format!("height {row}: {}\n", named(row))).collect()
}

fn letter() -> String {
    let legs: Vec<String> = (1..=50).map(|leg| format!("Leg {leg} of the survey went along the ridge,\nand every height on it was taken twice.")).collect();
    let steps = "    start   412 m\n    cairn   455 m\n\tspring  388 m";
    format!("{}\n\n\nThe heights **as written down** in [the book](gone.md):\n\n{steps}\n\n{}", legs[..5].join("\n\n"), legs[5..].join("\n\n"))
}

fn body(atlas: &Atlas, oid: &str) -> Result<String> {
    Ok(atlas.git(&["log", "-1", "--format=%b", oid])?.trim_end().to_owned())
}

fn first_change(atlas: &Atlas, oid: &str, path: &str) -> Result<u32> {
    let patch = lines(atlas, &["diff", "--unified=0", &format!("{oid}^"), oid, "--", path])?;
    let line = patch.iter().find_map(|line| line.strip_prefix("@@ ")?.split('+').nth(1)?.split([',', ' ']).next()?.parse().ok());
    line.ok_or_else(|| format!("{oid} does not change {path}").into())
}

struct Survey {
    base: String,
    long: String,
    edited: String,
    many: String,
}

impl Replay<'_> {
    pub(super) fn chapter(&mut self) -> Result<(String, String)> {
        let found = self.tab.read_with(self.cx, |tab, _| Some((tab.ui.reader.chapter()?.clone(), tab.ui.reader.numbered()?)))?;
        found.ok_or_else(|| "No chapter is open".into())
    }

    pub(super) fn written_there(&mut self) -> Result<Vec<String>> {
        Ok(self.tab.read_with(self.cx, |tab, _| {
            (0..crate::reader::units(&tab.ui)).filter_map(|unit| crate::reader::code_at(&tab.ui, unit).map(str::to_owned)).collect()
        })?)
    }

    pub(super) fn says(&mut self, text: &str) -> Result<()> {
        let told = self.written_there()?;
        if !told.iter().any(|said| said.contains(text)) {
            return Err(format!("The chapter does not say {text:?}: {told:?}").into());
        }
        Ok(())
    }

    fn back_to(&mut self) -> Result<(Option<&'static str>, usize)> {
        Ok(self.tab.read_with(self.cx, |tab, _| (tab.ui.reader.back_to(), tab.ui.reader.steps_back()))?)
    }

    pub(super) async fn chapters(&mut self, what: &str) -> Result<()> {
        self.read_action(Read::Read(Mode::Chapters))?;
        self.landed(what).await?;
        same(&format!("The way {what} is read"), &self.tab.read_with(self.cx, |tab, _| tab.ui.reader.mode())?, &Some(Mode::Chapters))
    }

    pub(super) async fn files(&mut self, what: &str) -> Result<()> {
        self.read_action(Read::Read(Mode::Files))?;
        self.landed(what).await
    }

    pub(super) async fn chapter_as_git_has_it(&mut self, atlas: &Atlas, oid: &str) -> Result<()> {
        same("The chapter open", &self.chapter()?.0, &oid.to_owned())?;
        let whole = atlas.git(&["log", "-1", "--format=%B", oid])?.trim_end().to_owned();
        same("The whole message of a chapter", &self.copied_by("the message of a chapter", "shift-cmd-c").await?, &whole)?;
        let (heading, rest) = whole.split_once('\n').unwrap_or((&whole, ""));
        for paragraph in std::iter::once(heading).chain(rest.split("\n\n")).map(|text| text.trim_start_matches('\n')).filter(|text| !text.is_empty()) {
            self.says(paragraph)?;
        }
        let listed = lines(atlas, &["show", "-m", "--first-parent", "--format=", "--name-only", oid])?;
        let told = self.written_there()?;
        for path in &listed {
            if !told.iter().any(|said| said == path || said.starts_with(&format!("{path} · "))) {
                return Err(format!("The chapter of {oid} does not list {path:?}").into());
            }
        }
        let counted = match listed.len() {
            0 => "This commit changes no files".to_owned(),
            1 => "1 file changed".to_owned(),
            count => format!("{count} files changed"),
        };
        self.says(&counted)
    }

    async fn follow_source(&mut self, path: &str, view: View) -> Result<()> {
        let to = self.tab.read_with(self.cx, |tab, _| tab.ui.reader.source(Path::new(path), view))?;
        self.read_action(Read::Follow(to.ok_or_else(|| format!("The chapter has no link to {path}"))?))?;
        self.landed("the file a chapter leads to").await
    }

    fn survey(atlas: &Atlas) -> Result<Survey> {
        let notes = "# Survey\n\nThe heights are in [the list](../survey/north.txt), and the rest in [the guide](guide.md).\n";
        let base = atlas.commit(76, &[&atlas.lines], &[Edit::write(NORTH, heights(&[])), Edit::write("docs/draft.md", "Only a draft.\n")], "List the heights")?;
        let edits = [Edit::write(NORTH, heights(&[(40, "a hut")])), Edit::write(NOTES, notes)];
        let long = atlas.commit(77, &[&base], &edits, &format!("Walk the north ridge\n\n{}", letter()))?;
        let edits = [Edit::write(NORTH, heights(&[(40, "a hut"), (120, "a cairn"), (250, "a spring")])), Edit::remove("docs/draft.md")];
        let edited = atlas.commit(78, &[&long], &edits, "Mark the cairn and the spring\n\nBoth are on the path.")?;
        let files: Vec<Edit> = (1..=6).map(|sheet| Edit::write(format!("sheets/{sheet}.txt"), format!("Sheet {sheet}\n"))).collect();
        let many = atlas.commit(79, &[&edited], &files, "Add the sheets")?;
        atlas.branch(BRANCH, &many)?;
        Ok(Survey { base, long, edited, many })
    }

    async fn open_survey(&mut self, survey: &Survey, what: &str) -> Result<()> {
        self.read_action(Read::Open(Scope::Branch { branch: BRANCH.into(), base: Base::Commit(survey.base.clone()) }))?;
        self.landed(what).await
    }

    pub(super) async fn read_chapters(&mut self, atlas: &Atlas) -> Result<()> {
        let survey = Self::survey(atlas)?;
        self.tip_listed(BRANCH, &survey.many).await?;
        let before = kept(atlas)?;
        let (mark, pages) = (crate::activity::newest(), crate::handoff::opened().len());
        self.open_survey(&survey, "the survey").await?;
        same("How a branch opens", &self.tab.read_with(self.cx, |tab, _| tab.ui.reader.mode())?, &Some(Mode::Files))?;
        self.key("b")?;
        self.landed("the first chapter").await?;
        same("The first chapter", &self.chapter()?, &(survey.long.clone(), "Chapter 1 of 3".to_owned()))?;
        self.chapter_as_git_has_it(atlas, &survey.long).await?;
        self.copy_from_a_message(atlas, &survey).await?;
        self.turn_the_pages(atlas, &survey).await?;
        self.follow_sources(atlas, &survey).await?;
        self.change_how_it_is_read(&survey).await?;
        self.nothing_sent_since(mark, pages)?;
        same("The repository after reading chapters", &kept(atlas)?, &before)?;
        self.read_closed().await
    }

    async fn copy_from_a_message(&mut self, atlas: &Atlas, survey: &Survey) -> Result<()> {
        let text = body(atlas, &survey.long)?;
        let (from, to) = (self.unit("Leg 1 of")?, self.unit("Leg 2 of")?);
        self.key("home")?;
        self.landed("the start of the message").await?;
        let (start, end) = (self.point(from, 4)?, self.point(to, 5)?);
        self.press_prose(start, 1)?;
        self.drag(end)?;
        self.action(Action::Text(diff_select::Action::Release))?;
        let until = text.find("Leg 2 of").ok_or("The fixture has no second leg")? + 5;
        same("Words dragged over in two paragraphs", &self.copied_by("words of two paragraphs", "cmd-c").await?, &text[4..until].to_owned())?;
        self.key("cmd-a")?;
        same("All of a message chosen", &self.copied_by("all of a message", "cmd-c").await?, &text)?;

        let (from, to) = (self.unit("as written down")?, self.unit("cairn   455 m")?);
        self.tab.update(self.cx, |tab, _, _| crate::reader::reveal(&mut tab.ui, to, 0..4))?;
        self.landed("the heights in the message").await?;
        let (start, end) = (self.point(from, 0)?, self.point(to, 10)?);
        self.press_prose(start, 1)?;
        self.drag(end)?;
        self.action(Action::Text(diff_select::Action::Release))?;
        let at = |words: &str| text.find(words).ok_or_else(|| format!("The fixture has no {words:?}"));
        let wanted = &text[at("The heights **")?..at("    start")? + 10];
        same("An indented example dragged over", &self.copied_by("an indented example", "cmd-c").await?, &wanted.to_owned())?;
        self.key("escape")?;
        self.until("the selection cleared in a chapter", |tab| diff_select::current(&tab.ui).is_none() && tab.ui.reader.open()).await
    }

    async fn turn_the_pages(&mut self, atlas: &Atlas, survey: &Survey) -> Result<()> {
        self.key("alt-right")?;
        self.landed("the second chapter").await?;
        same("The second chapter", &self.chapter()?, &(survey.edited.clone(), "Chapter 2 of 3".to_owned()))?;
        self.chapter_as_git_has_it(atlas, &survey.edited).await?;
        self.read_action(Read::ToggleContents)?;
        self.until("the contents", |tab| tab.ui.reader.listed()).await?;
        self.key("down")?;
        self.landed("the chapter below in the contents").await?;
        same("The last chapter", &self.chapter()?, &(survey.many.clone(), "Chapter 3 of 3".to_owned()))?;
        self.key("enter")?;
        self.until("the contents put away", |tab| !tab.ui.reader.listed() && tab.ui.reader.open()).await?;
        self.chapter_as_git_has_it(atlas, &survey.many).await?;
        let sheet = |sheet: u32| PathBuf::from(format!("sheets/{sheet}.txt"));
        let shown = |replay: &mut Self| replay.tab.read_with(replay.cx, |tab, _| tab.ui.reader.unfolded_files());
        same("The files whose changes are shown", &shown(self)?, &[1, 2, 3].map(sheet).to_vec())?;
        self.read_action(Read::Follow(crate::reader::To::Fold(4)))?;
        self.until("another file's changes", |tab| {
            (0..crate::reader::units(&tab.ui)).any(|unit| crate::reader::code_at(&tab.ui, unit) == Some("Sheet 5"))
        })
        .await?;
        self.read_action(Read::Follow(crate::reader::To::Fold(0)))?;
        self.landed("the first file folded").await?;
        same("The files after folding one", &shown(self)?, &[2, 3, 5].map(sheet).to_vec())?;
        self.key("alt-right")?;
        self.landed("the last chapter still").await?;
        same("The chapter after the last", &self.chapter()?.0, &survey.many)?;
        for oid in [&survey.edited, &survey.long] {
            self.key("alt-left")?;
            self.landed("the chapter before").await?;
            same("The chapter before", &self.chapter()?.0, oid)?;
        }
        Ok(())
    }

    fn held(&mut self, text: &str) -> Result<(String, f32)> {
        let unit = self.unit(text)?;
        Ok((self.chapter()?.0, f32::from(self.point(unit, 0)?.y)))
    }

    async fn follow_sources(&mut self, atlas: &Atlas, survey: &Survey) -> Result<()> {
        self.key("end")?;
        self.landed("the end of the first chapter").await?;
        self.key("n")?;
        self.landed("a link chosen in the chapter").await?;
        let (before, link) = (self.held("Read the file")?, self.tab.read_with(self.cx, |tab, _| tab.ui.reader.link())?);
        if link.is_none() {
            return Err("N chose no link in the chapter".into());
        }
        self.follow_source(NORTH, View::File).await?;
        let there = |replay: &mut Self| -> Result<(Option<At>, Option<String>, Option<View>)> {
            let at = replay.tab.read_with(replay.cx, |tab, _| tab.ui.reader.at().cloned())?;
            Ok((at, replay.chosen_file()?, replay.view_read()?))
        };
        same("Where the chapter leads", &there(self)?, &(Some(At::Commit(survey.long.clone())), Some(NORTH.to_owned()), Some(View::File)))?;
        same("The file as that commit left it", &self.page_text()?, &atlas.git(&["show", &format!("{}:{NORTH}", survey.long)])?)?;
        same("The line the chapter leads to", &self.line_read()?, &first_change(atlas, &survey.long, NORTH)?)?;
        same("Whether the page says it is not the tip", &self.tab.read_with(self.cx, |tab, _| tab.ui.reader.before_the_tip())?, &true)?;
        same("The way back to the chapter", &self.back_to()?, &(Some("Back to paragraph"), 1))?;
        self.key("escape")?;
        self.landed("the chapter after Escape").await?;
        same("The paragraph after Escape", &self.held("Read the file")?, &before)?;
        same("The link after Escape", &self.tab.read_with(self.cx, |tab, _| tab.ui.reader.link())?, &link)?;

        self.follow_source(NOTES, View::File).await?;
        same("The notes in their preview", &there(self)?.2, &Some(View::Preview))?;
        let preview = self.top()?;
        self.read_action(Read::Follow("../survey/north.txt".into()))?;
        self.landed("a changed file a document leads to").await?;
        same("The way back to the document", &self.back_to()?, &(Some("Back"), 2))?;
        self.read_action(Read::Return)?;
        self.landed("the document again").await?;
        same("The document after Back", &(self.chosen_file()?, self.top()?), &(Some(NOTES.to_owned()), preview))?;
        self.read_action(Read::Follow("guide.md".into()))?;
        self.landed("a file left alone that a document leads to").await?;
        same("The file left alone", &(self.guest()?, self.back_to()?), &(Some("docs/guide.md".into()), (Some("Back"), 2)))?;
        self.read_action(Read::Return)?;
        self.landed("the document once more").await?;
        self.read_action(Read::Return)?;
        self.landed("the chapter after two steps").await?;
        same("The paragraph after two steps", &(self.held("Read the file")?, self.back_to()?), &(before, (None, 0)))?;

        self.key("alt-right")?;
        self.landed("the chapter with two changes to a file").await?;
        self.follow_source(NORTH, View::Diff).await?;
        let first = first_change(atlas, &survey.edited, NORTH)?;
        same("The diff a chapter leads to", &(there(self)?.2, self.line_read()?, self.steps()?.1), &(Some(View::Diff), first, 2))?;
        self.read_action(Read::Return)?;
        self.landed("the chapter after its diff").await?;
        self.follow_source("docs/draft.md", View::File).await?;
        let was = atlas.git(&["show", &format!("{}^:docs/draft.md", survey.edited)])?;
        same("A deleted file as it was", &self.page_text()?, &was)?;
        self.read_action(Read::Return)?;
        self.landed("the chapter after a deleted file").await?;
        same("The chapter after a deleted file", &self.chapter()?.0, &survey.edited)
    }

    async fn numbers_beside_excerpts(&mut self) -> Result<()> {
        let offered = |tab: &Tab| [Choice::Numbers, Choice::Wrap, Choice::Marks, Choice::Whole, Choice::Body].map(|choice| tab.ui.reader.applies(choice));
        same("The choices that apply to a chapter", &self.tab.read_with(self.cx, |tab, _| offered(tab))?, &[true, false, false, false, false])?;
        self.key("end")?;
        self.landed("the excerpts of a chapter").await?;
        let excerpt = self.unit("height 40: a hut")?;
        let left = |replay: &mut Self| -> Result<f32> { Ok(f32::from(replay.point(excerpt, 0)?.x)) };
        let before = left(self)?;
        self.read_action(Read::Set(Choice::Numbers, false))?;
        self.landed("the excerpts without numbers").await?;
        let without = left(self)?;
        if without > before - 10. {
            return Err(format!("An excerpt starts at {before} with numbers and at {without} without them").into());
        }
        self.read_action(Read::Set(Choice::Numbers, true))?;
        self.landed("the excerpts with numbers again").await?;
        same("The excerpt with numbers again", &left(self)?, &before)
    }

    async fn change_how_it_is_read(&mut self, survey: &Survey) -> Result<()> {
        self.key("alt-left")?;
        self.landed("the long chapter").await?;
        let unit = self.unit("Leg 30 of")?;
        self.tab.update(self.cx, |tab, _, _| crate::reader::reveal(&mut tab.ui, unit, 0..4))?;
        self.landed("a paragraph in the middle").await?;
        let before = self.held("Leg 30 of")?;
        self.files("the files").await?;
        same("All changes in Files", &self.tab.read_with(self.cx, |tab, _| tab.ui.reader.at().cloned())?, &Some(At::Together))?;
        self.read_action(Read::File(NORTH.into()))?;
        self.landed("the heights").await?;
        self.read_action(Read::NextChange(true))?;
        self.landed("the second change to the heights").await?;
        let (line, top) = (self.line_read()?, self.top()?);
        self.chapters("the chapters again").await?;
        same("The paragraph after Files", &self.held("Leg 30 of")?, &before)?;
        self.files("the files again").await?;
        same("The place in Files after Chapters", &(self.chosen_file()?, self.line_read()?, self.top()?), &(Some(NORTH.to_owned()), line, top))?;
        self.chapters("the chapters once more").await?;

        self.key("f")?;
        self.until("Focus in a chapter", |tab| tab.ui.reader.quiet()).await?;
        self.landed("the chapter in Focus").await?;
        self.says("Leg 30 of")?;
        self.key("escape")?;
        self.until("Focus left", |tab| !tab.ui.reader.quiet() && tab.ui.reader.open()).await?;
        for step in [2, -2] {
            self.read_action(Read::Size(step))?;
            self.landed("the chapter in another size").await?;
            let seen = self.tab.read_with(self.cx, |tab, _| crate::reader::in_view(&tab.ui, unit, 0))?;
            same("The paragraph still shown in another size", &seen, &true)?;
        }
        self.numbers_beside_excerpts().await?;
        self.look_for("Leg 41").await?;
        let leg = self.unit("Leg 41 of")?;
        same("Words found in a chapter", &self.found()?, &(Some("1 of 1".to_owned()), Some(leg), true))?;
        self.key("escape")?;
        self.until("the find bar closed in a chapter", |tab| crate::find::shown(&tab.ui).is_none() && tab.ui.reader.open()).await?;
        same("The chapter after finding", &self.chapter()?.0, &survey.long)?;
        self.read_action(Read::File(NOTES.into()))?;
        self.landed("a file chosen from a chapter").await?;
        let mode = self.tab.read_with(self.cx, |tab, _| tab.ui.reader.mode())?;
        same("The file chosen from a chapter", &(mode, self.chosen_file()?), &(Some(Mode::Files), Some(NOTES.to_owned())))
    }

    pub(super) async fn chapters_of_every_kind(&mut self, atlas: &Atlas, oids: &[&str]) -> Result<()> {
        for oid in oids {
            self.read_action(Read::Open(Scope::Commit((*oid).to_owned())))?;
            self.landed("one commit").await?;
            self.chapters("one commit as a chapter").await?;
            same("The number of a chapter alone", &self.chapter()?.1, &"Chapter 1 of 1".to_owned())?;
            self.chapter_as_git_has_it(atlas, oid).await?;
        }
        self.read_closed().await
    }

    pub(super) async fn chapter_without_its_files(&mut self, atlas: &Atlas, missing: &str) -> Result<()> {
        self.chapters("the chapters of a branch that lost a tree").await?;
        self.read_action(Read::Commit(atlas.labels.clone()))?;
        self.landed("the chapter that lost its tree").await?;
        let said = atlas.git(&["log", "-1", "--format=%b", &atlas.labels])?;
        self.says(said.split("\n\n").next().unwrap_or_default())?;
        self.says(&format!("Could not list the files of this commit. {} is not in this repository, so it cannot be read.", notice::short(missing)))?;
        self.read_action(Read::NextFile(true))?;
        self.landed("the chapter after it").await?;
        same("The chapter after one that lost its tree", &self.chapter()?, &(atlas.guide.clone(), "Chapter 3 of 3".to_owned()))?;
        self.files("the files of that branch").await
    }

    pub(super) async fn read_chapters_while_the_branch_moves(&mut self, dir: &Path) -> Result<()> {
        let atlas = self.atlas(dir, "chapters", crate::reader::atlas::Remote::Plain).await?;
        let survey = Self::survey(&atlas)?;
        self.tip_listed(BRANCH, &survey.many).await?;
        self.open_survey(&survey, "the survey").await?;
        self.chapters("the survey as chapters").await?;
        let unit = self.unit("Leg 30 of")?;
        self.tab.update(self.cx, |tab, _, _| crate::reader::reveal(&mut tab.ui, unit, 0..4))?;
        self.landed("a paragraph to hold on to").await?;
        let before = self.held("Leg 30 of")?;

        let more = atlas.commit(80, &[&survey.many], &[Edit::write("sheets/7.txt", "Sheet 7\n")], "Add one more sheet")?;
        self.move_survey(&atlas, &more, 4).await?;
        same("The paragraph once the branch moved", &(self.held("Leg 30 of")?, self.chapter()?.1), &(before, "Chapter 1 of 4".to_owned()))?;

        self.key("alt-right")?;
        self.landed("the second chapter").await?;
        let again = atlas.commit(81, &[&survey.long], &[Edit::write(NORTH, heights(&[(40, "a hut"), (120, "two cairns")]))], "Mark both cairns")?;
        self.move_survey(&atlas, &again, 2).await?;
        same("The chapter nearest the one that left the branch", &self.chapter()?, &(again.clone(), "Chapter 2 of 2".to_owned()))?;
        self.chapter_as_git_has_it(&atlas, &again).await?;

        let (_, at) = self.tab.tabs(self.cx)?;
        self.action(Action::Tabs(tabs::Action::Show(0)))?;
        self.until("the first tab in front", |tab| tab.repo.is_some()).await?;
        self.action(Action::Tabs(tabs::Action::Show(at)))?;
        let root = atlas.root.clone();
        self.until("the chapters back in front", move |tab| tab.repo.as_ref().is_some_and(|repo| repo.root == root)).await?;
        self.landed("the chapter after another tab").await?;
        same("The chapter after another tab", &self.chapter()?.0, &again)?;
        self.read_closed().await
    }

    async fn move_survey(&mut self, atlas: &Atlas, tip: &str, count: usize) -> Result<()> {
        atlas.branch(BRANCH, tip)?;
        self.tip_listed(BRANCH, tip).await?;
        let wanted = tip.to_owned();
        self.until("the chapters of the moved branch", move |tab| {
            tab.ui.reader.settled() && tab.ui.reader.resolved().is_some_and(|found| found.commits.last() == Some(&wanted) && found.commits.len() == count)
        })
        .await?;
        self.landed("the chapters of the moved branch").await
    }

    pub(super) async fn launched_again(&mut self, atlas: &Atlas, branch: &str) -> Result<()> {
        self.tab.update(self.cx, |_, window, _| window.remove_window())?;
        self.launch()?;
        let (root, tip, branch) = (atlas.root.clone(), atlas.id(branch)?, super::reader::local(branch));
        self.until("the atlas after a relaunch", move |tab| {
            tab.repo.as_ref().is_some_and(|repo| repo.root == root) && tab.ui.refs.oid_of(&branch) == Some(tip.as_str())
        })
        .await
    }

    fn places_kept(&mut self) -> Result<serde_json::Value> {
        let held = self.cx.update(|cx| settings::memory(cx).map(|memory| serde_json::to_value(&memory.reading)))?;
        Ok(held.ok_or("Nothing is remembered")??)
    }

    fn place_kept(&mut self, path: &str) -> Result<serde_json::Value> {
        let held = self.places_kept()?;
        let found = held.as_array().and_then(|held| held.iter().find(|held| held["file"] == serde_json::json!(path.as_bytes())));
        found.cloned().ok_or_else(|| format!("No place in {path} is remembered").into())
    }

    async fn places_are_kept_while_reading(&mut self, atlas: &Atlas, survey: &Survey) -> Result<()> {
        let change = first_change(atlas, &survey.long, NORTH)?;
        self.read_action(Read::File(NOTES.into()))?;
        self.landed("the notes").await?;
        self.read_action(Read::File(NORTH.into()))?;
        self.landed("the heights before a step").await?;
        same("The line kept for a file just opened", &self.place_kept(NORTH)?["passage"]["place"]["line"], &change.into())?;
        self.read_action(Read::NextChange(true))?;
        same("The line kept before a step is drawn", &self.place_kept(NORTH)?["passage"]["place"]["line"], &120.into())?;
        self.landed("the next change to the heights").await?;
        self.key("end")?;
        self.landed("the end of the heights").await?;
        let line = self.line_read()?;
        self.cx.background_executor().timer(Duration::from_millis(1_500)).await;
        self.landed("the end of the heights, a moment later").await?;
        same("The line kept after scrolling", &self.place_kept(NORTH)?["passage"]["place"]["line"], &line.into())
    }

    async fn carry_on_against_each_base(&mut self, atlas: &Atlas, survey: &Survey) -> Result<()> {
        let usual = || Read::Open(Scope::Branch { branch: BRANCH.into(), base: Base::Suggested });
        let chosen = || Read::Base(Base::Commit(survey.base.clone()));
        self.read_action(usual())?;
        self.landed("the survey against its usual base").await?;
        self.read_action(Read::File(NOTES.into()))?;
        self.landed("the notes against the usual base").await?;
        self.read_action(chosen())?;
        self.landed("the survey against a chosen base").await?;
        self.read_action(Read::File("sheets/4.txt".into()))?;
        self.landed("a sheet").await?;
        self.read_action(Read::File(NORTH.into()))?;
        self.landed("the heights against a chosen base").await?;
        self.key("alt-down")?;
        self.key("alt-down")?;
        self.landed("the last change against a chosen base").await?;
        let (line, seen) = (self.line_read()?, self.place_kept(NORTH)?["seen"].clone());

        self.launched_again(atlas, BRANCH).await?;
        self.read_action(usual())?;
        self.landed("the usual base after a relaunch").await?;
        same("The file against the usual base", &self.chosen_file()?, &Some(NOTES.to_owned()))?;
        self.read_action(chosen())?;
        self.landed("the chosen base after a relaunch").await?;
        same("The place against the chosen base", &(self.chosen_file()?, self.line_read()?), &(Some(NORTH.to_owned()), line))?;
        same("The ticks against the chosen base", &self.place_kept(NORTH)?["seen"], &seen)?;
        self.chapters("the chapters against the chosen base").await?;
        self.read_action(Read::Base(Base::Suggested))?;
        self.landed("the usual base once more").await?;
        let mode = self.tab.read_with(self.cx, |tab, _| tab.ui.reader.mode())?;
        same("The place against the usual base", &(mode, self.chosen_file()?), &(Some(Mode::Files), Some(NOTES.to_owned())))?;
        self.read_action(chosen())?;
        self.landed("the chosen base once more").await?;
        same("How the chosen base is read", &self.tab.read_with(self.cx, |tab, _| tab.ui.reader.mode())?, &Some(Mode::Chapters))?;
        let before = self.places_kept()?;
        self.read_action(Read::Base(Base::Commit(survey.long.clone())))?;
        same("Whether the places kept wait for a new base to be read", &(self.places_kept()? == before), &true)?;
        self.landed("a base not read against before").await
    }

    pub(super) async fn carry_on_after_a_relaunch(&mut self, atlas: &Atlas) -> Result<()> {
        let survey = Self::survey(atlas)?;
        self.tip_listed(BRANCH, &survey.many).await?;
        let saved = |replay: &mut Self| replay.cx.update(|cx| settings::settings(cx).reader);
        let look = saved(self)?;
        let ordinary = self.ordinary()?;
        self.open_survey(&survey, "the survey").await?;
        self.places_are_kept_while_reading(atlas, &survey).await?;
        self.read_action(Read::File(NORTH.into()))?;
        self.landed("the heights").await?;
        self.key("alt-down")?;
        self.key("alt-down")?;
        self.landed("the last change to the heights").await?;
        self.read_action(Read::Size(2))?;
        self.read_action(Read::Set(Choice::Numbers, false))?;
        self.landed("the heights in larger type").await?;
        let chosen = saved(self)?;
        same("The choices kept under Aa", &(chosen.size, chosen.numbers), &(look.size + 2, false))?;
        let spot = self.tab.read_with(self.cx, |tab, _| tab.ui.reader.spot())?.ok_or("No line is being read")?;
        let words = |text: &str, line: u32| text.lines().nth(line as usize - 1).map(str::to_owned);
        let was = words(&self.page_text()?, spot.0.line);

        self.launched_again(atlas, BRANCH).await?;
        same("Reader after a relaunch", &self.tab.read_with(self.cx, |tab, _| tab.ui.reader.open())?, &false)?;
        let shown = self.tab.read_with(self.cx, |tab, _| tab.ui.reader.look())?;
        same("The choices under Aa after a relaunch", &(saved(self)?, shown), &(chosen, chosen))?;
        same("The ordinary diff after a relaunch", &self.ordinary()?, &ordinary)?;
        self.open_survey(&survey, "the survey after a relaunch").await?;
        let now = self.tab.read_with(self.cx, |tab, _| tab.ui.reader.spot())?.ok_or("No line is read after a relaunch")?;
        same("The file and line after a relaunch", &(self.chosen_file()?, now.0), &(Some(NORTH.to_owned()), spot.0))?;
        if (now.1 - spot.1).abs() > 1. {
            return Err(format!("The line went from {} to {} down the window after a relaunch", spot.1, now.1).into());
        }

        self.chapters("the survey as chapters").await?;
        let unit = self.unit("Leg 30 of")?;
        self.tab.update(self.cx, |tab, _, _| crate::reader::reveal(&mut tab.ui, unit, 0..4))?;
        self.landed("a paragraph before a relaunch").await?;
        let before = self.held("Leg 30 of")?;
        self.launched_again(atlas, BRANCH).await?;
        let above = "A line above.\n".repeat(25) + &heights(&[(40, "a hut"), (120, "a cairn"), (250, "a spring")]);
        let longer = atlas.commit(82, &[&survey.many], &[Edit::write(NORTH, &above)], "Say what is above")?;
        atlas.branch(BRANCH, &longer)?;
        self.tip_listed(BRANCH, &longer).await?;
        self.open_survey(&survey, "the chapters after a relaunch").await?;
        let after = self.held("Leg 30 of")?;
        same("The chapter after a relaunch", &(&after.0, self.chapter()?.1), &(&before.0, "Chapter 1 of 4".to_owned()))?;
        if (after.1 - before.1).abs() > 1. {
            return Err(format!("The paragraph went from {} to {} down the window after a relaunch", before.1, after.1).into());
        }
        self.files("the files after a relaunch").await?;
        same("The longer heights", &self.page_text()?, &above)?;
        same("The line read with more above it", &words(&above, self.line_read()?), &was)?;
        self.carry_on_against_each_base(atlas, &survey).await?;

        self.nothing_kept_but_places(atlas)?;
        self.read_action(Read::Size(-2))?;
        self.read_action(Read::Set(Choice::Numbers, true))?;
        self.landed("the heights as they were").await?;
        same("The choices under Aa taken back", &saved(self)?, &look)?;
        self.read_closed().await
    }

    pub(super) async fn read_the_atlas_through(&mut self, atlas: &Atlas) -> Result<()> {
        let feature = || Read::Open(Scope::Branch { branch: FEATURE.into(), base: Base::Commit(atlas.lines.clone()) });
        let (ordinary, mark, pages) = (self.ordinary()?, crate::activity::newest(), crate::handoff::opened().len());
        self.read_action(feature())?;
        self.landed("the atlas").await?;
        let path = "src/contours.rs";
        self.read_action(Read::File(path.into()))?;
        self.landed("a file two commits change").await?;
        let net = lines(atlas, &["log", "--format=%H", &format!("{}..{FEATURE}", atlas.lines), "--", path])?;
        same("The commits that change one file", &net, &vec![atlas.labels.clone(), atlas.metres.clone()])?;
        for oid in &net {
            self.key("[")?;
            self.landed("an earlier change to the same file").await?;
            same("That file at its earlier change", &self.page_text()?, &atlas.git(&["show", &format!("{oid}:{path}")])?)?;
            self.key("v")?;
            self.landed("what that commit changed").await?;
            let text = self.page_text()?;
            for line in lines(atlas, &["show", "--format=", "--unified=0", oid, "--", path])?.iter().filter(|line| line.starts_with('+') && !line.starts_with("+++")) {
                if !text.lines().any(|held| held == &line[1..]) {
                    return Err(format!("The diff of {oid} does not show {line:?}").into());
                }
            }
            self.key("v")?;
            self.landed("the file again").await?;
        }
        self.key("a")?;
        self.landed("all changes again").await?;

        self.read_action(Read::File("docs/guide.md".into()))?;
        self.landed("the guide").await?;
        let unit = self.unit("Lines join places")?;
        let at = self.point(unit, 7)?;
        self.press_prose(at, 2)?;
        self.action(Action::Text(diff_select::Action::Release))?;
        same("A word of a rendered paragraph", &self.copied_by("a word of the guide", "cmd-c").await?, &"join".to_owned())?;
        self.key("escape")?;
        self.key("f")?;
        self.until("the guide in Focus", |tab| tab.ui.reader.quiet()).await?;
        self.key("f")?;
        self.until("the guide out of Focus", |tab| !tab.ui.reader.quiet()).await?;
        self.landed("the guide with its message").await?;
        let before = self.top()?;
        self.key("n")?;
        self.key("enter")?;
        self.landed("the code the guide leads to").await?;
        same("The code the guide leads to", &self.chosen_file()?, &Some(path.to_owned()))?;
        self.key("escape")?;
        self.landed("the guide after its link").await?;
        same("The guide after its link", &(self.chosen_file()?, self.top()?), &(Some("docs/guide.md".to_owned()), before))?;

        self.key("escape")?;
        self.key("b")?;
        for (nth, oid) in [&atlas.metres, &atlas.labels, &atlas.guide].into_iter().enumerate() {
            self.landed("a chapter of the atlas").await?;
            same("Which chapter is read", &self.chapter()?.1, &format!("Chapter {} of 3", nth + 1))?;
            self.chapter_as_git_has_it(atlas, oid).await?;
            self.key("alt-right")?;
        }
        self.key("alt-left")?;
        self.landed("the second chapter to come back to").await?;
        self.read_the_help().await?;
        self.launched_again(atlas, BRANCH).await?;
        self.read_action(feature())?;
        self.landed("the atlas after a relaunch").await?;
        same("The chapter after a relaunch", &self.chapter()?, &(atlas.labels.clone(), "Chapter 2 of 3".to_owned()))?;
        same("The ordinary diff after reading the atlas", &self.ordinary()?, &ordinary)?;
        self.nothing_sent_since(mark, pages)?;
        self.read_closed().await?;
        self.action(Action::Run("app.reader-help"))?;
        self.scroll_the_help().await?;
        self.key("escape")?;
        self.until("the help closed over the graph", |tab| !tab.ui.help.open()).await
    }

    async fn read_the_help(&mut self) -> Result<()> {
        use crate::{commands, help};
        self.action(Action::Run("app.reader-help"))?;
        self.until("the help about Reader", |tab| tab.ui.help.sheet() == Some(help::Sheet::Reader)).await?;
        let keys: Vec<String> = self.tab.read_with(self.cx, |tab, _| help::reader_keys(&tab.ui).into_iter().map(|item| item.keys).collect())?;
        for command in crate::reader::COMMANDS {
            if let Some(shortcut) = command.shortcut.map(commands::keys).filter(|shortcut| !keys.contains(shortcut)) {
                return Err(format!("The help about Reader leaves out {shortcut} for {}", command.id).into());
            }
        }
        for (title, key) in [("Follow the chosen link", "enter"), ("Down a few lines", "down"), ("Next change", "alt-down"), ("Find words", "cmd-f")] {
            let shown = commands::keys(key);
            let there = self.tab.read_with(self.cx, |tab, _| help::reader_keys(&tab.ui).iter().any(|item| item.keys == shown && item.title.starts_with(title)))?;
            same(&format!("Whether the help about Reader gives {shown}"), &there, &true)?;
        }
        let told: String = crate::reader::HELP.iter().flat_map(|(title, text)| [*title, *text]).collect();
        if let Some(word) = ["Focus", "Aa", "Compare with…", "Contents", "Before the tip", "Source", "Return"].iter().find(|word| !told.contains(**word)) {
            return Err(format!("The help about Reader does not explain {word}").into());
        }
        self.scroll_the_help().await?;
        self.key("escape")?;
        self.until("only the help closed", |tab| !tab.ui.help.open() && tab.ui.reader.open()).await
    }

    async fn scroll_the_help(&mut self) -> Result<()> {
        use crate::help;
        self.until("the whole help laid out", |tab| tab.ui.help.sheet() == Some(help::Sheet::Reader) && tab.ui.help.place().1 > 0.).await?;
        let place = |replay: &mut Self| replay.tab.read_with(replay.cx, |tab, _| tab.ui.help.place());
        self.key("home")?;
        let (_, most) = place(self)?;
        let mut at = vec![place(self)?.0];
        for key in ["down", "space", "pagedown", "end"] {
            self.key(key)?;
            at.push(place(self)?.0);
        }
        if at[0] != 0. || !at.windows(2).all(|pair| pair[0] < pair[1]) || at[4] != most {
            return Err(format!("The keys took the help about Reader to {at:?} of {most}").into());
        }
        self.key("up")?;
        let up = place(self)?.0;
        self.key("home")?;
        same("The help after Up and Home", &(up < most, place(self)?.0), &(true, 0.))
    }

    fn nothing_kept_but_places(&mut self, atlas: &Atlas) -> Result<()> {
        self.cx.update(tabs::remember_reading)?;
        self.cx.update(|cx| settings::flush(cx))?;
        let state = storage::override_directory().ok_or("No state folder for the replay")?;
        let memory: serde_json::Value = serde_json::from_slice(&fs::read(state.join("state.json"))?)?;
        let reading = memory["reading"].to_string();
        let held = memory["reading"].as_array().map_or(0, Vec::len);
        if held == 0 || held > 64 {
            return Err(format!("{held} places are remembered").into());
        }
        for words in ["Leg 30", "ridge", "height 40", "a cairn", "Mark the cairn", "path.", BRANCH, crate::reader::atlas::LABELS_MESSAGE] {
            if reading.contains(words) {
                return Err(format!("The remembered places hold {words:?}").into());
            }
        }
        if !reading.contains(&atlas.id(&format!("{BRANCH}~3"))?) {
            return Err("The remembered places do not name the chapter being read".into());
        }
        Ok(())
    }
}
