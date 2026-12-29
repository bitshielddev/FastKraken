use super::{
    article::{Anchor, To},
    atlas::{self, Atlas, Edit, Remote},
    chapter::{self, Chapter, Excerpt},
    look::{LARGEST, SMALLEST},
    mark::Mark,
    page::Page,
    pieces::{Form, Prose, Role},
    places::{self, Place, Side},
    progress::{self, Progress},
    scope::Net,
    state::{Leaf, List, Open},
    steer::Landing,
    trail::{Aim, Kept, LONGEST, Mode, Stop},
    *,
};
use crate::{
    diff_doc::Kind,
    repository::{
        ChangedFile,
        tests::{opened, private_command},
    },
};
use serde_json::{Value, json};
use std::path::PathBuf;

const BYLINE: &str = "Robin Finch, some time ago";

struct Book {
    _dir: tempfile::TempDir,
    atlas: Atlas,
    local: Local,
}

impl Book {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let atlas = Atlas::build(dir.path(), Remote::Absent, private_command).unwrap();
        let local = Local::of(&opened(&atlas.root).unwrap());
        Self { _dir: dir, atlas, local }
    }

    fn git(&self, args: &[&str]) -> String {
        self.atlas.git(args).unwrap()
    }

    fn read(&self, oid: &str) -> Chapter {
        let (mut chapter, _) = Chapter::read(&self.local, oid).unwrap();
        chapter.compose(BYLINE);
        chapter
    }

    fn said(&self, message: &str) -> Chapter {
        let oid = self.atlas.commit(90, &[&self.atlas.guide], &[], message).unwrap();
        self.read(&oid)
    }

    fn file(&self, oid: &str, path: &str) -> Page {
        let change = Change { from: self.git(&["rev-parse", &format!("{oid}^")]).trim().to_owned(), to: oid.to_owned() };
        Page::read(&self.local, &change, &ChangedFile { path: path.into(), status: "Modified", from: None, submodule: None }, false)
    }
}

fn message(prose: &Prose) -> String {
    let mut told = String::new();
    for piece in prose.pieces.iter().filter(|piece| matches!(piece.form, Form::Lines | Form::Fixed) && piece.insets.is_empty()) {
        if !told.is_empty() {
            told.push_str(&"\n".repeat(piece.breaks));
        }
        told.push_str(&prose.units[piece.units.start].words.text);
    }
    told
}

fn texts(prose: &Prose, wanted: Role) -> Vec<&str> {
    prose.units.iter().filter(|unit| unit.role == wanted).map(|unit| &*unit.words.text).collect()
}

fn entries(prose: &Prose) -> Vec<String> {
    let fold = |unit: &&pieces::Unit| unit.words.links.iter().any(|link| matches!(link.to, To::Fold(_)));
    prose.units.iter().filter(fold).map(|unit| unit.words.text.to_string()).collect()
}

fn signed(chapter: &Chapter, file: usize) -> Vec<String> {
    let Excerpt::Lines { passage, .. } = &chapter.excerpts[&file] else { panic!("No lines are shown for file {file}") };
    let sign = |kind: Kind| match kind {
        Kind::Added => '+',
        Kind::Deleted => '-',
        _ => ' ',
    };
    passage.text.split('\n').zip(&passage.rows).map(|(line, (kind, _))| format!("{}{line}", sign(*kind))).collect()
}

