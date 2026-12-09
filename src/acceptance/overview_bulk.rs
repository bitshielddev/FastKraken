use super::overview_table::{cloned, utf8};
use super::*;
use crate::{prompt, repos::{self, Kind, Page, Step}};

impl Replay<'_> {
    pub(super) async fn overview_bulk(&mut self, base: &Path) -> Result<()> {
        self.start("OVW56");
        let base = base.join("landings");
        fs::create_dir_all(&base)?;
        let alder = init(&base, "Alder")?;
        let birch = init(&base, "Birch")?;
        let elm = init(&base, "Elm")?;
        for root in [&alder, &birch, &elm] {
            record(root, "trail.txt", TRAIL, "Mark the trail")?;
        }
        for root in [&alder, &elm] {
            git(root, &["branch", "topic"])?;
        }
        let id = self.watch_as("Landings", &[alder.clone(), birch.clone(), elm.clone()])?;
        self.until("the Landings collection displayed", |tab| tab.ui.repos.page() == Page::Collection(id)).await?;
        for root in [&alder, &birch, &elm] {
            self.action(Action::Repos(repos::Action::Pick(root.clone())))?;
        }
        self.action(Action::Repos(repos::Action::Switch(Vec::new())))?;
        self.until("the branch field", |tab| matches!(tab.ui.prompt.asked(), Some(prompt::Kind::Repos(repos::Ask::Switch { .. })))).await?;
        self.tab.update(self.cx, |tab, _, cx| {
            if let Some(field) = tab.ui.prompt.field().cloned() {
                field.update(cx, |field, cx| field.set_text("topic", cx));
            }
        })?;
        self.action(Action::Prompt(prompt::Action::Confirm))?;
        self.until("the switch review", |tab| matches!(tab.ui.prompt.asked(), Some(prompt::Kind::Repos(repos::Ask::Review(_))))).await?;
        for root in [&alder, &birch, &elm] {
            git_is(root, &["branch", "--show-current"], "main\n")?;
        }
        fs::write(elm.join("local.txt"), "Keep this change")?;
        self.action(Action::Prompt(prompt::Action::Confirm))?;
        self.until("the switch report finished", |tab| tab.ui.repos.batch().is_some_and(|batch| batch.kind == Kind::Switch && batch.finished())).await?;
        let got = self.tab.read_with(self.cx, |tab, _| {
            let batch = tab.ui.repos.batch()?;
            Some([&alder, &birch, &elm].map(|path| batch.step(path).cloned()))
        })?.ok_or("No switch report")?;
        if !matches!(&got[0], Some(Step::Done(Ok(_))))
            || !matches!(&got[1], Some(Step::SkippedWith(reason)) if reason.contains("topic"))
            || !matches!(&got[2], Some(Step::SkippedWith(reason)) if reason.starts_with("Changed since the check"))
        {
            return Err(format!("The switch report showed {got:?}").into());
        }
        git_is(&alder, &["branch", "--show-current"], "topic\n")?;
        git_is(&birch, &["branch", "--show-current"], "main\n")?;
        git_is(&elm, &["branch", "--show-current"], "main\n")?;
        self.pass();

        self.start("OVW57");
        self.action(Action::Repos(repos::Action::Report(false)))?;
        self.action(Action::Repos(repos::Action::Report(true)))?;
        self.action(Action::Repos(repos::Action::Restore))?;
        self.until("the switch-back review", |tab| matches!(tab.ui.prompt.asked(), Some(prompt::Kind::Repos(repos::Ask::Review(_))))).await?;
        git_is(&alder, &["branch", "--show-current"], "topic\n")?;
        self.action(Action::Prompt(prompt::Action::Confirm))?;
        self.until("the switch-back report finished", |tab| tab.ui.repos.batch().is_some_and(|batch| batch.kind == Kind::Restore && batch.finished())).await?;
        git_is(&alder, &["branch", "--show-current"], "main\n")?;
        self.action(Action::Repos(repos::Action::ClearReport))?;
        self.until("the report cleared", |tab| tab.ui.repos.batch().is_none()).await?;
        self.pass();
        self.overview_bulk_pull(&base).await
    }

    async fn overview_bulk_pull(&mut self, base: &Path) -> Result<()> {
        self.start("OVW58");
        for folder in ["origins", "trees"] {
            fs::create_dir_all(base.join(folder))?;
        }
        let seed = init(&base.join("origins"), "Seed")?;
        record(&seed, "trail.txt", TRAIL, "Mark the trail")?;
        let origin = base.join("origins/Trail.git");
        git(base, &["clone", "-q", "--bare", utf8(&seed)?, utf8(&origin)?])?;
        let ready = cloned(base, &origin, "Ready")?;
        let overlap = cloned(base, &origin, "Overlap")?;
        let before = git(&ready, &["rev-parse", "HEAD"])?;
        record(&seed, "trail.txt", "Trail on the remote\n", "Move the trail")?;
        git(&seed, &["push", "-q", utf8(&origin)?, "main"])?;
        let after = git(&seed, &["rev-parse", "HEAD"])?;
        for root in [&ready, &overlap] {
            git(root, &["fetch", "-q"])?;
        }
        fs::write(overlap.join("trail.txt"), "Keep my in-progress route\n")?;
        let id = self.watch_as("Trails", &[ready.clone(), overlap.clone()])?;
        self.until("the Trails collection displayed", |tab| tab.ui.repos.page() == Page::Collection(id)).await?;
        for root in [&ready, &overlap] {
            self.action(Action::Repos(repos::Action::Pick(root.clone())))?;
        }
        self.action(Action::Repos(repos::Action::Run(Kind::Pull)))?;
        self.until("the pull review", |tab| matches!(tab.ui.prompt.asked(), Some(prompt::Kind::Repos(repos::Ask::Review(_))))).await?;
        if git(&ready, &["rev-parse", "HEAD"])? != before {
            return Err("Pull moved a branch before the review was confirmed".into());
        }
        self.action(Action::Prompt(prompt::Action::Confirm))?;
        self.until("the pull report finished", |tab| tab.ui.repos.batch().is_some_and(|batch| batch.kind == Kind::Pull && batch.finished())).await?;
        let got = self.tab.read_with(self.cx, |tab, _| {
            let batch = tab.ui.repos.batch()?;
            Some((batch.step(&ready).cloned(), batch.step(&overlap).cloned()))
        })?.ok_or("No pull report")?;
        if !matches!(&got.0, Some(Step::Done(Ok(_)))) || !matches!(&got.1, Some(Step::SkippedWith(reason)) if reason.contains("trail.txt")) {
            return Err(format!("The pull report showed {got:?}").into());
        }
        if git(&ready, &["rev-parse", "HEAD"])? != after
            || git(&overlap, &["rev-parse", "HEAD"])? != before
            || fs::read_to_string(overlap.join("trail.txt"))? != "Keep my in-progress route\n"
        {
            return Err("The pull did not preserve the overlapping edit and fast-forward the ready branch".into());
        }
        self.action(Action::Repos(repos::Action::ClearReport))?;
        self.pass();
        Ok(())
    }
}
