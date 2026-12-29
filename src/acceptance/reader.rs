use super::*;
use gpui::Focusable;
use crate::{
    blame, browse,
    commands::{self, Side, Target},
    compare::{self, Rev},
    file_history, file_list, graph_view, navigate, notice,
    picked::How,
    publish, pull_request, push_to, rebase_editor,
    reader::{
        Action as Read, At, Base, Choice, Laid, Look, Scope, View,
        atlas::{Atlas, Edit, FEATURE, PAGE, Remote, STAGED, UNSTAGED},
        commit_offer, picked_offer,
    },
    repository::bundled_command,
    reveal, sync, tabs,
};

const LOCALLY: &str = "Read changes locally";
const PICKED: &str = "Read selected commits";

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Kept {
    index: Vec<u8>,
    files: Vec<Vec<u8>>,
    status: String,
    refs: String,
    bare: String,
    fetched: bool,
}

#[derive(Debug)]
pub(super) struct Seen {
    title: String,
    commits: Vec<String>,
    files: Vec<String>,
    notes: Vec<String>,
    problem: Option<String>,
    blank: Option<String>,
    words: (String, String),
}

pub(super) fn kept(atlas: &Atlas) -> Result<Kept> {
    let read = |path: &str| fs::read(atlas.root.join(path));
    Ok(Kept {
        index: read(".git/index")?,
        files: vec![read("src/contours.rs")?, read("src/tiles.rs")?, read("docs/guide.md")?],
        status: atlas.git(&["--no-optional-locks", "status", "--porcelain=v2", "--untracked-files=all"])?,
        refs: atlas.git(&["for-each-ref"])?,
        bare: match atlas.bare.is_dir() {
            true => atlas.git(&["--git-dir", utf8(&atlas.bare)?, "for-each-ref"])?,
            false => String::new(),
        },
        fetched: atlas.root.join(".git/FETCH_HEAD").exists(),
    })
}

fn utf8(path: &Path) -> Result<&str> {
    path.to_str().ok_or_else(|| "A fixture path is not UTF-8".into())
}

pub(super) fn lines(atlas: &Atlas, args: &[&str]) -> Result<Vec<String>> {
    Ok(atlas.git(args)?.lines().map(str::to_owned).collect())
}

fn between(atlas: &Atlas, from: &str, to: &str) -> Result<Vec<String>> {
    lines(atlas, &["rev-list", "--topo-order", "--reverse", &format!("{from}..{to}")])
}

fn changed(atlas: &Atlas, from: &str, to: &str) -> Result<Vec<String>> {
    lines(atlas, &["diff-tree", "-r", "--name-only", "--find-renames", from, to])
}

pub(super) fn local(name: &str) -> Target {
    Target::Branch(name.into())
}

pub(super) fn same<T: std::fmt::Debug + PartialEq>(what: &str, found: &T, wanted: &T) -> Result<()> {
    if found != wanted {
        return Err(format!("{what}: expected {wanted:?}, got {found:?}").into());
    }
    Ok(())
}