#[test]
fn a_chapter_holds_the_whole_message_and_every_file_git_lists() {
    let book = Book::new();
    for oid in [&book.atlas.metres, &book.atlas.labels, &book.atlas.guide, &book.atlas.cache] {
        let chapter = book.read(oid);
        let (subject, body) = (book.git(&["log", "-1", "--format=%s", oid]), book.git(&["log", "-1", "--format=%b", oid]));
        assert_eq!(texts(&chapter.prose, Role::Heading(1)), [subject.trim_end()]);
        assert_eq!(message(&chapter.prose), body.trim_end_matches('\n'));
        assert_eq!(chapter.whole(), book.git(&["log", "-1", "--format=%B", oid]).trim_end_matches('\n'));
        assert_eq!(texts(&chapter.prose, Role::Aside)[0], BYLINE);
        let listed = book.git(&["diff-tree", "-r", "--no-commit-id", "--name-only", oid]);
        assert_eq!(entries(&chapter.prose), listed.lines().collect::<Vec<_>>());
        let count = listed.lines().count();
        let told = if count == 1 { "1 file changed".to_owned() } else { format!("{count} files changed") };
        assert_eq!(texts(&chapter.prose, Role::Label), [told]);
    }
    let labels = book.read(&book.atlas.labels);
    assert!(texts(&labels.prose, Role::Fixed)[0].contains("    20   40   60   80   [100 m]\n"));
}

#[test]
fn a_message_keeps_its_lines_indents_and_blanks_and_is_never_read_as_markdown() {
    let book = Book::new();
    let body = "First line,\nsecond line.\n\n\n* **not bold** <script>\n  [not a link](gone.md)\n# not a heading\n\n    let step = 10;\n\tlet wide = 20;\n\nname\tvalue\n\n   three spaces\n\nLast.";
    let chapter = book.said(&format!("Say it as written\n\n{body}"));
    assert_eq!(message(&chapter.prose), body);
    let fixed = ["    let step = 10;\n\tlet wide = 20;", "name\tvalue"];
    assert_eq!(texts(&chapter.prose, Role::Fixed), fixed);
    let bodies = chapter.prose.units.iter().filter(|unit| unit.role != Role::Aside);
    assert!(bodies.clone().all(|unit| unit.words.links.is_empty() && unit.words.styles.is_empty()));
    assert_eq!(chapter.prose.units.iter().filter(|unit| matches!(unit.role, Role::Heading(_))).count(), 1);

    let units: Vec<usize> = (0..chapter.prose.units.len()).filter(|&unit| chapter.prose.run(unit).len() > 1).collect();
    let run = chapter.prose.run(units[0]);
    assert_eq!((units, run.len()), (run.clone().collect(), 6));
    assert!((0..run.start).chain(run.end..chapter.prose.units.len()).all(|unit| chapter.prose.run(unit) == (unit..unit + 1)));

    let bare = book.said("Only a subject");
    assert_eq!((message(&bare.prose), texts(&bare.prose, Role::Heading(1))), (String::new(), vec!["Only a subject"]));
    assert_eq!(bare.prose.units.len(), 3);
    assert_eq!(texts(&bare.prose, Role::Label), ["This commit changes no files"]);
}

#[test]
fn lines_straight_after_the_first_one_stay_lines() {
    let book = Book::new();
    let body = "- store metres\n- keep the old field:\n\n    height: 12\n\nLast.";
    let chapter = book.said(&format!("Convert the heights\n{body}"));
    assert_eq!(texts(&chapter.prose, Role::Heading(1)), ["Convert the heights"]);
    assert_eq!(message(&chapter.prose), body);
    assert_eq!(chapter.whole(), format!("Convert the heights\n{body}"));
}

#[test]
fn code_and_columns_in_a_message_keep_their_alignment() {
    let table = "  state      before   after\n  contours   off      100 m";
    let list = "-  one thing\n-  another thing\n2.  a third.  And more.\n3.  a fourth.  And more.";
    let body = format!(
        "{table}\n\nTyped like this.  Two spaces follow.\nAnd here.  Again.\n\n{list}\n\nAs in:\n```rust\nlet step = 10;\n\nlet wide = 20;\n```\nand so on.\n\n~~~ never closed\nstill words"
    );
    let found = chapter::paragraphs(&body);
    let fixed: Vec<&str> = found.iter().filter(|part| part.fixed).map(|part| part.text.as_str()).collect();
    assert_eq!(fixed, [table, "```rust\nlet step = 10;", "let wide = 20;\n```"]);
    let mut joined = String::new();
    for part in &found {
        joined += &"\n".repeat(if joined.is_empty() { 0 } else { part.blanks as usize + 1 });
        joined += &part.text;
        assert_eq!(body.split('\n').nth(part.line as usize), part.text.split('\n').next());
    }
    assert_eq!(joined, body);
    let book = Book::new();
    assert_eq!(message(&book.said(&format!("Add a table\n\n{body}")).prose), body);
}

