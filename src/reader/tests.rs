use super::{
    atlas::{self, Atlas, Edit, Remote},
    flow::{self, Flow},
    local::Found,
    look::{LARGEST, Look, SMALLEST},
    page::Page,
    places::{self, Place, Side},
    push::after_push,
    scope::Net,
    screen, sheet,
    *,
};
use crate::{
    compare::{self, Rev},
    diff_doc::{DiffDoc, Kind, PatchState},
    graph_view::GraphView,
    picked::{How, ListId, Picked},
    pull_request::{self, Known},
    refs,
    remotes::{self, Went},
    repository::{
        ChangedFile, Commit, DiffOptions, Repository,
        tests::{opened, private_command},
    },
};
use std::{
    collections::BTreeSet,
    ffi::{OsStr, OsString},
    fs,
    os::unix::{ffi::OsStrExt, fs::PermissionsExt},
    path::{Path, PathBuf},
};

const CONTOUR_LIST: &str = "20\n40\n60\n80\n100\n120\n140\n160\n180\n200\n";
const SPOT_LIST: &str = "20\n40\n60\n80\n100\n120\n140\n160\n180\n210\n";
const EMPTY_TREE: &str = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";

struct Sheet {
    dir: tempfile::TempDir,
    atlas: Atlas,
    repo: Repository,
    local: Local,
}

impl Sheet {
    fn new(remote: Remote) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let atlas = Atlas::build(dir.path(), remote, private_command).unwrap();
        let repo = opened(&atlas.root).unwrap();
        let local = Local::of(&repo);
        Self { dir, atlas, repo, local }
    }

    fn git(&self, args: &[&str]) -> String {
        self.atlas.git(args).unwrap()
    }

    fn lines(&self, args: &[&str]) -> Vec<String> {
        self.git(args).lines().map(str::to_owned).collect()
    }

    fn suggestion(&self, scope: &Scope) -> Option<OsString> {
        if !matches!(scope, Scope::Branch { base: Base::Suggested, .. }) {
            return None;
        }
        let items = refs::list(&self.repo).unwrap();
        let names = refs::remote_names(&self.repo).unwrap();
        let addresses = remotes::addresses(&self.repo).unwrap();
        let defaults = pull_request::defaults(&self.repo).unwrap();
        scope.suggestion(Known { items: &items, remotes: &names, addresses: &addresses, defaults: &defaults })
    }

    fn resolve(&self, scope: &Scope) -> Result<Resolved, Problem> {
        self.local.resolve(scope, self.suggestion(scope).as_deref())
    }

    fn read(&self, scope: &Scope) -> Resolved {
        self.resolve(scope).unwrap()
    }

    fn refuse(&self, scope: &Scope) -> Problem {
        self.resolve(scope).unwrap_err()
    }

    fn listed(&self, from: &str, to: &str) -> Vec<(String, String, Option<String>)> {
        let listing = self.git(&["diff-tree", "-r", "--name-status", "-M", from, to]);
        listing.lines().map(record).collect()
    }

    fn state(&self) -> (Vec<u8>, String, String, String) {
        let index = fs::read(self.atlas.root.join(".git/index")).unwrap();
        let bare = match self.atlas.bare.is_dir() {
            true => self.git(&["--git-dir", self.atlas.bare.to_str().unwrap(), "for-each-ref"]),
            false => String::new(),
        };
        (index, self.git(&["for-each-ref"]), bare, self.git(&["--no-optional-locks", "diff"]))
    }

    fn rows(&self, view: &GraphView) -> Vec<Commit> {
        self.repo.history_in(view, 0, 500).unwrap()
    }
}

fn record(line: &str) -> (String, String, Option<String>) {
    let fields: Vec<&str> = line.split('\t').collect();
    let status = match &fields[0][..1] {
        "A" => "Added",
        "D" => "Deleted",
        "M" => "Modified",
        "T" => "Type changed",
        "R" => "Renamed",
        other => panic!("{other}"),
    };
    match fields.as_slice() {
        [_, path] => (status.into(), (*path).into(), None),
        [_, from, path] => (status.into(), (*path).into(), Some((*from).into())),
        _ => panic!("{line}"),
    }
}

fn shown(files: &[ChangedFile]) -> Vec<(String, String, Option<String>)> {
    let text = |path: &PathBuf| path.to_str().unwrap().to_owned();
    files.iter().map(|file| (file.status.to_owned(), text(&file.path), file.from.as_ref().map(text))).collect()
}

fn paths(files: &[ChangedFile]) -> Vec<&str> {
    files.iter().map(|file| file.path.to_str().unwrap()).collect()
}

fn branch(name: &str) -> Scope {
    Scope::Branch { branch: name.into(), base: Base::Suggested }
}

fn against(name: &str, base: &str) -> Scope {
    Scope::Branch { branch: name.into(), base: Base::Ref(base.into()) }
}

fn picks(ids: &[&str]) -> Scope {
    Scope::Commits(ids.iter().map(|id| (*id).to_owned()).collect())
}

fn net(resolved: &Resolved) -> &Net {
    resolved.net.as_ref().expect("a combined change")
}

fn patch(sheet: &Sheet, change: &Change, file: Option<&ChangedFile>) -> String {
    sheet.local.patch(change, file, DiffOptions::default()).unwrap().text
}

fn git_patch(sheet: &Sheet, from: &str, to: &str, paths: &[&str]) -> String {
    let mut args = vec!["diff-tree", "-p", "-M", "--full-index", from, to, "--"];
    args.extend_from_slice(paths);
    sheet.git(&args)
}

#[test]
fn the_atlas_holds_the_history_its_readers_expect() {
    let sheet = Sheet::new(Remote::Hosted);
    let atlas = &sheet.atlas;
    let expected = [
        (&atlas.start, "5263e795bdab5187d88cfbceb5f02b29c7decff5"),
        (&atlas.lines, "574cf2358716a51954edbf3f2481e490b0c94509"),
        (&atlas.cache, "fcb7c25a9dd64b8a4d4abed3291b6c40aff3c2e0"),
        (&atlas.metres, "666dbf79e97376a8c603f516f13173184924c39c"),
        (&atlas.labels, "4720784d082e2781a898b6ebcf5e3fd0c29174bf"),
        (&atlas.guide, "a62a5e3ff4899c393d31da89a9ccb61f0fbc53a3"),
    ];
    for (actual, wanted) in expected {
        assert_eq!(actual, wanted);
    }
    let feature = format!("refs/heads/{}", atlas::FEATURE);
    assert_eq!(atlas.id(&feature).unwrap(), atlas.guide);
    assert_eq!(atlas.id("refs/remotes/origin/main").unwrap(), atlas.cache);
    assert_eq!(sheet.git(&["merge-base", "origin/main", &feature]).trim(), atlas.lines);
    assert_eq!(sheet.lines(&["rev-list", "--reverse", "origin/main..feature/contours"]), [&*atlas.metres, &*atlas.labels, &*atlas.guide]);
    let names = |from: &str, to: &str| sheet.lines(&["diff-tree", "-r", "--name-only", from, to]);
    let right = ["docs/guide.md", "src/contours.rs", "src/tiles.rs", "tests/contours.rs"];
    assert_eq!(names(&atlas.lines, &atlas.guide), right);
    assert_eq!(names(&atlas.cache, &atlas.guide), ["docs/guide.md", "src/cache.rs", "src/contours.rs", "src/tiles.rs", "tests/contours.rs"]);
    assert_eq!(names(&atlas.metres, &atlas.guide), ["docs/guide.md", "src/contours.rs", "tests/contours.rs"]);
    assert_eq!(names(&atlas.lines, &atlas.metres), ["src/contours.rs", "src/tiles.rs"]);
    assert_eq!(names(&atlas.metres, &atlas.labels), ["src/contours.rs", "tests/contours.rs"]);
    assert_eq!(names(&atlas.labels, &atlas.guide), ["docs/guide.md"]);
    assert_eq!(sheet.git(&["cat-file", "blob", "feature/contours:src/contours.rs"]), atlas::CONTOURS_LABELLED);
    assert_eq!(sheet.git(&["cat-file", "blob", "feature/contours:docs/guide.md"]), atlas::GUIDE_LABELLED);
    assert_eq!(sheet.git(&["cat-file", "blob", "main:src/contours.rs"]), atlas::CONTOURS);
    assert_eq!(sheet.git(&["cat-file", "blob", ":src/contours.rs"]), atlas::STAGED);
    assert_eq!(fs::read_to_string(atlas.root.join("src/contours.rs")).unwrap(), atlas::UNSTAGED);
    assert_eq!(sheet.git(&["status", "--porcelain"]), " M docs/guide.md\nMM src/contours.rs\nM  src/tiles.rs\n");
    assert_eq!(sheet.git(&["config", "remote.origin.url"]).trim(), format!("{}.git", atlas::PAGE));
}

#[test]
fn a_branch_reads_its_own_commits_from_where_it_left_its_destination() {
    for remote in [Remote::Hosted, Remote::Plain] {
        let sheet = Sheet::new(remote);
        let atlas = &sheet.atlas;
        let before = sheet.state();
        let scope = branch(atlas::FEATURE);
        assert_eq!(sheet.suggestion(&scope).as_deref(), Some(OsStr::new("refs/remotes/origin/main")));
        let read = sheet.read(&scope);
        assert_eq!(read.title, "origin/main ← feature/contours");
        assert_eq!(read.commits, sheet.lines(&["rev-list", "--reverse", "origin/main..feature/contours"]));
        assert_eq!(read.commits, [&*atlas.metres, &*atlas.labels, &*atlas.guide]);
        let change = &net(&read).change;
        assert_eq!((&*change.from, &*change.to), (sheet.git(&["merge-base", "origin/main", "feature/contours"]).trim(), &*atlas.guide));
        assert_eq!(shown(&net(&read).files), sheet.listed(&atlas.lines, &atlas.guide));
        assert_eq!(paths(&net(&read).files), ["docs/guide.md", "src/contours.rs", "src/tiles.rs", "tests/contours.rs"]);
        assert!(read.notes.is_empty() && read.empty().is_none());
        assert_eq!(patch(&sheet, change, None), git_patch(&sheet, &atlas.lines, &atlas.guide, &[]));
        assert!(!patch(&sheet, change, None).contains("not committed"));

        let local = sheet.read(&against(atlas::FEATURE, "refs/heads/main"));
        assert_eq!((&*local.title, &local.commits), ("main ← feature/contours", &read.commits));
        let from_commit = Scope::Branch { branch: atlas::FEATURE.into(), base: Base::Commit(atlas.metres.clone()) };
        assert_eq!(sheet.read(&from_commit).commits, [&*atlas.labels, &*atlas.guide]);
        assert_eq!(sheet.state(), before);
    }
}

#[test]
fn a_branch_scope_follows_its_branch_and_says_when_a_ref_has_gone() {
    let sheet = Sheet::new(Remote::Hosted);
    let atlas = &sheet.atlas;
    let scope = branch(atlas::FEATURE);
    assert_eq!(sheet.read(&scope).commits.len(), 3);
    let survey = atlas.empty().unwrap();
    atlas.branch(atlas::FEATURE, &survey).unwrap();
    let read = sheet.read(&scope);
    assert_eq!(read.commits.last(), Some(&survey));
    assert_eq!(net(&read).change.to, survey);
    assert_eq!(sheet.refuse(&branch("feature/gone")), Problem::BranchGone("feature/gone".into()));
    let gone = against(atlas::FEATURE, "refs/remotes/origin/gone");
    assert_eq!(sheet.refuse(&gone), Problem::BaseGone("origin/gone".into()));
    assert_eq!(gone.remedy(&Problem::BaseGone("origin/gone".into())), Some(Remedy::ChooseBase));
    assert!(matches!(sheet.refuse(&against(atlas::FEATURE, "--upload-pack=x")), Problem::Git(_)));
}

