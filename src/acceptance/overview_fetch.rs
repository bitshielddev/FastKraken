use super::gap04::{Server, published};
use super::overview_table::{cloned, own, utf8};
use super::*;
use crate::{
    autofetch, collections,
    overview::{
        Condition, Overview, Pace,
        fetch::{self, Asked, Fetched, Trouble},
    },
    prompt,
    repos::{self, Page, Source, table},
    settings::{self, Memory},
    storage, tabs,
};
use std::net::TcpListener;

const EVERY: Duration = Duration::from_secs(2);

fn history(model: &Overview, path: &Path) -> Option<Fetched> {
    model.cache().fetched(path).cloned()
}

fn tried(model: &Overview, path: &Path) -> Option<i64> {
    model.cache().fetched(path).and_then(|entry| entry.tried)
}

fn trouble(model: &Overview, path: &Path) -> Option<Trouble> {
    model.cache().fetched(path).and_then(|entry| entry.trouble.clone())
}

fn quick() -> fetch::Timing {
    fetch::Timing { spacing: Duration::from_millis(200), pause: Duration::from_secs(3), idle: fetch::IDLE_AFTER }
}

impl Replay<'_> {
    fn fetching(&mut self, on: bool) -> Result<()> {
        self.cx.update(|cx| {
            let model = crate::overview::model(cx);
            model.update(cx, |overview, cx| overview.set_fetching(on, Some(EVERY), quick(), cx));
        })?;
        Ok(())
    }

    fn join(&mut self, id: u64, path: &Path) -> Result<()> {
        let added = path.to_owned();
        self.cx.update(move |cx| {
            Memory::update(cx, |memory| {
                if let Some(collection) = collections::find_mut(&mut memory.collections, id) {
                    let _ = collection.add(&added);
                }
            })
        })?;
        Ok(())
    }

    async fn fetched_again(&mut self, description: &str, paths: &[PathBuf]) -> Result<()> {
        let paths = paths.to_vec();
        let before: Vec<Option<i64>> = self.overview_read(|_, model, _| paths.iter().map(|path| tried(model, path)).collect())?;
        self.until_overview(description, move |_, model, _| {
            paths.iter().zip(&before).all(|(path, then)| {
                model.cache().fetched(path).is_some_and(|entry| entry.tried > *then && entry.trouble.is_none() && entry.at == entry.tried)
            })
        })
        .await
    }

    pub(super) async fn overview_fetching(&mut self, base: &Path) -> Result<()> {
        self.start("OVW48");
        let base = base.join("springs");
        for folder in ["origins", "trees"] {
            fs::create_dir_all(base.join(folder))?;
        }
        let base = fs::canonicalize(base)?;
        let origins = base.join("origins");
        let seed = init(&origins, "Spring")?;
        record(&seed, "trail.txt", TRAIL, "Lay the trail")?;
        let spring = origins.join("Spring.git");
        git(&origins, &["clone", "-q", "--bare", utf8(&seed)?, utf8(&spring)?])?;
        let brook = cloned(&base, &spring, "Brook")?;
        let creek = cloned(&base, &spring, "Creek")?;
        let pond = cloned(&base, &spring, "Pond")?;
        let favourite = pond.as_os_str().as_encoded_bytes().to_vec();
        self.cx.update(move |cx| {
            Memory::update(cx, |memory| {
                memory.collections.clear();
                memory.favourites.push(favourite);
            })
        })?;
        self.set_pace(Pace { confirm: Duration::from_secs(60), glimpse: Duration::from_millis(400), ..Pace::default() })?;
        let id = self.watch_as("Springs", &[brook.clone(), creek.clone()])?;
        self.until("the Springs collection shown", |tab| tab.ui.repos.page() == Page::Collection(id)).await?;
        self.action(Action::Repos(repos::Action::Show(Page::Library(Some(Source::Favourites)))))?;
        let (members, library) = (vec![brook.clone(), creek.clone()], pond.clone());
        self.until_overview("the favourites listed after the collection", move |_, model, _| {
            let listed = model.cache().listed_paths();
            listed.contains(&library)
                && members.iter().chain([&library]).all(|path| model.cache().record(path).is_some_and(|record| record.repository().is_some()))
        })
        .await?;
        self.fetching(true)?;
        let members = vec![brook.clone(), creek.clone()];
        self.fetched_again("each collection member fetched in the background", &members).await?;
        self.fetched_again("each collection member fetched again on the interval", &members).await?;
        let (fetches, start) = (self.overview_read(|_, model, _| model.cache().lane.fetches)?, Instant::now());
        self.pause(Duration::from_secs(4)).await?;
        let (fetches, took) = (self.overview_read(|_, model, _| model.cache().lane.fetches)? - fetches, start.elapsed().as_secs());
        let most = (took / EVERY.as_secs() + 2) * members.len() as u64;
        if fetches == 0 || fetches > most {
            return Err(format!("{fetches} background fetches in {took} s for two repositories every {} s", EVERY.as_secs()).into());
        }
        let library = pond.clone();
        let untouched = self.overview_read(move |_, model, _| history(model, &library).is_none() && model.cache().record(&library).is_some_and(|record| record.listed))?;
        if !untouched || pond.join(".git/FETCH_HEAD").exists() {
            return Err("The Library-only repository was fetched in the background".into());
        }
        self.action(Action::Repos(repos::Action::Show(Page::Collection(id))))?;
        self.until("the Springs collection shown again", |tab| tab.ui.repos.page() == Page::Collection(id)).await?;
        self.pass();
        self.overview_fetch_probe(&base, &seed, &spring, &brook, &creek, id).await
    }

    async fn overview_fetch_probe(&mut self, base: &Path, seed: &Path, spring: &Path, brook: &Path, creek: &Path, id: u64) -> Result<()> {
        self.start("OVW49");
        let path = brook.to_owned();
        let probes = |model: &Overview, path: &Path| model.cache().record(path).map_or(0, |record| record.probes);
        let watched = path.clone();
        let before = self.overview_read(move |_, model, _| probes(model, &watched))?;
        record(seed, "rapids.txt", "rapids\n", "Mark the rapids")?;
        git(seed, &["push", "-q", utf8(spring)?, "main"])?;
        let behind = vec![brook.to_owned(), creek.to_owned()];
        self.until_overview("both rows behind after a background fetch", move |_, model, _| {
            behind.iter().all(|path| model.cache().record(path).and_then(|record| record.summary()).is_some_and(|summary| summary.sync == Some((0, 1))))
        })
        .await?;
        self.fetched_again("Brook fetched once more with nothing new", &[path.clone()]).await?;
        self.fetched_again("and again", &[path.clone()]).await?;
        let watched = path.clone();
        let after = self.overview_read(move |_, model, _| probes(model, &watched))?;
        if after != before + 1 {
            return Err(format!("Brook was probed {} times for one moved upstream and two quiet fetches", after - before).into());
        }
        let ranked = self.ranked(brook)?;
        if ranked.condition() != Some(Condition::Behind) {
            return Err(format!("Brook ranks {:?} after the fetch", ranked.verdict).into());
        }
        self.pass();
        self.overview_fetch_sign_in(base, spring, brook, id).await
    }

    async fn overview_fetch_sign_in(&mut self, base: &Path, spring: &Path, brook: &Path, id: u64) -> Result<()> {
        self.start("OVW50");
        let (fen, bare, _) = published(&base.join("trees"), "Fen")?;
        let fen = fs::canonicalize(fen)?;
        let marsh = base.join("trees/Marsh");
        git(base, &["clone", "-q", utf8(&bare)?, utf8(&marsh)?])?;
        own(&marsh)?;
        let marsh = fs::canonicalize(marsh)?;
        let server = Server::start(&base.join("trees"), "cedar", "fen-pass")?;
        for root in [&fen, &marsh] {
            git(root, &["remote", "set-url", "origin", &server.url("Fen.git")])?;
        }
        let host = server.host();
        self.join(id, &fen)?;
        self.join(id, &marsh)?;
        let asked = Asked::Username { address: format!("http://{host}"), host: host.clone() };
        let wanted = Trouble::SignIn { asked: asked.clone() };
        let (both, expected) = (vec![fen.clone(), marsh.clone()], wanted.clone());
        self.until_overview("both remotes on the server classified as needing a sign-in", move |_, model, _| {
            both.iter().all(|path| trouble(model, path).as_ref() == Some(&expected))
        })
        .await?;
        let paths = vec![fen.clone(), marsh.clone()];
        self.until_overview("both counted in Needs you at once", move |_, model, _| model.needs(&paths).0 == 2).await?;
        let start = Instant::now();
        loop {
            self.cx.update_window(self.tab.into(), |_, window, cx| window.draw(cx).clear())?;
            if self.needs()?.is_some_and(|(count, _)| count == 2) {
                break;
            }
            if start.elapsed() > Duration::from_secs(10) {
                return Err(format!("The Overview tab shows {:?} needing you", self.needs()?).into());
            }
            self.cx.background_executor().timer(Duration::from_millis(12)).await;
        }
        let ranked = self.ranked(&fen)?;
        let reason = format!("Needs a sign-in to {host}");
        if ranked.condition() != Some(Condition::SignIn) || ranked.verdict.as_ref().map(|verdict| verdict.reason.as_str()) != Some(reason.as_str()) {
            return Err(format!("Fen ranks {:?}", ranked.verdict).into());
        }
        let looked = fen.clone();
        let (next, detail) = self.tab.read_with(self.cx, move |tab, cx| {
            let ranked = table::ranked(&tab.ui, cx).into_iter().find(|row| row.row.path == looked);
            let model = crate::overview::shared(cx);
            let record = model.as_ref().and_then(|model| model.read(cx).cache().record(&looked));
            let next = ranked.as_ref().and_then(|ranked| table::next_action(ranked, &repos::panel::offered(&tab.ui.repos, record, false)).map(|(label, _)| label));
            let detail = ranked.map(|ranked| table::cells(&ranked, record, None, view::now()).detail).unwrap_or_default();
            (next, detail)
        })?;
        if next != Some("Sign in…") || !detail.contains(&asked.said()) {
            return Err(format!("Fen offers {next:?} and explains {detail:?}").into());
        }
        let seen = server.seen().len();
        self.fetched_again("Brook fetched twice more", &[brook.to_owned()]).await?;
        self.fetched_again("and again", &[brook.to_owned()]).await?;
        if server.seen().len() != seen {
            return Err(format!("The server was asked {} more times after the sign-in was needed", server.seen().len() - seen).into());
        }
        self.action(Action::Repos(repos::Action::RunOn(repos::Kind::Fetch, vec![fen.clone()])))?;
        self.until("Fen fetched from the Overview without a sign-in", |tab| tab.ui.repos.batch().is_some_and(repos::Batch::finished)).await?;
        let looked = fen.clone();
        let shown = self.tab.read_with(self.cx, move |tab, cx| {
            let notice = tab.ui.notices.newest().map(|notice| format!("{}\n{}", notice.title, notice.detail)).unwrap_or_default();
            format!("{notice}\n{}", table::row_tip(&tab.ui, &looked, cx).unwrap_or_default())
        })?;
        if shown.contains(crate::askpass::DECLINED.trim()) || !shown.contains("could not read Username") {
            return Err(format!("The failed fetch reads {shown:?}").into());
        }
        let kept = fen.clone();
        let still = self.overview_read(move |_, model, _| trouble(model, &kept))?;
        if still.as_ref() != Some(&wanted) {
            return Err(format!("After the fetch from the Overview Fen needs {still:?}, not {wanted:?}").into());
        }
        self.pass();
        self.start("OVW51");
        self.action(Action::Repos(repos::Action::SignIn(fen.clone())))?;
        self.sign_in_asked("the sign-in asked in the Overview", &format!("Sign in to {host}")).await?;
        self.cx.update(|cx| tabs::ask(cx, tabs::Request::CloseOverview(false)))?;
        let refusal = "Finish or cancel the sign-in before closing the Overview";
        self.during("Close Overview refused while the sign-in waits", move |tab| {
            tabs::is_overview(tab) && tab.ui.notices.items().iter().any(|notice| notice.title == refusal) && tab.ui.prompt.open()
        })
        .await?;
        let tick = self.tab.read_with(self.cx, |tab, _| prompt::shown(&tab.ui).and_then(|spec| spec.tick.map(|(label, ticked)| (label.to_string(), ticked))))?;
        if tick != Some(("Remember in Keychain".to_owned(), true)) {
            return Err(format!("The sign-in offers {tick:?}").into());
        }
        self.sign_in("cedar", "fen-pass", false).await?;
        let signed = fen.clone();
        self.until_overview("Fen fetched with the sign-in", move |_, model, _| {
            model.cache().fetched(&signed).is_some_and(|entry| entry.trouble.is_none() && entry.at.is_some())
        })
        .await?;
        self.during("the sign-in reported", |tab| tab.ui.notices.newest().is_some_and(|notice| notice.title == "Signed in and fetched Fen")).await?;
        let retried = marsh.clone();
        self.until_overview("Marsh on the same host retried at once with the kept sign-in", move |_, model, _| {
            model.cache().fetched(&retried).is_some_and(|entry| entry.trouble.is_none() && entry.at.is_some())
        })
        .await?;
        let ranked = self.ranked(&fen)?;
        if ranked.condition() == Some(Condition::SignIn) || fs::metadata(fen.join(".git/FETCH_HEAD")).map_or(true, |meta| meta.len() == 0) {
            return Err(format!("After the sign-in Fen ranks {:?}", ranked.verdict).into());
        }
        self.fetched_again("Fen and Marsh fetched in the background again", &[fen.clone(), marsh.clone()]).await?;
        self.pass();
        self.overview_fetch_offline(base, spring, brook, &fen, id).await
    }

    async fn overview_fetch_offline(&mut self, base: &Path, spring: &Path, brook: &Path, fen: &Path, id: u64) -> Result<()> {
        self.start("OVW52");
        let port = TcpListener::bind("127.0.0.1:0")?.local_addr()?.port();
        let dune = cloned(base, spring, "Dune")?;
        git(&dune, &["remote", "set-url", "origin", &format!("http://127.0.0.1:{port}/Dune.git")])?;
        self.join(id, &dune)?;
        let far = dune.clone();
        self.until_overview("the unreachable remote classified as offline twice", move |_, model, _| {
            model.cache().fetched(&far).is_some_and(|entry| entry.failures >= 2 && entry.trouble == Some(Trouble::Offline { host: Some("127.0.0.1".into()) }))
        })
        .await?;
        let ranked = self.ranked(&dune)?;
        if ranked.condition() != Some(Condition::Offline) || ranked.verdict.as_ref().map(|verdict| verdict.reason.as_str()) != Some("Can't reach 127.0.0.1") {
            return Err(format!("Dune ranks {:?}", ranked.verdict).into());
        }
        let looked = dune.clone();
        let next = self.tab.read_with(self.cx, move |tab, cx| {
            let ranked = table::ranked(&tab.ui, cx).into_iter().find(|row| row.row.path == looked)?;
            let model = crate::overview::shared(cx)?;
            let record = model.read(cx).cache().record(&looked);
            table::next_action(&ranked, &repos::panel::offered(&tab.ui.repos, record, false))
        })?;
        let retry = match next {
            Some(("Retry", retry)) => retry,
            other => return Err(format!("Dune offers {:?}", other.map(|(label, _)| label)).into()),
        };
        self.fetching(false)?;
        self.until_overview("the background lane idle", |_, model, _| model.cache().lane.running.is_none()).await?;
        let far = dune.clone();
        let failures = move |model: &Overview| model.cache().fetched(&far).map_or(0, |entry| entry.failures);
        let before = self.overview_read({
            let failures = failures.clone();
            move |_, model, _| failures(model)
        })?;
        self.action(Action::Repos(retry))?;
        self.until("Dune retried from its row", |tab| tab.ui.repos.batch().is_some_and(repos::Batch::finished)).await?;
        let far = dune.clone();
        let (after, kept) = self.overview_read(move |_, model, _| (failures(model), trouble(model, &far)))?;
        if after != before + 1 || kept != Some(Trouble::Offline { host: Some("127.0.0.1".into()) }) {
            return Err(format!("After Retry Dune has {after} failures (was {before}) and {kept:?}").into());
        }
        self.fetching(true)?;
        self.pass();
        self.overview_fetch_history(brook, fen, &dune).await
    }

    async fn overview_fetch_history(&mut self, brook: &Path, fen: &Path, dune: &Path) -> Result<()> {
        self.start("OVW53");
        let state = storage::override_directory().ok_or("No state folder for the replay")?;
        self.cx.update(|cx| {
            crate::overview::remember(cx);
            settings::flush(cx);
        })?;
        let reloaded = settings::reload(&state);
        let paths = [brook.to_owned(), fen.to_owned(), dune.to_owned()];
        let live: Vec<Option<Fetched>> = self.overview_read(move |_, model, _| paths.iter().map(|path| history(model, path)).collect())?;
        let mut lane = fetch::Lane::default();
        lane.load(&reloaded.fetched, view::now());
        for entry in &live {
            let Some(entry) = entry else { return Err("A fetched repository has no history".into()) };
            if lane.history.get(&entry.path()).map(|kept| &**kept) != Some(entry) {
                return Err(format!("{} reads back from state.json as {:?}, not {entry:?}", entry.path().display(), lane.history.get(&entry.path())).into());
            }
        }
        if !matches!(live.last(), Some(Some(Fetched { trouble: Some(Trouble::Offline { .. }), .. }))) || live[0].as_ref().and_then(|entry| entry.at).is_none() {
            return Err(format!("The history kept {live:?}").into());
        }
        self.pass();
        self.overview_fetch_tabs(brook).await
    }

    async fn overview_fetch_tabs(&mut self, brook: &Path) -> Result<()> {
        self.start("OVW54");
        let root = brook.to_owned();
        self.action(Action::Repos(repos::Action::OpenRepository(root.clone())))?;
        let opened = root.clone();
        self.until("Brook open in its own tab", move |tab| tab.repo.as_ref().is_some_and(|repo| repo.root == opened) && !tab.ui.refs.remotes.is_empty()).await?;
        let engine = self.overview_read({
            let root = root.clone();
            move |_, model, _| model.cache().fetched(&root).and_then(|entry| entry.at)
        })?;
        self.action(Action::AutoFetch(autofetch::Action::Tick))?;
        let (job, covered, fetched) = self.tab.read_with(self.cx, |tab, _| (tab.ui.jobs.background().is_some(), tab.ui.autofetch.covered, tab.ui.autofetch.fetched))?;
        if job || covered.is_none() || fetched.is_none() || fetched < engine {
            return Err(format!("While the Overview fetches Brook its tab ran {job}, covered {covered:?}, last fetched {fetched:?} against {engine:?}").into());
        }
        self.action(Action::Tabs(tabs::Action::Show(0)))?;
        self.until("the Overview in front", |tab| tabs::is_overview(tab)).await?;
        self.action(Action::Repos(repos::Action::Close))?;
        self.until_overview("the Overview closed and its fetching stopped", |_, model, _| !model.cache().running() && model.cache().lane.running.is_none()).await?;
        let reopened = root.clone();
        self.until("Brook's tab in front", move |tab| tab.repo.as_ref().is_some_and(|repo| repo.root == reopened)).await?;
        let started = view::now();
        self.action(Action::AutoFetch(autofetch::Action::Tick))?;
        let running = self.tab.read_with(self.cx, |tab, _| tab.ui.jobs.background().is_some() && tab.ui.autofetch.covered.is_none())?;
        if !running {
            return Err("After the Overview closed Brook's tab did not fetch on its own timer".into());
        }
        self.until("Brook's own fetch finished", move |tab| tab.ui.jobs.background().is_none() && tab.ui.autofetch.fetched.is_some_and(|at| at >= started)).await?;
        self.pass();
        self.overview_foreground(&root).await
    }

    async fn overview_foreground(&mut self, root: &Path) -> Result<()> {
        self.start("OVW55");
        self.fetching(false)?;
        self.action(Action::Repos(repos::Action::Toggle))?;
        self.until("the Overview open again", tabs::is_overview).await?;
        self.calm("the engine finishes its earlier work", |model| model.settled()).await?;
        self.action(Action::Repos(repos::Action::OpenRepository(root.to_owned())))?;
        self.until("Brook's working tab is back in front", |tab| tab.repo.as_ref().is_some_and(|repo| repo.root == root)).await?;
        let probes = self.overview_read(|_, model, _| model.cache().record(root).map(|record| record.probes))?;
        let notes = root.join("local-notes");
        fs::create_dir(&notes)?;
        fs::write(notes.join("one.txt"), "One")?;
        fs::write(notes.join("two.txt"), "Two")?;
        self.until_overview("the tab reports its changes without a separate status probe", |tab, model, _| {
            tab.ui.changed_paths == 2 && model.cache().record(root).is_some_and(|record| {
                Some(record.probes) == probes && record.summary().is_some_and(|summary| summary.changes.paths == 1 && summary.changes.untracked == 1)
            })
        }).await?;
        self.action(Action::Tabs(tabs::Action::Show(0)))?;
        self.until("the Overview in front", tabs::is_overview).await?;
        fs::remove_dir_all(notes)?;
        self.until_overview("the Overview resumes checking after Brook goes behind it", |_, model, _| {
            model.cache().record(root).is_some_and(|record| Some(record.probes) > probes && record.summary().is_some_and(|summary| summary.changes.paths == 0))
        }).await?;
        self.pass();
        Ok(())
    }
}
