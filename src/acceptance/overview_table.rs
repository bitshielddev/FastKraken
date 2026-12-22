use super::collections::Row;
use super::*;
use crate::{
    collections,
    commands::Target,
    overview::{Condition, Pace, Section},
    repos::{self, Page, Show, table},
    settings::Memory,
    tabs,
};
use gpui::Focusable;

const STASHED_DAYS: i64 = 21;

struct Grove {
    base: PathBuf,
    hub: PathBuf,
    solo: PathBuf,
    quiet: PathBuf,
    behind: PathBuf,
    ahead: PathBuf,
    diverged: PathBuf,
    gone: PathBuf,
    unpublished: PathBuf,
    dirty: PathBuf,
    stashy: PathBuf,
    detached: PathBuf,
    conflict: PathBuf,
    fallen: PathBuf,
}

impl Grove {
    fn all(&self) -> Vec<PathBuf> {
        [
            &self.quiet,
            &self.behind,
            &self.ahead,
            &self.diverged,
            &self.gone,
            &self.unpublished,
            &self.dirty,
            &self.stashy,
            &self.detached,
            &self.conflict,
            &self.fallen,
        ]
        .into_iter()
        .cloned()
        .collect()
    }
}

pub(super) fn utf8(path: &Path) -> Result<&str> {
    path.to_str().ok_or_else(|| "The sandbox path is not UTF-8".into())
}

pub(super) fn own(root: &Path) -> Result<()> {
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

pub(super) fn cloned(base: &Path, origin: &Path, name: &str) -> Result<PathBuf> {
    let path = base.join("trees").join(name);
    git(base, &["clone", "-q", utf8(origin)?, utf8(&path)?])?;
    own(&path)?;
    Ok(fs::canonicalize(path)?)
}

fn aged_stash(root: &Path, days: i64) -> Result<()> {
    let log = root.join(".git/logs/refs/stash");
    let line = fs::read_to_string(&log)?;
    let (head, message) = line.split_once('\t').ok_or("The stash log has no message")?;
    let mut fields: Vec<String> = head.split(' ').map(str::to_owned).collect();
    let at = fields.len().checked_sub(2).ok_or("The stash log line is short")?;
    let stamp: i64 = fields[at].parse()?;
    fields[at] = (stamp - days * 86_400).to_string();
    fs::write(&log, format!("{}\t{message}", fields.join(" ")))?;
    Ok(())
}

fn grove(dir: &Path) -> Result<Grove> {
    let base = dir.join("grove");
    for folder in ["origins", "trees"] {
        fs::create_dir_all(base.join(folder))?;
    }
    let base = fs::canonicalize(base)?;
    let seed = init(&base.join("origins"), "Seed")?;
    record(&seed, "trail.txt", TRAIL, "Lay the trail")?;
    let hub = base.join("origins/Hub.git");
    git(&base, &["clone", "-q", "--bare", utf8(&seed)?, utf8(&hub)?])?;
    git(&seed, &["switch", "-qc", "topic"])?;
    record(&seed, "topic.txt", "topic\n", "Scout the topic")?;
    git(&seed, &["push", "-q", utf8(&hub)?, "topic"])?;
    git(&seed, &["switch", "-q", "main"])?;
    let behind = cloned(&base, &hub, "Behind")?;
    let diverged = cloned(&base, &hub, "Diverged")?;
    let gone = cloned(&base, &hub, "Gone")?;
    git(&gone, &["switch", "-q", "topic"])?;
    git(&seed, &["push", "-q", utf8(&hub)?, "--delete", "topic"])?;
    git(&gone, &["fetch", "-q", "--prune"])?;
    record(&seed, "more.txt", "more\n", "Extend the trail")?;
    record(&seed, "camp.txt", "camp\n", "Mark the camp")?;
    git(&seed, &["push", "-q", utf8(&hub)?, "main"])?;
    git(&behind, &["fetch", "-q"])?;
    git(&diverged, &["fetch", "-q"])?;
    record(&diverged, "mine.txt", "mine\n", "Take a shortcut")?;
    let quiet = cloned(&base, &hub, "Quiet")?;
    let unpublished = cloned(&base, &hub, "Unpublished")?;
    git(&unpublished, &["switch", "-qc", "feature"])?;
    record(&unpublished, "feature.txt", "feature\n", "Start the feature")?;
    let detached = cloned(&base, &hub, "Detached")?;
    git(&detached, &["switch", "-q", "--detach", "HEAD~1"])?;
    let dirty = cloned(&base, &hub, "Dirty")?;
    fs::write(dirty.join("trail.txt"), WAYPOINT)?;
    fs::write(dirty.join("new.txt"), "one\ntwo\nthree\n")?;
    git(&dirty, &["add", "new.txt"])?;
    let stashy = cloned(&base, &hub, "Stashy")?;
    fs::write(stashy.join("trail.txt"), WAYPOINT)?;
    git(&stashy, &["stash", "push", "-q", "-m", "Kept aside"])?;
    aged_stash(&stashy, STASHED_DAYS)?;
    let conflict = cloned(&base, &hub, "Conflict")?;
    git(&conflict, &["switch", "-qc", "side"])?;
    record(&conflict, "trail.txt", "side\n", "Take the side path")?;
    git(&conflict, &["switch", "-q", "main"])?;
    record(&conflict, "trail.txt", "main\n", "Keep to the main path")?;
    if git(&conflict, &["merge", "-q", "side"]).is_ok() || !conflict.join(".git/MERGE_HEAD").is_file() {
        return Err("The Conflict merge did not stop at its conflict".into());
    }
    let solo = base.join("origins/Solo.git");
    git(&base, &["clone", "-q", "--bare", utf8(&seed)?, utf8(&solo)?])?;
    let ahead = cloned(&base, &solo, "Ahead")?;
    record(&ahead, "ahead.txt", "ahead\n", "Push me")?;
    let fallen = base.join("trees/Fallen");
    Ok(Grove { base, hub, solo, quiet, behind, ahead, diverged, gone, unpublished, dirty, stashy, detached, conflict, fallen })
}

fn said(lines: &[table::Line]) -> Vec<String> {
    lines
        .iter()
        .map(|line| match line {
            table::Line::Heading(section, count) => format!("§ {} {count}", section.title()),
            table::Line::Row(row) => format!("{}: {}", row.row.name, row.verdict.as_ref().map_or("…", |verdict| verdict.reason.as_str())),
        })
        .collect()
}

fn names(lines: &[table::Line]) -> Vec<String> {
    lines.iter().filter_map(table::Line::row).map(|row| row.row.name.clone()).collect()
}

fn ids(rows: &[Row]) -> Vec<&'static str> {
    rows.iter().map(|row| row.id).collect()
}