#[test]
fn the_destination_is_found_from_local_refs_alone() {
    let sheet = Sheet::new(Remote::Plain);
    let atlas = &sheet.atlas;
    let suggested = |name: &str| sheet.suggestion(&branch(name)).map(|name| name.into_string().unwrap());
    assert_eq!(suggested("main").as_deref(), Some("refs/remotes/origin/main"));
    assert_eq!(suggested(atlas::FEATURE).as_deref(), Some("refs/remotes/origin/main"));
    assert_eq!(suggested("absent"), None);

    sheet.git(&["update-ref", "refs/remotes/origin/trunk", &atlas.cache]);
    sheet.git(&["symbolic-ref", "refs/remotes/origin/HEAD", "refs/remotes/origin/trunk"]);
    assert_eq!(suggested(atlas::FEATURE).as_deref(), Some("refs/remotes/origin/trunk"));
    sheet.git(&["symbolic-ref", "refs/remotes/origin/HEAD", "refs/remotes/origin/main"]);

    let parent = sheet.dir.path().join("parent.git");
    sheet.git(&["remote", "add", "upstream", parent.to_str().unwrap()]);
    assert_eq!(suggested(atlas::FEATURE).as_deref(), Some("refs/remotes/origin/main"));
    sheet.git(&["update-ref", "refs/remotes/upstream/main", &atlas.lines]);
    assert_eq!(suggested(atlas::FEATURE).as_deref(), Some("refs/remotes/upstream/main"));
    assert_eq!(suggested("main").as_deref(), Some("refs/remotes/upstream/main"));
    sheet.git(&["remote", "set-url", "upstream", atlas.bare.to_str().unwrap()]);
    assert_eq!(suggested(atlas::FEATURE).as_deref(), Some("refs/remotes/origin/main"));

    sheet.git(&["remote", "set-url", "origin", "https://github.com/cedar/atlas.git"]);
    sheet.git(&["remote", "set-url", "upstream", "git@github.com:atlasteam/atlas.git"]);
    assert_eq!(suggested(atlas::FEATURE).as_deref(), Some("refs/remotes/upstream/main"));
    sheet.git(&["remote", "set-url", "upstream", "https://gitlab.com/atlasteam/atlas.git"]);
    assert_eq!(suggested(atlas::FEATURE).as_deref(), Some("refs/remotes/origin/main"));

    let alone = Sheet::new(Remote::Absent);
    assert_eq!(alone.suggestion(&branch(atlas::FEATURE)).as_deref(), Some(OsStr::new("refs/heads/main")));
    assert_eq!(alone.read(&branch(atlas::FEATURE)).title, "main ← feature/contours");
    assert_eq!(alone.refuse(&branch("main")), Problem::NoBase("main".into()));
    let unknown = Problem::NoBase("main".into());
    assert_eq!(branch("main").remedy(&unknown), Some(Remedy::ChooseBase));
    assert!(unknown.text().contains("cannot tell which branch main would merge into"), "{}", unknown.text());
}

#[test]
fn a_trunk_by_another_name_is_compared_with_the_branch_it_follows() {
    let sheet = Sheet::new(Remote::Absent);
    let atlas = &sheet.atlas;
    let bare = atlas.bare.to_str().unwrap();
    sheet.git(&["init", "-q", "--bare", "-b", "trunk", "--object-format=sha1", bare]);
    sheet.git(&["remote", "add", "origin", bare]);
    sheet.git(&["branch", "-m", "main", "trunk"]);
    sheet.git(&["push", "-q", "-u", "origin", "trunk"]);
    let suggested = |name: &str| sheet.suggestion(&branch(name)).map(|name| name.into_string().unwrap());
    assert_eq!(sheet.lines(&["for-each-ref", "--format=%(refname)", "refs/remotes"]), ["refs/remotes/origin/trunk"]);
    assert_eq!(suggested("trunk").as_deref(), Some("refs/remotes/origin/trunk"));
    let ahead = atlas.commit(39, &[&atlas.cache], &[Edit::write("notes.txt", "Later\n")], "Note a later idea").unwrap();
    atlas.branch("trunk", &ahead).unwrap();
    let read = sheet.read(&branch("trunk"));
    assert_eq!((&*read.title, read.commits), ("origin/trunk ← trunk", vec![ahead]));

    assert_eq!(suggested(atlas::FEATURE), None);
    sheet.git(&["branch", "-q", "--set-upstream-to=origin/trunk", atlas::FEATURE]);
    assert_eq!(suggested(atlas::FEATURE).as_deref(), Some("refs/remotes/origin/trunk"));
    sheet.git(&["push", "-q", "-u", "origin", atlas::FEATURE]);
    assert_eq!((suggested(atlas::FEATURE), suggested("trunk")), (None, None));
    sheet.git(&["remote", "set-head", "origin", "trunk"]);
    assert_eq!(suggested(atlas::FEATURE).as_deref(), Some("refs/remotes/origin/trunk"));
    assert_eq!(suggested("trunk").as_deref(), Some("refs/remotes/origin/trunk"));
}

#[test]
fn a_git_failure_is_not_taken_for_a_missing_branch_or_commit() {
    let sheet = Sheet::new(Remote::Hosted);
    let atlas = &sheet.atlas;
    let config = atlas.root.join(".git/config");
    let sound = fs::read_to_string(&config).unwrap();
    fs::write(&config, format!("{sound}\n[broken\n")).unwrap();
    for scope in [against(atlas::FEATURE, "refs/remotes/origin/main"), Scope::Commit(atlas.guide.clone()), picks(&[&atlas.guide, &atlas.metres])] {
        let refused = sheet.local.resolve(&scope, None).unwrap_err();
        assert!(matches!(&refused, Problem::Git(said) if said.contains("bad config")), "{refused:?}");
    }
    let refused = sheet.local.file(&atlas.guide, Path::new("docs/guide.md")).unwrap_err();
    assert!(matches!(&refused, Problem::Git(said) if said.contains("bad config")), "{refused:?}");
    fs::write(&config, sound).unwrap();
    assert_eq!(sheet.read(&branch(atlas::FEATURE)).commits.len(), 3);
}

#[test]
fn main_reads_what_it_has_not_pushed_and_then_what_one_push_sent() {
    let sheet = Sheet::new(Remote::Hosted);
    let atlas = &sheet.atlas;
    assert_eq!(sheet.read(&branch("main")).empty(), Some(Empty::Commits));
    let ahead = atlas.commit(39, &[&atlas.cache], &[Edit::write("notes.txt", "Later\n")], "Note a later idea").unwrap();
    atlas.branch("main", &ahead).unwrap();
    let unpushed = sheet.read(&branch("main"));
    assert_eq!((&*unpushed.title, &unpushed.commits), ("origin/main ← main", &vec![ahead]));

    let [capped, noted] = atlas.pushed_to_main().unwrap();
    assert_eq!(sheet.git(&["ls-remote", "origin", "refs/heads/main"]), format!("{noted}\trefs/heads/main\n"));
    let settled = sheet.read(&branch("main"));
    assert_eq!((settled.empty(), Empty::Commits.text()), (Some(Empty::Commits), "No commits to read"));
    let before = sheet.state();
    let scope = Scope::pushed("origin/main", &atlas.cache, &noted).unwrap();
    let read = sheet.read(&scope);
    assert_eq!(read.title, "Pushed to origin/main");
    assert_eq!(read.commits, [&*capped, &*noted]);
    assert_eq!(read.commits, sheet.lines(&["rev-list", "--reverse", &format!("{}..{noted}", atlas.cache)]));
    assert_eq!(net(&read).change, Change { from: atlas.cache.clone(), to: noted.clone() });
    assert_eq!(shown(&net(&read).files), sheet.listed(&atlas.cache, &noted));
    assert_eq!(paths(&net(&read).files), ["docs/cache.md", "src/cache.rs"]);
    assert!(read.notes.is_empty());
    assert_eq!(sheet.state(), before);

    assert_eq!(Scope::pushed("origin/main", &"0".repeat(40), &noted), None);
    assert_eq!(Scope::pushed("origin/main", &noted, &noted), None);
    assert_eq!(Scope::pushed("origin/main", &noted[..7], &capped), None);
}

fn went(place: &str, old: &str, new: &str) -> Went {
    Went { place: place.to_owned(), moved: Some((old.to_owned(), new.to_owned())) }
}

fn created(place: &str) -> Went {
    Went { place: place.to_owned(), moved: None }
}

#[test]
fn a_push_offers_the_branch_while_it_has_its_own_commits_and_the_pushed_ones_otherwise() {
    for remote in [Remote::Hosted, Remote::Plain] {
        let sheet = Sheet::new(remote);
        let atlas = &sheet.atlas;
        let offered = |name: &str, sent: &[Went]| after_push(&sheet.repo, OsStr::new(name), sent);
        assert_eq!(offered(atlas::FEATURE, &[]), None);
        sheet.git(&["push", "-q", "origin", atlas::FEATURE]);
        assert_eq!(offered(atlas::FEATURE, &[created("origin/feature/contours")]), Some(branch(atlas::FEATURE)));
        assert_eq!(offered(atlas::FEATURE, &[went("origin/feature/contours", &atlas.labels, &atlas.guide)]), Some(branch(atlas::FEATURE)));

        let [capped, noted] = atlas.pushed_to_main().unwrap();
        let pushed = Scope::pushed("origin/main", &atlas.cache, &noted).unwrap();
        let sent = went("origin/main", &atlas.cache, &noted);
        assert_eq!(offered("main", std::slice::from_ref(&sent)), Some(pushed.clone()));
        assert_eq!(sheet.read(&pushed).commits, [capped.as_str(), noted.as_str()]);
        let sends = [created("archive/main"), went("backup/main", &capped, &noted), sent];
        assert_eq!(offered("main", &sends), Some(pushed));
        assert_eq!(offered("main", &[created("archive/main")]), None);
        assert_eq!(offered("main", &[went("origin/main", &noted, &capped)]), None);
    }
}

#[test]
fn a_forced_push_offers_what_the_branch_holds_now() {
    let sheet = Sheet::new(Remote::Plain);
    let atlas = &sheet.atlas;
    let [kept, draft, shorter, steep] = atlas.force_pushed().unwrap();
    let sent = [went("origin/feature/hachures", &draft, &steep)];
    assert_eq!(after_push(&sheet.repo, OsStr::new("feature/hachures"), &sent), Some(branch("feature/hachures")));
    assert_eq!(sheet.read(&branch("feature/hachures")).commits, [kept.as_str(), shorter.as_str(), steep.as_str()]);
    let sent = [went("origin/main", &draft, &atlas.cache)];
    assert_eq!(after_push(&sheet.repo, OsStr::new("main"), &sent), Scope::pushed("origin/main", &draft, &atlas.cache));
}

#[test]
fn a_push_is_still_offered_when_the_destination_cannot_be_read() {
    let sheet = Sheet::new(Remote::Plain);
    let atlas = &sheet.atlas;
    sheet.git(&["update-ref", "-d", "refs/remotes/origin/main"]);
    sheet.git(&["symbolic-ref", "--delete", "refs/remotes/origin/HEAD"]);
    sheet.git(&["update-ref", "-d", "refs/heads/main"]);
    let sent = [went("origin/feature/contours", &atlas.metres, &atlas.guide)];
    let offered = after_push(&sheet.repo, OsStr::new(atlas::FEATURE), &sent);
    assert_eq!(offered, Scope::pushed("origin/feature/contours", &atlas.metres, &atlas.guide));
    let fresh = [created("origin/feature/contours")];
    assert_eq!(after_push(&sheet.repo, OsStr::new(atlas::FEATURE), &fresh), Some(branch(atlas::FEATURE)));
}

#[test]
fn a_page_nobody_waits_for_any_more_is_not_read() {
    let sheet = Sheet::new(Remote::Absent);
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let local = Local::of(&sheet.repo).stopped_by(stop.clone());
    let commit = local.commits(std::slice::from_ref(&sheet.atlas.labels)).unwrap().pop().unwrap();
    let group = local.group(&commit).unwrap();
    assert!(Page::read(&local, &group.change, &group.files[0], false).readable());
    stop.store(true, std::sync::atomic::Ordering::Relaxed);
    let page = Page::read(&local, &group.change, &group.files[0], false);
    assert!(page.text.is_err() && page.diff.is_err());
    assert!(local.message(&commit.oid).is_err() && local.group(&commit).is_err());
    assert!(local.file(&commit.oid, &group.files[0].path).is_err());
}

#[test]
fn a_stopped_read_gives_up_on_putting_picks_in_order() {
    let sheet = Sheet::new(Remote::Absent);
    let atlas = &sheet.atlas;
    let apart = picks(&[&atlas.cache, &atlas.guide, &atlas.metres]);
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let local = Local::of(&sheet.repo).stopped_by(stop.clone());
    assert_eq!(local.resolve(&apart, None).unwrap().commits.len(), 3);
    stop.store(true, std::sync::atomic::Ordering::Relaxed);
    assert!(local.resolve(&apart, None).is_err());
}

#[test]
fn a_force_push_says_what_it_replaced() {
    let sheet = Sheet::new(Remote::Hosted);
    let [kept, draft, shorter, steep] = sheet.atlas.force_pushed().unwrap();
    let read = sheet.read(&Scope::pushed("origin/feature/hachures", &draft, &steep).unwrap());
    assert_eq!(read.commits, [&*shorter, &*steep]);
    assert_eq!(read.commits, sheet.lines(&["rev-list", "--reverse", &format!("{draft}..{steep}")]));
    assert_eq!(net(&read).change.from, sheet.git(&["merge-base", &draft, &steep]).trim());
    assert_eq!(net(&read).change.from, kept);
    assert_eq!(shown(&net(&read).files), sheet.listed(&kept, &steep));
    assert_eq!(read.notes, [Note::Replaced(1)]);
    assert_eq!(read.notes[0].text(), "This push replaced 1 commit that the branch had before.");

    let shortened = sheet.read(&Scope::pushed("origin/feature/hachures", &steep, &kept).unwrap());
    assert_eq!((shortened.empty(), shortened.notes), (Some(Empty::Commits), vec![Note::Replaced(2)]));
}

