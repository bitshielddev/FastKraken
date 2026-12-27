use super::{
    build::{Wanted, trees},
    carried::Carried,
    plan::{Draft, Mended, check},
    units::{Change, Cut, File, Form, Id, Kind, cut, folded},
    *,
};
use crate::{
    journal::{Change as Moved, Mode, Way, replay, tests::{entry_of, tried}},
    operation::{
        tests::{commit, oid, write},
        with_input,
    },
    repository::{raw_path, tests::Fixture},
    signing::{
        Grade,
        tests::{allow, keygen_present, ssh_key, ssh_signing},
    },
};
use std::{
    collections::BTreeMap,
    fs,
    os::unix::fs::{PermissionsExt, symlink},
    path::{Path, PathBuf},
};

mod answering;
pub(super) mod asking;
mod proposal;
mod editing;

struct Dice(u64);

impl Dice {
    fn below(&mut self, limit: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % limit as u64) as usize
    }

    fn shuffle<T>(&mut self, items: &mut [T]) {
        for at in (1..items.len()).rev() {
            items.swap(at, self.below(at + 1));
        }
    }

    fn plan(&mut self, cut: &Cut) -> Plan {
        let ties = cut.ties();
        let mut groups: Vec<Vec<Id>> = cut.units().map(|unit| vec![unit.id]).filter(|one| !ties.iter().flatten().any(|id| *id == one[0])).collect();
        groups.extend(ties);
        self.shuffle(&mut groups);
        let count = (2 + self.below(6)).min(groups.len());
        let mut parts: Vec<Part> = (0..count).map(|at| part(&format!("Part {at}"), Vec::new())).collect();
        for (at, group) in groups.into_iter().enumerate() {
            parts[at % count].units.extend(group);
        }
        Plan { parts, unplaced: Vec::new() }
    }
}

fn part(summary: &str, units: Vec<Id>) -> Part {
    Part { summary: summary.into(), units, ..Part::default() }
}

fn git(repo: &Repository, args: &[&str]) -> String {
    String::from_utf8_lossy(&checked(repo.command().args(args)).unwrap()).trim_end().to_owned()
}

fn seen(repo: &Repository) -> Seen {
    Seen { head_ref: Some("refs/heads/main".into()), head: Some(git(repo, &["rev-parse", "HEAD"])) }
}

fn opened(repo: &Repository, commit: &str) -> Arc<Source> {
    Arc::new(open(repo, commit, "main", &seen(repo)).unwrap().expect("the commit can be split"))
}

fn refused(repo: &Repository, commit: &str) -> String {
    open(repo, commit, "main", &seen(repo)).unwrap().err().expect("the commit cannot be split")
}

fn ids(cut: &Cut) -> Vec<Id> {
    cut.units().map(|unit| unit.id).collect()
}

fn halves(cut: &Cut) -> Plan {
    let ids = ids(cut);
    let (first, second) = ids.split_at(ids.len() / 2);
    Plan { parts: vec![part("Begin", first.to_vec()), part("Finish", second.to_vec())], unplaced: Vec::new() }
}

fn applied(repo: &Repository, source: &Arc<Source>, plan: Plan) -> Outcome {
    Split { source: source.clone(), plan }.apply(repo).unwrap_or_else(|failure| panic!("{}", failure.text)).outcome
}

fn stopped(repo: &Repository, source: &Arc<Source>, plan: Plan) -> String {
    Split { source: source.clone(), plan }.apply(repo).err().expect("the split is refused").text
}

fn state(f: &Fixture) -> (Vec<u8>, String, String) {
    let status = checked(f.repo.read_command().args(["status", "--porcelain=v1", "--untracked-files=all"])).unwrap();
    (fs::read(f.repo.git_dir().join("index")).unwrap(), String::from_utf8(status).unwrap(), git(&f.repo, &["ls-files", "-s"]))
}

type Listing = BTreeMap<PathBuf, (String, String)>;

fn listing(repo: &Repository, tree: &str) -> Listing {
    let shown = checked(repo.read_command().args(["ls-tree", "-r", "-z", tree])).unwrap();
    let entry = |line: &[u8]| {
        let tab = line.iter().position(|&b| b == b'\t').unwrap();
        let head = String::from_utf8(line[..tab].to_vec()).unwrap();
        let fields: Vec<&str> = head.split(' ').collect();
        (raw_path(&line[tab + 1..]), (fields[0].to_owned(), fields[2].to_owned()))
    };
    shown.split(|&b| b == 0).filter(|line| !line.is_empty()).map(entry).collect()
}

fn content(repo: &Repository, oid: &str) -> Vec<u8> {
    checked(repo.read_command().args(["cat-file", "blob", oid])).unwrap()
}

fn edited_by(file: &File, taken: &BTreeSet<Id>) -> Vec<u8> {
    let text = file.text.as_ref().unwrap();
    let mut lines: Vec<&[u8]> = (0..text.old.len()).map(|at| text.old.line(at)).collect();
    for unit in file.units().iter().rev().filter(|unit| taken.contains(&unit.id)) {
        if let Kind::Lines { gone, came } = &unit.kind {
            lines.splice(gone.clone(), came.clone().map(|at| text.new.line(at)));
        }
    }
    lines.concat()
}

fn holds_what_was_taken(repo: &Repository, cut: &Cut, tree: &str, taken: &BTreeSet<Id>) {
    let mut wanted = listing(repo, cut.base.as_ref().unwrap());
    let mut shown = listing(repo, tree);
    for file in cut.files.iter().filter(|file| file.change != Change::Added) {
        wanted.remove(&file.old);
    }
    for file in &cut.files {
        let took = |kind: Kind| file.units().iter().any(|unit| unit.kind == kind && taken.contains(&unit.id));
        let any = file.units().iter().any(|unit| taken.contains(&unit.id));
        let (added, gone) = (file.change == Change::Added, file.change == Change::Deleted);
        if if any { gone } else { added } {
            continue;
        }
        let whole = took(Kind::Whole);
        let path = if whole || added || took(Kind::Rename) { &file.path } else { &file.old };
        let mode = if whole || added || took(Kind::Mode) { &file.mode } else { &file.old_mode };
        if file.form() == Form::Whole {
            wanted.insert(path.clone(), (mode.clone(), if whole { &file.oid } else { &file.old_oid }.clone()));
            continue;
        }
        let (shown_mode, oid) = shown.remove(path).unwrap_or_else(|| panic!("{} is not in the step", path.display()));
        assert_eq!(&shown_mode, mode, "{}", path.display());
        assert_eq!(content(repo, &oid), edited_by(file, taken), "{}", path.display());
    }
    assert_eq!(shown, wanted);
}

fn sound(repo: &Repository) {
    git(repo, &["fsck", "--strict", "--no-dangling"]);
}

fn put(f: &Fixture, path: &str, bytes: impl AsRef<[u8]>) {
    let path = f.dir.join(path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, bytes).unwrap();
}

fn save(f: &Fixture, subject: &str) -> String {
    f.git(&["add", "--all"]);
    f.git(&["commit", "-qm", subject]);
    oid(f, "HEAD")
}

fn raw(repo: &Repository, commit: &str) -> Vec<u8> {
    checked(repo.read_command().args(["cat-file", "commit", commit])).unwrap()
}

fn recorded(repo: &Repository, bytes: Vec<u8>) -> String {
    let stored = with_input(repo.command().args(["hash-object", "-t", "commit", "--literally", "-w", "--stdin"]), bytes).unwrap();
    String::from_utf8(stored).unwrap().trim().to_owned()
}

fn dated(f: &Fixture, tree: &str, parents: &[&str], subject: &str, seconds: usize) -> String {
    let mut command = f.repo.command();
    command.env("GIT_COMMITTER_DATE", format!("@{seconds} +0000")).args(["commit-tree", "-m", subject, tree]);
    for parent in parents {
        command.args(["-p", parent]);
    }
    String::from_utf8(checked(&mut command).unwrap()).unwrap().trim().to_owned()
}

fn has(bytes: &[u8], wanted: &[u8]) -> bool {
    bytes.windows(wanted.len()).any(|window| window == wanted)
}

fn replaced(bytes: &[u8], from: &[u8], to: &[u8]) -> Vec<u8> {
    let at = bytes.windows(from.len()).position(|window| window == from).unwrap();
    [&bytes[..at], to, &bytes[at + from.len()..]].concat()
}

fn numbered(from: usize, to: usize) -> String {
    (from..to).map(|line| format!("line {line}\n")).collect()
}

fn edited() -> String {
    numbered(0, 60).replace("line 5\n", "LINE 5\n").replace("line 40\n", "").replace("line 59\n", "line 59\nmore\n")
}

