use super::{
    openai_mock::{Bearer, Fake, Script, Unshaped, browse},
    reader::same,
    splitting::{PLAN, act, gates, previewed, series, summaries},
    *,
};
use crate::{
    commands::{self, Availability, Target},
    guard::Seen,
    handoff,
    openai::{self, Page, Who},
    reader::{LIMITS, Limits, Means, Model, Rehearsal, Sending, Stage},
    split::{
        asking::{Asking, Outgoing, State},
        proposal::{self, Proposal, Step},
        rehearsal,
        request::Place,
        view as split,
    },
    tabs,
};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

const COMMAND: &str = "commit.split";
const OTHER: &str = r#"[
    {"summary": "Open the gates", "units": ["gates.txt"]},
    {"summary": "Rename the notes and add the map", "units": ["field.txt", "map.txt"]}
]"#;
const PROSE: &str = "I could not find any changes in what you sent.";
const HIDDEN: &str = "plans-for-the-lighthouse.txt";
const PLANNING: &str = "Planning the split was cancelled";

fn ask(step: Step) -> Action {
    act(split::Action::Ask(step))
}

fn token() -> String {
    ["gh", "p_", "0123456789abcdefABCDEF0123456789abcd"].concat()
}

fn page(tab: &Tab) -> Option<&Proposal> {
    tab.ui.split.page().filter(|_| split::previewing(&tab.ui))
}

fn at_rest(tab: &Tab) -> bool {
    page(tab).is_some() && tab.ui.split.settled()
}

fn history(tab: &Tab) -> bool {
    !tab.ui.split.engaged() && tab.ui.split.settled() && view::centre(&tab.ui) == view::Centre::History
}

fn refs(root: &Path) -> Result<String> {
    Ok([git(root, &["for-each-ref"])?, git(root, &["rev-parse", "HEAD"])?, git(root, &["status", "--porcelain=v1"])?].concat())
}

fn index(asking: &Asking, path: &str) -> Result<usize> {
    asking.material().files.iter().position(|entry| entry.path == Path::new(path)).ok_or_else(|| format!("{path} is not in the commit").into())
}