#[test]
fn one_commit_is_compared_with_its_first_parent_or_with_nothing() {
    let sheet = Sheet::new(Remote::Absent);
    let atlas = &sheet.atlas;
    let read = sheet.read(&Scope::Commit(atlas.labels.clone()));
    assert_eq!(read.commits, [&*atlas.labels]);
    assert_eq!(net(&read).change, Change { from: atlas.metres.clone(), to: atlas.labels.clone() });
    assert_eq!(paths(&net(&read).files), ["src/contours.rs", "tests/contours.rs"]);
    assert_eq!((read.title, read.notes.len()), (format!("Commit {}", &atlas.labels[..7]), 0));

    let root = sheet.read(&Scope::Commit(atlas.start.clone()));
    assert_eq!(net(&root).change.from, EMPTY_TREE);
    assert_eq!(shown(&net(&root).files), sheet.listed(EMPTY_TREE, &atlas.start));
    assert_eq!(paths(&net(&root).files), ["docs/guide.md", "src/tiles.rs"]);
    assert_eq!(patch(&sheet, &net(&root).change, None), git_patch(&sheet, EMPTY_TREE, &atlas.start, &[]));

    let [side, merge] = atlas.merged().unwrap();
    let merged = sheet.read(&Scope::Commit(merge.clone()));
    assert_eq!(net(&merged).change.from, sheet.git(&["rev-parse", &format!("{merge}^1")]).trim());
    assert_eq!(merged.notes, [Note::FirstParent(atlas.labels.clone())]);
    assert!(merged.notes[0].text().contains(&atlas.labels[..7]) && merged.notes[0].text().contains("first parent"));
    assert_eq!(shown(&net(&merged).files), sheet.listed(&atlas.labels, &merge));
    assert_eq!(paths(&net(&merged).files), ["src/legend.rs"]);
    assert_ne!(side, merge);

    let empty = atlas.empty().unwrap();
    let blank = sheet.read(&Scope::Commit(empty.clone()));
    assert_eq!((blank.empty(), Empty::Files.text()), (Some(Empty::Files), "No net file changes"));
    let message = sheet.local.message(&empty).unwrap();
    assert_eq!(message.subject, "Record the survey date");
    assert_eq!(message.body, "The heights were surveyed on 14 February. No file changes.");
}

#[test]
fn a_message_keeps_the_author_s_words_and_layout() {
    let sheet = Sheet::new(Remote::Absent);
    let atlas = &sheet.atlas;
    let message = sheet.local.message(&atlas.labels).unwrap();
    assert_eq!(format!("{}\n\n{}", message.subject, message.body), atlas::LABELS_MESSAGE);
    assert_eq!(sheet.git(&["show", "-s", "--format=%B", &atlas.labels]).trim_end(), atlas::LABELS_MESSAGE);
    let odd = "First half of a subject\nsecond half\n\n\n    indented example\n\tand a tab\n\nLast words.";
    let oid = atlas.commit(60, &[&atlas.guide], &[], odd).unwrap();
    let message = sheet.local.message(&oid).unwrap();
    assert_eq!(message.subject, "First half of a subject");
    assert_eq!(message.body, "second half\n\n\n    indented example\n\tand a tab\n\nLast words.");
    assert_eq!(message.raw, sheet.git(&["show", "-s", "--format=%B", &oid]).trim_end());
    let bare = atlas.commit(61, &[&atlas.guide], &[], "Only a subject").unwrap();
    assert_eq!(sheet.local.message(&bare).unwrap(), Message { subject: "Only a subject".into(), body: String::new(), raw: "Only a subject".into() });

    let written = sheet.dir.path().join("message");
    fs::write(&written, b"Caf\xe9 heights\n\nMeasured \xe0 pied.\n").unwrap();
    sheet.git(&["config", "--local", "i18n.commitEncoding", "ISO-8859-1"]);
    let tree = format!("{}^{{tree}}", atlas.guide);
    let latin = sheet.git(&["commit-tree", &tree, "-p", &atlas.guide, "-F", written.to_str().unwrap()]).trim_end().to_owned();
    assert!(sheet.git(&["cat-file", "commit", &latin]).contains("\nencoding ISO-8859-1\n"));
    for output in ["ISO-8859-1", "UTF-16"] {
        sheet.git(&["config", "--local", "i18n.logOutputEncoding", output]);
        let raw = "Café heights\n\nMeasured à pied.".to_owned();
        assert_eq!(sheet.local.message(&latin).unwrap(), Message { subject: "Café heights".into(), body: "Measured à pied.".into(), raw });
        assert_eq!(sheet.local.commits(std::slice::from_ref(&latin)).unwrap()[0].subject, "Café heights");
    }
}

#[test]
fn picks_on_one_unbroken_line_have_one_combined_change() {
    let sheet = Sheet::new(Remote::Absent);
    let atlas = &sheet.atlas;
    let pair = sheet.read(&picks(&[&atlas.labels, &atlas.metres]));
    assert_eq!(pair.title, "2 selected commits");
    assert_eq!(pair.commits, [&*atlas.metres, &*atlas.labels]);
    assert_eq!(net(&pair).change, Change { from: atlas.lines.clone(), to: atlas.labels.clone() });
    assert_eq!(shown(&net(&pair).files), sheet.listed(&atlas.lines, &atlas.labels));
    assert_eq!(paths(&net(&pair).files), ["src/contours.rs", "src/tiles.rs", "tests/contours.rs"]);
    assert!(pair.notes.is_empty());

    let line = sheet.read(&picks(&[&atlas.guide, &atlas.lines, &atlas.labels, &atlas.start, &atlas.metres]));
    assert_eq!(line.commits, sheet.lines(&["rev-list", "--reverse", &atlas.guide]));
    assert_eq!(net(&line).change, Change { from: EMPTY_TREE.into(), to: atlas.guide.clone() });

    let groups: Vec<Group> = sheet.local.commits(&pair.commits).unwrap().iter().map(|row| sheet.local.group(row).unwrap()).collect();
    let each: Vec<_> = groups.iter().map(|group| (group.commit.oid.as_str(), paths(&group.files))).collect();
    assert_eq!(each, [(&*atlas.metres, vec!["src/contours.rs", "src/tiles.rs"]), (&*atlas.labels, vec!["src/contours.rs", "tests/contours.rs"])]);
    for (group, parent) in groups.iter().zip([&atlas.lines, &atlas.metres]) {
        let file = group.files.iter().find(|file| file.path == Path::new("src/contours.rs")).unwrap();
        let alone = patch(&sheet, &group.change, Some(file));
        assert_eq!(alone, git_patch(&sheet, parent, &group.commit.oid, &["src/contours.rs"]));
        assert_eq!(sheet.repo.commit_path_diff(&group.commit.oid, &file.path, None).unwrap().text, alone);
    }
}

#[test]
fn picks_with_a_gap_stay_apart_and_keep_every_repeated_path() {
    let sheet = Sheet::new(Remote::Absent);
    let atlas = &sheet.atlas;
    let before = sheet.state();
    let gap = sheet.read(&picks(&[&atlas.guide, &atlas.metres]));
    assert_eq!(gap.commits, [&*atlas.metres, &*atlas.guide]);
    assert_eq!((gap.net.is_none(), &gap.notes, gap.empty()), (true, &vec![Note::NotOneLine], None));
    assert_eq!(Note::NotOneLine.text(), compare::NO_COMBINED_CHANGE);
    assert!(!gap.commits.contains(&atlas.labels));

    let [side, merge] = atlas.merged().unwrap();
    let mixed = sheet.read(&picks(&[&merge, &atlas.labels, &side, &atlas.metres, &atlas.cache]));
    assert!(mixed.net.is_none());
    assert_eq!(mixed.commits.iter().collect::<BTreeSet<_>>(), [&merge, &atlas.labels, &side, &atlas.metres, &atlas.cache].into_iter().collect());
    let at = |oid: &str| mixed.commits.iter().position(|pick| pick == oid).unwrap();
    assert!(at(&atlas.metres) < at(&atlas.labels) && at(&atlas.labels) < at(&merge) && at(&side) < at(&merge));
    for _ in 0..3 {
        assert_eq!(sheet.read(&picks(&[&atlas.cache, &side, &merge, &atlas.metres, &atlas.labels])).commits, mixed.commits);
    }
    let groups: Vec<Group> = sheet.local.commits(&mixed.commits).unwrap().iter().map(|row| sheet.local.group(row).unwrap()).collect();
    let touching = groups.iter().filter(|group| paths(&group.files).contains(&"src/contours.rs")).map(|group| &*group.commit.oid);
    assert_eq!(touching.collect::<Vec<_>>(), [&*atlas.metres, &*atlas.labels]);
    let legend = &groups[at(&merge)];
    assert_eq!((&legend.change.from, &legend.notes), (&atlas.labels, &vec![Note::FirstParent(atlas.labels.clone())]));
    assert_eq!(paths(&legend.files), ["src/legend.rs"]);

    let with_merge = sheet.read(&picks(&[&merge, &atlas.labels]));
    assert_eq!((with_merge.net.is_none(), with_merge.commits), (true, vec![atlas.labels.clone(), merge]));
    let siblings = sheet.read(&picks(&[&atlas.metres, &atlas.cache]));
    assert_eq!((siblings.net.is_none(), siblings.commits.len()), (true, 2));
    assert_eq!(sheet.state().0, before.0);
}

#[test]
fn a_filtered_graph_adds_no_pick_and_a_hidden_one_is_refused_while_it_is_still_picked() {
    let sheet = Sheet::new(Remote::Hosted);
    let atlas = &sheet.atlas;
    let solo = |name: &str| GraphView { solo: BTreeSet::from([format!("refs/heads/{name}")]), ..GraphView::default() };
    let pick = |rows: &[Commit], from: &str, to: &str, how: How| {
        let keys = compare::rows(rows);
        let (from, to) = (Rev::Commit(from.to_owned()), Rev::Commit(to.to_owned()));
        Picked::clicked(Some(&Picked::one(ListId::History, from.clone())), Some(&from), ListId::History, &keys, &to, how).unwrap().0
    };
    let listed = |rows: &[Commit], picked: &Picked<Rev>| -> Vec<String> {
        rows.iter().map(|row| row.oid.clone()).filter(|oid| picked.contains(&Rev::Commit(oid.clone()))).collect()
    };
    let every = sheet.rows(&GraphView::default());
    let filtered = sheet.rows(&solo(atlas::FEATURE));
    assert!(filtered.len() < every.len() && filtered.iter().all(|row| row.oid != atlas.cache));
    for rows in [&every, &filtered] {
        for (from, how, wanted, whole) in [
            (&atlas.metres, How::Toggle, vec![&atlas.metres, &atlas.guide], false),
            (&atlas.labels, How::Toggle, vec![&atlas.labels, &atlas.guide], true),
        ] {
            let picked = pick(rows, &atlas.guide, from, how);
            let scope = Scope::picked(&picked, &listed(rows, &picked)).unwrap();
            let read = sheet.read(&scope);
            assert_eq!(read.commits.iter().collect::<Vec<_>>(), wanted);
            assert_eq!(read.net.is_some(), whole);
        }
    }
    let picked = pick(&filtered, &atlas.guide, &atlas.metres, How::Range);
    let read = sheet.read(&Scope::picked(&picked, &listed(&filtered, &picked)).unwrap());
    assert_eq!(read.commits, [&*atlas.metres, &*atlas.labels, &*atlas.guide]);

    sheet.git(&["symbolic-ref", "HEAD", "refs/heads/main"]);
    let elsewhere = sheet.rows(&solo("main"));
    assert!(elsewhere.iter().all(|row| !picked.contains(&Rev::Commit(row.oid.clone()))));
    assert_eq!(Scope::picked(&picked, &listed(&elsewhere, &picked)), Err(Problem::PicksLoading));
    assert_eq!(Scope::picked(&picked, &[atlas.guide.clone(), atlas.metres.clone()]), Err(Problem::PicksLoading));

    let keys = [&atlas.guide, &atlas.cache, &atlas.metres].map(|oid| Rev::Commit(oid.clone()));
    let mut spread = Picked { list: ListId::History, anchor: keys[0].clone(), keys: keys.into() };
    assert_eq!(Scope::picked(&spread, &listed(&filtered, &spread)), Err(Problem::PicksLoading));
    assert!(spread.retain(&compare::rows(&filtered)));
    let left = Scope::Commits([atlas.guide.clone(), atlas.metres.clone()].into());
    assert_eq!(Scope::picked(&spread, &listed(&filtered, &spread)), Ok(left));
}