#[test]
fn a_very_long_paragraph_is_cut_for_drawing_and_joins_up_exactly() {
    let body = (1..=2_000).map(|line| format!("Line {line} of one long paragraph.")).collect::<Vec<_>>().join("\n") + "\n\nThe end.";
    let found = chapter::paragraphs(&body);
    assert!(found.len() > 4 && found.iter().all(|part| part.text.len() <= 16 * 1024));
    let mut joined = String::new();
    for part in &found {
        joined += &"\n".repeat(if joined.is_empty() { 0 } else { part.blanks as usize + 1 });
        joined += &part.text;
        assert_eq!(body.split('\n').nth(part.line as usize), part.text.split('\n').next());
    }
    assert_eq!(joined, body);
    assert!(chapter::paragraphs("").is_empty() && chapter::paragraphs("\n\n  \n").is_empty());
}

#[test]
fn an_excerpt_is_the_first_part_of_the_patch_git_shows() {
    let book = Book::new();
    let chapter = book.read(&book.atlas.labels);
    let mut seen = 0;
    for (index, file) in chapter.files().iter().enumerate().filter(|(index, _)| chapter.unfolded.contains(index)) {
        let path = file.path.to_str().unwrap();
        let patch = book.git(&["show", "--format=", "--unified=3", &book.atlas.labels, "--", path]);
        let hunk: Vec<&str> = patch.lines().skip_while(|line| !line.starts_with("@@")).skip(1).take_while(|line| !line.starts_with("@@")).collect();
        let shown = signed(&chapter, index);
        assert_eq!(shown, hunk[..shown.len()]);
        assert!(shown.len() == hunk.len() || shown.len() == 14);
        let changed = |lines: &[&str]| lines.iter().filter(|line| line.starts_with(['+', '-'])).count();
        let all: Vec<&str> = patch.lines().skip_while(|line| !line.starts_with("@@")).filter(|line| !line.starts_with("@@")).collect();
        let Excerpt::Lines { more, place, passage, .. } = &chapter.excerpts[&index] else { panic!("{path}") };
        assert_eq!(*more, changed(&all) - changed(&hunk[..shown.len()]));
        let first = patch.lines().find(|line| line.starts_with("@@")).unwrap().split('+').nth(1).unwrap();
        let start: u32 = first.split([',', ' ']).next().unwrap().parse().unwrap();
        let above = hunk.iter().take_while(|line| line.starts_with(' ')).count() as u32;
        assert_eq!(place.unwrap().line, start + above);
        assert_eq!(passage.rows[0].1, Some(start));
        seen += 1;
    }
    assert_eq!(seen, chapter.files().len().min(3));
    assert!(chapter.files().len() > 3 || chapter.unfolded.len() == chapter.files().len());
}

#[test]
fn links_in_a_chapter_lead_to_its_own_commit() {
    let book = Book::new();
    let chapter = book.read(&book.atlas.metres);
    assert_eq!(chapter.sources.len(), chapter.unfolded.len() * 2);
    for (at, source) in chapter.sources.iter().enumerate() {
        assert_eq!((source.oid.as_str(), source.view), (book.atlas.metres.as_str(), if at % 2 == 0 { View::File } else { View::Diff }));
        let place = source.place.unwrap();
        let path = source.file.path.to_str().unwrap();
        let page = book.file(&source.oid, path);
        assert_eq!(page.changes[0], place);
        let kept = book.git(&["show", &format!("{}:{path}", source.oid)]);
        assert_eq!(page.text.unwrap().doc.lines.len(), kept.lines().count());
    }
    let tip = chapter.source_tip(0).unwrap();
    assert!(tip.contains(crate::notice::short(&book.atlas.metres)) && tip.contains("left it"), "{tip}");
}

