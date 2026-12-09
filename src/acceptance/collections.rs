use super::*;
use crate::{
    collections::{self, Collection},
    commands::{self, Target},
    notice,
    overview::{Overview, Pace, Place},
    prompt,
    repos::{self, Section},
};
use serde_json::Value;

pub(super) struct Row {
    pub(super) id: &'static str,
    pub(super) title: String,
    pub(super) disabled: Option<String>,
    pub(super) action: Option<Action>,
    pub(super) check: Option<bool>,
    children: Vec<Row>,
}

fn row(entry: commands::Entry) -> Row {
    Row {
        id: entry.id,
        title: entry.title,
        disabled: entry.disabled,
        action: entry.action,
        check: entry.check,
        children: entry.children.into_iter().map(row).collect(),
    }
}

fn kept(cx: &App) -> Vec<Collection> {
    settings::memory(cx).map(|memory| memory.collections.clone()).unwrap_or_default()
}

fn sorted(paths: &[&Path]) -> Vec<PathBuf> {
    let mut paths: Vec<PathBuf> = paths.iter().map(|path| path.to_path_buf()).collect();
    paths.sort();
    paths
}

fn sorted_paths(collection: &Collection) -> Vec<PathBuf> {
    let mut paths = collection.paths();
    paths.sort();
    paths
}

fn listed(model: &Overview) -> Vec<PathBuf> {
    let mut paths = model.cache().listed_paths().to_vec();
    paths.sort();
    paths
}

fn checked(model: &Overview, paths: &[PathBuf]) -> bool {
    paths.iter().all(|path| model.cache().record(path).is_some_and(|record| record.summary().is_some()))
}

fn raw(path: &Path) -> Value {
    Value::from(path.as_os_str().as_encoded_bytes().to_vec())
}