#[test]
fn uncommitted_changes_and_unlisted_picks_are_refused_with_a_reason() {
    let commit = |digit: &str| digit.repeat(40);
    let picked = |revs: &[Rev]| Picked { list: ListId::History, anchor: revs[0].clone(), keys: revs.iter().cloned().collect() };
    let (one, two) = (Rev::Commit(commit("1")), Rev::Commit(commit("2")));
    let listed = [commit("1"), commit("2")];
    assert_eq!(Scope::picked(&picked(&[one.clone(), Rev::WorkingTree]), &listed), Err(Problem::WorkingTree));
    assert_eq!(Scope::picked(&picked(&[Rev::WorkingTree]), &listed), Err(Problem::WorkingTree));
    assert_eq!(Scope::picked(&picked(&[one.clone(), two.clone()]), &listed[..1]), Err(Problem::PicksLoading));
    assert_eq!(Scope::picked(&picked(&[one.clone()]), &listed), Ok(Scope::Commit(commit("1"))));
    let both = Scope::picked(&picked(&[two, one]), &listed).unwrap();
    assert_eq!(both, Scope::Commits(listed.into()));
    for problem in [Problem::WorkingTree, Problem::PicksLoading] {
        assert_eq!(both.remedy(&problem), Some(Remedy::ChooseCommits));
        assert!(problem.text().contains("pick"), "{}", problem.text());
    }
    assert!(Problem::PicksLoading.text().contains("a filter may be hiding them"));
}

#[test]
fn a_very_large_selection_is_put_in_order() {
    let sheet = Sheet::new(Remote::Absent);
    let atlas = &sheet.atlas;
    let mut ids = vec![atlas.guide.clone(); 30_000];
    ids.push(atlas.metres.clone());
    let ordered = sheet.local.in_order(&ids).unwrap();
    assert_eq!((ordered.len(), &ordered[0], &ordered[1]), (ids.len(), &atlas.metres, &atlas.guide));
}

#[test]
fn unrelated_histories_and_a_missing_commit_say_different_things() {
    let sheet = Sheet::new(Remote::Hosted);
    let atlas = &sheet.atlas;
    let imported = atlas.imported().unwrap();
    let merge_base = |left: &str, right: &str| private_command(&atlas.root).unwrap().args(["merge-base", left, right]).output().unwrap().status.code();
    assert_eq!(merge_base("origin/main", &imported), Some(1));
    let apart = sheet.refuse(&branch("imported/survey"));
    assert_eq!(apart, Problem::Unrelated { source: "imported/survey".into(), base: "origin/main".into(), shallow: false });
    assert!(apart.text().contains("no commit in common"), "{}", apart.text());
    assert_eq!(branch("imported/survey").remedy(&apart), Some(Remedy::ChooseBase));
    let pushed = Scope::pushed("origin/main", &atlas.cache, &imported).unwrap();
    let apart = sheet.refuse(&pushed);
    assert!(matches!(apart, Problem::Unrelated { .. }));
    assert_eq!(pushed.remedy(&apart), Some(Remedy::ChooseCommits));

    let absent = "0123456789abcdef0123456789abcdef01234567";
    assert_eq!(merge_base("origin/main", absent), Some(128));
    let missing = Problem::Missing { oid: absent.into(), partial: false };
    for scope in [
        Scope::Commit(absent.into()),
        picks(&[absent, &atlas.guide]),
        Scope::pushed("origin/main", absent, &atlas.cache).unwrap(),
        Scope::Branch { branch: atlas::FEATURE.into(), base: Base::Commit(absent.into()) },
    ] {
        assert_eq!(sheet.refuse(&scope), missing, "{scope:?}");
        assert!(scope.remedy(&missing).is_some());
    }
    assert!(missing.text().contains("0123456 is not in this repository"), "{}", missing.text());
    atlas.lose(&atlas.labels).unwrap();
    let lost = Problem::Missing { oid: atlas.labels.clone(), partial: false };
    assert_eq!(sheet.refuse(&branch(atlas::FEATURE)), lost);
    atlas.lose(&atlas.cache).unwrap();
    assert_eq!(sheet.refuse(&against("main", "refs/heads/feature/contours")), Problem::Missing { oid: atlas.cache.clone(), partial: false });
}

#[test]
fn branches_that_merged_into_each_other_use_the_first_base_git_names() {
    let sheet = Sheet::new(Remote::Absent);
    let [north, south, north_merge, _, north_tip, south_tip] = sheet.atlas.crossed().unwrap();
    let mut bases = sheet.lines(&["merge-base", "--all", "cross/south", "cross/north"]);
    let first = sheet.git(&["merge-base", "cross/south", "cross/north"]).trim().to_owned();
    assert_eq!(bases[0], first);
    bases.sort();
    let mut wanted = vec![north, south];
    wanted.sort();
    assert_eq!(bases, wanted);
    let read = sheet.read(&against("cross/north", "refs/heads/cross/south"));
    assert_eq!(read.notes, [Note::SeveralBases]);
    assert!(read.notes[0].text().contains("merged into each other"));
    assert_eq!(read.commits, [&*north_merge, &*north_tip]);
    assert_eq!(net(&read).change, Change { from: first.clone(), to: north_tip.clone() });
    assert_eq!(shown(&net(&read).files), sheet.listed(&first, &north_tip));
    assert_ne!(north_tip, south_tip);
}

#[test]
fn a_reverted_change_leaves_its_commits_to_read_but_no_files() {
    let sheet = Sheet::new(Remote::Hosted);
    let [added, reverted] = sheet.atlas.reverted().unwrap();
    let read = sheet.read(&branch("feature/shading"));
    assert_eq!(read.commits, [&*added, &*reverted]);
    assert!(sheet.listed(&sheet.atlas.lines, &reverted).is_empty());
    assert_eq!(read.empty(), Some(Empty::Files));
    let rows = sheet.local.commits(&read.commits).unwrap();
    let statuses: Vec<_> = rows.iter().map(|row| shown(&sheet.local.group(row).unwrap().files)).collect();
    let shading = |status: &str| vec![(status.to_owned(), "src/shading.rs".to_owned(), None)];
    assert_eq!(statuses, [shading("Added"), shading("Deleted")]);
    assert_eq!(rows[1].subject, "Revert \"Shade steep slopes\"");
}

#[test]
fn renames_and_deletions_are_read_from_the_revision_that_holds_them() {
    let sheet = Sheet::new(Remote::Absent);
    let atlas = &sheet.atlas;
    let renamed = atlas.renamed().unwrap();
    let read = sheet.read(&Scope::Commit(renamed.clone()));
    let files = &net(&read).files;
    assert_eq!(shown(files), sheet.listed(&atlas.lines, &renamed));
    assert_eq!(shown(files), [("Renamed".into(), "docs/reading a sheet.md".into(), Some("docs/guide.md".into()))]);
    let text = patch(&sheet, &net(&read).change, Some(&files[0]));
    assert_eq!(text, git_patch(&sheet, &atlas.lines, &renamed, &[]));
    assert!(text.contains("rename from docs/guide.md") && text.contains("+Fold the sheet") && !text.contains("-# Reading"));
    let gone = Problem::NoFile { path: "docs/guide.md".into(), at: renamed.clone(), folder: false };
    assert_eq!(sheet.local.file(&renamed, Path::new("docs/guide.md")), Err(gone));

    let deleted = atlas.deleted().unwrap();
    let read = sheet.read(&branch("tidy/tests"));
    assert_eq!(shown(&net(&read).files), [("Deleted".into(), "tests/contours.rs".into(), None)]);
    let old = sheet.local.file(&net(&read).change.from, Path::new("tests/contours.rs")).unwrap();
    let Found::File { contents, .. } = old else { panic!("{old:?}") };
    assert_eq!(contents.bytes, atlas.bytes(&atlas.lines, Path::new("tests/contours.rs")).unwrap());
    assert!(sheet.local.file(&deleted, Path::new("tests/contours.rs")).is_err());
}

#[test]
fn files_come_from_their_commit_and_never_from_the_disk() {
    let sheet = Sheet::new(Remote::Absent);
    let atlas = &sheet.atlas;
    let assets = atlas.assets().unwrap();
    let file = |at: &str, path: &str| sheet.local.file(at, Path::new(path)).unwrap();
    let text = |at: &str, path: &str| match file(at, path) {
        Found::File { executable: false, contents } => String::from_utf8(contents.bytes).unwrap(),
        other => panic!("{other:?}"),
    };
    assert_eq!(text(&atlas.guide, "src/contours.rs"), atlas::CONTOURS_LABELLED);
    assert_eq!(text(&atlas.lines, "src/contours.rs"), atlas::CONTOURS);
    assert_eq!(text(&assets, "assets/hills.terrain"), atlas::POINTER);
    let Found::File { contents, .. } = file(&assets, "assets/relief.png") else { panic!() };
    assert_eq!((contents.bytes.as_slice(), contents.cut), (atlas::RELIEF, false));
    assert_eq!(atlas.bytes(&assets, Path::new("assets/relief.png")).unwrap(), atlas::RELIEF);
    assert!(matches!(file(&assets, "scripts/survey.sh"), Found::File { executable: true, .. }));
    assert_eq!(file(&assets, "vendor/projection"), Found::Module(atlas.start.clone()));

    let secret = sheet.dir.path().join("secret.txt");
    fs::write(&secret, "outside the repository\n").unwrap();
    let pointing = Edit::write("notes/plain.txt", "plain\n");
    let link = atlas.commit(62, &[&assets], &[pointing], "Keep plain notes").unwrap();
    fs::remove_file(atlas.root.join("docs/guide.md")).unwrap();
    std::os::unix::fs::symlink(&secret, atlas.root.join("docs/guide.md")).unwrap();
    fs::create_dir(atlas.root.join("notes")).unwrap();
    std::os::unix::fs::symlink(&secret, atlas.root.join("notes/plain.txt")).unwrap();
    assert_eq!(file(&link, "docs/latest"), Found::Link("guide.md".into()));
    assert_eq!(text(&link, "docs/guide.md"), atlas::GUIDE_LABELLED);
    assert_eq!(text(&link, "notes/plain.txt"), "plain\n");
    for outside in ["../secret.txt", "/etc/hosts", "", "docs/../src/tiles.rs"] {
        assert!(sheet.local.file(&link, Path::new(outside)).is_err(), "{outside}");
    }
    for absent in ["docs", "docs/latest/guide.md", "docs/*.md", "nothing.txt"] {
        assert!(matches!(sheet.local.file(&link, Path::new(absent)), Err(Problem::NoFile { folder, .. }) if folder == (absent == "docs")), "{absent}");
    }

    let odd = OsStr::from_bytes(b"maps/\xff\xfe [1]*.txt");
    let kept = atlas.commit(63, &[&assets], &[Edit::write(odd.as_bytes(), "odd name\n")], "Keep an odd name").unwrap();
    let read = sheet.read(&Scope::Commit(kept.clone()));
    assert_eq!(net(&read).files[0].path, Path::new(odd));
    assert!(patch(&sheet, &net(&read).change, Some(&net(&read).files[0])).contains("+odd name"));
    let Found::File { contents, .. } = sheet.local.file(&kept, Path::new(odd)).unwrap() else { panic!() };
    assert_eq!(contents.bytes, b"odd name\n");

    let long = "a line of the long survey\n".repeat(60_000);
    let big = atlas.commit(64, &[&assets], &[Edit::write("survey.txt", &long)], "Keep the long survey").unwrap();
    let Found::File { contents, .. } = file(&big, "survey.txt") else { panic!() };
    assert_eq!((contents.cut, contents.size, contents.bytes.len()), (true, long.len() as u64, crate::file_view::FILE_LIMIT));
    let read = sheet.read(&Scope::Commit(big));
    assert!(sheet.local.patch(&net(&read).change, None, DiffOptions::default()).unwrap().truncated);
}