fn awkward() -> (Fixture, String) {
    let f = Fixture::new();
    f.git(&["config", "core.ignoreCase", "false"]);
    let body = numbered(0, 60);
    for path in ["ren.txt", "mode.sh", "gone.txt", "sp ace\t\"q\".txt"] {
        put(&f, path, &body);
    }
    put(&f, "nonl.txt", "a\nb");
    put(&f, "gainnl.txt", "a\nb");
    put(&f, "crlf.txt", body.replace('\n', "\r\n"));
    put(&f, "bin", b"\0\x01\x02".repeat(50));
    put(&f, "clash", "file\n");
    put(&f, "dir/in", "x\n");
    put(&f, "to-link", "text\n");
    put(&f, "latin.txt", b"caf\xe9\n".repeat(20));
    put(&f, "empty-later", "x\n");
    put(&f, "swap-a", "A\n".repeat(30));
    put(&f, "swap-b", "B\n".repeat(30));
    put(&f, "Case.txt", "one\n".repeat(9));
    put(&f, ".gitmodules", "[submodule \"mod\"]\n\tpath=mod\n\turl=x\n\tignore=all\n");
    save(&f, "Base");
    let changed = edited();
    fs::rename(f.dir.join("ren.txt"), f.dir.join("renamed.txt")).unwrap();
    for path in ["renamed.txt", "mode.sh", "sp ace\t\"q\".txt"] {
        put(&f, path, &changed);
    }
    fs::set_permissions(f.dir.join("mode.sh"), fs::Permissions::from_mode(0o755)).unwrap();
    put(&f, "nonl.txt", "a\nb\nc");
    put(&f, "gainnl.txt", "A\nb\n");
    put(&f, "crlf.txt", changed.replace('\n', "\r\n"));
    put(&f, "bin", b"\0\x03\x02".repeat(50));
    fs::remove_file(f.dir.join("gone.txt")).unwrap();
    fs::remove_file(f.dir.join("clash")).unwrap();
    put(&f, "clash/inside", "now a folder\n");
    fs::remove_dir_all(f.dir.join("dir")).unwrap();
    put(&f, "dir", "now a file\n");
    fs::remove_file(f.dir.join("to-link")).unwrap();
    symlink("bin", f.dir.join("to-link")).unwrap();
    put(&f, "latin.txt", [b"caf\xe9\n".repeat(5), b"th\xe9\n".to_vec(), b"caf\xe9\n".repeat(15)].concat());
    put(&f, "empty-later", "");
    put(&f, "new-empty", "");
    let functions: String = (0..80).map(|n| format!("fn f{n}() {{\n    x();\n}}\n\n")).collect();
    put(&f, "long.rs", functions + "end");
    put(&f, "swap-a", "B\n".repeat(30));
    put(&f, "swap-b", "A\n".repeat(30));
    f.git(&["rm", "-q", "--cached", "Case.txt"]);
    fs::remove_file(f.dir.join("Case.txt")).unwrap();
    put(&f, "case.txt", "quite different\n".repeat(9));
    f.git(&["add", "--all"]);
    f.git(&["update-index", "--add", "--cacheinfo", &format!("160000,{},mod", "1".repeat(40))]);
    f.git(&["commit", "-qm", "Change everything"]);
    let bytes = raw(&f.repo, "HEAD");
    let author = bytes.split(|&b| b == b'\n').find(|line| line.starts_with(b"author ")).unwrap().to_vec();
    let bytes = replaced(&bytes, &author, b"author Ren\xe9 <r@example.invalid> 86400 +0130");
    let big = recorded(&f.repo, replaced(&bytes, b"\n\nChange", b"\nencoding ISO-8859-1\n\nCaf\xe9: change"));
    f.git(&["update-ref", "HEAD", &big]);
    for name in ["later0", "later1", "later2"] {
        put(&f, name, "x\n");
        f.git(&["add", "--", name]);
        f.git(&["commit", "-qm", name]);
    }
    f.git(&["switch", "-qc", "side", "HEAD~2"]);
    put(&f, "side", "s\n");
    f.git(&["add", "--", "side"]);
    f.git(&["commit", "-qm", "Side"]);
    f.git(&["switch", "-q", "main"]);
    f.git(&["merge", "-q", "--no-ff", "-m", "Merge the side", "side"]);
    f.git(&["branch", "-qD", "side"]);
    (f, big)
}

fn checkable(repo: &Repository, tree: &str) {
    let names = checked(repo.read_command().args(["ls-tree", "-r", "-z", "--name-only", tree])).unwrap();
    let mut names: Vec<String> = names.split(|&b| b == 0).filter(|name| !name.is_empty()).map(|name| folded(&raw_path(name))).collect();
    names.sort();
    for name in &names {
        assert_eq!(names.iter().filter(|other| *other == name).count(), 1, "{name} is held twice");
        assert!(!names.iter().any(|other| other.starts_with(&format!("{name}/"))), "{name} is a file and a folder");
    }
}

#[test]
fn every_random_plan_over_awkward_changes_ends_at_the_same_files_and_can_be_checked_out_on_the_way() {
    let (f, big) = awkward();
    let source = opened(&f.repo, &big);
    let whole = git(&f.repo, &["rev-parse", &format!("{big}^{{tree}}")]);
    let mut cut = source.cut.clone();
    let mut dice = Dice(7);
    for round in 0..14 {
        for file in 0..cut.files.len() {
            let form = if round > 1 && dice.below(3) == 0 { Form::Whole } else { Form::Pieces };
            cut.regroup(file, form);
        }
        let plan = dice.plan(&cut);
        assert_eq!(plan.problem(&cut), None);
        let built = trees(&f.repo, &cut, &plan.parts, 0).unwrap();
        assert_eq!(built.len(), plan.parts.len());
        assert_eq!(built.last(), Some(&whole), "round {round}");
        built.iter().for_each(|tree| checkable(&f.repo, tree));
        let mut taken = BTreeSet::new();
        for (part, tree) in plan.parts.iter().zip(&built) {
            taken.extend(part.units.iter().copied());
            holds_what_was_taken(&f.repo, &cut, tree, &taken);
        }
        let from = dice.below(built.len());
        assert_eq!(trees(&f.repo, &cut, &plan.parts, from).unwrap(), built[from..]);
    }
    assert!(trees(&f.repo, &cut, &[], 0).unwrap().is_empty());
}

#[test]
fn every_step_holds_the_name_the_mode_and_the_lines_it_was_given_and_no_others() {
    let f = Fixture::new();
    put(&f, "camp.sh", numbered(0, 60));
    save(&f, "Begin");
    fs::rename(f.dir.join("camp.sh"), f.dir.join("tents.sh")).unwrap();
    put(&f, "tents.sh", edited());
    fs::set_permissions(f.dir.join("tents.sh"), fs::Permissions::from_mode(0o755)).unwrap();
    let wide = save(&f, "Change");
    let cut = opened(&f.repo, &wide).cut.clone();
    let kinds: Vec<String> = cut.units().map(|unit| format!("{} {:?}", unit.id, unit.kind)).collect();
    assert_eq!(kinds, ["u1 Rename", "u2 Mode", "u3 Lines { gone: 5..6, came: 5..6 }", "u4 Lines { gone: 40..41, came: 40..40 }", "u5 Lines { gone: 60..60, came: 59..60 }"]);
    let parts = [&[4][..], &[2], &[1, 3], &[5]].map(|units| part("Step", units.iter().map(|&unit| Id::Piece(unit)).collect()));
    let removed = numbered(0, 40) + &numbered(41, 60);
    let corrected = numbered(0, 5) + "LINE 5\n" + &numbered(6, 40) + &numbered(41, 60);
    let longer = corrected.clone() + "more\n";
    let wanted = [("camp.sh", "100644", &removed), ("camp.sh", "100755", &removed), ("tents.sh", "100755", &corrected), ("tents.sh", "100755", &longer)];
    let built = trees(&f.repo, &cut, &parts, 0).unwrap();
    assert_eq!(built.len(), 4);
    for (tree, (path, mode, text)) in built.iter().zip(wanted) {
        let held = listing(&f.repo, tree);
        assert_eq!(held.iter().map(|(path, (mode, _))| (path.to_str().unwrap(), mode.as_str())).collect::<Vec<_>>(), [(path, mode)]);
        assert_eq!(String::from_utf8(content(&f.repo, &held[Path::new(path)].1)).unwrap(), *text);
    }
}

#[test]
fn an_awkward_commit_is_cut_into_the_expected_changes_and_ties() {
    let (f, big) = awkward();
    let cut = opened(&f.repo, &big).cut.clone();
    let file = |path: &str| cut.files.iter().find(|file| file.path == Path::new(path)).unwrap_or_else(|| panic!("{path}"));
    let renamed = file("renamed.txt");
    assert_eq!((renamed.change, renamed.old.as_path()), (Change::Renamed, Path::new("ren.txt")));
    assert_eq!(renamed.units().iter().map(|unit| unit.kind == Kind::Rename).collect::<Vec<_>>(), [true, false, false, false]);
    assert_eq!(file("mode.sh").units()[0].kind, Kind::Mode);
    let lines = file("mode.sh").text.as_ref().unwrap();
    let Kind::Lines { gone, came } = &file("mode.sh").units()[1].kind else { panic!() };
    assert_eq!((lines.old.part(gone.clone()), lines.new.part(came.clone())), (&b"line 5\n"[..], &b"LINE 5\n"[..]));
    for (path, change) in [
        ("bin", Change::Modified),
        ("gone.txt", Change::Deleted),
        ("to-link", Change::Retyped),
        ("mod", Change::Added),
        ("new-empty", Change::Added),
    ] {
        assert_eq!((file(path).change, file(path).form(), file(path).units()[0].kind.clone()), (change, Form::Whole, Kind::Whole), "{path}");
        assert_eq!(file(path).units().len(), 1);
    }
    assert!(file("long.rs").units().len() > 5);
    let tied: Vec<Vec<&str>> = cut
        .ties()
        .iter()
        .map(|group| {
            let paths = cut.files.iter().filter(|file| file.units().iter().any(|unit| group.contains(&unit.id)));
            paths.map(|file| file.path.to_str().unwrap()).collect()
        })
        .collect();
    assert_eq!(tied, [["Case.txt", "case.txt"], ["clash", "clash/inside"], ["dir", "dir/in"]]);
}

