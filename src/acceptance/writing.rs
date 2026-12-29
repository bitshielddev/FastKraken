use super::{
    openai_mock::{Act, Bearer, Consent, Fake, Generation, Script, event, started},
    reader::{lines, local, same},
    walkthrough::COMMAND,
    *,
};
use crate::{
    commands::{self, Target},
    openai,
    reader::{
        Action as Read, Base, Help, LIMITS, Means, Mode, Model, Request, Scope, Sending, Stage, Step, To, atlas_article,
        atlas::{Atlas, Edit, FEATURE, Remote},
    },
    tabs,
};

const SHORE: &str = "survey/shore";
const HALF: &str = "The half that was written before the line broke";

fn finished() -> Act {
    Act::Say(event(&json!({"type": "response.completed", "response": {"status": "completed", "output": []}})))
}

fn crumbled(text: &str) -> Script {
    let whole: Vec<u8> = started(text).into_iter().chain([finished()]).flat_map(|act| if let Act::Say(bytes) = act { bytes } else { Vec::new() }).collect();
    Script::streamed(whole.chunks(7).map(|part| Act::Say(part.to_vec())).collect())
}

fn paused(text: &str) -> Script {
    let letters: Vec<char> = text.chars().collect();
    let (first, rest) = letters.split_at(letters.len() / 2);
    let late = event(&json!({"type": "response.output_text.delta", "output_index": 0, "content_index": 0, "delta": rest.iter().collect::<String>()}));
    let acts = started(&first.iter().collect::<String>()).into_iter().chain([Act::Hold, Act::Say(late), finished()]);
    Script::streamed(acts.collect())
}

