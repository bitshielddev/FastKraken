use super::*;
use crate::{
    collections,
    overview::{self, Index, Overview, Pace, Place, pace},
    repos::{self, Ink, Listed, Page},
    settings::Memory,
};
use gpui::ScrollStrategy;
use notify::{RecursiveMode, Watcher};
use std::{os::unix::fs::MetadataExt, sync::mpsc};

const MANY: usize = 30;
pub(super) const CALM: Duration = Duration::from_millis(700);
const REPORTED: Duration = Duration::from_secs(4);
const BURST: usize = 1_000;
const FILES: usize = 4_000;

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

pub(super) fn shown(tab: &Tab, cx: &App, path: &Path) -> Option<(Listed, repos::Live)> {
    let row = repos::rows(&tab.ui, cx).into_iter().find(|row| row.path == path)?;
    let model = overview::shared(cx)?;
    let step = tab.ui.repos.batch().and_then(|batch| batch.step(&row.path).map(|step| (batch.kind, step)));
    let live = repos::live(&row, model.read(cx).cache().record(&row.path), step, view::now());
    Some((row, live))
}

pub(super) fn cells(live: &repos::Live) -> (Option<&str>, &str, Option<&str>, Option<&str>) {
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

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Tally {
    processes: u64,
    checks: u32,
    probes: u32,
    counts: u32,
    questions: u32,
}

fn tally(model: &Overview, path: &Path) -> Tally {
    let record = model.cache().record(path);
    Tally {
        processes: model.cache().processes(),
        checks: record.map_or(0, |record| record.checks),
        probes: record.map_or(0, |record| record.probes),
        counts: record.map_or(0, |record| record.counts),
        questions: record.map_or(0, |record| record.questions),
    }
}

pub(super) fn stopped(model: &Overview) -> bool {
    !model.cache().running() && model.watched().is_empty() && !model.armed() && !model.listening() && model.cache().limiter().running() == 0
}

fn burst(folder: &Path, name: &str) -> Result<()> {
    fs::create_dir_all(folder)?;
    for number in 0..BURST {
        fs::write(folder.join(format!("{name}-{number:04}.o")), "object\n")?;
    }
    Ok(())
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
    pub(super) async fn until_overview(&mut self, description: &str, predicate: impl Fn(&Tab, &Overview, &App) -> bool) -> Result<()> {
        let start = Instant::now();
        loop {
            self.cx.update_window(self.tab.into(), |_, window, cx| window.draw(cx).clear(cx))?;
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

    pub(super) fn overview_read<R>(&mut self, read: impl FnOnce(&Tab, &Overview, &App) -> R) -> Result<R> {
        let read = self.tab.read_with(self.cx, |tab, cx| overview::shared(cx).map(|model| read(tab, model.read(cx), cx)))?;
        read.ok_or_else(|| "The shared repository status is missing".into())
    }

    pub(super) fn live(&mut self, path: &Path) -> Result<repos::Live> {
        let found = self.tab.read_with(self.cx, |tab, cx| shown(tab, cx, path))?;
        found.map(|(_, live)| live).ok_or_else(|| format!("{} is not listed", path.display()).into())
    }

    pub(super) async fn calm(&mut self, description: &str, predicate: impl Fn(&Overview) -> bool) -> Result<()> {
        self.calm_for(CALM, description, predicate).await
    }

    async fn calm_for(&mut self, length: Duration, description: &str, predicate: impl Fn(&Overview) -> bool) -> Result<()> {
        let start = Instant::now();
        let mut since: Option<Instant> = None;
        loop {
            self.cx.update_window(self.tab.into(), |_, window, cx| window.draw(cx).clear(cx))?;
            let ready = self.overview_read(|_, model, _| model.settled() && predicate(model))?;
            match since {
                Some(at) if ready && at.elapsed() >= length => return Ok(()),
                None if ready => since = Some(Instant::now()),
                _ if !ready => since = None,
                _ => {}
            }
            if start.elapsed() > Duration::from_secs(30) {
                return Err(format!("Timed out waiting for {description} with the status checks settled").into());
            }
            self.cx.background_executor().timer(Duration::from_millis(12)).await;
        }
    }

    async fn reported(&mut self, folder: &Path) -> Result<()> {
        let folder = fs::canonicalize(folder)?;
        let mark = folder.join("mark");
        let (tell, told) = mpsc::channel();
        let mut watcher = notify::recommended_watcher(tell)?;
        watcher.watch(&folder, RecursiveMode::Recursive)?;
        let started = Instant::now();
        let mut written: Option<Instant> = None;
        loop {
            if written.is_none_or(|at| at.elapsed() >= Duration::from_secs(1)) {
                fs::write(&mark, "mark\n")?;
                written = Some(Instant::now());
            }
            if told.try_iter().flatten().any(|event| event.paths.contains(&mark)) {
                return Ok(());
            }
            if started.elapsed() > Duration::from_secs(60) {
                return Err("macOS did not report the files written so far".into());
            }
            self.pause(Duration::from_millis(20)).await?;
        }
    }

    pub(super) async fn pause(&mut self, length: Duration) -> Result<()> {
        let start = Instant::now();
        while start.elapsed() < length {
            self.cx.update_window(self.tab.into(), |_, window, cx| window.draw(cx).clear(cx))?;
            self.cx.background_executor().timer(Duration::from_millis(12)).await;
        }
        Ok(())
    }

    async fn reopen_manager(&mut self, paths: &[PathBuf]) -> Result<Vec<(u32, u32)>> {
        self.reopen_after(paths, || Ok(())).await
    }

    async fn reopen_after(&mut self, paths: &[PathBuf], meanwhile: impl FnOnce() -> Result<()>) -> Result<Vec<(u32, u32)>> {
        let before = self.overview_read(|_, model, _| checks(model, paths))?;
        self.action(Action::Repos(repos::Action::Close))?;
        self.until("the Overview closed", |tab| !tab.ui.repos.open).await?;
        self.until_overview("the status checks stopped", |_, model, _| stopped(model)).await?;
        meanwhile()?;
        self.action(Action::Repos(repos::Action::Open))?;
        self.until_overview("every row checked again", |tab, model, _| {
            tab.ui.repos.open
                && model.cache().pending() == 0
                && checks(model, paths).iter().zip(&before).all(|(now, then)| now.0 > then.0)
        })
        .await?;
        Ok(before)
    }

    pub(super) fn watch_as(&mut self, name: &str, paths: &[PathBuf]) -> Result<u64> {
        let named = name.to_owned();
        let paths = paths.to_vec();
        let made = self.cx.update(move |cx| {
            let mut made = Err("FastKraken could not keep the collection".to_owned());
            Memory::update(cx, |memory| made = collections::make(&mut memory.collections, collections::seed(), &named, None, &paths));
            made
        });
        let id = made?;
        self.action(Action::Repos(repos::Action::Show(Page::Collection(id))))?;
        Ok(id)
    }

    pub(super) fn forget_collection(&mut self, id: u64) -> Result<()> {
        self.cx.update(|cx| Memory::update(cx, |memory| memory.collections.retain(|collection| collection.id != id)));
        Ok(())
    }

    pub(super) async fn overview(&mut self, dir: &Path) -> Result<()> {
        self.start("OVW01");
        let planted = plant(dir)?;
        let Planted { projects, source, bare, alder, birch, hazel } = &planted;
        let porcelain = git(alder, &["--no-optional-locks", "status", "--porcelain=v1"])?;
        let index = index_stamp(alder)?;
        let head = oid(alder, "HEAD")?;
        self.action(Action::Repos(repos::Action::Open))?;
        self.until("the Overview's Library", |tab| tab.ui.repo.is_empty() && tab.ui.repos.open && tab.ui.repos.page() == Page::Library(None)).await?;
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
        if !probes.is_some_and(|(probes, checks)| probes == 1 && checks >= 1) {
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
        self.cx.update(|cx| Memory::update(cx, |memory| memory.add_recent(&gone, now)));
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
        self.calm("Hazel checked again", |model| model.cache().record(hazel).is_some_and(|record| record.summary().is_some())).await?;
        self.pass();

        self.start("OVW04");
        let listed = [alder.clone(), birch.clone(), hazel.clone()];
        let processes = self.overview_read(|_, model, _| model.cache().processes())?;
        let before = self.reopen_manager(&listed).await?;
        let after = self.overview_read(|_, model, _| (model.cache().processes(), checks(model, &listed)))?;
        if after.0 != processes || after.1.iter().zip(&before).any(|(now, then)| now.1 != then.1) {
            return Err(format!("Reopening the manager probed again: {processes} processes before, {after:?} after {before:?}").into());
        }
        let before = self
            .reopen_after(&listed, || {
                fs::write(alder.join("bark.txt"), "bark\n")?;
                git(alder, &["add", "bark.txt"])?;
                Ok(())
            })
            .await?;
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
        self.cx.update_window(self.tab.into(), |_, window, cx| window.draw(cx).clear(cx))?;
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
        self.action(Action::Repos(repos::Action::Open))?;
        let started = Instant::now();
        while self.tab.read_with(self.cx, |tab, _| !tab.ui.repos.open || tab.ui.repos.scanning() || tab.ui.repos.found().len() != MANY)? {
            if started.elapsed() > Duration::from_secs(10) {
                return Err("The services were never found again by the new Overview".into());
            }
            self.cx.background_executor().timer(Duration::from_millis(12)).await;
        }
        let lines = self.tab.read_with(self.cx, |tab, cx| {
            let rows = repos::rows(&tab.ui, cx);
            let mut sections: Vec<&repos::Section> = rows.iter().map(|row| &row.section).collect();
            sections.dedup();
            rows.len() + sections.len()
        })?;
        self.tab.read_with(self.cx, |tab, _| tab.ui.repos.scroll().scroll_to_item(lines - 1, ScrollStrategy::Bottom))?;
        let mut busiest = 0;
        let started = Instant::now();
        loop {
            self.cx.update_window(self.tab.into(), |_, window, cx| window.draw(cx).clear(cx))?;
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
        self.until("the Overview closed at the end", |tab| !tab.ui.repos.open).await?;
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
        let before = self.reopen_after(&listed, || Ok(fs::write(gum.join("trail.txt"), WAYPOINT)?)).await?;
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
        self.until("the Overview closed after Refresh", |tab| !tab.ui.repos.open).await?;
        self.pass();
        self.overview_live(dir, many).await
    }
}

impl Replay<'_> {
    fn collection_called(&mut self, name: &str) -> Result<u64> {
        let named = name.to_owned();
        let found = self.cx.update(move |cx| {
            crate::settings::memory(cx).and_then(|memory| memory.collections.iter().find(|collection| collection.name == named).map(|collection| collection.id))
        });
        found.ok_or_else(|| format!("No collection is called {name}").into())
    }

    pub(super) fn set_pace(&mut self, pace: Pace) -> Result<()> {
        self.cx.update(|cx| {
            let model = overview::model(cx);
            model.update(cx, |overview, _| overview.set_pace(pace));
        });
        Ok(())
    }

    fn tally(&mut self, path: &Path) -> Result<Tally> {
        self.overview_read(|_, model, _| tally(model, path))
    }

    async fn overview_live(&mut self, dir: &Path, many: &Path) -> Result<()> {
        self.start("OVW09");
        let base = dir.join("overview/live");
        let origins = dir.join("overview/live-origins");
        fs::create_dir_all(&base)?;
        fs::create_dir_all(&origins)?;
        let base = fs::canonicalize(&base)?;
        let source = init(&origins, "Larch")?;
        record(&source, "trail.txt", TRAIL, "Plant Larch")?;
        record(&source, ".gitignore", "target/\n", "Leave the build folder out")?;
        let larch = base.join("Larch");
        git(&base, &["clone", "-q", &text(&source)?, &text(&larch)?])?;
        configure(&larch)?;
        let rowan = init(&base, "Rowan")?;
        record(&rowan, "trail.txt", TRAIL, "Plant Rowan")?;
        git(&rowan, &["tag", "-a", "-m", "First release", "v1.0"])?;
        record(&rowan, "notes.txt", NOTE, "Note the ford")?;
        git(&rowan, &["switch", "-q", "--detach", "v1.0"])?;
        let listed = [larch.clone(), rowan.clone()];
        self.action(Action::Repos(repos::Action::Open))?;
        self.action(Action::Repos(repos::Action::UseProjects(base.clone())))?;
        self.until("the live folder searched", |tab| tab.ui.repos.open && !tab.ui.repos.scanning() && tab.ui.repos.found().len() == 2).await?;
        let unwatched = self.overview_read(|_, model, _| (model.watched().len(), listed.iter().all(|path| model.cache().record(path).is_some_and(|record| !record.live))))?;
        if unwatched != (0, true) {
            return Err(format!("The Library alone is watched live: {unwatched:?}").into());
        }
        self.reported(&origins).await?;
        let live = self.watch_as("Live", &listed)?;
        self.until("the Live collection shown", |tab| tab.ui.repos.shown() == Some(live)).await?;
        self.calm("Larch and Rowan checked and watched", |model| {
            model.watched().len() == 2 && listed.iter().all(|path| model.cache().record(path).is_some_and(|record| record.summary().is_some()))
        })
        .await?;
        let before = self.tally(&larch)?;
        fs::write(larch.join("trail.txt"), WAYPOINT)?;
        self.until_overview("Larch's edit seen without Refresh", |tab, _, cx| {
            shown(tab, cx, &larch).is_some_and(|(_, live)| cells(&live).3 == Some("1 changed"))
        })
        .await?;
        self.calm_for(REPORTED, "Larch settled after the edit", |_| true).await?;
        let after = self.tally(&larch)?;
        if (after.processes, after.probes, after.counts) != (before.processes + 1, before.probes + 1, before.counts) {
            return Err(format!("Seeing Larch's edit cost {before:?} to {after:?}").into());
        }
        let live = self.live(&larch)?;
        if cells(&live) != (None, "main", Some("Up to date"), Some("1 changed")) {
            return Err(format!("Larch's row shows {live:?} after the edit").into());
        }
        let fetched = self.overview_read(|_, model, _| model.cache().record(&larch).and_then(|record| record.fetched))?;
        let before = self.tally(&larch)?;
        fs::write(larch.join(".git/FETCH_HEAD"), format!("{}\t\tbranch 'main' of {}\n", oid(&larch, "HEAD")?, text(&source)?))?;
        self.until_overview("the fetch time noticed", |_, model, _| {
            model.cache().record(&larch).is_some_and(|record| record.checks > before.checks && record.fetched.is_some())
        })
        .await?;
        self.calm_for(REPORTED, "Larch settled after FETCH_HEAD", |_| true).await?;
        let after = self.tally(&larch)?;
        if fetched.is_some() || (after.processes, after.probes) != (before.processes, before.probes) {
            return Err(format!("A new FETCH_HEAD alone cost {before:?} to {after:?}, fetched before {fetched:?}").into());
        }
        let before = self.tally(&rowan)?;
        fs::write(rowan.join("trail.txt"), WAYPOINT)?;
        self.until_overview("Rowan's edit seen without Refresh", |tab, _, cx| {
            shown(tab, cx, &rowan).is_some_and(|(_, live)| cells(&live).3 == Some("1 changed"))
        })
        .await?;
        self.calm_for(REPORTED, "Rowan settled after the edit", |_| true).await?;
        let after = self.tally(&rowan)?;
        let live = self.live(&rowan)?;
        if (after.processes, after.probes) != (before.processes + 1, before.probes + 1) || live.branch.0 != "Detached at v1.0" {
            return Err(format!("Seeing Rowan's edit cost {before:?} to {after:?} and shows {live:?}").into());
        }
        self.pass();

        self.start("OVW10");
        let before = self.tally(&larch)?;
        let traffic = self.overview_read(|_, model, _| model.traffic(&larch))?;
        burst(&larch.join("target/debug/deps"), "unit")?;
        self.calm_for(REPORTED, "the build folder asked about once", |model| model.cache().record(&larch).is_some_and(|record| record.questions > before.questions))
            .await?;
        let asked = self.tally(&larch)?;
        let learned = self.overview_read(|_, model, _| model.traffic(&larch))?;
        if (asked.processes, asked.probes, asked.questions) != (before.processes + 1, before.probes, before.questions + 1) || learned.kept != traffic.kept {
            return Err(format!("The first build cost {before:?} to {asked:?} with {traffic:?} to {learned:?}").into());
        }
        burst(&larch.join("target/debug/incremental"), "step")?;
        self.until_overview("the second build seen", |_, model, _| model.traffic(&larch).ignored > learned.ignored).await?;
        self.pause(CALM).await?;
        self.calm_for(REPORTED, "Larch settled after the second build", |_| true).await?;
        let after = self.tally(&larch)?;
        let quiet = self.overview_read(|_, model, _| model.traffic(&larch))?;
        if after != asked || quiet.kept != learned.kept {
            return Err(format!("The second build cost {asked:?} to {after:?} with {learned:?} to {quiet:?}").into());
        }
        fs::write(larch.join("trail.txt"), TRAIL)?;
        self.until_overview("Larch clean again without Refresh", |tab, _, cx| {
            shown(tab, cx, &larch).is_some_and(|(_, live)| cells(&live).3 == Some("Clean"))
        })
        .await?;
        let after = self.tally(&larch)?;
        if after.probes != asked.probes + 1 {
            return Err(format!("Undoing Larch's edit after the builds cost {asked:?} to {after:?}").into());
        }
        self.calm("Larch settled after the builds", |_| true).await?;
        self.pass();
        self.overview_idle(dir, many, &larch, &rowan).await
    }

    async fn overview_idle(&mut self, dir: &Path, many: &Path, larch: &Path, rowan: &Path) -> Result<()> {
        self.start("OVW11");
        let services: Vec<PathBuf> = (1..=MANY).map(|number| many.join(format!("service-{number:02}"))).collect();
        self.action(Action::Repos(repos::Action::UseProjects(many.to_owned())))?;
        self.until("the services listed again", |tab| !tab.ui.repos.scanning() && tab.ui.repos.found().len() == MANY).await?;
        self.reported(&dir.join("overview/live-origins")).await?;
        let gathered = self.watch_as("Services", &services)?;
        self.calm("the services checked and watched", |model| {
            model.watched().len() == MANY + 2
                && services.iter().all(|path| model.watched().contains(path) && model.cache().record(path).is_some_and(|record| record.summary().is_some()))
        })
        .await?;
        self.cx.update(|cx| crate::tabs::activation_changed(false, cx));
        let idle = self.overview_read(|_, model, _| (model.active(), model.cache().limiter().cap()))?;
        if idle != (false, overview::IDLE_LIMIT) {
            return Err(format!("With the window in the background the checks are {idle:?}").into());
        }
        let before = self.overview_read(|_, model, _| checks(model, &services))?;
        self.run_command("repo.refresh")?;
        let mut busiest = 0;
        let started = Instant::now();
        loop {
            self.cx.update_window(self.tab.into(), |_, window, cx| window.draw(cx).clear(cx))?;
            let (running, done) = self.overview_read(|_, model, _| {
                let done = checks(model, &services).iter().zip(&before).all(|(now, then)| now.1 > then.1);
                (model.cache().limiter().running(), done && model.cache().pending() == 0)
            })?;
            busiest = busiest.max(running);
            if done {
                break;
            }
            if started.elapsed() > Duration::from_secs(30) {
                return Err("Refresh never finished in the background".into());
            }
            self.cx.background_executor().timer(Duration::from_millis(2)).await;
        }
        if busiest != overview::IDLE_LIMIT {
            return Err(format!("{busiest} checks ran at once in the background").into());
        }
        let before = self.overview_read(|_, model, _| checks(model, &services))?;
        self.cx.update(|cx| crate::tabs::activation_changed(true, cx));
        self.calm("every service swept on activation", |model| checks(model, &services).iter().zip(&before).all(|(now, then)| now.0 > then.0)).await?;
        let after = self.overview_read(|_, model, _| (model.active(), model.cache().limiter().cap(), checks(model, &services)))?;
        if (after.0, after.1) != (true, overview::LIMIT) || after.2.iter().zip(&before).any(|(now, then)| now.1 != then.1) {
            return Err(format!("Coming back to the window probed {:?} after {before:?}", after.2).into());
        }
        let before = after.2;
        self.cx.update(|cx| {
            if let Some(model) = overview::shared(cx) {
                let slept = std::time::SystemTime::now() - Duration::from_secs(600);
                model.update(cx, |overview, cx| overview.tick(Duration::from_secs(60), slept, cx));
            }
        });
        self.calm("every service swept after a timer that woke late", |model| {
            checks(model, &services).iter().zip(&before).all(|(now, then)| now.0 > then.0)
        })
        .await?;
        let after = self.overview_read(|_, model, _| checks(model, &services))?;
        if after.iter().zip(&before).any(|(now, then)| now.1 != then.1) {
            return Err(format!("Waking after sleep probed {after:?} after {before:?}").into());
        }
        self.forget_collection(gathered)?;
        self.calm("the services no longer watched", |model| model.watched().len() == 2).await?;
        self.pass();
        self.overview_index(dir, larch, rowan).await
    }

    async fn overview_index(&mut self, dir: &Path, larch: &Path, rowan: &Path) -> Result<()> {
        self.start("OVW12");
        let base = dir.join("overview/clones");
        let origins = dir.join("overview/clone-origins");
        fs::create_dir_all(&base)?;
        fs::create_dir_all(&origins)?;
        let base = fs::canonicalize(&base)?;
        let source = init(&origins, "Spruce")?;
        let line = "FastKraken: git for the impatient, one waypoint after another along the ridge.\n".repeat(22);
        for folder in 0..FILES / 100 {
            let folder = source.join(format!("trail-{folder:02}"));
            fs::create_dir(&folder)?;
            for number in 0..100 {
                fs::write(folder.join(format!("waypoint-{number:02}.txt")), format!("{number}\n{line}"))?;
            }
        }
        git(&source, &["add", "-A"])?;
        git(&source, &["commit", "-qm", "Map the ridge"])?;
        self.set_pace(Pace { quiet: Duration::from_secs(1), ..Pace::default() })?;
        let spruce = base.join("Spruce");
        let into = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?.subsec_nanos();
        self.cx.background_executor().timer(Duration::from_nanos(1_000_000_000 - u64::from(into)) + Duration::from_millis(10)).await;
        git(&base, &["clone", "-q", &text(&source)?, &text(&spruce)?])?;
        let index = index_stamp(&spruce)?;
        let porcelain = git(&spruce, &["--no-optional-locks", "status", "--porcelain=v1"])?;
        let head = oid(&spruce, "HEAD")?;
        self.run_command("tab.new")?;
        self.until("a tab for the fresh clone", |tab| tab.ui.repo.is_empty() && !tab.ui.repos.open).await?;
        self.open(&spruce)?;
        self.until("the fresh clone open in its own tab", |tab| tab.ui.repo == "Spruce").await?;
        self.run_command("overview.show")?;
        self.until("the Overview in front again", |tab| tab.ui.repos.open).await?;
        self.action(Action::Repos(repos::Action::UseProjects(base.clone())))?;
        self.action(Action::Repos(repos::Action::Show(Page::Library(None))))?;
        self.until("the fresh clone found", |tab| !tab.ui.repos.scanning() && tab.ui.repos.found().len() == 1).await?;
        self.until_overview("the fresh clone checked", |_, model, _| model.cache().record(&spruce).is_some_and(|record| record.summary().is_some())).await?;
        let first = self.overview_read(|_, model, _| model.cache().record(&spruce).and_then(|record| record.took))?;
        self.run_command("repo.refresh")?;
        let started = Instant::now();
        let mut seen = Vec::new();
        let health = |replay: &mut Self| -> Result<pace::Health> {
            let health = replay.overview_read(|_, model, _| model.cache().record(&spruce).map(|record| record.health.clone()))?;
            health.ok_or_else(|| "The fresh clone has no record".into())
        };
        loop {
            self.cx.update_window(self.tab.into(), |_, window, cx| window.draw(cx).clear(cx))?;
            let health = health(self)?;
            if seen.last() != Some(&health.index) {
                seen.push(health.index);
            }
            if health.index == Index::Stale {
                break;
            }
            if started.elapsed() > Duration::from_secs(30) {
                return Err(format!("The fresh clone went through {seen:?}, first taking {first:?}, now {health:?}").into());
            }
            self.cx.background_executor().timer(Duration::from_millis(12)).await;
        }
        self.pause(Duration::from_millis(2_500)).await?;
        let waiting = health(self)?;
        if waiting.index != Index::Stale || waiting.refreshes != 0 || index_stamp(&spruce)? != index {
            return Err(format!("The index was refreshed while a tab had the clone open: {waiting:?}").into());
        }
        self.run_command("overview.show")?;
        self.until("the fresh clone's tab in front", |tab| tab.ui.repo == "Spruce").await?;
        self.run_command("tab.close")?;
        self.until("the clone's tab closed", |tab| tab.ui.repo.is_empty()).await?;
        self.run_command("overview.show")?;
        self.until("the Overview in front after closing the clone", |tab| tab.ui.repos.open).await?;
        loop {
            self.cx.update_window(self.tab.into(), |_, window, cx| window.draw(cx).clear(cx))?;
            let health = health(self)?;
            if seen.last() != Some(&health.index) {
                seen.push(health.index);
            }
            if health.refreshes > 0 && health.index == Index::Normal && self.overview_read(|_, model, _| model.settled())? {
                break;
            }
            if started.elapsed() > Duration::from_secs(40) {
                return Err(format!("The fresh clone went through {seen:?}, first taking {first:?}, now {health:?}").into());
            }
            self.cx.background_executor().timer(Duration::from_millis(12)).await;
        }
        let health = self.overview_read(|_, model, _| model.cache().record(&spruce).map(|record| record.health.clone()))?.ok_or("The fresh clone has no record")?;
        let slowest = health.full.max(first).unwrap_or_default();
        if !seen.contains(&Index::Stale)
            || health.refreshes != 1
            || health.last.is_none_or(|last| last >= slowest)
            || index_stamp(&spruce)? == index
        {
            return Err(format!("The fresh clone went through {seen:?}, first taking {first:?}, ending at {health:?}").into());
        }
        let live = self.live(&spruce)?;
        if cells(&live) != (None, "main", Some("Up to date"), Some("Clean")) {
            return Err(format!("The refreshed clone shows {live:?}").into());
        }
        git_is(&spruce, &["--no-optional-locks", "status", "--porcelain=v1"], &porcelain)?;
        git_is(&spruce, &["rev-parse", "HEAD"], &format!("{head}\n"))?;
        self.cx.update(|cx| Memory::update(cx, |memory| memory.remove_recent(&spruce)));
        self.set_pace(Pace::default())?;
        self.pass();
        self.overview_lifetime(dir, larch, rowan).await
    }

    pub(super) async fn stops_watching(&mut self, way: &str, edited: &Path, listed: &[PathBuf]) -> Result<()> {
        self.until_overview(&format!("the status checks stopped by {way}"), |_, model, _| stopped(model)).await?;
        let before = self.overview_read(|_, model, _| (model.cache().processes(), checks(model, listed)))?;
        let contents = fs::read_to_string(edited)?;
        fs::write(edited, if contents == TRAIL { WAYPOINT } else { TRAIL })?;
        self.pause(CALM * 2).await?;
        let after = self.overview_read(|_, model, _| (model.cache().processes(), checks(model, listed), stopped(model)))?;
        if (after.0, &after.1, after.2) != (before.0, &before.1, true) {
            return Err(format!("After {way} an edit still led to checks: {before:?} then {after:?}").into());
        }
        Ok(())
    }

    async fn watching(&mut self, listed: &[PathBuf]) -> Result<()> {
        self.calm("the manager watching again", |model| model.cache().running() && model.watched().len() == listed.len() && model.armed() && model.listening())
            .await
    }

    async fn overview_lifetime(&mut self, dir: &Path, larch: &Path, rowan: &Path) -> Result<()> {
        self.start("OVW13");
        let listed = [larch.to_owned(), rowan.to_owned()];
        let edited = larch.join("trail.txt");
        let live = self.collection_called("Live")?;
        self.action(Action::Repos(repos::Action::UseProjects(larch.parent().ok_or("Larch has no folder")?.to_owned())))?;
        self.until("the live folder listed again", |tab| !tab.ui.repos.scanning() && tab.ui.repos.found().len() == 2).await?;
        self.action(Action::Repos(repos::Action::Show(Page::Collection(live))))?;
        self.watching(&listed).await?;
        self.action(Action::Repos(repos::Action::Close))?;
        self.until("the Overview closed", |tab| !tab.ui.repos.open).await?;
        self.stops_watching("closing the Overview", &edited, &listed).await?;
        self.key("ctrl-cmd-o")?;
        self.until("the Overview back on Live", |tab| tab.ui.repos.open && tab.ui.repos.shown() == Some(live)).await?;
        self.watching(&listed).await?;
        self.key("ctrl-cmd-o")?;
        self.until("the tab before the Overview in front", |tab| !tab.ui.repos.open).await?;
        let before = self.overview_read(|_, model, _| checks(model, &listed))?;
        let contents = fs::read_to_string(&edited)?;
        fs::write(&edited, if contents == TRAIL { WAYPOINT } else { TRAIL })?;
        self.until_overview("Larch's edit seen with the Overview behind another tab", |_, model, _| {
            checks(model, &listed).first().zip(before.first()).is_some_and(|(now, then)| now.1 > then.1)
        })
        .await?;
        self.watching(&listed).await?;
        self.key("ctrl-cmd-o")?;
        self.until("the Overview in front once more", |tab| tab.ui.repos.open).await?;
        self.action(Action::Repos(repos::Action::OpenRepository(rowan.to_owned())))?;
        self.until("Rowan open in a tab of its own", |tab| tab.ui.repo == "Rowan" && !tab.ui.repos.open).await?;
        let kept = self.tab.read_tab(self.cx, 0, |tab, _| tab.ui.repos.open && tab.ui.repos.focus() == Some(rowan))?;
        if kept != Some(true) || self.tab.tabs(self.cx)? != (3, 2) {
            return Err(format!("Opening Rowan from the Overview left {:?} with the Overview kept {kept:?}", self.tab.tabs(self.cx)?).into());
        }
        self.watching(&listed).await?;
        self.action(Action::Tabs(crate::tabs::Action::Close(Some(1))))?;
        self.until("the empty tab closed", |_| true).await?;
        self.action(Action::Repos(repos::Action::Close))?;
        self.until("the Overview closed from Rowan's tab", |tab| tab.ui.repo == "Rowan").await?;
        if self.tab.tabs(self.cx)? != (1, 0) {
            return Err(format!("Closing the Overview from Rowan's tab left {:?}", self.tab.tabs(self.cx)?).into());
        }
        self.stops_watching("closing the Overview from another tab", &edited, &listed).await?;
        self.forget_collection(live)?;
        self.pass();
        self.collections(dir, larch, rowan).await
    }
}