#[test]
fn splitting_an_awkward_commit_leaves_the_index_the_files_and_every_later_commit_as_they_were() {
    let (f, big) = awkward();
    let tip = oid(&f, "HEAD");
    put(&f, "later0", "dirty\n");
    put(&f, "staged", "s\n");
    f.git(&["add", "--", "staged"]);
    let source = opened(&f.repo, &big);
    assert_eq!((source.summary.as_str(), source.facts.later), ("Café: change everything", 5));
    let before = state(&f);
    let mut dice = Dice(11);
    let plan = dice.plan(&source.cut);
    let count = plan.parts.len();
    let outcome = applied(&f.repo, &source, plan);
    let head = oid(&f, "main");
    assert_eq!(outcome.title, format!("Split one commit into {count}"));
    assert_eq!(outcome.detail, format!("5 later commits were rewritten. main is at {}.", notice::short(&head)));
    assert_eq!(outcome.journal.title.as_deref(), Some("Split 'Café: change everything'"));
    assert!(outcome.actions.is_empty());
    assert_eq!(state(&f), before);
    sound(&f.repo);
    let shape = |tip: &str| git(&f.repo, &["log", "--topo-order", "--format=%T %an %ae %ad %s", "--ancestry-path", &format!("{big}~1..{tip}")]);
    let (old, new) = (shape(&tip), shape(&head));
    assert_eq!(old.lines().take(5).collect::<Vec<_>>(), new.lines().take(5).collect::<Vec<_>>());
    assert_eq!(new.lines().count(), 5 + count);
    assert_eq!(git(&f.repo, &["rev-list", "--parents", "--max-count=1", "main"]).split(' ').count(), 3);
    assert!(!f.repo.is_ancestor(&big, &head).unwrap());
    for made in git(&f.repo, &["rev-list", "main~4", &format!("^{big}~1")]).lines() {
        let bytes = raw(&f.repo, made);
        assert!(has(&bytes, "\nauthor René <r@example.invalid> 86400 +0130\nco".as_bytes()), "{made}");
        assert!(!has(&bytes, b"\nencoding"));
    }
}

fn camp() -> (Fixture, Vec<String>) {
    let f = Fixture::new();
    let first = commit(&f, "camp.txt", "tents\n", "Pitch the camp");
    write(&f, "map.txt", "creek\n");
    write(&f, "ridge.txt", "pass\n");
    f.git(&["add", "--all"]);
    let second = commit(&f, "lake.txt", "cold\n", "Cross the valley");
    let third = commit(&f, "summit.txt", "flag\n", "Reach the summit");
    (f, vec![first, second, third])
}

#[test]
fn undo_and_redo_move_only_the_branch_and_keep_staged_and_unsaved_work() {
    let (f, oids) = camp();
    write(&f, "camp.txt", "edited\n");
    write(&f, "notes.txt", "staged\n");
    f.git(&["add", "--", "notes.txt"]);
    let (_, status, staged) = state(&f);
    let source = opened(&f.repo, &oids[1]);
    let split = Split { source: source.clone(), plan: halves(&source.cut) };
    let entry = entry_of(&f.repo, |repo| split.apply(repo).map(|applied| applied.outcome));
    let after = oid(&f, "main");
    assert_ne!(after, oids[2]);
    assert_eq!(entry.title, "Split 'Cross the valley'");
    let undone = replay(&f.repo, &entry, Way::Undo).unwrap();
    assert_eq!(oid(&f, "main"), oids[2]);
    assert_eq!(undone.detail, format!("main is back at {}.", notice::short(&oids[2])));
    assert_eq!((state(&f).1, state(&f).2), (status.clone(), staged.clone()));
    replay(&f.repo, &undone.entry, Way::Redo).unwrap();
    assert_eq!(oid(&f, "main"), after);
    assert_eq!((state(&f).1, state(&f).2), (status, staged));
}

#[test]
fn undoing_a_split_leaves_other_branches_and_tags_as_they_became_meanwhile() {
    let (f, oids) = camp();
    for name in ["side", "gone"] {
        f.git(&["branch", name, &oids[0]]);
    }
    let source = opened(&f.repo, &oids[1]);
    let split = Split { source: source.clone(), plan: halves(&source.cut) };
    let entry = entry_of(&f.repo, |repo| {
        f.git(&["branch", "--force", "side", &oids[1]]);
        f.git(&["branch", "--delete", "--force", "gone"]);
        f.git(&["branch", "fresh", &oids[2]]);
        f.git(&["tag", "seen", &oids[2]]);
        split.apply(repo).map(|applied| applied.outcome)
    });
    let moved = Moved::MoveBranch { reference: "refs/heads/main".into(), before: oids[2].clone(), after: oid(&f, "main"), mode: Mode::Soft };
    assert_eq!(entry.changes, [moved]);
    let refs = || git(&f.repo, &["for-each-ref", "--format=%(refname:short) %(objectname)", "refs/heads", "refs/tags"]);
    let main = |oid: &str| format!("fresh {0}\nmain {oid}\nside {1}\nseen {0}", oids[2], oids[1]);
    let after = oid(&f, "main");
    let undone = replay(&f.repo, &entry, Way::Undo).unwrap();
    assert_eq!(refs(), main(&oids[2]));
    replay(&f.repo, &undone.entry, Way::Redo).unwrap();
    assert_eq!(refs(), main(&after));
}

#[test]
fn a_split_on_a_branch_that_stands_for_another_can_be_undone() {
    let (f, oids) = camp();
    f.git(&["symbolic-ref", "refs/heads/alias", "refs/heads/main"]);
    f.git(&["symbolic-ref", "HEAD", "refs/heads/alias"]);
    let source = Arc::new(open(&f.repo, &oids[1], "main", &f.repo.checkout().unwrap()).unwrap().unwrap());
    let split = Split { source: source.clone(), plan: halves(&source.cut) };
    let entry = entry_of(&f.repo, |repo| split.apply(repo).map(|applied| applied.outcome));
    assert_ne!(oid(&f, "main"), oids[2]);
    replay(&f.repo, &entry, Way::Undo).unwrap();
    assert_eq!((oid(&f, "main"), oid(&f, "alias")), (oids[2].clone(), oids[2].clone()));
}

#[test]
fn a_split_that_was_refused_leaves_nothing_to_undo_when_someone_else_moved_the_branch() {
    let (f, oids) = camp();
    let source = opened(&f.repo, &oids[1]);
    let split = Split { source: source.clone(), plan: halves(&source.cut) };
    let (result, entry) = tried(&f.repo, |repo| {
        commit(&f, "mine.txt", "mine\n", "Work elsewhere");
        split.apply(repo).map(|applied| applied.outcome)
    });
    assert_eq!(result.err().unwrap().text, "The checked-out branch or its tip changed. Reopen the action.");
    assert!(entry.is_none(), "{entry:?}");
}

#[test]
fn a_branch_that_moved_or_an_operation_in_progress_stops_the_split() {
    let (f, oids) = camp();
    let source = opened(&f.repo, &oids[1]);
    fs::write(f.repo.git_dir().join("MERGE_HEAD"), format!("{}\n", oids[0])).unwrap();
    assert_eq!(stopped(&f.repo, &source, halves(&source.cut)), "Finish or abort the merge first.");
    fs::remove_file(f.repo.git_dir().join("MERGE_HEAD")).unwrap();
    let later = commit(&f, "later.txt", "later\n", "Go home");
    assert_eq!(stopped(&f.repo, &source, halves(&source.cut)), "The checked-out branch or its tip changed. Reopen the action.");
    assert_eq!(oid(&f, "main"), later);
}

#[test]
fn a_branch_that_moves_while_the_split_is_made_stays_where_it_was_moved() {
    let (f, oids) = camp();
    let program = f.repo.git_dir().join("signs-and-moves");
    let script = format!("#!/bin/sh\ngit update-ref refs/heads/main {}\n/bin/cat >/dev/null\necho '[GNUPG:] SIG_CREATED ' >&2\necho '-----BEGIN PGP SIGNATURE-----'\n", oids[0]);
    fs::write(&program, script).unwrap();
    fs::set_permissions(&program, fs::Permissions::from_mode(0o700)).unwrap();
    f.git(&["config", "gpg.program", program.to_str().unwrap()]);
    f.git(&["config", "commit.gpgSign", "true"]);
    let source = opened(&f.repo, &oids[1]);
    assert_eq!(stopped(&f.repo, &source, halves(&source.cut)), "The checked-out branch or its tip changed. Reopen the action.");
    assert_eq!(oid(&f, "main"), oids[0]);
}

#[test]
fn later_commits_dated_before_the_ones_below_them_are_split_like_any_other() {
    let f = Fixture::new();
    let gone = commit(&f, "gone.txt", "gone\n", "Leave the old camp");
    let gone = git(&f.repo, &["rev-parse", &format!("{gone}:gone.txt")]);
    f.git(&["rm", "-q", "gone.txt"]);
    f.git(&["commit", "-qm", "Clear it away"]);
    for at in 0..8 {
        f.git(&["commit", "-q", "--allow-empty", "-m", &format!("Walk {at}")]);
    }
    fs::remove_file(f.repo.git_dir().join("objects").join(&gone[..2]).join(&gone[2..])).unwrap();
    let below = oid(&f, "HEAD");
    write(&f, "camp.txt", "tents\n");
    write(&f, "map.txt", "creek\n");
    let wide = save(&f, "Pitch the camp");
    let tree = git(&f.repo, &["rev-parse", "HEAD^{tree}"]);
    let mut dice = Dice(5);
    for round in 0..4 {
        let mut made = vec![wide.clone()];
        for at in 0..12 {
            let first = made.last().unwrap().clone();
            let other = if at % 5 == 4 { below.clone() } else { made[dice.below(made.len())].clone() };
            let parents = if at % 3 == 1 && other != first { vec![first.as_str(), &other] } else { vec![first.as_str()] };
            let seconds = 1_000_000_000 + dice.below(if round == 0 { 10 } else { 900_000_000 });
            made.push(dated(&f, &tree, &parents, &format!("Later {at}"), seconds));
        }
        let tip = made.last().unwrap();
        f.git(&["update-ref", "HEAD", tip]);
        let shape = |tip: &str| git(&f.repo, &["log", "--topo-order", "--format=%T %s", tip]).lines().map(str::to_owned).collect::<BTreeSet<_>>();
        let (before, count) = (shape(tip), git(&f.repo, &["rev-list", "--count", "main"]));
        let source = opened(&f.repo, &wide);
        assert_eq!(source.facts.later, 12, "round {round}");
        applied(&f.repo, &source, halves(&source.cut));
        assert_eq!(git(&f.repo, &["rev-list", "--count", "main"]).parse::<usize>().unwrap(), count.parse::<usize>().unwrap() + 1);
        let after = shape("main");
        let lost: Vec<_> = before.difference(&after).collect();
        assert_eq!(lost, [&format!("{tree} Pitch the camp")]);
    }
}