#[test]
fn every_kind_of_commit_has_a_chapter() {
    let book = Book::new();
    let root = book.read(&book.atlas.start);
    let listed = book.git(&["show", "--root", "--format=", "--name-only", &book.atlas.start]);
    assert_eq!(entries(&root.prose), listed.lines().collect::<Vec<_>>());

    let [_, merge] = book.atlas.merged().unwrap();
    let merged = book.read(&merge);
    assert_eq!(entries(&merged.prose), book.git(&["diff", "--name-only", &format!("{merge}^1"), &merge]).lines().collect::<Vec<_>>());
    let basis = format!("This is a merge. It is compared with its first parent, {}.", crate::notice::short(&book.atlas.labels));
    assert!(texts(&merged.prose, Role::Aside).contains(&basis.as_str()));

    let renamed = book.read(&book.atlas.renamed().unwrap());
    assert_eq!(entries(&renamed.prose), ["docs/reading a sheet.md · Renamed from docs/guide.md"]);

    let gone = book.atlas.deleted().unwrap();
    let deleted = book.read(&gone);
    let was = book.git(&["show", &format!("{gone}^:tests/contours.rs")]);
    assert!(signed(&deleted, 0).iter().zip(was.lines()).all(|(shown, line)| *shown == format!("-{line}")));
    assert!(texts(&deleted.prose, Role::Aside).iter().any(|text| text.starts_with("Read the file as it was · Read the diff")));

    let empty = book.read(&book.atlas.empty().unwrap());
    assert_eq!((entries(&empty.prose).len(), texts(&empty.prose, Role::Label)), (0, vec!["This commit changes no files"]));

    let assets = book.read(&book.atlas.assets().unwrap());
    assert!(assets.unfolded.iter().any(|file| matches!(&assets.excerpts[file], Excerpt::Said(said) if !said.is_empty())));
}

#[test]
fn a_chapter_whose_files_are_lost_still_gives_its_message() {
    let book = Book::new();
    let tree = book.atlas.id(&format!("{}^{{tree}}", book.atlas.labels)).unwrap();
    book.atlas.lose(&tree).unwrap();
    let chapter = book.read(&book.atlas.labels);
    assert_eq!(message(&chapter.prose), atlas::LABELS_MESSAGE.split_once("\n\n").unwrap().1);
    let missing = format!("Could not list the files of this commit. {} is not in this repository, so it cannot be read.", crate::notice::short(&tree));
    assert_eq!(texts(&chapter.prose, Role::Aside), [BYLINE, missing.as_str()]);
    assert!(chapter.sources.is_empty() && texts(&chapter.prose, Role::Label).is_empty());

    let lost = book.atlas.cache.clone();
    book.atlas.lose(&lost).unwrap();
    assert!(matches!(Chapter::read(&book.local, &lost), Err(Problem::Missing { oid, .. }) if oid == lost));
}

#[test]
fn folding_a_file_leaves_every_other_place_where_it_was() {
    let book = Book::new();
    let mut chapter = book.read(&book.atlas.labels);
    let lines = |chapter: &Chapter| -> Vec<u32> {
        let fold = |unit: &&pieces::Unit| unit.words.links.iter().any(|link| matches!(link.to, To::Fold(_)));
        chapter.prose.units.iter().filter(fold).map(|unit| chapter.prose.pieces[unit.piece].lines.start).collect()
    };
    let (before, passages) = (lines(&chapter), chapter.prose.passages.len());
    chapter.unfolded.remove(&0);
    chapter.compose(BYLINE);
    assert_eq!((lines(&chapter), chapter.prose.passages.len()), (before, passages - 1));
    assert_eq!(chapter.fold_tip(0), "Show what changed here");
}