impl Replay<'_> {
    pub(super) async fn planning(&mut self, dir: &Path) -> Result<()> {
        self.show_what_would_be_sent(dir).await?;
        self.tell_what_was_wrong_with_an_answer(dir).await?;
        self.cancel_at_every_stage(dir).await?;
        self.plan_again_and_keep_the_plan(dir).await?;
        self.follow_a_moved_branch(dir).await?;
        self.follow_a_changed_connection(dir).await?;
        self.type_on_while_a_plan_arrives(dir).await?;
        self.hold_the_list_where_it_is_pressed(dir).await?;
        self.split_through_a_real_connection(dir).await
    }

    fn rehearsed(&mut self, script: &'static str) -> Result<Arc<Rehearsal>> {
        let courier = Arc::new(Rehearsal::new(Some(Rehearsal::pretend(Means::Plan))));
        courier.plan(move |request| rehearsal::reply(request, script));
        let held = courier.clone();
        self.tab.update(self.cx, |tab, _, _| tab.ui.reader.rehearse(held, LIMITS))?;
        Ok(courier)
    }

    fn on_page<R>(&mut self, read: impl Fn(&Proposal) -> R) -> Result<R> {
        self.tab.read_with(self.cx, |tab, _| page(tab).map(read))?.ok_or_else(|| "The preview is not shown".into())
    }

    fn for_commit(&mut self, commit: &str) -> Result<Availability> {
        let command = commands::find(COMMAND).ok_or("The command is gone")?;
        let target = Target::Commit(commit.to_owned());
        Ok(self.tab.read_with(self.cx, |tab, cx| (command.when)(&tab.ui, &target, cx))?)
    }

    async fn propose(&mut self, commit: &str) -> Result<()> {
        self.action(act(split::Action::Propose(commit.to_owned())))?;
        self.until("the preview of what is sent", at_rest).await
    }

    fn drafting(&mut self) -> Result<()> {
        let ask = crate::file_ops::Ask::New { folder: PathBuf::new() };
        Ok(self.tab.update(self.cx, |tab, _, cx| crate::prompt::ask(&mut tab.ui, crate::prompt::Kind::Files(ask), cx))?)
    }

    fn typed(&mut self) -> Result<Option<String>> {
        Ok(self.tab.read_with(self.cx, |tab, cx| tab.ui.prompt.field().map(|field| field.read(cx).text().to_owned()))?)
    }

    async fn type_on_while_a_plan_arrives(&mut self, dir: &Path) -> Result<()> {
        self.start("SPL18");
        let (root, commit) = self.trail(dir, "Typing-trail")?;
        self.arrive(&root, &commit).await?;
        let courier = self.rehearsed(PLAN)?;
        self.action(act(split::Action::Propose(commit.clone())))?;
        self.drafting()?;
        self.type_keys("ab")?;
        self.until("the preview beneath a dialog", at_rest).await?;
        self.type_keys("cd")?;
        same("What was typed while the preview opened", &self.typed()?.as_deref(), &Some("abcd"))?;
        self.key("escape")?;
        self.until("the dialog closed", |tab| at_rest(tab) && !tab.ui.prompt.open()).await?;

        self.going(&courier, 0).await?;
        self.drafting()?;
        self.type_keys("ab")?;
        courier.hold(false);
        self.until("the plan beneath a dialog", |tab| split::showing(&tab.ui) && previewed(tab)).await?;
        self.type_keys("cd")?;
        same("What was typed while the plan arrived", &self.typed()?.as_deref(), &Some("abcd"))?;
        self.key("escape")?;
        self.until("the dialog closed over the plan", |tab| split::keyed(&tab.ui)).await?;
        self.key("down")?;
        self.until("the plan taking keys again", |tab| tab.ui.split.editor().is_some_and(|editor| editor.highlighted() > 0)).await?;
        self.discard_the_plan().await?;
        self.pass();
        Ok(())
    }

    async fn discard_the_plan(&mut self) -> Result<()> {
        self.key("escape")?;
        self.asked_about("Discard this split?").await?;
        self.action(Action::Prompt(crate::prompt::Action::Confirm))?;
        self.until("the plan discarded", |tab| !tab.ui.split.engaged()).await
    }

    async fn sized(&mut self, width: f32, height: f32) -> Result<()> {
        self.cx.update_window(self.tab.into(), |_, window, _| window.resize(gpui::size(gpui::px(width), gpui::px(height))))?;
        self.cx.background_executor().timer(Duration::from_millis(60)).await;
        for _ in 0..3 {
            self.until("the page at its new size", at_rest).await?;
        }
        Ok(())
    }

    async fn set(&mut self, file: usize, state: State) -> Result<()> {
        self.action(ask(Step::Set(file, state)))?;
        self.until("the choice drawn", |tab| page(tab).is_some_and(|page| page.asking().state(file) == state)).await?;
        self.until("the choice settled", at_rest).await
    }

    async fn hold_the_list_where_it_is_pressed(&mut self, dir: &Path) -> Result<()> {
        self.start("SPL19");
        let (root, commit) = self.guarded(dir, "Steady-trail").await?;
        let courier = self.rehearsed(PLAN)?;
        self.propose(&commit).await?;
        courier.plan(|_| PROSE.to_owned());
        self.action(ask(Step::Plan))?;
        self.until("the unusable answer told", |tab| at_rest(tab) && page(tab).is_some_and(|page| page.sending() == Sending::Failed)).await?;
        let (gates, last) = self.on_page(|page| (index(page.asking(), "gates.txt"), index(page.asking(), "shore.png")))?;
        let (gates, last) = (gates?, last?);
        let mut moved = 0;
        for width in (700..=1180).step_by(40) {
            self.sized(width as f32, 460.).await?;
            self.set(gates, State::Full).await?;
            self.key("end")?;
            self.key("pageup")?;
            self.until("the page scrolled", at_rest).await?;
            let measured = |page: &Proposal| page.place_of(last).map(|place| (place, place + page.scrolled().0));
            let (place, above) = self.on_page(measured)?.ok_or("The list is not drawn")?;
            self.set(gates, State::Hidden).await?;
            let (now, below) = self.on_page(measured)?.ok_or("The list is no longer drawn")?;
            if (now - place).abs() > 1. {
                return Err(format!("At {width} the row moved from {place} to {now}, and what is above it from {above} to {below}").into());
            }
            moved += usize::from((above - below).abs() > 1.);
        }
        if moved == 0 {
            return Err("Nothing above the list ever changed its height, so nothing was held".into());
        }
        self.page_says("The plan cannot be used, because the answer is not in the form that was asked for. It counts toward your usage")?;
        same("The answer copied after a choice", &self.copied(ask(Step::CopyAnswer), "Copied the answer").await?.as_deref(), &Some(PROSE))?;
        self.sized(1180., 760.).await?;
        self.key("escape")?;
        self.until("the page closed", history).await?;
        same("The repository", &refs(&root)?.contains("refs/heads/main"), &true)?;
        self.pass();
        Ok(())
    }

    async fn guarded(&mut self, dir: &Path, name: &str) -> Result<(PathBuf, String)> {
        let (root, _) = self.trail(dir, name)?;
        fs::write(root.join("notes.txt"), "a new first note\n")?;
        fs::write(root.join("gates.txt"), gates(&[(12, "gate 12 is ajar"), (44, "gate 44 is ajar")]))?;
        fs::write(root.join("keys.txt"), format!("door = {}\n", token()))?;
        fs::write(root.join(HIDDEN), "a lamp and a long stair\n")?;
        fs::write(root.join("shore.png"), b"\x89PNG\0\x01\x02")?;
        git(&root, &["add", "--all"])?;
        git(&root, &["commit", "-qm", "Open some gates\n\nThey were stuck.\n\nCo-authored-by: Ada Hill <ada@example.invalid>\nFixes #9"])?;
        let commit = oid(&root, "HEAD")?;
        record(&root, "camp.txt", "camp\nfire\nkettle\n", "Boil the kettle")?;
        self.arrive(&root, &commit).await?;
        Ok((root, commit))
    }

    fn page_says(&mut self, wanted: &str) -> Result<()> {
        let told = self.on_page(|page| page.told().map(|told| told.text.clone()).unwrap_or_default())?;
        if told.contains(wanted) { Ok(()) } else { Err(format!("The page says {told:?}, not {wanted:?}").into()) }
    }

    async fn going(&mut self, courier: &Rehearsal, before: usize) -> Result<()> {
        courier.hold(true);
        self.action(ask(Step::Plan))?;
        self.until("the request on its way", |tab| tab.ui.split.asking() && page(tab).and_then(Proposal::stage) == Some(Stage::Waiting)).await?;
        same("The requests made", &courier.asked().len(), &(before + 1))
    }

    async fn show_what_would_be_sent(&mut self, dir: &Path) -> Result<()> {
        self.start("SPL12");
        let (root, commit) = self.guarded(dir, "Asking-trail").await?;
        let before = refs(&root)?;
        let courier = self.rehearsed(PLAN)?;
        same("The command on a commit", &self.for_commit(&commit)?, &Availability::Enabled)?;
        same("The command on no commit", &self.for_commit(&"0".repeat(40))?, &Availability::Hidden)?;
        self.action(act(split::Action::Propose(oid(&root, "HEAD")?)))?;
        self.until("a commit that cannot be split", |tab| tab.ui.split.settled() && tab.ui.notices.newest().is_some_and(|notice| notice.title == "This commit cannot be split"))
            .await?;
        same("The reason", &self.said()?.map(|said| said.2), &Some("This commit holds a single change, so there is nothing to split.".to_owned()))?;
        same("A preview of a commit that cannot be split", &self.tab.read_with(self.cx, |tab, _| tab.ui.split.engaged())?, &false)?;

        self.action(Action::Select(Selection::Commit(commit.clone())))?;
        self.until("the commit selected", |tab| tab.ui.selection == Some(Selection::Commit(commit.clone())) && !tab.ui.loading_diff()).await?;
        for word in ["split commit", "separate", "several commits"] {
            let rows = self.palette_choose(word, |row| row.id == COMMAND).await?;
            if !rows.iter().any(|row| row.id == COMMAND && row.title == "Split commit with AI…") {
                return Err(format!("Searching for {word} does not lead to the split").into());
            }
            self.until("the preview of what is sent", at_rest).await?;
            self.key("escape")?;
            self.until("the history again", |tab| history(tab) && tab.ui.selection == Some(Selection::Commit(commit.clone())) && !tab.ui.loading_diff()).await?;
        }
        self.action(act(split::Action::Propose(commit.clone())))?;
        let reading = |tab: &Tab| tab.ui.notices.items().iter().any(|notice| notice.title == "Reading the commit to split…");
        same("What is said while the commit is read", &self.tab.read_with(self.cx, |tab, _| reading(tab))?, &true)?;
        let tip = Selection::Commit(oid(&root, "HEAD")?);
        self.action(Action::Select(tip.clone()))?;
        self.until("the other commit selected", |tab| tab.ui.split.settled() && !tab.ui.loading_diff()).await?;
        let after = self.tab.read_with(self.cx, |tab, _| (reading(tab), history(tab), tab.ui.selection.clone()))?;
        same("The history after another commit was selected", &after, &(false, true, Some(tip)))?;
        same("What is said of it", &self.said()?.map(|said| (said.1, said.3)), &Some(("The split was not opened".to_owned(), vec!["Open it".to_owned()])))?;
        self.propose(&commit).await?;
        same("What is said once the page is open", &self.tab.read_with(self.cx, |tab, _| reading(tab))?, &false)?;
        let tally = self.on_page(Proposal::tally)?;
        same("The files in full, by name only and hidden", &(tally.full, tally.named, tally.hidden), &(3, 2, 0))?;
        let text = self.on_page(|page| page.asking().outgoing().whole())?;
        for absent in [token().as_str(), "Ada Hill", "ada@example.invalid", "example.invalid", &root.to_string_lossy(), &commit] {
            if text.contains(absent) {
                return Err(format!("What is sent holds {absent}").into());
            }
        }
        if !text.contains(HIDDEN) || !text.contains("  | They were stuck.") {
            return Err("The names and the message are missing before anything is hidden".into());
        }
        let hidden = self.on_page(|page| index(page.asking(), HIDDEN))??;
        self.action(ask(Step::Set(hidden, State::Hidden)))?;
        self.action(ask(Step::Message(false)))?;
        self.action(ask(Step::Exact(true)))?;
        let exact = self.on_page(|page| (page.exact().map(str::to_owned), page.asking().outgoing().whole()))?;
        same("The exact text shown", &exact.0.as_ref(), &Some(&exact.1))?;
        if exact.1.contains("lighthouse") || exact.1.contains("They were stuck.") || !exact.1.contains("MESSAGE\nnot shown\n") {
            return Err("A hidden file or a message left out is in the exact text".into());
        }
        same("The exact text copied", &self.copied(ask(Step::Copy), "Copied the request").await?, &Some(exact.1))?;
        self.until("the exact text drawn", |tab| page(tab).is_some_and(|page| page.exact().is_some())).await?;
        self.key("end")?;
        self.key("escape")?;
        same("The exact text after Escape", &self.on_page(|page| page.exact().is_some())?, &false)?;
        self.key("end")?;
        self.until("the end of the page", |tab| page(tab).is_some_and(|page| page.scrolled().0 > 0. && page.scrolled().0 == page.scrolled().1)).await?;
        self.reach_a_file().await?;
        self.key("cmd-w")?;
        self.until("the page closed", history).await?;
        self.propose(&commit).await?;
        let kept = self.on_page(|page| (page.asking().state(hidden), page.asking().shows_message()))?;
        same("The choices after coming back", &kept, &(State::Hidden, false))?;
        for action in [Action::Select(Selection::Commit(commit.clone())), Action::ViewChanges, Action::TogglePanel, Action::Search(crate::search::Action::Open)] {
            self.action(action)?;
            same("What is said behind the page", &self.said()?.map(|said| said.1), &Some("Close the preview of the split first".to_owned()))?;
        }
        same("Undo behind the page", &matches!(self.offered("edit.undo")?, Availability::Disabled(_)), &true)?;
        self.key("escape")?;
        self.until("the page closed again", history).await?;

        same("The requests made by looking", &courier.asked().len(), &0)?;
        same("The repository after looking", &refs(&root)?, &before)?;

        let crowd = init(dir, "Crowd-trail")?;
        record(&crowd, "camp.txt", "camp\n", "Start the crowd")?;
        for file in 0..1_500 {
            fs::write(crowd.join(format!("tent-{file:04}.txt")), "tent\n")?;
        }
        git(&crowd, &["add", "--all"])?;
        git(&crowd, &["commit", "-qm", "Pitch every tent"])?;
        let many = oid(&crowd, "HEAD")?;
        self.arrive(&crowd, &many).await?;
        self.propose(&many).await?;
        self.key("end")?;
        let drawn = self.on_page(Proposal::drawn)?;
        if drawn.1 < 1_500 || drawn.0 > 80 {
            return Err(format!("Of {} rows {} are drawn at once", drawn.1, drawn.0).into());
        }
        self.key("escape")?;
        self.until("the crowd left for a smaller request", history).await?;
        let held = courier.clone();
        self.tab.update(self.cx, |tab, _, _| tab.ui.reader.rehearse(held, Limits { request: 60_000, ..LIMITS }))?;
        self.propose(&many).await?;
        same("What can be sent of too many files", &self.on_page(|page| (page.ready(), page.tally().hidden))?, &(false, 0))?;
        self.action(ask(Step::Fit))?;
        let fitted = self.on_page(|page| (page.ready(), page.tally()))?;
        if !fitted.0 || fitted.1.hidden == 0 || fitted.1.units < 400 {
            return Err(format!("Hiding just enough files left {fitted:?}").into());
        }
        self.key("escape")?;
        self.until("the crowd left", history).await?;
        self.pass();
        Ok(())
    }

    async fn reach_a_file(&mut self) -> Result<()> {
        for _ in 0..60 {
            self.key("tab")?;
            let reached = self.tab.update(self.cx, |tab, window, _| page(tab).and_then(|page| page.focused(window)))?;
            if let Some((row, _)) = reached {
                self.until("the row in view", |tab| page(tab).is_some()).await?;
                let seen = self.tab.update(self.cx, |tab, window, _| page(tab).and_then(|page| page.focused(window)))?;
                same("The row reached with the keyboard", &seen, &Some((row, true)))?;
                let hidden = |page: &Proposal| page.tally().hidden;
                let before = self.on_page(hidden)?;
                self.key("tab")?;
                self.key("tab")?;
                self.key("enter")?;
                same("The files hidden with the keyboard", &self.on_page(hidden)?, &(before + 1))?;
                self.key("shift-tab")?;
                self.key("enter")?;
                same("The files hidden after the keyboard took one back", &self.on_page(hidden)?, &before)?;
                return Ok(());
            }
        }
        Err("The keyboard never reaches a file".into())
    }

    async fn tell_what_was_wrong_with_an_answer(&mut self, dir: &Path) -> Result<()> {
        self.start("SPL13");
        let (root, commit) = self.trail(dir, "Answer-trail")?;
        self.arrive(&root, &commit).await?;
        let before = refs(&root)?;
        let courier = self.rehearsed(PLAN)?;
        self.propose(&commit).await?;
        courier.plan(|_| PROSE.to_owned());
        self.action(ask(Step::Plan))?;
        self.action(ask(Step::Plan))?;
        self.until("the unusable answer told", |tab| at_rest(tab) && page(tab).is_some_and(|page| page.sending() == Sending::Failed)).await?;
        same("The requests for one press", &courier.asked().len(), &1)?;
        same("The answer copied", &self.copied(ask(Step::CopyAnswer), "Copied the answer").await?.as_deref(), &Some(PROSE))?;
        same("The place of the reason", &self.on_page(Proposal::scrolled)?.0, &0.)?;
        courier.plan(|request| rehearsal::reply(request, r#"[{"summary": "Rework the trail", "reason": "It is one idea.", "units": ["field.txt", "gates.txt", "map.txt"]}]"#));
        self.action(ask(Step::Plan))?;
        self.until("the commit kept whole", |tab| at_rest(tab) && page(tab).is_some_and(|page| page.whole().is_some())).await?;
        let told = self.on_page(|page| (page.whole().map(str::to_owned), page.told().is_some(), page.sending(), page.ready()))?;
        same("What a single commit says", &told, &(Some("It is one idea.".to_owned()), false, Sending::Waiting, true))?;
        same("The repository after two answers", &refs(&root)?, &before)?;
        courier.plan(|request| rehearsal::reply(request, PLAN));
        self.action(ask(Step::Plan))?;
        self.until("the plan to review", |tab| split::showing(&tab.ui) && previewed(tab)).await?;
        same("The plan", &self.tab.read_with(self.cx, |tab, _| summaries(tab))?, &["Rename the notes", "Open the gates", "Add the map"].map(str::to_owned).to_vec())?;
        same("The requests in all", &courier.asked().len(), &3)?;
        same("The repository before splitting", &refs(&root)?, &before)?;
        self.action(act(split::Action::Apply))?;
        self.finished("Split one commit into 3").await?;
        self.pass();
        Ok(())
    }

    async fn cancel_at_every_stage(&mut self, dir: &Path) -> Result<()> {
        self.start("SPL14");
        let (root, commit) = self.trail(dir, "Cancelled-trail")?;
        self.arrive(&root, &commit).await?;
        let before = refs(&root)?;
        let courier = self.rehearsed(PLAN)?;
        self.propose(&commit).await?;
        self.action(ask(Step::Plan))?;
        self.action(ask(Step::Leave))?;
        self.until("the page left while it was checked", history).await?;
        self.cx.background_executor().timer(Duration::from_millis(200)).await;
        same("The requests after leaving at once", &courier.asked().len(), &0)?;

        self.propose(&commit).await?;
        self.going(&courier, 0).await?;
        self.action(ask(Step::Set(0, State::Hidden)))?;
        same("What was chosen while it was sent", &self.on_page(|page| page.tally().hidden)?, &0)?;
        self.action(ask(Step::Cancel))?;
        same("The page after Cancel", &self.on_page(|page| (page.sending(), page.ready()))?, &(Sending::Failed, true))?;
        self.page_says("You cancelled the request. Rehearsal may still count what it had written toward your usage.")?;

        self.going(&courier, 1).await?;
        courier.write(40);
        self.until("the model writing", |tab| matches!(page(tab).and_then(Proposal::stage), Some(Stage::Writing(40)))).await?;
        self.key("escape")?;
        self.until("the page left while it was written", history).await?;
        same("What leaving says", &self.said()?.map(|said| said.1), &Some(PLANNING.to_owned()))?;
        courier.write(0);

        self.propose(&commit).await?;
        self.going(&courier, 2).await?;
        self.action(act(split::Action::Cancel))?;
        self.until("the page left once more", history).await?;
        courier.hold(false);
        self.cx.background_executor().timer(Duration::from_millis(200)).await;
        same("A plan after every request was cancelled", &self.tab.read_with(self.cx, |tab, _| tab.ui.split.engaged())?, &false)?;
        same("The repository after every request was cancelled", &refs(&root)?, &before)?;

        self.propose(&commit).await?;
        self.going(&courier, 3).await?;
        let other = init(dir, "Beyond-trail")?;
        record(&other, "other.txt", "other\n", "Start beyond")?;
        self.open(&other)?;
        self.until("the other repository", |tab| tab.ui.repo == "Beyond-trail" && !tab.loading_status && !tab.loading_page).await?;
        courier.hold(false);
        self.cx.background_executor().timer(Duration::from_millis(200)).await;
        same("A plan for a repository that was left", &self.tab.read_with(self.cx, |tab, _| tab.ui.split.engaged())?, &false)?;
        same("The repository that was left", &refs(&root)?, &before)?;
        self.pass();
        Ok(())
    }

    async fn plan_again_and_keep_the_plan(&mut self, dir: &Path) -> Result<()> {
        self.start("SPL15");
        let (root, commit) = self.trail(dir, "Again-trail")?;
        self.arrive(&root, &commit).await?;
        let courier = self.rehearsed(OTHER)?;
        self.plan_again(&commit, PLAN).await?;
        self.action(act(split::Action::Highlight(2)))?;
        self.action(act(split::Action::Shift(1)))?;
        self.until("the edited plan", previewed).await?;
        let edited = ["Rename the notes", "Add the map", "Open the gates"].map(str::to_owned).to_vec();
        let kept = |tab: &Tab| split::showing(&tab.ui) && previewed(tab) && summaries(tab) == edited && tab.ui.split.editor().is_some_and(|editor| editor.can_undo());
        self.until("the edits in place", kept).await?;
        self.action(act(split::Action::Again))?;
        self.until("the preview over the plan", at_rest).await?;
        self.key("backspace")?;
        self.key("s")?;
        self.key("escape")?;
        self.until("the plan unharmed after going back", kept).await?;

        self.action(act(split::Action::Again))?;
        self.until("the preview over the plan again", at_rest).await?;
        courier.fail(Some("The service is not answering."));
        self.action(ask(Step::Plan))?;
        self.until("the failure told", |tab| at_rest(tab) && page(tab).is_some_and(|page| page.sending() == Sending::Failed)).await?;
        self.page_says("The service is not answering.")?;
        self.key("escape")?;
        self.until("the plan unharmed after a failure", kept).await?;
        courier.fail(None);

        self.action(act(split::Action::Again))?;
        self.until("the preview over the plan once more", at_rest).await?;
        self.going(&courier, 1).await?;
        self.key("escape")?;
        self.until("the plan unharmed after a cancelled request", kept).await?;
        self.action(act(split::Action::Again))?;
        self.until("the preview to send from", at_rest).await?;
        self.going(&courier, 2).await?;
        self.action(act(split::Action::Again))?;
        same("The request after asking for the preview twice", &self.on_page(Proposal::sending)?, &Sending::Going)?;
        self.action(Action::Tabs(tabs::Action::Close(Some(0))))?;
        self.asked_about("Discard this split?").await?;
        courier.hold(false);
        self.until("the new plan in place of the old one", |tab| {
            split::showing(&tab.ui) && previewed(tab) && !tab.ui.prompt.open() && summaries(tab) == ["Open the gates", "Rename the notes and add the map"]
        })
        .await?;
        git_is(&root, &["rev-list", "--count", "HEAD"], "4\n")?;
        git(&root, &["reset", "-q", "--hard", "HEAD~2"])?;
        self.action(Action::Refresh)?;
        self.until("the commit gone from the branch", |tab| !tab.loading_status && !tab.loading_page && tab.ui.history_complete && tab.ui.history.len() == 2).await?;
        same("Planning a commit that is gone", &self.offered("split-commit.plan-again")?, &Availability::Disabled("This commit is no longer on main".to_owned()))?;
        self.key("escape")?;
        self.asked_about("Discard this split?").await?;
        self.action(Action::Prompt(crate::prompt::Action::Confirm))?;
        self.until("the plan discarded", |tab| !tab.ui.split.engaged()).await?;
        self.pass();
        Ok(())
    }

    async fn follow_a_moved_branch(&mut self, dir: &Path) -> Result<()> {
        self.start("SPL16");
        let (root, commit) = self.trail(dir, "Wandering-trail")?;
        self.arrive(&root, &commit).await?;
        let courier = self.rehearsed(PLAN)?;
        self.propose(&commit).await?;
        self.action(ask(Step::Message(false)))?;
        record(&root, "camp.txt", "camp\nfire\ntent\n", "Pitch a tent")?;
        self.action(ask(Step::Plan))?;
        self.until("the moved branch told", |tab| at_rest(tab) && page(tab).is_some_and(|page| page.told().is_some())).await?;
        self.page_says("The checked-out branch or its tip changed. The commit was read again. Nothing was sent.")?;
        same("The requests for a branch that moved", &courier.asked().len(), &0)?;
        same("The choices after it moved", &self.on_page(|page| page.asking().shows_message())?, &false)?;
        self.reread().await?;
        self.until("the page at rest", at_rest).await?;
        same("Whether it can be sent now", &self.on_page(Proposal::ready)?, &true)?;
        let tent = oid(&root, "HEAD")?;
        git(&root, &["reset", "-q", "--hard", "HEAD~3"])?;
        self.action(Action::Refresh)?;
        self.until("the commit gone from the branch", |tab| at_rest(tab) && page(tab).is_some_and(|page| page.stuck().is_some())).await?;
        same("Whether a commit that is gone can be sent", &self.on_page(Proposal::ready)?, &false)?;
        git(&root, &["reset", "-q", "--hard", &tent])?;
        self.action(Action::Refresh)?;
        self.until("the commit back on the branch", |tab| at_rest(tab) && page(tab).is_some_and(|page| page.stuck().is_none() && page.ready())).await?;

        self.going(&courier, 0).await?;
        let tip = oid(&root, "HEAD")?;
        record(&root, "camp.txt", "camp\nfire\ntent\nlamp\n", "Hang a lamp")?;
        self.action(Action::Refresh)?;
        self.until("the new tip noticed", |tab| tab.ui.head.as_deref().is_some_and(|head| head != tip) && !tab.loading_status).await?;
        same("The request while the branch moved", &self.on_page(Proposal::sending)?, &Sending::Going)?;
        courier.hold(false);
        self.until("the plan shown all the same", |tab| split::showing(&tab.ui) && previewed(tab)).await?;
        same("What holds the split", &self.refused()?.as_deref(), &Some("main moved since this split was planned. Plan it again to go on."))?;
        self.action(act(split::Action::Again))?;
        self.until("the preview read afresh", at_rest).await?;
        let seen = self.tab.read_with(self.cx, |tab, _| page(tab).map(|page| page.asking().source().seen == Seen::of(&tab.ui)))?;
        same("The tip it was read at", &seen, &Some(true))?;
        self.action(ask(Step::Plan))?;
        self.until("the plan for the new tip", |tab| split::showing(&tab.ui) && previewed(tab)).await?;
        same("What holds the new split", &self.refused()?, &None)?;
        self.action(act(split::Action::Apply))?;
        self.finished("Split one commit into 3").await?;
        same(
            "The commits",
            &series(&root)?.as_str(),
            &"Start the trail\nWrite the notes\nRename the notes\nOpen the gates\nAdd the map\nLight a fire\nPitch a tent\nHang a lamp\n",
        )?;
        self.pass();
        Ok(())
    }

    fn charged(&mut self, courier: &Rehearsal, account: Option<crate::reader::Account>) -> Result<()> {
        courier.switch(account);
        Ok(self.tab.update(self.cx, |tab, _, cx| proposal::account_changed(tab, cx))?)
    }

    async fn follow_a_changed_connection(&mut self, dir: &Path) -> Result<()> {
        self.start("SPL17");
        let (root, commit) = self.trail(dir, "Paying-trail")?;
        self.arrive(&root, &commit).await?;
        let before = refs(&root)?;
        let (plan, key) = (Rehearsal::pretend(Means::Plan), Rehearsal::pretend(Means::Key));
        let courier = self.rehearsed(PLAN)?;
        self.propose(&commit).await?;
        courier.switch(Some(key.clone()));
        self.action(ask(Step::Plan))?;
        self.until("the other account told", |tab| at_rest(tab) && page(tab).is_some_and(|page| page.told().is_some())).await?;
        self.page_says("The account changed. Nothing was sent.")?;
        same("Who pays now", &self.on_page(|page| page.account().cloned())?, &Some(key))?;
        self.charged(&courier, None)?;
        same("Without a connection", &self.on_page(Proposal::ready)?, &false)?;
        self.charged(&courier, Some(plan.clone()))?;
        same("With a connection again", &self.on_page(|page| (page.ready(), page.told().is_some()))?, &(true, false))?;
        let small = Rehearsal::models().pop().ok_or("No model")?;
        self.action(ask(Step::Model(Model::clone(&small))))?;
        same("The model picked", &self.on_page(|page| page.account().and_then(|account| account.model.clone()))?, &Some(small))?;
        same("The requests so far", &courier.asked().len(), &0)?;

        self.going(&courier, 0).await?;
        self.charged(&courier, Some(plan))?;
        same("The request after another model was chosen elsewhere", &self.on_page(Proposal::sending)?, &Sending::Going)?;
        self.charged(&courier, None)?;
        same("The request without its connection", &self.on_page(Proposal::sending)?, &Sending::Failed)?;
        self.page_says("The connection it was using was changed or disconnected, so the request was cancelled.")?;
        courier.hold(false);
        self.cx.background_executor().timer(Duration::from_millis(200)).await;
        same("A plan from a connection that is gone", &self.tab.read_with(self.cx, |tab, _| tab.ui.split.open())?, &false)?;
        same("The repository", &refs(&root)?, &before)?;

        let released = Arc::new(AtomicBool::new(false));
        let waits = released.clone();
        courier.plan(move |request| {
            let until = Instant::now() + Duration::from_secs(10);
            while !waits.load(Ordering::Acquire) && Instant::now() < until {
                std::thread::sleep(Duration::from_millis(5));
            }
            rehearsal::reply(request, PLAN)
        });
        self.charged(&courier, Some(Rehearsal::pretend(Means::Plan)))?;
        self.action(ask(Step::Plan))?;
        self.until("the whole answer being checked", |tab| page(tab).and_then(Proposal::stage) == Some(Stage::Checking)).await?;
        self.charged(&courier, None)?;
        same("A whole answer once its connection is gone", &self.on_page(Proposal::sending)?, &Sending::Going)?;
        released.store(true, Ordering::Release);
        self.until("the plan that was paid for", |tab| split::showing(&tab.ui) && previewed(tab)).await?;
        self.discard_the_plan().await?;
        self.pass();
        Ok(())
    }

    fn outgoing(&mut self, script: &str) -> Result<(Outgoing, String)> {
        let repo = self.tab.read_with(self.cx, |tab, _| tab.repo.clone())?.ok_or("No repository")?;
        let (outgoing, request) = self.on_page(|page| {
            let asking = page.asking();
            let account = page.account().cloned().unwrap_or_else(|| Rehearsal::pretend(Means::Plan));
            (asking.outgoing(), asking.request(&Place::planned(&repo, asking.source()), &account))
        })?;
        Ok((outgoing, rehearsal::reply(&request, script)))
    }

    async fn split_through_a_real_connection(&mut self, dir: &Path) -> Result<()> {
        self.start("SPL20");
        let fake = Fake::start()?;
        openai::serve_replay_from(&fake.base())?;
        self.cx.update(openai::start_again);
        let (root, commit) = self.guarded(dir, "Lighthouse-trail").await?;
        let (tree, before) = (git(&root, &["rev-parse", "HEAD^{tree}"])?, refs(&root)?);
        self.propose(&commit).await?;
        same("Whether it can be sent without a connection", &self.on_page(Proposal::ready)?, &false)?;
        self.action(ask(Step::Plan))?;
        self.action(Action::OpenAi(openai::Action::Connect))?;
        self.action(Action::OpenAi(openai::Action::SignIn(Who::New { client: None })))?;
        self.until("the sign-in page", |tab| matches!(tab.ui.openai.page(), Page::Waiting(url) if !url.is_empty())).await?;
        browse(handoff::opened().last().ok_or("No page was opened")?)?;
        self.until("the plan connected", |tab| at_rest(tab) && page(tab).is_some_and(|page| page.account().is_some_and(|account| account.model.is_some()))).await?;
        if self.tab.read_with(self.cx, |tab, _| *tab.ui.openai.page() != Page::Closed)? {
            self.action(Action::OpenAi(openai::Action::Close))?;
        }
        let hidden = self.on_page(|page| index(page.asking(), HIDDEN))??;
        self.action(ask(Step::Set(hidden, State::Hidden)))?;
        same("The requests before anything was approved", &fake.generations().len(), &0)?;

        fake.answer(Script::refused(500, &json!({"error": {"message": "The service is down."}})));
        self.action(ask(Step::Plan))?;
        self.until("the failure told", |tab| at_rest(tab) && page(tab).is_some_and(|page| page.sending() == Sending::Failed)).await?;
        let failed = fake.generations().len();

        let script = r#"[
            {"summary": "Open two more gates", "body": "Both were stuck.", "reason": "The gates belong together.", "units": ["gates.txt"]},
            {"summary": "Note the shore", "units": ["notes.txt", "keys.txt", "shore.png"]}
        ]"#;
        let (outgoing, answer) = self.outgoing(script)?;
        fake.set(|stage| stage.article = answer);
        self.action(ask(Step::Plan))?;
        self.until("the plan to review", |tab| split::showing(&tab.ui) && previewed(tab)).await?;
        let made = fake.generations();
        same("The requests for one plan", &(made.len() - failed), &1)?;
        let sent = made.last().ok_or("Nothing was received")?.clone();
        let told = (sent.status, sent.bearer, sent.body["input"][0]["content"].as_str(), sent.body["instructions"].as_str(), sent.body["store"].as_bool());
        same("What was sent", &told, &(200, Bearer::Plan, Some(outgoing.input.as_str()), Some(outgoing.instruction.as_str()), Some(false)))?;
        same("The form asked for", &sent.body["text"]["format"]["type"].as_str(), &Some("json_schema"))?;
        self.action(act(split::Action::Again))?;
        self.until("the preview to ask once more", at_rest).await?;
        fake.set(|stage| stage.unshaped = Some(Unshaped::Named));
        self.action(ask(Step::Plan))?;
        self.until("the plan from a service that does not know the form", |tab| split::showing(&tab.ui) && previewed(tab)).await?;
        let made = fake.generations();
        let forms: Vec<bool> = made[made.len() - 2..].iter().map(|made| made.body["text"]["format"].is_object()).collect();
        same("The requests with and without the form", &(made.len() - failed, forms), &(3, vec![true, false]))?;
        self.action(act(split::Action::Again))?;
        self.until("the preview that leaves the form out", at_rest).await?;
        let shown = self.on_page(|page| page.asking().outgoing().whole())?;
        same("The form in the exact text", &shown.contains("additionalProperties"), &false)?;
        self.action(ask(Step::Plan))?;
        self.until("the plan asked for without the form", |tab| split::showing(&tab.ui) && previewed(tab)).await?;
        let made = fake.generations();
        let last = made.last().ok_or("Nothing was received")?;
        let whole = format!("{}\n{}\n", last.body["instructions"].as_str().unwrap_or_default(), last.body["input"][0]["content"].as_str().unwrap_or_default());
        same("What was sent without the form", &(made.len() - failed, last.body["text"].is_null(), whole), &(4, true, shown))?;
        for made in &made {
            let body = made.body.to_string();
            for absent in [token().as_str(), "lighthouse", "a lamp and a long stair", "Ada Hill", "ada@example.invalid", "Lighthouse-trail", &commit] {
                if body.contains(absent) || made.text.contains(absent) {
                    return Err(format!("The service was told {absent}").into());
                }
            }
        }
        same("The repository before splitting", &refs(&root)?, &before)?;
        same("What holds the split", &self.refused()?.as_deref(), &Some("1 change is not placed yet. Move it into a commit first."))?;
        self.action(act(split::Action::Highlight(0)))?;
        self.until("all that is not placed shown", previewed).await?;
        self.action(act(split::Action::Move(crate::split::editor::To::Part(1))))?;
        self.until("the hidden file placed", previewed).await?;
        self.action(act(split::Action::Apply))?;
        self.finished("Split one commit into 2").await?;
        same("The files after splitting", &git(&root, &["rev-parse", "HEAD^{tree}"])?, &tree)?;
        same("The commits", &git(&root, &["log", "-3", "--reverse", "--format=%s"])?.as_str(), &"Open two more gates\nNote the shore\nBoil the kettle\n")?;
        git_is(&root, &["log", "-1", "--format=%B", "HEAD~1"], "Note the shore\n\nFixes #9\n\nCo-authored-by: Ada Hill <ada@example.invalid>\n\n")?;
        git_is(&root, &["log", "-1", "--format=%b", "HEAD~2"], "Both were stuck.\n\nCo-authored-by: Ada Hill <ada@example.invalid>\n\n")?;
        same("The requests after splitting", &fake.generations().len(), &made.len())?;
        self.pass();
        Ok(())
    }
}