#[test]
fn a_long_history_is_listed_whole_before_its_details_are_paged() {
    let sheet = Sheet::new(Remote::Absent);
    let atlas = &sheet.atlas;
    let mut stream = String::new();
    for step in 1..=450u32 {
        stream.push_str("commit refs/heads/feature/long\n");
        stream.push_str("committer Cedar Contributor <cedar@example.invalid> 1772442000 +0000\n");
        let message = format!("Step {step}");
        stream.push_str(&format!("data {}\n{message}\n", message.len()));
        if step == 1 {
            stream.push_str(&format!("from {}\n", atlas.lines));
        }
        let text = format!("{step}\n");
        stream.push_str(&format!("M 100644 inline steps.txt\ndata {}\n{text}\n", text.len()));
    }
    let file = sheet.dir.path().join("stream");
    fs::write(&file, stream).unwrap();
    let status = atlas.command().unwrap().args(["fast-import", "--quiet"]).stdin(fs::File::open(&file).unwrap()).status().unwrap();
    assert!(status.success());
    let read = sheet.read(&branch("feature/long"));
    assert_eq!(read.commits.len(), 450);
    assert_eq!(read.commits, sheet.lines(&["rev-list", "--reverse", "main..feature/long"]));
    let subjects = |range: std::ops::Range<usize>| -> Vec<String> {
        sheet.local.commits(&read.commits[range]).unwrap().into_iter().map(|row| row.subject).collect()
    };
    assert_eq!(subjects(0..2), ["Step 1", "Step 2"]);
    let all = subjects(0..450);
    assert_eq!((all.len(), &*all[199], &*all[200], &*all[449]), (450, "Step 200", "Step 201", "Step 450"));
    assert!(sheet.local.commits(&[]).unwrap().is_empty());
}