fn line(number: u32) -> Place {
    Place::at(number, false)
}

#[test]
fn a_kept_line_is_found_again_wherever_it_went() {
    let book = Book::new();
    let path = "survey/ridge.txt";
    let rows = |from: u32| (from..=200).map(|row| format!("point {row}\n")).collect::<String>();
    let write = |minute: u64, parent: &str, text: &str| book.atlas.commit(minute, &[parent], &[Edit::write(path, text)], "Survey").unwrap();
    let was = write(70, &book.atlas.guide, &rows(1));
    let page = book.file(&was, path);
    let mark = Mark::of(&page.text.as_ref().unwrap().doc, line(120));
    let moved = |text: &str| {
        let now = write(71, &was, text);
        mark.moved(&book.file(&now, path).text.unwrap().doc, line(120)).line
    };
    let at = |text: &str, wanted: &str| text.lines().position(|line| line == wanted).unwrap() as u32 + 1;

    let added = format!("a new line\n{}{}", "another line\n".repeat(30), rows(1));
    assert_eq!(moved(&added), at(&added, "point 120"));
    assert_eq!(moved(&rows(41)), at(&rows(41), "point 120"));
    let edited = added.replace("point 120\n", "point 120 was measured again\n");
    assert_eq!(moved(&edited), at(&edited, "point 120 was measured again"));
    let cut = added.replace("point 120\n", "");
    assert!([at(&cut, "point 119"), at(&cut, "point 121")].contains(&moved(&cut)));
    let hole = |gone: std::ops::RangeInclusive<u32>| gone.fold(added.clone(), |text, row| text.replace(&format!("point {row}\n"), ""));
    let small = hole(113..=127);
    assert!([at(&small, "point 112"), at(&small, "point 128")].contains(&moved(&small)));
    let large = hole(100..=140);
    assert!((at(&large, "point 88")..=at(&large, "point 152")).contains(&moved(&large)));
    assert_eq!(moved("nothing is left\nof the survey\n"), 120);
    assert_eq!(Mark::default().moved(&page.text.unwrap().doc, line(7)), line(7));
}

#[test]
fn a_line_among_its_twins_is_told_apart_by_what_is_around_it() {
    let book = Book::new();
    let path = "src/blocks.rs";
    let block = |name: &str| format!("fn {name}() {{\n    start();\n    stop();\n}}\n\n");
    let was = book.atlas.commit(70, &[&book.atlas.guide], &[Edit::write(path, ["one", "two", "three", "four"].map(block).concat())], "Add").unwrap();
    let mark = Mark::of(&book.file(&was, path).text.unwrap().doc, line(13));
    let text = ["zero", "one", "more", "two", "three", "four"].map(block).concat();
    let now = book.atlas.commit(71, &[&was], &[Edit::write(path, &text)], "Add more").unwrap();
    let found = mark.moved(&book.file(&now, path).text.unwrap().doc, line(13)).line;
    assert_eq!(found, text.lines().position(|line| line.contains("three")).unwrap() as u32 + 3);
}

#[test]
fn changes_found_together_are_those_found_one_by_one() {
    let book = Book::new();
    let path = "survey/ridge.txt";
    let text = |every: usize| (1..=900).map(|row| if row % every == 0 { format!("changed {row}\n") } else { format!("point {row}\n") }).collect::<String>();
    let was = book.atlas.commit(70, &[&book.atlas.guide], &[Edit::write(path, text(1_000))], "Survey").unwrap();
    let now = book.atlas.commit(71, &[&was], &[Edit::write(path, text(7))], "Survey again").unwrap();
    let page = book.file(&now, path);
    let hunks = book.git(&["diff", "--unified=0", &was, &now, "--", path]).lines().filter(|line| line.starts_with("@@")).count();
    assert_eq!(page.changes.len(), hunks);
    for doc in [&page.text.as_ref().unwrap().doc, &page.diff.as_ref().unwrap().doc] {
        let each: Vec<usize> = page.changes.iter().map(|change| places::start_of(doc, *change).unwrap()).collect();
        assert_eq!(places::starts(doc, &page.changes), each);
    }
}

