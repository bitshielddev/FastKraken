use super::*;
use crate::{PAGE, repos, tabs};

impl Replay<'_> {
    pub(super) async fn overview_history(&mut self, base: &Path) -> Result<()> {
        self.start("OVW62");
        let fixture = base.join("parked-history");
        fs::create_dir_all(&fixture)?;
        let root = fs::canonicalize(init(&fixture, "Shore")?)?;
        let mut commits = Vec::new();
        for number in 1..=PAGE * 5 {
            super::gap08::commit_record(&mut commits, number, "Ada <ada@example.test>", &format!("Shore {number}"));
        }
        super::gap08::import(&root, &commits)?;
        self.action(Action::Repos(repos::Action::OpenRepository(root.clone())))?;
        let opened = root.clone();
        self.until("Shore open with a parked history stream", move |tab| {
            tab.repo.as_ref().is_some_and(|repo| repo.root == opened) && tab.ui.history.len() == PAGE && tab.stream.is_some()
        }).await?;
        let before = self.tab.read_with(self.cx, |tab, _| tab.ui.history.last().map(|commit| commit.oid.clone()))?;
        let (_, at) = self.tab.tabs(self.cx)?;
        self.action(Action::Repos(repos::Action::Toggle))?;
        self.until("the Overview in front while Shore is parked", tabs::is_overview).await?;
        let started = Instant::now();
        while !self.tab.read_tab(self.cx, at, |tab, _| tab.stream.is_none() && tab.ui.history.len() == PAGE)?.unwrap_or(false) {
            if started.elapsed() >= Duration::from_secs(10) {
                return Err("The background tab did not release its history process".into());
            }
            self.cx.background_executor().timer(Duration::from_millis(25)).await;
        }
        self.action(Action::Tabs(tabs::Action::Show(at)))?;
        let reopened = root.clone();
        self.until("Shore back in front", move |tab| tab.repo.as_ref().is_some_and(|repo| repo.root == reopened)).await?;
        let target = before.clone().ok_or("Shore has no loaded commit for its menu")?;
        self.action(Action::Menu(Some(view::Menu::Object {
            target: crate::commands::Target::Commit(target.clone()),
            at: Default::default(),
        })))?;
        let expected = git(&root, &["log", "-1", &format!("--skip={PAGE}"), "--format=%H"])?;
        let started = Instant::now();
        while self.tab.read_with(self.cx, |tab, _| tab.ui.history.len() <= PAGE)? && started.elapsed() < Duration::from_secs(10) {
            if self.tab.read_with(self.cx, |tab, _| !tab.loading_page)? {
                self.action(Action::More)?;
            }
            self.cx.background_executor().timer(Duration::from_millis(12)).await;
        }
        self.until("the first unloaded commit is appended", move |tab| {
            tab.ui.history.get(PAGE - 1).map(|commit| &commit.oid) == before.as_ref()
                && tab.ui.history.get(PAGE).is_some_and(|commit| commit.oid == expected.trim())
        }).await?;
        if !self.tab.read_with(self.cx, |tab, _| {
            matches!(&tab.ui.menu, Some(view::Menu::Object { target: crate::commands::Target::Commit(oid), .. }) if *oid == target)
        })? {
            return Err("Appending history dismissed the open commit menu".into());
        }
        self.action(Action::Dismiss)?;
        self.pass();
        Ok(())
    }
}
