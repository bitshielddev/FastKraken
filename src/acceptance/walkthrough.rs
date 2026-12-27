use super::{
    reader::{kept, lines, local, same},
    *,
};
use crate::{
    preferences::{Action as Preference, Section},
    reader::{
        Action as Read, Base, Format, Key, LIMITS, Limits, Means, Mistake, Origin, Refusal, Refused, Rehearsal, Request, Scope, Sending, Step, View,
        atlas::{Atlas, Edit, FEATURE, Remote, STAGED, UNSTAGED},
    },
    tabs,
};
use gpui::Focusable;
use std::sync::Arc;

const APART: &str = "the estuary sentinel of the other repository";
pub(super) const COMMAND: &str = "reader.walkthrough";

fn count(atlas: &Atlas, from: &str, to: &str, path: &str) -> Result<(usize, usize)> {
    let told = atlas.git(&["diff", "--numstat", from, to, "--", path])?;
    let mut numbers = told.split('\t').map(|number| number.parse().unwrap_or(0));
    Ok((numbers.next().unwrap_or(0), numbers.next().unwrap_or(0)))
}

fn section<'a>(input: &'a str, path: &str) -> Result<&'a str> {
    let from = input.find(&format!("\nfile {path}, ")).ok_or_else(|| format!("The request has no {path}"))?;
    let rest = &input[from + 1..];
    let end = ["\nfile ", "\nFILES OF COMMIT "].iter().filter_map(|next| rest.find(next)).min();
    Ok(&rest[..end.unwrap_or(rest.len())])
}

fn as_git_has_it(atlas: &Atlas, request: &Request, (from, to): (&str, &str), path: &str) -> Result<()> {
    let held = section(&request.input, path)?;
    let whole = |at: &str| -> Result<Vec<String>> { Ok(atlas.git(&["show", &format!("{at}:{path}")]).map(|text| text.lines().map(str::to_owned).collect()).unwrap_or_default()) };
    let (old, new) = (whole(from)?, whole(to)?);
    let (mut added, mut removed) = (0, 0);
    for line in held.lines() {
        let Some((head, text)) = line.split_once('|').filter(|(head, _)| head.starts_with([' ', '+', '-'])) else { continue };
        let number = |at: usize| head[1..].split(' ').nth(at).and_then(|number| number.parse::<usize>().ok()).unwrap_or(0).wrapping_sub(1);
        let (side, at) = match &head[..1] {
            "-" => (&old, number(0)),
            "+" => (&new, number(0)),
            _ => (&new, number(1)),
        };
        added += usize::from(head.starts_with('+'));
        removed += usize::from(head.starts_with('-'));
        same(&format!("Line {line:?} of {path}"), &side.get(at).map(String::as_str), &Some(text))?;
    }
    same(&format!("The lines of {path} sent"), &(added, removed), &count(atlas, from, to, path)?)
}

fn lacks(request: &Request, sentinels: &[&str]) -> Result<()> {
    for sentinel in sentinels {
        if request.input.contains(sentinel) || request.instruction.contains(sentinel) {
            return Err(format!("The request holds {sentinel:?}").into());
        }
    }
    Ok(())
}

