use super::*;
use crate::{
    overview::{self, Overview, Place},
    repos::{self, Ink, Listed},
    settings::Memory,
};
use gpui::ScrollStrategy;
use std::os::unix::fs::MetadataExt;

const MANY: usize = 30;

fn configure(root: &Path) -> Result<()> {
    for (key, value) in [
        ("user.name", "Cedar Contributor"),
        ("user.email", "cedar@example.invalid"),
        ("core.hooksPath", "/dev/null"),
        ("commit.gpgSign", "false"),
    ] {
        git(root, &["config", "--local", key, value])?;
    }
    Ok(())
}

fn text(path: &Path) -> Result<String> {
    path.to_str().map(str::to_owned).ok_or_else(|| "The sandbox path is not UTF-8".into())
}

fn index_stamp(root: &Path) -> Result<(u64, i64, i64)> {
    let meta = fs::metadata(root.join(".git/index"))?;
    Ok((meta.ino(), meta.mtime(), meta.mtime_nsec()))
}

fn shown(tab: &Tab, cx: &App, path: &Path) -> Option<(Listed, repos::Live)> {
    let row = repos::rows(&tab.ui, cx).into_iter().find(|row| row.path == path)?;
    let model = overview::shared(cx)?;
    let step = tab.ui.repos.batch().and_then(|batch| batch.step(&row.path).map(|step| (batch.kind, step)));
    let live = repos::live(&row, model.read(cx).cache().record(&row.path), step, view::now());
    Some((row, live))
}

fn cells(live: &repos::Live) -> (Option<&str>, &str, Option<&str>, Option<&str>) {
    (
        live.state.as_ref().map(|(text, _)| text.as_str()),
        live.branch.0.as_str(),
        live.sync.as_ref().map(|(text, _)| text.as_str()),
        live.changes.as_ref().map(|(text, _)| text.as_str()),
    )
}

fn checks(model: &Overview, paths: &[PathBuf]) -> Vec<(u32, u32)> {
    paths
        .iter()
        .map(|path| model.cache().record(path).map_or((0, 0), |record| (record.checks, record.probes)))
        .collect()
}

struct Planted {
    projects: PathBuf,
    source: PathBuf,
    bare: PathBuf,
    alder: PathBuf,
    birch: PathBuf,
    hazel: PathBuf,
}

fn plant(dir: &Path) -> Result<Planted> {
    let base = dir.join("overview");
    for folder in ["origins", "work", "projects"] {
        fs::create_dir_all(base.join(folder))?;
    }
    let projects = fs::canonicalize(base.join("projects"))?;
    let source = init(&base.join("work"), "Alder")?;
    record(&source, "trail.txt", TRAIL, "Plant Alder")?;
    let bare = base.join("origins/Alder.git");
    git(&base, &["clone", "-q", "--bare", &text(&source)?, &text(&bare)?])?;
    let alder = projects.join("Alder");
    git(&base, &["clone", "-q", &text(&bare)?, &text(&alder)?])?;
    configure(&alder)?;
    record(&source, "growth.txt", "rings\n", "Grow Alder")?;
    record(&source, "bark.txt", "bark\n", "Thicken the bark")?;
    git(&source, &["push", "-q", &text(&bare)?, "main"])?;
    git(&alder, &["fetch", "-q"])?;
    record(&alder, "mine.txt", "mine\n", "Mark the trail")?;
    fs::write(alder.join("kept.txt"), "kept\n")?;
    git(&alder, &["add", "kept.txt"])?;
    git(&alder, &["stash", "push", "-q", "-m", "Kept aside"])?;
    fs::write(alder.join("staged.txt"), "staged\n")?;
    git(&alder, &["add", "staged.txt"])?;
    fs::write(alder.join("trail.txt"), WAYPOINT)?;
    fs::create_dir(alder.join("sketches"))?;
    fs::write(alder.join("sketches/ridge.txt"), "ridge\n")?;
    fs::write(alder.join("sketches/creek.txt"), "creek\n")?;

    let birch = init(&projects, "Birch")?;
    record(&birch, "route.txt", "start\n", "Start Birch")?;
    git(&birch, &["switch", "-qc", "topic"])?;
    record(&birch, "route.txt", "topic one\n", "Take the north fork")?;
    record(&birch, "route.txt", "topic two\n", "Take the ridge")?;
    git(&birch, &["switch", "-q", "main"])?;
    record(&birch, "route.txt", "main\n", "Take the valley")?;
    git(&birch, &["switch", "-q", "topic"])?;
    if git(&birch, &["rebase", "main"]).is_ok() || !birch.join(".git/rebase-merge").is_dir() {
        return Err("The Birch rebase did not stop at its conflict".into());
    }

    let hazel = init(&projects, "Hazel")?;
    record(&hazel, "trail.txt", TRAIL, "Plant Hazel")?;
    git(&hazel, &["tag", "-a", "-m", "First release", "v1.0"])?;
    record(&hazel, "notes.txt", NOTE, "Note the bridge")?;
    git(&hazel, &["switch", "-q", "--detach", "v1.0"])?;
    Ok(Planted { projects, source, bare, alder, birch, hazel })
}

