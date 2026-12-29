use super::{
    openai_mock::Fake,
    reader::{kept, local, same},
    *,
};
use crate::{
    openai, prompt,
    reader::{
        Action as Read, Doomed, Means, Mode, Scope, Shelve, Step,
        atlas::{Atlas, FEATURE, Remote},
    },
    tabs,
};
use std::os::unix::fs::PermissionsExt;

const TOLD: &str = "Every fifth line now says how high it is";

fn files() -> Result<Vec<PathBuf>> {
    let folder = sandbox().ok_or("There is no sandbox")?.join("state/walkthroughs");
    let mut found: Vec<PathBuf> = fs::read_dir(folder)?.map(|entry| entry.map(|entry| entry.path())).collect::<std::io::Result<_>>()?;
    found.sort();
    Ok(found)
}

impl Replay<'_> {
    pub(super) async fn keep_walkthroughs(&mut self, dir: &Path, fake: &Fake) -> Result<()> {
        self.start("RDR12");
        let atlas = self.atlas(dir, "archive", Remote::Plain).await?;
        let before = kept(&atlas)?;
        self.choose(&local(FEATURE), "branch.read")?;
        self.landed("the branch to keep an article of").await?;
        self.unrehearsed()?;
        let plan = self.cx.update(|cx| openai::office(cx).connections()).into_iter().find(|held| held.means == Means::Plan).ok_or("The plan is gone")?.id;
        self.ask(Step::Open)?;
        self.previewed("the preview before choosing who pays").await?;
        self.action(Action::OpenAi(openai::Action::Connect))?;
        self.action(Action::OpenAi(openai::Action::Choose(Some(plan))))?;
        self.previewed("the preview for the plan").await?;
        self.kept_and_found_again(fake).await?;
        self.written_behind_the_graph(&atlas, fake).await?;
        self.listed_and_read().await?;
        self.deleted_when_asked().await?;
        self.kept_until_the_tab_closes(&atlas, fake).await?;
        same("The repository after keeping articles", &kept(&atlas)?, &before)?;
        self.asked_before_it_is_lost(dir, fake).await?;
        self.pass();
        Ok(())
    }

    fn article_kept(&mut self) -> Result<(bool, bool)> {
        Ok(self.tab.read_with(self.cx, |tab, _| (tab.ui.reader.walkthrough().is_some(), tab.ui.reader.telling()))?)
    }

    async fn kept_and_found_again(&mut self, fake: &Fake) -> Result<()> {
        let already = files()?.len();
        self.written(fake, "an article to keep").await?;
        let found = files()?;
        same("The files after one article", &found.len(), &(already + 1))?;
        for file in &found {
            same("Who can read a kept article", &(fs::metadata(file)?.permissions().mode() & 0o777), &0o600)?;
        }
        self.key("end")?;
        self.landed("the end of the article").await?;
        let (top, _) = self.top()?;
        if top <= 0. {
            return Err("The article was not scrolled".into());
        }
        self.read_closed().await?;
        self.choose(&local(FEATURE), "branch.read")?;
        self.until("the article after closing Reader", |tab| tab.ui.reader.telling()).await?;
        self.landed("the article after closing Reader").await?;
        self.says(TOLD)?;
        let (again, outdated) = (self.top()?.0, self.tab.read_with(self.cx, |tab, _| tab.ui.reader.outdated())?);
        same("Where the article opens again", &((again - top).abs() < 60., outdated), &(true, false))?;

        self.read_action(Read::Read(Mode::Files))?;
        self.landed("the files beside the article").await?;
        self.read_closed().await?;
        self.choose(&local(FEATURE), "branch.read")?;
        self.landed("the files after closing Reader").await?;
        same("The article beside the files", &self.article_kept()?, &(true, false))?;
        self.palette_choose("read ai walkthrough", |row| row.id == "reader.read-walkthrough").await?;
        self.until("the article from the palette", |tab| tab.ui.reader.telling()).await?;
        self.landed("the article from the palette").await?;
        self.says(TOLD)
    }

    async fn written_behind_the_graph(&mut self, atlas: &Atlas, fake: &Fake) -> Result<()> {
        self.read_action(Read::Open(Scope::Commit(atlas.metres.clone())))?;
        self.seen("a commit to write about").await?;
        same("The article of other changes", &self.article_kept()?, &(false, false))?;
        self.on_air(fake, "an article written behind the graph").await?;
        self.read_closed().await?;
        self.notice_says("Still writing the walkthrough")?;
        let written = self.reader_menu("reader.writing")?;
        same("The menu while it is written", &written.title.starts_with("Writing: "), &true)?;
        self.key("escape")?;
        self.take_notice("Still writing the walkthrough", "See progress")?;
        self.until("the page that waits", |tab| tab.ui.reader.proposing() && tab.ui.reader.writing()).await?;
        self.read_closed().await?;
        fake.set(|stage| stage.paused = false);
        self.until("the article behind the graph", |tab| tab.ui.reader.runs().is_empty()).await?;
        self.take_notice("The walkthrough is ready", "Read it")?;
        self.until("the article that was ready", |tab| tab.ui.reader.telling()).await?;
        self.landed("the article that was ready").await?;
        let scope = self.tab.read_with(self.cx, |tab, _| tab.ui.reader.scope().cloned())?;
        same("What the article that was ready is about", &scope, &Some(Scope::Commit(atlas.metres.clone())))?;
        self.read_closed().await
    }

    async fn shelf_open(&mut self, count: usize) -> Result<Vec<String>> {
        let entry = self.reader_menu("reader.saved")?;
        self.action(entry.action.ok_or("The saved walkthroughs cannot be opened")?)?;
        self.shelf_holds(count).await
    }

    async fn shelf_holds(&mut self, count: usize) -> Result<Vec<String>> {
        self.until("the saved walkthroughs", move |tab| {
            let shelves = tab.ui.reader.shelves();
            shelves.open() && shelves.held().is_some_and(|held| held.saved.len() == count)
        })
        .await?;
        Ok(self.tab.read_with(self.cx, |tab, _| tab.ui.reader.shelves().held().map(|held| held.saved.iter().map(|saved| saved.id.clone()).collect()))?.unwrap_or_default())
    }

    fn shelve(&mut self, step: Shelve) -> Result<()> {
        self.read_action(Read::Shelf(step))
    }

    async fn listed_and_read(&mut self) -> Result<()> {
        self.shelf_open(2).await?;
        self.key("down")?;
        self.key("down")?;
        self.key("enter")?;
        self.until("the older article", |tab| tab.ui.reader.telling() && !tab.ui.reader.shelves().open()).await?;
        self.landed("the older article").await?;
        self.says(TOLD)?;
        let scope = self.tab.read_with(self.cx, |tab, _| tab.ui.reader.scope().cloned())?;
        same("What the older article is about", &matches!(scope, Some(Scope::Branch { .. })), &true)?;
        self.shelf_open(2).await?;
        self.key("escape")?;
        self.until("the list closed by Escape", |tab| tab.ui.reader.telling() && !tab.ui.reader.shelves().open()).await
    }

    async fn deleted_when_asked(&mut self) -> Result<()> {
        let already = files()?.len();
        let ids = self.shelf_open(2).await?;
        let older = ids[1].clone();
        self.shelve(Shelve::Ask(Doomed::One(older.clone())))?;
        self.shelve(Shelve::Keep)?;
        self.shelf_holds(2).await?;
        self.shelve(Shelve::Ask(Doomed::One(older.clone())))?;
        self.shelve(Shelve::Remove(Doomed::One(older.clone())))?;
        same("What is left after deleting one", &self.shelf_holds(1).await?, &vec![ids[0].clone()])?;
        same("The article that was read", &(self.article_kept()?, files()?.len()), &((false, false), already - 1))?;
        self.shelve(Shelve::Read(older))?;
        self.until("a deleted article refused", |tab| tab.ui.notices.text().contains("It has been deleted.")).await?;

        let file = files()?.into_iter().find(|file| file.to_string_lossy().contains(&ids[0])).ok_or("The other article is gone")?;
        let whole = fs::read_to_string(&file)?;
        fs::write(&file, whole.replace("how high it is", "how low it is"))?;
        self.shelve(Shelve::Read(ids[0].clone()))?;
        self.until("a damaged article refused", |tab| tab.ui.notices.text().contains("Its file is damaged.")).await?;
        self.shelf_open(1).await?;
        self.shelve(Shelve::Ask(Doomed::All))?;
        self.shelve(Shelve::Remove(Doomed::All))?;
        self.shelf_holds(0).await?;
        same("The files after deleting all of them", &files()?.len(), &(already - 2))?;
        self.shelve(Shelve::Close)?;
        self.read_closed().await?;
        self.choose(&local(FEATURE), "branch.read")?;
        self.landed("the branch without its article").await?;
        same("The article once it is deleted", &self.article_kept()?, &(false, false))
    }

    async fn kept_until_the_tab_closes(&mut self, atlas: &Atlas, fake: &Fake) -> Result<()> {
        let folder = sandbox().ok_or("There is no sandbox")?.join("state/walkthroughs");
        let aside = folder.with_extension("aside");
        fs::rename(&folder, &aside)?;
        fs::write(&folder, "in the way")?;
        self.written(fake, "an article that cannot be saved").await?;
        self.notice_says("The walkthrough could not be saved")?;
        self.read_closed().await?;
        self.read_action(Read::Open(Scope::Commit(atlas.labels.clone())))?;
        self.seen("another commit").await?;
        same("The unsaved article among other changes", &self.article_kept()?, &(false, false))?;
        self.choose(&local(FEATURE), "branch.read")?;
        self.landed("the branch of the unsaved article").await?;
        same("The unsaved article", &self.article_kept()?.0, &true)?;
        self.read_action(Read::Tell(true))?;
        self.landed("the unsaved article").await?;
        self.says(TOLD)?;
        fs::remove_file(&folder)?;
        fs::rename(&aside, &folder)?;
        Ok(())
    }

    fn asked_to_leave(&mut self) -> Result<Option<String>> {
        Ok(self.tab.read_with(self.cx, |tab, _| {
            matches!(tab.ui.prompt.asked(), Some(prompt::Kind::Walkthrough(_))).then(|| prompt::shown(&tab.ui).map(|spec| spec.title)).flatten()
        })?)
    }

    async fn asked_before_it_is_lost(&mut self, dir: &Path, fake: &Fake) -> Result<()> {
        self.on_air(fake, "an article that would be lost").await?;
        self.read_closed().await?;
        let count = self.tab.tabs(self.cx)?.0;
        for (what, title) in [("quitting", "Quit while a walkthrough is being written?"), ("closing the tab", "Close this tab while a walkthrough is being written?")] {
            if what == "quitting" {
                self.cx.update(tabs::quit);
            } else {
                self.action(Action::Tabs(tabs::Action::Close(None)))?;
            }
            self.until(what, |tab| tab.ui.prompt.open()).await?;
            same(&format!("What is asked before {what}"), &self.asked_to_leave()?.as_deref(), &Some(title))?;
            self.key("escape")?;
            self.until("the question answered", |tab| !tab.ui.prompt.open()).await?;
            same(&format!("What is written after not {what}"), &(self.running()?, self.tab.tabs(self.cx)?.0), &(1, count))?;
        }

        let other = Self::sheet(dir, "elsewhere", Remote::Absent)?;
        let (path, root) = (other.root.clone(), other.root.clone());
        self.cx.update(move |cx| tabs::open_elsewhere(path, |_, _| {}, cx));
        self.until("another tab in front", move |tab| tab.repo.as_ref().is_some_and(|repo| repo.root == root)).await?;
        self.action(Action::Tabs(tabs::Action::CloseOthers(None)))?;
        self.until("the tab that stayed", |tab| tab.ui.notices.text().contains("still writing a walkthrough, so it stayed open")).await?;
        self.cx.update(tabs::quit);
        self.until("the tab that is writing in front", |tab| tab.ui.prompt.open()).await?;
        same("What is asked in the tab that is writing", &(self.asked_to_leave()?.as_deref(), self.running()?), &(Some("Quit while a walkthrough is being written?"), 1))?;
        self.key("escape")?;
        self.until("the question put away", |tab| !tab.ui.prompt.open()).await?;
        let count = self.tab.tabs(self.cx)?.0;
        self.action(Action::Tabs(tabs::Action::Close(None)))?;
        self.until("the question before closing", |tab| tab.ui.prompt.open()).await?;
        self.action(Action::Prompt(prompt::Action::Confirm))?;
        self.hung_up(fake, "closing the tab").await?;
        self.until("the tab closed", |tab| tab.ui.reader.runs().is_empty() && !tab.ui.prompt.open()).await?;
        same("The tabs after closing", &self.tab.tabs(self.cx)?.0, &(count - 1))
    }
}
