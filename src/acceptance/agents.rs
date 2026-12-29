use super::{
    pi_mock,
    reader::{kept, local, same},
    *,
};
use crate::reader::{
    Action as Read, Format, Help, Key, LIMITS, Refused, Scope, Sending, Step, Way,
    atlas::{Atlas, Edit, FEATURE, Remote},
};
use serde_json::Value;

const HELD: &str = "SHEETS_TOKEN=quiet\n";

struct Pi {
    bin: PathBuf,
    folder: PathBuf,
}

impl Pi {
    fn put(&self, name: &str, text: Option<&str>) -> Result<()> {
        let path = self.folder.join(name);
        Ok(match text {
            Some(text) => fs::write(path, text)?,
            None if path.exists() => fs::remove_file(path)?,
            None => {}
        })
    }

    fn asked(&self, role: &str) -> Vec<Value> {
        let log = fs::read_to_string(self.folder.join("log")).unwrap_or_default();
        log.lines().filter_map(|line| serde_json::from_str::<Value>(line).ok()).filter(|record| record["role"] == role).collect()
    }
}

fn folders() -> usize {
    let names = fs::read_dir("/tmp").into_iter().flatten().flatten().map(|entry| entry.file_name().to_string_lossy().into_owned());
    names.filter(|name| name.starts_with("walkthrough-")).count()
}