impl Replay<'_> {
    async fn until_overview(&mut self, description: &str, predicate: impl Fn(&Tab, &Overview, &App) -> bool) -> Result<()> {
        let start = Instant::now();
        loop {
            self.cx.update_window(self.tab.into(), |_, window, cx| window.draw(cx).clear())?;
            let done = self.tab.read_with(self.cx, |tab, cx| {
                overview::shared(cx).is_some_and(|model| predicate(tab, model.read(cx), cx))
            })?;
            if done {
                return Ok(());
            }
            if start.elapsed() > Duration::from_secs(20) {
                return Err(format!("Timed out waiting for {description}").into());
            }
            self.cx.background_executor().timer(Duration::from_millis(12)).await;
        }
    }

    fn overview_read<R>(&mut self, read: impl FnOnce(&Tab, &Overview, &App) -> R) -> Result<R> {
        let read = self.tab.read_with(self.cx, |tab, cx| overview::shared(cx).map(|model| read(tab, model.read(cx), cx)))?;
        read.ok_or_else(|| "The shared repository status is missing".into())
    }

    fn live(&mut self, path: &Path) -> Result<repos::Live> {
        let found = self.tab.read_with(self.cx, |tab, cx| shown(tab, cx, path))?;
        found.map(|(_, live)| live).ok_or_else(|| format!("{} is not listed", path.display()).into())
    }

    async fn reopen_manager(&mut self, paths: &[PathBuf]) -> Result<Vec<(u32, u32)>> {
        let before = self.overview_read(|_, model, _| checks(model, paths))?;
        self.action(Action::Repos(repos::Action::Close))?;
        self.until("the manager closed", |tab| !tab.ui.repos.open).await?;
        self.action(Action::Repos(repos::Action::Open))?;
        self.until_overview("every row checked again", |tab, model, _| {
            tab.ui.repos.open
                && model.cache().pending() == 0
                && checks(model, paths).iter().zip(&before).all(|(now, then)| now.0 > then.0)
        })
        .await?;
        Ok(before)
    }

    pub(super) async fn overview(&mut self, dir: &Path) -> Result<()> {
        self.start("OVW01");
        let planted = plant(dir)?;
        let Planted { projects, source, bare, alder, birch, hazel } = &planted;
        let porcelain = git(alder, &["--no-optional-locks", "status", "--porcelain=v1"])?;
        let index = index_stamp(alder)?;
        let head = oid(alder, "HEAD")?;
        self.action(Action::Repos(repos::Action::Open))?;
        self.until("the repository manager", |tab| tab.ui.repo.is_empty() && tab.ui.repos.open).await?;
        self.action(Action::Repos(repos::Action::UseProjects(projects.clone())))?;
        self.until("the projects folder searched", |tab| !tab.ui.repos.scanning() && tab.ui.repos.found().len() == 3).await?;
        self.until_overview("Alder checked", |_, model, _| model.cache().record(alder).is_some_and(|record| record.summary().is_some()))
            .await?;
        let summary = self.overview_read(|_, model, _| model.cache().record(alder).and_then(|record| record.summary().cloned()))?;
        let summary = summary.ok_or("Alder has no status")?;
        let changes = summary.changes;
        if summary.place != Place::Branch("main".into())
            || summary.upstream.as_deref() != Some("origin/main")
            || summary.sync != Some((1, 2))
            || summary.stashes != 1
            || (changes.staged, changes.unstaged, changes.untracked, changes.conflicted) != (1, 1, 1, 0)
            || summary.commits.first().map(|commit| commit.subject.as_str()) != Some("Mark the trail")
        {
            return Err(format!("Alder was read as {summary:?}").into());
        }
        let live = self.live(alder)?;
        if cells(&live) != (None, "main", Some("↑1 ↓2"), Some("3 changed")) || live.changes.as_ref().map(|(_, ink)| *ink) != Some(Ink::Changed) {
            return Err(format!("Alder's row shows {live:?}").into());
        }
        let said = live.detail.join("\n");
        for line in ["Tracks origin/main. 1 commit ahead and 2 commits behind", "1 staged, 1 unstaged and 1 untracked (a new folder counts once)", "1 stash"] {
            if !said.contains(line) {
                return Err(format!("Alder's tooltip lacks {line:?}: {said}").into());
            }
        }
        let probes = self.overview_read(|_, model, _| model.cache().record(alder).map(|record| (record.probes, record.checks)))?;
        if probes != Some((1, 1)) {
            return Err(format!("Alder was probed {probes:?} times").into());
        }
        if index_stamp(alder)? != index {
            return Err("Reading Alder's status rewrote its index".into());
        }
        git_is(alder, &["--no-optional-locks", "status", "--porcelain=v1"], &porcelain)?;
        git_is(alder, &["rev-parse", "HEAD"], &format!("{head}\n"))?;
        self.pass();

        self.start("OVW02");
        self.until_overview("Birch and Hazel checked", |_, model, _| {
            [birch, hazel].iter().all(|path| model.cache().record(path).is_some_and(|record| record.summary().is_some()))
        })
        .await?;
        let live = self.live(birch)?;
        if cells(&live) != (Some("Rebasing 1/2"), "topic", Some("—"), Some("1 conflict"))
            || live.state.as_ref().map(|(_, ink)| *ink) != Some(Ink::Warn)
            || live.changes.as_ref().map(|(_, ink)| *ink) != Some(Ink::Bad)
            || live.detail.first().map(String::as_str) != Some("Rebasing topic, stopped at step 1 of 2")
        {
            return Err(format!("Birch's row shows {live:?}").into());
        }
        let live = self.live(hazel)?;
        if cells(&live) != (None, "Detached at v1.0", Some("—"), Some("Clean")) {
            return Err(format!("Hazel's row shows {live:?}").into());
        }
        if !birch.join(".git/rebase-merge").is_dir() {
            return Err("Reading Birch's status ended its rebase".into());
        }
        git_is(hazel, &["rev-parse", "HEAD"], &format!("{}\n", oid(hazel, "v1.0^{commit}")?))?;
        self.pass();

        self.start("OVW03");
        let processes = self.overview_read(|_, model, _| model.cache().processes())?;
        let gone = dir.join("overview/Gone");
        fs::create_dir(&gone)?;
        let gone = fs::canonicalize(&gone)?;
        fs::remove_dir(&gone)?;
        let now = view::now();
        self.cx.update(|cx| Memory::update(cx, |memory| memory.add_recent(&gone, now)))?;
        let moved = dir.join("overview/Hazel elsewhere");
        fs::rename(hazel, &moved)?;
        self.until_overview("the missing folders listed", |tab, _, cx| {
            [&gone, hazel].iter().all(|path| shown(tab, cx, path).is_some_and(|(row, live)| row.missing && live.branch.0 == "No longer there"))
        })
        .await?;
        let live = self.live(&gone)?;
        if cells(&live) != (None, "No longer there", None, None) || live.detail.first().map(String::as_str) != Some(repos::GONE) {
            return Err(format!("The missing folder's row shows {live:?}").into());
        }
        let after = self.overview_read(|_, model, _| (model.cache().processes(), model.cache().record(&gone).is_none()))?;
        if after != (processes, true) {
            return Err(format!("Listing missing folders ran git: {processes} processes before, {after:?} after").into());
        }
        fs::rename(&moved, hazel)?;
        self.until_overview("Hazel back in its place", |tab, _, cx| shown(tab, cx, hazel).is_some_and(|(row, _)| !row.missing)).await?;
        self.pass();

        self.start("OVW04");
        let listed = [alder.clone(), birch.clone(), hazel.clone()];
        let processes = self.overview_read(|_, model, _| model.cache().processes())?;
        let before = self.reopen_manager(&listed).await?;
        let after = self.overview_read(|_, model, _| (model.cache().processes(), checks(model, &listed)))?;
        if after.0 != processes || after.1.iter().zip(&before).any(|(now, then)| now.1 != then.1) {
            return Err(format!("Reopening the manager probed again: {processes} processes before, {after:?} after {before:?}").into());
        }
        fs::write(alder.join("bark.txt"), "bark\n")?;
        git(alder, &["add", "bark.txt"])?;
        let before = self.reopen_manager(&listed).await?;
        let after = self.overview_read(|_, model, _| (model.cache().processes(), checks(model, &listed)))?;
        let probed: Vec<u32> = after.1.iter().zip(&before).map(|(now, then)| now.1 - then.1).collect();
        if after.0 != processes + 1 || probed != [1, 0, 0] {
            return Err(format!("After staging in Alder the manager probed {probed:?} with {} processes", after.0 - processes).into());
        }
        let live = self.live(alder)?;
        if cells(&live) != (None, "main", Some("↑1 ↓2"), Some("4 changed")) {
            return Err(format!("Alder's row shows {live:?} after staging").into());
        }
        self.pass();

        self.start("OVW05");
        record(source, "moss.txt", "moss\n", "Grow moss")?;
        git(source, &["push", "-q", &text(bare)?, "main"])?;
        let moss = oid(source, "HEAD")?;
        self.action(Action::Repos(repos::Action::PickNone))?;
        self.action(Action::Repos(repos::Action::Pick(alder.clone())))?;
        self.action(Action::Repos(repos::Action::Run(repos::Kind::Fetch)))?;
        self.until_overview("Alder fetched and checked again", |tab, model, _| {
            !tab.ui.repos.running()
                && model.cache().record(alder).and_then(|record| record.summary()).is_some_and(|summary| summary.sync == Some((1, 3)))
        })
        .await?;
        let live = self.live(alder)?;
        if cells(&live) != (Some("Fetched"), "main", Some("↑1 ↓3"), Some("4 changed")) {
            return Err(format!("Alder's row shows {live:?} after the fetch").into());
        }
        git_is(alder, &["rev-parse", "refs/remotes/origin/main"], &format!("{moss}\n"))?;
        git_is(alder, &["rev-parse", "HEAD"], &format!("{head}\n"))?;
        self.pass();
        self.many(dir).await
    }

    async fn many(&mut self, dir: &Path) -> Result<()> {
        self.start("OVW06");
        let many = dir.join("overview/many");
        fs::create_dir_all(&many)?;
        let many = fs::canonicalize(&many)?;
        let mut paths = Vec::new();
        for number in 1..=MANY {
            let root = many.join(format!("service-{number:02}"));
            fs::create_dir(&root)?;
            git(&root, &["init", "-q", "-b", "main"])?;
            git(
                &root,
                &["-c", "user.name=Cedar Contributor", "-c", "user.email=cedar@example.invalid", "commit", "--allow-empty", "-qm", "Start the service"],
            )?;
            paths.push(root);
        }
        self.action(Action::Repos(repos::Action::UseProjects(many.clone())))?;
        let started = Instant::now();
        while self.tab.read_with(self.cx, |tab, _| tab.ui.repos.scanning() || tab.ui.repos.found().len() != MANY)? {
            if started.elapsed() > Duration::from_secs(10) {
                return Err("The folder of services was never searched".into());
            }
            self.cx.background_executor().timer(Duration::from_millis(12)).await;
        }
        let begun = |model: &Overview, paths: &[PathBuf]| paths.iter().filter(|path| model.cache().record(path).is_some_and(|record| record.turn > 0)).count();
        self.cx.update_window(self.tab.into(), |_, window, cx| window.draw(cx).clear())?;
        let running = self.overview_read(|_, model, _| (model.cache().limiter().running(), begun(model, &paths)))?;
        self.action(Action::Repos(repos::Action::Close))?;
        if running.0 > overview::LIMIT || running.1 >= MANY {
            return Err(format!("Showing {MANY} services started {running:?}").into());
        }
        let started = Instant::now();
        while self.overview_read(|_, model, _| model.cache().limiter().running())? > 0 {
            if started.elapsed() > Duration::from_secs(10) {
                return Err("The checks under way never finished".into());
            }
            self.cx.background_executor().timer(Duration::from_millis(12)).await;
        }
        let after = self.overview_read(|_, model, _| (model.cache().pending(), begun(model, &paths)))?;
        if after != (0, running.1) {
            return Err(format!("After closing the manager {after:?} checks were waiting or started, against {running:?}").into());
        }
        self.pass();

        self.start("OVW07");
        let lines = self.tab.read_with(self.cx, |tab, cx| {
            let rows = repos::rows(&tab.ui, cx);
            let mut sections: Vec<&repos::Section> = rows.iter().map(|row| &row.section).collect();
            sections.dedup();
            rows.len() + sections.len()
        })?;
        self.tab.read_with(self.cx, |tab, _| tab.ui.repos.scroll().scroll_to_item(lines - 1, ScrollStrategy::Bottom))?;
        self.action(Action::Repos(repos::Action::Open))?;
        let mut busiest = 0;
        let started = Instant::now();
        loop {
            self.cx.update_window(self.tab.into(), |_, window, cx| window.draw(cx).clear())?;
            let (running, done) = self.overview_read(|_, model, _| {
                let done = paths.iter().all(|path| model.cache().record(path).is_some_and(|record| record.summary().is_some()));
                (model.cache().limiter().running(), done && model.cache().pending() == 0)
            })?;
            busiest = busiest.max(running);
            if done {
                break;
            }
            if started.elapsed() > Duration::from_secs(30) {
                return Err(format!("{MANY} services were never all checked").into());
            }
            self.cx.background_executor().timer(Duration::from_millis(4)).await;
        }
        let (peak, order) = self.overview_read(|tab, model, cx| {
            let order: Vec<u64> = repos::rows(&tab.ui, cx)
                .iter()
                .filter(|row| row.section == repos::Section::Projects)
                .map(|row| model.cache().record(&row.path).map_or(0, |record| record.turn))
                .collect();
            (model.cache().limiter().peak(), order)
        })?;
        if busiest > overview::LIMIT || peak > overview::LIMIT {
            return Err(format!("{busiest} checks ran at once, {peak} at the busiest").into());
        }
        let (hidden, seen) = (&order[..10], &order[MANY - 8..]);
        if order.len() != MANY || seen.iter().any(|first| hidden.iter().any(|later| first > later)) {
            return Err(format!("The services were checked in the order {order:?}, scrolled to the end").into());
        }
        let live = self.live(&paths[MANY - 1])?;
        if cells(&live) != (None, "main", Some("No upstream"), Some("Clean")) || live.sync.as_ref().map(|(_, ink)| *ink) != Some(Ink::Quiet) {
            return Err(format!("The last service shows {live:?}").into());
        }
        self.tab.read_with(self.cx, |tab, _| tab.ui.repos.scroll().scroll_to_item(0, ScrollStrategy::Top))?;
        self.action(Action::Repos(repos::Action::ForgetProjects))?;
        self.action(Action::Repos(repos::Action::Close))?;
        self.until("the manager closed at the end", |tab| !tab.ui.repos.open).await?;
        self.pass();
        self.overview_refresh(dir, &many).await
    }

    async fn overview_refresh(&mut self, dir: &Path, many: &Path) -> Result<()> {
        self.start("OVW08");
        let base = dir.join("overview/fresh");
        let origins = dir.join("overview/fresh-origins");
        fs::create_dir_all(&base)?;
        fs::create_dir_all(&origins)?;
        let base = fs::canonicalize(&base)?;
        let empty = origins.join("Fir.git");
        git(&origins, &["init", "-q", "--bare", "-b", "main", &text(&empty)?])?;
        let fir = base.join("Fir");
        git(&base, &["clone", "-q", &text(&empty)?, &text(&fir)?])?;
        let gum = init(&base, "Gum")?;
        record(&gum, "trail.txt", TRAIL, "Plant Gum")?;
        let listed = [fir.clone(), gum.clone()];
        self.action(Action::Repos(repos::Action::Open))?;
        self.action(Action::Repos(repos::Action::UseProjects(base.clone())))?;
        self.until("the new folder searched", |tab| tab.ui.repos.open && !tab.ui.repos.scanning() && tab.ui.repos.found().len() == 2).await?;
        self.until_overview("Fir and Gum checked", |_, model, _| {
            listed.iter().all(|path| model.cache().record(path).is_some_and(|record| record.summary().is_some()))
        })
        .await?;
        let live = self.live(&fir)?;
        let tracks = live.detail.iter().any(|line| line.starts_with("Tracks origin/") && line.ends_with(". Nothing is committed here yet"));
        if !live.branch.0.ends_with(", no commits yet")
            || live.sync != Some(("—".to_owned(), Ink::Quiet))
            || live.changes.as_ref().map(|(text, _)| text.as_str()) != Some("Clean")
            || !tracks
        {
            return Err(format!("The clone of an empty repository shows {live:?}").into());
        }
        let live = self.live(&gum)?;
        if cells(&live) != (None, "main", Some("No upstream"), Some("Clean")) || !live.detail.iter().any(|line| line == "On branch main") {
            return Err(format!("Gum's row shows {live:?}").into());
        }
        fs::write(gum.join("trail.txt"), WAYPOINT)?;
        let before = self.reopen_manager(&listed).await?;
        let after = self.overview_read(|_, model, _| checks(model, &listed))?;
        if after.iter().zip(&before).any(|(now, then)| now.1 != then.1) || cells(&self.live(&gum)?).3 != Some("Clean") {
            return Err(format!("Reopening probed {after:?} after {before:?}, so the cached rows were not used").into());
        }
        self.run_command("repo.refresh")?;
        self.until_overview("Gum checked again after Refresh", |_, model, _| {
            model.cache().pending() == 0
                && checks(model, &listed).iter().zip(&after).all(|(now, then)| now.1 == then.1 + 1)
        })
        .await?;
        let live = self.live(&gum)?;
        if cells(&live) != (None, "main", Some("No upstream"), Some("1 changed")) {
            return Err(format!("After Refresh Gum's row shows {live:?}").into());
        }
        let recorded: Vec<String> = crate::activity::entries()
            .iter()
            .filter(|entry| entry.dir.starts_with(&base) || entry.dir.starts_with(many))
            .map(|entry| entry.command_line())
            .collect();
        if !recorded.is_empty() {
            return Err(format!("Checking the rows was recorded in the activity log: {recorded:?}").into());
        }
        self.action(Action::Repos(repos::Action::ForgetProjects))?;
        self.action(Action::Repos(repos::Action::Close))?;
        self.until("the manager closed after Refresh", |tab| !tab.ui.repos.open).await?;
        self.pass();
        Ok(())
    }
}