impl Replay<'_> {
    pub(super) fn ask(&mut self, step: Step) -> Result<()> {
        self.read_action(Read::Propose(step))
    }

    pub(super) async fn previewed(&mut self, what: &str) -> Result<()> {
        for _ in 0..3 {
            self.until(what, |tab| tab.ui.reader.proposing() && tab.ui.reader.settled()).await?;
        }
        Ok(())
    }

    fn preview_said(&mut self) -> Result<Option<String>> {
        Ok(self.tab.read_with(self.cx, |tab, _| tab.ui.reader.preview()?.told().map(str::to_owned))?)
    }

    fn preview_ready(&mut self) -> Result<bool> {
        Ok(self.tab.read_with(self.cx, |tab, _| tab.ui.reader.preview().is_some_and(|preview| preview.ready()))?)
    }

    fn exact_text(&mut self) -> Result<Option<String>> {
        Ok(self.tab.read_with(self.cx, |tab, _| tab.ui.reader.preview()?.exact().map(str::to_owned))?)
    }

    fn includes(&mut self, key: &Key) -> Result<bool> {
        Ok(self.tab.read_with(self.cx, |tab, _| tab.ui.reader.preview().is_some_and(|preview| preview.includes(key)))?)
    }

    pub(super) fn rehearse(&mut self, courier: &Arc<Rehearsal>, limits: Limits) -> Result<()> {
        let courier = courier.clone();
        Ok(self.tab.update(self.cx, move |tab, _, _| tab.ui.reader.rehearse(courier, limits))?)
    }

    async fn sent_once_more(&mut self, courier: &Rehearsal, what: &str) -> Result<Request> {
        let before = courier.sent().len();
        self.ask(Step::Generate)?;
        self.ask(Step::Generate)?;
        self.until(what, |tab| tab.ui.reader.preview().is_some_and(|preview| preview.sending() == Sending::Sent)).await?;
        self.ask(Step::Generate)?;
        self.previewed(what).await?;
        same(&format!("The requests after {what}"), &courier.sent().len(), &(before + 1))?;
        courier.sent().pop().ok_or_else(|| "Nothing was sent".into())
    }

    async fn refused_to_send(&mut self, courier: &Rehearsal, what: &str, why: &str) -> Result<()> {
        let before = courier.sent().len();
        self.ask(Step::Generate)?;
        self.previewed(what).await?;
        same(&format!("The requests after {what}"), &courier.sent().len(), &before)?;
        match self.preview_said()? {
            Some(told) if told.contains(why) && told.contains("Nothing was sent") => Ok(()),
            told => Err(format!("{what} is explained by {told:?}").into()),
        }
    }

    pub(super) async fn ask_for_a_walkthrough(&mut self, dir: &Path) -> Result<()> {
        self.start("RDR07");
        let atlas = self.atlas(dir, "consent", Remote::Plain).await?;
        let second = Self::sheet(dir, "apart", Remote::Plain)?;
        let apart = second.commit(80, &[&second.guide], &[Edit::write("src/estuary.rs", format!("pub const SAID: &str = \"{APART}\";\n"))], APART)?;
        second.branch(FEATURE, &apart)?;
        self.offered_from_the_start().await?;
        let before = kept(&atlas)?;
        let (mark, pages) = (crate::activity::newest(), crate::handoff::opened().len());
        let courier = Arc::new(Rehearsal::new(None));
        self.look_without_sending(&atlas, &courier).await?;
        self.send_what_was_shown(&atlas, &courier).await?;
        self.change_the_format(&courier).await?;
        self.change_the_account(&courier).await?;
        self.picks_leave_out_what_was_skipped(&atlas, &courier).await?;
        self.too_much_to_send(&courier).await?;
        self.nothing_sent_since(mark, pages)?;
        same("The repository after asking for walkthroughs", &kept(&atlas)?, &before)?;
        self.the_branch_moves(&atlas, &courier).await?;
        self.a_request_on_its_way(&atlas, &courier).await?;
        self.a_secret_waits(&atlas, &courier).await?;
        self.a_long_list(&atlas, &courier).await?;
        self.the_other_tab(&second, &courier).await?;
        self.pass();
        Ok(())
    }

    pub(super) fn unrehearsed(&mut self) -> Result<()> {
        Ok(self.tab.update(self.cx, |tab, _, _| tab.ui.reader.unrehearse())?)
    }

    async fn offered_from_the_start(&mut self) -> Result<()> {
        self.palette_choose("reading mode", |row| row.id == "branch.read").await?;
        self.seen("the branch on a first visit").await?;
        self.unrehearsed()?;
        same("The button on a first visit", &self.offered_in_the_toolbar()?, &Some(Ok(())))?;
        for word in ["reader", "walkthrough", "explain", "AI walkthrough", "Create walkthrough", "Create AI walkthrough"] {
            let rows = self.palette_choose(word, |row| row.id == COMMAND).await?;
            if !rows.iter().any(|row| row.id == COMMAND && row.title == "Create AI walkthrough…" && row.disabled.is_none()) {
                return Err(format!("Searching for {word} does not lead to a walkthrough").into());
            }
            if word.contains(" walkthrough") && rows[0].id != COMMAND {
                return Err(format!("Searching for {word} offers {} first", rows[0].title).into());
            }
            self.previewed("the preview found by searching").await?;
            self.ask(Step::Leave)?;
            self.seen("the branch after searching").await?;
        }
        self.ask(Step::Open)?;
        self.previewed("the preview on a first visit").await?;
        let first = self.tab.read_with(self.cx, |tab, _| {
            let preview = tab.ui.reader.preview()?;
            Some((preview.account().is_none(), preview.ready(), preview.refusal().cloned(), preview.lacking().to_owned()))
        })?;
        let nobody = "No connection is chosen for this repository.".to_owned();
        same("The preview on a first visit", &first, &Some((true, false, Some(Refusal::Account), nobody)))?;
        self.ask(Step::Generate)?;
        self.previewed("nothing asked on a first visit").await?;
        self.read_closed().await?;
        let help: String = crate::reader::HELP.iter().map(|(title, text)| format!("{title}\n{text}\n")).collect();
        for word in [
            "Read current branch", "Compare branches…", "Read selected commits", "Create AI walkthrough",
            "ChatGPT plan", "API key", "leaves this", "pays", "Cancel", "limit", "Disconnect",
        ] {
            if !help.contains(word) {
                return Err(format!("The help does not mention {word:?}").into());
            }
        }
        self.palette_choose("reading view", |row| row.id == "branch.read").await?;
        self.seen("the branch on another visit").await.map(drop)
    }

    fn offered_in_the_toolbar(&mut self) -> Result<Option<std::result::Result<(), &'static str>>> {
        Ok(self.tab.read_with(self.cx, |tab, _| crate::reader::walkthrough_offer(&tab.ui))?)
    }

    async fn look_without_sending(&mut self, atlas: &Atlas, courier: &Arc<Rehearsal>) -> Result<()> {
        self.rehearse(courier, LIMITS)?;
        let file = self.chosen_file()?;
        same("The button once walkthroughs are on", &self.offered_in_the_toolbar()?, &Some(Ok(())))?;
        self.ask(Step::Open)?;
        self.previewed("the preview without an account").await?;
        same("The button during the preview", &self.offered_in_the_toolbar()?, &None)?;
        let refusal = self.tab.read_with(self.cx, |tab, _| tab.ui.reader.preview()?.refusal().cloned())?;
        same("What stops it without an account", &(refusal, self.preview_ready()?), &(Some(Refusal::Account), false))?;
        self.ask(Step::Generate)?;
        self.previewed("nothing without an account").await?;
        self.ask(Step::Leave)?;
        self.seen("the page after the preview").await?;
        same("The file after the preview", &self.chosen_file()?, &file)?;

        courier.switch(Some(Rehearsal::pretend(Means::Plan)));
        self.ask(Step::Open)?;
        self.previewed("the preview with an account").await?;
        same("Whether it can be sent", &self.preview_ready()?, &true)?;
        let tally = self.tab.read_with(self.cx, |tab, _| tab.ui.reader.preview().map(|preview| preview.tally()))?.unwrap_or_default();
        let (commits, files) = (lines(atlas, &["rev-list", "main..feature/contours"])?.len(), lines(atlas, &["diff", "--name-only", "main...feature/contours"])?.len());
        same("The counts in the preview", &(tally.messages, tally.files, tally.omitted), &(commits, files, 0))?;
        self.ask(Step::Exact(true))?;
        self.previewed("the exact text").await?;
        let exact = self.exact_text()?.ok_or("The exact text is not shown")?;
        same("The size told", &tally.bytes, &(exact.len() - 1))?;
        self.key("end")?;
        self.previewed("the end of the exact text").await?;
        if self.top()?.0 <= 0. {
            return Err("The exact text cannot be read to its end".into());
        }
        let drawn = self.written_there()?;
        let last = exact.trim_end().lines().last().unwrap_or_default().to_owned();
        if !drawn.iter().any(|text| text.ends_with(&last)) {
            return Err(format!("The exact text ends before {last:?}").into());
        }
        self.key("escape")?;
        self.until("the preview after the exact text", |tab| tab.ui.reader.preview().is_some_and(|preview| preview.exact().is_none())).await?;
        self.key("escape")?;
        self.until("the page after the preview was closed", |tab| tab.ui.reader.open() && !tab.ui.reader.proposing()).await?;
        self.seen("the page after two previews").await?;
        same("The file after two previews", &self.chosen_file()?, &file)?;
        same("The requests before anyone asked", &courier.sent().len(), &0)
    }

    async fn send_what_was_shown(&mut self, atlas: &Atlas, courier: &Arc<Rehearsal>) -> Result<()> {
        let tiles = Key::File { at: None, path: "src/tiles.rs".into() };
        self.ask(Step::Open)?;
        self.previewed("the preview again").await?;
        self.ask(Step::Include(tiles.clone(), false))?;
        self.ask(Step::Look(tiles.clone()))?;
        self.landed("the file behind a row").await?;
        same("The file behind a row", &(self.chosen_file()?, self.view_read()?), &(Some("src/tiles.rs".to_owned()), Some(View::Diff)))?;
        self.key("escape")?;
        self.previewed("the preview after a look").await?;
        self.ask(Step::Leave)?;
        self.seen("the page under the preview").await?;
        self.read_action(Read::File("docs/guide.md".into()))?;
        self.read_action(Read::File("tests/contours.rs".into()))?;
        self.read_action(Read::Size(1))?;
        self.landed("another file").await?;
        let spot = |tab: &Tab| tab.ui.reader.spot().map(|(place, _)| place);
        let place = self.tab.read_with(self.cx, |tab, _| spot(tab))?.ok_or("No place is read")?;
        self.ask(Step::Open)?;
        self.previewed("the preview after reading on").await?;
        same("The place read under the preview", &self.tab.read_with(self.cx, |tab, _| spot(tab))?, &Some(place))?;
        same("The file still unticked", &(self.includes(&tiles)?, self.preview_ready()?), &(false, true))?;
        self.ask(Step::Exact(true))?;
        self.previewed("the exact text to send").await?;
        let shown = self.exact_text()?.ok_or("The exact text is not shown")?;
        same("The requests before the click", &courier.sent().len(), &0)?;

        let request = self.sent_once_more(courier, "the approved request").await?;
        same("What was sent", &format!("{}\n{}", request.instruction, request.input), &shown)?;
        same("The format sent", &(request.identity.format(), request.instruction.contains("HTML fragment")), &(Format::Html, true))?;
        same("The account it went to", &request.identity.account(), &&Rehearsal::pretend(Means::Plan))?;
        for path in ["docs/guide.md", "src/contours.rs", "tests/contours.rs"] {
            as_git_has_it(atlas, &request, (&atlas.lines, &atlas.guide), path)?;
        }
        for oid in [&atlas.metres, &atlas.labels, &atlas.guide] {
            for (at, line) in atlas.git(&["log", "-1", "--format=%B", oid])?.trim_end().lines().enumerate() {
                if !request.input.contains(&format!("\n{}|{line}\n", at + 1)) {
                    return Err(format!("The request lacks line {} of the message of {oid}", at + 1).into());
                }
            }
        }
        let root = atlas.root.to_string_lossy().into_owned();
        lacks(&request, &[STAGED.trim_end(), UNSTAGED.trim_end(), "not committed", "src/tiles.rs", "METRES_PER_FOOT", APART, &root, "Cedar Contributor", "cedar@example.invalid", &atlas.guide[..10]])?;
        self.citations_lead_back(atlas, &request)
    }

    fn citations_lead_back(&mut self, atlas: &Atlas, request: &Request) -> Result<()> {
        for source in request.manifest.sources() {
            if !request.input.contains(&format!("\n[{}] ", source.id)) {
                return Err(format!("The reference {} is not in the request", source.id).into());
            }
            let whole = match &source.origin {
                Origin::Message { oid } => atlas.git(&["log", "-1", "--format=%B", oid])?,
                origin => atlas.git(&["show", &format!("{}:{}", origin.revision(), origin.path().ok_or("A file has a path")?.display())])?,
            };
            let first = source.lines[0].start;
            let cited = request.manifest.cite(&source.id, Some(first..=first)).map_err(|mistake| format!("{mistake:?}"))?;
            let text = whole.lines().nth(first as usize - 1).ok_or("A cited line is not there")?;
            same("The line cited", &(cited.lines, request.input.contains(&format!("{first}|{text}\n"))), &(Some(first..=first), true))?;
            let past = whole.lines().count() as u32 + 5;
            same("A line nobody sent", &request.manifest.cite(&source.id, Some(past..=past)), &Err(Mistake::Beyond))?;
        }
        same("A made-up reference", &request.manifest.cite("src/contours.rs", None), &Err(Mistake::Misspelled))
    }

    async fn change_the_format(&mut self, courier: &Arc<Rehearsal>) -> Result<()> {
        let sent = courier.sent().len();
        self.ask(Step::Write(Format::Markdown))?;
        self.previewed("the other format").await?;
        same("The requests after choosing Markdown", &(courier.sent().len(), self.preview_ready()?), &(sent, true))?;
        self.ask(Step::Generate)?;
        self.ask(Step::Write(Format::Html))?;
        self.ask(Step::Write(Format::Markdown))?;
        self.previewed("the format changed while it was checked").await?;
        same("The requests after a change of mind", &courier.sent().len(), &sent)?;
        self.ask(Step::Generate)?;
        self.ask(Step::Leave)?;
        self.seen("the page after leaving early").await?;
        self.ask(Step::Open)?;
        self.previewed("the preview after leaving early").await?;
        same("The requests after leaving early", &courier.sent().len(), &sent)?;
        let request = self.sent_once_more(courier, "the request for Markdown").await?;
        let earlier = courier.sent().swap_remove(sent - 1);
        same("The material in the other format", &request.input, &earlier.input)?;
        same("The format sent", &(request.identity.format(), request.instruction.contains("GitHub Flavored Markdown")), &(Format::Markdown, true))?;
        same("The format remembered", &self.cx.update(|cx| crate::settings::settings(cx).walkthrough), &Format::Markdown)
    }

    async fn change_the_account(&mut self, courier: &Arc<Rehearsal>) -> Result<()> {
        self.ask(Step::Open)?;
        self.previewed("the preview for a plan").await?;
        courier.switch(Some(Rehearsal::pretend(Means::Key)));
        self.refused_to_send(courier, "a change of account", "The account changed").await?;
        let request = self.sent_once_more(courier, "the request for the key").await?;
        same("The account charged", &request.identity.account(), &&Rehearsal::pretend(Means::Key))?;

        self.ask(Step::Open)?;
        self.previewed("the preview before a failure").await?;
        let before = courier.sent().len();
        courier.fail(Some("The line is down."));
        self.ask(Step::Generate)?;
        self.until("the failure told", |tab| tab.ui.reader.preview().is_some_and(|preview| preview.told() == Some("The line is down."))).await?;
        self.previewed("the preview after a failure").await?;
        same("The tries after a failure", &(courier.sent().len(), self.preview_ready()?), &(before + 1, true))?;
        courier.fail(None);
        self.read_closed().await
    }

    async fn picks_leave_out_what_was_skipped(&mut self, atlas: &Atlas, courier: &Arc<Rehearsal>) -> Result<()> {
        let picks = [atlas.metres.clone(), atlas.guide.clone()].into_iter().collect();
        self.read_action(Read::Open(Scope::Commits(picks)))?;
        self.seen("two commits picked apart").await?;
        self.ask(Step::Open)?;
        self.previewed("the preview of two picks").await?;
        let request = self.sent_once_more(courier, "the request for two picks").await?;
        let parent = format!("{}^", atlas.guide);
        as_git_has_it(atlas, &request, (&parent, &atlas.guide), "docs/guide.md")?;
        as_git_has_it(atlas, &request, (&atlas.lines, &atlas.metres), "src/contours.rs")?;
        lacks(&request, &["Label contours every 100 m", "LABEL_EVERY", "only_every_fifth_line_has_a_label", APART])?;
        self.read_closed().await
    }

    async fn too_much_to_send(&mut self, courier: &Arc<Rehearsal>) -> Result<()> {
        let sent = courier.sent().len();
        let small = |request| Limits { request, ..LIMITS };
        self.choose(&local(FEATURE), "branch.read")?;
        self.seen("the branch to ask too much of").await?;
        self.rehearse(courier, small(5_500))?;
        self.ask(Step::Open)?;
        self.previewed("a preview that is too large").await?;
        let refusal = self.tab.read_with(self.cx, |tab, _| tab.ui.reader.preview()?.refusal().cloned())?;
        let told = refusal.as_ref().map(|refusal| refusal.text(&small(5_500))).unwrap_or_default();
        if !matches!(refusal, Some(Refusal::Large { .. })) || !told.contains("5.5 KB at most") || !told.contains("src/contours.rs") {
            return Err(format!("A request that is too large is explained by {told:?}").into());
        }
        self.ask(Step::Generate)?;
        self.ask(Step::Exact(true))?;
        self.previewed("a request that is too large").await?;
        same("What a request too large does", &(courier.sent().len(), self.exact_text()?), &(sent, None))?;
        for path in ["src/contours.rs", "tests/contours.rs", "src/tiles.rs"] {
            self.ask(Step::Include(Key::File { at: None, path: path.into() }, false))?;
        }
        self.previewed("a smaller request").await?;
        same("Whether the smaller request can be sent", &self.preview_ready()?, &true)?;
        self.ask(Step::IncludeAll(false))?;
        self.previewed("nothing ticked").await?;
        let refusal = self.tab.read_with(self.cx, |tab, _| tab.ui.reader.preview()?.refusal().cloned())?;
        same("What stops an empty request", &refusal, &Some(Refusal::Nothing))?;
        self.read_closed().await?;

        self.rehearse(courier, Limits { commits: 2, ..LIMITS })?;
        self.choose(&local(FEATURE), "branch.read")?;
        self.seen("the branch with too many commits").await?;
        self.ask(Step::Open)?;
        self.previewed("a preview of too many commits").await?;
        let refused = self.tab.read_with(self.cx, |tab, _| tab.ui.reader.preview()?.refused().cloned())?;
        self.ask(Step::Generate)?;
        self.previewed("too many commits").await?;
        same("What stops too many commits", &(refused, courier.sent().len()), &(Some(Refused::Commits(3)), sent))?;
        self.rehearse(courier, LIMITS)?;
        self.read_closed().await
    }

    async fn the_branch_moves(&mut self, atlas: &Atlas, courier: &Arc<Rehearsal>) -> Result<()> {
        self.choose(&local(FEATURE), "branch.read")?;
        self.seen("the branch before it moves").await?;
        self.ask(Step::Open)?;
        self.previewed("the preview before the branch moves").await?;
        let coast = atlas.commit(81, &[&atlas.guide], &[Edit::write("src/coast.rs", "pub struct Coast;\n")], "Start the coast")?;
        atlas.branch(FEATURE, &coast)?;
        self.refused_to_send(courier, "a branch that moved", "The commits being read changed").await?;
        let added = Key::File { at: None, path: "src/coast.rs".into() };
        same("The new file in the rebuilt preview", &(self.includes(&added)?, self.preview_ready()?), &(true, true))?;
        self.read_action(Read::Base(Base::Commit(atlas.metres.clone())))?;
        self.seen("another base").await?;
        let proposing = self.tab.read_with(self.cx, |tab, _| tab.ui.reader.proposing())?;
        same("The preview after choosing another base", &proposing, &false)?;
        self.ask(Step::Open)?;
        self.previewed("the preview from another base").await?;
        let request = self.sent_once_more(courier, "the request from another base").await?;
        same("The commits in the rebuilt request", &request.input.contains("\n3 commits, 3 messages included\n"), &true)?;
        as_git_has_it(atlas, &request, (&atlas.metres, &coast), "src/coast.rs")?;
        lacks(&request, &["Convert tile heights to metres", "METRES_PER_FOOT"])?;
        let sent = courier.sent().len();
        let shoal = atlas.commit(84, &[&coast], &[Edit::write("src/shoal.rs", "pub struct Shoal;\n")], "Start the shoals")?;
        atlas.branch(FEATURE, &shoal)?;
        self.tip_listed(FEATURE, &shoal).await?;
        self.until("the change after the request was sent", |tab| tab.ui.reader.preview().is_some_and(|preview| preview.told().is_some())).await?;
        self.previewed("the preview of what came after").await?;
        let told = self.preview_said()?.unwrap_or_default();
        same("What is said after a request was sent", &(told.contains("after the request was sent"), told.contains("Nothing was sent")), &(true, false))?;
        same("The requests after the branch moved on", &(courier.sent().len(), self.preview_ready()?), &(sent, true))?;
        self.read_closed().await
    }

    async fn on_its_way(&mut self, courier: &Rehearsal, what: &str) -> Result<()> {
        courier.hold(true);
        self.ask(Step::Generate)?;
        self.until(what, |tab| tab.ui.reader.sending() == Some(Sending::Going)).await
    }

    async fn arrived(&mut self, courier: &Rehearsal, what: &str) -> Result<()> {
        courier.hold(false);
        self.until(what, |tab| tab.ui.reader.sending().is_some_and(|sending| sending != Sending::Going)).await
    }

    async fn a_request_on_its_way(&mut self, atlas: &Atlas, courier: &Arc<Rehearsal>) -> Result<()> {
        self.choose(&local(FEATURE), "branch.read")?;
        self.seen("the branch before a slow request").await?;
        self.ask(Step::Open)?;
        self.previewed("the preview before a slow request").await?;
        let before = courier.sent().len();
        self.ask(Step::Exact(true))?;
        self.previewed("the exact text of a slow request").await?;
        let shown = self.exact_text()?;
        self.on_its_way(courier, "a request on its way").await?;
        let contours = Key::File { at: None, path: "src/contours.rs".into() };
        self.ask(Step::Include(contours.clone(), false))?;
        self.ask(Step::IncludeAll(false))?;
        self.ask(Step::Write(Format::Html))?;
        self.arrived(courier, "the slow request sent").await?;
        self.previewed("the preview after a slow request").await?;
        let format = self.tab.read_with(self.cx, |tab, _| tab.ui.reader.preview().map(|preview| (preview.format(), preview.sending())))?;
        same("The choices after a slow request", &(self.includes(&contours)?, format), &(true, Some((Format::Markdown, Sending::Sent))))?;
        self.ask(Step::Exact(true))?;
        self.previewed("the exact text of what was sent").await?;
        let sent = courier.sent().pop().map(|request| format!("{}\n{}", request.instruction, request.input));
        same("The exact text after a slow request", &(self.exact_text()?, courier.sent().len()), &(shown.clone(), before + 1))?;
        same("The slow request", &sent, &shown)?;

        self.ask(Step::Leave)?;
        self.seen("the page after a slow request").await?;
        self.ask(Step::Open)?;
        self.previewed("the preview of what was sent").await?;
        let repeated = "This was already sent to Rehearsal, with the API key ending 4c7e. Generate walkthrough sends it again.";
        same("What is said of the same request", &(self.preview_said()?.as_deref(), self.preview_ready()?), &(Some(repeated), true))?;
        self.ask(Step::Include(contours.clone(), false))?;
        same("What is said of another request", &self.preview_said()?, &None)?;
        self.ask(Step::Include(contours, true))?;
        same("What is said of the first one again", &self.preview_said()?.as_deref(), &Some(repeated))?;

        for error in [None, Some("The line is down.")] {
            courier.fail(error);
            self.on_its_way(courier, "a request left behind").await?;
            self.ask(Step::Leave)?;
            self.seen("the page while a request is on its way").await?;
            self.arrived(courier, "the end of a request left behind").await?;
            self.ask(Step::Open)?;
            self.previewed("the preview after a request left behind").await?;
            same("What became of a request left behind", &(self.preview_said()?.as_deref(), self.preview_ready()?), &(Some(error.unwrap_or(repeated)), true))?;
        }
        let sent = courier.sent().len();
        self.on_its_way(courier, "a request before the branch moves").await?;
        let reef = atlas.commit(85, &[&atlas.id(FEATURE)?], &[Edit::write("src/reef.rs", "pub struct Reef;\n")], "Start the reefs")?;
        atlas.branch(FEATURE, &reef)?;
        self.tip_listed(FEATURE, &reef).await?;
        self.arrived(courier, "a failure after the branch moved").await?;
        self.previewed("the preview after a failure and a move").await?;
        let told = self.preview_said()?.unwrap_or_default();
        let said = (told.starts_with("The line is down. "), told.contains("after the request was sent"), told.contains("Nothing was sent"), courier.sent().len());
        same("What is said of a request that left and failed", &said, &(true, true, false, sent + 1))?;
        courier.fail(None);
        self.read_closed().await
    }

    async fn a_secret_waits(&mut self, atlas: &Atlas, courier: &Arc<Rehearsal>) -> Result<()> {
        let key = ["gh", "p_0123456789abcdefABCDEF0123456789abcd"].concat();
        let store = atlas.commit(82, &[&atlas.guide], &[Edit::write("src/store.rs", format!("const KEY: &str = \"{key}\";\n")), Edit::write("src/shelf.rs", "pub struct Shelf;\n")], "Store the sheets")?;
        atlas.branch("feature/store", &store)?;
        self.tip_listed("feature/store", &store).await?;
        self.read_action(Read::Open(Scope::Commit(store.clone())))?;
        self.seen("a commit with a secret").await?;
        self.ask(Step::Open)?;
        self.previewed("the preview of a secret").await?;
        let held = Key::File { at: Some(store.clone()), path: "src/store.rs".into() };
        same("Whether a secret is ticked", &self.includes(&held)?, &false)?;
        self.ask(Step::IncludeAll(true))?;
        same("Whether ticking everything ticks a secret", &self.includes(&held)?, &false)?;
        let request = self.sent_once_more(courier, "the request beside a secret").await?;
        lacks(&request, &[&key, "src/store.rs"])?;
        section(&request.input, "src/shelf.rs")?;
        self.read_closed().await
    }

    fn focused_row(&mut self) -> Result<Option<usize>> {
        Ok(self.tab.update(self.cx, |tab, window, _| tab.ui.reader.preview()?.focused(window).map(|(row, _)| row))?)
    }

    async fn a_long_list(&mut self, atlas: &Atlas, courier: &Arc<Rehearsal>) -> Result<()> {
        let count = LIMITS.files + 1;
        let files: Vec<Edit> = (1..=count).map(|sheet| Edit::write(format!("sheets/{sheet}.txt"), format!("Sheet {sheet}\n"))).collect();
        let sheets = atlas.commit(83, &[&atlas.guide], &files, "Add every sheet")?;
        self.read_action(Read::Open(Scope::Commit(sheets)))?;
        self.seen("a commit with many files").await?;
        let sent = courier.sent().len();
        self.ask(Step::Open)?;
        self.previewed("one file over the suggested limit").await?;
        let refused = self.tab.read_with(self.cx, |tab, _| tab.ui.reader.preview()?.refused().cloned())?;
        same("The default file limit", &refused, &Some(Refused::Files(count)))?;
        self.ask(Step::Generate)?;
        self.action(Action::Preferences(Preference::Open(Some(Section::OpenAi))))?;
        self.until("the file limit in Preferences", |tab| tab.ui.preferences.open() && tab.ui.preferences.section() == Section::OpenAi).await?;
        for (typed, expected) in [("0", LIMITS.files), ("many", LIMITS.files), (count.to_string().as_str(), count)] {
            self.tab.update(self.cx, |tab, window, cx| window.focus(&tab.ui.preferences.walkthrough_files.focus_handle(cx), cx))?;
            self.key(view::key("cmd-a", "ctrl-a"))?;
            self.tab.update(self.cx, |tab, window, cx| {
                tab.ui.preferences.walkthrough_files.update(cx, |field, cx| field.replace_text_in_range(None, typed, window, cx))
            })?;
            self.action(Action::Preferences(Preference::ApplyWalkthroughLimit))?;
            let limit = self.tab.read_with(self.cx, |_, cx| settings::settings(cx).walkthrough_files())?;
            same("The saved file limit", &limit, &expected)?;
        }
        self.action(Action::Preferences(Preference::Close))?;
        self.previewed("the preview of many files").await?;
        same("Raising the limit only opens the preview", &(self.preview_ready()?, courier.sent().len()), &(true, sent))?;
        let sight = |tab: &Tab| tab.ui.reader.preview().and_then(|preview| preview.seen());
        let rows = count + 3;
        let (top, listed) = self.tab.read_with(self.cx, |tab, _| sight(tab))?.ok_or("No rows are listed")?;
        same("The rows listed at the top", &(top.start, listed), &(0, rows))?;
        let mut reached = None;
        for _ in 0..160 {
            self.key("tab")?;
            self.until("the next control", |tab| tab.ui.reader.proposing()).await?;
            let focused = self.tab.update(self.cx, |tab, window, _| tab.ui.reader.preview()?.focused(window))?;
            if let Some((row, false)) = focused {
                return Err(format!("Tab reached row {row}, which is out of sight").into());
            }
            reached = focused.map(|(row, _)| row).or(reached);
            if reached == Some(45) {
                break;
            }
        }
        same("The row Tab reached", &reached, &Some(45))?;
        self.key("end")?;
        self.previewed("the end of many files").await?;
        self.key("escape")?;
        self.until("the page after Escape from a row", |tab| tab.ui.reader.open() && !tab.ui.reader.proposing()).await?;
        self.ask(Step::Open)?;
        self.previewed("the preview of many files again").await?;
        self.key("home")?;
        self.previewed("the top of many files again").await?;
        let mut reached = None;
        for _ in 0..160 {
            self.key("shift-tab")?;
            reached = self.focused_row()?;
            if reached.is_some() {
                break;
            }
        }
        let row = reached.ok_or("Shift-Tab never reaches a row from below")?;
        self.key("tab")?;
        same("The row after the one reached from below", &self.focused_row()?, &Some(row + 1))?;
        self.key("end")?;
        self.previewed("the end of many files again").await?;
        let (end, _) = self.tab.read_with(self.cx, |tab, _| sight(tab))?.ok_or("No rows are listed")?;
        same("The rows listed at the end", &(end.end, end.start > 200), &(rows, true))?;
        let request = self.sent_once_more(courier, "the request for many files").await?;
        same("The files of a long request", &request.input.matches("\nfile sheets/").count(), &count)?;
        self.action(Action::Preferences(Preference::Open(Some(Section::OpenAi))))?;
        self.action(Action::Preferences(Preference::ResetWalkthroughLimit))?;
        self.action(Action::Preferences(Preference::Close))?;
        self.previewed("the preview after restoring the suggested limit").await?;
        let refused = self.tab.read_with(self.cx, |tab, _| tab.ui.reader.preview()?.refused().cloned())?;
        same("The reset limit also applies to a cached preview", &refused, &Some(Refused::Files(count)))?;
        self.read_closed().await
    }

    async fn the_other_tab(&mut self, second: &Atlas, courier: &Arc<Rehearsal>) -> Result<()> {
        let count = self.tab.tabs(self.cx)?.0;
        let (path, root) = (second.root.clone(), second.root.clone());
        self.cx.update(move |cx| tabs::open_elsewhere(path, |_, _| {}, cx));
        self.until("the other repository in front", move |tab| {
            tab.repo.as_ref().is_some_and(|repo| repo.root == root) && tab.ui.refs.oid_of(&local("main")).is_some()
        })
        .await?;
        same("The number of tabs", &self.tab.tabs(self.cx)?.0, &(count + 1))?;
        self.choose(&local(FEATURE), "branch.read")?;
        self.seen("the branch in the other tab").await?;
        self.rehearse(courier, LIMITS)?;
        self.ask(Step::Open)?;
        self.previewed("the preview in the other tab").await?;
        let format = self.tab.read_with(self.cx, |tab, _| tab.ui.reader.preview().map(|preview| preview.format()))?;
        same("The format in another tab", &format, &Some(Format::Markdown))?;
        let request = self.sent_once_more(courier, "the request from the other tab").await?;
        same("The sentinel where it belongs", &request.input.contains(APART), &true)?;
        let (last, earlier) = (courier.sent().len() - 1, courier.sent());
        same("The sentinel anywhere else", &earlier[..last].iter().any(|request| request.input.contains(APART)), &false)?;
        self.read_closed().await
    }
}