impl Replay<'_> {
    pub(super) fn table(&mut self) -> Result<table::Shown> {
        Ok(self.tab.read_with(self.cx, |tab, cx| table::shown(&tab.ui, cx))?)
    }

    pub(super) fn needs(&mut self) -> Result<Option<(usize, bool)>> {
        Ok(self.cx.update(|cx| tabs::strip(cx).and_then(|strip| strip.tabs.first().and_then(|shown| shown.needs))))
    }

    async fn strip_needs(&mut self, description: &str, wanted: Option<(usize, bool)>) -> Result<()> {
        let start = Instant::now();
        loop {
            self.cx.update_window(self.tab.into(), |_, window, cx| window.draw(cx).clear(cx))?;
            let shown = self.needs()?;
            if shown == wanted {
                return Ok(());
            }
            if start.elapsed() > Duration::from_secs(20) {
                return Err(format!("Timed out waiting for {description}: the tab shows {shown:?}").into());
            }
            self.cx.background_executor().timer(Duration::from_millis(12)).await;
        }
    }

    pub(super) fn ranked(&mut self, path: &Path) -> Result<table::Ranked> {
        let wanted = path.to_owned();
        let found = self.tab.read_with(self.cx, move |tab, cx| table::ranked(&tab.ui, cx).into_iter().find(|row| row.row.path == wanted))?;
        found.ok_or_else(|| format!("{} is not in the table", path.display()).into())
    }

    async fn table_shows(&mut self, description: &str, predicate: impl Fn(&[table::Line]) -> bool) -> Result<()> {
        let start = Instant::now();
        loop {
            self.cx.update_window(self.tab.into(), |_, window, cx| window.draw(cx).clear(cx))?;
            let shown = self.table()?;
            if shown.sectioned && predicate(&shown.lines) {
                return Ok(());
            }
            if start.elapsed() > Duration::from_secs(20) {
                return Err(format!("Timed out waiting for {description}: {:?}", said(&shown.lines)).into());
            }
            self.cx.background_executor().timer(Duration::from_millis(12)).await;
        }
    }

    pub(super) async fn overview_table(&mut self, base: &Path) -> Result<()> {
        self.start("OVW35");
        let grove = grove(base)?;
        self.set_pace(Pace { confirm: Duration::from_millis(1500), glimpse: Duration::from_millis(400), ..Pace::default() })?;
        let id = self.watch_as("Grove", &grove.all())?;
        self.until("the Grove collection shown", |tab| tab.ui.repos.page() == Page::Collection(id)).await?;
        let early = self.table()?;
        if early.all.len() != 11 {
            return Err(format!("Grove lists {} rows", early.all.len()).into());
        }
        let short = git(&grove.detached, &["rev-parse", "--short=8", "HEAD"])?.trim().to_owned();
        let fallen = format!("Fallen: No longer at {}", crate::overview::rank::homely(&grove.fallen));
        let wanted = vec![
            "§ Needs you 2".to_owned(),
            "Conflict: Merge stopped on a conflict".to_owned(),
            fallen,
            "§ Worth a look 8".to_owned(),
            "Diverged: Diverged: 1 to push, 2 to pull".to_owned(),
            "Gone: Upstream branch was deleted".to_owned(),
            "Ahead: 1 commit to push".to_owned(),
            "Unpublished: Not published yet".to_owned(),
            "Behind: 2 behind, clean: safe to pull".to_owned(),
            "Dirty: 2 files changed, 1 staged".to_owned(),
            format!("Stashy: 1 stash, {} weeks old", STASHED_DAYS / 7),
            format!("Detached: Detached at {short}"),
            "§ All quiet 1".to_owned(),
            "Quiet: Clean and up to date".to_owned(),
        ];
        let expected = wanted.clone();
        self.table_shows("every row ranked with its reason", move |lines| said(lines) == expected).await?;
        let quiet = self.ranked(&grove.quiet)?;
        let cells = self.overview_read(|_, model, _| {
            let record = model.cache().record(&quiet.row.path);
            table::cells(&quiet, record, None, view::now())
        })?;
        if cells.branch.as_deref() != Some("main") || cells.sync.as_deref() != Some("Up to date") || cells.changes.as_deref() != Some("Clean") || cells.last.is_none() {
            return Err(format!("Quiet's cells read {cells:?}").into());
        }
        self.pass();
        self.overview_attention(&grove, id).await
    }

    async fn overview_attention(&mut self, grove: &Grove, id: u64) -> Result<()> {
        self.start("OVW36");
        let paths = grove.all();
        self.until_overview("both rows needing you counted after a second check", |_, model, _| model.needs(&paths).0 == 2).await?;
        let tangle = cloned(&grove.base, &grove.hub, "Tangle")?;
        let added = tangle.clone();
        self.cx.update(move |cx| {
            Memory::update(cx, |memory| {
                if let Some(collection) = collections::find_mut(&mut memory.collections, id) {
                    let _ = collection.add(&added);
                }
            })
        });
        let watched = tangle.clone();
        self.table_shows("Tangle quiet", move |lines| lines.iter().filter_map(table::Line::row).any(|row| row.row.path == watched && row.condition() == Some(Condition::Quiet)))
            .await?;
        self.key("cmd-2")?;
        self.until("another tab in front", |tab| !tabs::is_overview(tab)).await?;
        git(&tangle, &["switch", "-qc", "side"])?;
        record(&tangle, "trail.txt", "side\n", "Take the side path")?;
        git(&tangle, &["switch", "-q", "main"])?;
        record(&tangle, "trail.txt", "main\n", "Keep to the main path")?;
        if git(&tangle, &["merge", "-q", "side"]).is_ok() {
            return Err("The Tangle merge did not stop".into());
        }
        let mut all = paths.clone();
        all.push(tangle.clone());
        let first = tangle.clone();
        self.until_overview("Tangle seen to need you", move |_, model, _| {
            model.cache().record(&first).is_some_and(|record| record.attention.needs())
        })
        .await?;
        let held = self.overview_read(|_, model, _| model.needs(&all))?;
        if held.0 != 2 {
            return Err(format!("A need was counted at its first check: {held:?}").into());
        }
        let counted = all.clone();
        self.until_overview("Tangle counted after holding for two checks", move |_, model, _| model.needs(&counted) == (3, true)).await?;
        self.strip_needs("the Overview tab showing three unseen", Some((3, true))).await?;
        self.pass();
        self.start("OVW37");
        self.key("ctrl-cmd-o")?;
        self.until("the Overview in front", tabs::is_overview).await?;
        let looked = all.clone();
        self.until_overview("the new need looked at once in view", move |_, model, _| model.needs(&looked) == (3, false)).await?;
        self.strip_needs("the Overview tab count grey once the rows were seen", Some((3, false))).await?;
        let seen = self.ranked(&tangle)?;
        if seen.unseen {
            return Err("Tangle still shows the changed dot after it was in view".into());
        }
        fs::write(grove.quiet.join("trail.txt"), WAYPOINT)?;
        let quiet = grove.quiet.clone();
        self.until_overview("Quiet changed", move |_, model, _| {
            model.cache().record(&quiet).is_some_and(|record| record.attention.condition() == Some(Condition::Changed))
        })
        .await?;
        let quiet = grove.quiet.clone();
        let dotted = self.tab.read_with(self.cx, move |tab, cx| table::ranked(&tab.ui, cx).into_iter().any(|row| row.row.path == quiet && row.unseen))?;
        let quiet = grove.quiet.clone();
        self.until_overview("Quiet's change seen", move |_, model, _| model.cache().record(&quiet).is_some_and(|record| !record.attention.unseen())).await?;
        if !dotted {
            return Err("A changed row showed no dot before it was seen".into());
        }
        git(&grove.quiet, &["checkout", "--", "trail.txt"])?;
        self.pass();
        self.overview_keep(grove, &tangle, all).await
    }

    async fn overview_keep(&mut self, grove: &Grove, tangle: &Path, all: Vec<PathBuf>) -> Result<()> {
        self.start("OVW38");
        self.action(Action::Repos(repos::Action::Keep(grove.detached.clone(), true)))?;
        self.table_shows("Detached kept at the top of Worth a look", |lines| names(lines).get(3).map(String::as_str) == Some("Detached")).await?;
        let kept = self.menu_of(Target::Row(grove.detached.clone()))?;
        if !kept.iter().any(|row| row.id == "overview.row-keep" && row.title == "Stop keeping at top") {
            return Err(format!("The kept row's menu offers {:?}", ids(&kept)).into());
        }
        self.action(Action::Repos(repos::Action::Keep(grove.detached.clone(), false)))?;
        self.table_shows("Detached back in its place", |lines| names(lines).get(10).map(String::as_str) == Some("Detached")).await?;
        self.action(Action::Repos(repos::Action::Mute(tangle.to_owned(), true)))?;
        let muted = all.clone();
        self.until_overview("a muted need no longer counted", move |_, model, _| model.needs(&muted).0 == 2).await?;
        let last = tangle.to_owned();
        self.table_shows("the muted row last of Needs you", move |lines| {
            lines.iter().position(|line| line.row().is_some_and(|row| row.row.path == last && row.muted)) == Some(3)
        })
        .await?;
        git(tangle, &["merge", "--abort"])?;
        let quieted = tangle.to_owned();
        self.until_overview("Tangle quiet again", move |_, model, _| {
            model.cache().record(&quieted).is_some_and(|record| !record.attention.needs() && !record.attention.muted())
        })
        .await?;
        if git(tangle, &["merge", "-q", "side"]).is_ok() {
            return Err("The Tangle merge did not stop again".into());
        }
        let again = all.clone();
        self.until_overview("the mute gone once the row changed", move |_, model, _| model.needs(&again).0 == 3).await?;
        self.pass();
        self.start("OVW39");
        let before = self.table()?.lines.iter().position(|line| line.row().is_some_and(|row| row.row.path == tangle));
        for (inside, what) in [(true, "The pointer over the table did not hold its order"), (false, "The order stayed held after the pointer left the window")] {
            self.cx.update_window(self.tab.into(), |_, window, cx| {
                window.draw(cx).clear(cx);
                let size = window.viewport_size();
                let (position, modifiers) = (gpui::point(size.width / 2., size.height / 2.), gpui::Modifiers::default());
                window.dispatch_event(
                    if inside {
                        gpui::PlatformInput::MouseMove(gpui::MouseMoveEvent { position, pressed_button: None, modifiers })
                    } else {
                        gpui::PlatformInput::MouseExited(gpui::MouseExitEvent { position, pressed_button: None, modifiers })
                    },
                    cx,
                );
            })?;
            if self.tab.read_with(self.cx, |tab, _| tab.ui.repos.held())? != inside {
                return Err(what.into());
            }
        }
        self.action(Action::Repos(repos::Action::Hover(true)))?;
        if !self.tab.read_with(self.cx, |tab, _| tab.ui.repos.held())? {
            return Err("Pointing at the table did not hold its order".into());
        }
        git(tangle, &["merge", "--abort"])?;
        let still = tangle.to_owned();
        self.until_overview("Tangle left with a commit to push under the pointer", move |_, model, _| {
            model.cache().record(&still).is_some_and(|record| record.attention.condition() == Some(Condition::Ahead))
        })
        .await?;
        let held = self.table()?;
        let place = held.lines.iter().position(|line| line.row().is_some_and(|row| row.row.path == tangle));
        if place.is_none() || place != before || !held.moved {
            return Err(format!("A row moved under the pointer: {:?}", said(&held.lines)).into());
        }
        self.action(Action::Repos(repos::Action::Resort))?;
        let moved = tangle.to_owned();
        self.table_shows("Re-sort moving Tangle to Worth a look", move |lines| {
            let quiet = lines.iter().position(|line| matches!(line, table::Line::Heading(Section::Worth, _)));
            let at = lines.iter().position(|line| line.row().is_some_and(|row| row.row.path == moved));
            quiet.zip(at).is_some_and(|(quiet, at)| at > quiet)
        })
        .await?;
        self.action(Action::Menu(Some(view::Menu::Object {
            target: Target::Row(tangle.to_owned()),
            at: Default::default(),
        })))?;
        let cursor = crate::commands::Cursor { row: Some(0), ..Default::default() };
        self.action(Action::MenuHover(cursor))?;
        self.action(Action::Repos(repos::Action::Hover(false)))?;
        if self.tab.read_with(self.cx, |tab, _| tab.ui.repos.held())? {
            return Err("The order stayed held after the pointer left".into());
        }
        let same_menu = |tab: &Tab| {
            matches!(&tab.ui.menu, Some(view::Menu::Object { target: Target::Row(path), .. }) if path == tangle)
                && tab.ui.menu_cursor == cursor
        };
        if !self.tab.read_with(self.cx, |tab, _| same_menu(tab))? {
            return Err("Entering the row menu dismissed it or changed its hovered choice".into());
        }
        self.action(Action::Repos(repos::Action::Hover(true)))?;
        if !self.tab.read_with(self.cx, |tab, _| same_menu(tab) && tab.ui.repos.held())? {
            return Err("Returning to the table lost the menu or did not hold its order".into());
        }
        self.key("escape")?;
        if self.tab.read_with(self.cx, |tab, _| tab.ui.menu.is_some())? {
            return Err("Escape did not dismiss the row menu after hovering".into());
        }
        self.key("cmd-2")?;
        self.until("another tab in front of the held Overview", |tab| !tabs::is_overview(tab)).await?;
        self.key("ctrl-cmd-o")?;
        self.until("the Overview back in front", tabs::is_overview).await?;
        if self.tab.read_with(self.cx, |tab, _| tab.ui.repos.held())? {
            return Err("The order stayed held after the Overview went behind with the pointer over the list".into());
        }
        self.pass();
        self.overview_filters(grove).await
    }

    async fn overview_filters(&mut self, grove: &Grove) -> Result<()> {
        self.start("OVW40");
        self.key("cmd-f")?;
        let focused = self.tab.update(self.cx, |tab, window, cx| tab.ui.repos.filter.focus_handle(cx).is_focused(window))?;
        if !focused {
            return Err("Cmd-F did not focus the Overview filter".into());
        }
        self.tab.update(self.cx, |tab, _, cx| tab.ui.repos.filter.update(cx, |field, cx| field.set_text("beh", cx)))?;
        self.table_shows("only Behind matching the filter", |lines| names(lines) == ["Behind"]).await?;
        self.key("escape")?;
        self.table_shows("the filter cleared by Escape", |lines| names(lines).len() == 12).await?;
        let shown = self.table()?;
        let counts = table::counts(&shown.all);
        if counts != (table::Counts { all: 12, needs: 2, worth: 9, changes: 2, behind: 2, ahead: 4 }) {
            return Err(format!("The Show counts read {counts:?}").into());
        }
        let branches = table::checked_out(&shown.all);
        if branches.first() != Some(&("main".to_owned(), 8)) || branches.len() != 1 {
            return Err(format!("Checked out lists {branches:?}").into());
        }
        self.action(Action::Repos(repos::Action::Showing(Show::Behind)))?;
        self.table_shows("Behind and Diverged shown for Behind", |lines| names(lines) == ["Diverged", "Behind"]).await?;
        self.action(Action::Repos(repos::Action::Showing(Show::Branch("topic".to_owned()))))?;
        self.table_shows("Gone shown for topic", |lines| names(lines) == ["Gone"]).await?;
        self.action(Action::Repos(repos::Action::Showing(Show::Needs)))?;
        self.tab.update(self.cx, |tab, _, cx| tab.ui.repos.filter.update(cx, |field, cx| field.set_text("quiet", cx)))?;
        self.table_shows("no match in Needs you", |lines| lines.is_empty()).await?;
        self.action(Action::Repos(repos::Action::ClearFilter))?;
        self.table_shows("everything back after Clear filter", |lines| names(lines).len() == 12).await?;
        if self.tab.read_with(self.cx, |tab, _| *tab.ui.repos.show() != Show::All)? {
            return Err("Clear filter left a Show filter on".into());
        }
        self.pass();
        self.overview_ticks(grove).await
    }

    async fn overview_ticks(&mut self, grove: &Grove) -> Result<()> {
        self.start("OVW41");
        self.action(Action::Repos(repos::Action::Focus(grove.conflict.clone())))?;
        self.key("down")?;
        let focus = self.tab.read_with(self.cx, |tab, _| tab.ui.repos.focus().map(Path::to_path_buf))?;
        if focus.as_deref() != Some(grove.fallen.as_path()) || !self.tab.read_with(self.cx, |tab, _| tab.ui.repos.picked().is_empty())? {
            return Err(format!("Down moved the focus to {focus:?} or ticked a row").into());
        }
        self.key("shift-down")?;
        self.key("shift-down")?;
        let picked = self.tab.read_with(self.cx, |tab, _| tab.ui.repos.picked().clone())?;
        let wanted: std::collections::BTreeSet<PathBuf> = [grove.diverged.clone(), grove.gone.clone()].into_iter().collect();
        if picked != wanted {
            return Err(format!("Shift-Down ticked {picked:?}").into());
        }
        self.key("space")?;
        if self.tab.read_with(self.cx, |tab, _| tab.ui.repos.picked().contains(&grove.gone))? {
            return Err("Space did not untick the focused row".into());
        }
        self.action(Action::Repos(repos::Action::PickNone))?;
        let order: Vec<(PathBuf, bool)> = self.table()?.lines.iter().filter_map(table::Line::row).map(|row| (row.row.path.clone(), row.row.missing)).collect();
        if order.len() < 4 || !order[..4].iter().any(|(_, missing)| *missing) {
            return Err(format!("The first four rows are {order:?}").into());
        }
        self.action(Action::Repos(repos::Action::Pick(order[0].0.clone())))?;
        self.action(Action::Repos(repos::Action::TickRange(order[3].0.clone())))?;
        let picked = self.tab.read_with(self.cx, |tab, _| tab.ui.repos.picked().clone())?;
        let wanted: std::collections::BTreeSet<PathBuf> = order[..4].iter().filter(|(_, missing)| !missing).map(|(path, _)| path.clone()).collect();
        if picked != wanted {
            return Err(format!("Shift-click ticked {picked:?}").into());
        }
        self.action(Action::Repos(repos::Action::PickNone))?;
        self.key("cmd-a")?;
        let ticked = self.tab.read_with(self.cx, |tab, _| tab.ui.repos.picked().len())?;
        if ticked != 11 {
            return Err(format!("Cmd-A ticked {ticked} rows, not the 11 present").into());
        }
        let menu = self.menu_of(Target::Row(grove.behind.clone()))?;
        let titles: Vec<String> = menu.iter().map(|row| row.title.clone()).collect();
        let wanted = [
            "Open",
            "Open 11 in tabs",
            "Fetch 11 repositories",
            "Pull 11 repositories…",
            "Push 11 repositories…",
            "Switch branch…",
            "Copy path",
            "Show in Finder",
            "Add to favourites",
            "Set display name…",
            "Keep at top",
            "Mute until it changes",
            "Add to collection",
            "Remove from Grove",
        ];
        if titles != wanted {
            return Err(format!("The row menu offers {titles:?}").into());
        }
        self.action(Action::Repos(repos::Action::Showing(Show::Behind)))?;
        self.table_shows("Behind and Diverged shown with every row ticked", |lines| names(lines) == ["Diverged", "Behind"]).await?;
        let visible = self.tab.read_with(self.cx, |tab, cx| repos::ticked(&tab.ui, cx).len())?;
        let titles: Vec<String> = self.menu_of(Target::Row(grove.behind.clone()))?.iter().map(|row| row.title.clone()).collect();
        if visible != 2 || !titles.iter().any(|title| title == "Open 2 in tabs") || !titles.iter().any(|title| title == "Fetch 2 repositories") {
            return Err(format!("With 9 ticked rows hidden, {visible} count as ticked and the menu offers {titles:?}").into());
        }
        self.action(Action::Repos(repos::Action::Showing(Show::All)))?;
        self.key("escape")?;
        self.key("tab")?;
        let into = self.tab.update(self.cx, |tab, window, _| tab.ui.repos.panel.is_focused(window))?;
        if !self.tab.read_with(self.cx, |tab, _| tab.ui.repos.picked().is_empty())? || !into {
            return Err("Escape left ticks, or Tab did not move into the panel".into());
        }
        self.key("escape")?;
        self.key("escape")?;
        if self.tab.read_with(self.cx, |tab, _| tab.ui.repos.focus().is_some())? {
            return Err("Escape did not clear the focus".into());
        }
        self.pass();
        self.overview_panel(grove).await
    }

    async fn overview_panel(&mut self, grove: &Grove) -> Result<()> {
        self.start("OVW42");
        self.action(Action::Repos(repos::Action::Focus(grove.dirty.clone())))?;
        let dirty = grove.dirty.clone();
        self.until("Dirty's details read", move |tab| {
            tab.ui.repos.detail().is_some_and(|detail| detail.path == dirty && detail.read.as_ref().is_ok_and(|read| !read.mine.is_empty()))
        })
        .await?;
        let read = self.tab.read_with(self.cx, |tab, _| tab.ui.repos.detail().and_then(|detail| detail.read.clone().ok()))?.ok_or("No details")?;
        let staged: Vec<(String, Option<usize>, Option<usize>)> = read.staged.iter().map(|file| (file.path.clone(), file.added, file.removed)).collect();
        let unstaged: Vec<(String, Option<usize>, Option<usize>)> = read.unstaged.iter().map(|file| (file.path.clone(), file.added, file.removed)).collect();
        if staged != [("new.txt".to_owned(), Some(3), Some(0))] || unstaged != [("trail.txt".to_owned(), Some(1), Some(0))] || read.mine.len() != 3 {
            return Err(format!("Dirty's panel reads staged {staged:?}, unstaged {unstaged:?}, {} commits", read.mine.len()).into());
        }
        self.action(Action::Repos(repos::Action::Focus(grove.diverged.clone())))?;
        let diverged = grove.diverged.clone();
        self.until("Diverged's details read", move |tab| tab.ui.repos.detail().is_some_and(|detail| detail.path == diverged && detail.read.is_ok())).await?;
        let read = self.tab.read_with(self.cx, |tab, _| tab.ui.repos.detail().and_then(|detail| detail.read.clone().ok()))?.ok_or("No details")?;
        let incoming: Vec<&str> = read.incoming.iter().map(|commit| commit.subject.as_str()).collect();
        let mine: Vec<(&str, bool)> = read.mine.iter().map(|(commit, unpushed)| (commit.subject.as_str(), *unpushed)).collect();
        if incoming != ["Mark the camp", "Extend the trail"] || mine.first() != Some(&("Take a shortcut", true)) || mine.get(1).is_none_or(|(_, unpushed)| *unpushed) {
            return Err(format!("Diverged's panel reads incoming {incoming:?} and its branch {mine:?}").into());
        }
        let offers = self.tab.read_with(self.cx, |tab, cx| repos::panel::focused_offers(&tab.ui, cx))?.ok_or("No buttons for Diverged")?;
        let said: Vec<(repos::Kind, Option<String>)> = offers.iter().map(|offer| (offer.kind, offer.blocked.clone())).collect();
        let wanted = vec![
            (repos::Kind::Fetch, None),
            (repos::Kind::Pull, Some("main and origin/main have both moved on, so a fast-forward can't work; merge or rebase in its tab".to_owned())),
            (repos::Kind::Push, Some("Pull first: origin/main has commits main lacks, and FastKraken never forces a push".to_owned())),
        ];
        if said != wanted || offers.iter().any(|offer| offer.blocked.as_ref().is_some_and(|blocked| *blocked != offer.tip)) {
            return Err(format!("Diverged's panel buttons read {offers:?}").into());
        }
        self.action(Action::Repos(repos::Action::Focus(grove.conflict.clone())))?;
        let conflict = grove.conflict.clone();
        self.until("Conflict's details read", move |tab| tab.ui.repos.detail().is_some_and(|detail| detail.path == conflict && detail.read.is_ok())).await?;
        let read = self.tab.read_with(self.cx, |tab, _| tab.ui.repos.detail().and_then(|detail| detail.read.clone().ok()))?.ok_or("No details")?;
        let listed = read.staged.iter().chain(&read.unstaged).any(|file| file.path == "trail.txt");
        if read.conflicted != ["trail.txt"] || listed {
            return Err(format!("Conflict's panel reads conflicts {:?}, staged {:?}, unstaged {:?}", read.conflicted, read.staged, read.unstaged).into());
        }
        let offers = self.tab.read_with(self.cx, |tab, cx| repos::panel::focused_offers(&tab.ui, cx))?.ok_or("No buttons for Conflict")?;
        let stopped = |offer: &repos::panel::Offered| offer.blocked.as_deref().is_some_and(|blocked| blocked.starts_with("Finish or stop the merge"));
        if offers[0].blocked.is_some() || !stopped(&offers[1]) || !stopped(&offers[2]) {
            return Err(format!("Conflict's panel buttons read {offers:?}").into());
        }
        let reasons = self.overview_read(|tab, model, _| {
            let summary = |path: &Path| model.cache().record(path).and_then(|record| record.summary().cloned());
            let diverged = summary(&grove.diverged).ok_or("Diverged has no status")?;
            let detached = summary(&grove.detached).ok_or("Detached has no status")?;
            let unpublished = summary(&grove.unpublished).ok_or("Unpublished has no status")?;
            let ahead = summary(&grove.ahead).ok_or("Ahead has no status")?;
            let behind = summary(&grove.behind).ok_or("Behind has no status")?;
            let busy = repos::panel::fetch_blocked(&tab.ui.repos, model.cache().record(&grove.fallen), true);
            Ok::<_, String>((
                repos::panel::pull_blocked(&diverged),
                repos::panel::push_blocked(&diverged),
                repos::panel::pull_blocked(&detached),
                repos::panel::push_blocked(&unpublished),
                repos::panel::push_blocked(&ahead),
                repos::panel::pull_blocked(&ahead),
                repos::panel::pull_blocked(&behind),
                repos::panel::push_blocked(&behind),
                busy,
            ))
        })??;
        let expected = (
            Some("main and origin/main have both moved on, so a fast-forward can't work; merge or rebase in its tab".to_owned()),
            Some("Pull first: origin/main has commits main lacks, and FastKraken never forces a push".to_owned()),
            Some("HEAD is detached, so there is no branch to pull into".to_owned()),
            Some("feature is not published yet; push it from its tab to choose where it goes".to_owned()),
            None,
            Some("Nothing to pull. 1 commit here is not pushed yet".to_owned()),
            None,
            Some("main has no commits that origin/main lacks".to_owned()),
            Some(repos::GONE.to_owned()),
        );
        if reasons != expected {
            return Err(format!("The panel's buttons say {reasons:?}").into());
        }
        self.pass();
        self.overview_sync(grove).await
    }

    async fn overview_sync(&mut self, grove: &Grove) -> Result<()> {
        self.start("OVW43");
        let before = git(&grove.solo, &["rev-parse", "main"])?;
        self.action(Action::Repos(repos::Action::RunOn(repos::Kind::Push, vec![grove.ahead.clone()])))?;
        self.until("Ahead pushed", |tab| tab.ui.repos.batch().is_some_and(repos::Batch::finished)).await?;
        let after = git(&grove.solo, &["rev-parse", "main"])?;
        let local = git(&grove.ahead, &["rev-parse", "HEAD"])?;
        if after == before || after != local {
            return Err(format!("Push left Solo at {after} with Ahead at {local}").into());
        }
        self.action(Action::Repos(repos::Action::RunOn(repos::Kind::Pull, vec![grove.behind.clone()])))?;
        self.until("Behind pulled", |tab| tab.ui.repos.batch().is_some_and(repos::Batch::finished)).await?;
        let hub = git(&grove.hub, &["rev-parse", "main"])?;
        let pulled = git(&grove.behind, &["rev-parse", "HEAD"])?;
        if hub != pulled {
            return Err(format!("Pull left Behind at {pulled} with the hub at {hub}").into());
        }
        let (ahead, behind) = (grove.ahead.clone(), grove.behind.clone());
        self.table_shows("Ahead and Behind quiet after the push and the pull", move |lines| {
            [&ahead, &behind].iter().all(|path| lines.iter().filter_map(table::Line::row).any(|row| row.row.path == **path && row.condition() == Some(Condition::Quiet)))
        })
        .await?;
        let refused = self.overview_read(|tab, model, _| {
            let summary = model.cache().record(&grove.ahead).and_then(|record| record.summary().cloned());
            summary.and_then(|summary| repos::panel::push_blocked(&summary)).zip(Some(tab.ui.repos.running()))
        })?;
        if refused != Some(("main has no commits that origin/main lacks".to_owned(), false)) {
            return Err(format!("After the push the panel says {refused:?}").into());
        }
        self.pass();
        self.overview_narrow(grove).await
    }

    async fn overview_narrow(&mut self, grove: &Grove) -> Result<()> {
        self.start("OVW44");
        let wide = self.tab.read_with(self.cx, |tab, _| tab.ui.repos.drawn())?;
        if !wide.sidebar || wide.panel != table::PANEL_NARROW {
            return Err(format!("At 1180 points the layout is {wide:?}").into());
        }
        self.cx.update_window(self.tab.into(), |_, window, _| window.resize(size(px(1000.), px(700.))))?;
        self.until("the sidebar hidden in a narrow window", |tab| !tab.ui.repos.drawn().sidebar).await?;
        let narrow = self.tab.read_with(self.cx, |tab, _| tab.ui.repos.drawn())?;
        if narrow.request || narrow.last || narrow.fetched {
            return Err(format!("At 1000 points the table keeps columns it has no room for: {narrow:?}").into());
        }
        self.action(Action::Repos(repos::Action::Overlay(true)))?;
        self.until("the sidebar over the table", |tab| tab.ui.repos.overlay()).await?;
        self.key("escape")?;
        self.until("the sidebar put away", |tab| !tab.ui.repos.overlay()).await?;
        self.cx.update_window(self.tab.into(), |_, window, _| window.resize(size(px(1180.), px(760.))))?;
        self.until("the sidebar back", |tab| tab.ui.repos.drawn().sidebar).await?;
        self.pass();
        self.overview_library_table(grove).await
    }

    async fn overview_library_table(&mut self, grove: &Grove) -> Result<()> {
        self.start("OVW45");
        let loner = cloned(&grove.base, &grove.hub, "Loner")?;
        self.action(Action::Repos(repos::Action::Favourite(loner.clone(), true)))?;
        self.action(Action::Repos(repos::Action::Show(Page::Library(Some(repos::Source::Favourites)))))?;
        let wanted = loner.clone();
        self.table_shows("the favourite ranked in the Library table", move |lines| {
            lines.iter().filter_map(table::Line::row).any(|row| row.row.path == wanted && row.condition() == Some(Condition::Quiet))
        })
        .await?;
        let live = self.overview_read(|_, model, _| model.cache().record(&loner).map(|record| (record.listed, record.live)))?;
        if live != Some((true, false)) {
            return Err(format!("The Library row reads listed and live as {live:?}").into());
        }
        let menu = self.menu_of(Target::Row(loner.clone()))?;
        if ids(&menu).contains(&"overview.row-keep") || ids(&menu).contains(&"overview.row-remove") || !ids(&menu).contains(&"overview.row-add") {
            return Err(format!("A Library row offers {:?}", ids(&menu)).into());
        }
        self.action(Action::Repos(repos::Action::Favourite(loner.clone(), false)))?;
        self.pass();
        self.start("OVW46");
        let bound = self.cx.update(|cx| {
            cx.key_bindings().borrow().bindings_for_action(&tabs::ShowPinned).any(|binding| {
                binding.keystrokes().iter().all(|stroke| stroke.modifiers().control && stroke.modifiers().platform && stroke.key() == "o")
            })
        });
        let row = self.cx.update(|cx| {
            tabs::bar_rows(cx).into_iter().find_map(|item| match item {
                gpui::MenuItem::Action { name, action, .. } if action.as_any().downcast_ref::<tabs::ShowPinned>().is_some() => Some(name.to_string()),
                _ => None,
            })
        });
        if !bound || row.is_none_or(|name| !name.starts_with("Overview")) {
            return Err("The Window menu's Overview row has no Ctrl-Cmd-O".into());
        }
        let last = self.cx.update(|cx| crate::settings::memory(cx).and_then(|memory| memory.last_repository.clone()));
        if last.is_none() {
            return Err("The last repository was forgotten while the Overview was in front".into());
        }
        let kept = self.cx.update(|cx| {
            crate::settings::memory(cx).map(|memory| memory.collections.iter().map(|collection| (collection.name.clone(), collection.top.len())).collect::<Vec<_>>())
        });
        if kept.is_none_or(|kept| kept.iter().any(|(_, top)| *top > 0)) {
            return Err("Keep at top left an entry behind".into());
        }
        self.set_pace(Pace::default())?;
        self.pass();
        self.overview_more_conditions(grove).await
    }

    async fn overview_more_conditions(&mut self, grove: &Grove) -> Result<()> {
        self.start("OVW47");
        let base = &grove.base;
        let seed = base.join("origins/Seed");
        let thicket = base.join("origins/Thicket.git");
        git(base, &["clone", "-q", "--bare", utf8(&seed)?, utf8(&thicket)?])?;
        let paused = cloned(base, &thicket, "Paused")?;
        if git(&paused, &["rebase", "-q", "--exec", "false", "HEAD~2"]).is_ok() || !paused.join(".git/rebase-merge").is_dir() {
            return Err("The Paused rebase did not stop".into());
        }
        let muddy = cloned(base, &thicket, "Muddy")?;
        git(&muddy, &["reset", "-q", "--hard", "HEAD~1"])?;
        fs::write(muddy.join("trail.txt"), WAYPOINT)?;
        let tagged = cloned(base, &thicket, "Tagged")?;
        git(&tagged, &["tag", "v1.0", "HEAD~1"])?;
        git(&tagged, &["switch", "-q", "--detach", "v1.0"])?;
        let shared = cloned(base, &thicket, "Shared")?;
        git(&shared, &["switch", "-qc", "shared"])?;
        record(&shared, "shared.txt", "shared\n", "Share the path")?;
        git(&shared, &["push", "-q", "origin", "shared"])?;
        let fresh = cloned(base, &thicket, "Fresh")?;
        git(&fresh, &["switch", "-qc", "fresh"])?;
        let corrupt = cloned(base, &thicket, "Corrupt")?;
        fs::write(corrupt.join(".git/index"), "not an index")?;
        let broken = base.join("trees/Broken");
        fs::create_dir_all(&broken)?;
        fs::write(broken.join(".git"), format!("gitdir: {}\n", base.join("nowhere").display()))?;
        let broken = fs::canonicalize(broken)?;
        let seedling = init(&base.join("trees"), "Seedling")?;
        fs::write(seedling.join("sprout.txt"), "one\ntwo\n")?;
        git(&seedling, &["add", "sprout.txt"])?;
        let all = vec![paused.clone(), muddy.clone(), tagged.clone(), shared.clone(), fresh.clone(), corrupt.clone(), broken.clone()];
        let id = self.watch_as("Thicket", &all)?;
        let origins = base.join("origins");
        self.action(Action::Collections(collections::Action::AddDropped(id, vec![origins.clone()])))?;
        self.until("a folder that is not a repository refused as a drop", |tab| {
            tab.ui.notices.newest().is_some_and(|notice| notice.title == "Only a repository's folder can join a collection")
        })
        .await?;
        self.action(Action::Collections(collections::Action::AddDropped(id, vec![origins, seedling.clone()])))?;
        let members = self.cx.update(|cx| {
            crate::settings::memory(cx).and_then(|memory| collections::find(&memory.collections, id).map(collections::Collection::paths)).unwrap_or_default()
        });
        if members.len() != 8 || !members.contains(&seedling) {
            return Err(format!("After the drop Thicket holds {members:?}").into());
        }
        let wanted: Vec<(PathBuf, Condition, &str)> = vec![
            (paused.clone(), Condition::Paused, "Rebase paused at step 2 of 4"),
            (muddy.clone(), Condition::BehindChanged, "1 behind, with local changes"),
            (tagged.clone(), Condition::Detached, "Detached at tag v1.0"),
            (shared.clone(), Condition::Quiet, "Clean, no upstream"),
            (fresh.clone(), Condition::Quiet, "Clean, no upstream"),
            (corrupt.clone(), Condition::Failed, "Couldn't read status: "),
            (broken.clone(), Condition::Unopenable, ""),
            (seedling.clone(), Condition::Changed, "1 file changed, 1 staged"),
        ];
        let expected = wanted.clone();
        let checked = self
            .table_shows("each further condition ranked with its reason", move |lines| {
                expected.iter().all(|(path, condition, reason)| {
                    lines.iter().filter_map(table::Line::row).any(|row| {
                        row.row.path == *path && row.verdict.as_ref().is_some_and(|verdict| verdict.condition == *condition && verdict.reason.starts_with(reason) && !verdict.reason.is_empty())
                    })
                })
            })
            .await;
        if let Err(error) = checked {
            let shown = self.table()?;
            let rows: Vec<String> = shown.all.iter().map(|row| format!("{}: {:?}", row.row.name, row.verdict)).collect();
            return Err(format!("{error}; rows {rows:?}").into());
        }
        self.action(Action::Repos(repos::Action::Focus(seedling.clone())))?;
        let sprout = seedling.clone();
        self.until("Seedling's details read", move |tab| tab.ui.repos.detail().is_some_and(|detail| detail.path == sprout && detail.read.is_ok())).await?;
        let read = self.tab.read_with(self.cx, |tab, _| tab.ui.repos.detail().and_then(|detail| detail.read.clone().ok()))?.ok_or("No details")?;
        let staged: Vec<(String, Option<usize>)> = read.staged.iter().map(|file| (file.path.clone(), file.added)).collect();
        if staged != [("sprout.txt".to_owned(), Some(2))] {
            return Err(format!("Seedling's panel lists staged {staged:?}").into());
        }
        self.pass();
        self.overview_fetching(base).await?;
        self.overview_bulk(base).await?;
        self.overview_hosting(base).await?;
        self.overview_features(base).await?;
        self.overview_activity(base).await?;
        self.overview_history(base).await?;
        self.overview_files(base).await
    }
}