fn odd_tree(f: &Fixture, commit: &str, change: impl Fn(&[u8]) -> Vec<u8>) -> String {
    let tree = checked(f.repo.read_command().args(["cat-file", "tree", &format!("{commit}^{{tree}}")])).unwrap();
    let mut command = f.repo.command();
    let stored = with_input(command.args(["hash-object", "-t", "tree", "--literally", "-w", "--stdin"]), change(&tree)).unwrap();
    String::from_utf8(stored).unwrap().trim().to_owned()
}

#[test]
fn a_commit_with_files_recorded_in_a_way_git_no_longer_writes_is_refused_and_stays() {
    let (f, oids) = camp();
    let good = opened(&f.repo, &oids[1]);
    let below = oid(&f, &format!("{}~1", oids[1]));
    let folder = |tree: &str| {
        let oid: Vec<u8> = (0..tree.len()).step_by(2).map(|at| u8::from_str_radix(&tree[at..at + 2], 16).unwrap()).collect();
        [b"40000 a\0", oid.as_slice()].concat()
    };
    let empty = folder(String::from_utf8(with_input(f.repo.command().arg("mktree"), Vec::new()).unwrap()).unwrap().trim());
    let trees = [
        odd_tree(&f, &oids[1], |tree| replaced(tree, b"100644 camp.txt", b"100664 camp.txt")),
        odd_tree(&f, &oids[1], |tree| [empty.as_slice(), tree].concat()),
    ];
    for tree in trees {
        let odd = dated(&f, &tree, &[&below], "Cross the valley", 1_700_000_000);
        let tip = dated(&f, &git(&f.repo, &["rev-parse", &format!("{}^{{tree}}", oids[2])]), &[&odd], "Reach the summit", 1_700_000_001);
        f.git(&["update-ref", "HEAD", &tip]);
        assert_eq!(refused(&f.repo, &odd), UNWRITABLE);
        let source = Arc::new(Source { commit: odd, seen: seen(&f.repo), ..(*good).clone() });
        assert_eq!(stopped(&f.repo, &source, halves(&source.cut)), OTHER_FILES);
        assert_eq!(oid(&f, "main"), tip);
    }
    let kept = folder(&odd_tree(&f, &below, |tree| replaced(tree, b"100644 camp.txt", b"100664 camp.txt")));
    let within = |commit: &str| odd_tree(&f, commit, |tree| [kept.as_slice(), tree].concat());
    let base = dated(&f, &within(&below), &[], "Begin", 1_700_000_000);
    let odd = dated(&f, &within(&oids[1]), &[&base], "Cross the valley", 1_700_000_001);
    f.git(&["update-ref", "HEAD", &odd]);
    let source = opened(&f.repo, &odd);
    applied(&f.repo, &source, halves(&source.cut));
    assert_eq!(git(&f.repo, &["rev-parse", "main^{tree}"]), within(&oids[1]));
}

#[test]
fn a_series_that_differs_from_the_plan_or_ends_with_other_files_is_not_accepted() {
    let (f, oids) = camp();
    let below = oid(&f, &format!("{}~1", oids[1]));
    let tree = |commit: &str| git(&f.repo, &["rev-parse", &format!("{commit}^{{tree}}")]);
    let made = |trees: [String; 3]| {
        let mut parents = vec![below.clone()];
        let mut made = Vec::new();
        for (at, tree) in trees.into_iter().enumerate() {
            let author = b"Cedar <cedar@example.invalid> 86400 +0100".to_vec();
            let wanted = Wanted { tree, parents, author, encoding: None, message: format!("Step {at}\n").into_bytes() };
            let oid = build::commit(&f.repo, &wanted, false, true).unwrap();
            parents = vec![oid.clone()];
            made.push((oid, wanted));
        }
        made
    };
    let proved = |made: &[(String, Wanted)]| build::prove(&f.repo, made, &oids[1], &made[1].0, &oids[2], &made[2].0);
    let good = made([tree(&below), tree(&oids[1]), tree(&oids[2])]);
    assert_eq!(proved(&good), Ok(()));
    assert_eq!(proved(&made([tree(&below), tree(&below), tree(&oids[2])])).unwrap_err(), OTHER_FILES);
    let said = proved(&made([tree(&below), tree(&oids[1]), tree(&oids[1])])).unwrap_err();
    assert_eq!(said, "The branch would not end with the files it has now, so nothing was changed.");
    let differs = |change: fn(&mut Wanted)| {
        let mut made = good.clone();
        change(&mut made[0].1);
        proved(&made).unwrap_err()
    };
    let wrote = |what: &str| format!("Git wrote the {what} of {} differently from the original, so nothing was changed.", notice::short(&good[0].0));
    assert_eq!(differs(|wanted| wanted.author.push(b'0')), wrote("author"));
    assert_eq!(differs(|wanted| wanted.message.push(b'\n')), wrote("message"));
    assert_eq!(differs(|wanted| wanted.parents.clear()), wrote("contents"));
}

#[test]
fn a_branch_is_only_moved_from_where_it_was_seen() {
    let (f, oids) = camp();
    let head_ref = OsStr::new("refs/heads/main");
    assert!(build::advance(&f.repo, head_ref, &oids[0], &oids[1], "split").is_err());
    assert_eq!(oid(&f, "main"), oids[2]);
    build::advance(&f.repo, head_ref, &oids[0], &oids[2], "split: into two").unwrap();
    assert_eq!(oid(&f, "main"), oids[0]);
    assert_eq!(git(&f.repo, &["reflog", "--max-count=1", "--format=%gs", "main"]), "split: into two");
}

#[test]
fn extra_headers_that_will_be_lost_are_counted_apart_from_signatures() {
    let (f, oids) = camp();
    let extra = |commit: &str| replaced(&raw(&f.repo, commit), b"\n\n", b"\nchange-id zyxwvuts\nencoding UTF-8\n\n");
    let chosen = recorded(&f.repo, extra(&oids[1]));
    let later = recorded(&f.repo, replaced(&extra(&oids[2]), oids[1].as_bytes(), chosen.as_bytes()));
    f.git(&["update-ref", "HEAD", &later]);
    let source = opened(&f.repo, &chosen);
    assert_eq!((source.facts.headers, source.facts.signatures), (2, 0));
    applied(&f.repo, &source, halves(&source.cut));
    assert!(!has(&raw(&f.repo, "main"), b"change-id"));
}

#[test]
fn later_commits_are_counted_as_they_are_written_and_do_not_fill_the_activity_log() {
    let (f, oids) = camp();
    for at in 0..5 {
        f.git(&["commit", "-q", "--allow-empty", "-m", &format!("Walk {at}")]);
    }
    let logged = |f: &Fixture| {
        let entries = crate::activity::entries();
        entries.iter().filter(|entry| entry.dir == f.repo.root && entry.argv.iter().any(|arg| arg == "commit-tree")).count()
    };
    let source = opened(&f.repo, &oids[1]);
    let link = crate::jobs::Link::new(false);
    link.enter(|| applied(&f.repo, &source, halves(&source.cut)));
    assert_eq!(link.snapshot().0.unwrap().text(), "Rewriting commits 100% · 8 of 8");
    assert!(logged(&f) <= 2, "{}", logged(&f));
    let before = logged(&f);
    let absent = Wanted { tree: "1".repeat(40), parents: Vec::new(), author: source.author.clone(), encoding: None, message: Vec::new() };
    assert!(build::commit(&f.repo, &absent, false, false).is_err());
    assert_eq!(logged(&f), before + 1);
}

#[test]
fn a_commit_whose_objects_were_cleaned_up_after_the_preview_is_still_split_whole() {
    let (f, oids) = camp();
    put(&f, "camp.txt", edited());
    put(&f, "map.txt", numbered(0, 60));
    save(&f, "Write it all down");
    put(&f, "camp.txt", edited().replace("line 20\n", "LINE 20\n").replace("line 50\n", "LINE 50\n"));
    let wide = save(&f, "Correct it");
    let source = opened(&f.repo, &wide);
    let plan = halves(&source.cut);
    let shown = trees(&f.repo, &source.cut, &plan.parts, 0).unwrap();
    git(&f.repo, &["prune", "--expire=now"]);
    assert!(f.repo.command().args(["cat-file", "-e", &shown[0]]).output().unwrap().status.code() != Some(0));
    applied(&f.repo, &source, plan);
    sound(&f.repo);
    assert_eq!(git(&f.repo, &["rev-parse", "main~1^{tree}"]), shown[0]);
    assert_eq!(oid(&f, "main~5"), oids[0]);
}

#[test]
fn folders_an_interrupted_split_left_behind_are_removed_after_a_day_and_nothing_else_is() {
    let folder = tempfile::tempdir().unwrap();
    let at = |name: &str| folder.path().join(name);
    let long_ago = std::time::SystemTime::now() - std::time::Duration::from_secs(25 * 60 * 60);
    let age = |name: &str| fs::File::open(at(name)).unwrap().set_modified(long_ago).unwrap();
    for name in ["fastkraken-split-old", "fastkraken-split-new", "fastkraken-hooks-old", "kept"] {
        fs::create_dir(at(name)).unwrap();
        fs::write(at(name).join("0"), "part of a file\n").unwrap();
    }
    fs::write(at("fastkraken-split-file"), "a file\n").unwrap();
    for name in ["fastkraken-split-old", "fastkraken-split-file", "fastkraken-hooks-old", "kept"] {
        age(name);
    }
    symlink(at("kept"), at("fastkraken-split-link")).unwrap();
    build::tidy(folder.path());
    let mut left: Vec<String> = fs::read_dir(folder.path()).unwrap().map(|entry| entry.unwrap().file_name().into_string().unwrap()).collect();
    left.sort();
    assert_eq!(left, ["fastkraken-hooks-old", "fastkraken-split-file", "fastkraken-split-link", "fastkraken-split-new", "kept"]);
    assert!(at("kept").join("0").is_file());
}