impl Replay<'_> {
    pub(super) fn drafted(&mut self) -> Result<Request> {
        self.tab.read_with(self.cx, |tab, _| tab.ui.reader.drafted())?.ok_or_else(|| "Nothing is ready to be sent".into())
    }

    fn failed_with(&mut self) -> Result<(String, Option<Help>)> {
        let told = self.tab.read_with(self.cx, |tab, _| {
            let preview = tab.ui.reader.preview()?;
            Some((preview.sending(), preview.told()?.to_owned(), preview.help()))
        })?;
        match told {
            Some((Sending::Failed, text, help)) => Ok((text, help)),
            told => Err(format!("Expected a failure, got {told:?}").into()),
        }
    }

    pub(super) async fn written(&mut self, fake: &Fake, what: &str) -> Result<Generation> {
        self.ask(Step::Open)?;
        self.previewed(what).await?;
        let (request, before) = (self.drafted()?, fake.generations().len());
        fake.set(|stage| stage.article = atlas_article(&request));
        for _ in 0..3 {
            self.ask(Step::Generate)?;
        }
        self.until(what, |tab| tab.ui.reader.telling() && !tab.ui.reader.proposing()).await?;
        self.landed(what).await?;
        self.says("Every fifth line now says how high it is")?;
        let generations = fake.generations();
        same(&format!("The requests for {what}"), &generations.len(), &(before + 1))?;
        let made = generations[before].clone();
        let told = (made.status, made.body["input"][0]["content"].as_str(), made.body["instructions"].as_str(), made.body["store"].as_bool());
        same(&format!("What was sent for {what}"), &told, &(200, Some(request.input.as_str()), Some(request.instruction.as_str()), Some(false)))?;
        Ok(made)
    }

    pub(super) async fn refused_by_openai(&mut self, fake: &Fake, script: Script, words: &str, help: Option<Help>) -> Result<()> {
        self.ask(Step::Open)?;
        self.previewed(words).await?;
        let before = fake.generations().len();
        fake.answer(script);
        self.ask(Step::Generate)?;
        self.ask(Step::Generate)?;
        self.until(words, |tab| tab.ui.reader.sending() == Some(Sending::Failed)).await?;
        self.previewed(words).await?;
        let (told, offered) = self.failed_with()?;
        if !told.contains(words) || offered != help {
            return Err(format!("Expected {words:?} with {help:?}, got {told:?} with {offered:?}").into());
        }
        self.cx.background_executor().timer(Duration::from_millis(30)).await;
        same(&format!("The requests after {words:?}"), &fake.generations().len(), &(before + 1))
    }

    pub(super) async fn on_air(&mut self, fake: &Fake, what: &str) -> Result<usize> {
        self.ask(Step::Open)?;
        self.previewed(what).await?;
        let request = self.drafted()?;
        fake.set(|stage| stage.paused = true);
        fake.answer(paused(&atlas_article(&request)));
        self.ask(Step::Generate)?;
        self.until(what, |tab| tab.ui.reader.preview().is_some_and(|preview| matches!(preview.stage(), Some(Stage::Writing(words)) if words > 20))).await?;
        Ok(fake.generations().len())
    }

    pub(super) async fn hung_up(&mut self, fake: &Fake, what: &str) -> Result<()> {
        for _ in 0..400 {
            if fake.generations().last().is_some_and(|made| made.hung_up) {
                fake.set(|stage| stage.paused = false);
                self.cx.background_executor().timer(Duration::from_millis(30)).await;
                return Ok(());
            }
            self.cx.background_executor().timer(Duration::from_millis(5)).await;
        }
        Err(format!("The connection stayed open after {what}").into())
    }

    fn article_there(&mut self) -> Result<Option<Vec<String>>> {
        let there = self.tab.read_with(self.cx, |tab, _| tab.ui.reader.walkthrough().is_some())?;
        if there { self.written_there().map(Some) } else { Ok(None) }
    }

    pub(super) fn running(&mut self) -> Result<usize> {
        Ok(self.tab.read_with(self.cx, |tab, _| tab.ui.reader.runs().len())?)
    }

    pub(super) fn notice_says(&mut self, text: &str) -> Result<()> {
        let told = self.tab.read_with(self.cx, |tab, _| tab.ui.notices.text())?;
        if told.contains(text) { Ok(()) } else { Err(format!("No notice says {text:?}: {told:?}").into()) }
    }

    pub(super) async fn write_walkthroughs(&mut self, dir: &Path, fake: &Fake) -> Result<()> {
        self.start("RDR10");
        let atlas = self.atlas(dir, "stream", Remote::Plain).await?;
        self.choose(&local(FEATURE), "branch.read")?;
        self.landed("the branch to have written about").await?;
        self.unrehearsed()?;
        let plan = self.cx.update(|cx| openai::office(cx).connections()).into_iter().find(|held| held.means == Means::Plan).ok_or("The plan is gone")?.id;
        self.ask(Step::Open)?;
        self.previewed("the preview before choosing who pays").await?;
        self.action(Action::OpenAi(openai::Action::Connect))?;
        self.action(Action::OpenAi(openai::Action::Choose(Some(plan.clone()))))?;
        self.previewed("the preview for the plan").await?;
        self.in_crumbs(fake).await?;
        self.broken_streams(fake).await?;
        self.another_model(fake).await?;
        self.cancelled_at_once(fake).await?;
        self.left_for_something_else(&atlas, fake, &plan).await?;
        self.behind_another_tab(dir, fake).await?;
        self.commits_arrive_meanwhile(&atlas, fake).await?;
        self.pushed_once_it_is_written(&atlas, fake).await?;
        self.pushed_or_deleted_while_it_writes(&atlas, fake).await?;
        self.removed_while_it_writes(fake, &plan).await?;
        let keys = fake.generations().iter().filter(|made| made.bearer == Bearer::Key).map(|made| made.body["max_output_tokens"].is_null()).collect::<Vec<_>>();
        same("The requests paid by key without a limit", &keys.contains(&true), &false)?;
        self.pass();
        Ok(())
    }

    async fn in_crumbs(&mut self, fake: &Fake) -> Result<()> {
        let request = self.drafted()?;
        let before = fake.generations().len();
        fake.answer(crumbled(&atlas_article(&request)));
        for _ in 0..4 {
            self.ask(Step::Generate)?;
        }
        self.until("the article in crumbs", |tab| tab.ui.reader.telling() && !tab.ui.reader.proposing()).await?;
        self.landed("the article in crumbs").await?;
        self.says("Now two of them speak up: one says 100 m, the other 200 m.")?;
        same("The requests after four clicks", &fake.generations().len(), &(before + 1))
    }

    async fn broken_streams(&mut self, fake: &Fake) -> Result<()> {
        let before = self.article_there()?;
        let half = || started(&format!("<h1>{HALF}</h1><p>It goes on"));
        let with = |end: serde_json::Value| Script::streamed([half(), vec![Act::Say(event(&end))]].concat());
        let refused = |status, code: &str| Script::refused(status, &json!({"error": {"code": code, "message": "In the words of OpenAI"}}));
        let long = format!("<h1>Long</h1><p>{}</p>", "a word ".repeat(LIMITS.article / 7 + 10));
        let limited = Script { heads: vec![("Retry-After", "7".to_owned())], ..refused(429, "rate_limit_exceeded") };
        openai::hurry_replay(Some(openai::Patience { connect: Duration::from_secs(2), idle: Duration::from_millis(400), overall: Duration::from_secs(20) }));
        let cases = [
            (Script::streamed([half(), vec![Act::Cut]].concat()), "The article stopped before its end", None),
            (Script::streamed([half(), vec![Act::Wait(Duration::from_secs(2))]].concat()), "OpenAI sent nothing more", None),
            (with(json!({"type": "response.failed", "response": {"error": {"code": "server_error", "message": "In the words of OpenAI"}}})), "In the words of OpenAI", None),
            (with(json!({"type": "response.incomplete", "response": {"incomplete_details": {"reason": "max_output_tokens"}}})), "the longest one allowed", None),
            (Script::streamed(vec![Act::Say(b"data: {\"type\":\n\n".to_vec())]), "not in the form FastKraken expects", None),
            (Script::article("Sorry, I cannot tell."), "It begins: “Sorry, I cannot tell.” It counts toward your usage", Some(Help::Model)),
            (Script::article(&long), "the longest FastKraken shows", None),
            (limited, "Wait 7 seconds", None),
            (refused(429, "subscription_sharing_usage_limit_exceeded"), "usage limit was reached", Some(Help::Usage)),
            (refused(400, "context_length_exceeded"), "read fewer commits", Some(Help::Model)),
        ];
        self.scrolled_to_the_end("the preview before a refusal").await?;
        self.refused_by_openai(fake, refused(429, "slow_down"), "Wait a while", None).await?;
        self.reason_in_sight("a refusal")?;
        for (script, words, help) in cases {
            self.refused_by_openai(fake, script, words, help).await?;
            let answer = self.tab.read_with(self.cx, |tab, _| tab.ui.reader.preview().and_then(|preview| preview.answer().map(str::to_owned)))?;
            if words.starts_with("It begins") {
                same("What can be copied", &self.answer_copied()?.as_deref(), &Some("Sorry, I cannot tell."))?;
                let told = self.failed_with()?.0;
                same("Whether the request can be named", &told.contains("OpenAI's ID for the request is req_written."), &true)?;
            } else {
                same("The answer kept", &answer, &None)?;
            }
            let drawn = self.tab.read_with(self.cx, |tab, _| tab.ui.reader.preview().map(|preview| preview.ready()))?;
            same("Whether it can be asked again by hand", &drawn, &Some(true))?;
        }
        openai::hurry_replay(None);
        self.ask(Step::Leave)?;
        self.landed("the article from before").await?;
        let after = self.article_there()?;
        same("The article after ten that failed", &after, &before)?;
        match after.unwrap_or_default().iter().find(|text| text.contains(HALF)) {
            Some(text) => Err(format!("Half an article is shown: {text:?}").into()),
            None => Ok(()),
        }
    }

    fn answer_copied(&mut self) -> Result<Option<String>> {
        let saved = self.cx.update(|cx| cx.read_from_clipboard());
        self.ask(Step::CopyAnswer)?;
        let copied = self.cx.update(|cx| cx.read_from_clipboard().and_then(|item| item.text()));
        self.cx.update(|cx| cx.write_to_clipboard(saved.unwrap_or_else(|| gpui::ClipboardItem::new_string(String::new()))));
        Ok(copied)
    }

    async fn scrolled_to_the_end(&mut self, what: &str) -> Result<()> {
        self.ask(Step::Open)?;
        self.previewed(what).await?;
        self.key("end")?;
        self.previewed(what).await?;
        let (top, most) = self.scrolled()?;
        if most <= 0. || top < most - 1. {
            return Err(format!("The preview was not scrolled to its end: {top} of {most}").into());
        }
        Ok(())
    }

    fn scrolled(&mut self) -> Result<(f32, f32)> {
        self.tab.read_with(self.cx, |tab, _| tab.ui.reader.preview().map(|preview| preview.scrolled()))?.ok_or_else(|| "There is no preview".into())
    }

    fn reason_in_sight(&mut self, what: &str) -> Result<()> {
        let standing = self.tab.read_with(self.cx, |tab, _| tab.ui.reader.preview().map(|preview| preview.standing(&LIMITS)))?.unwrap_or_default();
        let seen = (self.scrolled()?.0, standing.starts_with("No walkthrough was written. The reason is at the top"));
        same(&format!("Where the preview stands after {what}"), &seen, &(0., true))
    }

    async fn another_model(&mut self, fake: &Fake) -> Result<()> {
        let listed = |slugs: &[&str]| json!({"models": slugs.iter().map(|slug| json!({"slug": slug, "display_name": slug.to_uppercase(), "visibility": "list"})).collect::<Vec<_>>()});
        fake.set(|stage| stage.models = Some((200, listed(&["gpt-plan", "gpt-second"]))));
        self.ask(Step::Open)?;
        self.ask(Step::FindModels)?;
        self.previewed("the models asked for again").await?;
        let missing = Script::refused(404, &json!({"error": {"code": "model_not_found", "param": "model", "message": "Not for you"}}));
        self.refused_by_openai(fake, missing, "does not offer GPT-PLAN to this connection", Some(Help::Model)).await?;
        self.ask(Step::Models(true))?;
        let offered = self.tab.read_with(self.cx, |tab, _| tab.ui.reader.preview().map(|preview| preview.offer().models.clone()))?.unwrap_or_default();
        let second = offered.get(1).cloned().ok_or("Only one model is offered")?;
        self.ask(Step::Model(second.clone()))?;
        self.previewed("the other model").await?;
        let made = self.written(fake, "the article by the other model").await?;
        same("The model that wrote it", &made.body["model"].as_str(), &Some("gpt-second"))?;
        self.cx.update(openai::start_again);
        self.ask(Step::Open)?;
        self.previewed("the preview after a relaunch").await?;
        let model = |replay: &mut Self| replay.tab.read_with(replay.cx, |tab, _| tab.ui.reader.preview().and_then(|preview| preview.account()?.model.clone()));
        same("The model after a relaunch", &model(self)?, &Some(second))?;
        fake.set(|stage| stage.models = None);
        self.ask(Step::FindModels)?;
        self.previewed("the preview once that model is gone").await?;
        let (ready, asking) = self.tab.read_with(self.cx, |tab, _| tab.ui.reader.preview().map(|preview| (preview.ready(), preview.asking())))?.unwrap_or_default();
        same("What a model that is gone leaves", &(model(self)?, ready, asking), &(None, false, false))?;
        self.ask(Step::Model(Model { slug: "gpt-plan".into(), name: "GPT Plan".into() }))?;
        self.previewed("the first model again").await?;
        same("The model chosen again", &model(self)?.map(|model| model.slug), &Some("gpt-plan".to_owned()))
    }

    async fn cancelled_at_once(&mut self, fake: &Fake) -> Result<()> {
        self.ask(Step::Leave)?;
        self.landed("the article before a change of mind").await?;
        let before = self.article_there()?;
        self.scrolled_to_the_end("the preview before cancelling").await?;
        let count = self.on_air(fake, "a walkthrough to cancel").await?;
        self.ask(Step::Cancel)?;
        let (told, help) = self.failed_with()?;
        let said = (told.contains("You cancelled"), told.contains("toward your usage"), help);
        same("What cancelling says at once", &said, &(true, true, None))?;
        self.hung_up(fake, "cancelling").await?;
        self.previewed("the preview after cancelling").await?;
        self.reason_in_sight("cancelling")?;
        self.ask(Step::Leave)?;
        self.landed("the article after cancelling").await?;
        same("What cancelling leaves", &(self.article_there()? == before, fake.generations().len()), &(true, count))?;

        let count = self.on_air(fake, "a walkthrough to cancel from the page").await?;
        self.ask(Step::Leave)?;
        self.read_action(Read::Read(Mode::Files))?;
        self.seen("the files meanwhile").await?;
        let writing = self.tab.read_with(self.cx, |tab, cx| {
            let entry = commands::find(COMMAND).map(|command| (command.title)(&tab.ui, &Target::Repo).to_string());
            let cancel = commands::find("reader.cancel-walkthrough").and_then(|command| commands::entry(command, &tab.ui, &Target::Repo, cx)).is_some();
            (tab.ui.reader.writing(), entry, cancel)
        })?;
        same("What is offered while it is written", &writing, &(true, Some("See the walkthrough being written".to_owned()), true))?;
        for _ in 0..6 {
            if self.tab.read_with(self.cx, |tab, _| tab.ui.reader.proposing())? {
                break;
            }
            self.key("escape")?;
        }
        let there = |replay: &mut Self| replay.tab.read_with(replay.cx, |tab, _| (tab.ui.reader.proposing(), tab.ui.reader.writing()));
        same("Where the last Escape leads while it is written", &there(self)?, &(true, true))?;
        self.key("escape")?;
        same("Where Escape leads from there", &there(self)?, &(false, true))?;
        self.ask(Step::Cancel)?;
        self.notice_says("You cancelled the walkthrough.")?;
        self.hung_up(fake, "cancelling from the page").await?;
        same("The requests after cancelling twice", &fake.generations().len(), &count)
    }

    async fn left_for_something_else(&mut self, atlas: &Atlas, fake: &Fake, plan: &str) -> Result<()> {
        let count = self.on_air(fake, "a walkthrough of changes that are left").await?;
        self.read_action(Read::Open(Scope::Commit(atlas.metres.clone())))?;
        self.notice_says("Still writing the walkthrough")?;
        self.seen("the other changes").await?;
        same("The article among other changes", &(self.article_there()?, self.running()?, fake.generations().len()), &(None, 1, count))?;

        let branch = Scope::Branch { branch: FEATURE.into(), base: Base::Suggested };
        self.read_action(Read::Open(branch.clone()))?;
        self.seen("the branch again").await?;
        let writing = |replay: &mut Self| replay.tab.read_with(replay.cx, |tab, _| tab.ui.reader.writing());
        same("The walkthrough picked up again", &(writing(self)?, self.running()?), &(true, 1))?;
        self.ask(Step::Cancel)?;
        self.hung_up(fake, "cancelling what was picked up again").await?;

        self.on_air(fake, "a walkthrough compared anew").await?;
        self.ask(Step::Leave)?;
        self.read_action(Read::Read(Mode::Files))?;
        self.read_action(Read::Base(Base::Commit(atlas.metres.clone())))?;
        self.seen("the branch from another base").await?;
        same("The walkthrough from before another base", &(writing(self)?, self.running()?, self.article_there()?), &(false, 1, None))?;
        self.read_action(Read::Stop(branch))?;
        self.hung_up(fake, "cancelling it from another base").await?;
        self.notice_says("You cancelled the walkthrough.")?;
        same("What is written after that", &self.running()?, &0)?;

        self.on_air(fake, "a walkthrough whose account goes").await?;
        fake.set(|stage| stage.lingering = true);
        self.action(Action::OpenAi(openai::Action::Disconnect(plan.to_owned())))?;
        self.until("the question before disconnecting", |tab| tab.ui.prompt.open()).await?;
        self.action(Action::Prompt(crate::prompt::Action::Confirm))?;
        self.hung_up(fake, "disconnecting").await?;
        let state = self.tab.read_with(self.cx, |tab, _| (tab.ui.openai.busy(), tab.ui.reader.writing(), tab.ui.reader.walkthrough().is_some()))?;
        same("What a sign-out that takes its time leaves", &state, &(true, false, false))?;
        fake.set(|stage| stage.lingering = false);
        self.until("the account disconnected", |tab| !tab.ui.openai.busy()).await?;
        self.previewed("the preview without its account").await?;
        let told = self.tab.read_with(self.cx, |tab, _| tab.ui.reader.preview().and_then(|preview| preview.told().map(str::to_owned)))?.unwrap_or_default();
        let ready = self.tab.read_with(self.cx, |tab, _| tab.ui.reader.preview().is_some_and(|preview| preview.ready()))?;
        same("What disconnecting leaves", &(told.contains("changed or disconnected"), ready, self.article_there()?), &(true, false, None))?;
        self.action(Action::OpenAi(openai::Action::Connect))?;
        self.signing_in(openai::Who::Saved { id: plan.to_owned(), consent: false }, "the account signed in again").await?;
        self.previewed("the preview with its account again").await?;

        self.on_air(fake, "a walkthrough that Reader is closed on").await?;
        self.read_closed().await?;
        self.notice_says("Still writing the walkthrough")?;
        same("The walkthrough after closing Reader", &self.running()?, &1)?;
        fake.set(|stage| stage.paused = false);
        self.until("the article written behind the graph", |tab| tab.ui.reader.runs().is_empty()).await?;
        same("Whether Reader opens by itself", &self.tab.read_with(self.cx, |tab, _| tab.ui.reader.open())?, &false)?;
        self.take_notice("The walkthrough is ready", "Read it")?;
        self.until("the article from its notice", |tab| tab.ui.reader.telling()).await?;
        self.landed("the article from its notice").await?;
        same("The requests after closing Reader", &fake.generations().len(), &(count + 3))?;
        self.choose(&local(FEATURE), "branch.read")?;
        self.seen("the branch after closing Reader").await.map(drop)
    }

    async fn behind_another_tab(&mut self, dir: &Path, fake: &Fake) -> Result<()> {
        let home = self.tab.read_with(self.cx, |tab, _| tab.repo.as_ref().map(|repo| repo.root.clone()))?.ok_or("No repository is open")?;
        let first = self.tab.tabs(self.cx)?.1;
        let count = self.on_air(fake, "a walkthrough behind another tab").await?;
        let other = Self::sheet(dir, "beside", Remote::Absent)?;
        let (path, root) = (other.root.clone(), other.root.clone());
        self.cx.update(move |cx| tabs::open_elsewhere(path, |_, _| {}, cx));
        self.until("the other tab in front", move |tab| tab.repo.as_ref().is_some_and(|repo| repo.root == root) && tab.ui.refs.oid_of(&local("main")).is_some()).await?;
        let second = self.tab.tabs(self.cx)?.1;
        fake.set(|stage| stage.paused = false);
        for _ in 0..400 {
            if self.tab.read_tab(self.cx, first, |tab, _| tab.ui.reader.telling())?.unwrap_or_default() {
                break;
            }
            self.cx.background_executor().timer(Duration::from_millis(5)).await;
        }
        let front = self.tab.read_with(self.cx, |tab, _| (tab.repo.as_ref().map(|repo| repo.root.clone()), tab.ui.reader.open(), tab.ui.reader.walkthrough().is_some()))?;
        self.notice_says("The walkthrough is ready in")?;
        same("The tab in front when the article came", &(self.tab.tabs(self.cx)?.1, front), &(second, (Some(other.root.clone()), false, false)))?;
        self.action(Action::Tabs(tabs::Action::Show(first)))?;
        self.until("the first tab with its article", move |tab| tab.repo.as_ref().is_some_and(|repo| repo.root == home) && tab.ui.reader.telling()).await?;
        self.landed("the article written behind another tab").await?;
        self.says("Every fifth line now says how high it is")?;
        same("The requests for a tab that was behind", &fake.generations().len(), &count)
    }

    async fn commits_arrive_meanwhile(&mut self, atlas: &Atlas, fake: &Fake) -> Result<()> {
        let count = self.on_air(fake, "a walkthrough overtaken by a commit").await?;
        let coast = atlas.commit(91, &[&atlas.guide], &[Edit::write("src/coast.rs", "pub struct Coast;\n")], "Start the coast")?;
        atlas.branch(FEATURE, &coast)?;
        self.tip_listed(FEATURE, &coast).await?;
        self.until("the new commit in Reader", move |tab| tab.ui.reader.resolved().is_some_and(|found| found.commits.contains(&coast))).await?;
        same("Whether it is still written", &self.tab.read_with(self.cx, |tab, _| tab.ui.reader.writing())?, &true)?;
        fake.set(|stage| stage.paused = false);
        self.until("the overtaken article", |tab| tab.ui.reader.telling() && !tab.ui.reader.proposing()).await?;
        self.landed("the overtaken article").await?;
        same("Whether the article is told to be of before", &self.tab.read_with(self.cx, |tab, _| tab.ui.reader.outdated())?, &true)?;
        let there = self.tab.read_with(self.cx, |tab, _| tab.ui.reader.at().cloned())?;
        self.read_action(Read::Follow(To::Cite(0)))?;
        self.landed("an excerpt of before").await?;
        self.read_action(Read::Follow(To::Source(0)))?;
        self.landed("a source of before").await?;
        self.notice_says("The commits changed after this was written")?;
        let after = self.tab.read_with(self.cx, |tab, _| (tab.ui.reader.at().cloned(), tab.ui.reader.telling()))?;
        same("Where a source of before leads", &after, &(there, true))?;
        self.ask(Step::Open)?;
        self.previewed("a fresh preview after the commit").await?;
        let commits = lines(atlas, &["rev-list", &format!("{}..{FEATURE}", atlas.metres)])?.len();
        let held = self.tab.read_with(self.cx, |tab, _| tab.ui.reader.resolved().map(|found| found.commits.len()))?;
        let request = self.drafted()?;
        same("What a fresh preview holds", &(request.input.contains("src/coast.rs"), held >= Some(commits)), &(true, true))?;
        self.cx.background_executor().timer(Duration::from_millis(50)).await;
        same("The requests after a new commit", &fake.generations().len(), &count)?;
        self.read_closed().await
    }

    async fn shore_unpushed(&mut self, atlas: &Atlas, what: &str) -> Result<()> {
        atlas.git(&["push", "--quiet", "--force", "origin", &format!("{}:refs/heads/{SHORE}", atlas.lines)])?;
        atlas.branch(SHORE, &atlas.guide)?;
        self.tip_listed(SHORE, &atlas.guide).await?;
        let base = Base::Ref(format!("refs/remotes/origin/{SHORE}").into());
        self.read_action(Read::Open(Scope::Branch { branch: SHORE.into(), base }))?;
        let tip = atlas.guide.clone();
        self.until(what, move |tab| tab.ui.reader.resolved().is_some_and(|found| found.commits.len() == 3 && found.commits.contains(&tip))).await?;
        self.read_action(Read::Read(Mode::Files))?;
        self.landed(what).await
    }

    async fn shore_pushed(&mut self, atlas: &Atlas) -> Result<()> {
        atlas.git(&["push", "--quiet", "origin", SHORE])?;
        self.action(Action::Refresh)?;
        self.until("nothing left to read after a push", |tab| tab.ui.reader.resolved().is_some_and(|found| found.commits.is_empty())).await
    }

    fn blank_or_trouble(&mut self) -> Result<Option<String>> {
        self.tab.read_with(self.cx, |tab, _| tab.ui.reader.trouble().or_else(|| tab.ui.reader.blank())).map_err(Into::into)
    }

    fn since(&mut self) -> Result<String> {
        Ok(self.tab.read_with(self.cx, |tab, _| tab.ui.reader.since())?.unwrap_or_default())
    }

    async fn pushed_once_it_is_written(&mut self, atlas: &Atlas, fake: &Fake) -> Result<()> {
        self.shore_unpushed(atlas, "a branch that will be pushed").await?;
        self.written(fake, "a walkthrough of unpushed commits").await?;
        let count = fake.generations().len();
        self.shore_pushed(atlas).await?;
        self.landed("the article after a push").await?;
        self.says("Every fifth line now says how high it is")?;
        let state = |replay: &mut Self| replay.tab.read_with(replay.cx, |tab, _| (tab.ui.reader.telling(), tab.ui.reader.outdated()));
        same("The article after a push", &(state(self)?, self.blank_or_trouble()?), &((true, true), None))?;
        same("What the article says of the push", &self.since()?.contains("no commits left to read here"), &true)?;
        self.read_action(Read::Follow(To::Cite(0)))?;
        self.landed("an excerpt after a push").await?;
        self.read_action(Read::Follow(To::Source(0)))?;
        self.landed("a source after a push").await?;
        same("Where a source leads after a push", &state(self)?, &(true, true))?;
        self.ask(Step::Open)?;
        same("A preview of nothing", &self.tab.read_with(self.cx, |tab, _| tab.ui.reader.proposing())?, &false)?;
        self.read_action(Read::Tell(false))?;
        self.landed("no commits beside the article").await?;
        same("The original commits after a push", &(state(self)?.0, self.blank_or_trouble()?), &(false, Some("No commits to read".to_owned())))?;
        self.read_action(Read::Tell(true))?;
        self.landed("the article again after a push").await?;
        self.says("Every fifth line now says how high it is")?;
        self.read_action(Read::Tell(false))?;

        let cove = atlas.commit(92, &[&atlas.guide], &[Edit::write("src/cove.rs", "pub struct Cove;\n")], "Start the cove")?;
        atlas.branch(SHORE, &cove)?;
        self.tip_listed(SHORE, &cove).await?;
        let tip = cove.clone();
        self.until("a commit after the push", move |tab| tab.ui.reader.resolved().is_some_and(|found| found.commits == [tip.clone()])).await?;
        self.landed("the chapter of a commit after the push").await?;
        self.says("Start the cove")?;
        same("The chapter after the push", &self.tab.read_with(self.cx, |tab, _| tab.ui.reader.chapter().cloned())?, &Some(cove))?;
        atlas.branch(SHORE, &atlas.guide)?;
        atlas.git(&["update-ref", "-d", &format!("refs/heads/{SHORE}")])?;
        self.action(Action::Refresh)?;
        self.until("the branch of the article deleted", |tab| tab.ui.reader.trouble().is_some()).await?;
        self.read_action(Read::Tell(true))?;
        self.landed("the article of a deleted branch").await?;
        self.says("Every fifth line now says how high it is")?;
        same("The article of a deleted branch", &(state(self)?, self.since()?.contains("no longer exists")), &((true, true), true))?;
        same("The requests for an article that was kept", &fake.generations().len(), &count)?;
        self.read_closed().await
    }

    async fn pushed_or_deleted_while_it_writes(&mut self, atlas: &Atlas, fake: &Fake) -> Result<()> {
        let there = |replay: &mut Self| replay.tab.read_with(replay.cx, |tab, _| (tab.ui.reader.proposing(), tab.ui.reader.writing()));
        self.shore_unpushed(atlas, "a branch pushed while it is written about").await?;
        self.on_air(fake, "a walkthrough overtaken by a push").await?;
        self.shore_pushed(atlas).await?;
        same("The waiting page after a push", &(there(self)?, self.blank_or_trouble()?), &((true, true), None))?;
        self.key("escape")?;
        same("The page behind it after a push", &(there(self)?, self.blank_or_trouble()?), &((false, true), Some("No commits to read".to_owned())))?;
        self.key("escape")?;
        same("Where Escape leads after a push", &there(self)?, &(true, true))?;
        self.ask(Step::Cancel)?;
        self.hung_up(fake, "cancelling after a push").await?;
        same("The notice after cancelling", &self.latest_notice()?.0, &"The walkthrough was cancelled".to_owned())?;
        same("The page after cancelling", &(there(self)?, self.blank_or_trouble()?), &((false, false), Some("No commits to read".to_owned())))?;
        self.key("escape")?;
        self.until("Reader closed by one Escape", |tab| !tab.ui.reader.open()).await?;

        self.shore_unpushed(atlas, "a branch deleted while it is written about").await?;
        let count = self.on_air(fake, "a walkthrough whose branch is deleted").await?;
        self.ask(Step::Leave)?;
        atlas.git(&["update-ref", "-d", &format!("refs/heads/{SHORE}")])?;
        self.action(Action::Refresh)?;
        self.until("the branch deleted meanwhile", |tab| tab.ui.reader.trouble().is_some_and(|told| told.contains("no longer exists"))).await?;
        self.ask(Step::Open)?;
        same("The way back to the waiting page", &there(self)?, &(true, true))?;
        self.ask(Step::Leave)?;
        fake.set(|stage| stage.paused = false);
        self.until("the article of a branch deleted meanwhile", |tab| tab.ui.reader.walkthrough().is_some() && !tab.ui.reader.writing()).await?;
        self.take_notice("The walkthrough is ready", "Read it")?;
        self.landed("the article opened from its notice").await?;
        self.says("Every fifth line now says how high it is")?;
        same("The article opened from its notice", &(self.since()?.contains("no longer exists"), fake.generations().len()), &(true, count))?;
        self.read_closed().await?;

        self.shore_unpushed(atlas, "a branch whose article fails after a push").await?;
        self.ask(Step::Open)?;
        self.previewed("the preview before a failure after a push").await?;
        fake.set(|stage| stage.paused = true);
        fake.answer(Script::streamed([started("<h1>Half</h1>"), vec![Act::Hold, Act::Cut]].concat()));
        self.ask(Step::Generate)?;
        self.until("a request that will fail", |tab| tab.ui.reader.preview().is_some_and(|preview| matches!(preview.stage(), Some(Stage::Writing(_))))).await?;
        self.shore_pushed(atlas).await?;
        fake.set(|stage| stage.paused = false);
        self.until("the failure after a push", |tab| !tab.ui.reader.writing()).await?;
        let (title, text) = self.latest_notice()?;
        same("The notice of a failure after a push", &(title.as_str(), text.contains("The article stopped before its end")), &("The walkthrough was not written", true))?;
        same("The page after a failure", &(there(self)?, self.blank_or_trouble()?), &((false, false), Some("No commits to read".to_owned())))?;
        self.read_closed().await
    }

    fn latest_notice(&mut self) -> Result<(String, String)> {
        self.tab.read_with(self.cx, |tab, _| tab.ui.notices.newest().map(|notice| (notice.title.clone(), notice.text())))?.ok_or_else(|| "There is no notice".into())
    }

    async fn removed_while_it_writes(&mut self, fake: &Fake, plan: &str) -> Result<()> {
        let listed = |replay: &mut Self| replay.cx.update(|cx| openai::office(cx).connections().into_iter().filter(|held| held.means == Means::Plan).map(|held| (held.id.clone(), held.title())).collect::<Vec<_>>());
        let payer = |replay: &mut Self| replay.tab.read_with(replay.cx, |tab, _| Some(tab.ui.reader.preview()?.account()?.name.clone()));
        self.choose(&local(FEATURE), "branch.read")?;
        self.seen("the branch before an account is removed").await?;
        self.ask(Step::Open)?;
        self.previewed("the preview before an account is removed").await?;
        let (first, before) = (payer(self)?.ok_or("Nobody pays")?, listed(self));
        let second = format!("{first} (2)");
        fake.set(|stage| stage.consent = Consent::WithoutPlan);
        self.action(Action::OpenAi(openai::Action::Connect))?;
        self.signing_in(openai::Who::New { client: None }, "the same account without its plan").await?;
        let again = self.failure()?.2;
        fake.set(|stage| stage.consent = Consent::Given);
        self.signing_in(again, "the plan of the same account allowed").await?;
        self.notice_says(&format!("{first} was already in the list"))?;
        let repaired = listed(self).into_iter().find(|(_, title)| *title == second).ok_or("The repaired sign-in is not listed")?;
        self.agreed(openai::Action::Remove(repaired.0), "the repaired sign-in removed").await?;
        same("What is left without it", &listed(self), &before)?;
        let live = fake.set(|stage| stage.live());
        self.tab.update(self.cx, |tab, _, _| {
            let shown: Vec<u64> = tab.ui.notices.items().iter().map(|notice| notice.id).collect();
            shown.into_iter().for_each(|id| _ = tab.ui.notices.remove(id));
        })?;
        self.action(Action::OpenAi(openai::Action::Connect))?;
        self.signing_in(openai::Who::New { client: None }, "the same account signed in twice").await?;
        self.notice_says(&format!("{first} was already in the list"))?;
        let both = listed(self);
        let added = both.iter().find(|(id, _)| before.iter().all(|(held, _)| held != id)).cloned().ok_or("The second sign-in is not listed")?;
        same("The second sign-in", &(both.len(), &added.1, payer(self)?, fake.set(|stage| stage.live())), &(before.len() + 1, &second, Some(second.clone()), live + 1))?;

        let count = self.on_air(fake, "a walkthrough whose account is removed").await?;
        self.read_closed().await?;
        fake.set(|stage| stage.lingering = true);
        self.action(Action::OpenAi(openai::Action::Remove(added.0.clone())))?;
        self.until("the question before removing", |tab| tab.ui.prompt.open()).await?;
        self.action(Action::Prompt(crate::prompt::Action::Confirm))?;
        self.hung_up(fake, "removing the account").await?;
        let busy = self.tab.read_with(self.cx, |tab, _| tab.ui.openai.busy())?;
        same("What a removal that takes its time leaves", &(busy, self.running()?), &(true, 0))?;
        self.notice_says("changed or disconnected")?;
        fake.set(|stage| stage.lingering = false);
        self.until("the account removed", |tab| !tab.ui.openai.busy()).await?;
        self.choose(&local(FEATURE), "branch.read")?;
        self.seen("the branch without the removed account").await?;
        self.ask(Step::Open)?;
        self.previewed("the preview without the removed account").await?;
        let left = (listed(self), payer(self)?, fake.set(|stage| stage.live()), fake.generations().len());
        same("What removing leaves", &left, &(before.clone(), None, live, count))?;
        self.ask(Step::Generate)?;
        self.previewed("nothing without the removed account").await?;
        same("The requests without the removed account", &fake.generations().len(), &count)?;

        self.action(Action::OpenAi(openai::Action::Connect))?;
        self.action(Action::OpenAi(openai::Action::Choose(Some(plan.to_owned()))))?;
        self.previewed("the preview for the account that stayed").await?;
        same("Who pays once the other is chosen", &payer(self)?, &Some(first))?;
        self.written(fake, "a walkthrough by the account that stayed").await?;
        self.read_closed().await
    }
}
