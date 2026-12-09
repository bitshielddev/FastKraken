use super::overview_table::{cloned, utf8};
use super::*;
use crate::{repos::{self, Segment, activity}, settings::Memory, tabs};
use serde_json::json;

const HOUR: i64 = 3_600;

fn landed(root: &Path, path: &str, subject: &str, at: i64) -> Result<String> {
    fs::write(root.join(path), format!("{subject}\n"))?;
    git(root, &["add", "--", path])?;
    let date = format!("{at} +0000");
    let output = repository::bundled_command(root)?
        .env("GIT_AUTHOR_DATE", &date)
        .env("GIT_COMMITTER_DATE", &date)
        .args(["commit", "-qm", subject])
        .output()?;
    if !output.status.success() {
        return Err(format!("git commit: {}", String::from_utf8_lossy(&output.stderr)).into());
    }
    oid(root, "HEAD")
}

impl Replay<'_> {
    pub(super) async fn overview_activity(&mut self, base: &Path) -> Result<()> {
        self.start("OVW61");
        let base = base.join("activity");
        fs::create_dir_all(base.join("origins"))?;
        fs::create_dir_all(base.join("trees"))?;
        let time = view::now();
        let seed = init(&base.join("origins"), "Harbor source")?;
        let older = landed(&seed, "chart.txt", "Chart the harbor", time - 3 * 24 * HOUR)?;
        git(&seed, &["branch", "-m", "stable"])?;
        let remote = base.join("origins/Harbor.git");
        git(&base, &["clone", "-q", "--bare", utf8(&seed)?, utf8(&remote)?])?;
        let harbor = cloned(&base, &remote, "Harbor")?;
        let release = landed(&seed, "release.txt", "Publish the sailing chart", time - 300)?;
        git(&seed, &["push", "-q", utf8(&remote)?, "stable"])?;
        git(&seed, &["switch", "-qc", "topic/draft"])?;
        let draft = landed(&seed, "draft.txt", "Draft tomorrow's chart", time - 200)?;
        git(&seed, &["push", "-q", utf8(&remote)?, "topic/draft"])?;
        git(&harbor, &["fetch", "-q", "origin"])?;
        if oid(&harbor, "refs/remotes/origin/topic/draft")? != draft {
            return Err("The observer did not fetch the draft branch".into());
        }
        let signals = fs::canonicalize(init(&base.join("trees"), "Signals")?)?;
        let signal = landed(&signals, "signals.txt", "Add an evening signal", time - 2 * HOUR)?;

        let collection = self.watch_as("Coast Activity", &[harbor.clone(), signals.clone()])?;
        self.until("the Coast Activity collection", |tab| tab.ui.repos.page() == repos::Page::Collection(collection)).await?;
        self.action(Action::Repos(repos::Action::Segment(Segment::Repositories)))?;
        let previous: activity::Saved = serde_json::from_value(json!({
            "collection": collection, "looked": time - HOUR, "period": "day"
        }))?;
        self.cx.update(|cx| Memory::update(cx, |memory| memory.activity.push(previous)))?;

        self.action(Action::Repos(repos::Action::OpenRepository(harbor.clone())))?;
        self.until("Harbor open at its local default branch", |tab| {
            tab.repo.as_ref().is_some_and(|repo| repo.root == harbor)
                && tab.ui.selection == Some(Selection::Commit(older.clone()))
        }).await?;
        let tabs_before = self.tab.read_with(self.cx, |_, cx| tabs::count(cx))?;
        self.action(Action::Repos(repos::Action::Toggle))?;
        self.until("the Coast Activity Overview in front", |tab| {
            tabs::is_overview(tab) && tab.ui.repos.page() == repos::Page::Collection(collection)
        }).await?;
        self.action(Action::Repos(repos::Action::Segment(Segment::Activity)))?;
        self.until("today's default-branch commits across the collection", |tab| {
            let activity = tab.ui.repos.activity();
            activity.event(&harbor, &release, time).is_some_and(|(_, not_pulled)| not_pulled)
                && activity.event(&signals, &signal, time).is_some_and(|(_, not_pulled)| !not_pulled)
                && activity.event(&harbor, &draft, time).is_none()
                && activity.event(&harbor, &older, time).is_none()
        }).await?;

        self.action(Action::Repos(repos::Action::Activity(activity::Action::Period(activity::Period::Week))))?;
        self.until("the earlier commit visible for the last seven days", |tab| {
            tab.ui.repos.activity().event(&harbor, &older, time).is_some_and(|(_, not_pulled)| !not_pulled)
        }).await?;
        self.action(Action::Repos(repos::Action::Activity(activity::Action::Period(activity::Period::Since))))?;
        self.until("only the release newer than the last look", |tab| {
            let activity = tab.ui.repos.activity();
            activity.event(&harbor, &release, time).is_some_and(|(_, not_pulled)| not_pulled)
                && activity.event(&signals, &signal, time).is_none()
                && activity.event(&harbor, &older, time).is_none()
        }).await?;
        let release_row = self.tab.read_with(self.cx, |tab, _| {
            tab.ui.repos.activity().event(&harbor, &release, time).map(|(key, _)| key)
        })?.ok_or("The release row went")?;
        self.action(Action::Repos(repos::Action::Activity(activity::Action::Focus(release_row))))?;
        self.until("the release's changed file in the Activity detail", |tab| {
            tab.ui.repos.activity().detail_includes("release.txt")
        }).await?;
        self.action(Action::Repos(repos::Action::OpenFocused))?;
        self.until("Harbor selected the release commit in its existing tab", |tab| {
            tab.repo.as_ref().is_some_and(|repo| repo.root == harbor)
                && tab.ui.selection == Some(Selection::Commit(release.clone()))
        }).await?;
        let tabs_after = self.tab.read_with(self.cx, |_, cx| tabs::count(cx))?;
        if tabs_before != tabs_after {
            return Err("Opening the activity commit created a second Harbor tab".into());
        }
        if oid(&harbor, "HEAD")? != older {
            return Err("Inspecting the release moved the local branch".into());
        }
        self.pass();
        Ok(())
    }
}