#[test]
fn an_object_missing_from_the_new_history_stops_the_split_before_the_branch_moves() {
    let (f, oids) = camp();
    let kept = git(&f.repo, &["rev-parse", "HEAD:summit.txt"]);
    let tip = commit(&f, "summit.txt", "flag and cairn\n", "Build a cairn");
    fs::remove_file(f.repo.git_dir().join("objects").join(&kept[..2]).join(&kept[2..])).unwrap();
    let source = opened(&f.repo, &oids[1]);
    let said = stopped(&f.repo, &source, halves(&source.cut));
    assert_eq!(said, format!("Object {} is missing from the repository, so nothing was changed.", notice::short(&kept)));
    assert_eq!(oid(&f, "main"), tip);
}

#[test]
fn the_first_commit_of_a_repository_can_be_split() {
    let f = Fixture::new();
    write(&f, "camp.txt", "tents\n");
    write(&f, "map.txt", "creek\n");
    let first = save(&f, "Begin");
    let source = opened(&f.repo, &first);
    assert_eq!(source.cut.base, None);
    let outcome = applied(&f.repo, &source, halves(&source.cut));
    assert_eq!(outcome.detail, format!("main is at {}.", notice::short(&oid(&f, "main"))));
    assert_eq!(git(&f.repo, &["log", "--format=%s", "--name-only", "main"]), "Finish\n\nmap.txt\nBegin\n\ncamp.txt");
    sound(&f.repo);
}

#[test]
fn a_repository_with_long_object_names_is_split_like_any_other() {
    let f = Fixture::new();
    let folder = f.dir.join("long");
    f.git(&["init", "-q", "-b", "main", "--object-format=sha256", "long"]);
    let repo = f.open(&folder);
    for (key, value) in [("user.name", "Cedar"), ("user.email", "cedar@example.invalid"), ("core.hooksPath", "/dev/null")] {
        git(&repo, &["config", "--local", key, value]);
    }
    let mut made = Vec::new();
    fs::write(folder.join("map.txt"), numbered(0, 60)).unwrap();
    for (path, text) in [("camp", "tents\n"), ("camp/tents.txt", "two\n"), ("later.txt", "later\n")] {
        if path.contains('/') {
            fs::remove_file(folder.join("camp")).unwrap();
            fs::create_dir(folder.join("camp")).unwrap();
            fs::write(folder.join("map.txt"), edited()).unwrap();
        }
        fs::write(folder.join(path), text).unwrap();
        git(&repo, &["add", "--all"]);
        git(&repo, &["commit", "-qm", path]);
        made.push(git(&repo, &["rev-parse", "HEAD"]));
    }
    assert_eq!(made[1].len(), 64);
    let source = opened(&repo, &made[1]);
    let tree = git(&repo, &["rev-parse", "HEAD^{tree}"]);
    applied(&repo, &source, halves(&source.cut));
    assert_eq!(git(&repo, &["rev-parse", "main^{tree}"]), tree);
    assert_eq!(git(&repo, &["rev-list", "--count", "main"]), "4");
    sound(&repo);
    let root = opened(&repo, &git(&repo, &["rev-parse", "main~3"]));
    assert_eq!(root.facts.later, 3);
}

#[test]
fn splitting_in_a_partial_clone_fetches_nothing_more() {
    let f = Fixture::new();
    f.git(&["config", "uploadpack.allowFilter", "true"]);
    for n in 0..6 {
        write(&f, &format!("untouched{n}.txt"), &format!("untouched {n}\n"));
    }
    write(&f, "camp.txt", &numbered(0, 60));
    save(&f, "Begin");
    write(&f, "map.txt", "creek\n");
    write(&f, "camp.txt", &edited());
    let wide = save(&f, "Change the camp");
    commit(&f, "later.txt", "one\n", "Later");
    commit(&f, "later.txt", "two\n", "Later again");
    let origin = f.dir.with_extension("origin");
    fs::rename(&f.dir, &origin).unwrap();
    let from = format!("file://{}", origin.display());
    let clone = checked(crate::repository::tests::private_command(Path::new("/")).unwrap().args(["clone", "-q", "--no-checkout", "--filter=blob:none", &from]).arg(&f.dir));
    clone.unwrap();
    let repo = f.open(&f.dir);
    for (key, value) in [("user.name", "Cedar"), ("user.email", "cedar@example.invalid"), ("commit.gpgSign", "false")] {
        git(&repo, &["config", "--local", key, value]);
    }
    let absent = || git(&repo, &["rev-list", "--objects", "--all", "--missing=print"]).lines().filter(|line| line.starts_with('?')).count();
    assert_eq!(absent(), 11);
    let source = opened(&repo, &wide);
    assert_eq!(absent(), 8);
    fs::remove_dir_all(&origin).unwrap();
    applied(&repo, &source, halves(&source.cut));
    assert_eq!(git(&repo, &["log", "--format=%s", "main"]), "Later again\nLater\nFinish\nBegin\nBegin");
    assert_eq!(absent(), 8);
}

#[test]
fn every_new_commit_is_signed_when_signing_is_on_and_a_merged_tag_loses_its_signature() {
    if !keygen_present() {
        return;
    }
    let (f, oids) = camp();
    let keys = f.repo.git_dir().join("keys");
    fs::create_dir_all(&keys).unwrap();
    let cedar = ssh_key(&keys, "cedar");
    let allowed = ssh_signing(&f, &cedar);
    allow(&allowed, "cedar@example.invalid", &cedar);
    f.git(&["switch", "-qc", "side"]);
    commit(&f, "side.txt", "side\n", "Side");
    f.git(&["tag", "-s", "-m", "Release", "v1"]);
    f.git(&["switch", "-q", "main"]);
    f.git(&["merge", "-q", "--no-ff", "-m", "Merge v1", "v1"]);
    assert!(has(&raw(&f.repo, "main"), b"\nmergetag"));
    let unsigned = opened(&f.repo, &oids[1]).facts.clone();
    assert_eq!((unsigned.signatures, unsigned.signing, unsigned.signed(2)), (1, false, 0));
    f.git(&["config", "--local", "commit.gpgSign", "true"]);
    f.git(&["commit", "-q", "--allow-empty", "-m", "Signed"]);
    let source = opened(&f.repo, &oids[1]);
    let facts = &source.facts;
    assert_eq!((facts.later, facts.signatures, facts.signing, facts.signed(2)), (4, 2, true, 6));
    assert_eq!(facts.staying, ["side", "v1"]);
    let (tag, side) = (oid(&f, "refs/tags/v1"), oid(&f, "side"));
    applied(&f.repo, &source, halves(&source.cut));
    let made = git(&f.repo, &["rev-list", "main", &format!("^{}", oids[0])]);
    assert_eq!(made.lines().count(), 6);
    for new in made.lines() {
        assert_eq!(f.repo.commit_signature(new).unwrap().unwrap().grade, Grade::Verified);
    }
    assert!(!has(&raw(&f.repo, "main~1"), b"\nmergetag"));
    assert_eq!((oid(&f, "refs/tags/v1"), oid(&f, "side")), (tag, side));
    sound(&f.repo);
}

#[test]
fn later_commits_keep_their_own_encoding_and_every_byte_of_their_message() {
    let (f, oids) = camp();
    let plain = raw(&f.repo, "HEAD");
    let odd = replaced(&plain, b"\n\nReach the summit\n", b"\nencoding ISO-8859-1\n\n\n  Caf\xe9  \n\n# kept\n\n\n");
    let odd = recorded(&f.repo, replaced(&odd, b"author Cedar", b"author Ren\xe9"));
    f.git(&["update-ref", "HEAD", &odd]);
    let bare = recorded(&f.repo, replaced(&replaced(&plain, b"Reach the summit\n", b""), oids[1].as_bytes(), odd.as_bytes()));
    f.git(&["update-ref", "HEAD", &bare]);
    let source = opened(&f.repo, &oids[1]);
    applied(&f.repo, &source, halves(&source.cut));
    let made = raw(&f.repo, "main~1");
    let tail = |bytes: &[u8]| bytes[bytes.windows(9).position(|window| window == b"\nencoding").unwrap()..].to_vec();
    assert_eq!(tail(&made), b"\nencoding ISO-8859-1\n\n\n  Caf\xe9  \n\n# kept\n\n\n");
    assert!(has(&made, b"author Ren\xe9 "));
    assert!(raw(&f.repo, "main").ends_with(b"\n\n"));

    let undeclared = recorded(&f.repo, replaced(&plain, b"Reach the summit", b"Caf\xe9"));
    f.git(&["update-ref", "HEAD", &undeclared]);
    let unwritable = |what: &str, oid: &str| format!("Git can no longer write the {what} of {} exactly as it is, so splitting would change it.", notice::short(oid));
    assert_eq!(refused(&f.repo, &oids[1]), unwritable("message", &undeclared));
    for odd in [&b"Reach\xef\xbf\xbe"[..], b"Reach\xef\xb7\x90", b"Reach\0"] {
        let odd = recorded(&f.repo, replaced(&plain, b"Reach", odd));
        f.git(&["update-ref", "HEAD", &odd]);
        assert_eq!(refused(&f.repo, &oids[1]), unwritable("message", &odd));
    }
}