fn saved(worktree: &str, scope: u64, noted: i64) -> Value {
    let place = json!({"side": "New", "line": 12, "beside": 12});
    json!({
        "worktree": worktree.as_bytes(), "scope": scope, "noted": noted, "mode": "Chapters", "commit": null, "file": b"src/tiles.rs".to_vec(),
        "view": "Diff", "plain": true, "passage": {"place": place, "y": 140.5, "mark": [1, 2, 3]}, "chapter": "ab12", "seen": [1, 2, 3],
    })
}

fn kept(held: Vec<Value>) -> Vec<Value> {
    let held = held.into_iter().map(|held| serde_json::from_value::<Progress>(held).unwrap()).collect();
    progress::sanitized(held).iter().map(|held| serde_json::to_value(held).unwrap()).collect()
}

#[test]
fn saved_places_are_bounded_for_each_worktree_and_in_all() {
    let many: Vec<Value> = (0..40).map(|scope| saved("/maps/one", scope, 1_000 + scope as i64)).collect();
    let one = kept(many);
    assert_eq!(one.iter().map(|held| held["scope"].as_u64().unwrap()).collect::<Vec<_>>(), (28..40).rev().collect::<Vec<_>>());
    let across: Vec<Value> = (0..200).map(|at| saved(&format!("/maps/{at}"), 1, at)).collect();
    let all = kept(across);
    assert_eq!((all.len(), all[0]["noted"].as_i64(), all[63]["noted"].as_i64()), (64, Some(199), Some(136)));
    let twice = kept(vec![saved("/maps/one", 1, 5), saved("/maps/one", 1, 9), saved("", 3, 10)]);
    assert_eq!((twice.len(), twice[0]["noted"].as_i64()), (1, Some(9)));
    let mut long = saved("/maps/one", 1, 5);
    long["seen"] = json!((0..900).collect::<Vec<u64>>());
    assert_eq!(kept(vec![long])[0]["seen"], json!((400..900).collect::<Vec<u64>>()));
}

#[test]
fn damaged_places_are_read_as_far_as_they_go() {
    let wrong = json!({
        "worktree": b"/maps/one".to_vec(), "scope": 4, "noted": 1, "mode": "Walkthrough", "commit": 7, "file": "not bytes", "view": [],
        "plain": "yes", "passage": {"place": {"side": "Up", "line": 1, "beside": 1}, "y": 3.0}, "chapter": {}, "paragraph": 9, "seen": [1, "two", 3], "later": true,
    });
    let read = kept(vec![wrong]);
    let plain = serde_json::to_value(serde_json::from_value::<Progress>(json!({"worktree": b"/maps/one".to_vec(), "scope": 4, "noted": 1, "seen": [1, 3]})).unwrap()).unwrap();
    assert_eq!(read, [plain]);
    assert_eq!((read[0]["mode"].as_str(), read[0]["view"].as_str()), (Some("Files"), Some("File")));
    let odd: Progress = serde_json::from_value(saved("/maps/one", 1, 1)).unwrap();
    let mark = &serde_json::to_value(&odd).unwrap()["passage"]["mark"];
    assert!(mark.as_array().unwrap().iter().all(|hash| hash == 0));
}

