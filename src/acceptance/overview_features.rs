use super::overview_table::utf8;
use super::*;
use crate::{
    prompt,
    repos::{self, Kind, Page, Segment, Step, features_view::{self, Action as Feature, Command}},
};

impl Replay<'_> {
    pub(super) async fn overview_features(&mut self, base: &Path) -> Result<()> {
        self.start("OVW60");
        const BRANCH: &str = "feature/signs";
        let base = base.join("signs");
        fs::create_dir_all(&base)?;
        let local = init(&base, "Local")?;
        let remote = init(&base, "Remote")?;
        let missing = init(&base, "Missing")?;
        for repo in [&local, &remote, &missing] {
            record(repo, "trail.txt", TRAIL, "Mark the trail")?;
        }
        git(&local, &["branch", BRANCH])?;
        git(&remote, &["remote", "add", "origin", utf8(&local)?])?;
        git(&remote, &["update-ref", "refs/remotes/origin/feature/signs", "HEAD"])?;
        let before = git(&missing, &["rev-parse", "HEAD"])?;
        let id = self.watch_as("Trail signs", &[local.clone(), remote.clone(), missing.clone()])?;
        self.until("the Trail signs collection displayed", |tab| tab.ui.repos.page() == Page::Collection(id)).await?;
        self.action(Action::Repos(repos::Action::Segment(Segment::Features)))?;
        self.until_overview("the feature discovered with local, remote and absent variants", |tab, _, cx| {
            tab.ui.repos.features.selected() == Some(BRANCH)
                && features_view::presence(&tab.ui, &local, cx) == Some((true, false))
                && features_view::presence(&tab.ui, &remote, cx) == Some((false, true))
                && features_view::presence(&tab.ui, &missing, cx) == Some((false, false))
        }).await?;
        self.action(Action::Repos(repos::Action::Features(Feature::Tick(missing.clone(), false))))?;
        self.action(Action::Repos(repos::Action::Features(Feature::Run(Command::Create))))?;
        self.until("the feature creation review", |tab| matches!(tab.ui.prompt.asked(), Some(prompt::Kind::Repos(repos::Ask::Review(_))))).await?;
        git_is(&missing, &["branch", "--show-current"], "main\n")?;
        git_is(&missing, &["branch", "--list", BRANCH], "")?;
        self.action(Action::Prompt(prompt::Action::Confirm))?;
        self.until("the feature creation report", |tab| tab.ui.repos.batch().is_some_and(|batch| {
            batch.kind == Kind::CreateFeature && batch.finished() && matches!(batch.step(&missing), Some(Step::Done(Ok(_))))
        })).await?;
        git_is(&missing, &["branch", "--show-current"], &format!("{BRANCH}\n"))?;
        git_is(&missing, &["rev-parse", "HEAD"], &before)?;
        git_is(&missing, &["for-each-ref", "--format=%(upstream)", "refs/heads/feature/signs"], "\n")?;
        for repo in [&local, &remote] {
            git_is(repo, &["branch", "--show-current"], "main\n")?;
        }
        self.until_overview("the feature matrix updates after creating the branch", |tab, _, cx| {
            features_view::presence(&tab.ui, &missing, cx) == Some((true, false))
        }).await?;
        self.action(Action::Repos(repos::Action::ClearReport))?;
        self.action(Action::Repos(repos::Action::Segment(Segment::Repositories)))?;
        self.pass();
        Ok(())
    }
}
