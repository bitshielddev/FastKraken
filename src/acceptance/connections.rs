use super::{
    openai_mock::{Bearer, Consent, Fake, LENA, OMAR, Script, Seen, Spoil, browse},
    reader::{kept, local, same},
    *,
};
use crate::{
    askpass::Credential,
    credentials::Saved,
    handoff,
    openai::{self, Choice, Health, Kind, Page, Who},
    preferences, prompt,
    reader::{
        Format, Help, Means, Sending, Step,
        atlas::{Atlas, FEATURE, Remote},
    },
    tabs,
};

const WORK_KEY: &str = "sk-proj-orchard-0123456789ABCDEFG4c7e";
const NEW_KEY: &str = "sk-proj-orchard-9876543210ZYXWVUT9f1a";
const ASKED: [&str; 6] =
    ["/api/accounts/authorize", "/api/accounts/oauth/token", "/api/accounts/oauth/revoke", "/.well-known/jwks.json", "/.well-known/openid-configuration", "/v1/models"];
const TOLD: [&str; 18] = [
    "agent_name_hint",
    "client_id",
    "code",
    "code_challenge",
    "code_challenge_method",
    "code_verifier",
    "ext_agent_host_id",
    "grant_type",
    "login_hint",
    "nonce",
    "prompt",
    "redirect_uri",
    "refresh_token",
    "resource",
    "response_type",
    "scope",
    "state",
    "token",
];

fn barred() -> serde_json::Value {
    json!({"error": {"code": "subscription_sharing_user_not_eligible", "message": "Not eligible"}})
}

fn limited_by(code: &str) -> Script {
    Script::refused(429, &json!({"error": {"code": code, "message": "The limit was reached"}}))
}

fn act(action: openai::Action) -> Action {
    Action::OpenAi(action)
}

fn nothing_of_the_repository(seen: &[Seen]) -> Result<()> {
    for seen in seen {
        let posted = seen.path.ends_with("/token") || seen.path.ends_with("/revoke");
        if !ASKED.contains(&seen.path.as_str()) || (seen.method == "POST") != posted {
            return Err(format!("OpenAI was asked for {} {}", seen.method, seen.path).into());
        }
        if seen.path.ends_with("/authorize") && seen.status != 302 {
            return Err(format!("The sign-in page answered {} to {:?}", seen.status, seen.fields.keys()).into());
        }
        if let Some(name) = seen.fields.keys().find(|name| !TOLD.contains(&name.as_str()) && *name != "token_type_hint") {
            return Err(format!("{} was told {name}", seen.path).into());
        }
    }
    Ok(())
}

fn files(dir: &Path, found: &mut Vec<PathBuf>) -> Result<()> {
    for entry in fs::read_dir(dir)? {
        let path = entry?.path();
        if path.is_dir() {
            files(&path, found)?;
        } else if path.is_file() {
            found.push(path);
        }
    }
    Ok(())
}

fn contents(dir: &Path) -> Result<Vec<(PathBuf, Vec<u8>)>> {
    for _ in 0..50 {
        let mut found = Vec::new();
        files(dir, &mut found)?;
        let read: std::io::Result<Vec<_>> = found.into_iter().map(|path| fs::read(&path).map(|bytes| (path, bytes))).collect();
        match read {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            read => return Ok(read?),
        }
    }
    Err("The state folder never stood still long enough to be read".into())
}