#[test]
fn places_saved_by_two_windows_are_joined() {
    let ours = json!([saved("/maps/one", 1, 5), saved("/maps/two", 1, 8)]);
    let theirs = json!([saved("/maps/one", 1, 7), saved("/maps/three", 1, 6), {"worktree": 5}]);
    let both = progress::merged(&ours, &theirs);
    let named: Vec<(String, i64)> = both.as_array().unwrap().iter().map(|held| (text_of(&held["worktree"]), held["noted"].as_i64().unwrap())).collect();
    assert_eq!(named, [("/maps/two".to_owned(), 8), ("/maps/one".to_owned(), 7), ("/maps/three".to_owned(), 6)]);
}

#[test]
fn a_place_dated_ahead_of_the_clock_gives_way_to_the_next_one() {
    let now = crate::view::now();
    let ahead = now + 30 * 24 * 60 * 60;
    let read = kept(vec![saved("/maps/one", 1, ahead)]);
    assert!((now..=now + 60).contains(&read[0]["noted"].as_i64().unwrap()));
    let mut ours = saved("/maps/one", 1, now - 30);
    ours["chapter"] = json!("cd34");
    let both = progress::merged(&json!([ours.clone()]), &json!([saved("/maps/one", 1, ahead), saved("/maps/two", 1, ahead)]));
    assert_eq!(both.as_array().unwrap().iter().map(|held| text_of(&held["worktree"])).collect::<Vec<_>>(), ["/maps/one", "/maps/two"]);
    assert_eq!((&both[0]["chapter"], &both[0]["noted"]), (&json!("cd34"), &ours["noted"]));
}

#[test]
fn files_whose_names_differ_in_any_byte_are_ticked_apart() {
    use std::{ffi::OsStr, os::unix::ffi::OsStrExt};
    let mut open = open(&["one"]);
    let named = |name: &[u8]| ChangedFile { path: OsStr::from_bytes(name).into(), status: "Modified", from: None, submodule: None };
    let files = vec![named(b"caf\xe8.txt"), named(b"caf\xe9.txt")];
    (open.at, open.file) = (At::Commit("one".into()), Some(files[0].path.clone()));
    open.leaf = Some(Leaf { change: Change { from: "a".into(), to: "b".into() }, files, notes: Vec::new() });
    open.note_file();
    assert_eq!([0, 1].map(|index| open.seen_file(index)), [true, false]);
}

fn text_of(bytes: &Value) -> String {
    String::from_utf8(bytes.as_array().unwrap().iter().map(|byte| byte.as_u64().unwrap() as u8).collect()).unwrap()
}

#[test]
fn reading_choices_have_defaults_and_stay_within_their_limits() {
    let look: Look = serde_json::from_value(json!({"size": 16, "wrap": false})).unwrap();
    assert_eq!(look, Look { size: 16, wrap: false, ..Look::default() });
    let sized = |size: u32| Look { size, ..Look::default() }.sanitized().size;
    assert_eq!([0, 9_999, 15].map(sized), [SMALLEST, LARGEST, 15]);
}

fn open(commits: &[&str]) -> Open {
    let mut open = Open::new(Scope::Commits(commits.iter().map(|oid| (*oid).to_owned()).collect()), 0, None, [false; 15]);
    let change = Change { from: "a".into(), to: "b".into() };
    open.resolved = Some(Resolved {
        title: String::new(),
        onto: None,
        commits: commits.iter().map(|oid| (*oid).to_owned()).collect(),
        net: Some(Net { change, files: Vec::new() }),
        lost: None,
        notes: Vec::new(),
    });
    open
}

fn stop(oid: &str, path: &str) -> Stop {
    Stop::File(Box::new(Kept {
        at: At::Commit(oid.to_owned()),
        file: Some(PathBuf::from(path)),
        guest: None,
        view: View::File,
        plain: false,
        aim: Landing::Top.into(),
        list: List::Text,
        returning: None,
    }))
}

fn chapter_stop(oid: &str) -> Stop {
    Stop::Chapter { oid: oid.to_owned(), aim: Landing::Top.into(), left: None }
}