fn script(path: &Path, text: &str) {
    fs::write(path, format!("#!/bin/sh\n{text}\n")).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

#[test]
fn configured_programs_hooks_and_edited_attributes_play_no_part() {
    let sheet = Sheet::new(Remote::Hosted);
    let atlas = &sheet.atlas;
    let assets = atlas.assets().unwrap();
    let ran = sheet.dir.path().join("ran");
    let program = sheet.dir.path().join("program.sh");
    script(&program, &format!("echo \"$0 $*\" >> '{}'\ncat \"$1\" 2>/dev/null\nexit 0", ran.display()));
    let program = program.to_str().unwrap();
    let hooks = sheet.dir.path().join("hooks");
    fs::create_dir(&hooks).unwrap();
    for hook in ["post-index-change", "reference-transaction", "pre-auto-gc", "post-checkout"] {
        script(&hooks.join(hook), &format!("echo {hook} >> '{}'", ran.display()));
    }
    for (key, value) in [
        ("diff.external", program),
        ("diff.lfs.command", program),
        ("diff.lfs.textconv", program),
        ("diff.plain.textconv", program),
        ("diff.plain.command", program),
        ("filter.lfs.smudge", program),
        ("filter.lfs.process", program),
        ("core.fsmonitor", program),
        ("core.hooksPath", hooks.to_str().unwrap()),
        ("core.pager", program),
        ("core.sshCommand", program),
        ("credential.helper", program),
        ("core.askPass", program),
        ("gpg.program", program),
        ("log.showSignature", "true"),
        ("diff.submodule", "log"),
        ("diff.suppressBlankEmpty", "true"),
    ] {
        sheet.git(&["config", "--local", key, value]);
    }
    fs::write(atlas.root.join(".git/info/attributes"), "*.rs diff=plain\n").unwrap();
    let before = sheet.state();
    assert!(ran.exists(), "the configured programs never ran for an ordinary diff");
    fs::remove_file(&ran).unwrap();

    let read = sheet.read(&Scope::Branch { branch: "feature/assets".into(), base: Base::Suggested });
    assert_eq!(net(&read).change.to, assets);
    let whole = patch(&sheet, &net(&read).change, None);
    for file in &net(&read).files {
        patch(&sheet, &net(&read).change, Some(file));
        sheet.local.file(&assets, &file.path).unwrap();
    }
    for row in sheet.local.commits(&read.commits).unwrap() {
        sheet.local.group(&row).unwrap();
        sheet.local.message(&row.oid).unwrap();
    }
    sheet.read(&picks(&[&atlas.metres, &atlas.guide]));
    assert!(!ran.exists(), "{}", fs::read_to_string(&ran).unwrap());
    assert!(whole.contains("+    let label = (step % LABEL_EVERY == 0)"));
    assert!(whole.contains(&format!("+Subproject commit {}", atlas.start)));
    assert_eq!(fs::read(atlas.root.join(".git/index")).unwrap(), before.0);

    fs::remove_file(atlas.root.join(".git/info/attributes")).unwrap();
    fs::write(atlas.root.join(".gitattributes"), "*.rs binary\n").unwrap();
    assert!(sheet.repo.commit_diff(&atlas.labels).unwrap().text.contains("Binary files"));
    let labels = sheet.read(&Scope::Commit(atlas.labels.clone()));
    assert!(patch(&sheet, &net(&labels).change, None).contains("+const LABEL_EVERY: usize = 5;"));
}

#[test]
fn a_confined_repository_has_no_network_command() {
    let sheet = Sheet::new(Remote::Hosted);
    assert!(sheet.repo.network_command().is_ok());
    let confined = sheet.local.repository();
    assert_eq!(confined.network_command().unwrap_err(), crate::repository::CONFINED);
    assert!(confined.network_command_with(true).is_err());
    let environment = |command: std::process::Command, name: &str| {
        command.get_envs().find(|(key, _)| *key == name).and_then(|(_, value)| value.map(OsStr::to_owned))
    };
    assert_eq!(environment(confined.read_command(), "GIT_NO_LAZY_FETCH").as_deref(), Some(OsStr::new("1")));
    assert_eq!(environment(confined.command(), "GIT_ALLOW_PROTOCOL").as_deref(), Some(OsStr::new("")));
    for name in ["GIT_NO_LAZY_FETCH", "GIT_ALLOW_PROTOCOL", "GIT_ATTR_SOURCE"] {
        assert_eq!(environment(sheet.repo.read_command(), name), None, "{name}");
    }
}

#[test]
fn contents_left_out_of_a_partial_clone_are_reported_and_never_fetched() {
    let sheet = Sheet::new(Remote::Plain);
    let atlas = &sheet.atlas;
    let renamed = atlas.renamed().unwrap();
    sheet.git(&["push", "-q", "origin", atlas::FEATURE, "docs/rename"]);
    let bare = atlas.bare.to_str().unwrap();
    for key in ["uploadpack.allowFilter", "uploadpack.allowAnySHA1InWant"] {
        sheet.git(&["--git-dir", bare, "config", key, "true"]);
    }
    let root = sheet.dir.path().join("partial");
    let address = format!("file://{bare}");
    sheet.git(&["clone", "-q", "--no-checkout", "--filter=blob:none", &address, root.to_str().unwrap()]);
    let within = |args: &[&str]| private_command(&root).unwrap().args(args).output().unwrap();
    let asked = sheet.dir.path().join("asked");
    let upload = sheet.dir.path().join("upload-pack.sh");
    let program = Repository::agent_program().unwrap();
    script(&upload, &format!("echo asked >> '{}'\nexec '{}' upload-pack \"$@\"", asked.display(), program.display()));
    assert!(within(&["config", "remote.origin.uploadpack", upload.to_str().unwrap()]).status.success());
    assert!(within(&["branch", "-q", atlas::FEATURE, "origin/feature/contours"]).status.success());
    let objects = || {
        let listed = private_command(&root).unwrap().env("GIT_NO_LAZY_FETCH", "1").args(["count-objects", "-v"]).output().unwrap();
        String::from_utf8(listed.stdout).unwrap()
    };
    let before = objects();

    let repo = opened(&root).unwrap();
    let local = Local::of(&repo);
    let scope = branch(atlas::FEATURE);
    let read = local.resolve(&scope, Some(OsStr::new("refs/remotes/origin/main"))).unwrap();
    assert_eq!(read.commits, [&*atlas.metres, &*atlas.labels, &*atlas.guide]);
    assert_eq!(paths(&net(&read).files), ["docs/guide.md", "src/contours.rs", "src/tiles.rs", "tests/contours.rs"]);
    assert_eq!(local.message(&atlas.labels).unwrap().subject, "Label contours every 100 m");
    let blob = atlas.id(&format!("{}:src/contours.rs", atlas.guide)).unwrap();
    let absent = Problem::Missing { oid: blob.clone(), partial: true };
    assert_eq!(local.file(&atlas.guide, Path::new("src/contours.rs")), Err(absent.clone()));
    assert!(absent.text().contains("has not been downloaded"), "{}", absent.text());
    let contours = net(&read).files.iter().find(|file| file.path == Path::new("src/contours.rs"));
    let refused = local.patch(&net(&read).change, contours, DiffOptions::default()).unwrap_err();
    assert!(matches!(refused, Problem::Missing { partial: true, .. }), "{refused:?}");
    let moved = local.resolve(&Scope::Commit(renamed), None).unwrap();
    assert_eq!(moved.notes, [Note::RenamesUnseen]);
    assert_eq!(
        shown(&net(&moved).files),
        [("Deleted".into(), "docs/guide.md".into(), None), ("Added".into(), "docs/reading a sheet.md".into(), None)]
    );
    assert!(!asked.exists(), "a local read asked the remote for objects");
    assert_eq!(objects(), before);

    assert!(repo.commit_path_diff(&atlas.labels, Path::new("src/contours.rs"), None).unwrap().text.contains("+const LABEL_EVERY"));
    assert!(asked.exists(), "the remote records no fetch, so this proves nothing");
}

#[test]
fn a_partial_clone_reads_what_it_holds_without_its_attributes_or_trees() {
    let sheet = Sheet::new(Remote::Plain);
    let atlas = &sheet.atlas;
    let assets = atlas.assets().unwrap();
    let edit = Edit::write("docs/guide.md", "# Reading an atlas sheet\n");
    let shorter = atlas.commit(65, &[&assets], &[edit], "Shorten the guide").unwrap();
    atlas.branch("feature/assets", &shorter).unwrap();
    sheet.git(&["push", "-q", "origin", "feature/assets"]);
    let bare = atlas.bare.to_str().unwrap();
    for key in ["uploadpack.allowFilter", "uploadpack.allowAnySHA1InWant"] {
        sheet.git(&["--git-dir", bare, "config", key, "true"]);
    }
    let clone = |name: &str, filter: &str| {
        let root = sheet.dir.path().join(name);
        sheet.git(&["clone", "-q", "--no-checkout", filter, &format!("file://{bare}"), root.to_str().unwrap()]);
        root
    };
    let root = clone("blobless", "--filter=blob:none");
    for at in [&assets, &shorter] {
        let blob = atlas.id(&format!("{at}:docs/guide.md")).unwrap();
        assert!(private_command(&root).unwrap().args(["cat-file", "blob", &blob]).output().unwrap().status.success());
    }
    let local = Local::of(&opened(&root).unwrap());
    let attributes = atlas.id(&format!("{shorter}:.gitattributes")).unwrap();
    assert_eq!(local.file(&shorter, Path::new(".gitattributes")), Err(Problem::Missing { oid: attributes, partial: true }));
    let read = local.resolve(&Scope::Commit(shorter.clone()), None).unwrap();
    let text = local.patch(&net(&read).change, None, DiffOptions::default()).unwrap().text;
    assert_eq!(text, git_patch(&sheet, &assets, &shorter, &[]));
    assert!(read.notes.is_empty());

    let guide = Path::new("docs/guide.md");
    let absent = |name: &str| Err(Problem::Missing { oid: atlas.id(&format!("{shorter}{name}")).unwrap(), partial: true });
    let rooted = Local::of(&opened(&clone("rooted", "--filter=tree:1")).unwrap());
    assert_eq!(rooted.file(&shorter, guide), absent(":docs"));
    let bare_history = Local::of(&opened(&clone("treeless", "--filter=tree:0")).unwrap());
    assert_eq!(bare_history.file(&shorter, guide), absent("^{tree}"));
    let unknown = "0123456789abcdef0123456789abcdef01234567";
    assert_eq!(bare_history.file(unknown, guide), Err(Problem::Missing { oid: unknown.into(), partial: true }));
    assert_eq!(sheet.local.file(unknown, guide), Err(Problem::Missing { oid: unknown.into(), partial: false }));
    assert_eq!(bare_history.message(&shorter).unwrap().subject, "Shorten the guide");
    let read = bare_history.resolve(&Scope::Commit(shorter.clone()), None).unwrap();
    assert_eq!((read.net, read.commits.as_slice()), (None, std::slice::from_ref(&shorter)));
    let row = bare_history.commits(&read.commits).unwrap().pop().unwrap();
    let refused = bare_history.group(&row).unwrap_err();
    assert!(matches!(refused, Problem::Missing { partial: true, .. }), "{refused:?}");
}

#[test]
fn a_commit_without_a_message_is_listed_by_words() {
    assert_eq!(super::state::subject(""), "No commit message");
    assert_eq!(super::state::subject(" "), "No commit message");
    assert_eq!(super::state::subject("Label contours"), "Label contours");
}

#[test]
fn a_branch_with_nothing_of_its_own_names_both_sides() {
    let sheet = Sheet::new(Remote::Hosted);
    let said = |scope: &Scope| {
        let read = sheet.read(scope);
        assert_eq!(read.empty(), Some(Empty::Commits));
        scope.settled_by(&read)
    };
    assert_eq!(said(&branch("main")).as_deref(), Some("Every commit on main is already in origin/main."));
    assert_eq!(said(&against("main", "refs/heads/main")).as_deref(), Some("Every commit on main is already in main."));
    let at = Scope::Branch { branch: "main".into(), base: Base::Commit(sheet.atlas.cache.clone()) };
    let words = format!("Every commit on main is already in {}.", &sheet.atlas.cache[..7]);
    assert_eq!(said(&at), Some(words));
}

#[test]
fn a_shallow_clone_says_where_its_history_stops() {
    let sheet = Sheet::new(Remote::Plain);
    let atlas = &sheet.atlas;
    sheet.git(&["push", "-q", "origin", atlas::FEATURE]);
    let root = sheet.dir.path().join("shallow");
    let address = format!("file://{}", atlas.bare.display());
    sheet.git(&["clone", "-q", "--no-single-branch", "--depth=1", &address, root.to_str().unwrap()]);
    assert!(private_command(&root).unwrap().args(["branch", "-q", atlas::FEATURE, "origin/feature/contours"]).status().unwrap().success());
    let local = Local::of(&opened(&root).unwrap());
    let edge = local.resolve(&Scope::Commit(atlas.guide.clone()), None).unwrap();
    assert_eq!((&*net(&edge).change.from, &edge.notes), (EMPTY_TREE, &vec![Note::EarlierMissing(atlas.guide.clone())]));
    let apart = local.resolve(&branch(atlas::FEATURE), Some(OsStr::new("refs/remotes/origin/main"))).unwrap_err();
    assert!(matches!(apart, Problem::Unrelated { shallow: true, .. }));
    assert!(apart.text().contains("only recent history"), "{}", apart.text());
}

#[test]
fn a_shallow_clone_says_when_a_list_may_be_wrong() {
    let sheet = Sheet::new(Remote::Absent);
    let atlas = &sheet.atlas;
    let step = |parents: &[&str], name: &str| atlas.commit(70, parents, &[Edit::write(name, "kept\n")], &format!("Keep {name}")).unwrap();
    let mut line = vec![step(&[], "m0")];
    for at in 1..10 {
        line.push(step(&[&line[at - 1]], &format!("m{at}")));
    }
    let chain = |from: &str, names: &[&str]| names.iter().fold(vec![from.to_owned()], |mut made, name| {
        made.push(step(&[&made[made.len() - 1]], name));
        made
    });
    let mut scenes = Vec::new();

    let early = chain(&line[0], &["f0", "f1", "f2"]);
    let merge = step(&[&early[3], &line[1]], "f2");
    let tip = step(&[&merge], "f9");
    scenes.push(("missing", 3, &line[1], tip.clone(), vec![early[3].clone(), merge, tip], true));

    let one = step(&[&line[1]], "f1");
    let merge = step(&[&one, &line[5]], "f1");
    let tip = step(&[&merge], "f2");
    scenes.push(("extra", 4, &line[5], tip.clone(), vec![line[1].clone(), one.clone(), merge, tip], true));

    let merge = step(&[&one, &line[9]], "f1");
    scenes.push(("unseen", 5, &line[9], merge.clone(), vec![line[0].clone(), line[1].clone(), one, merge], true));

    let plain = chain(&line[8], &["p1", "p2"]);
    scenes.push(("sound", 4, &line[9], plain[2].clone(), plain[1..].to_vec(), false));

    let source = format!("file://{}", atlas.root.display());
    for (name, depth, base, tip, shown, cut) in scenes {
        atlas.branch("shallow/base", base).unwrap();
        atlas.branch("shallow/topic", &tip).unwrap();
        let truth = sheet.lines(&["rev-list", &tip, "--not", base]);
        assert_eq!(truth.iter().collect::<BTreeSet<_>>() != shown.iter().collect(), cut, "{name}");
        let root = sheet.dir.path().join(name);
        sheet.git(&["clone", "-q", "--no-checkout", "--no-single-branch", &format!("--depth={depth}"), &source, root.to_str().unwrap()]);
        let edges = fs::read_to_string(root.join(".git/shallow")).unwrap();
        if name == "unseen" {
            assert!(shown.iter().all(|oid| !edges.contains(oid.as_str())));
        }
        let local = Local::of(&opened(&root).unwrap());
        let read = local.resolve(&Scope::pushed("origin/topic", base, &tip).unwrap(), None).unwrap();
        assert_eq!(read.commits.iter().collect::<BTreeSet<_>>(), shown.iter().collect(), "{name}");
        let noted = read.notes.iter().filter(|note| matches!(note, Note::HistoryCut(_))).count();
        assert_eq!(noted, usize::from(cut), "{name}: {:?}", read.notes);
        private_command(&root).unwrap().args(["branch", "-q", "topic", &tip]).status().unwrap();
        let read = local.resolve(&against("topic", "refs/remotes/origin/shallow/base"), None).unwrap();
        assert_eq!(read.notes.contains(&Note::HistoryCut("origin/shallow/base".into())), cut, "{name}: {:?}", read.notes);
    }

    let side = chain(&line[7], &["s1", "s2", "s3", "s4", "s5"]);
    let old = step(&[&side[5], &line[8]], "s5");
    atlas.branch("shallow/base", &line[8]).unwrap();
    atlas.branch("shallow/topic", &old).unwrap();
    let root = sheet.dir.path().join("count");
    sheet.git(&["clone", "-q", "--no-checkout", "--no-single-branch", "--depth=4", &source, root.to_str().unwrap()]);
    let pushed = Scope::pushed("origin/topic", &old, &line[8]).unwrap();
    assert_eq!(sheet.read(&pushed).notes, [Note::Replaced(6)]);
    let read = Local::of(&opened(&root).unwrap()).resolve(&pushed, None).unwrap();
    let cut = Note::HistoryCut(old[..7].to_owned());
    assert!(cut.text().contains("only part of the history"), "{}", cut.text());
    assert_eq!((read.empty(), read.notes), (Some(Empty::Commits), vec![Note::Replaced(4), cut]));
}

#[test]
fn a_moved_submodule_is_listed_whatever_the_disk_or_settings_say() {
    let sheet = Sheet::new(Remote::Absent);
    let atlas = &sheet.atlas;
    let assets = atlas.assets().unwrap();
    let moved = atlas.commit(66, &[&assets], &[Edit::module("vendor/projection", &atlas.lines)], "Move the projection").unwrap();
    let fuller = format!("{}\nFold the sheet along the marked edge.\n", atlas::GUIDE_LABELLED);
    let edits = [Edit::module("vendor/projection", &atlas.lines), Edit::remove("docs/guide.md"), Edit::write("docs/sheet.md", &fuller)];
    let both = atlas.commit(67, &[&assets], &edits, "Move the projection and the guide").unwrap();
    atlas.lose(&atlas.id(&format!("{both}:docs/sheet.md")).unwrap()).unwrap();
    let check = || {
        let read = sheet.read(&Scope::Commit(moved.clone()));
        assert_eq!(shown(&net(&read).files), [("Modified".into(), "vendor/projection".into(), None)]);
        assert_eq!(read.empty(), None);
        for file in [None, net(&read).files.first()] {
            assert!(patch(&sheet, &net(&read).change, file).contains(&format!("+Subproject commit {}", atlas.lines)));
        }
        let read = sheet.read(&Scope::Commit(both.clone()));
        assert_eq!(paths(&net(&read).files), ["docs/guide.md", "docs/sheet.md", "vendor/projection"]);
        assert_eq!(read.notes, [Note::RenamesUnseen]);
    };
    check();
    let (from, to) = (Rev::Commit(assets.clone()), Rev::Commit(moved.clone()));
    let compared = || sheet.repo.compared_files(&from, &to, false).unwrap().1.len();
    assert_eq!(compared(), 1);
    let entry = "[submodule \"projection\"]\n\tpath = vendor/projection\n\turl = ../projection\n\tignore = all\n";
    fs::write(atlas.root.join(".gitmodules"), entry).unwrap();
    assert_eq!(compared(), 0);
    check();
    fs::remove_file(atlas.root.join(".gitmodules")).unwrap();
    sheet.git(&["config", "--local", "diff.ignoreSubmodules", "all"]);
    assert_eq!(compared(), 0);
    check();
}

#[test]
fn the_patch_of_one_file_holds_no_other_when_a_file_and_a_folder_swap() {
    let sheet = Sheet::new(Remote::Absent);
    let atlas = &sheet.atlas;
    let long = "a line of the long survey\n".repeat(60_000);
    let kept = [
        Edit::write("layers", "roads\n"),
        Edit::write("legend/key", "key\n"),
        Edit::link("latest", "legend"),
        Edit::write("plan", CONTOUR_LIST),
        Edit::write("old", SPOT_LIST),
    ];
    let before = atlas.commit(68, &[&atlas.guide], &kept, "Keep layers").unwrap();
    let edits = [
        Edit::remove("layers"),
        Edit::write("layers/rivers", "rivers\n"),
        Edit::write("layers/survey", &long),
        Edit::remove("legend/key"),
        Edit::write("legend", "all keys\n"),
        Edit::write("latest", "plain\n"),
        Edit::remove("plan"),
        Edit::write("plan/first", CONTOUR_LIST),
        Edit::write("plan/second", "second\n"),
    ];
    let after = atlas.commit(69, &[&before], &edits, "Swap files and folders").unwrap();
    let read = sheet.read(&Scope::Commit(after.clone()));
    let files = &net(&read).files;
    assert_eq!(shown(files), sheet.listed(&before, &after));
    assert_eq!(paths(files), ["latest", "layers", "layers/rivers", "layers/survey", "legend", "legend/key", "plan/first", "plan/second"]);
    let whole = git_patch(&sheet, &before, &after, &[]);
    let mut sections: Vec<String> = Vec::new();
    for line in whole.split_inclusive('\n') {
        match sections.last_mut() {
            Some(last) if !line.starts_with("diff --git ") || last.starts_with(line) => last.push_str(line),
            _ => sections.push(line.to_owned()),
        }
    }
    assert_eq!(sections.len(), files.len());
    assert_eq!(sections[0].matches("diff --git ").count(), 2);
    for (file, section) in files.iter().zip(&sections) {
        let alone = sheet.local.patch(&net(&read).change, Some(file), DiffOptions::default()).unwrap();
        assert_eq!(alone.truncated, file.path == Path::new("layers/survey"), "{}", file.path.display());
        assert!(if alone.truncated { section.starts_with(&alone.text) } else { *section == alone.text }, "{}", alone.text);
        assert_eq!(alone.hunks.len(), if alone.truncated { 0 } else { section.matches("\n@@ ").count() });
    }

    let mixed = [Edit::remove("plan"), Edit::remove("old"), Edit::write("plan/spots", SPOT_LIST)];
    let after = atlas.commit(70, &[&before], &mixed, "Put the old list in place of the plan").unwrap();
    let read = sheet.read(&Scope::Commit(after));
    let gone = &net(&read).files[0];
    assert_eq!(shown(&net(&read).files), [("Deleted".into(), "plan".into(), None), ("Renamed".into(), "plan/spots".into(), Some("old".into()))]);
    let text = patch(&sheet, &net(&read).change, Some(gone));
    assert!(text.contains("deleted file mode") && text.matches("diff --git ").count() == 1, "{text}");
}

fn survey(rows: impl Iterator<Item = u32>) -> String {
    rows.map(|row| format!("point {row} of the survey\n")).collect()
}

fn surveyed(sheet: &Sheet) -> (Change, ChangedFile) {
    let atlas = &sheet.atlas;
    let before = survey(1..=300);
    let after = before
        .replace("point 40 of the survey\n", "point 40 was measured twice\n")
        .replace("point 150 of the survey\npoint 151 of the survey\n", "")
        .replace("point 280 of the survey\n", "point 280 of the survey\na cairn\na spring\n");
    let first = atlas.commit(80, &[&atlas.lines], &[Edit::write("survey.txt", before)], "Survey the ridge").unwrap();
    let second = atlas.commit(81, &[&first], &[Edit::write("survey.txt", after)], "Correct the survey").unwrap();
    let file = ChangedFile { path: "survey.txt".into(), status: "Modified", from: None, submodule: None };
    (Change { from: first, to: second }, file)
}

fn git_changes(sheet: &Sheet, change: &Change, path: &str) -> Vec<(Side, u32)> {
    let text = sheet.git(&["diff", "--unified=0", &change.from, &change.to, "--", path]);
    let range = |part: &str| {
        let (start, count) = part[1..].split_once(',').unwrap_or((&part[1..], "1"));
        (start.parse::<u32>().unwrap(), count.parse::<u32>().unwrap())
    };
    text.lines()
        .filter(|line| line.starts_with("@@ "))
        .map(|line| {
            let parts: Vec<&str> = line.split(' ').collect();
            match (range(parts[1]), range(parts[2])) {
                (_, (start, count)) if count > 0 => (Side::New, start),
                ((start, _), _) => (Side::Old, start),
            }
        })
        .collect()
}

fn code(doc: &DiffDoc, row: usize) -> &str {
    doc.code(&doc.lines[row])
}

fn text_of(doc: &DiffDoc) -> String {
    (0..doc.lines.len()).map(|row| code(doc, row).to_owned() + "\n").collect()
}

#[test]
fn every_change_is_found_at_the_line_git_gives_it_in_the_file_and_in_its_diff() {
    let sheet = Sheet::new(Remote::Absent);
    let (change, file) = surveyed(&sheet);
    let page = Page::read(&sheet.local, &change, &file, false);
    let (text, diff) = (&page.text.as_ref().unwrap().doc, &page.diff.as_ref().unwrap().doc);
    assert_eq!(text_of(text), sheet.git(&["show", &format!("{}:survey.txt", change.to)]));
    let wanted = git_changes(&sheet, &change, "survey.txt");
    assert_eq!(page.changes.iter().map(|place| (place.side, place.line)).collect::<Vec<_>>(), wanted);
    assert_eq!(wanted.len(), 3);

    let starts = |doc: &DiffDoc| page.changes.iter().map(|&place| places::start_of(doc, place).unwrap()).collect::<Vec<_>>();
    let shown: Vec<&str> = starts(text).into_iter().map(|row| code(text, row)).collect();
    assert_eq!(shown, ["point 40 was measured twice", "point 152 of the survey", "a cairn"]);
    let shown: Vec<&str> = starts(diff).into_iter().map(|row| diff.text(&diff.lines[row])).collect();
    assert_eq!(shown, ["-point 40 of the survey", "-point 150 of the survey", "+a cairn"]);
}

#[test]
fn a_place_survives_the_way_from_the_file_to_the_diff_and_back() {
    let sheet = Sheet::new(Remote::Absent);
    let (change, file) = surveyed(&sheet);
    let page = Page::read(&sheet.local, &change, &file, false);
    let (text, diff) = (&page.text.as_ref().unwrap().doc, &page.diff.as_ref().unwrap().doc);
    for (row, line) in diff.lines.iter().enumerate().filter(|(_, line)| line.kind.is_code()) {
        let place = places::place_of(diff, row).unwrap();
        assert_eq!(places::row_of(diff, place), Some(row), "{}", diff.text(line));
        let beside = places::row_of(text, place).unwrap();
        if line.kind != Kind::Deleted {
            assert_eq!(code(text, beside), diff.code(line));
            assert_eq!(places::row_of(diff, places::place_of(text, beside).unwrap()), Some(row));
        }
    }
    let far = places::place_of(text, 79).unwrap();
    assert_eq!(far, Place { side: Side::New, line: 80, beside: 80 });
    let near = places::row_of(diff, far).unwrap();
    assert_eq!(diff.code(&diff.lines[near]), "point 43 of the survey");
    let whole = Page::read(&sheet.local, &change, &file, true);
    let whole = &whole.diff.as_ref().unwrap().doc;
    let same = places::row_of(whole, far).unwrap();
    assert_eq!(whole.code(&whole.lines[same]), "point 80 of the survey");
}

#[test]
fn a_deleted_file_is_read_as_it_was_before() {
    let sheet = Sheet::new(Remote::Absent);
    let deleted = sheet.atlas.deleted().unwrap();
    let read = sheet.read(&Scope::Commit(deleted.clone()));
    let page = Page::read(&sheet.local, &net(&read).change, &net(&read).files[0], false);
    let shown = page.text.as_ref().unwrap();
    assert_eq!(text_of(&shown.doc), sheet.git(&["show", &format!("{deleted}^:tests/contours.rs")]));
    assert_eq!(shown.warnings, ["This file is deleted. Here it is as it was before."]);
    assert_eq!(places::place_of(&shown.doc, 4), Some(Place { side: Side::Old, line: 5, beside: 5 }));
}

#[test]
fn each_kind_of_content_says_what_it_is() {
    let sheet = Sheet::new(Remote::Absent);
    let atlas = &sheet.atlas;
    let assets = atlas.assets().unwrap();
    let read = sheet.read(&Scope::Commit(assets.clone()));
    let page = |path: &str| {
        let file = net(&read).files.iter().find(|file| file.path == Path::new(path)).unwrap();
        Page::read(&sheet.local, &net(&read).change, file, false)
    };
    let said = |page: &Page| page.text.as_ref().unwrap().said.clone();

    let pointer = page("assets/hills.terrain");
    let size = atlas::POINTER.lines().find_map(|line| line.strip_prefix("size ")).unwrap();
    assert_eq!(pointer.kind, Some("Git LFS"));
    assert!(matches!(pointer.diff.as_ref().unwrap().doc.state, PatchState::Lfs { .. }));
    let text = said(&pointer).unwrap();
    assert!(text.contains("LFS object") && text.contains("Reading here never downloads the file itself."), "{size}: {text}");
    assert_eq!(pointer.diff.as_ref().unwrap().said.as_ref(), Some(&text));

    let link = page("docs/latest");
    assert_eq!(link.kind, Some("Symbolic link"));
    let to = sheet.git(&["cat-file", "blob", &format!("{assets}:docs/latest")]);
    assert_eq!(said(&link), Some(format!("This is a symbolic link to {to}. Only the link is kept here, not the file it leads to.")));

    let module = page("vendor/projection");
    let at = sheet.git(&["rev-parse", "--short=7", &format!("{assets}:vendor/projection")]);
    assert_eq!(module.kind, Some("Submodule"));
    assert_eq!(said(&module), Some(format!("This is a submodule at {}. Its files are kept in a repository of their own.", at.trim())));

    let picture = page("assets/relief.png");
    assert_eq!(picture.kind, Some("Image"));
    assert!(picture.text.as_ref().unwrap().image.is_some() && picture.readable());
    assert!(picture.diff.as_ref().unwrap().image.is_some());

    let edits = [
        Edit::write("empty.txt", ""),
        Edit::write("blob.bin", [0u8, 1, 2, 3, 0, 255]),
        Edit::write("bytes.txt", b"caf\xe9 in Latin 1\n"),
    ];
    let odd = atlas.commit(82, &[&atlas.guide], &edits, "Add odd files").unwrap();
    let read = sheet.read(&Scope::Commit(odd));
    let mut words = net(&read).files.iter().map(|file| {
        let page = Page::read(&sheet.local, &net(&read).change, file, false);
        (file.path.to_string_lossy().into_owned(), page.kind, said(&page), page.readable())
    });
    let binary = "This is a binary file (6 bytes), so it is not shown as text.";
    assert_eq!(words.next(), Some(("blob.bin".to_owned(), Some("Binary"), Some(binary.to_owned()), false)));
    assert_eq!(words.next().map(|(path, kind, _, readable)| (path, kind, readable)), Some(("bytes.txt".to_owned(), None, true)));
    assert_eq!(words.next(), Some(("empty.txt".to_owned(), None, Some(crate::diff_doc::EMPTY_FILE.to_owned()), false)));
    assert_eq!(words.next(), None);
}

#[test]
fn a_change_of_mode_alone_shows_the_file_and_says_so() {
    let sheet = Sheet::new(Remote::Absent);
    let root = &sheet.atlas.root;
    sheet.git(&["checkout", "-qf", atlas::FEATURE]);
    let path = root.join("src/tiles.rs");
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    sheet.git(&["commit", "-qm", "Make the tiles a program", "--", "src/tiles.rs"]);
    let read = sheet.read(&Scope::Commit(sheet.atlas.id("HEAD").unwrap()));
    let page = Page::read(&sheet.local, &net(&read).change, &net(&read).files[0], false);
    let shown = page.text.as_ref().unwrap();
    assert_eq!(text_of(&shown.doc), sheet.git(&["show", "HEAD:src/tiles.rs"]));
    assert_eq!((shown.warnings.as_slice(), page.changes.len()), (&[crate::diff_doc::mode_only_text(0o100644, 0o100755)][..], 0));
    assert_eq!(page.diff.as_ref().unwrap().said, Some(crate::diff_doc::mode_only_text(0o100644, 0o100755)));
}

#[test]
fn a_file_larger_than_the_limit_is_never_shown_as_whole() {
    let sheet = Sheet::new(Remote::Absent);
    let atlas = &sheet.atlas;
    let long: String = (0..90_000).map(|row| format!("{row},0,328\n")).collect();
    let oid = atlas.commit(83, &[&atlas.lines], &[Edit::write("survey.csv", &long)], "Import every height").unwrap();
    let read = sheet.read(&Scope::Commit(oid));
    let page = Page::read(&sheet.local, &net(&read).change, &net(&read).files[0], false);
    let (text, diff) = (page.text.as_ref().unwrap(), page.diff.as_ref().unwrap());
    assert!(long.len() > 1024 * 1024);
    assert!(text.warnings.iter().any(|said| said == crate::file_view::CUT), "{:?}", text.warnings);
    assert!(text.doc.lines.len() < long.lines().count());
    assert_eq!(diff.doc.state, PatchState::Truncated);
    assert!(diff.warnings.iter().any(|said| said == crate::diff_doc::truncated_text(false)), "{:?}", diff.warnings);
}

#[test]
fn a_change_past_the_part_shown_is_counted_and_never_placed_on_another_line() {
    let sheet = Sheet::new(Remote::Absent);
    let atlas = &sheet.atlas;
    let row = |row: u32| format!("{row},0,328\n");
    let long: String = (1..=120_000).map(row).collect();
    let edited = long.replacen(&row(40), "40,1,328\n", 1).replacen(&row(110_001), "110001,1,328\n", 1);
    let before = atlas.commit(90, &[&atlas.lines], &[Edit::write("survey.csv", &long)], "Import every height").unwrap();
    let after = atlas.commit(91, &[&before], &[Edit::write("survey.csv", &edited)], "Correct two heights").unwrap();
    let read = sheet.read(&Scope::Commit(after));
    let page = Page::read(&sheet.local, &net(&read).change, &net(&read).files[0], false);
    let (text, diff) = (page.text.as_ref().unwrap(), page.diff.as_ref().unwrap());
    assert_eq!(page.changes.iter().map(|place| place.line).collect::<Vec<_>>(), [40, 110_001]);
    assert!(text.doc.lines.len() < 110_001);
    let starts = |doc: &DiffDoc| page.changes.iter().map(|&place| places::start_of(doc, place)).collect::<Vec<_>>();
    assert_eq!(starts(&text.doc), [Some(39), None]);
    assert!(starts(&diff.doc).iter().all(Option::is_some));
    assert_eq!((page.hidden(View::File), page.hidden(View::Diff)), (1, 0));
    assert_eq!((text.partial, diff.partial), (true, false));
}

#[test]
fn a_lost_file_leaves_its_diff_and_the_other_files_alone() {
    let sheet = Sheet::new(Remote::Absent);
    let read = sheet.read(&branch_on_main());
    let blob = sheet.atlas.id(&format!("{}:src/contours.rs", sheet.atlas.guide)).unwrap();
    sheet.atlas.lose(&blob).unwrap();
    let missing = Problem::Missing { oid: blob, partial: false };
    for file in &net(&read).files {
        let page = Page::read(&sheet.local, &net(&read).change, file, false);
        let lost = file.path == Path::new("src/contours.rs");
        assert_eq!(page.text.as_ref().err(), lost.then_some(&missing), "{}", file.path.display());
        assert_eq!(page.diff.is_err(), lost);
    }
}

fn branch_on_main() -> Scope {
    against(atlas::FEATURE, "refs/heads/main")
}

#[test]
fn a_net_result_that_cannot_be_read_leaves_the_commits_to_read() {
    let sheet = Sheet::new(Remote::Absent);
    let atlas = &sheet.atlas;
    let whole = sheet.read(&branch_on_main());
    let tree = atlas.id(&format!("{}^{{tree}}", atlas.guide)).unwrap();
    atlas.lose(&tree).unwrap();
    for scope in [branch_on_main(), picks(&[&atlas.metres, &atlas.labels, &atlas.guide])] {
        let read = sheet.read(&scope);
        assert_eq!(read.commits, whole.commits);
        assert_eq!(read.lost, Some(Problem::Missing { oid: tree.clone(), partial: false }));
        assert_eq!((read.net.is_none(), read.empty()), (true, None));
    }
    assert_eq!(sheet.local.message(&atlas.guide).unwrap().subject, "Explain contour labels in the guide");
}

#[test]
fn the_commits_that_change_a_file_are_listed_in_order_under_the_name_it_had() {
    let sheet = Sheet::new(Remote::Absent);
    let atlas = &sheet.atlas;
    let contours = sheet.git(&["show", &format!("{}:src/contours.rs", atlas.guide)]);
    let moved = [Edit::remove("src/contours.rs"), Edit::write("src/relief lines.rs", &contours)];
    let moved = atlas.commit(84, &[&atlas.guide], &moved, "Call them relief lines").unwrap();
    let edit = Edit::write("src/relief lines.rs", contours + "\npub const BOLD: f32 = 2.0;\n");
    let bold = atlas.commit(85, &[&moved], &[edit], "Draw bold lines").unwrap();
    let tip = atlas.commit(86, &[&bold], &[Edit::remove("tests/contours.rs")], "Remove the contour test").unwrap();
    atlas.branch("relief", &tip).unwrap();
    let read = sheet.read(&against("relief", "refs/heads/main"));
    let touches = sheet.local.touches(&read.commits, &net(&read).files).unwrap();
    let range = format!("{}..{tip}", atlas.lines);
    for (file, touches) in net(&read).files.iter().zip(&touches) {
        let path = file.path.to_str().unwrap();
        let follow: &[&str] = if file.status == "Deleted" { &[] } else { &["--follow"] };
        let mut wanted = sheet.lines(&[&["log", "--format=%H"], follow, &[&range, "--", path]].concat());
        wanted.reverse();
        assert_eq!(touches.iter().map(|touch| touch.oid.clone()).collect::<Vec<_>>(), wanted, "{path}");
    }
    let relief = net(&read).files.iter().position(|file| file.path == Path::new("src/relief lines.rs")).unwrap();
    let names: Vec<&str> = touches[relief].iter().map(|touch| touch.path.to_str().unwrap()).collect();
    assert_eq!(names, ["src/contours.rs", "src/contours.rs", "src/relief lines.rs", "src/relief lines.rs"]);

    let gone = atlas.commit(88, &[&tip], &[Edit::remove("src/relief lines.rs")], "Drop relief lines").unwrap();
    let last = Change { from: atlas.guide.clone(), to: gone.clone() };
    let commits = [moved, bold, tip, gone.clone()];
    let lost = ChangedFile { path: "src/contours.rs".into(), status: "Deleted", from: None, submodule: None };
    assert!(sheet.listed(&last.from, &last.to).contains(&("Deleted".into(), "src/contours.rs".into(), None)));
    let touches = sheet.local.touches(&commits, &[lost]).unwrap();
    assert_eq!(touches[0].iter().map(|touch| &touch.oid).collect::<Vec<_>>(), [&commits[0], &commits[1], &gone]);
}

#[test]
fn a_rename_on_one_side_of_a_merge_keeps_the_commits_of_the_other() {
    let sheet = Sheet::new(Remote::Absent);
    let atlas = &sheet.atlas;
    let added = atlas.commit(92, &[&atlas.lines], &[Edit::write("new.txt", CONTOUR_LIST)], "Add a list").unwrap();
    let moved = [Edit::remove("new.txt"), Edit::write("newer.txt", CONTOUR_LIST)];
    let renamed = atlas.commit(93, &[&added], &moved, "Rename the list").unwrap();
    let titled = format!("Heights\n{CONTOUR_LIST}");
    let after = atlas.commit(94, &[&renamed], &[Edit::write("newer.txt", &titled)], "Give the list a title").unwrap();
    let longer = format!("{CONTOUR_LIST}the last line\n");
    let edited = atlas.commit(95, &[&added], &[Edit::write("new.txt", &longer)], "Add a last line").unwrap();
    let merged = [Edit::remove("new.txt"), Edit::write("newer.txt", format!("Heights\n{longer}"))];
    for (minute, parents) in [(96, [&after, &edited]), (97, [&edited, &after])] {
        let merge = atlas.commit(minute, &parents.map(String::as_str), &merged, "Merge both sides").unwrap();
        let again = atlas.commit(minute + 2, &[&merge], &[Edit::write("new.txt", "another list\n")], "Start another list").unwrap();
        atlas.branch("lists", &again).unwrap();
        let read = sheet.read(&against("lists", "refs/heads/main"));
        let files = &net(&read).files;
        let touches = sheet.local.touches(&read.commits, files).unwrap();
        let of = |path: &str| {
            let index = files.iter().position(|file| file.path == Path::new(path)).unwrap();
            touches[index].iter().map(|touch| (touch.oid.as_str(), touch.path.to_str().unwrap())).collect::<Vec<_>>()
        };
        let mut wanted = [(&added, "new.txt"), (&renamed, "newer.txt"), (&after, "newer.txt"), (&edited, "new.txt"), (&merge, "newer.txt")]
            .map(|(oid, path)| (oid.as_str(), path));
        wanted.sort_by_key(|(oid, _)| read.commits.iter().position(|commit| commit == oid));
        assert_eq!(of("newer.txt"), wanted);
    }
}

#[test]
fn wrapped_lines_keep_every_character_and_their_place() {
    let sheet = Sheet::new(Remote::Absent);
    let long = "a ridge, ".repeat(40);
    let text = format!("short\n{long}\n\tmarked\n\nend\n");
    let oid = sheet.atlas.commit(87, &[&sheet.atlas.lines], &[Edit::write("notes.txt", &text)], "Write notes").unwrap();
    let read = sheet.read(&Scope::Commit(oid));
    let page = Page::read(&sheet.local, &net(&read).change, &net(&read).files[0], false);
    let doc = &page.text.as_ref().unwrap().doc;
    let flow = Flow::new(doc, Some(50), 4);
    let mut pieces = vec![String::new(); doc.lines.len()];
    for visual in 0..flow.rows() {
        let (row, part) = flow.at(visual).unwrap();
        let piece = flow.piece(doc, row, part);
        assert_eq!(flow.visual(row, piece.start), Some(visual));
        assert!(piece.len() + flow.hang(row, part) <= 50);
        pieces[row].push_str(&code(doc, row)[piece]);
    }
    assert_eq!(pieces, text.lines().collect::<Vec<_>>());
    assert_eq!((flow.first(0), flow.first(1), flow.at(flow.rows())), (Some(0), Some(1), None));
    assert!(flow.rows() >= 4 + long.len() / 50);
    assert_eq!(Flow::new(doc, None, 4).rows(), doc.lines.len());
}

#[test]
fn a_wrapped_line_goes_on_inside_its_own_indentation() {
    let sheet = Sheet::new(Remote::Absent);
    let wide = "let height = survey(ridge, cairn);".repeat(3);
    let text = format!("short\n        {wide}\n\t{wide}\n{}deep {wide}\n{wide}\n", " ".repeat(70));
    let oid = sheet.atlas.commit(89, &[&sheet.atlas.lines], &[Edit::write("ridge.rs", &text)], "Measure the ridge").unwrap();
    let read = sheet.read(&Scope::Commit(oid));
    let page = Page::read(&sheet.local, &net(&read).change, &net(&read).files[0], false);
    let doc = &page.text.as_ref().unwrap().doc;
    let flow = Flow::new(doc, Some(60), 4);
    let hangs: Vec<_> = (0..doc.lines.len()).map(|row| (flow.hang(row, 0), flow.hang(row, 1))).collect();
    assert_eq!(hangs, [(0, 0), (0, 10), (0, 6), (0, 30), (0, 2)]);
    let mut pieces = vec![String::new(); doc.lines.len()];
    for (row, part) in (0..flow.rows()).filter_map(|visual| flow.at(visual)) {
        let piece = &code(doc, row)[flow.piece(doc, row, part)];
        assert!(crate::view::diff_cells(piece, 4) + flow.hang(row, part) <= 60, "{piece:?}");
        pieces[row].push_str(piece);
    }
    assert_eq!(pieces, text.lines().collect::<Vec<_>>());
}

#[test]
fn changes_are_stepped_through_from_what_is_in_view_and_stop_at_the_ends() {
    let stops = [3, 40, 41, 200];
    assert_eq!(flow::current(&stops, None, &(0..5)), None);
    assert_eq!(flow::step(&stops, None, &(0..5), true), Some(0));
    assert_eq!(flow::step(&stops, None, &(0..5), false), None);
    assert_eq!(flow::current(&stops, Some(2), &(30..60)), Some(2));
    assert_eq!(flow::step(&stops, Some(2), &(30..60), true), Some(3));
    assert_eq!(flow::step(&stops, Some(2), &(30..60), false), Some(1));
    assert_eq!(flow::current(&stops, Some(0), &(100..130)), Some(2));
    assert_eq!(flow::step(&stops, Some(2), &(100..130), false), Some(2));
    assert_eq!(flow::step(&stops, Some(3), &(190..220), true), None);
    assert_eq!(flow::step(&[], None, &(0..5), true), None);
}

#[test]
fn no_change_is_passed_over_while_the_message_fills_the_window() {
    for stops in [&[0][..], &[0, 100]] {
        assert_eq!(flow::current(stops, None, &(0..0)), None);
        assert_eq!(flow::step(stops, None, &(0..0), true), Some(0));
    }
    assert_eq!(flow::current(&[0, 100], None, &(0..1)), Some(0));
    assert_eq!(flow::current(&[0, 100], None, &(200..200)), Some(1));
}

#[test]
fn marks_that_would_touch_are_drawn_as_one() {
    let every_other: Vec<usize> = (0..100_000).map(|change| change * 2).collect();
    let kept = flow::spaced(&every_other, crate::diff_options::MARK_GAP * 200_000.);
    assert!((450..=500).contains(&kept.len()), "{}", kept.len());
    assert!(kept.windows(2).all(|pair| pair[1] - pair[0] >= 400));
    assert_eq!(flow::spaced(&[3, 4, 40, 200], 2.), [3, 40, 200]);
    assert_eq!(flow::spaced(&[3, 4, 40, 200], 0.), [3, 4, 40, 200]);
    assert!(flow::spaced(&[], 2.).is_empty());
}

#[test]
fn a_change_is_centred_unless_it_is_already_in_view_from_the_top() {
    let view = flow::View { top: 0., head: 100., line: 20., height: 600. };
    assert_eq!(view.centred(3), 0.);
    let top = view.centred(200);
    let there = flow::View { top, ..view };
    assert_eq!(there.y(200), 290.);
    assert!(there.seen(1000).contains(&200));
    assert_eq!((view.seen(1000), view.seen(3)), (0..25, 0..3));
}

#[test]
fn what_aa_changes_stays_within_reading_sizes() {
    let mut look = Look::default();
    for choice in [Choice::Wrap, Choice::Numbers, Choice::Marks, Choice::Body, Choice::Column, Choice::Whole] {
        let was = look.on(choice);
        look.set(choice, !was);
        assert_eq!(look.on(choice), !was);
    }
    look.size = SMALLEST;
    assert_eq!((look.resized(-1), look.resized(1)), (None, Some(SMALLEST + 1)));
    look.size = LARGEST;
    assert_eq!((look.resized(1), look.resized(-1)), (None, Some(LARGEST - 1)));
}

#[test]
fn an_explanation_is_as_wide_as_the_page_gives_it() {
    use gpui::Styled;
    let mut drawn = sheet::told([]).w(gpui::px(700.));
    let style = drawn.style();
    assert_eq!((style.flex_basis, style.flex_shrink), (Some(gpui::auto()), Some(0.)));
}

#[test]
fn hunks_and_counts_are_named_in_plain_words() {
    assert_eq!(sheet::heading("@@ -10,6 +12,9 @@ impl Queue {"), "Line 12 · impl Queue {");
    assert_eq!(sheet::heading("@@ -1 +1 @@"), "Line 1");
    assert_eq!(sheet::heading("@@ -4,2 +3,0 @@"), "Line 4");
    assert_eq!(sheet::heading("@@ -0,0 +1,7 @@"), "Line 1");
    assert_eq!(sheet::touched_by(1, true), "The one commit here that changes this file");
    assert_eq!(sheet::touched_by(3, true), "Latest of 3 commits that change this file");
    assert_eq!((sheet::earlier(1), sheet::earlier(3)), ("1 earlier commit".to_owned(), "3 earlier commits, oldest first".to_owned()));
    assert_eq!(sheet::further(1), "1 change is further down, past the part shown here.");
    assert_eq!(sheet::further(4), "4 changes are further down, past the part shown here.");
    assert_eq!(screen::selected(3, 0), "3 selected commits");
    assert_eq!(screen::selected(3, 1), "3 selected commits, 1 not shown in the graph");
}