#[test]
fn an_author_git_would_write_differently_is_refused_before_a_plan_is_made() {
    let (f, oids) = camp();
    let (chosen, plain) = (raw(&f.repo, &oids[1]), raw(&f.repo, "HEAD"));
    let line = plain.split(|&b| b == b'\n').find(|line| line.starts_with(b"author ")).unwrap().to_vec();
    let unwritable = |oid: &str| format!("Git can no longer write the author of {} exactly as it is, so splitting would change it.", notice::short(oid));
    for odd in [
        "author  <cedar@example.invalid> 86400 +0000",
        "author Cedar, <cedar@example.invalid> 86400 +0000",
        "author \"Cedar\" <cedar@example.invalid> 86400 +0000",
        "author Cedar  <cedar@example.invalid> 86400 +0000",
        "author Cedar < cedar@example.invalid> 86400 +0000",
        "author Cedar <cedar@example.invalid> 86400 -0000",
    ] {
        let later = recorded(&f.repo, replaced(&plain, &line, odd.as_bytes()));
        f.git(&["update-ref", "HEAD", &later]);
        assert_eq!(refused(&f.repo, &oids[1]), unwritable(&later), "{odd}");
        let own = recorded(&f.repo, replaced(&chosen, &chosen.split(|&b| b == b'\n').find(|line| line.starts_with(b"author ")).unwrap().to_vec(), odd.as_bytes()));
        f.git(&["update-ref", "HEAD", &own]);
        assert_eq!(refused(&f.repo, &own), unwritable(&own), "{odd}");
    }
    let sound = recorded(&f.repo, replaced(&plain, &line, b"author C. Edar Jr <> 0 -1130"));
    f.git(&["update-ref", "HEAD", &sound]);
    let source = opened(&f.repo, &oids[1]);
    applied(&f.repo, &source, halves(&source.cut));
    assert!(has(&raw(&f.repo, "main"), b"\nauthor C. Edar Jr <> 0 -1130\n"));
}

#[test]
fn a_message_that_cannot_be_read_as_text_is_refused_so_no_name_in_it_is_damaged() {
    let (f, oids) = camp();
    let plain = raw(&f.repo, &oids[1]);
    let named = |encoding: &[u8], name: &[u8]| {
        let bytes = replaced(&plain, b"\n\nCross the valley\n", &[encoding, b"\n\nCross the valley\n\nSigned-off-by: ", name, b" <r@example.invalid>\n"].concat());
        let made = recorded(&f.repo, bytes);
        f.git(&["update-ref", "HEAD", &made]);
        made
    };
    for encoding in [&b""[..], b"\nencoding nonsense"] {
        let made = named(encoding, b"Ren\xe9");
        let said = format!("Git can no longer write the message of {} exactly as it is, so splitting would change it.", notice::short(&made));
        assert_eq!(refused(&f.repo, &made), said);
    }
    let source = opened(&f.repo, &named(b"\nencoding ISO-8859-1", b"Ren\xe9"));
    applied(&f.repo, &source, halves(&source.cut));
    for made in ["main", "main~1"] {
        assert!(raw(&f.repo, made).ends_with("\n\nSigned-off-by: René <r@example.invalid>\n".as_bytes()));
    }
}

#[test]
fn commits_that_cannot_be_split_are_refused_in_plain_words() {
    let (f, oids) = camp();
    assert_eq!(refused(&f.repo, &oids[2]), "This commit holds a single change, so there is nothing to split.");
    f.git(&["commit", "-q", "--allow-empty", "-m", "Rest"]);
    assert_eq!(refused(&f.repo, &oid(&f, "HEAD")), "This commit changes no files, so there is nothing to split.");
    f.git(&["mv", "camp.txt", "Camp.txt"]);
    f.git(&["commit", "-qm", "Rename the camp"]);
    assert_eq!(refused(&f.repo, &oid(&f, "HEAD")), "This commit holds a single change, so there is nothing to split.");
    f.git(&["switch", "-qc", "side", &oids[1]]);
    let side = commit(&f, "side.txt", "side\n", "Side");
    f.git(&["switch", "-q", "main"]);
    assert_eq!(
        refused(&f.repo, &side),
        format!("{} is not on main. Only commits on the checked-out branch can be split.", notice::short(&side))
    );
    f.git(&["merge", "-q", "--no-ff", "-m", "Merge", "side"]);
    assert_eq!(refused(&f.repo, &oid(&f, "HEAD")), "This is a merge commit. Only a commit with one parent can be split.");
    let detached = Seen { head_ref: None, ..seen(&f.repo) };
    assert_eq!(open(&f.repo, &oids[1], "main", &detached).unwrap().err().unwrap(), "Check out a branch first.");
    assert!(open(&f.repo, "main", "main", &seen(&f.repo)).is_err());
    let source = opened(&f.repo, &oids[1]);
    f.git(&["config", "--local", "--unset", "user.email"]);
    let before = git(&f.repo, &["count-objects", "-v"]);
    assert_eq!(refused(&f.repo, &oids[1]), NO_IDENTITY);
    assert_eq!(stopped(&f.repo, &source, halves(&source.cut)), NO_IDENTITY);
    assert_eq!(git(&f.repo, &["count-objects", "-v"]), before);
}

#[test]
fn a_history_that_is_cut_off_grafted_or_replaced_is_not_split() {
    let (f, oids) = camp();
    let grafts = f.repo.common_dir().join("info/grafts");
    fs::create_dir_all(grafts.parent().unwrap()).unwrap();
    for (child, parents) in [(&oids[1], ""), (&oids[2], oids[0].as_str())] {
        fs::write(&grafts, format!("{child} {parents}").trim_end().to_owned() + "\n").unwrap();
        let said = open(&f.repo, &oids[1], "main", &seen(&f.repo)).unwrap().err().unwrap();
        assert!(said == REPLACED || said.contains("is not on main"), "{said}");
    }
    fs::write(&grafts, format!("{} {} {}\n", oids[2], oids[1], oids[0])).unwrap();
    assert_eq!(refused(&f.repo, &oids[1]), REPLACED);
    fs::remove_file(&grafts).unwrap();
    let source = opened(&f.repo, &oids[1]);
    f.git(&["replace", &oids[2], &recorded(&f.repo, replaced(&raw(&f.repo, &oids[2]), b"Reach", b"Leave"))]);
    assert_eq!(refused(&f.repo, &oids[1]), REPLACED);
    assert_eq!(stopped(&f.repo, &source, halves(&source.cut)), REPLACED);
    f.git(&["replace", "-d", &oids[2]]);
    let shallow = f.dir.join("shallow");
    f.git(&["clone", "-q", "--depth=2", &format!("file://{}", f.dir.display()), "shallow"]);
    let repo = f.open(&shallow);
    assert_eq!(refused(&repo, &oids[1]), crate::rewrite::SHALLOW);
}

#[test]
fn the_facts_name_what_stays_behind_and_a_pushed_commit_offers_a_force_push() {
    let (f, oids) = camp();
    f.git(&["remote", "add", "origin", "https://example.invalid/camp.git"]);
    f.git(&["update-ref", "refs/remotes/origin/main", &oids[0]]);
    f.git(&["config", "branch.main.remote", "origin"]);
    f.git(&["config", "branch.main.merge", "refs/heads/main"]);
    f.git(&["branch", "before", &oids[0]]);
    f.git(&["branch", "topic", &oids[1]]);
    f.git(&["tag", "v1", &oids[2]]);
    let unpushed = opened(&f.repo, &oids[1]).facts.clone();
    assert_eq!(unpushed, Facts { later: 1, staying: vec!["topic".into(), "v1".into()], ..Facts::default() });
    f.git(&["update-ref", "refs/remotes/origin/main", &oids[1]]);
    let source = opened(&f.repo, &oids[1]);
    assert_eq!(source.facts.upstream.as_deref(), Some("origin/main"));
    let outcome = applied(&f.repo, &source, halves(&source.cut));
    assert_eq!(outcome.actions.len(), 1);
    assert_eq!(outcome.actions[0].0.as_ref(), "Force push…");
    assert!(outcome.detail.starts_with("1 later commit was rewritten. main is at "));
    assert_eq!((oid(&f, "topic"), oid(&f, "v1")), (oids[1].clone(), oids[2].clone()));
}

#[test]
fn notes_go_to_the_last_part_and_to_later_commits_only_when_the_settings_ask_for_it() {
    for asked in [false, true] {
        let (f, oids) = camp();
        f.git(&["notes", "add", "-m", "Cold", &oids[1]]);
        f.git(&["notes", "add", "-m", "Windy", &oids[2]]);
        if asked {
            f.git(&["config", "notes.rewriteRef", "refs/notes/commits"]);
        }
        let source = opened(&f.repo, &oids[1]);
        applied(&f.repo, &source, halves(&source.cut));
        let shown = git(&f.repo, &["log", "--max-count=3", "--format=%s: %N", "main"]);
        let shown: Vec<&str> = shown.lines().filter(|line| !line.is_empty()).map(str::trim_end).collect();
        let wanted = if asked { ["Reach the summit: Windy", "Finish: Cold", "Begin:"] } else { ["Reach the summit:", "Finish:", "Begin:"] };
        assert_eq!(shown, wanted);
    }
}

#[test]
fn the_cut_does_not_depend_on_the_settings_of_the_repository() {
    let f = Fixture::new();
    for name in ["camp", "lake", "pass"] {
        put(&f, &format!("{name}.txt"), numbered(0, 60).replace("line", name));
    }
    put(&f, "order.txt", "a\nb\nc\na\nb\nb\na\n");
    put(&f, "loop.txt", "for\n  one\nend\n\nfor\n  three\nend\n");
    put(&f, "locked.txt", numbered(0, 60));
    put(&f, ".gitattributes", "*.txt diff=odd\nlocked.txt -diff\n");
    save(&f, "Begin");
    for name in ["camp", "lake", "pass"] {
        fs::remove_file(f.dir.join(format!("{name}.txt"))).unwrap();
        put(&f, &format!("moved/{name}s.txt"), edited().replace("line", name));
    }
    put(&f, "order.txt", "c\nb\na\nb\na\nc\n");
    put(&f, "loop.txt", "for\n  one\nend\n\nfor\n  two\nend\n\nfor\n  three\nend\n");
    put(&f, "locked.txt", edited());
    let wide = save(&f, "Change");
    let shape = |cut: &Cut| cut.files.iter().map(|file| (file.path.clone(), file.units().to_vec())).collect::<Vec<_>>();
    let base = oid(&f, &format!("{wide}~1"));
    let before = shape(&cut(&f.repo, &wide, Some(&base)).unwrap());
    assert_eq!(before.iter().map(|(_, units)| units.len()).collect::<Vec<_>>(), [1, 1, 4, 4, 4, 3]);
    for (key, value) in [("diff.renameLimit", "1"), ("diff.indentHeuristic", "false"), ("diff.odd.algorithm", "minimal")] {
        f.git(&["config", key, value]);
        assert_eq!(shape(&cut(&f.repo, &wide, Some(&base)).unwrap()), before, "{key}");
    }
}