impl Replay<'_> {
    fn agents(&mut self) -> Result<(Way, Option<String>, bool, String)> {
        self.tab
            .read_with(self.cx, |tab, _| {
                let preview = tab.ui.reader.preview()?;
                Some((preview.way(), preview.account().map(|account| account.shown()), preview.ready(), preview.standing(&tab.ui.reader.bounds())))
            })?
            .ok_or_else(|| "There is no preview".into())
    }

    fn agents_failed(&mut self) -> Result<(Option<String>, Option<Help>)> {
        Ok(self.tab.read_with(self.cx, |tab, _| tab.ui.reader.preview().map(|preview| (preview.told().map(str::to_owned), preview.help())))?.unwrap_or_default())
    }

    fn steps_told(&mut self) -> Result<Vec<String>> {
        Ok(self.tab.read_with(self.cx, |tab, _| tab.ui.reader.preview().map(|preview| preview.steps()))?.unwrap_or_default())
    }

    async fn no_folders_left(&mut self, before: usize) -> Result<()> {
        for _ in 0..600 {
            if folders() <= before {
                return Ok(());
            }
            self.cx.background_executor().timer(Duration::from_millis(10)).await;
        }
        Err("The folders of a run were left behind".into())
    }

    pub(super) async fn write_with_agents(&mut self, dir: &Path) -> Result<()> {
        self.start("RDR11");
        let sandbox = sandbox().ok_or("There is no sandbox")?;
        let pi = Pi { bin: sandbox.join("bin"), folder: sandbox.join("pi") };
        let atlas = self.atlas(dir, "crew", Remote::Plain).await?;
        let before = kept(&atlas)?;
        let left = folders();
        self.choose(&local(FEATURE), "branch.read")?;
        self.seen("the branch for agents").await?;
        self.unrehearsed()?;
        self.pi_is_not_there_yet(&pi).await?;
        self.agents_write_a_branch(&atlas, &pi).await?;
        self.agents_can_be_stopped(&pi, left).await?;
        self.agents_are_refused(&pi).await?;
        self.agents_take_what_no_request_holds(&atlas, &pi).await?;
        self.no_folders_left(left).await?;
        same("The repository after the agents", &kept(&atlas)?, &before)?;
        fs::remove_file(pi.bin.join("pi"))?;
        self.pass();
        Ok(())
    }

    async fn pi_is_not_there_yet(&mut self, pi: &Pi) -> Result<()> {
        self.ask(Step::Open)?;
        self.previewed("the preview without Pi").await?;
        same("The way chosen without Pi", &self.agents()?.0, &Way::Request)?;
        self.ask(Step::By(Way::Agents))?;
        self.previewed("agents without Pi").await?;
        let (way, account, ready, standing) = self.agents()?;
        same("Agents without Pi", &(way, account, ready), &(Way::Agents, None, false))?;
        same("What is said without Pi", &standing.as_str(), &"Pi is not ready yet. Get it ready, or have it written with one request.")?;
        let lacking = self.tab.read_with(self.cx, |tab, _| tab.ui.reader.preview().map(|preview| preview.lacking().to_owned()))?.unwrap_or_default();
        same("How to get Pi", &lacking.contains("Install it from pi.dev"), &true)?;
        self.ask(Step::Generate)?;
        self.previewed("nothing started without Pi").await?;
        pi_mock::install(&pi.bin, &pi.folder)?;
        pi.put("signed-out", Some(""))?;
        self.ask(Step::FindModels)?;
        self.previewed("Pi without a sign-in").await?;
        let lacking = self.tab.read_with(self.cx, |tab, _| tab.ui.reader.preview().map(|preview| preview.lacking().to_owned()))?.unwrap_or_default();
        same("What Pi lacks", &lacking.contains("sign in with /login"), &true)?;
        pi.put("signed-out", None)?;
        self.ask(Step::FindModels)?;
        self.previewed("Pi with a sign-in").await?;
        let (_, account, ready, standing) = self.agents()?;
        same("Pi once it is ready", &(account.as_deref(), ready), &(Some("OpenAI, through Pi 1.5.2 on this Mac"), true))?;
        same("What it would start", &standing.starts_with("Generate walkthrough starts agents on OpenAI, through Pi 1.5.2 on this Mac, for Sheet Large, for at most 4"), &true)?;
        same("The way remembered", &self.cx.update(|cx| crate::settings::settings(cx).walkthrough_way), &Some(Way::Agents))?;
        self.ask(Step::Exact(true))?;
        let exact = self.tab.read_with(self.cx, |tab, _| tab.ui.reader.preview().is_some_and(|preview| preview.exact().is_some()))?;
        same("An exact text for agents", &exact, &false)?;
        same("What agents were asked before the click", &pi.asked("writer").len(), &0)
    }

    async fn agents_write_a_branch(&mut self, atlas: &Atlas, pi: &Pi) -> Result<()> {
        self.ask(Step::Write(Format::Html))?;
        pi.put("hold", Some("reviewer"))?;
        self.ask(Step::Generate)?;
        self.ask(Step::Generate)?;
        self.until("the agents at work", |tab| tab.ui.reader.sending() == Some(Sending::Going)).await?;
        for _ in 0..1_000 {
            if !pi.asked("reviewer").is_empty() {
                break;
            }
            self.cx.background_executor().timer(Duration::from_millis(10)).await;
        }
        let steps = self.steps_told()?;
        same("The steps told", &(steps.len(), steps[0].as_str()), &(3, "Read the change and write the article"))?;
        let standing = self.agents()?.3;
        if !standing.starts_with("Another agent is checking the article… Used so far: 2,480 tokens in 2 requests, of at most 4") {
            return Err(format!("The wait is told as {standing:?}").into());
        }
        self.ask(Step::Leave)?;
        self.seen("the branch while agents work").await?;
        self.ask(Step::Open)?;
        same("The way while agents work", &(self.agents()?.0, self.tab.read_with(self.cx, |tab, _| tab.ui.reader.sending())?), &(Way::Agents, Some(Sending::Going)))?;
        self.ask(Step::By(Way::Request))?;
        same("Another way while agents work", &self.agents()?.0, &Way::Agents)?;
        pi.put("hold", None)?;
        self.until("the article by agents", |tab| tab.ui.reader.telling() && !tab.ui.reader.proposing()).await?;
        self.landed("the article by agents").await?;
        self.says("Its name says where it lies, row before column.")?;
        let record = self.tab.read_with(self.cx, |tab, _| tab.ui.reader.record())?;
        let files = atlas.git(&["diff", "--name-only", "main...feature/contours"])?.lines().count();
        same("What was read", &record[0], &format!("3 messages and {files} files read."))?;
        same("What was checked", &record[1].as_str(), &"A second agent checked the article against the code and raised 1 point. The writer then went over the article again.")?;
        same("What was used", &record[2].starts_with("7,440 tokens, 240 of them written, in 6 requests"), &true)?;
        let writer = pi.asked("writer");
        same("The turns of the writer", &writer.iter().map(|asked| asked["turn"].as_u64()).collect::<Vec<_>>(), &vec![Some(0), Some(1)])?;
        let prompt = writer[0]["prompt"].as_str().unwrap_or_default();
        let root = atlas.root.to_string_lossy().into_owned();
        for (word, there) in [("src/contours.rs", true), ("LABEL_EVERY", true), (root.as_str(), false), ("Cedar Contributor", false), ("not committed", false)] {
            same(&format!("Whether {word} is told"), &prompt.contains(word), &there)?;
        }
        same("Who was asked", &(pi.asked("reader").len(), pi.asked("reviewer").len()), &(0, 1))
    }

    async fn agents_can_be_stopped(&mut self, pi: &Pi, left: usize) -> Result<()> {
        self.ask(Step::Open)?;
        self.previewed("the preview after agents").await?;
        same("What is said of the same run", &self.agents_failed()?.0.is_some_and(|told| told.starts_with("This was already sent to OpenAI")), &true)?;
        pi.put("hold", Some("writer"))?;
        let before = pi.asked("writer").len();
        self.ask(Step::Generate)?;
        self.until("agents to stop", |tab| tab.ui.reader.sending() == Some(Sending::Going)).await?;
        for _ in 0..1_000 {
            if pi.asked("writer").len() > before {
                break;
            }
            self.cx.background_executor().timer(Duration::from_millis(10)).await;
        }
        same("The folders of a run", &(folders() > left), &true)?;
        self.ask(Step::Cancel)?;
        self.previewed("the preview after stopping agents").await?;
        let told = self.agents_failed()?.0.unwrap_or_default();
        same("What is said of a run that was stopped", &told.as_str(), &"You cancelled the walkthrough. OpenAI may still count what it had written toward your usage.")?;
        self.no_folders_left(left).await?;
        pi.put("hold", None)?;
        same("Whether agents can start again", &self.agents()?.2, &true)
    }

    async fn agents_are_refused(&mut self, pi: &Pi) -> Result<()> {
        pi.put("fail", Some("You have hit your ChatGPT usage limit."))?;
        self.ask(Step::Generate)?;
        self.until("agents that are refused", |tab| tab.ui.reader.sending() == Some(Sending::Failed)).await?;
        self.previewed("the preview after a refusal").await?;
        let failed = self.agents_failed()?;
        same("What is said of a refusal", &(failed.0.as_deref(), failed.1), &(Some("Pi's request to OpenAI failed: You have hit your ChatGPT usage limit."), Some(Help::Usage)))?;
        pi.put("fail", None)?;
        self.read_closed().await
    }

    async fn agents_take_what_no_request_holds(&mut self, atlas: &Atlas, pi: &Pi) -> Result<()> {
        let count = LIMITS.files + 10;
        let sheet = |at: usize| (0..12).map(|row| format!("Sheet {at}, row {row}, height {}, drawn by hand and checked against the coast\n", at * 7919 % 9_973 + row)).collect::<String>();
        let mut files: Vec<Edit> = (1..=count).map(|at| Edit::write(format!("sheets/{at}.txt"), sheet(at))).collect();
        files.push(Edit::write(".env", HELD));
        let sheets = atlas.commit(83, &[&atlas.guide], &files, "Add every sheet")?;
        self.read_action(Read::Open(Scope::Commit(sheets.clone())))?;
        self.seen("a commit for many agents").await?;
        self.ask(Step::Open)?;
        self.previewed("a commit no request holds").await?;
        let (way, _, ready, _) = self.agents()?;
        let plan = self.tab.read_with(self.cx, |tab, _| tab.ui.reader.preview().and_then(|preview| preview.plan()))?.ok_or("There is no plan")?;
        same("A commit no request holds", &(way, ready, plan.readers >= 2), &(Way::Agents, true, true))?;
        let listed = self.tab.read_with(self.cx, |tab, _| tab.ui.reader.preview().and_then(|preview| preview.seen()))?.map(|(_, rows)| rows);
        same("The rows listed for agents", &listed, &Some(2))?;
        let env = Key::File { at: Some(sheets), path: ".env".into() };
        let held = self.tab.read_with(self.cx, |tab, _| tab.ui.reader.preview().is_some_and(|preview| preview.includes(&env)))?;
        same("Whether a marked file is held back", &held, &false)?;
        self.ask(Step::Models(true))?;
        let offered = self.tab.read_with(self.cx, |tab, _| tab.ui.reader.preview().map(|preview| preview.offer().models.clone()))?.unwrap_or_default();
        let small = offered.iter().find(|model| model.name == "Sheet Small").cloned().ok_or("The other model is not offered")?;
        self.ask(Step::Model(small))?;
        self.previewed("another model for agents").await?;
        same("The model remembered", &self.cx.update(|cx| crate::settings::settings(cx).walkthrough_model.clone()).as_deref(), &Some("openai/sheet-small"))?;
        self.ask(Step::Generate)?;
        self.until("the article by many agents", |tab| tab.ui.reader.telling() && !tab.ui.reader.proposing()).await?;
        self.landed("the article by many agents").await?;
        let record = self.tab.read_with(self.cx, |tab, _| tab.ui.reader.record())?;
        let read = format!("{} agents shared out the reading. 1 message and {count} of {} files read.", plan.readers, count + 1);
        same("What many agents read", &record[..2].to_vec(), &vec![read, "Held back, because it may hold a secret: .env".to_owned()])?;
        let readers = pi.asked("reader");
        same("The readers asked", &readers.len(), &plan.readers)?;
        let all: String = readers.iter().chain(&pi.asked("writer")).filter_map(|asked| asked["prompt"].as_str()).collect();
        same("Whether the held file was told", &(all.contains(HELD.trim_end()), all.matches("\nfile sheets/").count()), &(false, count))?;
        same("The model that read", &readers.iter().all(|asked| asked["model"] == "openai/sheet-small"), &true)?;

        self.ask(Step::Open)?;
        self.previewed("the preview after many agents").await?;
        self.ask(Step::By(Way::Request))?;
        self.previewed("one request for too many files").await?;
        let refused = self.tab.read_with(self.cx, |tab, _| tab.ui.reader.preview()?.refused().cloned())?;
        same("What one request cannot hold", &refused, &Some(Refused::Files(count + 1)))?;
        self.read_closed().await
    }
}