fn steps(open: &Open) -> Vec<String> {
    let named = |stop: &Stop| match stop {
        Stop::Chapter { oid, .. } => format!("chapter {oid}"),
        Stop::File(kept) => kept.file.as_ref().unwrap().display().to_string(),
        Stop::Proposal(_) => "the preview".to_owned(),
        Stop::Walkthrough { .. } => "the walkthrough".to_owned(),
    };
    open.trail.iter().map(named).collect()
}

#[test]
fn the_way_back_is_short_and_never_forgets_the_chapter() {
    let mut open = open(&["one", "two"]);
    open.push(chapter_stop("one"));
    (0..40).for_each(|at| open.push(stop("two", &format!("file {at}"))));
    let wanted: Vec<String> = std::iter::once("chapter one".to_owned()).chain((41 - LONGEST..40).map(|at| format!("file {at}"))).collect();
    assert_eq!(steps(&open), wanted);
    assert_eq!(open.back_to().unwrap(), ("Back", "Back to file 39 (Esc)".to_owned()));
    open.trail.truncate(1);
    assert_eq!(open.back_to().unwrap().0, "Back to paragraph");

    open.push(stop("two", "here"));
    open.push(stop("two", "there"));
    (open.at, open.file) = (At::Commit("two".into()), Some("there".into()));
    open.retrace();
    assert_eq!(steps(&open), ["chapter one", "here"]);
    open.push(stop("gone", "with its commit"));
    open.prune();
    assert_eq!(steps(&open), ["chapter one", "here"]);
}

#[test]
fn a_place_says_which_chapter_is_read() {
    let mut open = open(&["one", "two", "three"]);
    assert_eq!((open.numbered(), open.chapter_count()), ("3 chapters".to_owned(), 3));
    open.chapters.at = Some("two".into());
    assert_eq!(open.numbered(), "Chapter 2 of 3");
    assert_eq!([true, false].map(|forward| open.chapter_beside(forward).cloned()), [Some("three".to_owned()), Some("one".to_owned())]);
    let before: Vec<String> = ["one", "two", "three"].map(str::to_owned).into();
    open.resolved.as_mut().unwrap().commits = vec!["one".into(), "new".into(), "three".into()];
    let near = open.resettle(&before).map(|(oid, Aim { landing, .. })| (oid, matches!(landing, Landing::Top)));
    assert_eq!((near, open.chapters.lost.as_deref()), (Some(("new".to_owned(), true)), Some("two")));
}

#[test]
fn a_saved_place_never_holds_what_was_read() {
    let names = ["worktree", "scope", "noted", "mode", "commit", "file", "view", "plain", "passage", "chapter", "paragraph", "telling", "article", "seen"];
    let mut told = saved("/maps/one", 1, 1);
    (told["telling"], told["article"]) = (json!(true), json!(["0001-ab", null]));
    let held: Progress = serde_json::from_value(told).unwrap();
    let held = serde_json::to_value(held).unwrap();
    assert_eq!((&held["telling"], &held["article"]), (&json!(true), &json!(["0001-ab", null])));
    let mut found: Vec<&str> = held.as_object().unwrap().keys().map(String::as_str).collect();
    let mut wanted = names.to_vec();
    (found.sort_unstable(), wanted.sort_unstable());
    assert_eq!(found, wanted);
    let mut inside: Vec<&str> = held["passage"].as_object().unwrap().keys().map(String::as_str).collect();
    inside.sort_unstable();
    assert_eq!(inside, ["anchor", "mark", "place", "y"]);
    assert_eq!(serde_json::to_value(Anchor::default()).unwrap(), json!({"print": 0, "under": 0, "nth": 0}));
}

#[test]
fn files_come_first_until_chapters_are_chosen() {
    assert_eq!((Mode::default(), serde_json::to_value(Side::New).unwrap()), (Mode::Files, json!("New")));
    assert!(HELP.iter().any(|(title, _)| *title == "Chapters"));
}