impl Replay<'_> {
    fn page(&mut self) -> Result<Page> {
        Ok(self.tab.read_with(self.cx, |tab, _| tab.ui.openai.page().clone())?)
    }

    pub(super) fn failure(&mut self) -> Result<(Kind, String, Who)> {
        match self.page()? {
            Page::Failed(trouble, again) => Ok((trouble.kind, trouble.text(), again)),
            page => Err(format!("Expected a failure, got {page:?}").into()),
        }
    }

    fn payer(&mut self) -> Result<Option<(String, Means)>> {
        Ok(self.tab.read_with(self.cx, |tab, _| tab.ui.reader.preview()?.account().map(|account| (account.name.clone(), account.means)))?)
    }

    fn lacking(&mut self) -> Result<String> {
        Ok(self.tab.read_with(self.cx, |tab, _| tab.ui.reader.preview().map(|preview| preview.lacking().to_owned()).unwrap_or_default())?)
    }

    fn can_generate(&mut self) -> Result<bool> {
        Ok(self.tab.read_with(self.cx, |tab, _| tab.ui.reader.preview().is_some_and(|preview| preview.ready()))?)
    }

    fn notices_told(&mut self) -> Result<String> {
        Ok(self.tab.read_with(self.cx, |tab, _| tab.ui.notices.text())?)
    }

    async fn offered_for_real(&mut self) -> Result<()> {
        self.choose(&local(FEATURE), "branch.read")?;
        self.seen("the branch to write about").await?;
        self.unrehearsed()?;
        self.ask(Step::Open)?;
        self.previewed("the preview of what would be sent").await
    }

    async fn page_opened(&mut self, what: &str) -> Result<String> {
        self.until(what, |tab| matches!(tab.ui.openai.page(), Page::Waiting(url) if !url.is_empty())).await?;
        let Page::Waiting(url) = self.page()? else { return Err("The sign-in stopped waiting".into()) };
        same("The page opened in the browser", &handoff::opened().last(), &Some(&url))?;
        Ok(url)
    }

    pub(super) async fn signing_in(&mut self, who: Who, what: &str) -> Result<()> {
        self.action(act(openai::Action::SignIn(who)))?;
        let url = self.page_opened(what).await?;
        browse(&url)?;
        self.until(what, |tab| !matches!(tab.ui.openai.page(), Page::Waiting(_) | Page::Finishing)).await
    }

    fn all_connections(&mut self) -> Result<Vec<openai::Connection>> {
        Ok(self.cx.update(|cx| openai::office(cx).connections()))
    }

    fn told_in_the_form(&mut self) -> Result<String> {
        Ok(self.tab.read_with(self.cx, |tab, _| tab.ui.openai.told().unwrap_or_default().to_owned())?)
    }

    fn relaunched(&mut self) -> Result<()> {
        Ok(self.cx.update(openai::start_again))
    }

    async fn generated(&mut self, what: &str) -> Result<String> {
        self.ask(Step::Generate)?;
        self.until(what, |tab| tab.ui.reader.preview().is_some_and(|preview| preview.sending() == Sending::Failed)).await?;
        let told = self.tab.read_with(self.cx, |tab, _| tab.ui.reader.preview().and_then(|preview| preview.told().map(str::to_owned)))?;
        let told = told.ok_or("A failure that says nothing")?;
        if told.contains("Nothing was sent.") { Ok(told) } else { Err(format!("{what} said {told:?}").into()) }
    }

    pub(super) async fn agreed(&mut self, action: openai::Action, what: &str) -> Result<()> {
        self.action(act(action))?;
        self.until("the question before it", |tab| tab.ui.prompt.open()).await?;
        self.action(Action::Prompt(prompt::Action::Confirm))?;
        self.until(what, |tab| !tab.ui.prompt.open() && !tab.ui.openai.busy()).await
    }

    fn no_secret_is_left_lying_about(&mut self, secrets: &[String]) -> Result<()> {
        let found = contents(&storage::directory()?)?;
        let notices = self.notices_told()?;
        let commands: String = crate::activity::entries().iter().map(|entry| format!("{}\n{}\n", entry.command_line(), entry.output())).collect();
        for secret in secrets {
            for (path, bytes) in &found {
                if bytes.windows(secret.len()).any(|part| part == secret.as_bytes()) {
                    return Err(format!("{} holds a secret", path.display()).into());
                }
            }
            if notices.contains(secret) || commands.contains(secret) {
                return Err("A notice or the activity list holds a secret".into());
            }
        }
        Ok(())
    }

    pub(super) async fn connect_openai(&mut self, dir: &Path) -> Result<()> {
        self.start("RDR08");
        let fake = Fake::start()?;
        openai::serve_replay_from(&fake.base())?;
        self.relaunched()?;
        let atlas = self.atlas(dir, "plan", Remote::Plain).await?;
        let before = kept(&atlas)?;
        self.offered_for_real().await?;
        self.nothing_comes_of_a_bad_sign_in(&fake).await?;
        let id = self.plan_allowed_at_last(&fake).await?;
        self.the_session_lasts(&fake, &id).await?;
        self.the_session_ends(&fake, &id).await?;
        let seen = fake.seen();
        nothing_of_the_repository(&seen)?;
        let generations = fake.generations();
        same("The API keys used along the way", &(seen.iter().any(|seen| seen.bearer == Bearer::Key), generations.iter().any(|made| made.bearer == Bearer::Key)), &(false, false))?;
        self.no_secret_is_left_lying_about(&fake.secrets())?;
        same("The repository after connecting", &kept(&atlas)?, &before)?;
        self.pass();
        self.keep_repositories_apart(dir, &atlas, &fake).await?;
        self.write_walkthroughs(dir, &fake).await?;
        self.keep_walkthroughs(dir, &fake).await
    }

    async fn nothing_comes_of_a_bad_sign_in(&mut self, fake: &Fake) -> Result<()> {
        same("What a fresh preview can do", &(self.payer()?, self.can_generate()?, fake.seen().len()), &(None, false, 0))?;
        self.ask(Step::Generate)?;
        self.previewed("nothing without a connection").await?;
        self.action(act(openai::Action::Connect))?;
        same("The form", &self.page()?, &Page::Choose)?;
        self.key("escape")?;
        same("The form after Escape", &self.page()?, &Page::Closed)?;
        self.previewed("the preview behind the form").await?;
        self.action(act(openai::Action::Connect))?;

        fake.set(|stage| stage.consent = Consent::Refused);
        self.signing_in(Who::New { client: None }, "the sign-in turned down").await?;
        let (kind, told, _) = self.failure()?;
        if kind != Kind::Declined || !told.contains("access_denied") {
            return Err(format!("A sign-in turned down says {told:?}").into());
        }
        same("The codes exchanged after a refusal", &fake.asked("/token"), &0)?;

        fake.set(|stage| stage.consent = Consent::Given);
        self.action(act(openai::Action::SignIn(Who::New { client: None })))?;
        let url = self.page_opened("the sign-in to cancel").await?;
        let saved = self.cx.update(|cx| cx.read_from_clipboard());
        self.action(act(openai::Action::CopyPage))?;
        let copied = self.cx.update(|cx| cx.read_from_clipboard().and_then(|item| item.text()));
        self.cx.update(|cx| cx.write_to_clipboard(saved.unwrap_or_else(|| gpui::ClipboardItem::new_string(String::new()))));
        same("The address copied for another browser", &copied.as_deref(), &Some(url.as_str()))?;
        self.key("escape")?;
        same("The form after cancelling", &self.page()?, &Page::Choose)?;
        for _ in 0..200 {
            if browse(&url).is_err() {
                break;
            }
            self.cx.background_executor().timer(Duration::from_millis(10)).await;
        }
        same("The way back after cancelling", &browse(&url).is_err(), &true)?;

        for spoil in Spoil::FIRST {
            fake.set(|stage| stage.spoil = Some(spoil));
            self.signing_in(Who::New { client: None }, "the sign-in that was tampered with").await?;
            let kind = self.failure()?.0;
            same(&format!("Whether {spoil:?} is refused"), &matches!(kind, Kind::Unsafe | Kind::Refused), &true)?;
        }
        fake.set(|stage| stage.spoil = None);
        self.until("the preview behind the failures", |tab| tab.ui.reader.proposing()).await?;
        let after = (self.all_connections()?.len(), self.payer()?, self.can_generate()?, fake.asked("/v1/models"), fake.set(|stage| stage.live()));
        same("What the failures left", &after, &(0, None, false, 0, 0))
    }

    async fn plan_allowed_at_last(&mut self, fake: &Fake) -> Result<String> {
        fake.set(|stage| (stage.consent, stage.lasts) = (Consent::WithoutPlan, 60));
        self.signing_in(Who::New { client: None }, "the sign-in without the plan").await?;
        let (kind, _, again) = self.failure()?;
        same("A sign-in without the plan", &(kind, self.can_generate()?, fake.asked("/v1/models")), &(Kind::NoPlan, false, 0))?;
        fake.set(|stage| stage.consent = Consent::Given);
        self.signing_in(again, "the plan allowed").await?;
        same("The first welcome", &self.page()?, &Page::Welcome)?;
        self.action(act(openai::Action::Close))?;
        self.previewed("the preview after connecting").await?;
        let lena = Some((LENA.email.to_owned(), Means::Plan));
        same("Who pays after connecting", &(self.payer()?, self.can_generate()?), &(lena.clone(), true))?;
        let sending = self.tab.read_with(self.cx, |tab, _| tab.ui.reader.sending())?;
        same("What connecting sent", &sending, &Some(Sending::Waiting))?;
        let id = self.all_connections()?.first().map(|connection| connection.id.clone()).ok_or("No connection was saved")?;

        fake.set(|stage| stage.person = OMAR);
        self.action(act(openai::Action::Connect))?;
        fake.set(|stage| stage.spoil = Some(Spoil::OtherClient));
        self.signing_in(Who::Saved { id: id.clone(), consent: false }, "an answer for another registration").await?;
        same("An answer for another registration", &self.failure()?.0, &Kind::Unsafe)?;
        fake.set(|stage| stage.spoil = None);
        self.signing_in(Who::Saved { id: id.clone(), consent: false }, "the wrong account").await?;
        same("Signing in as someone else", &(self.failure()?.0, self.payer()?, self.all_connections()?.len()), &(Kind::Mismatch, lena.clone(), 1))?;
        fake.set(|stage| stage.person = LENA);
        self.action(act(openai::Action::Close))?;

        self.relaunched()?;
        self.previewed("the preview after a relaunch").await?;
        same("Who pays after a relaunch", &(self.payer()?, self.can_generate()?), &(lena, true))?;
        Ok(id)
    }

    async fn the_session_lasts(&mut self, fake: &Fake, id: &str) -> Result<()> {
        let (renewals, sessions) = (fake.asked("/token"), fake.set(|stage| stage.live()));
        fake.set(|stage| stage.renewal = Some((503, json!({"error": "server_error"}))));
        let told = self.generated("generating while OpenAI is down").await?;
        if !told.contains("503") || self.payer()?.is_none() {
            return Err(format!("An outage says {told:?}").into());
        }
        fake.set(|stage| stage.renewal = None);
        self.written(fake, "an article paid by a renewed session").await?;
        same("The renewals", &(fake.asked("/token") - renewals, fake.set(|stage| stage.live())), &(2, sessions))?;
        self.refused_by_openai(fake, limited_by("subscription_sharing_usage_limit_exceeded"), "usage limit was reached", Some(Help::Usage)).await?;
        same("Who pays after a renewal", &self.payer()?.is_some(), &true)?;

        let limited = json!({"error": {"code": "subscription_sharing_usage_limit_exceeded", "message": "The limit was reached"}});
        fake.set(|stage| stage.models = Some((429, limited)));
        self.action(act(openai::Action::Check(id.to_owned())))?;
        self.until("the limit told", |tab| !tab.ui.openai.busy() && tab.ui.notices.text().contains("usage limit")).await?;
        let offered = self.tab.read_with(self.cx, |tab, _| tab.ui.notices.newest().map(|notice| notice.actions.iter().map(|(label, _)| label.to_string()).collect::<Vec<_>>()))?;
        same("What a limit offers", &offered, &Some(vec!["Manage usage".to_owned()]))?;
        self.action(act(openai::Action::Usage))?;
        same("Where usage is managed", &handoff::opened().last().map(String::as_str), &Some("https://chatgpt.com/settings/usage"))?;
        same("Who pays at the limit", &self.payer()?.is_some(), &true)?;
        let pages = fake.asked("/authorize");
        self.refused_by_openai(fake, Script::refused(403, &barred()), "cannot use its plan in other apps", Some(Help::Connection)).await?;
        fake.set(|stage| stage.models = Some((403, barred())));
        self.action(act(openai::Action::Check(id.to_owned())))?;
        self.until("the plan that cannot be shared", |tab| tab.ui.reader.preview().is_some_and(|preview| preview.account().is_none())).await?;
        fake.set(|stage| stage.models = None);
        self.action(act(openai::Action::Check(id.to_owned())))?;
        self.until("the plan that can be shared again", |tab| tab.ui.reader.preview().is_some_and(|preview| preview.account().is_some())).await?;
        same("The sign-ins asked for meanwhile", &fake.asked("/authorize"), &pages)
    }

    async fn the_session_ends(&mut self, fake: &Fake, id: &str) -> Result<()> {
        let whole = (None, false);
        let count = fake.generations().len();
        fake.set(|stage| stage.end_access());
        let renewed = self.written(fake, "an article after the access token was refused").await;
        same("The article after a refused access token", &renewed.err().map(|error| error.to_string()), &None)?;
        same("The bearers shown for it", &fake.generations()[count..].iter().map(|made| made.bearer).collect::<Vec<_>>(), &vec![Bearer::Plan])?;
        fake.set(|stage| stage.end_sessions());
        self.ask(Step::Open)?;
        self.previewed("the preview before access is taken away").await?;
        let told = self.generated("generating after access was taken away").await?;
        if !told.contains("refresh_token_reused") || !told.contains("Sign in again") {
            return Err(format!("Access taken away says {told:?}").into());
        }
        self.until("the preview without a payer", |tab| tab.ui.reader.preview().is_some_and(|preview| preview.account().is_none())).await?;
        same("What an ended session can do", &(self.payer()?, self.can_generate()?), &whole)?;

        fake.set(|stage| stage.lasts = 3600);
        self.action(act(openai::Action::Connect))?;
        self.signing_in(Who::Saved { id: id.to_owned(), consent: false }, "signing in once more").await?;
        same("The form after a later sign-in", &self.page()?, &Page::Closed)?;
        same("Who pays after signing in again", &(self.payer()?.is_some(), self.can_generate()?, fake.set(|stage| stage.live())), &(true, true, 1))?;

        fake.set(|stage| stage.revocation = Some(500));
        self.agreed(openai::Action::Disconnect(id.to_owned()), "the sign-out nobody confirmed").await?;
        let told = self.notices_told()?;
        if !told.contains("OpenAI did not confirm it") {
            return Err(format!("An unconfirmed sign-out says {told:?}").into());
        }
        same("What a signed-out connection can do", &(self.payer()?, self.can_generate()?), &whole)?;
        if !self.lacking()?.contains("is signed out") {
            return Err(format!("A signed-out connection says {:?}", self.lacking()?).into());
        }
        fake.set(|stage| stage.revocation = None);
        fake.set(|stage| stage.end_sessions());
        self.action(act(openai::Action::Connect))?;
        fake.set(|stage| stage.models = Some((429, json!({"error": {"code": "subscription_sharing_usage_limit_exceeded", "message": "The limit was reached"}}))));
        self.signing_in(Who::Saved { id: id.to_owned(), consent: false }, "signing in a last time").await?;
        fake.set(|stage| stage.models = None);
        match self.page()? {
            Page::Unchecked(trouble, account) if trouble.kind == Kind::Limit && account == LENA.email => {}
            page => return Err(format!("A limit met while signing in leaves {page:?}").into()),
        }
        same("Who pays after a sign-in that met a limit", &self.payer()?.is_some(), &true)?;
        self.action(act(openai::Action::Close))?;
        self.agreed(openai::Action::Disconnect(id.to_owned()), "the sign-out").await?;
        self.relaunched()?;
        self.previewed("the preview after signing out").await?;
        let health = self.all_connections()?.first().map(|connection| connection.health);
        same("What is left after signing out", &(self.payer()?, self.can_generate()?, fake.set(|stage| stage.live()), health), &(None, false, 0, Some(Health::SignedOut)))
    }

    fn keychain(&self, change: impl FnOnce(&mut std::collections::BTreeMap<String, Vec<u8>>)) -> Result<std::collections::BTreeMap<String, Vec<u8>>> {
        let dir = sandbox().ok_or("No sandbox")?;
        let mut held = storage::load(&dir, "keychain.json", "test keychain")?;
        change(&mut held);
        storage::write(&dir, "keychain.json", "test keychain", &held)?;
        Ok(held)
    }

    async fn type_key(&mut self, name: &str, key: &'static str) -> Result<()> {
        let name = name.to_owned();
        self.tab.update(self.cx, move |tab, window, cx| {
            if !name.is_empty() {
                tab.ui.openai.name.update(cx, |field, cx| field.set_text(&name, cx));
            }
            tab.ui.openai.key.update(cx, |field, cx| field.replace_text_in_range(None, key, window, cx));
        })?;
        self.key("enter")?;
        self.until("the key checked", |tab| !matches!(tab.ui.openai.page(), Page::Key { saving: true, .. })).await
    }

    fn far_connections_come_into_view(&mut self) -> Result<()> {
        self.tab.update(self.cx, |tab, _, cx| openai::pose(tab, "many", cx))?;
        let mut reached = Vec::new();
        for _ in 0..8 {
            self.key("tab")?;
            self.cx.update_window(self.tab.into(), |_, window, cx| {
                window.draw(cx).clear(cx);
                window.draw(cx).clear(cx);
            })?;
            reached.extend(self.tab.read_with(self.cx, |tab, _| tab.ui.openai.reached())?);
        }
        same("The connections reached with Tab, and whether each can be seen", &reached, &(1..9).map(|at| (at, true)).collect::<Vec<_>>())?;
        self.action(act(openai::Action::Close))?;
        self.relaunched()
    }

    async fn front(&mut self, index: usize, root: &Path) -> Result<()> {
        self.action(Action::Tabs(tabs::Action::Show(index)))?;
        let root = root.to_owned();
        self.until("the other tab in front", move |tab| tab.repo.as_ref().is_some_and(|repo| repo.root == root) && tab.ui.reader.proposing()).await
    }

    async fn keep_repositories_apart(&mut self, dir: &Path, home_atlas: &Atlas, fake: &Fake) -> Result<()> {
        self.start("RDR09");
        let personal = self.all_connections()?.first().map(|connection| connection.id.clone()).ok_or("The plan is gone")?;
        self.action(act(openai::Action::Connect))?;
        self.signing_in(Who::Saved { id: personal.clone(), consent: false }, "the personal account").await?;
        let lena = Some((LENA.email.to_owned(), Means::Plan));
        same("Who pays for the personal repository", &self.payer()?, &lena)?;
        let home = self.tab.read_with(self.cx, |tab, _| tab.repo.as_ref().map(|repo| repo.root.clone()))?.ok_or("No repository is open")?;
        let git = Credential { protocol: "https".into(), host: "git.example.invalid".into(), username: "lena".into(), password: "orchard-gate".into() };
        Saved::current()?.put(&git)?;
        let others = |held: &std::collections::BTreeMap<String, Vec<u8>>| held.iter().filter(|(name, _)| !name.contains("openai")).map(|(name, bytes)| (name.clone(), bytes.clone())).collect::<Vec<_>>();
        let git_before = others(&self.keychain(|_| {})?);
        same("The Git passwords in the keychain", &git_before.is_empty(), &false)?;

        let first = self.tab.tabs(self.cx)?.1;
        let orchard = Self::sheet(dir, "orchard", Remote::Plain)?;
        let (path, root) = (orchard.root.clone(), orchard.root.clone());
        self.cx.update(move |cx| tabs::open_elsewhere(path, |_, _| {}, cx));
        self.until("the work repository in front", move |tab| tab.repo.as_ref().is_some_and(|repo| repo.root == root) && tab.ui.refs.oid_of(&local("main")).is_some()).await?;
        self.offered_for_real().await?;
        let second = self.tab.tabs(self.cx)?.1;
        same("Who pays for a repository nobody asked about", &(self.payer()?, self.can_generate()?), &(None, false))?;
        if !self.lacking()?.contains("No connection is chosen") {
            return Err(format!("An unasked repository says {:?}", self.lacking()?).into());
        }
        let quiet = fake.seen().len();

        self.action(act(openai::Action::Connect))?;
        self.action(act(openai::Action::SetUpKey(None)))?;
        self.type_key("Work", WORK_KEY).await?;
        match self.page()? {
            Page::Key { told: Some(trouble), .. } if trouble.kind == Kind::KeyRefused && !trouble.text().contains(WORK_KEY) => {}
            page => return Err(format!("A key OpenAI refuses leaves {page:?}").into()),
        }
        same("The connections after a refused key", &self.all_connections()?.len(), &1)?;
        fake.set(|stage| stage.keys.insert(WORK_KEY.to_owned()));
        self.key("enter")?;
        self.until("the key saved", |tab| !tab.ui.openai.open()).await?;
        self.previewed("the preview for the work key").await?;
        let work = Some(("Work, ending 4c7e".to_owned(), Means::Key));
        same("Who pays for the work repository", &(self.payer()?, self.can_generate()?), &(work.clone(), true))?;
        let typed = self.tab.read_with(self.cx, |tab, cx| tab.ui.openai.key.read(cx).text().to_owned())?;
        same("The key left in its field", &typed.as_str(), &"")?;
        self.ask(Step::Write(Format::Html))?;
        let made = self.written(fake, "an article paid by the work key").await?;
        same("The work article", &(made.bearer, made.body["model"].as_str(), made.body["max_output_tokens"].is_u64()), &(Bearer::Key, Some("gpt-api"), true))?;
        let by_key = self.written_there()?;
        self.cites_lead_somewhere(&orchard).await?;
        let seen = fake.seen().len();
        for (code, words, help) in [("credit_balance_exhausted", "no credit left", Help::Billing), ("project_spend_limit_exceeded", "set for the project", Help::Limits)] {
            self.refused_by_openai(fake, limited_by(code), words, Some(help)).await?;
            same("Who pays after the key was refused", &(self.payer()?, self.can_generate()?), &(work.clone(), true))?;
        }
        self.action(act(openai::Action::Connect))?;
        self.signing_in(Who::Saved { id: personal.clone(), consent: false }, "another repository's account signed in from here").await?;
        same("The form after signing in for another repository", &(self.page()?, self.payer()?), &(Page::Choose, work.clone()))?;
        let told = self.told_in_the_form()?;
        if !told.contains("atlas still uses Work, ending 4c7e") {
            return Err(format!("Signing in for another repository says {told:?}").into());
        }
        self.action(act(openai::Action::Close))?;
        same("What was shown to OpenAI for the other account", &fake.seen()[seen..].iter().any(|seen| seen.bearer == Bearer::Key), &false)?;
        let bearers: Vec<Bearer> = fake.seen()[quiet..seen].iter().map(|seen| seen.bearer).collect();
        same("What was shown to OpenAI for the key", &bearers, &vec![Bearer::Key; 3])?;

        self.relaunched()?;
        self.front(first, &home).await?;
        same("Who pays after switching back", &self.payer()?, &lena)?;
        let made = self.written(fake, "an article paid by the plan").await?;
        same("The home article", &(made.bearer, made.body["model"].as_str(), made.body["max_output_tokens"].is_null()), &(Bearer::Plan, Some("gpt-plan"), true))?;
        same("The same article from either connection", &self.written_there()?, &by_key)?;
        self.cites_lead_somewhere(home_atlas).await?;
        self.ask(Step::Open)?;
        self.previewed("the preview at home again").await?;
        self.front(second, &orchard.root).await?;
        same("Who pays after switching again", &self.payer()?, &work)?;

        let key = self.all_connections()?.into_iter().find(|connection| connection.means == Means::Key).ok_or("The key is gone")?.id;
        self.keychain(|held| held.retain(|name, _| !name.ends_with(&key)))?;
        let quiet = fake.seen().len();
        let told = self.generated("generating without the key").await?;
        if !told.contains("no longer in") || !told.contains("does not switch") {
            return Err(format!("A missing key says {told:?}").into());
        }
        self.until("the preview without its key", |tab| tab.ui.reader.preview().is_some_and(|preview| preview.account().is_none())).await?;
        same("What a missing key leads to", &(self.can_generate()?, fake.seen().len()), &(false, quiet))?;

        self.action(act(openai::Action::Connect))?;
        self.action(act(openai::Action::SetUpKey(Some(key.clone()))))?;
        fake.set(|stage| stage.keys.insert(NEW_KEY.to_owned()));
        self.type_key("", NEW_KEY).await?;
        same("Who pays after replacing the key", &self.payer()?, &Some(("Work, ending 9f1a".to_owned(), Means::Key)))?;

        self.action(Action::Preferences(preferences::Action::Open(Some(preferences::Section::OpenAi))))?;
        self.until("the connections in Preferences", |tab| tab.ui.preferences.open() && tab.ui.preferences.section() == preferences::Section::OpenAi).await?;
        self.agreed(openai::Action::Remove(key.clone()), "the key removed").await?;
        self.action(Action::Preferences(preferences::Action::Close))?;
        self.previewed("the preview after removing the key").await?;
        same("Who pays after removing the key", &(self.payer()?, self.can_generate()?), &(None, false))?;
        if !self.lacking()?.contains("was removed") {
            return Err(format!("A removed connection says {:?}", self.lacking()?).into());
        }
        let held = self.keychain(|_| {})?;
        same("The key in the keychain", &held.keys().any(|name| name.ends_with(&key)), &false)?;

        self.front(first, &home).await?;
        same("Who pays for the repository that kept its connection", &(self.payer()?, self.can_generate()?), &(lena, true))?;
        self.action(act(openai::Action::Connect))?;
        self.action(act(openai::Action::Choose(None)))?;
        self.action(act(openai::Action::Close))?;
        self.previewed("the preview with no connection").await?;
        let directory = home.join(".git");
        let choice = self.cx.update(|cx| openai::office(cx).chosen(&directory));
        same("What no connection leads to", &(self.payer()?, choice), &(None, Choice::None))?;

        self.far_connections_come_into_view()?;
        same("The Git passwords afterwards", &others(&self.keychain(|_| {})?), &git_before)?;
        same("The saved Git sign-in", &Saved::current()?.find("https", "git.example.invalid", None)?, &Some(("lena".to_owned(), "orchard-gate".to_owned())))?;
        nothing_of_the_repository(&fake.seen())?;
        self.no_secret_is_left_lying_about(&fake.secrets())?;
        self.no_secret_is_left_lying_about(&[WORK_KEY.to_owned(), NEW_KEY.to_owned()])?;
        self.pass();
        Ok(())
    }
}