#[test]
fn names_that_are_not_text_are_kept_byte_for_byte() {
    let f = Fixture::new();
    commit(&f, "camp.txt", "tents\n", "Begin");
    let blob = String::from_utf8(with_input(f.repo.command().args(["hash-object", "-w", "--stdin"]), numbered(0, 9).into_bytes()).unwrap()).unwrap();
    let names: [&[u8]; 3] = [b"caf\xe9.txt", b"two\nlines \"quoted\".txt", b"tab\there/-dash.txt"];
    let input = names.iter().flat_map(|name| [format!("100644 {}\t", blob.trim()).as_bytes(), name, b"\0"].concat()).collect();
    with_input(f.repo.command().args(["update-index", "-z", "--index-info"]), input).unwrap();
    f.git(&["commit", "-qm", "Odd names"]);
    let source = opened(&f.repo, &oid(&f, "HEAD"));
    let mut held: Vec<Vec<u8>> = source.cut.files.iter().map(|file| file.path.as_os_str().as_bytes().to_vec()).collect();
    held.sort();
    let mut wanted = names.map(<[u8]>::to_vec);
    wanted.sort();
    assert_eq!(held, wanted);
    let before = state(&f);
    let plan = Plan { parts: ids(&source.cut).into_iter().map(|id| part(&id.to_string(), vec![id])).collect(), unplaced: Vec::new() };
    applied(&f.repo, &source, plan);
    assert_eq!(state(&f), before);
}

#[test]
fn a_long_addition_is_cut_where_an_unindented_line_follows_a_blank_one() {
    let f = Fixture::new();
    commit(&f, "short.rs", "fn a() {}\n", "Begin");
    let functions: String = (0..30).map(|n| format!("fn f{n}() {{\n\n    x();\n}}\n\n")).collect();
    put(&f, "short.rs", format!("fn a() {{}}\n\n{functions}"));
    put(&f, "prose.txt", numbered(0, 200));
    let wide = save(&f, "Add functions");
    let source = opened(&f.repo, &wide);
    assert_eq!(source.cut.files[0].units().len(), 1, "nothing in it can be cut");
    let file = &source.cut.files[1];
    assert_eq!(file.units().len(), 6);
    let text = file.text.as_ref().unwrap();
    for unit in &file.units()[1..] {
        let Kind::Lines { gone, came } = &unit.kind else { panic!() };
        assert!(gone.is_empty() && came.len() >= 12);
        assert!(text.new.line(came.start).starts_with(b"fn f"));
    }
}

#[test]
fn names_that_a_mac_cannot_tell_apart_are_treated_as_one() {
    let same = |one: &str, other: &str| folded(Path::new(one)) == folded(Path::new(other));
    assert!(same("README", "readme"));
    assert!(same("caf\u{e9}", "CAFE\u{301}"));
    assert!(same("stra\u{df}e", "STRASSE"));
    assert!(same("\u{3a3}\u{3c2}", "\u{3c3}\u{3c3}"));
    assert!(!same("cafe", "caf\u{e9}") && !same("a/b", "a-b"));
}

#[test]
fn a_folder_that_gives_way_to_a_link_is_one_choice_however_many_files_it_held() {
    let f = Fixture::new();
    let blob = |text: &str| {
        let stored = with_input(f.repo.command().args(["hash-object", "-w", "--stdin"]), text.into()).unwrap();
        String::from_utf8(stored).unwrap().trim().to_owned()
    };
    let (held, link, map) = (blob("held\n"), blob("elsewhere"), blob("creek\n"));
    let input: String = (0..4000).map(|n| format!("100644 {held}\tvendor/{n}\n")).collect();
    with_input(f.repo.command().args(["update-index", "--index-info"]), input.into_bytes()).unwrap();
    f.git(&["commit", "-qm", "Keep the vendor"]);
    f.git(&["read-tree", "--empty"]);
    for entry in [format!("120000,{link},vendor"), format!("100644,{map},map.txt")] {
        f.git(&["update-index", "--add", "--cacheinfo", &entry]);
    }
    f.git(&["commit", "-qm", "Link the vendor"]);
    let source = opened(&f.repo, &oid(&f, "HEAD"));
    let cut = &source.cut;
    assert_eq!((cut.units().count(), cut.choices()), (4002, 2));
    let map = cut.files.iter().find(|file| file.path == Path::new("map.txt")).unwrap().units()[0].id;
    let rest = ids(cut).into_iter().filter(|id| *id != map).collect();
    let plan = Plan { parts: vec![part("Map", vec![map]), part("Link", rest)], unplaced: Vec::new() };
    let started = std::time::Instant::now();
    for _ in 0..60 {
        assert_eq!(plan.problem(cut), None);
    }
    assert!(started.elapsed() < std::time::Duration::from_secs(8), "{:?}", started.elapsed());
}

#[test]
fn files_that_trade_places_are_tied_by_their_renames_alone() {
    let f = Fixture::new();
    let other: String = (0..60).map(|line| format!("other {line}\n")).collect();
    put(&f, "one.txt", numbered(0, 60));
    put(&f, "two.txt", &other);
    save(&f, "Begin");
    fs::remove_file(f.dir.join("one.txt")).unwrap();
    fs::remove_file(f.dir.join("two.txt")).unwrap();
    put(&f, "two.txt/in.txt", edited());
    put(&f, "one.txt/in.txt", other.replace("other 7\n", "OTHER 7\n"));
    let wide = save(&f, "Trade places");
    let mut source = (*opened(&f.repo, &wide)).clone();
    let renames: Vec<Id> = source.cut.units().filter(|unit| unit.kind == Kind::Rename).map(|unit| unit.id).collect();
    assert_eq!(renames.len(), 2);
    assert_eq!(source.cut.ties(), [renames.clone()]);
    assert_eq!(source.cut.choices(), source.cut.units().count() - 1);
    let rest: Vec<Id> = ids(&source.cut).into_iter().filter(|id| !renames.contains(id)).collect();
    let parts = [part("Edit", rest), part("Move", renames.clone())];
    for tree in trees(&f.repo, &source.cut, &parts, 0).unwrap() {
        checkable(&f.repo, &tree);
    }
    let apart = [part("Move one", vec![renames[0]]), part("Move two", vec![renames[1]])];
    assert!(trees(&f.repo, &source.cut, &apart, 0).is_err());
    source.cut.regroup(0, Form::Whole);
    assert_eq!(source.cut.ties(), [vec![Id::File(1), renames[1]]]);
}

fn drafts(groups: &[&[&str]]) -> Vec<Draft> {
    let draft = |(at, units): (usize, &&[&str])| Draft {
        summary: format!(" Part {at} "),
        reason: " Because. ".into(),
        units: units.iter().map(|unit| (*unit).to_owned()).collect(),
        ..Draft::default()
    };
    groups.iter().enumerate().map(draft).collect()
}

fn placed(plan: &Plan) -> Vec<Vec<String>> {
    plan.parts.iter().map(|part| part.units.iter().map(Id::to_string).collect()).collect()
}

fn traded() -> (Fixture, Cut) {
    let f = Fixture::new();
    put(&f, "clash", "file\n");
    put(&f, "camp.txt", numbered(0, 60));
    save(&f, "Begin");
    fs::remove_file(f.dir.join("clash")).unwrap();
    put(&f, "clash/inside", "folder\n");
    put(&f, "camp.txt", edited());
    let wide = save(&f, "Change");
    let cut = opened(&f.repo, &wide).cut.clone();
    assert_eq!(ids(&cut), [Id::Piece(1), Id::Piece(2), Id::Piece(3), Id::File(2), Id::Piece(4)]);
    assert_eq!(cut.ties(), [[Id::File(2), Id::Piece(4)]]);
    (f, cut)
}

#[test]
fn a_raw_plan_becomes_one_that_names_every_change_once() {
    let (_f, cut) = traded();
    let checked = |groups: &[&[&str]]| check(&cut, &Carried::default(), drafts(groups));
    let (plan, mended) = checked(&[&["u3", "u1"], &["f2", "u4", "u2"]]).unwrap();
    assert_eq!(placed(&plan), [vec!["u1", "u3"], vec!["u2", "f2", "u4"]]);
    assert_eq!((plan.parts[1].summary.as_str(), plan.parts[1].reason.as_str()), ("Part 1", "Because."));
    assert_eq!((mended, plan.unplaced.len(), plan.problem(&cut)), (Mended::default(), 0, None));

    for unknown in ["u5", "u0", "u01", "f1", "f3", "U1", "", "1", "u1 u2", "\u{e9}1"] {
        let said = checked(&[&["u1", unknown]]).unwrap_err();
        assert!(said.starts_with("The plan names a change that is not in this commit: "), "{unknown}: {said}");
    }

    let (plan, mended) = checked(&[&["u1", "u2"], &["u2", "f2", "u4"]]).unwrap();
    assert_eq!((placed(&plan), plan.unplaced.clone()), (vec![vec!["u1".to_owned()], vec!["f2".into(), "u4".into()]], vec![Id::Piece(2), Id::Piece(3)]));
    assert_eq!((mended.missing, mended.repeated), (vec![Id::Piece(3)], vec![Id::Piece(2)]));
    assert_eq!(plan.problem(&cut).unwrap(), "2 changes are not placed yet. Move them into a commit first.");

    let (plan, mended) = checked(&[&[], &["u1", "u2", "u3"], &[], &["f2", "u4"]]).unwrap();
    assert_eq!((plan.parts.len(), plan.parts[0].summary.as_str(), mended.dropped), (2, "Part 1", 2));
    let (plan, mended) = checked(&[]).unwrap();
    assert_eq!((plan.parts.len(), plan.unplaced.len(), mended.missing.len()), (0, 5, 5));
}