impl Replay<'_> {
    pub(super) async fn reader(&mut self, dir: &Path) -> Result<()> {
        self.read_a_branch_and_its_pushes(dir).await?;
        self.read_the_commits_picked(dir).await?;
        self.read_merges_moves_and_missing_objects(dir).await?;
        self.read_with_the_keyboard(dir).await?;
        self.read_while_the_branch_moves(dir).await?;
        self.read_documents(dir).await?;
        self.ask_for_a_walkthrough(dir).await?;
        self.write_with_agents(dir).await?;
        self.connect_openai(dir).await
    }

    pub(super) async fn atlas(&mut self, dir: &Path, name: &str, remote: Remote) -> Result<Atlas> {
        let atlas = Self::sheet(dir, name, remote)?;
        self.open_atlas(&atlas).await?;
        Ok(atlas)
    }

    pub(super) fn sheet(dir: &Path, name: &str, remote: Remote) -> Result<Atlas> {
        let folder = dir.join(name);
        fs::create_dir(&folder)?;
        Ok(Atlas::build(&fs::canonicalize(folder)?, remote, bundled_command)?)
    }

    async fn open_atlas(&mut self, atlas: &Atlas) -> Result<()> {
        self.open(&atlas.root)?;
        let (root, main) = (atlas.root.clone(), atlas.id("main")?);
        self.until("the atlas open on its feature branch", move |tab| {
            tab.repo.as_ref().is_some_and(|repo| repo.root == root)
                && tab.ui.branch == FEATURE
                && tab.ui.refs.oid_of(&local("main")) == Some(main.as_str())
                && tab.ui.files.len() == 4
        })
        .await
    }

    pub(super) async fn tip_listed(&mut self, name: &str, oid: &str) -> Result<()> {
        self.action(Action::Refresh)?;
        let (target, wanted) = (local(name), oid.to_owned());
        self.until("the new tip listed", move |tab| {
            tab.ui.refs.oid_of(&target) == Some(wanted.as_str()) && tab.ui.history.iter().any(|row| row.oid == wanted)
        })
        .await
    }

    pub(super) async fn seen(&mut self, description: &str) -> Result<Seen> {
        self.until(description, |tab| crate::reader::showing(&tab.ui) && tab.ui.reader.settled()).await?;
        let seen = self.tab.read_with(self.cx, |tab, cx| {
            let reader = &tab.ui.reader;
            Some(Seen {
                title: reader.title()?,
                commits: reader.resolved().map(|found| found.commits.clone()).unwrap_or_default(),
                files: reader.files().iter().map(|file| file.path.to_string_lossy().into_owned()).collect(),
                notes: reader.notes(),
                problem: reader.trouble(),
                blank: reader.blank(),
                words: reader.words(cx),
            })
        })?;
        seen.ok_or_else(|| format!("Reader closed before it showed {description}").into())
    }

    pub(super) fn read_action(&mut self, action: Read) -> Result<()> {
        self.action(Action::Reader(action))
    }

    pub(super) async fn read_closed(&mut self) -> Result<()> {
        self.read_action(Read::Close)?;
        self.until("Reader closed", |tab| !tab.ui.reader.open()).await
    }

    fn page_has(&mut self, line: &str) -> Result<bool> {
        Ok(self.tab.read_with(self.cx, |tab, _| {
            tab.ui.reader.page().and_then(|page| page.diff.as_ref().ok()).is_some_and(|sheet| sheet.doc.has(line))
        })?)
    }

    pub(super) fn page_text(&mut self) -> Result<String> {
        let text = self.tab.read_with(self.cx, |tab, _| {
            let doc = tab.ui.reader.doc()?;
            Some(doc.lines.iter().map(|line| doc.code(line).to_owned() + "\n").collect())
        })?;
        text.ok_or_else(|| "Reader shows no file".into())
    }

    pub(super) fn chosen_file(&mut self) -> Result<Option<String>> {
        Ok(self.tab.read_with(self.cx, |tab, _| tab.ui.reader.file().map(|path| path.to_string_lossy().into_owned()))?)
    }

    pub(super) fn take_notice(&mut self, title: &str, label: &str) -> Result<()> {
        let taken = self.tab.read_with(self.cx, |tab, _| {
            let notice = tab.ui.notices.items().iter().rev().find(|notice| notice.title == title)?;
            Some((notice.id, notice.actions.iter().position(|(shown, _)| shown.as_ref() == label)?))
        })?;
        let (id, index) = taken.ok_or_else(|| format!("No notice {title:?} offers {label:?}"))?;
        self.action(Action::Notice(notice::Action::Take(id, index)))
    }

    pub(super) fn nothing_sent_since(&mut self, mark: u64, pages: usize) -> Result<()> {
        let sent: Vec<String> = crate::activity::entries()
            .into_iter()
            .filter(|entry| entry.id > mark)
            .filter(|entry| entry.argv.iter().any(|arg| ["push", "fetch", "pull", "ls-remote"].contains(&arg.as_str())))
            .map(|entry| entry.command_line())
            .collect();
        if !sent.is_empty() || crate::handoff::opened().len() != pages {
            return Err(format!("Reading ran {sent:?} and opened {:?}", &crate::handoff::opened()[pages..]).into());
        }
        Ok(())
    }

    async fn read_from_notice(&mut self, atlas: &Atlas, title: &str) -> Result<Seen> {
        let (before, mark, pages) = (kept(atlas)?, crate::activity::newest(), crate::handoff::opened().len());
        self.take_notice(title, LOCALLY)?;
        let seen = self.seen("the pushed commits").await?;
        self.nothing_sent_since(mark, pages)?;
        same("The repository after reading", &kept(atlas)?, &before)?;
        Ok(seen)
    }

    async fn read_a_branch_and_its_pushes(&mut self, dir: &Path) -> Result<()> {
        self.start("RDR01");
        let atlas = self.atlas(dir, "published", Remote::Hosted).await?;
        let feature = local(FEATURE);
        let titles = self.titles(feature.clone())?;
        for wanted in [LOCALLY, "Push and open pull request…"] {
            same(&format!("How often {FEATURE} offers {wanted}"), &titles.iter().filter(|title| *title == wanted).count(), &1)?;
        }
        let (before, mark, pages) = (kept(&atlas)?, crate::activity::newest(), crate::handoff::opened().len());
        self.choose(&feature, "branch.read")?;
        let seen = self.seen("the commits not pushed yet").await?;
        same("The title before any push", &seen.title, &format!("origin/main ← {FEATURE}"))?;
        same("The commits before any push", &seen.commits, &between(&atlas, "origin/main", FEATURE)?)?;
        same("The files before any push", &seen.files, &changed(&atlas, &atlas.lines, FEATURE)?)?;
        self.nothing_sent_since(mark, pages)?;
        self.read_closed().await?;
        same("The repository after reading", &kept(&atlas)?, &before)?;

        self.choose(&feature, "branch.pull-request")?;
        let pushed = format!("Pushed {FEATURE}");
        let (_, offers) = self.noticed(&pushed).await?;
        same("The notice after Push and open pull request", &offers, &vec![LOCALLY.to_owned()])?;
        let page = format!("{PAGE}/compare/main...{FEATURE}?expand=1");
        self.during("the pull request page opened", move |_| crate::handoff::opened().get(pages) == Some(&page)).await?;
        let seen = self.read_from_notice(&atlas, &pushed).await?;
        same("The commits after the first push", &seen.commits, &between(&atlas, "origin/main", FEATURE)?)?;
        self.read_closed().await?;

        fs::write(atlas.root.join("src/scale.rs"), "pub const SCALE: u32 = 25_000;\n")?;
        atlas.git(&["add", "--", "src/scale.rs"])?;
        atlas.git(&["commit", "-qm", "Print sheets at 1 to 25,000", "--only", "--", "src/scale.rs"])?;
        let scaled = atlas.id(FEATURE)?;
        self.tip_listed(FEATURE, &scaled).await?;
        self.action(Action::Sync(sync::Action::Push))?;
        let (_, offers) = self.noticed("Pushed Successfully").await?;
        same("The notice after a push", &offers, &vec![pull_request::OFFER.to_owned(), LOCALLY.to_owned()])?;
        let seen = self.read_from_notice(&atlas, "Pushed Successfully").await?;
        same("The title after a push", &seen.title, &format!("origin/main ← {FEATURE}"))?;
        same("The commits after a push", &seen.commits, &between(&atlas, "origin/main", FEATURE)?)?;
        if seen.commits.last() != Some(&scaled) || seen.commits.len() != 4 {
            return Err(format!("The branch reads as {:?} after its second push", seen.commits).into());
        }
        self.read_closed().await?;

        self.read_branch_comparison(&atlas).await?;
        let main = atlas.id("main")?;
        let capped = atlas.commit(60, &[&main], &[Edit::write("docs/cache.md", "Keep 64 tiles.\n")], "Say how many tiles are kept")?;
        let aged = atlas.commit(61, &[&capped], &[Edit::write("docs/cache.md", "Keep the newest 64 tiles.\n")], "Say which tiles are kept")?;
        atlas.branch("main", &aged)?;
        self.tip_listed("main", &aged).await?;
        same("Reading a comparison whose source moved", &self.tab.read_with(self.cx, |tab, _| compare::reader_scope(&tab.ui))?, &None)?;
        let push = |remote: &str| push_to::Action::Push { branch: "main".into(), tip: aged.clone(), remote: remote.into(), destination: "main".into() };
        self.action(Action::PushTo(push("origin")))?;
        let (_, offers) = self.noticed("Pushed main").await?;
        same("The notice after a push to main", &offers, &vec![LOCALLY.to_owned()])?;
        let seen = self.read_from_notice(&atlas, "Pushed main").await?;
        same("The title after a push to main", &seen.title, &"Pushed to origin/main".to_owned())?;
        same("The commits pushed to main", &seen.commits, &vec![capped.clone(), aged.clone()])?;
        same("The files pushed to main", &seen.files, &vec!["docs/cache.md".to_owned()])?;
        self.read_closed().await?;
        self.action(Action::PushTo(push("origin")))?;
        let (_, offers) = self.noticed("origin/main is up to date").await?;
        same("The notice when nothing was pushed", &offers, &Vec::new())?;

        self.pushes_without_a_web_page(dir).await?;
        self.push_a_trunk_first(dir).await?;
        self.pass();
        Ok(())
    }

    async fn read_branch_comparison(&mut self, atlas: &Atlas) -> Result<()> {
        let main = local("main");
        self.choose(&main, "ref.compare-working")?;
        same("No branch Reader for uncommitted files", &self.tab.read_with(self.cx, |tab, _| compare::reader_scope(&tab.ui))?, &None)?;
        self.choose(&Target::RemoteBranch("origin/main".into()), "ref.compare-current")?;
        same("No local Reader for a remote source", &self.tab.read_with(self.cx, |tab, _| compare::reader_scope(&tab.ui))?, &None)?;

        self.choose(&main, "ref.compare-current")?;
        let scope = Scope::Branch { branch: "main".into(), base: Base::Ref(format!("refs/heads/{FEATURE}").into()) };
        for since_fork in [true, false] {
            if !since_fork {
                self.action(Action::Compare(compare::Action::SinceFork(false)))?;
            }
            self.action(Action::Compare(compare::Action::Read))?;
            let seen = self.seen("the branch from the comparison panel").await?;
            same("The source and base", &self.tab.read_with(self.cx, |tab, _| tab.ui.reader.scope().cloned())?, &Some(scope.clone()))?;
            same("Commits added by main", &seen.commits, &between(atlas, FEATURE, "main")?)?;
            same("Files added since the fork", &seen.files, &changed(atlas, &atlas.lines, "main")?)?;
            self.read_closed().await?;
            let restored = self.tab.read_with(self.cx, |tab, _| matches!(tab.ui.selection, Some(Selection::Compare { since_fork: on, .. }) if on == since_fork))?;
            same("Reader preserves the comparison mode", &restored, &true)?;
        }
        Ok(())
    }

    async fn pushes_without_a_web_page(&mut self, dir: &Path) -> Result<()> {
        let atlas = Self::sheet(dir, "plain", Remote::Plain)?;
        let survey = atlas.empty()?;
        self.open_atlas(&atlas).await?;
        self.action(Action::Publish(publish::Action::PushBranch))?;
        self.until("the first push ready to send", |tab| tab.ui.publish.branch_open() && !tab.ui.publish.working).await?;
        self.action(Action::Publish(publish::Action::SubmitPush))?;
        let tracked = format!("{FEATURE} now tracks origin/{FEATURE}.");
        let (_, offers) = self.noticed(&tracked).await?;
        same("The notice for a remote with no web page", &offers, &vec![LOCALLY.to_owned()])?;
        let seen = self.read_from_notice(&atlas, &tracked).await?;
        same("The commits sent to a remote with no web page", &seen.commits, &between(&atlas, "origin/main", FEATURE)?)?;
        self.read_closed().await?;

        let redone = atlas.commit(64, &[&atlas.labels], &[Edit::write("docs/labels.md", "Every fifth line has a label.\n")], "Explain labels apart")?;
        atlas.branch(FEATURE, &redone)?;
        self.tip_listed(FEATURE, &redone).await?;
        self.push_and_force(FEATURE, &format!("origin/{FEATURE}")).await?;
        self.key(super::gap02::CMD_RETURN)?;
        let forced = format!("Force pushed {FEATURE}");
        let (_, offers) = self.noticed(&forced).await?;
        same("The notice after a force push", &offers, &vec![format!("Restore origin/{FEATURE}"), LOCALLY.to_owned()])?;
        let seen = self.read_from_notice(&atlas, &forced).await?;
        same("The commits after a force push", &seen.commits, &vec![atlas.metres.clone(), atlas.labels.clone(), redone])?;
        self.read_closed().await?;

        let push = |branch: &str, tip: &str| push_to::Action::Push { branch: branch.into(), tip: tip.into(), remote: "origin".into(), destination: branch.into() };
        self.action(Action::PushTo(push("note/survey", &survey)))?;
        let (_, offers) = self.noticed("Pushed note/survey").await?;
        same("The notice for a branch that is not checked out", &offers, &vec![LOCALLY.to_owned()])?;
        atlas.git(&["branch", "-D", "note/survey"])?;
        let seen = self.read_from_notice(&atlas, "Pushed note/survey").await?;
        same("Reading a pushed branch that was deleted", &seen.problem, &Some("The branch note/survey no longer exists.".to_owned()))?;
        self.read_closed().await?;

        let archive = atlas.bare.with_file_name("archive.git");
        atlas.git(&["clone", "-q", "--bare", utf8(&atlas.bare)?, utf8(&archive)?])?;
        atlas.git(&["remote", "add", "archive", utf8(&archive)?])?;
        let main = atlas.id("main")?;
        let noted = atlas.commit(62, &[&main], &[Edit::write("docs/cache.md", "Tiles stay in memory.\n")], "Describe the cache")?;
        atlas.branch("main", &noted)?;
        self.tip_listed("main", &noted).await?;
        let everywhere = push_to::Action::Everywhere { branch: "main".into(), tip: noted.clone(), remotes: vec!["origin".into(), "archive".into()] };
        self.action(Action::PushTo(everywhere))?;
        let title = "Pushed main to all remotes";
        let (_, offers) = self.noticed(title).await?;
        same("The notice after a push to every remote", &offers, &vec![LOCALLY.to_owned()])?;
        let seen = self.read_from_notice(&atlas, title).await?;
        same("The commits sent to every remote", &seen.commits, &vec![noted])?;
        self.read_closed().await
    }

    async fn push_a_trunk_first(&mut self, dir: &Path) -> Result<()> {
        let atlas = Self::sheet(dir, "trunk", Remote::Absent)?;
        atlas.git(&["checkout", "-qf", "main"])?;
        let bare = atlas.root.with_file_name("trunk.git");
        atlas.git(&["init", "-q", "--bare", utf8(&bare)?])?;
        atlas.git(&["remote", "add", "origin", utf8(&bare)?])?;
        self.open(&atlas.root)?;
        let root = atlas.root.clone();
        self.until("the atlas open on main", move |tab| {
            tab.repo.as_ref().is_some_and(|repo| repo.root == root) && tab.ui.branch == "main" && tab.ui.refs.oid_of(&local("main")).is_some()
        })
        .await?;
        self.action(Action::Publish(publish::Action::PushBranch))?;
        self.until("the first push of main ready to send", |tab| tab.ui.publish.branch_open() && !tab.ui.publish.working).await?;
        self.action(Action::Publish(publish::Action::SubmitPush))?;
        let (_, offers) = self.noticed("main now tracks origin/main.").await?;
        same("The first push of main", &atlas.git(&["--git-dir", utf8(&bare)?, "rev-parse", "main"])?.trim().to_owned(), &atlas.id("main")?)?;
        same("The notice after the first push of main", &offers, &Vec::new())
    }

    async fn read_one(&mut self, oid: &str) -> Result<Seen> {
        self.select_commit(oid).await?;
        self.choose(&Target::Commit(oid.to_owned()), "commit.read")?;
        self.seen("one commit").await
    }

    async fn pick_each(&mut self, oids: &[&str]) -> Result<Vec<String>> {
        for (index, oid) in oids.iter().enumerate() {
            if index == 0 {
                self.select_commit(oid).await?;
            } else {
                self.action(Action::Compare(compare::Action::Pick { rev: Rev::Commit((*oid).to_owned()), how: How::Toggle }))?;
            }
        }
        let count = oids.len();
        self.until("the commits picked", move |tab| tab.ui.compare.count() == count && compare::picked_commits(&tab.ui).len() == count && !tab.ui.loading_diff()).await?;
        Ok(self.tab.read_with(self.cx, |tab, _| compare::picked_commits(&tab.ui).to_vec())?)
    }

    async fn read_picks(&mut self, oids: &[&str]) -> Result<Seen> {
        let picked = self.pick_each(oids).await?;
        self.choose(&Target::Commits(picked), "commits.read")?;
        self.seen("the picked commits").await
    }

    fn picks_row(&mut self) -> Result<Option<String>> {
        Ok(self.tab.read_with(self.cx, |tab, cx| {
            let target = match &tab.ui.selection {
                Some(Selection::Commit(oid)) => Target::Commit(oid.clone()),
                _ => Target::Commits(compare::picked_commits(&tab.ui).to_vec()),
            };
            crate::commands::menu(&tab.ui, &target, cx).into_iter().find(|entry| entry.id == "commits.read").map(|entry| entry.title)
        })?)
    }

    pub(super) fn reader_menu(&mut self, id: &str) -> Result<commands::Entry> {
        self.action(Action::Menu(Some(view::Menu::Reader)))?;
        let entry = self.tab.read_with(self.cx, |tab, cx| {
            commands::entries_of(&tab.ui, &view::Menu::Reader, cx).into_iter().find(|entry| entry.id == id)
        })?;
        entry.ok_or_else(|| format!("Reader did not offer {id}").into())
    }

    async fn read_the_commits_picked(&mut self, dir: &Path) -> Result<()> {
        self.start("RDR02");
        let atlas = self.atlas(dir, "picked", Remote::Absent).await?;
        let before = kept(&atlas)?;
        let (mark, pages) = (crate::activity::newest(), crate::handoff::opened().len());
        let seen = self.read_one(&atlas.labels).await?;
        same("One commit", &seen.commits, &vec![atlas.labels.clone()])?;
        same("One commit's files", &seen.files, &changed(&atlas, &atlas.metres, &atlas.labels)?)?;
        let whole = atlas.git(&["log", "-1", "--format=%B", &atlas.labels])?;
        let (subject, body) = whole.split_once("\n\n").ok_or("The fixture's message has no body")?;
        same("The whole message", &seen.words, &(subject.to_owned(), body.trim_end().to_owned()))?;
        self.read_closed().await?;
        let held = atlas.labels.clone();
        self.until("the commit still selected", move |tab| tab.ui.selection == Some(Selection::Commit(held.clone()))).await?;

        let seen = self.read_picks(&[&atlas.metres, &atlas.labels]).await?;
        same("Two neighbours", &seen.commits, &vec![atlas.metres.clone(), atlas.labels.clone()])?;
        same("What two neighbours change", &seen.files, &changed(&atlas, &atlas.lines, &atlas.labels)?)?;
        self.read_closed().await?;
        self.until("both picks kept", |tab| tab.ui.compare.count() == 2).await?;

        let chain = [&atlas.guide, &atlas.lines, &atlas.labels, &atlas.metres].map(String::as_str);
        let seen = self.read_picks(&chain).await?;
        same("A chain", &seen.commits, &between(&atlas, &atlas.start, &atlas.guide)?)?;
        same("What a chain changes", &seen.files, &changed(&atlas, &atlas.start, &atlas.guide)?)?;
        self.read_closed().await?;

        let seen = self.read_picks(&[&atlas.guide, &atlas.cache, &atlas.metres]).await?;
        let mut wanted = between(&atlas, &atlas.start, FEATURE)?;
        wanted.retain(|oid| *oid == atlas.metres || *oid == atlas.guide);
        same("How many separate commits", &seen.commits.len(), &3)?;
        let rest: Vec<String> = seen.commits.iter().filter(|oid| **oid != atlas.cache).cloned().collect();
        same("The order of separate commits", &rest, &wanted)?;
        same("The note on separate commits", &seen.notes, &vec![compare::NO_COMBINED_CHANGE.to_owned()])?;
        for oid in &seen.commits {
            self.read_action(Read::Commit(oid.clone()))?;
            let one = self.seen("one of the separate commits").await?;
            same("A separate commit's files", &one.files, &changed(&atlas, &format!("{oid}^"), oid)?)?;
        }
        self.read_closed().await?;
        self.nothing_sent_since(mark, pages)?;
        same("The repository after reading", &kept(&atlas)?, &before)?;

        self.buttons_open_what_is_selected(&atlas).await?;
        self.read_picks_a_filter_hides(&atlas).await?;
        self.pass();
        Ok(())
    }

    async fn pick_changes_too(&mut self, oids: &[&str]) -> Result<()> {
        let count = oids.len();
        match oids {
            [one] => self.select_commit(one).await?,
            _ => drop(self.pick_each(oids).await?),
        }
        self.action(Action::Compare(compare::Action::Pick { rev: Rev::WorkingTree, how: How::Toggle }))?;
        self.until("the uncommitted changes picked too", move |tab| {
            tab.ui.compare.count() == count && tab.ui.compare.picks_working_tree() && !tab.ui.loading_diff()
        })
        .await
    }

    fn picked_scope(&mut self) -> Result<Option<(String, std::result::Result<Scope, String>)>> {
        Ok(self.tab.read_with(self.cx, |tab, _| picked_offer(&tab.ui).map(|offer| (offer.label, offer.scope)))?)
    }

    async fn buttons_open_what_is_selected(&mut self, atlas: &Atlas) -> Result<()> {
        self.select_commit(&atlas.labels).await?;
        let one = self.tab.read_with(self.cx, |tab, _| commit_offer(&tab.ui, &atlas.labels).scope)?;
        same("The button on one commit", &one, &Ok(Scope::Commit(atlas.labels.clone())))?;
        same("The button for picks with one commit selected", &self.picked_scope()?, &None)?;
        let disabled = self.reader_menu("commits.read")?;
        if disabled.action.is_some() || !disabled.disabled.is_some_and(|hint| hint.contains("Shift-click")) {
            return Err("Reader did not explain how to select a range".into());
        }
        self.key("escape")?;
        let three = [&atlas.labels, &atlas.guide, &atlas.cache];
        self.pick_each(&three.map(String::as_str)).await?;
        let picks = Scope::Commits(three.into_iter().cloned().collect());
        same("The button on three picks", &self.picked_scope()?, &Some((PICKED.to_owned(), Ok(picks.clone()))))?;
        let row = self.reader_menu("commits.read")?;
        self.action(row.action.ok_or("Reader refused three selected commits")?)?;
        self.seen("three picks from the Reader menu").await?;
        same("Picks opened by Reader", &self.tab.read_with(self.cx, |tab, _| tab.ui.reader.scope().cloned())?, &Some(picks))?;
        self.read_closed().await?;

        let refused = "Your uncommitted changes are part of this selection. Only commits can be read here, so pick commits alone.".to_owned();
        self.pick_changes_too(&[&atlas.labels]).await?;
        same("The button on a commit and the changes", &self.picked_scope()?, &Some((PICKED.to_owned(), Err(refused.clone()))))?;
        self.pick_changes_too(&[&atlas.labels, &atlas.guide]).await?;
        same("The button on two commits and the changes", &self.picked_scope()?, &Some((PICKED.to_owned(), Err(refused.clone()))))?;
        same("Reader with the changes selected", &self.reader_menu("commits.read")?.disabled, &Some(refused.clone()))?;
        self.key("escape")?;
        let reason = self.tab.read_with(self.cx, |tab, cx| {
            let target = Target::Commits(compare::picked_commits(&tab.ui).to_vec());
            commands::menu(&tab.ui, &target, cx).into_iter().find(|entry| entry.id == "commits.read").map(|entry| entry.disabled)
        })?;
        same("The command on two commits and the changes", &reason, &Some(Some(refused)))
    }

    async fn hide_main(&mut self, atlas: &Atlas) -> Result<()> {
        self.action(Action::GraphView(graph_view::Action::Hide("refs/heads/main".into())))?;
        let cache = atlas.cache.clone();
        self.until("main hidden", move |tab| tab.ui.graph_view.filtered() && !tab.ui.history.is_empty() && !tab.ui.history.iter().any(|row| row.oid == cache))
            .await
    }

    async fn show_main(&mut self, atlas: &Atlas) -> Result<()> {
        self.action(Action::GraphView(graph_view::Action::Clear))?;
        let cache = atlas.cache.clone();
        self.until("main shown", move |tab| !tab.ui.graph_view.filtered() && tab.ui.history.iter().any(|row| row.oid == cache)).await
    }

    async fn read_picks_a_filter_hides(&mut self, atlas: &Atlas) -> Result<()> {
        let hidden = "3 selected commits, 1 not shown in the graph".to_owned();
        self.pick_each(&[&atlas.labels, &atlas.guide, &atlas.cache]).await?;
        same("The command with every pick shown", &self.picks_row()?, &Some(PICKED.to_owned()))?;
        self.hide_main(atlas).await?;
        self.until("Compare keeps the picks still shown", |tab| tab.ui.compare.count() == 2 && !tab.ui.loading_diff()).await?;
        let compared = self.tab.read_with(self.cx, |tab, _| compare::picked_commits(&tab.ui).to_vec())?;
        if compared.len() != 2 || compared.contains(&atlas.cache) {
            return Err(format!("Compare holds {compared:?} after the filter hid main").into());
        }
        same("The command with a pick hidden", &self.picks_row()?, &Some(format!("Read {hidden}")))?;
        self.choose(&Target::Commits(compared), "commits.read")?;
        let seen = self.seen("every pick, one of them hidden").await?;
        same("The title with a pick hidden", &seen.title, &hidden)?;
        let wanted: std::collections::BTreeSet<&String> = [&atlas.labels, &atlas.guide, &atlas.cache].into();
        same("The commits with a pick hidden", &seen.commits.iter().collect(), &wanted)?;
        self.read_action(Read::Commit(atlas.cache.clone()))?;
        let one = self.seen("the hidden pick").await?;
        same("The hidden pick's files", &one.files, &changed(atlas, &atlas.lines, &atlas.cache)?)?;
        self.read_closed().await?;

        self.action(Action::Compare(compare::Action::Pick { rev: Rev::Commit(atlas.metres.clone()), how: How::Toggle }))?;
        self.until("another commit picked", |tab| tab.ui.compare.count() == 3 && compare::picked_commits(&tab.ui).len() == 3).await?;
        same("The command after the picks changed", &self.picks_row()?, &Some(PICKED.to_owned()))?;
        self.show_main(atlas).await?;

        self.pick_each(&[&atlas.guide, &atlas.cache]).await?;
        self.hide_main(atlas).await?;
        let guide = atlas.guide.clone();
        self.until("one pick left as the selected commit", move |tab| tab.ui.selection == Some(Selection::Commit(guide.clone()))).await?;
        same("The command with one pick left", &self.picks_row()?, &Some("Read 2 selected commits, 1 not shown in the graph".to_owned()))?;
        self.action(Action::Select(Selection::Changes))?;
        self.until("the changes selected", |tab| tab.ui.selection == Some(Selection::Changes) && !tab.ui.loading_diff()).await?;
        self.select_commit(&atlas.guide).await?;
        same("The command after the picks were left", &self.picks_row()?, &None)?;
        self.show_main(atlas).await?;

        let aged = atlas.commit(61, &[&atlas.cache], &[Edit::write("docs/cache.md", "Keep the newest 64 tiles.\n")], "Say which tiles are kept")?;
        atlas.branch("main", &aged)?;
        self.tip_listed("main", &aged).await?;
        self.pick_each(&[&atlas.cache, &aged]).await?;
        self.hide_main(atlas).await?;
        self.until("every pick hidden", |tab| tab.ui.compare.count() == 0 && !tab.ui.loading_diff()).await?;
        let both = Scope::Commits([atlas.cache.clone(), aged.clone()].into());
        same("The button with every pick hidden", &self.picked_scope()?, &Some(("Read 2 commits, 2 not shown".to_owned(), Ok(both))))?;
        let hidden = "2 selected commits, 2 not shown in the graph";
        self.palette_choose("read selected commits", |row| row.title == format!("Read {hidden}")).await?;
        let seen = self.seen("two picks, both hidden").await?;
        same("The title with every pick hidden", &seen.title, &hidden.to_owned())?;
        same("The commits with every pick hidden", &seen.commits, &vec![atlas.cache.clone(), aged])?;
        self.read_closed().await?;
        self.show_main(atlas).await
    }

    async fn read_merges_moves_and_missing_objects(&mut self, dir: &Path) -> Result<()> {
        self.start("RDR03");
        let atlas = Self::sheet(dir, "history", Remote::Plain)?;
        let [_, merge] = atlas.merged()?;
        let [added, reverted] = atlas.reverted()?;
        let (renamed, deleted, assets, imported) = (atlas.renamed()?, atlas.deleted()?, atlas.assets()?, atlas.imported()?);
        let quiet = atlas.empty()?;
        let long = (0..90_000).map(|row| format!("{row},0,328\n")).collect::<String>();
        let survey = atlas.commit(70, &[&atlas.lines], &[Edit::write("survey.csv", long)], "Import every height")?;
        atlas.branch("survey/heights", &survey)?;
        self.open_atlas(&atlas).await?;
        let before = kept(&atlas)?;
        let (mark, pages) = (crate::activity::newest(), crate::handoff::opened().len());

        let seen = self.read_one(&merge).await?;
        same("What a merge brings to its first parent", &seen.files, &changed(&atlas, &format!("{merge}^1"), &merge)?)?;
        let basis = format!("This is a merge. It is compared with its first parent, {}.", notice::short(&atlas.labels));
        same("The note on a merge", &seen.notes, &vec![basis])?;
        self.read_closed().await?;

        let seen = self.read_one(&quiet).await?;
        let words = (seen.words.0, seen.files, seen.blank);
        same("A commit that changes no files", &words, &("Record the survey date".to_owned(), Vec::new(), Some("This commit changes no files".to_owned())))?;
        self.read_closed().await?;

        self.choose(&local("feature/shading"), "branch.read")?;
        let seen = self.seen("a branch whose changes cancel out").await?;
        same("The commits that cancel out", &seen.commits, &vec![added.clone(), reverted])?;
        same("The files that cancel out", &(seen.files, seen.blank), &(Vec::new(), Some("No net file changes".to_owned())))?;
        self.read_action(Read::ReadFirst)?;
        let seen = self.seen("the commit that was reverted").await?;
        let at = self.tab.read_with(self.cx, |tab, _| tab.ui.reader.at().cloned())?;
        same("The first of the commits that cancel out", &at, &Some(At::Commit(added.clone())))?;
        same("The reverted file in its own commit", &seen.files, &vec!["src/shading.rs".to_owned()])?;
        if !self.page_has("+pub fn shade(slope: f32) -> u8 {")? {
            return Err("The reverted file's text is not shown in the commit that added it".into());
        }
        self.read_closed().await?;

        self.read_one(&renamed).await?;
        let from = self.tab.read_with(self.cx, |tab, _| {
            tab.ui.reader.files().iter().map(|file| (file.status.to_owned(), file.path.clone(), file.from.clone())).collect::<Vec<_>>()
        })?;
        same("A renamed file", &from, &vec![("Renamed".to_owned(), "docs/reading a sheet.md".into(), Some("docs/guide.md".into()))])?;
        if !self.page_has("+Fold the sheet along the marked edge.")? {
            return Err("The renamed file does not show the line it gained".into());
        }
        self.read_closed().await?;
        self.read_one(&deleted).await?;
        let gone = String::from_utf8(atlas.bytes(&format!("{deleted}^"), Path::new("tests/contours.rs"))?)?;
        same("A deleted file as it was before", &self.page_text()?, &gone)?;
        for line in gone.lines().filter(|line| !line.is_empty()) {
            if !self.page_has(&format!("-{line}"))? {
                return Err(format!("The deleted file does not show {line:?}").into());
            }
        }
        self.read_closed().await?;

        self.read_each_kind_of_content(&atlas, &assets).await?;
        self.read_one(&survey).await?;
        let cut = self.tab.read_with(self.cx, |tab, _| {
            let page = tab.ui.reader.page()?;
            Some((page.text.as_ref().ok()?.warnings.clone(), page.diff.as_ref().ok()?.warnings.clone()))
        })?;
        let (text, diff) = cut.ok_or("The very long file was not read")?;
        if !text.iter().any(|said| said == crate::file_view::CUT) || !diff.iter().any(|said| said == crate::diff_doc::truncated_text(false)) {
            return Err(format!("A very long file says {text:?}, and its diff says {diff:?}").into());
        }
        self.read_closed().await?;
        self.read_past_the_part_shown(&atlas).await?;

        self.choose(&local("imported/survey"), "branch.read")?;
        let seen = self.seen("a branch with no shared history").await?;
        let unrelated = "imported/survey and origin/main have no commit in common, so there is nowhere to start reading from.";
        same("A branch with no shared history", &seen.problem, &Some(unrelated.to_owned()))?;
        self.read_action(Read::Open(Scope::Branch { branch: FEATURE.into(), base: Base::Suggested }))?;
        let seen = self.seen("the feature branch").await?;
        same("The title against the usual base", &seen.title, &format!("origin/main ← {FEATURE}"))?;
        self.read_action(Read::Base(Base::Ref("refs/heads/imported/survey".into())))?;
        let seen = self.seen("a base with no shared history").await?;
        same("The title of a base that cannot be used", &seen.title, &format!("imported/survey ← {FEATURE}"))?;
        let unrelated = format!("{FEATURE} and imported/survey have no commit in common, so there is nowhere to start reading from.");
        same("A base with no shared history", &seen.problem, &Some(unrelated))?;
        self.choose_turns(&atlas).await?;
        self.read_action(Read::Open(Scope::Branch { branch: "imported/survey".into(), base: Base::Commit(imported) }))?;
        let seen = self.seen("a branch compared with its own tip").await?;
        same("Nothing to read", &(seen.problem, seen.blank), &(None, Some("No commits to read".to_owned())))?;
        self.read_action(Read::ToggleFocus)?;
        self.read_action(Read::ToggleBases)?;
        self.until("the empty page reveals the comparison picker in Focus", |tab| {
            crate::reader::choosing(&tab.ui) && !tab.ui.reader.quiet()
        }).await?;
        self.key("escape")?;
        self.read_closed().await?;
        self.nothing_sent_since(mark, pages)?;
        same("The repository after reading", &kept(&atlas)?, &before)?;

        let listed = atlas.commit(91, &[&atlas.guide], &[], "Convert the heights\n- store metres\n- keep the old field:\n\nLast.")?;
        self.chapters_of_every_kind(&atlas, &[&atlas.start, &merge, &quiet, &renamed, &deleted, &assets, &listed]).await?;
        self.nothing_sent_since(mark, pages)?;
        same("The repository after reading chapters", &kept(&atlas)?, &before)?;

        let shading = atlas.id(&format!("{added}:src/shading.rs"))?;
        self.select_commit(&atlas.lines).await?;
        atlas.lose(&shading)?;
        self.read_action(Read::Open(Scope::Commit(added)))?;
        let seen = self.seen("a commit with a lost file").await?;
        let missing = format!("Could not show src/shading.rs. {} is not in this repository, so it cannot be read.", notice::short(&shading));
        same("A lost file", &seen.problem, &Some(missing))?;
        self.read_action(Read::Open(Scope::Commit(atlas.lines.clone())))?;
        let seen = self.seen("a whole commit after a lost file").await?;
        same("Reading goes on after a lost file", &(seen.problem, seen.commits), &(None, vec![atlas.lines.clone()]))?;
        self.read_closed().await?;
        self.read_a_commit_without_its_files(&atlas).await?;
        self.read_without_a_net_result(&atlas).await?;
        self.read_once_the_refs_are_mended(dir).await?;
        self.pass();
        Ok(())
    }

    async fn read_each_kind_of_content(&mut self, atlas: &Atlas, assets: &str) -> Result<()> {
        self.read_one(assets).await?;
        let short = notice::short(&atlas.start).to_owned();
        let kinds: [(&str, Option<&str>, Option<String>); 5] = [
            ("assets/hills.terrain", Some("Git LFS"), Some("LFS object".to_owned())),
            ("assets/relief.png", Some("Image"), None),
            ("docs/latest", Some("Symbolic link"), Some("This is a symbolic link to guide.md.".to_owned())),
            ("scripts/survey.sh", None, None),
            ("vendor/projection", Some("Submodule"), Some(format!("This is a submodule at {short}."))),
        ];
        for (path, kind, words) in kinds {
            self.read_action(Read::File(path.into()))?;
            let seen = self.seen(path).await?;
            let named = self.tab.read_with(self.cx, |tab, _| tab.ui.reader.page().and_then(|page| page.kind))?;
            same(&format!("The kind of {path}"), &named, &kind)?;
            let said = seen.blank.unwrap_or_default();
            if words.as_ref().is_some_and(|words| !said.starts_with(words)) {
                return Err(format!("{path} reads as {said:?}").into());
            }
        }
        self.read_action(Read::File("assets/relief.png".into()))?;
        self.until("the picture drawn", |tab| tab.ui.images.reader.as_ref().is_some_and(|held| held.picture(1).is_some())).await?;
        self.read_closed().await
    }

    async fn read_without_a_net_result(&mut self, atlas: &Atlas) -> Result<()> {
        let tree = atlas.id(&format!("{}^{{tree}}", atlas.guide))?;
        let commits = between(atlas, "origin/main", FEATURE)?;
        atlas.lose(&tree)?;
        self.read_action(Read::Open(Scope::Branch { branch: FEATURE.into(), base: Base::Suggested }))?;
        let seen = self.seen("a branch that lost the tree it ends with").await?;
        let missing = format!("{} is not in this repository, so it cannot be read.", notice::short(&tree));
        same("The commits without their net result", &seen.commits, &commits)?;
        if !seen.problem.as_ref().is_some_and(|said| said.contains(&missing) && said.contains("Each commit can still be read")) {
            return Err(format!("A lost net result reads as {:?}", seen.problem).into());
        }
        self.read_action(Read::ReadFirst)?;
        let seen = self.seen("the first commit of that branch").await?;
        same("The files of the first commit", &(seen.files, seen.problem), &(changed(atlas, &atlas.lines, &atlas.metres)?, None))?;
        self.read_closed().await
    }

    async fn choose_turns(&mut self, atlas: &Atlas) -> Result<()> {
        self.read_action(Read::Base(Base::Suggested))?;
        self.seen("the usual base again").await?;
        self.read_action(Read::Commit(atlas.metres.clone()))?;
        self.seen("the first commit").await?;
        self.read_action(Read::File("src/contours.rs".into()))?;
        self.seen("the file both commits change").await?;
        self.read_action(Read::Commit(atlas.labels.clone()))?;
        let stale = self.tab.read_with(self.cx, |tab, _| tab.ui.reader.doc().is_some())?;
        same("An earlier patch under a commit still being read", &stale, &false)?;
        self.seen("the second commit").await?;
        same("The file kept from one commit to the next", &self.chosen_file()?, &Some("src/contours.rs".to_owned()))
    }

    async fn read_a_commit_without_its_files(&mut self, atlas: &Atlas) -> Result<()> {
        let tree = atlas.id(&format!("{}^{{tree}}", atlas.labels))?;
        let whole = atlas.git(&["log", "-1", "--format=%B", &atlas.labels])?;
        let (subject, body) = whole.split_once("\n\n").ok_or("The fixture's message has no body")?;
        let words = (subject.to_owned(), body.trim_end().to_owned());
        atlas.lose(&tree)?;
        let branch = Scope::Branch { branch: FEATURE.into(), base: Base::Suggested };
        let missing = format!(
            "Could not list the files of commit {}. {} is not in this repository, so it cannot be read.",
            notice::short(&atlas.labels),
            notice::short(&tree)
        );
        self.read_action(Read::Open(branch))?;
        self.seen("the commit read last, now without its tree").await?;
        let at = self.tab.read_with(self.cx, |tab, _| tab.ui.reader.at().cloned())?;
        same("The commit a branch is opened at again", &at, &Some(At::Commit(atlas.labels.clone())))?;
        self.read_action(Read::Together)?;
        let together = self.seen("a branch that lost the tree of one commit").await?;
        self.landed("the changes of that branch").await?;
        if self.steps()?.1 == 0 {
            return Err("The first file of the branch has no change to step to".into());
        }
        self.read_action(Read::Commit(atlas.labels.clone()))?;
        let seen = self.seen("the commit that lost its tree").await?;
        same("A commit without its files", &(seen.words, seen.files, seen.problem), &(words.clone(), Vec::new(), Some(missing.clone())))?;
        self.landed("the commit without its files").await?;
        same("The changes of a commit without its files", &self.steps()?, &(None, 0))?;
        self.read_action(Read::NextChange(true))?;
        self.landed("the same commit after Next change").await?;
        same("Where a commit without its files is read", &(self.top()?.0, self.laid()?.rows), &(0., 0))?;
        self.read_action(Read::Together)?;
        let seen = self.seen("the branch after the lost tree").await?;
        same("The branch after a lost tree", &(seen.files, seen.problem), &(together.files, None))?;
        self.chapter_without_its_files(atlas, &tree).await?;
        self.read_action(Read::Open(Scope::Commit(atlas.labels.clone())))?;
        let seen = self.seen("the same commit alone").await?;
        same("A commit read alone without its files", &(seen.words, seen.problem), &(words, Some(missing)))?;
        self.read_closed().await
    }

    async fn read_once_the_refs_are_mended(&mut self, dir: &Path) -> Result<()> {
        let atlas = Self::sheet(dir, "broken", Remote::Plain)?;
        let broken = atlas.root.join(".git/refs/heads/broken");
        fs::write(&broken, "0123456789abcdef0123456789abcdef01234567\n")?;
        self.open(&atlas.root)?;
        let root = atlas.root.clone();
        self.until("the atlas open with a broken ref", move |tab| {
            tab.repo.as_ref().is_some_and(|repo| repo.root == root) && tab.ui.branch == FEATURE && tab.ui.notice_text().contains("missing object")
        })
        .await?;
        self.palette_choose("read changes locally", |row| row.id == "branch.read").await?;
        let seen = self.seen("a branch while the refs cannot be listed").await?;
        if seen.problem.is_none() || seen.title != FEATURE {
            return Err(format!("With a broken ref, the branch reads as {seen:?}").into());
        }
        fs::remove_file(broken)?;
        self.read_action(Read::Retry)?;
        let seen = self.seen("the branch once the refs are listed").await?;
        same("The commits once the refs are listed", &(seen.problem, seen.commits), &(None, between(&atlas, "origin/main", FEATURE)?))?;
        self.read_closed().await
    }

    fn choose_reader_branch(&mut self, name: &str) -> Result<()> {
        self.tab.update(self.cx, |tab, _, cx| tab.ui.reader.filter_bases(name, cx))?;
        self.key("enter")
    }

    async fn reader_from_toolbar(&mut self, atlas: &Atlas) -> Result<()> {
        let before = kept(atlas)?;
        self.reader_menu("branch.read")?;
        self.key("down")?;
        self.key("enter")?;
        let seen = self.seen("the current branch from the Reader menu").await?;
        same("The current branch", &seen.commits, &between(atlas, "origin/main", FEATURE)?)?;
        self.read_closed().await?;

        self.reader_menu("reader.compare")?;
        self.key("down")?;
        self.key("down")?;
        self.key("enter")?;
        self.until("choosing a base before opening Reader", |tab| crate::reader::choosing(&tab.ui) && !tab.ui.reader.open()).await?;
        self.choose_reader_branch("main")?;
        let seen = self.seen("the current branch against main").await?;
        same("The base chosen up front", &seen.title, &format!("main ← {FEATURE}"))?;
        self.read_closed().await?;

        self.palette_choose("compare branches", |row| row.id == "reader.compare").await?;
        self.until("the comparison picker from the palette", |tab| crate::reader::choosing(&tab.ui)).await?;
        self.key("escape")?;
        self.until("back to the graph", |tab| !crate::reader::choosing(&tab.ui) && !tab.ui.reader.open()).await?;
        self.read_action(Read::Compare(None))?;
        self.choose_reader_branch("main")?;
        self.choose_reader_branch(FEATURE)?;
        let seen = self.seen("the other branch against the current one").await?;
        same("The reversed comparison", &seen.title, &format!("{FEATURE} ← main"))?;
        same("Only commits added by main", &seen.commits, &between(atlas, FEATURE, "main")?)?;
        self.read_closed().await?;
        same("Comparing without a checkout", &kept(atlas)?, &before)
    }

    async fn read_with_the_keyboard(&mut self, dir: &Path) -> Result<()> {
        self.start("RDR04");
        let atlas = Self::sheet(dir, "keyboard", Remote::Plain)?;
        // Both pickers must find main ahead of a full page of partial matches.
        for i in 0..12 {
            atlas.branch(&format!("archive/{i}-main"), &atlas.lines)?;
        }
        self.open_atlas(&atlas).await?;
        self.reader_from_toolbar(&atlas).await?;
        let (sidebar, panel) = self.tab.read_with(self.cx, |tab, _| (tab.ui.sidebar_hidden, tab.ui.panel_hidden))?;
        self.palette_choose("read changes", |row| row.title == "Read current branch").await?;
        let seen = self.seen("the branch from the command palette").await?;
        let wanted = changed(&atlas, &atlas.lines, FEATURE)?;
        same("The files to move through", &seen.files, &wanted)?;
        same("The first file", &self.chosen_file()?, &wanted.first().cloned())?;
        self.key("left")?;
        self.key("down")?;
        self.seen("the next file").await?;
        same("The file after Down", &self.chosen_file()?, &wanted.get(1).cloned())?;
        self.action(Action::Navigate(navigate::Action::Last))?;
        self.seen("the last file").await?;
        same("The last file", &self.chosen_file()?, &wanted.last().cloned())?;
        self.read_action(Read::Commit(atlas.metres.clone()))?;
        self.seen("a commit chosen from the list").await?;
        self.key("down")?;
        self.seen("the commit below the chosen one").await?;
        let at = self.tab.read_with(self.cx, |tab, _| tab.ui.reader.at().cloned())?;
        same("Down after choosing a commit", &at, &Some(At::Commit(atlas.labels.clone())))?;
        self.read_action(Read::Together)?;
        self.seen("all changes together").await?;
        self.key("right")?;
        self.key("left")?;
        self.key("down")?;
        let seen = self.seen("the first commit").await?;
        let at = self.tab.read_with(self.cx, |tab, _| tab.ui.reader.at().cloned())?;
        same("The commit after Down", &at, &Some(At::Commit(atlas.metres.clone())))?;
        same("That commit's files", &seen.files, &changed(&atlas, &atlas.lines, &atlas.metres)?)?;

        self.action(Action::ToggleSidebar)?;
        self.action(Action::TogglePanel)?;
        let layout = self.tab.read_with(self.cx, |tab, _| (tab.ui.sidebar_hidden, tab.ui.panel_hidden))?;
        same("The side panels while reading", &layout, &(sidebar, panel))?;
        self.read_action(Read::ToggleBases)?;
        self.until("the base list open", |tab| crate::reader::choosing(&tab.ui)).await?;
        self.tab.update(self.cx, |tab, _, cx| tab.ui.reader.filter_bases("main", cx))?;
        self.key("enter")?;
        self.until("the first base that matches chosen", |tab| !crate::reader::choosing(&tab.ui)).await?;
        let seen = self.seen("the branch compared with main").await?;
        same("The title after choosing a base", &seen.title, &format!("main ← {FEATURE}"))?;
        self.read_action(Read::ToggleBases)?;
        self.until("the base list open again", |tab| crate::reader::choosing(&tab.ui)).await?;
        self.key("escape")?;
        self.until("only the base list closed", |tab| !crate::reader::choosing(&tab.ui) && tab.ui.reader.open()).await?;
        self.key("escape")?;
        self.until("Reader closed by Escape", |tab| !tab.ui.reader.open()).await?;
        let layout = self.tab.read_with(self.cx, |tab, _| (tab.ui.sidebar_hidden, tab.ui.panel_hidden))?;
        same("The side panels after reading", &layout, &(sidebar, panel))?;

        let tabs = self.tab.tabs(self.cx)?;
        self.choose(&local(FEATURE), "branch.read")?;
        self.seen("the branch again").await?;
        self.key("cmd-w")?;
        self.until("Reader closed by Command W", |tab| !tab.ui.reader.open() && tab.repo.is_some()).await?;
        same("The tabs after Command W", &self.tab.tabs(self.cx)?, &tabs)?;
        self.commands_leave_or_refuse(&atlas).await?;
        self.read_in_comfort(&atlas).await?;
        self.carry_on_after_a_relaunch(&atlas).await?;
        self.read_the_atlas_through(&atlas).await?;
        self.pass();
        Ok(())
    }

    pub(super) fn line_read(&mut self) -> Result<u32> {
        let spot = self.tab.read_with(self.cx, |tab, _| tab.ui.reader.spot())?;
        Ok(spot.ok_or("Reader has no place in the file")?.0.line)
    }

    pub(super) fn steps(&mut self) -> Result<(Option<usize>, usize)> {
        Ok(self.tab.read_with(self.cx, |tab, _| tab.ui.reader.steps())?)
    }

    pub(super) fn top(&mut self) -> Result<(f32, f32)> {
        Ok(self.tab.read_with(self.cx, |tab, _| tab.ui.reader.top())?)
    }

    pub(super) async fn landed(&mut self, what: &str) -> Result<()> {
        for _ in 0..4 {
            self.seen(what).await?;
        }
        Ok(())
    }

    pub(super) fn ordinary(&mut self) -> Result<(bool, bool, u32, bool, bool, bool, f32)> {
        Ok(self.tab.read_with(self.cx, |tab, _| {
            let (options, face) = (&tab.ui.diff_options, &tab.ui.diff_text.face);
            let panels = (tab.ui.sidebar_hidden, tab.ui.panel_hidden);
            (options.whole_file, options.wrap, face.size, face.numbers, panels.0, panels.1, crate::theme::zoom())
        })?)
    }

    async fn read_in_comfort(&mut self, atlas: &Atlas) -> Result<()> {
        let ridge = |edits: &[(u32, &str)]| -> String {
            let named = |row: u32| edits.iter().find(|(at, _)| *at == row).map_or("as surveyed", |(_, said)| said);
            (1..=400).map(|row| format!("point {row}: {}\n", named(row))).collect()
        };
        let long = (1..=60).map(|part| format!("Part {part} says why the ridge was measured again\nand what was found there.")).collect::<Vec<_>>().join("\n\n");
        let path = "survey/ridge.txt";
        let base = atlas.commit(70, &[&atlas.lines], &[Edit::write(path, ridge(&[]))], "Survey the ridge")?;
        let first = atlas.commit(71, &[&base], &[Edit::write(path, ridge(&[(60, "a cairn")]))], "Mark the cairn\n\nIt stands on the path.")?;
        let source = atlas.commit(72, &[&first], &[Edit::write("survey/source.md", "Surveyed on foot.\n")], "Say where the survey came from")?;
        let last = atlas.commit(73, &[&source], &[Edit::write(path, ridge(&[(60, "a cairn"), (300, "a spring")]))], &format!("Mark the spring\n\n{long}"))?;
        atlas.branch("survey/ridge", &last)?;
        self.tip_listed("survey/ridge", &last).await?;
        let net: Vec<u32> = lines(atlas, &["diff", "--unified=0", &base, &last, "--", path])?
            .iter()
            .filter_map(|line| line.strip_prefix("@@ ")?.split('+').nth(1)?.split([',', ' ']).next()?.parse().ok())
            .collect();
        let ordinary = self.ordinary()?;

        self.read_action(Read::Open(Scope::Branch { branch: "survey/ridge".into(), base: Base::Commit(base.clone()) }))?;
        self.landed("the survey").await?;
        same("The first file to read", &self.chosen_file()?, &Some(path.to_owned()))?;
        same("The net file", &self.page_text()?, &atlas.git(&["show", &format!("{last}:{path}")])?)?;
        same("The first change", &(self.line_read()?, self.steps()?), &(net[0], (Some(0), net.len())))?;
        let place = self.tab.read_with(self.cx, |tab, _| tab.ui.reader.spot())?.map_or(0., |(_, y)| y);
        if place < 100. {
            return Err(format!("The first change is {place} pixels from the top, with no lines above it to read").into());
        }

        let folded = self.top()?.1;
        self.key("m")?;
        self.landed("the whole message").await?;
        let (_, unfolded) = self.top()?;
        let written = atlas.git(&["log", "-1", "--format=%b", &last])?.trim_end().lines().count();
        if unfolded - folded < written as f32 * 16. {
            return Err(format!("A message of {written} lines adds {} pixels to the page", unfolded - folded).into());
        }
        same("The line being read while the message unfolds", &self.line_read()?, &net[0])?;
        self.key("home")?;
        self.landed("the top of the message").await?;
        self.key("pagedown")?;
        self.landed("more of the message").await?;
        let (top, head) = self.top()?;
        if top <= 136. || top >= head {
            return Err(format!("Page Down moved the message to {top} of {head}").into());
        }
        self.key("m")?;
        self.landed("the message folded").await?;

        self.key("alt-down")?;
        self.key("alt-down")?;
        self.landed("the last change").await?;
        same("The last change", &(self.line_read()?, self.steps()?), &(net[1], (Some(1), net.len())))?;
        let before = self.top()?;
        self.key("v")?;
        self.landed("the same change in the diff").await?;
        let view = self.tab.read_with(self.cx, |tab, _| tab.ui.reader.view())?;
        same("The change in the diff", &(view, self.line_read()?), &(Some(View::Diff), net[1]))?;
        self.key("v")?;
        self.landed("the same change in the file").await?;
        let view = self.tab.read_with(self.cx, |tab, _| tab.ui.reader.view())?;
        same("The change back in the file", &(view, self.line_read()?, self.top()?), &(Some(View::File), net[1], before))?;

        self.key("alt-right")?;
        self.landed("the next file").await?;
        same("The next file", &self.chosen_file()?, &Some("survey/source.md".to_owned()))?;
        self.key("alt-right")?;
        self.landed("the last file still").await?;
        same("The file after the last", &self.chosen_file()?, &Some("survey/source.md".to_owned()))?;
        self.key("alt-left")?;
        self.landed("the file before it").await?;
        self.read_action(Read::NextChange(true))?;
        self.landed("the last change again").await?;

        let before = self.top()?;
        let touches = lines(atlas, &["log", "--format=%H", &format!("{base}..{last}"), "--", path])?;
        for oid in &touches {
            self.key("[")?;
            self.landed("an earlier revision").await?;
            let at = self.tab.read_with(self.cx, |tab, _| tab.ui.reader.at().cloned())?;
            same("The earlier revision", &at, &Some(At::Commit(oid.clone())))?;
            same("The file at an earlier revision", &self.page_text()?, &atlas.git(&["show", &format!("{oid}:{path}")])?)?;
        }
        let words = self.seen("the first revision").await?.words;
        same("The message of the first revision", &words, &("Mark the cairn".to_owned(), "It stands on the path.".to_owned()))?;
        self.key("]")?;
        self.landed("the later revision").await?;
        let at = self.tab.read_with(self.cx, |tab, _| tab.ui.reader.at().cloned())?;
        same("The later revision", &at, &Some(At::Commit(last.clone())))?;
        self.key("a")?;
        self.landed("the net result again").await?;
        let at = self.tab.read_with(self.cx, |tab, _| tab.ui.reader.at().cloned())?;
        same("The net result after the revisions", &(at, self.line_read()?, self.top()?), &(Some(At::Together), net[1], before))?;
        self.tab.update(self.cx, |tab, window, cx| crate::view::focus(&tab.ui, window, cx))?;
        let (toolbar, fold) = (8, 1);
        for _ in 0..toolbar + fold + 1 {
            self.key("tab")?;
        }
        self.key("enter")?;
        self.landed("the earlier commit chosen with Tab").await?;
        let at = self.tab.read_with(self.cx, |tab, _| tab.ui.reader.at().cloned())?;
        same("The earlier commit chosen with Tab", &at, &touches.last().cloned().map(At::Commit))?;
        self.key("a")?;
        self.landed("the net result after Tab").await?;
        same("The net result after Tab", &(self.line_read()?, self.top()?), &(net[1], before))?;

        self.look_at_another_commit(&source, net[1]).await?;
        self.cross_twice_before_a_frame(net[1]).await?;
        self.read_from_the_message(&last, path, net[1]).await?;
        self.copy_while_reading(atlas, &format!("{last}:{path}")).await?;
        self.find_while_reading(net[1]).await?;
        self.read_with_less_around_it(&last).await?;

        self.key("alt-down")?;
        self.key("alt-down")?;
        self.landed("the last change once more").await?;
        let before = self.tab.read_with(self.cx, |tab, _| tab.ui.reader.spot())?;
        let moved = [(10, "a hut"), (60, "a cairn"), (300, "a spring")];
        let hut = atlas.commit(74, &[&last], &[Edit::write(path, ridge(&moved))], &format!("Mark the hut\n\n{long}"))?;
        atlas.branch("survey/ridge", &hut)?;
        self.tip_listed("survey/ridge", &hut).await?;
        let tip = hut.clone();
        self.until("the longer survey", move |tab| {
            tab.ui.reader.settled() && tab.ui.reader.resolved().is_some_and(|found| found.commits.last() == Some(&tip))
        })
        .await?;
        self.landed("the longer survey").await?;
        same("The file once the branch moved", &self.page_text()?, &atlas.git(&["show", &format!("{hut}:{path}")])?)?;
        let after = self.tab.read_with(self.cx, |tab, _| tab.ui.reader.spot())?;
        if after != before || before.is_none_or(|(place, _)| place.line != 300) {
            return Err(format!("Once the branch moved, the place read went from {before:?} to {after:?}").into());
        }
        same("The ordinary diff after reading", &self.ordinary()?, &ordinary)?;
        self.read_closed().await
    }

    async fn copy_while_reading(&mut self, atlas: &Atlas, file: &str) -> Result<()> {
        let saved = self.cx.update(|cx| cx.read_from_clipboard());
        self.key("cmd-a")?;
        self.key("cmd-c")?;
        self.seen("the file copied").await?;
        let copied = self.cx.update(|cx| cx.read_from_clipboard().and_then(|item| item.text()));
        self.cx.update(|cx| cx.write_to_clipboard(saved.unwrap_or_else(|| gpui::ClipboardItem::new_string(String::new()))));
        let whole = atlas.git(&["show", file])?;
        same("The copied file", &copied.map(|text| text + "\n"), &Some(whole.clone()))?;
        self.copy_two_lines(&whole).await?;
        self.key("escape")?;
        self.until("the selection cleared and Reader open", |tab| crate::diff_select::current(&tab.ui).is_none() && tab.ui.reader.open()).await
    }

    async fn copy_two_lines(&mut self, whole: &str) -> Result<()> {
        use crate::diff_select::{Action as Text, Column, Edge, Spot};
        let rows: Vec<&str> = whole.lines().collect();
        let saved = self.cx.update(|cx| cx.read_from_clipboard());
        self.action(Action::Text(Text::Press { column: Column::Reader, spot: Spot { row: 298, at: 6 }, clicks: 1, extend: false }))?;
        self.action(Action::Text(Text::DragTo { spot: Spot { row: 299, at: 5 }, edge: Edge::Inside }))?;
        self.action(Action::Text(Text::Release))?;
        self.key("cmd-c")?;
        self.seen("two lines copied").await?;
        let copied = self.cx.update(|cx| cx.read_from_clipboard().and_then(|item| item.text()));
        self.cx.update(|cx| cx.write_to_clipboard(saved.unwrap_or_else(|| gpui::ClipboardItem::new_string(String::new()))));
        same("Text dragged over in the file", &copied, &Some(format!("{}\n{}", &rows[298][6..], &rows[299][..5])))
    }

    fn laid(&mut self) -> Result<Laid> {
        self.tab.read_with(self.cx, |tab, _| tab.ui.reader.laid())?.ok_or_else(|| "Reader is not open".into())
    }

    pub(super) fn about(&mut self) -> Result<String> {
        Ok(self.tab.read_with(self.cx, |tab, _| tab.ui.reader.about())?.unwrap_or_default())
    }

    fn counted(&mut self) -> Result<String> {
        Ok(self.tab.read_with(self.cx, |tab, _| tab.ui.reader.counted())?.unwrap_or_default())
    }

    async fn read_past_the_part_shown(&mut self, atlas: &Atlas) -> Result<()> {
        let row = |row: u32| format!("{row},0,328\n");
        let long = (1..=120_000).map(row).collect::<String>();
        let edited = long.replacen(&row(110_001), "110001,1,328\n", 1);
        let before = atlas.commit(71, &[&atlas.lines], &[Edit::write("heights.csv", long)], "Import the heights")?;
        let after = atlas.commit(72, &[&before], &[Edit::write("heights.csv", edited)], "Correct one height")?;
        self.read_action(Read::Open(Scope::Commit(after)))?;
        self.landed("a file changed past the part shown").await?;
        same("The changes in the part shown", &(self.steps()?, self.counted()?), &((None, 0), "No changes in this part".to_owned()))?;
        self.read_action(Read::Show(View::Diff))?;
        self.landed("the diff of that file").await?;
        same("The change in its diff", &(self.steps()?.1, self.counted()?), &(1, "Change 1 of 1".to_owned()))?;
        self.read_closed().await
    }

    async fn look_at_another_commit(&mut self, other: &str, line: u32) -> Result<()> {
        let before = (self.chosen_file()?, self.line_read()?, self.top()?);
        same("The line read before another commit", &before.1, &line)?;
        self.read_action(Read::Commit(other.to_owned()))?;
        self.landed("a commit that leaves this file alone").await?;
        same("The file of the other commit", &self.chosen_file()?, &Some("survey/source.md".to_owned()))?;
        same("What the other commit is called", &self.about()?, &format!("Commit {} · 2 of 3 · Say where the survey came from", notice::short(other)))?;
        self.read_action(Read::Together)?;
        self.landed("all changes after another commit").await?;
        same("The place after another commit", &(self.chosen_file()?, self.line_read()?, self.top()?), &before)?;
        self.read_action(Read::Commit(other.to_owned()))?;
        self.landed("the other commit again").await?;
        self.read_action(Read::File("survey/source.md".into()))?;
        self.read_action(Read::Together)?;
        self.landed("all changes after choosing another file").await?;
        same("The file chosen in the other commit", &self.chosen_file()?, &Some("survey/source.md".to_owned()))?;
        self.key("alt-left")?;
        self.landed("the survey again").await?;
        self.read_action(Read::NextChange(true))?;
        self.landed("its last change").await
    }

    async fn cross_twice_before_a_frame(&mut self, line: u32) -> Result<()> {
        let before = self.top()?;
        for turns in [2, 3, 4] {
            self.tab.update(self.cx, |tab, window, cx| {
                for _ in 0..turns {
                    let wanted = if tab.ui.reader.view() == Some(View::Diff) { View::File } else { View::Diff };
                    tab.dispatch(Action::Reader(Read::Show(wanted)), window, cx);
                }
            })?;
            self.landed("the same line after crossing at once").await?;
            same(&format!("The line read after crossing {turns} times at once"), &self.line_read()?, &line)?;
            self.read_action(Read::Show(View::File))?;
            self.landed("the file after crossing at once").await?;
            same(&format!("The place after crossing {turns} times at once"), &(self.line_read()?, self.top()?), &(line, before))?;
        }
        Ok(())
    }

    async fn read_from_the_message(&mut self, last: &str, path: &str, line: u32) -> Result<()> {
        self.read_action(Read::Commit(last.to_owned()))?;
        self.landed("the message of the last commit").await?;
        same("Where a commit is opened", &(self.top()?.0, self.steps()?), &(0., (None, 1)))?;
        self.read_action(Read::File(path.into()))?;
        self.landed("the change under the message").await?;
        same("The line read after choosing the file already open", &(self.line_read()?, self.steps()?), &(line, (Some(0), 1)))?;
        self.read_action(Read::Message)?;
        self.landed("the message again").await?;
        self.read_action(Read::NextChange(true))?;
        self.landed("the first change after the message").await?;
        same("The change after the message", &(self.line_read()?, self.steps()?), &(line, (Some(0), 1)))?;
        self.read_action(Read::Together)?;
        self.landed("all changes again").await
    }

    pub(super) fn found(&mut self) -> Result<(Option<String>, Option<usize>, bool)> {
        Ok(self.tab.read_with(self.cx, |tab, _| {
            let hit = crate::find::shown(&tab.ui).and_then(|_| tab.ui.find.current());
            let seen = hit.is_some_and(|hit| crate::reader::in_view(&tab.ui, hit.row, hit.range.start));
            (tab.ui.find.counter(), hit.map(|hit| hit.row), seen)
        })?)
    }

    pub(super) async fn look_for(&mut self, words: &'static str) -> Result<()> {
        self.key("cmd-f")?;
        self.until("the find bar in Reader", |tab| crate::find::shown(&tab.ui) == Some(crate::find::Surface::Reader)).await?;
        self.tab.update(self.cx, |tab, _, cx| tab.ui.find.input.update(cx, |input, cx| input.set_text(words, cx)))?;
        self.landed("the words found").await
    }

    async fn find_while_reading(&mut self, line: u32) -> Result<()> {
        self.key("home")?;
        self.landed("the top before finding").await?;
        self.look_for("a spring").await?;
        same("The one place found", &self.found()?, &(Some("1 of 1".to_owned()), Some(line as usize - 1), true))?;
        self.look_for("point 39").await?;
        same("The places found from there", &self.found()?, &(Some("2 of 11".to_owned()), Some(389), true))?;
        for wanted in [390, 391] {
            self.key("cmd-g")?;
            self.landed("the next place found").await?;
            same("The next place found", &self.found()?.1, &Some(wanted))?;
        }
        self.key("cmd-shift-g")?;
        self.landed("the place found before").await?;
        same("The place found before", &self.found()?, &(Some("3 of 11".to_owned()), Some(390), true))?;
        self.read_action(Read::Show(View::Diff))?;
        self.landed("the diff while finding").await?;
        same("The places found in the diff", &self.found()?, &(Some("No results".to_owned()), None, false))?;
        self.read_action(Read::Show(View::File))?;
        self.landed("the file while finding").await?;
        same("The places found in the file again", &self.found()?.0, &Some("11 found".to_owned()))?;
        self.key("escape")?;
        self.until("only the find bar closed", |tab| crate::find::shown(&tab.ui).is_none() && tab.ui.reader.open()).await?;
        self.back_to_the_last_change(line).await
    }

    async fn back_to_the_last_change(&mut self, line: u32) -> Result<()> {
        self.key("home")?;
        self.landed("the top of the page").await?;
        for _ in 0..2 {
            self.read_action(Read::NextChange(true))?;
            self.landed("the next change").await?;
        }
        same("The last change from the top", &self.line_read()?, &line)
    }

    async fn choices_change_the_page(&mut self, look: &Look) -> Result<()> {
        let line = self.line_read()?;
        let shown = self.laid()?;
        if shown.cells.is_none() || shown.number <= 0. || shown.marks < 2 {
            return Err(format!("The page before any choice is {shown:?}").into());
        }
        let offered = |tab: &Tab| [Choice::Wrap, Choice::Numbers, Choice::Marks, Choice::Whole].map(|choice| tab.ui.reader.applies(choice));
        same("The choices that apply to the file", &self.tab.read_with(self.cx, |tab, _| offered(tab))?, &[true, true, true, false])?;
        let effects: [(Choice, fn(Laid) -> bool); 3] = [
            (Choice::Wrap, |laid| laid.cells.is_none()),
            (Choice::Numbers, |laid| laid.number == 0.),
            (Choice::Marks, |laid| laid.marks == 0),
        ];
        for (choice, changed) in effects {
            self.read_action(Read::Set(choice, !look.on(choice)))?;
            self.landed("a choice under Aa").await?;
            let now = self.laid()?;
            if !changed(now) {
                return Err(format!("{choice:?} left the page as {now:?}").into());
            }
            same("The line being read after a choice under Aa", &self.line_read()?, &line)?;
            self.read_action(Read::Set(choice, look.on(choice)))?;
            self.landed("the choice taken back").await?;
            same("The page after a choice is taken back", &self.laid()?, &shown)?;
        }
        self.read_action(Read::Set(Choice::Column, false))?;
        self.until("the column put away", |tab| !tab.ui.reader.listed()).await?;
        self.read_action(Read::Set(Choice::Column, true))?;
        self.until("the column beside the text", |tab| tab.ui.reader.listed()).await?;
        self.read_action(Read::Show(View::Diff))?;
        self.landed("the diff before a choice").await?;
        same("The choices that apply to the diff", &self.tab.read_with(self.cx, |tab, _| offered(tab))?, &[true, true, false, true])?;
        let brief = self.laid()?.rows;
        self.read_action(Read::Set(Choice::Whole, true))?;
        self.landed("the whole file in the diff").await?;
        let whole = self.laid()?.rows;
        if brief >= 100 || whole < 400 {
            return Err(format!("The diff has {brief} rows, and {whole} with the whole file").into());
        }
        same("The line being read in the whole diff", &self.line_read()?, &line)?;
        self.read_action(Read::Set(Choice::Whole, false))?;
        self.landed("the diff alone again").await?;
        self.read_action(Read::Show(View::File))?;
        self.landed("the file after the choices").await?;
        self.back_to_the_last_change(line).await
    }

    fn letters_across(&mut self) -> Result<f32> {
        let prose = "The ridge was measured again because two of the points along it did not agree with the older sheet, and the path had moved since then.";
        let look = self.tab.read_with(self.cx, |tab, _| tab.ui.reader.look())?;
        let width = self.cx.update_window(self.tab.into(), |_, window, _| {
            let run = window.text_style().to_run(prose.len());
            f32::from(window.text_system().shape_line(prose.into(), gpui::px(look.size as f32 + 1.), &[run], None).width)
        })?;
        Ok(look.measure() / (width / prose.len() as f32))
    }

    async fn read_with_less_around_it(&mut self, last: &str) -> Result<()> {
        let look = self.tab.read_with(self.cx, |tab, _| tab.ui.reader.look())?;
        let line = self.line_read()?;
        let letters = self.letters_across()?;
        if !(65. ..=75.).contains(&letters) {
            return Err(format!("A line of the message holds about {letters} letters").into());
        }
        let latest = format!("All changes · latest {} Mark the spring", notice::short(last));
        same("What the page is called", &self.about()?, &latest)?;
        let head = self.top()?.1;
        self.key("f")?;
        self.until("Focus", |tab| tab.ui.reader.quiet() && !tab.ui.reader.listed()).await?;
        self.landed("the file in Focus").await?;
        same("The line being read in Focus", &self.line_read()?, &line)?;
        let drawn = self.tab.read_with(self.cx, |tab, _| tab.ui.reader.message_drawn())?;
        if drawn || self.top()?.1 > head / 2. {
            return Err(format!("Focus leaves {} of {head} pixels above the file, message drawn: {drawn}", self.top()?.1).into());
        }
        self.read_action(Read::Message)?;
        self.until("the message from Focus", |tab| !tab.ui.reader.quiet() && tab.ui.reader.message_drawn()).await?;
        self.landed("the message from Focus").await?;
        same("Where the message is read", &self.top()?.0, &0.)?;
        self.key("space")?;
        self.landed("a page down by Space").await?;
        if self.top()?.0 <= 0. {
            return Err("Space did not page down".into());
        }
        self.key("shift-space")?;
        self.landed("a page up by Shift Space").await?;
        same("Shift Space after Space", &self.top()?.0, &0.)?;
        self.key("alt-down")?;
        self.key("alt-down")?;
        self.landed("the last change after the message").await?;
        self.key("f")?;
        self.landed("Focus again").await?;
        self.key("escape")?;
        self.until("Focus left by Escape", |tab| tab.ui.reader.open() && !tab.ui.reader.quiet() && tab.ui.reader.listed()).await?;
        same("Reader's choices after Focus", &self.tab.read_with(self.cx, |tab, _| tab.ui.reader.look())?, &look)?;

        self.key("alt-=")?;
        self.landed("larger text").await?;
        let larger = self.tab.read_with(self.cx, |tab, _| tab.ui.reader.look().size)?;
        same("The larger text", &(larger, self.line_read()?), &(look.size + 1, line))?;
        self.key("alt--")?;
        self.read_action(Read::ToggleLook)?;
        self.until("the Aa menu open", |tab| crate::reader::looking(&tab.ui)).await?;
        self.choices_change_the_page(&look).await?;
        self.key("escape")?;
        self.until("only the Aa menu closed", |tab| !crate::reader::looking(&tab.ui) && tab.ui.reader.open()).await?;
        self.action(Action::DiffMode(crate::view::DiffMode::Split))?;
        let reason = "Reader has its own choices under Aa. Close it to change how diffs are shown";
        same("The reason the ordinary diff stays as it is", &self.newest_title()?, &Some(reason.to_owned()))?;

        self.cx.update_window(self.tab.into(), |_, window, _| window.resize(gpui::size(gpui::px(760.), gpui::px(640.))))?;
        self.until("the lists put away in a narrow window", |tab| !tab.ui.reader.listed()).await?;
        self.read_action(Read::ToggleLook)?;
        self.read_action(Read::ToggleContents)?;
        self.until("the lists over the text", |tab| tab.ui.reader.listed() && !crate::reader::looking(&tab.ui)).await?;
        self.key("down")?;
        self.landed("the file below in the lists").await?;
        same("The file chosen in the lists", &self.chosen_file()?, &Some("survey/source.md".to_owned()))?;
        self.key("enter")?;
        self.until("the lists put away by Return", |tab| !tab.ui.reader.listed() && tab.ui.reader.open()).await?;
        self.key("left")?;
        self.landed("the file before by Left").await?;
        same("Left with no list shown", &self.chosen_file()?, &Some("survey/ridge.txt".to_owned()))?;
        self.key("c")?;
        self.until("the lists over the text again", |tab| tab.ui.reader.listed()).await?;
        self.key("escape")?;
        self.until("the lists put away by Escape", |tab| !tab.ui.reader.listed() && tab.ui.reader.open()).await?;
        self.cx.update_window(self.tab.into(), |_, window, _| window.resize(gpui::size(gpui::px(1180.), gpui::px(760.))))?;
        self.until("the lists beside the text", |tab| tab.ui.reader.listed()).await
    }

    async fn read_over(&mut self) -> Result<()> {
        self.read_action(Read::Open(Scope::Branch { branch: FEATURE.into(), base: Base::Suggested }))?;
        self.seen("the branch over another view").await?;
        Ok(())
    }

    fn newest_title(&mut self) -> Result<Option<String>> {
        Ok(self.tab.read_with(self.cx, |tab, _| tab.ui.notices.newest().map(|notice| notice.title.clone()))?)
    }

    async fn commands_leave_or_refuse(&mut self, atlas: &Atlas) -> Result<()> {
        self.action(Action::Select(Selection::Changes))?;
        self.until("the changes selected", |tab| tab.ui.selection == Some(Selection::Changes) && !tab.ui.loading_diff()).await?;
        let path = Path::new("src/contours.rs");
        let (history, blamed) = self.tab.read_with(self.cx, |tab, _| {
            (file_history::request(&tab.ui, path, &Side::Unstaged), blame::request(&tab.ui, path, &Side::Unstaged))
        })?;
        let history = history.ok_or("The file has no history to open")?;
        let blamed = blamed.ok_or("The file has no blame to open")?;
        let views: [(&str, Action, fn(&Tab) -> bool); 4] = [
            ("the file browser", Action::Browse(browse::Action::Open(Rev::WorkingTree)), |tab| tab.ui.browse.open()),
            ("the history of a file", Action::FileHistory(file_history::Action::Open(history.clone())), |tab| tab.ui.file_history.open() && !tab.ui.file_history.loading()),
            ("the blame of a file", Action::Blame(blame::Action::Open(blamed)), |tab| tab.ui.blame.open() && !tab.ui.blame.reading()),
            ("the first change", Action::ViewChanges, |tab| tab.ui.diff_open),
        ];
        for (name, action, open) in views {
            self.action(action.clone())?;
            self.until(name, move |tab| open(tab) && !tab.ui.loading_diff()).await?;
            self.read_over().await?;
            self.action(action)?;
            self.until(&format!("{name} instead of Reader"), move |tab| !tab.ui.reader.open() && open(tab)).await?;
            self.action(Action::CloseDiff)?;
            self.until(&format!("{name} closed"), move |tab| !open(tab)).await?;
        }
        self.action(Action::FileHistory(file_history::Action::Open(history)))?;
        self.read_action(Read::Open(Scope::Branch { branch: FEATURE.into(), base: Base::Suggested }))?;
        self.until("the history listed under Reader", |tab| tab.ui.file_history.open() && !tab.ui.file_history.loading() && !tab.ui.loading_diff()).await?;
        self.seen("Reader over a history that arrived late").await?;
        self.read_closed().await?;
        self.action(Action::CloseDiff)?;
        self.until("the late history closed", |tab| !tab.ui.file_history.open()).await?;
        self.select_commit(&atlas.guide).await?;
        self.read_over().await?;
        self.action(Action::Reveal(reveal::Action::Commit(atlas.guide.clone())))?;
        self.until("the selected commit shown again", |tab| !tab.ui.reader.open()).await?;
        self.find_beneath_and_while_reading().await?;

        self.action(Action::Select(Selection::Changes))?;
        self.until("the changes selected again", |tab| tab.ui.selection == Some(Selection::Changes) && !tab.ui.loading_diff()).await?;
        self.read_over().await?;
        self.action(Action::Run("repo.focus-summary"))?;
        self.until("Reader closed for the commit summary", |tab| !tab.ui.reader.open()).await?;
        if !self.tab.update(self.cx, |tab, window, cx| tab.ui.input.read(cx).focus_handle(cx).is_focused(window))? {
            return Err("Write the commit summary left the keyboard elsewhere".into());
        }

        self.tab.update(self.cx, |tab, _, cx| tab.ui.input.update(cx, |field, cx| field.set_text("Hidden draft", cx)))?;
        self.read_over().await?;
        let before = kept(atlas)?;
        let filter = Action::FileList(file_list::Action::Filter(file_list::Panel::Working));
        for (action, reason) in [
            (Action::Run("view.filter-sidebar"), "Close Reader to filter the sidebar"),
            (filter, "Close Reader to filter the list of files"),
            (Action::Run("repo.commit"), "Close Reader to commit"),
            (Action::Run("view.sidebar"), "Close Reader to show or hide the side panels"),
            (Action::Run("repo.commit-all"), "Close Reader to commit"),
        ] {
            self.action(action)?;
            same("The reason a command gives while reading", &self.newest_title()?, &Some(reason.to_owned()))?;
        }
        self.seen("the branch after commands it refused").await?;
        same("The repository after commands Reader refused", &kept(atlas)?, &before)?;
        let focused = self.tab.update(self.cx, |tab, window, cx| tab.ui.refs.filter.focus_handle(cx).is_focused(window))?;
        same("The keyboard in a filter Reader hides", &focused, &false)?;
        self.read_closed().await?;

        self.choose(&local("main"), "branch.interactive-rebase")?;
        self.until("the rebase editor open", |tab| tab.ui.rebase_editor.open()).await?;
        let reason = "Finish or cancel the interactive rebase first".to_owned();
        let offer = self.tab.read_with(self.cx, |tab, _| commit_offer(&tab.ui, &atlas.guide).scope)?;
        same("The button while a rebase is being arranged", &offer, &Err(reason.clone()))?;
        self.read_action(Read::Open(Scope::Commit(atlas.guide.clone())))?;
        same("The reason Reader does not open", &self.newest_title()?, &Some(reason))?;
        if self.tab.read_with(self.cx, |tab, _| tab.ui.reader.open())? {
            return Err("Reader opened over the rebase editor".into());
        }
        self.action(Action::RebaseEditor(rebase_editor::Action::Cancel))?;
        self.until("the rebase editor closed", |tab| !tab.ui.rebase_editor.open()).await
    }

    async fn find_beneath_and_while_reading(&mut self) -> Result<()> {
        use crate::find::{Surface, shown};
        self.open_file("docs/guide.md").await?;
        self.action(Action::Find(crate::find::Action::Front))?;
        self.tab.update(self.cx, |tab, _, cx| tab.ui.find.input.update(cx, |input, cx| input.set_text("metres", cx)))?;
        self.until("the words found in the diff", |tab| shown(&tab.ui) == Some(Surface::Diff) && tab.ui.find.hits().len() == 1).await?;
        for leave_open in [true, false] {
            self.read_over().await?;
            self.look_for("metres").await?;
            if !leave_open {
                self.key("escape")?;
                self.until("the find bar closed in Reader", |tab| shown(&tab.ui).is_none() && tab.ui.reader.open()).await?;
            }
            self.read_closed().await?;
            self.until("the find bar of the diff again", |tab| shown(&tab.ui) == Some(Surface::Diff) && tab.ui.find.hits().len() == 1).await?;
        }
        self.action(Action::Find(crate::find::Action::Close))?;
        self.action(Action::CloseDiff)?;
        self.until("the diff closed after finding", |tab| !tab.ui.diff_open).await
    }

    async fn read_a_long_branch(&mut self, atlas: &Atlas) -> Result<()> {
        let path = "docs/log.md";
        let mut stream = String::new();
        for step in 1..=4_000 {
            let (message, text) = (format!("Note day {step}\n"), format!("Walked as far as point {step}.\n"));
            let from = if step == 1 { format!("from {}\n", atlas.lines) } else { String::new() };
            stream += &format!(
                "commit refs/heads/survey/log\ncommitter Cedar <cedar@example.com> {} +0000\ndata {}\n{message}{from}M 100644 inline {path}\ndata {}\n{text}\n",
                1_780_000_000 + step, message.len(), text.len()
            );
        }
        atlas.import(stream.as_bytes())?;
        let tip = atlas.id("survey/log")?;
        self.tip_listed("survey/log", &tip).await?;
        let mut early = false;
        for _ in 0..5 {
            self.read_action(Read::Open(Scope::Branch { branch: "survey/log".into(), base: Base::Commit(atlas.lines.clone()) }))?;
            self.until("the commits of a long branch", |tab| tab.ui.reader.resolved().is_some()).await?;
            early = self.tab.update(self.cx, |tab, _, cx| {
                let early = !tab.ui.reader.traced();
                crate::reader::refs_loaded(tab, cx);
                early
            })?;
            if early {
                break;
            }
        }
        same("Refs listed while the history of each file is read", &early, &true)?;
        self.until("the history of each file after the refs were listed", |tab| tab.ui.reader.traced() && tab.ui.reader.settled()).await?;
        self.until("the latest message of a long branch", |tab| tab.ui.reader.message_drawn()).await?;
        let seen = self.seen("a long branch").await?;
        same("The latest message of a long branch", &(seen.words.0, seen.commits.len()), &("Note day 4000".to_owned(), 4_000))?;
        self.read_closed().await
    }

    async fn hold_a_key_down(&mut self, atlas: &Atlas) -> Result<()> {
        const COUNT: usize = 60;
        let path = |index: usize| format!("sheets/{index:02}.txt");
        let edits: Vec<_> = (0..COUNT).map(|index| Edit::write(path(index), format!("Sheet {index}\n").repeat(200))).collect();
        let oid = atlas.commit(76, &[&atlas.lines], &edits, "Print every sheet")?;
        self.read_action(Read::Open(Scope::Commit(oid.clone())))?;
        self.landed("a commit with many files").await?;
        let quiet = Duration::from_millis(250);
        self.cx.background_executor().timer(quiet).await;
        let mark = crate::activity::newest();
        self.key("alt-right")?;
        self.landed("the second of many files").await?;
        self.cx.background_executor().timer(quiet).await;
        let one = crate::activity::newest() - mark;
        let mark = crate::activity::newest();
        for _ in 2..COUNT {
            self.key("alt-right")?;
        }
        self.landed("the last of many files").await?;
        let last = path(COUNT - 1);
        let shown = (self.chosen_file()?, self.page_text()?);
        same("The file once the key is let go", &shown, &(Some(last.clone()), atlas.git(&["show", &format!("{oid}:{last}")])?))?;
        self.cx.background_executor().timer(quiet).await;
        let held = crate::activity::newest() - mark;
        if one == 0 || held > one * COUNT as u64 / 2 {
            return Err(format!("{one} commands read one file, and {held} ran while the key was held").into());
        }
        self.cx.background_executor().timer(quiet).await;
        same("The file a moment later", &(self.chosen_file()?, crate::activity::newest() - mark), &(Some(last), held))?;
        self.read_closed().await?;

        let mut tips = vec![atlas.lines.clone()];
        for index in 1..=COUNT {
            let edit = Edit::write("sheets/index.txt", format!("Sheet {index}\n"));
            tips.push(atlas.commit(76 + index as u64, &[&tips[index - 1]], &[edit], &format!("List sheet {index}"))?);
        }
        let place = "origin/sheets".to_owned();
        self.read_action(Read::Open(Scope::Pushed { place, old: tips[0].clone(), new: tips[COUNT].clone() }))?;
        self.landed("a push of many commits").await?;
        self.chapters("the first of many chapters").await?;
        self.cx.background_executor().timer(quiet).await;
        let mark = crate::activity::newest();
        self.key("alt-right")?;
        self.landed("the second of many chapters").await?;
        self.cx.background_executor().timer(quiet).await;
        let one = crate::activity::newest() - mark;
        let mark = crate::activity::newest();
        for _ in 2..COUNT {
            self.key("alt-right")?;
        }
        self.landed("the last of many chapters").await?;
        self.says(&format!("List sheet {COUNT}"))?;
        self.cx.background_executor().timer(quiet).await;
        let held = crate::activity::newest() - mark;
        if one == 0 || held > one * COUNT as u64 / 2 {
            return Err(format!("{one} commands read one chapter, and {held} ran while the key was held").into());
        }
        self.cx.background_executor().timer(quiet).await;
        let there = self.tab.read_with(self.cx, |tab, _| tab.ui.reader.chapter().cloned())?;
        same("The chapter a moment later", &(there.as_ref(), crate::activity::newest() - mark), &(tips.last(), held))?;
        self.read_closed().await
    }

    async fn colours_stay(&mut self, atlas: &Atlas) -> Result<()> {
        fn coloured(tab: &Tab) -> usize {
            tab.ui.reader.doc().map_or(0, |doc| doc.lines.iter().filter(|line| !line.syntax.is_empty()).count())
        }
        let path = "src/heights.rs";
        for (again, name) in [("chosen again", "survey/chosen"), ("read after the refs were listed", "survey/listed")] {
            let text: String = (0..9_000).map(|row| format!("pub fn {}_{row}() -> f32 {{ {row}.5 }}\n", &name[7..])).collect();
            let oid = atlas.commit(75, &[&atlas.lines], &[Edit::write(path, text)], "List every height")?;
            atlas.branch(name, &oid)?;
            self.tip_listed(name, &oid).await?;
            self.read_action(Read::Open(Scope::Branch { branch: name.into(), base: Base::Commit(atlas.lines.clone()) }))?;
            self.until("a long file before its colours", |tab| tab.ui.reader.page().is_some()).await?;
            let plain = self.tab.update(self.cx, |tab, window, cx| {
                let plain = coloured(tab) == 0;
                match again {
                    "chosen again" => tab.dispatch(Action::Reader(Read::File(path.into())), window, cx),
                    _ => crate::reader::refs_loaded(tab, cx),
                }
                plain
            })?;
            same("A long file shown before its colours", &plain, &true)?;
            self.until(&format!("the colours of a file {again}"), |tab| coloured(tab) == 9_000).await?;
            self.read_closed().await?;
        }
        Ok(())
    }

    async fn read_while_the_branch_moves(&mut self, dir: &Path) -> Result<()> {
        self.start("RDR05");
        let (subject, body) = ("Draw the coast", "Keep this draft while reading.");
        let long = self.atlas(dir, "long", Remote::Plain).await?;
        self.colours_stay(&long).await?;
        self.read_a_long_branch(&long).await?;
        self.hold_a_key_down(&long).await?;
        let first = self.atlas(dir, "moving", Remote::Plain).await?;
        self.tab.update(self.cx, |tab, _, cx| {
            tab.ui.input.update(cx, |field, cx| field.set_text(subject, cx));
            tab.ui.description.update(cx, |field, cx| field.set_text(body, cx));
        })?;
        self.action(Action::Select(Selection::Changes))?;
        self.until("the changes panel", |tab| tab.ui.selection == Some(Selection::Changes) && !tab.ui.loading_diff()).await?;
        self.tab.update(self.cx, |tab, window, cx| window.focus(&tab.ui.input.read(cx).focus_handle(cx), cx))?;
        self.read_action(Read::Open(Scope::Commit(first.labels.clone())))?;
        self.seen("one commit from the commit box").await?;
        self.read_closed().await?;
        if !self.tab.update(self.cx, |tab, window, cx| tab.ui.input.read(cx).focus_handle(cx).is_focused(window))? {
            return Err("The commit box lost the keyboard after reading".into());
        }
        self.select_commit(&first.labels).await?;
        self.open_file("src/contours.rs").await?;
        let (count, at) = self.tab.tabs(self.cx)?;
        let pages = crate::handoff::opened().len();
        self.choose(&local(FEATURE), "branch.read")?;
        self.seen("the branch in the first tab").await?;
        self.read_action(Read::File("src/contours.rs".into()))?;
        self.seen("the file in the first tab").await?;

        let second = Self::sheet(dir, "still", Remote::Plain)?;
        let path = second.root.clone();
        self.cx.update(move |cx| tabs::open_elsewhere(path, |_, _| {}, cx));
        let root = second.root.clone();
        self.until("the second repository in front", move |tab| {
            tab.repo.as_ref().is_some_and(|repo| repo.root == root) && tab.ui.refs.oid_of(&local("main")).is_some()
        })
        .await?;
        self.choose(&local(FEATURE), "branch.read")?;
        let other = self.seen("the branch in the second tab").await?;
        let beside = self.tab.tabs(self.cx)?.1;
        same("The number of tabs", &self.tab.tabs(self.cx)?.0, &(count + 1))?;

        let coast = first.commit(63, &[&first.guide], &[Edit::write("src/coast.rs", "pub struct Coast;\n")], "Start the coast")?;
        first.branch(FEATURE, &coast)?;
        self.action(Action::Tabs(tabs::Action::Show(at)))?;
        let (root, tip) = (first.root.clone(), coast.clone());
        self.until("the advanced branch in the first tab", move |tab| {
            tab.repo.as_ref().is_some_and(|repo| repo.root == root)
                && tab.ui.reader.settled()
                && tab.ui.reader.resolved().is_some_and(|found| found.commits.last() == Some(&tip))
        })
        .await?;
        let seen = self.seen("the advanced branch").await?;
        same("The commits once the branch moved", &seen.commits, &between(&first, "origin/main", FEATURE)?)?;
        same("The files once the branch moved", &seen.files, &changed(&first, &first.lines, &coast)?)?;
        same("The file being read", &self.chosen_file()?, &Some("src/contours.rs".to_owned()))?;

        first.branch(FEATURE, &first.metres)?;
        self.action(Action::Refresh)?;
        let tip = first.metres.clone();
        self.until("the branch moved back", move |tab| {
            tab.ui.reader.settled() && tab.ui.reader.resolved().is_some_and(|found| found.commits == [tip.clone()])
        })
        .await?;
        for oid in [&first.labels, &first.guide, &first.lines] {
            self.read_action(Read::Open(Scope::Commit(oid.clone())))?;
        }
        let seen = self.seen("the scope chosen last").await?;
        same("The scope chosen last", &seen.commits, &vec![first.lines.clone()])?;
        first.branch(FEATURE, &first.guide)?;
        self.read_closed().await?;
        let held = first.labels.clone();
        self.until("the selection, the open file and the draft as they were", move |tab| {
            tab.ui.selection == Some(Selection::Commit(held.clone()))
                && tab.ui.diff_open
                && tab.ui.inspection.path.as_deref() == Some(Path::new("src/contours.rs"))
        })
        .await?;
        let draft = self.tab.read_with(self.cx, |tab, cx| (tab.ui.input.read(cx).text().to_owned(), tab.ui.description.read(cx).text().to_owned()))?;
        same("The draft after reading", &draft, &(subject.to_owned(), body.to_owned()))?;

        self.action(Action::Tabs(tabs::Action::Show(beside)))?;
        let root = second.root.clone();
        self.until("the second repository back in front", move |tab| tab.repo.as_ref().is_some_and(|repo| repo.root == root)).await?;
        let seen = self.seen("the second tab as it was").await?;
        same("The second tab", &(seen.title, seen.commits, seen.files), &(other.title, other.commits, other.files))?;
        self.read_closed().await?;
        same("The pages opened while reading", &crate::handoff::opened().len(), &pages)?;
        for atlas in [&first, &second] {
            same("The staged file", &atlas.git(&["show", ":src/tiles.rs"])?, &STAGED.to_owned())?;
            same("The unstaged file", &fs::read_to_string(atlas.root.join("docs/guide.md"))?, &UNSTAGED.to_owned())?;
        }
        self.read_chapters_while_the_branch_moves(dir).await?;
        self.pass();
        Ok(())
    }
}
