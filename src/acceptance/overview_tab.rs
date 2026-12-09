use super::collections::Row;
use super::overview::{CALM, stopped};
use super::*;
use crate::{
    collections::{self, Collection},
    commands::Target,
    repos::{self, Page},
    settings::Memory,
    tabs,
};

const FIRST: &str = "The Overview stays first";

fn everyone(kept: &[Collection]) -> Vec<PathBuf> {
    let mut paths: Vec<PathBuf> = kept.iter().flat_map(Collection::paths).filter(|path| path.join(".git").exists()).collect();
    paths.sort();
    paths.dedup();
    paths
}

fn ids(rows: &[Row]) -> Vec<&'static str> {
    rows.iter().map(|row| row.id).collect()
}

fn toggled(path: &Path) -> Result<()> {
    let contents = fs::read_to_string(path)?;
    fs::write(path, if contents == TRAIL { WAYPOINT } else { TRAIL })?;
    Ok(())
}

impl Replay<'_> {
    fn strip_titles(&mut self) -> Result<Vec<String>> {
        Ok(self.cx.update(|cx| tabs::bar_titles(cx))?)
    }

    fn newest(&mut self) -> Result<Option<String>> {
        Ok(self.tab.read_with(self.cx, |tab, _| tab.ui.notices.newest().map(|notice| notice.title.clone()))?)
    }

    async fn arranged(&mut self, description: &str, wanted: (usize, usize), predicate: impl Fn(&Tab) -> bool) -> Result<()> {
        let start = Instant::now();
        loop {
            self.cx.update_window(self.tab.into(), |_, window, cx| window.draw(cx).clear())?;
            let tabs = self.tab.tabs(self.cx)?;
            if tabs == wanted && self.tab.read_with(self.cx, |tab, _| tab.settled() && predicate(tab))? {
                return Ok(());
            }
            if start.elapsed() > Duration::from_secs(10) {
                let titles = self.strip_titles()?;
                let notice = self.newest()?;
                return Err(format!("Timed out waiting for {description}: tabs {tabs:?} titled {titles:?}, newest notice {notice:?}").into());
            }
            self.cx.background_executor().timer(Duration::from_millis(12)).await;
        }
    }

    async fn strip_shows(&mut self, description: &str, wanted: &[&str]) -> Result<()> {
        let start = Instant::now();
        loop {
            self.cx.update_window(self.tab.into(), |_, window, cx| window.draw(cx).clear())?;
            let titles = self.strip_titles()?;
            if titles.get(1..).is_some_and(|rest| rest.iter().map(String::as_str).eq(wanted.iter().copied())) {
                return Ok(());
            }
            if start.elapsed() > Duration::from_secs(10) {
                return Err(format!("Timed out waiting for {description}: the tabs are {titles:?}").into());
            }
            self.cx.background_executor().timer(Duration::from_millis(12)).await;
        }
    }

    fn overview_first(&mut self, after: &str, page: Page) -> Result<()> {
        let first = self.tab.read_tab(self.cx, 0, move |tab, _| tabs::is_overview(tab) && tab.repo.is_none() && tab.ui.repos.page() == page)?;
        if first != Some(true) {
            return Err(format!("After {after} the first tab is not the Overview on {page:?}: {:?}", self.strip_titles()?).into());
        }
        Ok(())
    }

    async fn refused_with(&mut self, description: &str, title: &str) -> Result<()> {
        let wanted = title.to_owned();
        self.during(description, |tab| tab.ui.notices.newest().is_some_and(|notice| notice.title == wanted)).await
    }

    async fn relaunch_with(&mut self, edit: impl FnOnce(&mut serde_json::Value)) -> Result<()> {
        let state = storage::override_directory().ok_or("No state folder for the replay")?;
        self.cx.update(|cx| settings::flush(cx))?;
        let path = state.join("state.json");
        let mut memory: serde_json::Value = serde_json::from_slice(&fs::read(&path)?)?;
        edit(&mut memory);
        fs::write(&path, serde_json::to_vec(&memory)?)?;
        let old = self.tab;
        self.cx.update(|cx| settings::load(storage::override_directory(), cx))?;
        self.tab = tabs::Front(self.cx.update(|cx| {
            cx.open_window(hidden(cx), |window, cx| {
                cx.new(|cx| {
                    let mut desk = tabs::Workspace::new(window, cx, None);
                    desk.launch(None, window, cx);
                    desk
                })
            })
        })??);
        old.update(self.cx, |_, window, _| window.remove_window())?;
        Ok(())
    }

    fn pinned_memory(&mut self) -> Result<serde_json::Value> {
        let state = storage::override_directory().ok_or("No state folder for the replay")?;
        self.cx.update(|cx| settings::flush(cx))?;
        let memory: serde_json::Value = serde_json::from_slice(&fs::read(state.join("state.json"))?)?;
        Ok(memory["overview"].clone())
    }

    pub(super) async fn overview_tab(&mut self, cedar: &Path, larch: &Path, rowan: &Path) -> Result<()> {
        self.start("OVW27");
        self.arranged("the Overview first, then Rowan and Larch", (3, 0), tabs::is_overview).await?;
        let label = self.tab.read_with(self.cx, |tab, cx| repos::label(&tab.ui, cx))?;
        let titles = self.strip_titles()?;
        if titles != [format!("{} — {label}", repos::HEADING), "Rowan".to_owned(), "Larch".to_owned()] {
            return Err(format!("The Window menu lists {titles:?}").into());
        }
        let pinned = self.menu_of(Target::Tab(0))?;
        let offered = ids(&pinned);
        if !offered.contains(&"overview.close") || ["tab.close", "tab.rename", "tab.move-left", "tab.move-right"].iter().any(|id| offered.contains(id)) {
            return Err(format!("The Overview's tab menu offers {offered:?}").into());
        }
        let second = self.menu_of(Target::Tab(1))?;
        let offered = ids(&second);
        let left = second.iter().find(|row| row.id == "tab.move-left").and_then(|row| row.disabled.clone());
        if offered.contains(&"overview.close") || !offered.contains(&"tab.close") || !offered.contains(&"tab.rename") || left.as_deref() != Some(FIRST) {
            return Err(format!("Rowan's tab menu offers {offered:?} with Move left {left:?}").into());
        }
        self.action(Action::Tabs(tabs::Action::Close(Some(0))))?;
        self.refused_with("closing the Overview's tab refused", tabs::PINNED).await?;
        self.action(Action::Tabs(tabs::Action::Close(None)))?;
        self.action(Action::Tabs(tabs::Action::Shift(Some(1), -1)))?;
        self.refused_with("moving Rowan before the Overview refused", FIRST).await?;
        self.action(Action::Tabs(tabs::Action::Move { from: 2, to: 0 }))?;
        self.pause(Duration::from_millis(100)).await?;
        let titles_now = self.strip_titles()?;
        if titles_now != titles || self.tab.tabs(self.cx)? != (3, 0) {
            return Err(format!("Closing or moving the Overview left {titles_now:?}").into());
        }
        self.action(Action::Tabs(tabs::Action::CloseOthers(Some(2))))?;
        self.arranged("Rowan closed and the Overview kept", (2, 1), |tab| tab.ui.repo == "Larch").await?;
        let page = self.tab.read_tab(self.cx, 0, |tab, _| tab.ui.repos.page())?.ok_or("No first tab")?;
        self.overview_first("closing the other tabs", page)?;
        self.key("ctrl-cmd-o")?;
        self.arranged("the Overview in front", (2, 0), tabs::is_overview).await?;
        self.key("cmd-1")?;
        self.arranged("Cmd-1 showing Larch, the first repository tab", (2, 1), |tab| tab.ui.repo == "Larch").await?;
        self.key("cmd-2")?;
        self.refused_with("Cmd-2 with one repository tab", "There is no tab 2").await?;
        let rows = self.cx.update(|cx| tabs::bar_rows(cx).len())?;
        if rows != 2 {
            return Err(format!("The Window menu holds {rows} rows for two tabs").into());
        }
        self.cx.update_window(self.tab.into(), |_, window, cx| window.dispatch_action(Box::new(tabs::ShowPinned), cx))?;
        self.arranged("the Overview from the Window menu", (2, 0), tabs::is_overview).await?;
        self.pass();
        self.overview_keys(cedar, larch, rowan).await
    }

    async fn overview_keys(&mut self, cedar: &Path, larch: &Path, rowan: &Path) -> Result<()> {
        self.start("OVW28");
        let kept = self.kept_now()?;
        let first = kept.first().map(|collection| collection.id).ok_or("No collection is kept")?;
        let watched = everyone(&kept);
        self.key("cmd-1")?;
        self.arranged("Larch in front", (2, 1), |tab| tab.ui.repo == "Larch").await?;
        let close = self.menu_of(Target::Tab(0))?.into_iter().find(|row| row.id == "overview.close").and_then(|row| row.action);
        self.action(close.ok_or("The Overview's tab cannot be closed from its menu")?)?;
        self.arranged("the Overview closed from its tab's menu", (1, 0), |tab| tab.ui.repo == "Larch").await?;
        self.until_overview("the status checks stopped", |_, model, _| stopped(model)).await?;
        self.key("ctrl-cmd-o")?;
        self.arranged("Ctrl-Cmd-O made the Overview on the first collection", (2, 0), move |tab| {
            tabs::is_overview(tab) && tab.ui.repos.page() == Page::Collection(first)
        })
        .await?;
        self.calm("every collection watched", |model| model.cache().running() && watched.iter().all(|path| model.watched().contains(path))).await?;
        self.key("ctrl-cmd-o")?;
        self.arranged("Ctrl-Cmd-O back to Larch", (2, 1), |tab| tab.ui.repo == "Larch").await?;
        self.key("ctrl-cmd-o")?;
        self.arranged("Ctrl-Cmd-O showing the Overview", (2, 0), tabs::is_overview).await?;
        self.action(Action::Run("tab.new"))?;
        self.arranged("a new tab", (3, 2), |tab| tab.repo.is_none() && !tabs::is_overview(tab)).await?;
        self.key("ctrl-cmd-o")?;
        self.arranged("the Overview over the new tab", (3, 0), tabs::is_overview).await?;
        self.key("ctrl-cmd-o")?;
        self.arranged("back to the new tab rather than the first", (3, 2), |tab| tab.repo.is_none() && !tabs::is_overview(tab)).await?;
        let rows = self.palette_choose("overview", |row| row.id == "overview.show").await?;
        if !rows.iter().any(|row| row.id == "overview.show" && row.title == repos::HEADING) {
            return Err(format!("The palette offers {:?}", rows.iter().map(|row| &row.title).collect::<Vec<_>>()).into());
        }
        self.arranged("the Overview from the palette", (3, 0), tabs::is_overview).await?;
        self.action(Action::Tabs(tabs::Action::Close(Some(2))))?;
        self.arranged("the new tab closed", (2, 0), tabs::is_overview).await?;
        self.pass();

        self.start("OVW29");
        self.action(Action::Repos(repos::Action::Close))?;
        self.arranged("the Overview closed", (1, 0), |tab| tab.ui.repo == "Larch").await?;
        self.key("alt-cmd-o")?;
        self.arranged("Alt-Cmd-O made the Overview on the Library", (2, 0), |tab| {
            tabs::is_overview(tab) && tab.ui.repos.page() == Page::Library(None)
        })
        .await?;
        self.action(Action::Repos(repos::Action::Show(Page::Collection(first))))?;
        self.until("the first collection shown", move |tab| tab.ui.repos.page() == Page::Collection(first)).await?;
        self.key("alt-cmd-o")?;
        self.until("Alt-Cmd-O on the Overview showing the Library", |tab| tab.ui.repos.page() == Page::Library(None)).await?;
        self.key("cmd-1")?;
        self.arranged("Larch in front", (2, 1), |tab| tab.ui.repo == "Larch").await?;
        self.key("alt-cmd-o")?;
        self.arranged("Alt-Cmd-O from Larch showing the Library", (2, 0), |tab| {
            tabs::is_overview(tab) && tab.ui.repos.page() == Page::Library(None)
        })
        .await?;
        self.pass();
        self.overview_reuse(cedar, first, larch, rowan).await
    }

    async fn overview_reuse(&mut self, cedar: &Path, first: u64, larch: &Path, rowan: &Path) -> Result<()> {
        self.start("OVW30");
        let base = cedar.parent().ok_or("Cedar has no folder")?.to_owned();
        let spruce = init(&base, "Spruce")?;
        record(&spruce, "trail.txt", TRAIL, "Plant Spruce")?;
        let fir = init(&base, "Fir")?;
        record(&fir, "trail.txt", TRAIL, "Plant Fir")?;
        let page = Page::Library(None);
        self.action(Action::Tabs(tabs::Action::Reopen))?;
        self.arranged("Rowan reopened beside the Overview", (3, 1), |tab| tab.ui.repo == "Rowan").await?;
        self.overview_first("reopening a closed tab", page)?;
        self.key("ctrl-cmd-o")?;
        self.arranged("the Overview in front", (3, 0), tabs::is_overview).await?;
        self.open(&spruce)?;
        self.arranged("Spruce opened in a new tab", (4, 3), |tab| tab.ui.repo == "Spruce").await?;
        self.overview_first("opening a repository from the Overview", page)?;
        self.key("ctrl-cmd-o")?;
        self.arranged("the Overview in front", (4, 0), tabs::is_overview).await?;
        let handed = fir.clone();
        self.cx.update(move |cx| {
            tabs::ask(cx, tabs::Request::Handed(handed));
        })?;
        self.arranged("Fir handed over in a new tab", (5, 4), |tab| tab.ui.repo == "Fir").await?;
        self.overview_first("a folder handed over", page)?;
        self.key("ctrl-cmd-o")?;
        self.arranged("the Overview in front", (5, 0), tabs::is_overview).await?;
        let address = text_of(&base.join("origins/Alder.git"))?;
        self.cx.update(move |cx| {
            tabs::ask(cx, tabs::Request::Clone(address));
        })?;
        self.arranged("the linked clone in a new tab", (6, 5), |tab| tab.repo.is_none() && tab.ui.cloning.linked()).await?;
        self.overview_first("a clone link", page)?;
        let cloning = self.tab.read_tab(self.cx, 0, |tab, _| tab.ui.cloning.open())?;
        if cloning != Some(false) {
            return Err("The clone link opened its dialog over the Overview".into());
        }
        self.action(Action::Clone(crate::clone::Action::Close))?;
        self.action(Action::Tabs(tabs::Action::Close(None)))?;
        self.arranged("the clone's tab closed", (5, 4), |tab| tab.ui.repo == "Fir").await?;
        self.key("ctrl-cmd-o")?;
        self.arranged("the Overview in front", (5, 0), tabs::is_overview).await?;
        self.action(Action::Repos(repos::Action::Unfocus))?;
        self.key("down")?;
        let listed = self.tab.read_with(self.cx, |tab, cx| repos::rows(&tab.ui, cx).first().map(|row| row.path.clone()))?;
        let focus = self.tab.read_with(self.cx, |tab, _| tab.ui.repos.focus().map(Path::to_path_buf))?;
        if listed.is_none() || focus != listed {
            return Err(format!("The down arrow focused {focus:?}, not the first row {listed:?}").into());
        }
        self.action(Action::Repos(repos::Action::Focus(spruce.clone())))?;
        self.key("enter")?;
        self.arranged("Return bringing Spruce's tab", (5, 3), |tab| tab.ui.repo == "Spruce").await?;
        let kept = self.tab.read_tab(self.cx, 0, |tab, _| tab.ui.repos.focus().map(Path::to_path_buf))?;
        if kept != Some(Some(spruce.clone())) {
            return Err(format!("The Overview's focus became {kept:?}").into());
        }
        self.overview_first("Return on a focused row", page)?;
        self.action(Action::Tabs(tabs::Action::CloseRight(Some(2))))?;
        self.arranged("the tabs after Larch closed", (3, 2), |tab| tab.ui.repo == "Larch").await?;
        self.overview_first("closing the tabs to the right", page)?;
        self.pass();
        self.overview_restored(first, larch, rowan, &spruce, &base).await
    }

    async fn overview_restored(&mut self, first: u64, larch: &Path, rowan: &Path, spruce: &Path, base: &Path) -> Result<()> {
        self.start("OVW31");
        let state = storage::override_directory().ok_or("No state folder for the replay")?;
        let members = self.kept_now()?.into_iter().find(|collection| collection.id == first).map(|collection| collection.paths()).unwrap_or_default();
        self.key("ctrl-cmd-o")?;
        self.arranged("the Overview in front", (3, 0), tabs::is_overview).await?;
        self.action(Action::Repos(repos::Action::Show(Page::Collection(first))))?;
        self.until("the first collection shown", move |tab| tab.ui.repos.page() == Page::Collection(first)).await?;
        let remembered = self.pinned_memory()?;
        if remembered != json!({"shown": "collection", "collection": first, "front": true}) {
            return Err(format!("state.json remembers the Overview as {remembered}").into());
        }
        self.relaunch_with(|_| {}).await?;
        self.arranged("the Overview restored in front on its collection", (3, 0), move |tab| {
            tabs::is_overview(tab) && tab.ui.repos.page() == Page::Collection(first)
        })
        .await?;
        self.strip_shows("Rowan and Larch reopened after the Overview", &["Rowan", "Larch"]).await?;
        self.calm("the restored Overview watching its collection", |model| {
            model.cache().running() && members.iter().filter(|path| path.join(".git").exists()).all(|path| model.watched().contains(path))
        })
        .await?;
        self.key("cmd-2")?;
        self.arranged("Larch in front", (3, 2), |tab| tab.ui.repo == "Larch").await?;
        let remembered = self.pinned_memory()?;
        if remembered["front"] != json!(false) {
            return Err(format!("With Larch in front state.json remembers the Overview as {remembered}").into());
        }
        self.relaunch_with(|memory| memory["overview"] = json!({"shown": "library", "front": false})).await?;
        self.arranged("Larch in front with the Overview behind on the Library", (3, 2), |tab| tab.ui.repo == "Larch").await?;
        self.overview_first("a relaunch with the Library remembered", Page::Library(None))?;
        self.calm("the Overview behind still watching", |model| model.cache().running() && model.watched().contains(&rowan.to_path_buf())).await?;
        self.relaunch_with(|memory| {
            if let Some(memory) = memory.as_object_mut() {
                memory.remove("overview");
            }
        })
        .await?;
        self.arranged("no Overview without it in state.json", (2, 1), |tab| tab.ui.repo == "Larch").await?;
        if self.cx.update(|cx| tabs::pinned(cx))? {
            return Err("The relaunch made an Overview that state.json did not hold".into());
        }
        self.until_overview("the status checks stopped with no Overview", |_, model, _| stopped(model)).await?;
        self.cx.update(|cx| settings::flush(cx))?;
        if settings::reload(&state).overview.is_some() {
            return Err("state.json remembers an Overview that is not open".into());
        }
        self.pass();
        self.overview_engine(larch, rowan, spruce, base).await
    }

    async fn overview_engine(&mut self, larch: &Path, rowan: &Path, spruce: &Path, base: &Path) -> Result<()> {
        self.start("OVW32");
        let edited = larch.join("trail.txt");
        let before = self.overview_read(|_, model, _| model.cache().processes())?;
        let paths = vec![larch.to_owned()];
        let pines = self.cx.update(move |cx| {
            let mut made = Err("FastKraken could not keep the collection".to_owned());
            Memory::update(cx, |memory| made = collections::make(&mut memory.collections, collections::seed(), "Pines", None, &paths));
            made
        })??;
        self.key("cmd-1")?;
        self.arranged("Rowan in front", (2, 0), |tab| tab.ui.repo == "Rowan").await?;
        self.action(Action::Collections(collections::Action::AddTo(pines, Some(0))))?;
        self.collection_notice("Added Rowan to Pines").await?;
        toggled(&edited)?;
        self.pause(CALM * 2).await?;
        let after = self.overview_read(|_, model, _| (model.cache().processes(), stopped(model)))?;
        if after != (before, true) {
            return Err(format!("With no Overview the collections led to checks: {before} then {after:?}").into());
        }
        self.key("ctrl-cmd-o")?;
        self.arranged("the Overview made again", (3, 0), tabs::is_overview).await?;
        self.calm("watching once the Overview exists", |model| {
            model.cache().running() && model.watched().contains(&larch.to_path_buf()) && model.watched().contains(&rowan.to_path_buf()) && model.armed() && model.listening()
        })
        .await?;
        self.action(Action::Repos(repos::Action::Show(Page::Library(None))))?;
        self.until_overview("Spruce checked on the Library but not watched", |_, model, _| {
            model.cache().record(spruce).is_some_and(|record| record.summary().is_some() && !record.live) && !model.watched().contains(&spruce.to_path_buf())
        })
        .await?;
        let notes = self.overview_read(|_, model, _| model.cache().record(spruce).map(|record| record.notes(Instant::now(), model.pace())).unwrap_or_default())?;
        if !notes.iter().any(|note| note.starts_with("Not watched live: the Library is checked each time it is shown")) {
            return Err(format!("Spruce's row notes {notes:?}").into());
        }
        self.key("ctrl-cmd-o")?;
        self.arranged("Rowan in front with the Overview behind", (3, 1), |tab| tab.ui.repo == "Rowan").await?;
        let close = self.menu_of(Target::Tab(0))?.into_iter().find(|row| row.id == "overview.close").and_then(|row| row.action);
        self.action(close.ok_or("The Overview's tab cannot be closed from its menu")?)?;
        self.arranged("the Overview closed from behind", (2, 0), |tab| tab.ui.repo == "Rowan").await?;
        let listed = [larch.to_owned(), rowan.to_owned()];
        self.stops_watching("closing the Overview from its tab's menu", &edited, &listed).await?;
        self.pass();
        self.overview_empty(larch, rowan, pines, base).await
    }

    async fn overview_empty(&mut self, larch: &Path, rowan: &Path, pines: u64, base: &Path) -> Result<()> {
        self.start("OVW33");
        let suggest = base.join("suggest");
        for folder in ["trio", "pair"] {
            fs::create_dir_all(suggest.join(folder))?;
        }
        let suggest = fs::canonicalize(&suggest)?;
        let trio = suggest.join("trio");
        let mut planted = Vec::new();
        for (folder, name) in [("trio", "oak"), ("trio", "ash"), ("trio", "elm"), ("pair", "yew"), ("pair", "box")] {
            planted.push(init(&suggest.join(folder), name)?);
        }
        planted.push(init(&suggest, "lone")?);
        let saved = self.kept_now()?;
        self.cx.update(|cx| Memory::update(cx, |memory| memory.collections.clear()))?;
        self.key("ctrl-cmd-o")?;
        self.arranged("the Overview on its start page with no collection", (3, 0), |tab| {
            tabs::is_overview(tab) && tab.ui.repos.page() == Page::New
        })
        .await?;
        self.action(Action::Repos(repos::Action::UseProjects(suggest.clone())))?;
        self.until("the projects folder searched from the start page", |tab| {
            tab.ui.repos.page() == Page::New && !tab.ui.repos.scanning() && tab.ui.repos.found().len() == planted.len()
        })
        .await?;
        let found = self.tab.read_with(self.cx, |tab, _| tab.ui.repos.found().to_vec())?;
        if repos::suggestions(&suggest, &found, &[]) != [(trio.clone(), 3)] {
            return Err(format!("The start page suggests {:?} from {found:?}", repos::suggestions(&suggest, &found, &[])).into());
        }
        self.action(Action::Collections(collections::Action::FolderChosen(trio.clone())))?;
        let (title, lines, named) = self.name_prompt().await?;
        let said = format!("It holds the 3 repositories found within three folders of {}. Repositories cloned there later join it too.", collections::homely(&trio));
        if title != "New collection" || named != "trio" || lines != [said] {
            return Err(format!("Adding the suggested folder asked {title:?} {lines:?} with {named:?}").into());
        }
        self.name_it("Trio").await?;
        self.collection_notice("Created the collection Trio").await?;
        let made = self.kept_now()?.into_iter().find(|collection| collection.name == "Trio").map(|collection| collection.id).ok_or("Trio was not kept")?;
        self.until("Trio shown in the Overview", move |tab| tab.ui.repos.page() == Page::Collection(made)).await?;
        let linked: Vec<PathBuf> = self.kept_now()?.iter().filter_map(Collection::folder).collect();
        if !repos::suggestions(&suggest, &found, &linked).is_empty() {
            return Err(format!("A linked folder is still suggested: {linked:?}").into());
        }
        self.action(Action::Collections(collections::Action::Delete(made)))?;
        self.collection_notice("Deleted the collection Trio").await?;
        self.action(Action::Repos(repos::Action::Show(Page::New)))?;
        self.until("the start page again", |tab| tab.ui.repos.page() == Page::New).await?;
        self.action(Action::Collections(collections::Action::FromTabs))?;
        let (_, lines, named) = self.name_prompt().await?;
        if named != "Open tabs" || lines != ["It holds the 2 repositories open in tabs."] {
            return Err(format!("Use open tabs asked {lines:?} with {named:?}").into());
        }
        self.name_it("Open tabs").await?;
        self.collection_notice("Created the collection Open tabs").await?;
        let tabbed = self.kept_now()?.into_iter().find(|collection| collection.name == "Open tabs").ok_or("Open tabs was not kept")?;
        let mut wanted = vec![larch.to_owned(), rowan.to_owned()];
        wanted.sort();
        let mut held = tabbed.paths();
        held.sort();
        if held != wanted {
            return Err(format!("Use open tabs kept {held:?}").into());
        }
        self.until("Open tabs shown in the Overview", move |tab| tab.ui.repos.page() == Page::Collection(tabbed.id)).await?;
        self.action(Action::Repos(repos::Action::Show(Page::New)))?;
        self.until("the start page once more", |tab| tab.ui.repos.page() == Page::New).await?;
        self.action(Action::Repos(repos::Action::Show(Page::Library(None))))?;
        let oak = planted[0].clone();
        self.until("the Library listing the projects folder", move |tab| tab.ui.repos.page() == Page::Library(None)).await?;
        let listed = self.tab.read_with(self.cx, move |tab, cx| repos::rows(&tab.ui, cx).iter().any(|row| row.path == oak))?;
        if !listed {
            return Err("Choose repositories did not list the projects folder".into());
        }
        self.cx.update(move |cx| Memory::update(cx, |memory| memory.collections = saved.into_iter().filter(|collection| collection.id != pines).collect()))?;
        self.pass();
        Ok(())
    }
}

fn text_of(path: &Path) -> Result<String> {
    path.to_str().map(str::to_owned).ok_or_else(|| "The sandbox path is not UTF-8".into())
}
