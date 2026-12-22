use super::{Replay, Result, git, init, record};
use crate::{
    chooser::{self, Action as Folders, Ask, Want, folders::Grounds},
    clone, collections, engine,
    engine::GitProgram,
    init as creating, patch, preferences, prompt, repos, repository, settings, tabs,
    view::{Action, CommitInput},
    worktree,
};
use gpui::{Entity, Focusable};
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
};

const ADDRESS: &str = "https://example.invalid/bay/compass.git";

fn act(action: Folders) -> Action {
    Action::Chooser(action)
}

impl Replay<'_> {
    async fn listed(&mut self, folder: &Path) -> Result<Vec<String>> {
        let what = format!("the folders in {}", folder.display());
        self.during(&what, |tab| !tab.ui.chooser.reading() && tab.ui.chooser.at() == Some(folder)).await?;
        Ok(self.tab.read_with(self.cx, |tab, _| tab.ui.chooser.rows().into_iter().map(str::to_owned).collect())?)
    }

    async fn asks(&mut self, title: &str, button: &str, folder: &Path) -> Result<()> {
        self.listed(folder).await?;
        let asked = self.tab.read_with(self.cx, |tab, _| tab.ui.chooser.asks().map(|ask| (ask.title, ask.button)))?;
        if asked != Some((title, button)) {
            return Err(format!("The window asks {asked:?}").into());
        }
        Ok(())
    }

    fn picked(&mut self) -> Result<Option<PathBuf>> {
        Ok(self.tab.read_with(self.cx, |tab, _| tab.ui.chooser.picked())?)
    }

    fn chooser_open(&mut self) -> Result<bool> {
        Ok(self.tab.read_with(self.cx, |tab, _| tab.ui.chooser.open())?)
    }

    fn fill(&mut self, field: impl Fn(&crate::Tab) -> Entity<CommitInput>, text: &str) -> Result<()> {
        self.tab.update(self.cx, |tab, _, cx| field(tab).update(cx, |field, cx| field.set_text(text, cx)))?;
        Ok(())
    }

    fn focused(&mut self, field: impl Fn(&crate::Tab) -> Entity<CommitInput>) -> Result<bool> {
        Ok(self.tab.update(self.cx, |tab, window, cx| {
            let handle = field(tab).focus_handle(cx);
            handle.is_focused(window)
        })?)
    }

    fn write(&mut self, text: &str) -> Result<()> {
        text.chars().try_for_each(|c| self.key(&if c == ' ' { "space".to_owned() } else { c.to_string() }))
    }

    async fn choose_here(&mut self, folder: &Path) -> Result<()> {
        self.action(act(Folders::Go(folder.to_owned())))?;
        self.listed(folder).await?;
        self.action(act(Folders::Accept))?;
        self.during("the window closed", |tab| !tab.ui.chooser.open()).await
    }

    pub(super) async fn folders(&mut self, dir: &Path) -> Result<()> {
        let home = fs::canonicalize(dir)?.join("home");
        let (work, shelf) = (home.join("work"), home.join("shelf"));
        for folder in ["work/drafts", "work/old plans", "shelf/empty", "Documents/inside", ".settings", "Volumes/Archive/photos"] {
            fs::create_dir_all(home.join(folder))?;
        }
        for name in ["harbour", "tide 2", "tide 10"] {
            let root = init(&work, name)?;
            record(&root, "notes.txt", "First line\n", "Start the notes")?;
        }
        let compass = init(&shelf, "compass")?;
        record(&compass, "notes.txt", "First line\n", "Start the notes")?;
        let harbour = work.join("harbour");
        let grounds = Grounds { home: Some(home.clone()), volumes: home.join("Volumes") };

        self.start("FLD01");
        chooser::answer(None);
        chooser::answer(Some(harbour.clone()));
        for _ in 0..2 {
            self.action(Action::Run("repo.open"))?;
            if self.chooser_open()? {
                return Err("On the Mac the window took the place of the system's".into());
            }
        }
        let expected = Ask { title: "Open a repository", button: "Open repository", want: Want::Repository, start: None };
        if chooser::asked() != [expected.clone(), expected] {
            return Err(format!("The system's dialog was asked {:?}", chooser::asked()).into());
        }
        self.until("harbour open", |tab| tab.ui.repo == "harbour").await?;
        self.pass();

        chooser::pose(Some(grounds));
        self.start("FLD02");
        self.cx.update(|cx| settings::Memory::update(cx, |memory| memory.set_projects(None)));
        self.action(Action::Open)?;
        self.asks("Open a repository", "Open repository", &work).await?;
        let rows = self.listed(&work).await?;
        if rows != ["drafts", "harbour", "old plans", "tide 2", "tide 10"] {
            return Err(format!("The folder shows {rows:?}").into());
        }
        self.action(Action::Run("repo.fetch"))?;
        self.action(Action::ToggleSidebar)?;
        if self.tab.read_with(self.cx, |tab, _| tab.ui.busy() || tab.ui.sidebar_hidden)? {
            return Err("An action below the window went through".into());
        }
        self.action(act(Folders::Row("tide 2".into(), 1)))?;
        if self.picked()? != Some(work.join("tide 2")) {
            return Err("A click did not select the row".into());
        }
        self.action(act(Folders::Accept))?;
        self.until("tide 2 open", |tab| tab.ui.repo == "tide 2" && !tab.ui.chooser.open()).await?;
        self.action(Action::Open)?;
        self.listed(&work).await?;
        self.action(act(Folders::Up))?;
        let rows = self.listed(&home).await?;
        if rows != ["Documents", "shelf", "Volumes", "work"] {
            return Err(format!("Home shows {rows:?}").into());
        }
        self.action(act(Folders::ToggleHidden))?;
        if self.listed(&home).await?.first().map(String::as_str) != Some(".settings") {
            return Err("The switch does not show the hidden folder".into());
        }
        self.action(act(Folders::Into("shelf".into())))?;
        self.listed(&shelf).await?;
        for clicks in [1, 2] {
            self.action(act(Folders::Row("compass".into(), clicks)))?;
        }
        self.until("compass open", |tab| tab.ui.repo == "compass" && !tab.ui.chooser.open()).await?;
        self.pass();

        self.start("FLD03");
        self.key("cmd-o")?;
        self.listed(&shelf).await?;
        if !self.focused(|tab| tab.ui.chooser.filter.clone())? {
            return Err("The filter does not have the keyboard".into());
        }
        self.key("cmd-up")?;
        self.listed(&home).await?;
        self.key("left")?;
        self.listed(home.parent().ok_or("No folder above")?).await?;
        self.key("down")?;
        self.key("right")?;
        self.listed(&home).await?;
        self.write("wo")?;
        if self.picked()? != Some(work.clone()) {
            return Err("Typing does not select the folder that begins so".into());
        }
        self.key("enter")?;
        let rows = self.listed(&work).await?;
        if rows.len() != 5 || self.picked()?.is_some() {
            return Err(format!("After Enter the folder shows {rows:?}").into());
        }
        self.key("enter")?;
        self.write("tide")?;
        self.key("down")?;
        self.key("escape")?;
        if self.listed(&work).await?.len() != 5 || self.picked()? != Some(work.join("tide 10")) {
            return Err("Escape did not just empty the filter".into());
        }
        self.key("enter")?;
        self.until("tide 10 open", |tab| tab.ui.repo == "tide 10" && !tab.ui.chooser.open()).await?;
        self.key("cmd-o")?;
        self.listed(&work).await?;
        self.write("dra")?;
        self.key("cmd-enter")?;
        self.until("the offer for a plain folder", |tab| {
            !tab.ui.chooser.open() && tab.ui.notices.newest().is_some_and(|notice| notice.title == "drafts is not a Git repository")
        })
        .await?;
        self.key("cmd-o")?;
        self.listed(&work).await?;
        for _ in 0..24 {
            self.key("tab")?;
            if !self.tab.update(self.cx, |tab, window, cx| tab.ui.chooser.focus().contains_focused(window, cx))? {
                return Err("Tab leaves the window".into());
            }
        }
        self.key("shift-tab")?;
        self.action(act(Folders::Go(shelf.clone())))?;
        self.listed(&shelf).await?;
        self.during("the filter with the keyboard again", |_| true).await?;
        if !self.focused(|tab| tab.ui.chooser.filter.clone())? {
            return Err("After a place the filter does not have the keyboard".into());
        }
        self.key("tab")?;
        self.key("down")?;
        self.during("the window drawn again", |_| true).await?;
        if self.picked()? != Some(compass.clone()) || !self.focused(|tab| tab.ui.chooser.filter.clone())? {
            return Err("An arrow does not lead back to the list".into());
        }
        self.action(act(Folders::Go(work.clone())))?;
        self.listed(&work).await?;
        self.key("escape")?;
        if self.chooser_open()? || self.tab.read_with(self.cx, |tab, _| tab.ui.repo != "tide 10")? {
            return Err("Escape did not just close the window".into());
        }
        self.pass();

        self.start("FLD04");
        self.action(Action::Open)?;
        self.listed(&work).await?;
        let path = |tab: &crate::Tab| tab.ui.chooser.path.clone();
        self.fill(path, "~/nowhere")?;
        self.action(act(Folders::Typed))?;
        self.during("the word that the path is wrong", |tab| tab.ui.chooser.told() == Some("There is nothing at ~/nowhere.")).await?;
        if self.listed(&work).await?.len() != 5 {
            return Err("A wrong path emptied the list".into());
        }
        self.action(act(Folders::Row("drafts".into(), 1)))?;
        if self.tab.read_with(self.cx, |tab, cx| tab.ui.chooser.told().is_some() || path(tab).read(cx).text() != "~/work")? {
            return Err("After a click the wrong path is still there".into());
        }
        self.fill(path, "~/shelf")?;
        self.action(act(Folders::Accept))?;
        self.listed(&shelf).await?;
        if !self.chooser_open()? {
            return Err("The button took the old folder for the typed one".into());
        }
        self.action(act(Folders::Row("compass".into(), 1)))?;
        self.fill(path, "~/work")?;
        self.key("enter")?;
        self.listed(&work).await?;
        if !self.chooser_open()? {
            return Err("Enter took the selected row for the typed path".into());
        }
        chooser::hold(Some(shelf.clone()));
        self.action(act(Folders::Go(shelf.clone())))?;
        self.fill(path, "~/shelf/em")?;
        chooser::hold(None);
        self.listed(&shelf).await?;
        if self.tab.read_with(self.cx, |tab, cx| path(tab).read(cx).text() != "~/shelf/em")? {
            return Err("The reading that ended took the path being typed".into());
        }
        self.fill(path, &harbour.join("notes.txt").display().to_string())?;
        self.action(act(Folders::Typed))?;
        self.listed(&harbour).await?;
        self.action(act(Folders::Accept))?;
        self.until("harbour open", |tab| tab.ui.repo == "harbour" && !tab.ui.chooser.open()).await?;
        self.pass();

        self.start("FLD05");
        self.action(Action::Clone(clone::Action::Open))?;
        self.fill(|tab| tab.ui.cloning.address.clone(), ADDRESS)?;
        self.fill(|tab| tab.ui.cloning.name.clone(), "needle")?;
        self.action(Action::Clone(clone::Action::SetParent(work.clone())))?;
        self.action(Action::Clone(clone::Action::ChooseParent))?;
        self.asks("Clone into", "Clone here", &work).await?;
        self.key("escape")?;
        let request = |tab: &crate::Tab, cx: &gpui::App| {
            let request = tab.ui.cloning.request(cx);
            (tab.ui.cloning.open(), request.address, request.name, request.parent)
        };
        let kept = |parent: &Path| (true, ADDRESS.to_owned(), "needle".to_owned(), parent.to_owned());
        if self.chooser_open()? || self.tab.read_with(self.cx, request)? != kept(&work) {
            return Err("Escape did not lead back to what was typed in Clone".into());
        }
        self.action(Action::Clone(clone::Action::ChooseParent))?;
        self.listed(&work).await?;
        self.choose_here(&shelf).await?;
        let now = self.tab.read_with(self.cx, request)?;
        if now != kept(&shelf) {
            return Err(format!("After the choice Clone holds {now:?}").into());
        }
        self.action(Action::Clone(clone::Action::Close))?;
        self.pass();

        self.start("FLD06");
        self.action(Action::Init(creating::Action::Open))?;
        self.fill(|tab| tab.ui.init.name.clone(), "lantern")?;
        self.action(Action::Init(creating::Action::SetParent(work.clone())))?;
        self.action(Action::Init(creating::Action::Choose))?;
        self.asks("Create in", "Create here", &work).await?;
        self.choose_here(&shelf).await?;
        let request = self.tab.read_with(self.cx, |tab, cx| tab.ui.init.request(cx))?;
        if request.destination() != shelf.join("lantern") {
            return Err(format!("After the choice New holds {request:?}").into());
        }
        self.action(Action::Init(creating::Action::SetMode(creating::Mode::Existing)))?;
        self.action(Action::Init(creating::Action::Choose))?;
        self.listed(&shelf).await?;
        self.choose_here(&work.join("drafts")).await?;
        let request = self.tab.read_with(self.cx, |tab, cx| tab.ui.init.request(cx))?;
        if request.destination() != work.join("drafts") {
            return Err(format!("After the choice of a folder that exists New holds {request:?}").into());
        }
        self.action(Action::Init(creating::Action::Close))?;
        self.pass();

        self.start("FLD07");
        self.action(Action::Worktree(worktree::Action::New(worktree::Start::Head)))?;
        self.during("the prompt for a worktree", |tab| tab.ui.prompt.field().is_some()).await?;
        self.action(Action::Worktree(worktree::Action::ChooseFolder))?;
        self.asks("Put the worktree in", "Put the worktree here", &work).await?;
        self.choose_here(&shelf).await?;
        let field = |tab: &crate::Tab| tab.ui.prompt.field().cloned().unwrap_or_else(|| tab.ui.input.clone());
        let written = self.tab.read_with(self.cx, |tab, cx| field(tab).read(cx).text().to_owned())?;
        let wanted = shelf.join("harbour-main").display().to_string();
        self.during("the prompt drawn again", |_| true).await?;
        if written != wanted || !self.focused(field)? {
            return Err(format!("The prompt holds {written:?}, not {wanted:?}, or lost the keyboard").into());
        }
        self.fill(field, &home.join("Documents/mine").display().to_string())?;
        self.action(Action::Worktree(worktree::Action::ChooseFolder))?;
        self.listed(&home.join("Documents")).await?;
        self.choose_here(&shelf).await?;
        if self.tab.read_with(self.cx, |tab, cx| field(tab).read(cx).text() != shelf.join("mine").display().to_string())? {
            return Err("The name that was typed for the worktree is lost".into());
        }
        self.action(Action::Prompt(prompt::Action::Cancel))?;
        self.pass();

        self.start("FLD08");
        self.action(Action::Preferences(preferences::Action::Open(None)))?;
        self.action(Action::Preferences(preferences::Action::ChooseCloneFolder))?;
        self.during("the window over Preferences", |tab| tab.ui.chooser.open() && !tab.ui.chooser.reading()).await?;
        self.choose_here(&shelf).await?;
        if self.cx.update(|cx| settings::settings(cx).clone_folder()) != Some(shelf.clone())
            || !self.tab.read_with(self.cx, |tab, _| tab.ui.preferences.open())?
        {
            return Err("The folder for new clones was not set, or Preferences closed".into());
        }
        self.action(Action::Preferences(preferences::Action::CloneFolder(None)))?;
        self.pass();

        self.start("FLD09");
        let bundled = PathBuf::from(repository::bundled_command(&harbour)?.get_program());
        let git_program = shelf.join("git");
        fs::write(&git_program, format!("#!/bin/sh\nexec '{}' \"$@\"\n", bundled.display()))?;
        fs::set_permissions(&git_program, fs::Permissions::from_mode(0o755))?;
        self.action(Action::Engine(engine::Action::ChooseGit))?;
        self.asks("Choose a Git program", "Use this Git", &shelf).await?;
        self.action(act(Folders::Row("empty".into(), 1)))?;
        self.action(act(Folders::Accept))?;
        if !self.chooser_open()? || self.tab.read_with(self.cx, |tab, _| tab.ui.chooser.reading())? {
            return Err("A folder could be used as a Git program".into());
        }
        self.fill(path, &git_program.display().to_string())?;
        self.action(act(Folders::Typed))?;
        self.during("the program selected", |tab| tab.ui.chooser.picked().is_some_and(|picked| picked.ends_with("git"))).await?;
        self.action(act(Folders::Accept))?;
        self.until("the chosen Git in use", |tab| {
            !tab.ui.chooser.open() && tab.ui.notices.newest().is_some_and(|notice| notice.title.starts_with("Using Git"))
        })
        .await?;
        if !matches!(self.cx.update(|cx| settings::settings(cx).git_program), GitProgram::Chosen(_)) {
            return Err("The chosen Git is not in the settings".into());
        }
        self.action(Action::Engine(engine::Action::Use(GitProgram::Bundled)))?;
        self.until("the bundled Git in use", |tab| {
            tab.ui.notices.newest().is_some_and(|notice| notice.title == "Using the bundled Git")
        })
        .await?;
        self.action(Action::Preferences(preferences::Action::Close))?;
        self.pass();

        self.start("FLD10");
        fs::write(harbour.join("notes.txt"), "First line\nSecond line\n")?;
        self.action(Action::Refresh)?;
        self.until("the change", |tab| tab.ui.files.len() == 1).await?;
        let save = || Action::Patch(patch::Action::Save(patch::Source::Changes(patch::Changes::All)));
        let name = |tab: &crate::Tab| tab.ui.chooser.name.clone();
        self.action(save())?;
        self.asks("Save the patch", "Save", &work).await?;
        self.fill(name, "shelf/notes.patch")?;
        self.action(act(Folders::Accept))?;
        if self.tab.read_with(self.cx, |tab, _| tab.ui.chooser.reading())? {
            return Err("A name with a slash was taken".into());
        }
        self.fill(name, "notes.patch")?;
        self.choose_here(&shelf).await?;
        let saved = shelf.join("notes.patch");
        self.until("the patch saved", |tab| tab.ui.notices.newest().is_some_and(|notice| notice.title == "Patch saved")).await?;
        let patch = fs::read(&saved)?;
        fs::write(&saved, "Something else\n")?;
        self.action(save())?;
        self.listed(&shelf).await?;
        self.fill(name, "notes.patch")?;
        for _ in 0..2 {
            self.action(act(Folders::Accept))?;
            self.during("the question whether to replace", |tab| tab.ui.chooser.taken() == Some(&saved)).await?;
        }
        if fs::read(&saved)? != b"Something else\n" {
            return Err("The file was replaced without an answer".into());
        }
        self.key("escape")?;
        if !self.chooser_open()? || self.tab.read_with(self.cx, |tab, _| tab.ui.chooser.taken().is_some())? {
            return Err("Escape did not take back just the question".into());
        }
        self.action(act(Folders::Accept))?;
        self.during("the question once more", |tab| tab.ui.chooser.taken() == Some(&saved)).await?;
        self.action(act(Folders::Replace))?;
        let size = patch.len() as u64;
        self.until("the file replaced", |_| fs::metadata(&saved).is_ok_and(|file| file.len() == size)).await?;
        git(&harbour, &["checkout", "-q", "--", "notes.txt"])?;
        self.action(Action::Refresh)?;
        self.until("no change", |tab| tab.ui.files.is_empty()).await?;
        self.action(Action::Run("repo.apply-patch"))?;
        self.asks("Apply a patch", "Apply", &shelf).await?;
        self.write("notes")?;
        self.key("enter")?;
        self.until("the prompt for the patch", |tab| matches!(tab.ui.prompt.asked(), Some(prompt::Kind::Patch(_)))).await?;
        self.action(Action::Prompt(prompt::Action::Confirm))?;
        self.until("the patch applied", |tab| tab.ui.files.len() == 1).await?;
        self.pass();

        self.start("FLD11");
        self.action(Action::Open)?;
        self.listed(&shelf).await?;
        chooser::hold(Some(work.clone()));
        self.action(act(Folders::Go(work.clone())))?;
        self.during("the word that it still reads", |tab| tab.ui.chooser.long()).await?;
        for folder in [&home, &work, &home, &work, &home, &work, &home] {
            self.action(act(Folders::Go(folder.clone())))?;
            if folder == &home {
                self.listed(&home).await?;
            }
        }
        chooser::hold(None);
        self.during("the end of the older reading", |_| chooser::readers() == 0).await?;
        if self.listed(&home).await?.len() != 4 {
            return Err("The older answer took the place of the newer".into());
        }
        chooser::hold(Some(work.clone()));
        self.action(act(Folders::Go(work.clone())))?;
        self.action(act(Folders::Close))?;
        chooser::hold(None);
        self.during("the end of the reading nobody waits for", |tab| chooser::readers() == 0 && !tab.ui.chooser.open()).await?;
        chooser::hold(Some(home.clone()));
        self.action(Action::Open)?;
        self.action(act(Folders::Go(shelf.clone())))?;
        self.listed(&shelf).await?;
        self.during("the other volume among the places", |tab| tab.ui.chooser.places().contains(&"Archive")).await?;
        chooser::hold(None);
        self.during("the end of the first reading", |_| chooser::readers() == 0).await?;
        self.action(act(Folders::Go(home.clone())))?;
        self.listed(&home).await?;
        self.pass();

        self.start("FLD12");
        let (locked, gone) = (shelf.join("locked"), shelf.join("gone"));
        fs::create_dir(&locked)?;
        fs::create_dir(&gone)?;
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o000))?;
        self.action(act(Folders::Go(shelf.clone())))?;
        self.listed(&shelf).await?;
        fs::remove_dir(&gone)?;
        self.action(act(Folders::Row("gone".into(), 1)))?;
        self.action(act(Folders::Accept))?;
        self.during("the word that the folder is gone", |tab| tab.ui.chooser.told() == Some("~/shelf/gone is no longer there.")).await?;
        if self.listed(&shelf).await?.iter().any(|name| name == "gone") {
            return Err("The folder that is gone is still listed".into());
        }
        self.action(act(Folders::Into("locked".into())))?;
        self.listed(&locked).await?;
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o700))?;
        let told = self.tab.read_with(self.cx, |tab, _| tab.ui.chooser.told().map(str::to_owned))?;
        if !told.as_ref().is_some_and(|told| told.starts_with("~/shelf/locked cannot be read: Permission denied.")) {
            return Err(format!("A locked folder says {told:?}").into());
        }
        self.action(act(Folders::Up))?;
        self.listed(&shelf).await?;
        let spaced = shelf.join("trailing ");
        fs::create_dir(&spaced)?;
        self.choose_here(&spaced).await?;
        self.until("the offer for the plain folder", |tab| {
            tab.ui.notices.newest().is_some_and(|notice| notice.title == "trailing  is not a Git repository")
        })
        .await?;
        self.pass();

        self.start("FLD13");
        let other = work.join("tide 2");
        self.cx.update(|cx| tabs::open_elsewhere(other.clone(), |_, _| {}, cx));
        self.until("another tab in front", |tab| tab.ui.repo == "tide 2").await?;
        let back = self.tab.read_with(self.cx, |_, cx| tabs::strip(cx).and_then(|strip| strip.tabs.iter().position(|tab| tab.root.as_ref() == Some(&harbour))))?;
        let back = Action::Tabs(tabs::Action::Show(back.ok_or("The first tab is gone")?));
        self.action(back.clone())?;
        self.until("the first tab in front", |tab| tab.ui.repo == "harbour").await?;
        self.action(Action::Open)?;
        self.listed(&spaced).await?;
        chooser::hold(Some(work.clone()));
        self.action(act(Folders::Go(work.clone())))?;
        self.cx.update(|cx| tabs::open_elsewhere(other, |_, _| {}, cx));
        self.during("the other tab in front", |tab| tab.ui.repo == "tide 2").await?;
        chooser::hold(None);
        self.during("the end of the reading", |tab| chooser::readers() == 0 && !tab.ui.chooser.open()).await?;
        self.action(back)?;
        self.during("the window in the first tab", |tab| tab.ui.repo == "harbour" && tab.ui.chooser.open()).await?;
        self.listed(&work).await?;
        self.choose_here(&compass).await?;
        self.until("compass in the tab that asked", |tab| tab.ui.repo == "compass").await?;
        let roots = self.cx.update(|cx| tabs::open_roots(cx));
        if !roots.contains(&compass) || !roots.contains(&work.join("tide 2")) || roots.contains(&harbour) {
            return Err(format!("The open tabs are {roots:?}").into());
        }
        self.pass();

        self.start("FLD14");
        self.action(Action::Repos(repos::Action::ChooseProjects))?;
        self.during("the window for the projects folder", |tab| tab.ui.chooser.open() && !tab.ui.chooser.reading()).await?;
        self.choose_here(&work).await?;
        if self.cx.update(|cx| settings::memory(cx).and_then(settings::Memory::projects)) != Some(work.clone()) {
            return Err("The projects folder was not set".into());
        }
        self.action(Action::Collections(collections::Action::FromFolder))?;
        self.during("the window for a collection", |tab| tab.ui.chooser.open() && !tab.ui.chooser.reading()).await?;
        self.choose_here(&shelf).await?;
        self.during("the prompt for the collection", |tab| matches!(tab.ui.prompt.asked(), Some(prompt::Kind::Collections(_)))).await?;
        self.action(Action::Prompt(prompt::Action::Cancel))?;
        self.pass();
        Ok(())
    }
}