#[test]
fn tied_changes_go_to_the_earliest_commit_that_has_one_or_wait_together() {
    let (_f, cut) = traded();
    let checked = |groups: &[&[&str]]| check(&cut, &Carried::default(), drafts(groups)).unwrap();
    let (plan, mended) = checked(&[&["u1"], &["u4", "u2"], &["f2"], &["u3"]]);
    assert_eq!(placed(&plan), [vec!["u1"], vec!["u2", "f2", "u4"], vec!["u3"]]);
    assert_eq!((mended.gathered, mended.dropped), (vec![Id::File(2)], 1));
    let (plan, mended) = checked(&[&["u1", "u4"], &["u2", "u3"]]);
    assert_eq!((placed(&plan), plan.unplaced), (vec![vec!["u1".to_owned()], vec!["u2".into(), "u3".into()]], vec![Id::File(2), Id::Piece(4)]));
    assert_eq!((mended.missing, mended.gathered), (vec![Id::File(2)], vec![Id::Piece(4)]));
}

#[test]
fn moving_a_change_takes_its_ties_along_and_tells_the_first_commit_to_rebuild() {
    let (_f, cut) = traded();
    let (mut plan, _) = check(&cut, &Carried::default(), drafts(&[&["u1"], &["u2", "f2", "u4"], &["u3"]])).unwrap();
    assert_eq!(plan.place(&cut, &[Id::Piece(4)], Some(2)), Some(1));
    assert_eq!(placed(&plan), [vec!["u1"], vec!["u2"], vec!["u3", "f2", "u4"]]);
    assert_eq!(plan.place(&cut, &[Id::Piece(4), Id::Piece(3)], Some(2)), None);
    let before = plan.clone();
    assert_eq!(plan.place(&cut, &[Id::Piece(1)], Some(3)), None);
    assert_eq!(plan, before);
    assert_eq!(plan.place(&cut, &[Id::Piece(3)], Some(0)), Some(0));
    assert_eq!(placed(&plan), [vec!["u1", "u3"], vec!["u2"], vec!["f2", "u4"]]);
    plan = before;
    assert_eq!(plan.place(&cut, &[Id::Piece(2)], None), Some(1));
    assert_eq!(plan.unplaced, [Id::Piece(2)]);
    assert_eq!(plan.problem(&cut).unwrap(), "1 change is not placed yet. Move it into a commit first.");
    assert_eq!(plan.place(&cut, &[Id::Piece(2)], Some(2)), Some(2));
    assert_eq!(plan.problem(&cut).unwrap(), "Commit 2 holds no changes. Move a change into it or remove it.");
    plan.parts.remove(1);
    assert_eq!(plan.problem(&cut), None);
    plan.parts[1].summary = "  ".into();
    assert_eq!(plan.problem(&cut).unwrap(), "Commit 2 has no summary.");
    plan.parts[1].summary = "nul\0".into();
    assert_eq!(plan.problem(&cut).unwrap(), "A commit message cannot hold a NUL character.");
    let mut whole = cut.clone();
    whole.regroup(0, Form::Whole);
    plan.parts[1].summary = "Finish".into();
    assert_eq!(plan.problem(&whole).unwrap(), "This plan no longer fits the commit. Plan the split again.");
    plan.parts.truncate(1);
    assert_eq!(plan.problem(&cut).unwrap(), "A split needs at least two commits.");
}

#[test]
fn lines_that_name_people_go_on_every_part_and_references_on_the_last() {
    let message = "Cross the valley\n\nCloses the gap in the fence.\nFixes #12 and #13\n\nFixes: 14\nChange-Id: I0123456789\nCo-authored-by: Wren <wren@example.invalid>\nSigned-off-by: Lena Person\n <lena@example.invalid>\nco-authored-by: Wren <wren@example.invalid>";
    let carried = Carried::read(message);
    let people = ["Co-authored-by: Wren <wren@example.invalid>", "Signed-off-by: Lena Person\n <lena@example.invalid>"];
    assert_eq!(carried.on(false).collect::<Vec<_>>(), people);
    assert_eq!(carried.on(true).take(3).collect::<Vec<_>>(), ["Fixes #12 and #13", "Fixes: 14", "Change-Id: I0123456789"]);
    assert_eq!(carried.lines.len(), 5);
    let mut middle = part("Map the creek", Vec::new());
    let every = people.join("\n");
    assert_eq!(carried.message(&middle, false), format!("Map the creek\n\n{every}\n"));
    middle.body = "It bends.\r\nTwice.\n\n".into();
    assert_eq!(carried.message(&middle, false), format!("Map the creek\n\nIt bends.\nTwice.\n\n{every}\n"));
    middle.body = format!("It bends.\n\n{}", people[0]);
    assert_eq!(carried.message(&middle, false), format!("Map the creek\n\nIt bends.\n\n{every}\n"));
    middle.body = String::new();
    assert_eq!(carried.message(&middle, true), format!("Map the creek\n\nFixes #12 and #13\n\nFixes: 14\nChange-Id: I0123456789\n{every}\n"));
    assert_eq!(Carried::default().message(&middle, true), "Map the creek\n");
    assert_eq!(Carried::read("Fixes the pole\n\nCloses: the door is shut.\n\nThe end.").lines, []);
}

#[test]
fn a_reference_is_carried_without_the_sentence_around_it() {
    let last = |message: &str| Carried::read(message).on(true).map(str::to_owned).collect::<Vec<_>>();
    assert_eq!(last("Fixes #12: straighten the pole"), ["Fixes #12"]);
    assert_eq!(last("Straighten the pole (fixes #12)"), ["fixes #12"]);
    assert_eq!(last("Straighten\n\nFixes #12, where the tent\nfell over in the wind."), ["Fixes #12"]);
    assert_eq!(last("Straighten\n\nFixes: #12, where the tent\nfell over."), ["Fixes: #12"]);
    assert_eq!(last("Straighten\n\nThis closes #7, camp/tents#8 and #9 and the gate."), ["closes #7, camp/tents#8 and #9"]);
    assert_eq!(last("Straighten\n\nCloses https://example.invalid/7. Fixes 12ab34cd."), ["Closes https://example.invalid/7", "Fixes 12ab34cd"]);
    assert_eq!(last("Straighten\n\nFixes: 12ab34cd (\"Pitch the\n camp\")\nReviewed-by: Wren <w@example.invalid>")[0], "Fixes: 12ab34cd (\"Pitch the\n camp\")");
    for none in ["Fixes #", "Prefixes #12", "Fixes #12ab34 in the logo", "Fixes 20260101 dates", "Fixes the pole of #12", "Closes, then #12"] {
        assert!(last(none).is_empty(), "{none}: {:?}", last(none));
    }
    let carried = Carried::read("Straighten\n\nFixes #12, where the tent fell.");
    let mut finish = part("Finish (fixes #12)", Vec::new());
    assert_eq!(carried.message(&finish, true), "Finish (fixes #12)\n");
    finish.summary = "Finish, see #12".into();
    finish.body = "Fixes #123.".into();
    assert_eq!(carried.message(&finish, true), "Finish, see #12\n\nFixes #123.\n\nFixes #12\n");
}

#[test]
fn git_still_reads_the_carried_people_and_change_numbers_as_trailers() {
    let people = "Change-Id: I0123456789\nReviewed-by: Wren <wren@example.invalid>";
    for (said, body, wanted) in [
        ("Closes #7 by moving the tents.", "", people.to_owned()),
        ("Closes #7", "It holds.\n\nAcked-by: Lena <lena@example.invalid>", format!("Acked-by: Lena <lena@example.invalid>\n{people}")),
        ("Closes #7", "Acked-by: Lena <lena@example.invalid>", format!("Acked-by: Lena <lena@example.invalid>\n{people}")),
    ] {
        let f = Fixture::new();
        write(&f, "camp.txt", "tents\n");
        write(&f, "map.txt", "creek\n");
        let wide = save(&f, &format!("Begin\n\n{said}\n\n{people}"));
        let source = opened(&f.repo, &wide);
        let mut plan = halves(&source.cut);
        plan.parts[1].body = body.into();
        applied(&f.repo, &source, plan);
        let trailers = |name: &str| git(&f.repo, &["log", "--max-count=1", "--format=%(trailers:only)", name]);
        assert_eq!(trailers("main~1"), "Reviewed-by: Wren <wren@example.invalid>");
        assert_eq!(trailers("main"), wanted);
        assert!(f.repo.commit_message(&oid(&f, "main")).unwrap().contains("\n\nCloses #7\n\n"));
    }
}

#[test]
fn a_plan_that_repeats_carried_lines_does_not_write_them_twice() {
    let f = Fixture::new();
    write(&f, "camp.txt", "tents\n");
    write(&f, "map.txt", "creek\n");
    let wide = save(&f, "Begin\n\nPitch it.\n\nChange-Id: I0123456789\nSigned-off-by: Wren <wren@example.invalid>");
    let source = opened(&f.repo, &wide);
    assert_eq!((source.summary.as_str(), source.carried.lines.len()), ("Begin", 2));
    assert!(source.body.starts_with("Pitch it.\n\nChange-Id: "));
    let mut drafts = drafts(&[&["u1"], &["u2"]]);
    drafts[0].summary = "Pitch\nthe camp".into();
    drafts[0].body = "By the creek.\n\nChange-Id: I0123456789\n".into();
    let (plan, _) = check(&source.cut, &source.carried, drafts).unwrap();
    applied(&f.repo, &source, plan);
    let shown = |name: &str| f.repo.commit_message(&oid(&f, name)).unwrap();
    assert_eq!(shown("main~1"), "Pitch\n\nthe camp\nBy the creek.\n\nSigned-off-by: Wren <wren@example.invalid>\n");
    assert_eq!(shown("main"), "Part 1\n\nChange-Id: I0123456789\nSigned-off-by: Wren <wren@example.invalid>\n");
}