impl Replay<'_> {
    pub(super) fn kept_now(&mut self) -> Result<Vec<Collection>> {
        Ok(self.cx.update(|cx| kept(cx))?)
    }

    fn collection_named(&mut self, name: &str) -> Result<Collection> {
        let found = self.kept_now()?.into_iter().find(|collection| collection.name == name);
        found.ok_or_else(|| format!("No collection is called {name}").into())
    }

    fn collection_id(&mut self, id: u64) -> Result<Collection> {
        let found = self.kept_now()?.into_iter().find(|collection| collection.id == id);
        found.ok_or_else(|| format!("The collection {id} is gone").into())
    }

    pub(super) async fn name_prompt(&mut self) -> Result<(String, Vec<String>, String)> {
        self.during("the collection name prompt", |tab| {
            matches!(tab.ui.prompt.asked(), Some(prompt::Kind::Collections(_))) && tab.ui.prompt.field().is_some()
        })
        .await?;
        Ok(self.tab.read_with(self.cx, |tab, cx| {
            let text = tab.ui.prompt.field().map(|field| field.read(cx).text().to_owned()).unwrap_or_default();
            prompt::shown(&tab.ui).map(|spec| (spec.title, spec.lines, text)).unwrap_or_default()
        })?)
    }

    fn type_name(&mut self, text: &str) -> Result<Option<String>> {
        let typed = text.to_owned();
        self.tab.update(self.cx, move |tab, _, cx| {
            if let Some(field) = tab.ui.prompt.field().cloned() {
                field.update(cx, |field, cx| field.set_text(&typed, cx));
            }
        })?;
        Ok(self.tab.read_with(self.cx, |tab, cx| {
            let text = tab.ui.prompt.field().map(|field| field.read(cx).text().to_owned()).unwrap_or_default();
            prompt::shown(&tab.ui).and_then(|spec| spec.field.and_then(|field| (field.validate)(&text, &tab.ui)))
        })?)
    }

    pub(super) async fn name_it(&mut self, text: &str) -> Result<()> {
        if let Some(problem) = self.type_name(text)? {
            return Err(format!("The name {text:?} was refused: {problem}").into());
        }
        self.action(Action::Prompt(prompt::Action::Confirm))?;
        self.during("the name prompt closed", |tab| !tab.ui.prompt.open()).await
    }

    async fn refused_name(&mut self, text: &str, wanted: &str) -> Result<()> {
        let problem = self.type_name(text)?;
        if problem.as_deref() != Some(wanted) {
            return Err(format!("The name {text:?} gave {problem:?}, not {wanted:?}").into());
        }
        let before = self.kept_now()?.len();
        self.action(Action::Prompt(prompt::Action::Confirm))?;
        self.pause(Duration::from_millis(100)).await?;
        let open = self.tab.read_with(self.cx, |tab, _| tab.ui.prompt.open())?;
        if !open || self.kept_now()?.len() != before {
            return Err(format!("The refused name {text:?} was taken anyway").into());
        }
        Ok(())
    }

    pub(super) async fn collection_notice(&mut self, title: &str) -> Result<(u64, String, Vec<String>)> {
        let wanted = title.to_owned();
        self.during(&format!("the notice {title:?}"), |tab| tab.ui.notices.items().iter().any(|notice| notice.title == wanted)).await?;
        let wanted = title.to_owned();
        let found = self.tab.read_with(self.cx, move |tab, _| {
            tab.ui.notices.items().iter().rev().find(|notice| notice.title == wanted).map(|notice| {
                (notice.id, notice.detail.clone(), notice.actions.iter().map(|(label, _)| label.to_string()).collect())
            })
        })?;
        found.ok_or_else(|| format!("The notice {title:?} went").into())
    }

    pub(super) fn menu_of(&mut self, target: Target) -> Result<Vec<Row>> {
        Ok(self.tab.read_with(self.cx, move |tab, cx| commands::menu(&tab.ui, &target, cx).into_iter().map(row).collect())?)
    }

    pub(super) async fn palette_choose(&mut self, query: &str, wanted: impl Fn(&Row) -> bool) -> Result<Vec<Row>> {
        self.key("cmd-p")?;
        self.until("the palette open", |tab| tab.ui.palette.open()).await?;
        let typed = query.to_owned();
        self.tab.update(self.cx, move |tab, _, cx| tab.ui.palette.field.update(cx, |field, cx| field.set_text(&typed, cx)))?;
        let rows: Vec<Row> = self.tab.read_with(self.cx, |tab, cx| crate::palette::rows(&tab.ui, cx).into_iter().map(row).collect())?;
        match rows.iter().position(|row| wanted(row) && row.disabled.is_none()) {
            Some(index) => self.action(Action::Palette(crate::palette::Action::Choose(Some(index))))?,
            None => self.key("escape")?,
        }
        self.until("the palette closed", |tab| !tab.ui.palette.open()).await?;
        Ok(rows)
    }

    async fn shown_with(&mut self, description: &str, id: Option<u64>, members: &[PathBuf]) -> Result<()> {
        let mut wanted = members.to_vec();
        wanted.sort();
        self.until(description, |tab| tab.ui.repos.open && tab.ui.repos.shown() == id).await?;
        let calmed = self
            .calm(description, |model| {
                let listed = model.cache().listed_paths();
                wanted.iter().all(|path| {
                    listed.contains(path) && model.watched().contains(path) && model.cache().record(path).is_some_and(|record| record.live)
                }) && checked(model, &wanted)
            })
            .await;
        if let Err(error) = calmed {
            let state = self.overview_read(|_, model, _| {
                let listed = model.cache().listed_paths();
                let states: Vec<(String, bool, bool, bool, bool)> = wanted
                    .iter()
                    .map(|path| {
                        let record = model.cache().record(path);
                        (
                            path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default(),
                            listed.contains(path),
                            model.watched().contains(path),
                            record.is_some_and(|record| record.live),
                            record.is_some_and(|record| record.summary().is_some()),
                        )
                    })
                    .collect();
                format!("{states:?}, settled {}, pending {}, watched {}", model.settled(), model.cache().pending(), model.watched().len())
            })?;
            return Err(format!("{error}: {state}").into());
        }
        Ok(())
    }

    pub(super) async fn collections(&mut self, dir: &Path, larch: &Path, rowan: &Path) -> Result<()> {
        self.start("OVW14");
        let cedar = dir.join("overview/cedar");
        for folder in ["team/deep/er", "docs"] {
            fs::create_dir_all(cedar.join(folder))?;
        }
        fs::write(cedar.join("docs/readme.txt"), NOTE)?;
        let cedar = fs::canonicalize(&cedar)?;
        let api = init(&cedar, "api")?;
        record(&api, "trail.txt", TRAIL, "Start the api")?;
        let web = init(&cedar, "web")?;
        record(&web, "trail.txt", TRAIL, "Start the web")?;
        let auth = init(&cedar.join("team"), "auth")?;
        record(&auth, "trail.txt", TRAIL, "Start auth")?;
        let far = init(&cedar.join("team/deep/er"), "far")?;
        record(&far, "trail.txt", TRAIL, "Start far down")?;
        self.until("Rowan open in the only tab", |tab| tab.ui.repo == "Rowan").await?;
        let homely = collections::homely(&cedar);
        self.action(Action::Collections(collections::Action::FolderChosen(cedar.clone())))?;
        let (title, lines, text) = self.name_prompt().await?;
        let said = format!("It holds the 3 repositories found within three folders of {homely}. Repositories cloned there later join it too.");
        if title != "New collection" || text != "cedar" || lines != [said] {
            return Err(format!("Making a collection from the folder asked {title:?} {lines:?} with {text:?}").into());
        }
        self.name_it("Cedar platform").await?;
        let made = self.collection_named("Cedar platform")?;
        if made.folder() != Some(cedar.clone()) || made.paths() != [api.clone(), auth.clone(), web.clone()] || !made.hidden.is_empty() {
            return Err(format!("The folder made {made:?}").into());
        }
        let (notice, detail, offers) = self.collection_notice("Created the collection Cedar platform").await?;
        if detail != format!("It holds 3 repositories from {homely}. Repositories cloned there later join it.") || offers != ["Show"] {
            return Err(format!("Making Cedar platform said {detail:?} offering {offers:?}").into());
        }
        self.action(Action::Notice(notice::Action::Take(notice, 0)))?;
        let members = made.paths();
        self.shown_with("Cedar platform shown in the Overview", Some(made.id), &members).await?;
        let tabs = self.tab.tabs(self.cx)?;
        let rows = self.tab.read_with(self.cx, |tab, cx| repos::rows(&tab.ui, cx))?;
        let paths: Vec<PathBuf> = rows.iter().map(|row| row.path.clone()).collect();
        let section = Section::Collection("Cedar platform".to_owned());
        if tabs != (2, 0) || paths != members || rows.iter().any(|row| row.section != section) {
            return Err(format!("Show led to {tabs:?} tabs listing {paths:?}").into());
        }
        self.pass();

        self.start("OVW15");
        self.action(Action::Collections(collections::Action::Show(None)))?;
        self.until("the Library with the live folder searched", |tab| {
            tab.ui.repos.open && tab.ui.repos.shown().is_none() && !tab.ui.repos.scanning() && tab.ui.repos.found().len() == 2
        })
        .await?;
        let state = |replay: &mut Self| -> Result<Option<String>> {
            Ok(replay.tab.read_with(replay.cx, |tab, cx| {
                let command = commands::find("collection.from-ticked")?;
                commands::entry(command, &tab.ui, &Target::Repo, cx).map(|entry| entry.disabled.unwrap_or_default())
            })?)
        };
        let unticked = state(self)?;
        self.action(Action::Repos(repos::Action::Pick(larch.to_owned())))?;
        self.action(Action::Repos(repos::Action::Pick(rowan.to_owned())))?;
        let ticked = state(self)?;
        if unticked.as_deref() != Some("Tick the repositories for the collection first") || ticked.as_deref() != Some("") {
            return Err(format!("New collection from ticked was {unticked:?} and then {ticked:?}").into());
        }
        self.action(Action::Run("collection.from-ticked"))?;
        let (_, lines, text) = self.name_prompt().await?;
        if text != "New collection" || lines != ["It holds the 2 repositories you ticked."] {
            return Err(format!("The ticked rows asked {lines:?} with {text:?}").into());
        }
        self.refused_name("  cedar   PLATFORM ", "Another collection is already called Cedar platform.").await?;
        self.refused_name(&"Ridge ".repeat(11), "Use at most 60 characters.").await?;
        self.name_it("  Trees\tof the   ridge ").await?;
        let trees = self.collection_named("Trees of the ridge")?;
        if sorted_paths(&trees) != sorted(&[larch, rowan]) || trees.folder.is_some() {
            return Err(format!("The ticked rows made {trees:?}").into());
        }
        let (_, detail, offers) = self.collection_notice("Created the collection Trees of the ridge").await?;
        if detail != "It holds 2 repositories." || !offers.is_empty() {
            return Err(format!("Making Trees of the ridge said {detail:?} offering {offers:?}").into());
        }
        self.shown_with("the manager on Trees of the ridge", Some(trees.id), &trees.paths()).await?;
        if !self.tab.read_with(self.cx, |tab, _| tab.ui.repos.picked().is_empty())? {
            return Err("The ticks stayed after the collection was shown".into());
        }
        self.pass();

        self.start("OVW16");
        let menu = self.menu_of(Target::Tab(1))?;
        let from_tabs = menu.iter().find(|row| row.id == "collection.from-tabs");
        let add = menu.iter().find(|row| row.id == "collection.add");
        let choices: Vec<(String, Option<String>)> =
            add.map(|add| add.children.iter().map(|child| (child.title.clone(), child.disabled.clone())).collect()).unwrap_or_default();
        let wanted = [
            ("Cedar platform".to_owned(), None),
            ("Trees of the ridge".to_owned(), Some("Rowan is already in Trees of the ridge".to_owned())),
            ("New collection…".to_owned(), None),
        ];
        if from_tabs.is_none_or(|row| row.disabled.is_some()) || add.is_none_or(|row| row.title != "Add to collection") || choices != wanted {
            return Err(format!("Rowan's tab menu offers {choices:?}").into());
        }
        self.action(Action::Run("tab.new"))?;
        self.until("a third tab", |tab| tab.ui.repo.is_empty() && !tab.ui.repos.open).await?;
        self.open(larch)?;
        self.until("Larch open in the third tab", |tab| tab.ui.repo == "Larch").await?;
        let menu = self.menu_of(Target::Tab(2))?;
        let from_tabs = menu.into_iter().find(|row| row.id == "collection.from-tabs").and_then(|row| row.action);
        self.action(from_tabs.ok_or("Larch's tab menu cannot make a collection from the open tabs")?)?;
        let (_, lines, text) = self.name_prompt().await?;
        if text != "Open tabs" || lines != ["It holds the 2 repositories open in tabs."] {
            return Err(format!("The open tabs asked {lines:?} with {text:?}").into());
        }
        self.name_it("Open tabs").await?;
        let open = self.collection_named("Open tabs")?;
        if sorted_paths(&open) != sorted(&[larch, rowan]) {
            return Err(format!("The open tabs made {open:?}").into());
        }
        let (_, _, offers) = self.collection_notice("Created the collection Open tabs").await?;
        if offers != ["Show"] {
            return Err(format!("Making Open tabs offered {offers:?}").into());
        }
        let rows = self.palette_choose("from open tabs", |row| row.id == "collection.from-tabs").await?;
        if !rows.iter().any(|row| row.id == "collection.from-tabs" && row.disabled.is_none()) {
            return Err("The palette cannot make a collection from the open tabs".into());
        }
        let (_, _, text) = self.name_prompt().await?;
        if text != "Open tabs 2" {
            return Err(format!("A second collection of the open tabs was offered the name {text:?}").into());
        }
        self.action(Action::Prompt(prompt::Action::Cancel))?;
        self.during("the second name prompt cancelled", |tab| !tab.ui.prompt.open()).await?;
        if self.kept_now()?.len() != 3 {
            return Err("Cancelling the name prompt still made a collection".into());
        }
        self.pass();

        self.start("OVW17");
        let menu = self.menu_of(Target::Tab(2))?;
        let add = menu.into_iter().find(|row| row.id == "collection.add").ok_or("Larch's tab has no Add to collection")?;
        let choices: Vec<(String, Option<String>)> = add.children.iter().map(|child| (child.title.clone(), child.disabled.clone())).collect();
        let wanted = [
            ("Cedar platform".to_owned(), None),
            ("Trees of the ridge".to_owned(), Some("Larch is already in Trees of the ridge".to_owned())),
            ("Open tabs".to_owned(), Some("Larch is already in Open tabs".to_owned())),
            ("New collection…".to_owned(), None),
        ];
        if choices != wanted {
            return Err(format!("Larch's tab offers to add it to {choices:?}").into());
        }
        let into = add.children.into_iter().next().and_then(|child| child.action).ok_or("Cedar platform cannot be chosen")?;
        self.action(into)?;
        self.collection_notice("Added Larch to Cedar platform").await?;
        let grown = self.collection_id(made.id)?;
        if grown.paths() != [api.clone(), auth.clone(), web.clone(), larch.to_owned()] {
            return Err(format!("Adding Larch made {grown:?}").into());
        }
        let rows = self.palette_choose("add to collection", |row| row.id == "collection.add-new").await?;
        let titled = |title: &str| rows.iter().find(|row| row.title == title);
        let already = titled("Add to collection › Cedar platform").map(|row| row.disabled.clone());
        let fresh = titled("Add to collection › New collection…").filter(|row| row.id == "collection.add-new" && row.disabled.is_none());
        if already != Some(Some("Larch is already in Cedar platform".to_owned())) || fresh.is_none() {
            return Err(format!("The palette offers {:?}", rows.iter().map(|row| (&row.title, &row.disabled)).collect::<Vec<_>>()).into());
        }
        let (_, lines, text) = self.name_prompt().await?;
        if text != "New collection" || lines != ["It holds Larch."] {
            return Err(format!("A collection for Larch asked {lines:?} with {text:?}").into());
        }
        self.name_it("Larch alone").await?;
        let alone = self.collection_named("Larch alone")?;
        let holding = self.kept_now()?.iter().filter(|collection| collection.contains(larch)).count();
        if alone.paths() != [larch.to_owned()] || holding != 4 {
            return Err(format!("Larch is in {holding} collections, alone is {alone:?}").into());
        }
        self.action(Action::Run("overview.show"))?;
        self.shown_with("the Overview on Trees of the ridge again", Some(trees.id), &trees.paths()).await?;
        let cedar_now = grown.paths();
        let rejoining = [api.clone(), auth.clone(), web.clone()];
        let probes = |model: &Overview| -> Vec<u32> {
            rejoining.iter().map(|path| model.cache().record(path).map_or(0, |record| record.probes)).collect()
        };
        let before = self.overview_read(|_, model, _| probes(model))?;
        self.action(Action::Collections(collections::Action::Show(Some(made.id))))?;
        self.shown_with("the manager on Cedar platform with Larch", Some(made.id), &cedar_now).await?;
        let after = self.overview_read(|_, model, _| probes(model))?;
        let rows = self.tab.read_with(self.cx, |tab, cx| repos::rows(&tab.ui, cx))?;
        let paths: Vec<PathBuf> = rows.into_iter().map(|row| row.path).collect();
        if after != before || paths != cedar_now {
            return Err(format!("Showing Cedar platform after Trees of the ridge probed {before:?} then {after:?}, listing {paths:?}").into());
        }
        self.pass();
        self.collections_edit(dir, &cedar, made.id, larch, rowan).await
    }

    async fn collections_edit(&mut self, dir: &Path, cedar: &Path, id: u64, larch: &Path, rowan: &Path) -> Result<()> {
        self.start("OVW18");
        let (api, auth, web) = (cedar.join("api"), cedar.join("team/auth"), cedar.join("web"));
        let homely = collections::homely(cedar);
        let web_head = oid(&web, "HEAD")?;
        self.action(Action::Collections(collections::Action::Remove(id, web.clone())))?;
        let (_, detail, offers) = self.collection_notice("Removed web from Cedar platform").await?;
        if detail != format!("It stays out even though it is in {homely}. Nothing on disk changes.") || offers != ["Undo"] {
            return Err(format!("Removing web said {detail:?} offering {offers:?}").into());
        }
        let members = vec![api.clone(), auth.clone(), larch.to_owned()];
        self.shown_with("the manager without web", Some(id), &members).await?;
        let cut = self.collection_id(id)?;
        if cut.paths() != members || cut.hidden != [web.as_os_str().as_encoded_bytes().to_vec()] {
            return Err(format!("Removing web left {cut:?}").into());
        }
        git_is(&web, &["rev-parse", "HEAD"], &format!("{web_head}\n"))?;
        self.action(Action::Collections(collections::Action::Remove(id, larch.to_owned())))?;
        let (notice, detail, _) = self.collection_notice("Removed Larch from Cedar platform").await?;
        if detail != "Nothing on disk changes." || self.collection_id(id)?.hidden.len() != 1 {
            return Err(format!("Removing Larch said {detail:?}").into());
        }
        self.action(Action::Notice(notice::Action::Take(notice, 0)))?;
        let back = self.collection_id(id)?;
        if back.paths() != members || back.hidden.len() != 1 {
            return Err(format!("Undo after removing Larch left {back:?}").into());
        }
        let billing = cedar.join("billing");
        git(cedar, &["clone", "-q", &api.to_string_lossy(), &billing.to_string_lossy()])?;
        self.action(Action::Collections(collections::Action::Show(None)))?;
        self.action(Action::Collections(collections::Action::Show(Some(id))))?;
        let joined = [api.clone(), auth.clone(), larch.to_owned(), billing.clone()];
        self.shown_with("the new clone in Cedar platform", Some(id), &joined).await?;
        let looked = self.collection_id(id)?;
        if looked.paths() != joined || looked.contains(&web) || looked.hidden.len() != 1 {
            return Err(format!("Looking at the folder again left {looked:?}").into());
        }
        self.action(Action::Collections(collections::Action::Look(id)))?;
        self.collection_notice(&format!("No new repositories in {homely}")).await?;
        fs::remove_dir_all(&auth)?;
        self.action(Action::Collections(collections::Action::Look(id)))?;
        self.collection_notice("1 repository left Cedar platform").await?;
        let left = [api.clone(), larch.to_owned(), billing.clone()];
        self.shown_with("Cedar platform without the deleted folder", Some(id), &left).await?;
        self.pass();

        self.start("OVW19");
        let menu = self.menu_of(Target::Collection(id))?;
        let ids: Vec<(&str, bool)> = menu.iter().map(|row| (row.id, row.disabled.is_none())).collect();
        if ids != [("collection.rename", true), ("collection.unlink", true), ("collection.delete", true)] {
            return Err(format!("Right-clicking Cedar platform offers {ids:?}").into());
        }
        let rename = menu.iter().find(|row| row.id == "collection.rename").and_then(|row| row.action.clone()).ok_or("Rename cannot be chosen")?;
        self.action(rename)?;
        let (title, lines, text) = self.name_prompt().await?;
        if title != "Rename collection" || text != "Cedar platform" || lines != ["The repositories in it stay as they are."] {
            return Err(format!("Renaming asked {title:?} {lines:?} with {text:?}").into());
        }
        self.refused_name("trees OF THE ridge", "Another collection is already called Trees of the ridge.").await?;
        if self.type_name("CEDAR PLATFORM")?.is_some() {
            return Err("A collection cannot keep its own name in other letters".into());
        }
        self.name_it("Cedar").await?;
        self.collection_notice("Renamed the collection to Cedar").await?;
        let before = self.kept_now()?;
        let at = before.iter().position(|collection| collection.id == id).ok_or("Cedar is gone")?;
        if before[at].name != "Cedar" || at != 0 {
            return Err(format!("Renaming left {:?}", before[at]).into());
        }
        let heads = [oid(&api, "HEAD")?, oid(larch, "HEAD")?];
        let delete = menu.into_iter().find(|row| row.id == "collection.delete").and_then(|row| row.action).ok_or("Delete cannot be chosen")?;
        self.action(delete)?;
        let (notice, detail, offers) = self.collection_notice("Deleted the collection Cedar").await?;
        if detail != "The 3 repositories in it are untouched." || offers != ["Undo"] {
            return Err(format!("Deleting said {detail:?} offering {offers:?}").into());
        }
        let next = before.get(at + 1).map(|collection| collection.id);
        self.until("the next collection after the delete", move |tab| {
            tab.ui.repos.open
                && match next {
                    Some(next) => tab.ui.repos.shown() == Some(next),
                    None => tab.ui.repos.page() == repos::Page::New,
                }
        })
        .await?;
        if self.kept_now()?.iter().any(|collection| collection.id == id) || !api.is_dir() || !larch.is_dir() {
            return Err("Deleting the collection did not take it away, or took a repository with it".into());
        }
        git_is(&api, &["rev-parse", "HEAD"], &format!("{}\n", heads[0]))?;
        git_is(larch, &["rev-parse", "HEAD"], &format!("{}\n", heads[1]))?;
        self.action(Action::Notice(notice::Action::Take(notice, 0)))?;
        let restored = self.kept_now()?;
        if restored != before {
            return Err(format!("Undo brought back {restored:?}, not {before:?}").into());
        }
        self.action(Action::Collections(collections::Action::Show(Some(id))))?;
        self.shown_with("Cedar shown after Undo", Some(id), &left).await?;
        self.pass();

        self.start("OVW20");
        let many = fs::canonicalize(dir.join("overview/many"))?;
        let alone = self.collection_named("Larch alone")?;
        let menu = self.menu_of(Target::Collection(alone.id))?;
        let ids: Vec<&str> = menu.iter().map(|row| row.id).collect();
        if ids != ["collection.rename", "collection.link", "collection.delete"] {
            return Err(format!("Right-clicking Larch alone offers {ids:?}").into());
        }
        self.action(Action::Collections(collections::Action::Show(Some(alone.id))))?;
        self.action(Action::Collections(collections::Action::LinkTo(alone.id, many.clone())))?;
        self.collection_notice(&format!("Larch alone is linked to {}", collections::homely(&many))).await?;
        let services: Vec<PathBuf> = (1..=30).map(|number| many.join(format!("service-{number:02}"))).collect();
        let mut wanted = vec![larch.to_owned()];
        wanted.extend(services.iter().cloned());
        self.shown_with("the services joined Larch alone", Some(alone.id), &wanted).await?;
        let linked = self.collection_id(alone.id)?;
        if linked.folder() != Some(many.clone()) || linked.paths() != wanted {
            return Err(format!("Linking to the services made {:?} with {} members", linked.folder(), linked.paths.len()).into());
        }
        self.action(Action::Collections(collections::Action::Unlink(alone.id)))?;
        self.collection_notice("Larch alone is no longer linked to a folder").await?;
        let unlinked = self.collection_id(alone.id)?;
        if unlinked.folder.is_some() || unlinked.paths() != wanted || !unlinked.hidden.is_empty() {
            return Err(format!("Unlinking left {:?} with {} members", unlinked.folder(), unlinked.paths.len()).into());
        }
        let ids: Vec<&str> = self.menu_of(Target::Collection(alone.id))?.iter().map(|row| row.id).collect();
        if ids != ["collection.rename", "collection.link", "collection.delete"] {
            return Err(format!("After unlinking Larch alone offers {ids:?}").into());
        }
        self.pass();
        self.collections_saved(cedar, id, larch, rowan).await
    }

    async fn collections_saved(&mut self, cedar: &Path, id: u64, larch: &Path, rowan: &Path) -> Result<()> {
        self.start("OVW21");
        let state = storage::override_directory().ok_or("No state folder for the replay")?;
        let now = self.kept_now()?;
        self.cx.update(|cx| settings::flush(cx))?;
        let reloaded = settings::reload(&state).collections;
        if reloaded != now {
            return Err(format!("state.json gave back {reloaded:?}, not {now:?}").into());
        }
        let file = state.join("state.json");
        let mut written: Value = serde_json::from_slice(&fs::read(&file)?)?;
        let entries = written["collections"].as_array().cloned().unwrap_or_default();
        let cedar_entry = entries.iter().find(|entry| entry["id"] == Value::from(id)).ok_or("Cedar is not in state.json")?;
        if entries.len() != 4 || cedar_entry["folder"] != raw(cedar) || cedar_entry["paths"][0] != raw(&cedar.join("api")) {
            return Err(format!("state.json keeps the collections {entries:?}").into());
        }
        let trees = self.collection_named("Trees of the ridge")?;
        for entry in written["collections"].as_array_mut().into_iter().flatten() {
            if entry["id"] == Value::from(id) {
                entry["colour"] = Value::from("green");
            }
        }
        written["collections"].as_array_mut().ok_or("No collections in state.json")?.push(serde_json::json!({
            "id": 4242, "name": "Second window", "paths": [raw(rowan)], "hidden": []
        }));
        fs::write(&file, serde_json::to_vec(&written)?)?;
        self.cx.update(|cx| {
            settings::Memory::update(cx, |memory| {
                let _ = collections::rename(&mut memory.collections, trees.id, "Trees");
            })
        })?;
        self.cx.update(|cx| settings::flush(cx))?;
        let merged = settings::reload(&state).collections;
        let names: Vec<&str> = merged.iter().map(|collection| collection.name.as_str()).collect();
        let raw_file: Value = serde_json::from_slice(&fs::read(&file)?)?;
        let colour = raw_file["collections"].as_array().into_iter().flatten().find(|entry| entry["id"] == Value::from(id)).map(|entry| entry["colour"].clone());
        if names != ["Cedar", "Trees", "Open tabs", "Larch alone", "Second window"] || colour != Some(Value::from("green")) {
            return Err(format!("After an edit from another window and one here, state.json holds {names:?} with {colour:?}").into());
        }
        let kept_here = self.collection_id(trees.id)?;
        if kept_here.name != "Trees" || kept_here.paths() != trees.paths() {
            return Err(format!("The rename here left {kept_here:?}").into());
        }
        self.pass();

        self.start("OVW22");
        let api = cedar.join("api");
        let trees_paths = trees.paths();
        self.action(Action::Collections(collections::Action::Show(Some(trees.id))))?;
        self.shown_with("the Overview on Trees", Some(trees.id), &trees_paths).await?;
        let cedar_members = self.collection_id(id)?.paths();
        let shown = self.overview_read(|_, model, _| listed(model))?;
        let watched = self.overview_read(|_, model, _| model.cache().record(&api).is_some_and(|record| record.live) && model.watched().contains(&api))?;
        if !cedar_members.iter().all(|path| shown.contains(path)) || !trees_paths.iter().all(|path| shown.contains(path)) || !watched {
            return Err(format!("With Trees shown the engine lists {shown:?}, watching api {watched}").into());
        }
        let before = self.overview_read(|_, model, _| model.cache().record(&api).map_or(0, |record| record.probes))?;
        fs::write(api.join("staged.txt"), "staged\n")?;
        git(&api, &["add", "staged.txt"])?;
        self.until_overview("api's staged file seen while Trees is shown", |_, model, _| {
            model.cache().record(&api).is_some_and(|record| record.probes > before)
        })
        .await?;
        self.calm("api settled while Trees is shown", |_| true).await?;
        let probes = self.overview_read(|_, model, _| model.cache().record(larch).map_or(0, |record| record.probes))?;
        fs::write(larch.join("ridge.txt"), "ridge\n")?;
        self.until_overview("Larch's new file seen while Trees is shown", |_, model, _| {
            model.cache().record(larch).is_some_and(|record| record.probes > probes)
        })
        .await?;
        let seen = self.overview_read(|_, model, _| model.cache().record(&api).map_or(0, |record| record.probes))?;
        self.action(Action::Collections(collections::Action::Show(Some(id))))?;
        self.shown_with("the Overview on Cedar again", Some(id), &cedar_members).await?;
        self.until_overview("api's staged file shown at once on Cedar", |tab, _, cx| {
            super::overview::shown(tab, cx, &api).is_some_and(|(_, live)| super::overview::cells(&live).3 == Some("1 changed"))
        })
        .await?;
        let again = self.overview_read(|_, model, _| model.cache().record(&api).map_or(0, |record| record.probes))?;
        if again != seen {
            return Err(format!("Showing Cedar probed api again although it was watched: {seen} then {again}").into());
        }
        let place = self.overview_read(|_, model, _| model.cache().record(&api).and_then(|record| record.summary().map(|summary| summary.place.clone())))?;
        if place != Some(Place::Branch("main".into())) {
            return Err(format!("api shows {place:?}").into());
        }
        fs::remove_file(larch.join("ridge.txt"))?;
        self.pass();
        self.collections_after(cedar, id, larch, rowan).await
    }

    async fn collections_after(&mut self, cedar: &Path, id: u64, larch: &Path, rowan: &Path) -> Result<()> {
        self.start("OVW23");
        let billing = cedar.join("billing");
        let trees = self.collection_named("Trees")?;
        self.set_pace(Pace { lapse: Duration::from_millis(500), ..Pace::default() })?;
        self.action(Action::Collections(collections::Action::Show(Some(trees.id))))?;
        self.shown_with("the manager on Trees once more", Some(trees.id), &trees.paths()).await?;
        let probes = self.overview_read(|_, model, _| model.cache().record(&billing).map_or(0, |record| record.probes))?;
        fs::write(billing.join("away.txt"), "away\n")?;
        self.pause(Duration::from_millis(900)).await?;
        let members = self.collection_id(id)?.paths();
        self.action(Action::Collections(collections::Action::Show(Some(id))))?;
        self.shown_with("Cedar shown after a while away", Some(id), &members).await?;
        self.until_overview("billing's new file seen once Cedar is shown again", |tab, model, cx| {
            model.cache().record(&billing).is_some_and(|record| record.probes > probes)
                && super::overview::shown(tab, cx, &billing).is_some_and(|(_, live)| super::overview::cells(&live).3 == Some("1 changed"))
        })
        .await?;
        self.set_pace(Pace::default())?;
        fs::remove_file(billing.join("away.txt"))?;
        self.until_overview("billing clean again", |tab, _, cx| {
            super::overview::shown(tab, cx, &billing).is_some_and(|(_, live)| super::overview::cells(&live).3 == Some("Clean"))
        })
        .await?;
        self.pass();

        self.start("OVW24");
        let state = storage::override_directory().ok_or("No state folder for the replay")?;
        let saved = |id: u64| settings::reload(&state).collections.into_iter().find(|collection| collection.id == id).map(|collection| collection.paths());
        self.action(Action::Collections(collections::Action::Remove(id, larch.to_owned())))?;
        let (notice, _, _) = self.collection_notice("Removed Larch from Cedar").await?;
        self.cx.update(|cx| settings::flush(cx))?;
        let without = vec![members[0].clone(), members[2].clone()];
        if members[1] != larch || saved(id) != Some(without) {
            return Err(format!("After removing Larch from {members:?}, state.json holds {:?}", saved(id)).into());
        }
        self.action(Action::Notice(notice::Action::Take(notice, 0)))?;
        self.cx.update(|cx| settings::flush(cx))?;
        if saved(id).as_ref() != Some(&members) || self.collection_id(id)?.paths() != members {
            return Err(format!("Undo after the save keeps {:?} in state.json", saved(id)).into());
        }
        let before = self.kept_now()?;
        self.action(Action::Collections(collections::Action::Delete(trees.id)))?;
        let (notice, _, _) = self.collection_notice("Deleted the collection Trees").await?;
        self.cx.update(|cx| settings::flush(cx))?;
        if saved(trees.id).is_some() {
            return Err("The deleted collection stayed in state.json".into());
        }
        self.action(Action::Notice(notice::Action::Take(notice, 0)))?;
        self.cx.update(|cx| settings::flush(cx))?;
        let reloaded = settings::reload(&state).collections;
        let names: Vec<&str> = reloaded.iter().map(|collection| collection.name.as_str()).collect();
        let ours: Vec<Collection> = reloaded.iter().filter(|collection| before.iter().any(|kept| kept.id == collection.id)).cloned().collect();
        if names != ["Cedar", "Trees", "Open tabs", "Larch alone", "Second window"] || ours != before || self.kept_now()? != before {
            return Err(format!("Undo after the save brought the collections back as {names:?}").into());
        }
        self.pass();

        self.start("OVW25");
        self.key("alt-cmd-o")?;
        self.until("the Library after Alt-Cmd-O", |tab| tab.ui.repos.open && tab.ui.repos.shown().is_none()).await?;
        self.action(Action::Collections(collections::Action::Show(Some(id))))?;
        self.until("Cedar shown again", |tab| tab.ui.repos.shown() == Some(id)).await?;
        self.key("cmd-1")?;
        self.until("Rowan's tab in front", |tab| tab.ui.repo == "Rowan").await?;
        self.key("alt-cmd-o")?;
        self.until("the Overview on the Library", |tab| tab.ui.repos.open && tab.ui.repos.shown().is_none()).await?;
        let tabs = self.tab.tabs(self.cx)?;
        if tabs != (3, 0) {
            return Err(format!("Alt-Cmd-O from Rowan's tab led to {tabs:?} tabs").into());
        }
        self.action(Action::Repos(repos::Action::Pick(larch.to_owned())))?;
        self.action(Action::Repos(repos::Action::Pick(rowan.to_owned())))?;
        let menu = self.menu_of(Target::Ticked)?;
        let offered: Vec<(&str, String, Option<String>)> = menu.iter().map(|row| (row.id, row.title.clone(), row.disabled.clone())).collect();
        let already = |name: &str| Some(format!("The ticked repositories are already in {name}"));
        let wanted = [
            ("collection.add-ticked", "Cedar".to_owned(), None),
            ("collection.add-ticked", "Trees".to_owned(), already("Trees")),
            ("collection.add-ticked", "Open tabs".to_owned(), already("Open tabs")),
            ("collection.add-ticked", "Larch alone".to_owned(), None),
            ("collection.from-ticked", "New collection…".to_owned(), None),
        ];
        if offered != wanted {
            return Err(format!("Add 2 to collection offers {offered:?}").into());
        }
        let into = menu.into_iter().next().and_then(|row| row.action).ok_or("Cedar cannot be chosen")?;
        self.action(into)?;
        let (_, detail, _) = self.collection_notice("Added Rowan to Cedar").await?;
        let mut grown = members.clone();
        grown.push(rowan.to_owned());
        if detail != "1 was in it already." || self.collection_id(id)?.paths() != grown {
            return Err(format!("Adding the ticked rows to Cedar said {detail:?} and left {:?}", self.collection_id(id)?.paths()).into());
        }
        let title = "Add 2 ticked repositories to collection › Larch alone";
        let rows = self.palette_choose("ticked", |row| row.title == title).await?;
        if !rows.iter().any(|row| row.title == title && row.disabled.is_none()) {
            return Err(format!("The palette offers {:?}", rows.iter().map(|row| &row.title).collect::<Vec<_>>()).into());
        }
        self.collection_notice("Added Rowan to Larch alone").await?;
        let alone = self.collection_named("Larch alone")?;
        let picked = self.tab.read_with(self.cx, |tab, _| tab.ui.repos.picked().len())?;
        if !alone.contains(rowan) || alone.paths.len() != 32 || picked != 2 {
            return Err(format!("Larch alone holds {} with Rowan {}, {picked} ticked", alone.paths.len(), alone.contains(rowan)).into());
        }
        self.pass();
        self.collections_edges(cedar, larch, rowan).await
    }

    async fn collections_edges(&mut self, cedar: &Path, larch: &Path, rowan: &Path) -> Result<()> {
        self.start("OVW26");
        let second = self.collection_named("Open tabs")?;
        self.action(Action::Collections(collections::Action::Show(Some(second.id))))?;
        self.until("Open tabs shown", |tab| tab.ui.repos.shown() == Some(second.id)).await?;
        let rows = self.palette_choose("collection", |row| row.id == "collection.rename").await?;
        let offered: Vec<&str> = rows.iter().filter(|row| row.disabled.is_none()).map(|row| row.id).collect();
        let shown_commands = ["collection.rename", "collection.link", "collection.delete"];
        if !shown_commands.iter().all(|id| offered.contains(id)) || offered.contains(&"collection.unlink") {
            return Err(format!("The palette offers {offered:?} for the shown collection").into());
        }
        let (title, _, text) = self.name_prompt().await?;
        if title != "Rename collection" || text != "Open tabs" {
            return Err(format!("Renaming from the palette asked {title:?} with {text:?}").into());
        }
        self.name_it("Tabs").await?;
        self.collection_notice("Renamed the collection to Tabs").await?;
        let projects = fs::canonicalize(rowan.parent().ok_or("Rowan has no folder")?)?;
        self.action(Action::Collections(collections::Action::LinkTo(second.id, projects.clone())))?;
        self.collection_notice(&format!("Tabs is linked to {}", collections::homely(&projects))).await?;
        self.palette_choose("unlink", |row| row.id == "collection.unlink").await?;
        self.collection_notice("Tabs is no longer linked to a folder").await?;
        let kept = self.kept_now()?;
        let at = kept.iter().position(|collection| collection.id == second.id).ok_or("Tabs is gone")?;
        let next = kept.get(at + 1).or_else(|| at.checked_sub(1).and_then(|before| kept.get(before))).map(|collection| collection.id);
        self.palette_choose("delete collection", |row| row.id == "collection.delete").await?;
        self.collection_notice("Deleted the collection Tabs").await?;
        self.until("the next collection after deleting from the palette", move |tab| match next {
            Some(next) => tab.ui.repos.shown() == Some(next),
            None => tab.ui.repos.page() == repos::Page::New,
        })
        .await?;
        if self.kept_now()?.iter().any(|collection| collection.id == second.id) {
            return Err("Delete from the palette kept the collection".into());
        }

        let crowded = collections::crowded_text();
        self.cx.update(|cx| {
            settings::Memory::update(cx, |memory| {
                for n in memory.collections.len()..collections::COLLECTIONS {
                    let _ = collections::make(&mut memory.collections, collections::seed(), &format!("Spare {n}"), None, &[]);
                }
            })
        })?;
        self.action(Action::Repos(repos::Action::Pick(larch.to_owned())))?;
        let from_folder = self.tab.read_with(self.cx, |tab, cx| {
            let command = commands::find("collection.from-folder")?;
            commands::entry(command, &tab.ui, &Target::Repo, cx).and_then(|entry| entry.disabled)
        })?;
        let fresh = self.menu_of(Target::Ticked)?.into_iter().find(|row| row.id == "collection.from-ticked").and_then(|row| row.disabled);
        if self.kept_now()?.len() != collections::COLLECTIONS || from_folder.as_ref() != Some(&crowded) || fresh.as_ref() != Some(&crowded) {
            return Err(format!("At the cap, New collection from folder says {from_folder:?} and from ticked {fresh:?}").into());
        }
        self.action(Action::Collections(collections::Action::FromFolder))?;
        self.collection_notice(&crowded).await?;
        self.cx.update(|cx| {
            settings::Memory::update(cx, |memory| memory.collections.retain(|collection| !collection.name.starts_with("Spare ")));
        })?;

        let crowd = cedar.parent().ok_or("Cedar has no folder")?.join("crowd");
        for n in 0..=collections::MEMBERS {
            let git = crowd.join(format!("r{n:03}/.git"));
            fs::create_dir_all(&git)?;
            fs::write(git.join("HEAD"), "ref: refs/heads/main\n")?;
        }
        let crowd = fs::canonicalize(&crowd)?;
        let homely = collections::homely(&crowd);
        self.key("cmd-1")?;
        self.until("Rowan's tab in front again", |tab| tab.ui.repo == "Rowan").await?;
        self.action(Action::Collections(collections::Action::FolderChosen(crowd.clone())))?;
        let (_, lines, text) = self.name_prompt().await?;
        let wanted = [
            format!("It holds the 99 repositories found within three folders of {homely}. Repositories cloned there later join it too."),
            "A collection holds at most 99 repositories, so one is left out.".to_owned(),
        ];
        if text != "crowd" || lines != wanted {
            return Err(format!("A folder of 100 repositories asked {lines:?} with {text:?}").into());
        }
        self.name_it("Crowd").await?;
        let (_, detail, offers) = self.collection_notice("Created the collection Crowd").await?;
        let said = format!("It holds 99 repositories from {homely}. Repositories cloned there later join it. One more did not fit: a collection holds at most 99.");
        let made = self.collection_named("Crowd")?;
        if detail != said || offers != ["Show"] || made.paths.len() != collections::MEMBERS {
            return Err(format!("The crowded folder said {detail:?} offering {offers:?} and kept {}", made.paths.len()).into());
        }
        self.action(Action::Collections(collections::Action::Delete(made.id)))?;
        self.collection_notice("Deleted the collection Crowd").await?;
        self.key("ctrl-cmd-o")?;
        self.until("the Overview in front again", |tab| tab.ui.repos.open).await?;
        self.pass();
        self.overview_tab(cedar, larch, rowan).await
    }
}
