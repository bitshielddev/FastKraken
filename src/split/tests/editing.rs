use super::*;
use crate::split::editor::{Editor, Goal, Row, To};

fn trail() -> (Fixture, String) {
    let f = Fixture::new();
    put(&f, "guide.txt", numbered(1, 40));
    put(&f, "old.txt", numbered(1, 30));
    save(&f, "Start");
    put(&f, "guide.txt", numbered(1, 40).replace("line 3\n", "line three\nand more\nand again\n").replace("line 20\n", "").replace("line 38\n", "line last\n"));
    fs::rename(f.dir.join("old.txt"), f.dir.join("new.txt")).unwrap();
    put(&f, "new.txt", numbered(1, 30).replace("line 9\n", "line nine\n"));
    put(&f, "map.txt", "north\nsouth\n");
    let commit = save(&f, "Rework the trail\n\nCo-authored-by: Ada <ada@example.invalid>\nFixes #7");
    (f, commit)
}

fn unit(cut: &Cut, path: &str, at: usize) -> Id {
    cut.files.iter().find(|file| file.path == Path::new(path)).unwrap().units()[at].id
}

fn planned(source: &Arc<Source>) -> Plan {
    let cut = &source.cut;
    let mut first = part("Rename the notes", vec![unit(cut, "new.txt", 0), unit(cut, "new.txt", 1)]);
    first.reason = "The rename stands alone.".into();
    let mut second = part("Edit the guide", vec![unit(cut, "guide.txt", 0), unit(cut, "guide.txt", 1)]);
    second.body = "Two places.".into();
    let third = part("Add the map", vec![unit(cut, "guide.txt", 2), unit(cut, "map.txt", 0)]);
    Plan { parts: vec![first, second, third], unplaced: Vec::new() }
}

fn editor(f: &Fixture, commit: &str) -> Editor {
    let source = opened(&f.repo, commit);
    let plan = planned(&source);
    Editor::new(source, plan, Mended::default())
}

fn listed(editor: &Editor) -> Vec<String> {
    let name = |row: &Row| match row {
        Row::Unplaced => "Not placed".to_owned(),
        Row::Part(at) => format!("{} {}", at + 1, editor.plan().parts[*at].summary),
        Row::File(file) => format!("  {} {} {}/{}", file.status, file.path.display(), file.here, file.changes),
        Row::Change { lines, text, .. } => format!("    {lines} {text}"),
    };
    editor.rows().iter().map(name).collect()
}

fn row(editor: &Editor, wanted: &str) -> usize {
    listed(editor).iter().position(|row| row.trim() == wanted).unwrap_or_else(|| panic!("no {wanted} in {:?}", listed(editor)))
}

#[test]
fn only_the_selected_commit_lists_its_files_and_a_spread_file_opens_to_its_changes() {
    let (f, commit) = trail();
    let mut editor = editor(&f, &commit);
    assert_eq!(editor.heading(), "Split “Rework the trail”");
    assert_eq!(editor.summary(), "3 commits from 6 changes in 3 files");
    assert_eq!(listed(&editor), ["1 Rename the notes", "  Renamed new.txt 2/2", "2 Edit the guide", "3 Add the map"]);
    editor.highlight(3);
    assert_eq!(listed(&editor), ["1 Rename the notes", "2 Edit the guide", "3 Add the map", "  Modified guide.txt 1/3", "  Added map.txt 1/1"]);
    assert_eq!((editor.highlighted(), editor.place()), (2, Some(2)));
    editor.step(1);
    editor.sideways(true);
    assert_eq!(listed(&editor)[3..5], ["  Modified guide.txt 1/3", "    39 line last"]);
    editor.highlight(1);
    assert_eq!(listed(&editor)[1..5], ["2 Edit the guide", "  Modified guide.txt 2/3", "    3–5 line three", "    −20 line 20"]);
    let count = editor.count_of(Some(1));
    assert_eq!((count.files, count.added, count.removed), (1, 3, 2));
    editor.sideways(false);
    assert_eq!(listed(&editor), ["1 Rename the notes", "2 Edit the guide", "3 Add the map"]);
    editor.step(1);
    assert_eq!((editor.place(), editor.highlighted()), (Some(2), 2));
    editor.sideways(true);
    assert_eq!(listed(&editor).len(), 6);
}

#[test]
fn the_arrow_of_another_commit_opens_it_and_the_arrow_of_the_open_one_folds_it() {
    let (f, commit) = trail();
    let mut editor = editor(&f, &commit);
    let opened = ["1 Rename the notes", "2 Edit the guide", "3 Add the map", "  Modified guide.txt 1/3", "  Added map.txt 1/1"];
    editor.toggle(row(&editor, "3 Add the map"));
    assert_eq!(listed(&editor), opened);
    editor.toggle(2);
    assert_eq!(listed(&editor), opened[..3]);
    editor.toggle(1);
    assert_eq!(listed(&editor), ["1 Rename the notes", "2 Edit the guide", "  Modified guide.txt 2/3", "3 Add the map"]);
    editor.toggle(1);
    editor.toggle(1);
    assert_eq!(listed(&editor).len(), 4);
    let guide = row(&editor, "Modified guide.txt 2/3");
    editor.move_to(guide, To::Unplaced);
    editor.toggle(0);
    assert_eq!(listed(&editor)[..2], ["Not placed", "  Modified guide.txt 2/3"]);
}

#[test]
fn a_change_moves_to_another_commit_to_a_new_one_or_out_of_every_commit() {
    let (f, commit) = trail();
    let mut editor = editor(&f, &commit);
    editor.highlight(2);
    let guide = row(&editor, "Modified guide.txt 2/3");
    editor.toggle(guide);
    let ford = row(&editor, "−20 line 20");
    assert_eq!(editor.move_to(ford, To::Part(1)), None, "it is already there");
    assert_eq!(editor.move_to(ford, To::Part(2)), Some(1));
    assert_eq!((editor.place(), editor.problem()), (Some(1), None));
    let change = row(&editor, "3–5 line three");
    assert_eq!(editor.move_to(change, To::New), Some(1));
    assert_eq!(editor.place(), Some(2));
    assert_eq!(editor.plan().parts.len(), 4);
    assert_eq!(editor.problem().unwrap(), "Commit 2 holds no changes. Move a change into it or remove it.");
    editor.highlight(1);
    assert_eq!(editor.remove(), Some(1));
    assert_eq!(editor.problem().unwrap(), "Commit 2 has no summary.");
    assert!(editor.edit(1, "  Name the ford ", "Because.\n"));
    assert_eq!((editor.plan().parts[1].summary.as_str(), editor.plan().parts[1].body.as_str()), ("Name the ford", "Because."));
    assert_eq!(editor.problem(), None);
    let guide = row(&editor, "Modified guide.txt 1/3");
    assert_eq!(editor.move_to(guide, To::Unplaced), Some(1));
    assert_eq!(listed(&editor)[0], "Not placed");
    assert_eq!(editor.problem().unwrap(), "1 change is not placed yet. Move it into a commit first.");
    editor.highlight(0);
    assert_eq!(editor.place(), None);
    let waiting = row(&editor, "Modified guide.txt 1/3");
    assert_eq!(editor.move_to(waiting, To::Part(1)), Some(1));
    assert_eq!((editor.place(), editor.problem()), (Some(0), None));
}

#[test]
fn commits_are_reordered_and_joined_with_their_messages_and_every_edit_can_be_undone() {
    let (f, commit) = trail();
    let mut editor = editor(&f, &commit);
    let before = editor.plan().clone();
    assert!(!editor.can_undo());
    assert_eq!(editor.join(), None, "the first commit has none before it");
    assert_eq!(editor.shift(-1), None);
    assert_eq!(editor.shift(1), Some(0));
    assert_eq!(editor.place(), Some(1));
    assert_eq!(editor.move_part(2, 0), Some(0));
    assert_eq!(listed(&editor)[0], "1 Add the map");
    editor.highlight(row(&editor, "3 Rename the notes"));
    assert_eq!(editor.join(), Some(1));
    let joined = &editor.plan().parts[1];
    assert_eq!((joined.summary.as_str(), joined.body.as_str()), ("Edit the guide", "Two places.\n\nRename the notes"));
    assert_eq!((joined.reason.as_str(), joined.units.len()), ("The rename stands alone.", 4));
    let after = editor.plan().clone();
    while editor.can_undo() {
        assert!(editor.undo().is_some());
    }
    assert_eq!(*editor.plan(), before);
    while editor.can_redo() {
        assert!(editor.redo().is_some());
    }
    assert_eq!(*editor.plan(), after);
}

#[test]
fn tied_files_move_together_and_the_view_says_so_once() {
    let (f, cut) = traded();
    let commit = cut.commit.clone();
    let source = opened(&f.repo, &commit);
    let ids = ids(&source.cut);
    let mut editor = Editor::new(source, Plan { parts: vec![part("All", ids), part("None", Vec::new())], unplaced: Vec::new() }, Mended::default());
    let tied = editor.source().cut.ties().remove(0);
    let at = (0..editor.rows().len()).find(|at| editor.picked(*at).iter().any(|id| tied.contains(id))).unwrap();
    let picked = editor.picked(at);
    assert!(!tied.iter().all(|id| picked.contains(id)));
    editor.move_to(at, To::Part(1));
    assert!(editor.note().unwrap().contains("moved too"), "{:?}", editor.note());
    assert!(tied.iter().all(|id| editor.plan().parts[1].units.contains(id)));
    editor.highlight(editor.rows().len() - 1);
    assert_eq!(editor.note(), None);
}

#[test]
fn the_lines_fastkraken_adds_are_shown_apart_from_what_was_typed() {
    let (f, commit) = trail();
    let mut editor = editor(&f, &commit);
    assert_eq!(editor.added_lines(0), ["Co-authored-by: Ada <ada@example.invalid>"]);
    assert_eq!(editor.added_lines(2), ["Co-authored-by: Ada <ada@example.invalid>", "Fixes #7"]);
    editor.edit(2, "Add the map", "Fixes #7");
    assert_eq!(editor.added_lines(2), ["Co-authored-by: Ada <ada@example.invalid>"]);
}

#[test]
fn a_change_is_found_at_the_line_it_has_in_its_own_commit() {
    let (f, commit) = trail();
    let mut editor = editor(&f, &commit);
    editor.move_part(1, 0);
    editor.toggle(row(&editor, "Modified guide.txt 2/3"));
    editor.highlight(row(&editor, "−20 line 20"));
    assert_eq!(editor.goal(), Some(Goal { old: Some(20), new: None }));
    editor.highlight(row(&editor, "3 Add the map"));
    editor.highlight(row(&editor, "39 line last"));
    assert_eq!(editor.goal(), Some(Goal { old: None, new: Some(39) }));
    editor.shift(-2);
    editor.highlight(row(&editor, "39 line last"));
    assert_eq!(editor.goal(), Some(Goal { old: None, new: Some(38) }));
}

#[test]
fn everything_that_is_not_placed_moves_at_once_and_comes_back_with_one_undo() {
    let (f, commit) = trail();
    let source = opened(&f.repo, &commit);
    let mut plan = planned(&source);
    plan.unplaced = plan.parts.remove(1).units;
    plan.unplaced.extend(std::mem::take(&mut plan.parts[1].units));
    let waiting = plan.unplaced.clone();
    let mut editor = Editor::new(source, plan.clone(), Mended::default());
    assert_eq!((editor.current(), waiting.len()), (Some(&Row::Unplaced), 4));
    assert_eq!(editor.move_to(0, To::Unplaced), None);
    assert_eq!(editor.move_to(0, To::Part(1)), Some(1));
    assert_eq!((editor.plan().parts[1].units.clone(), editor.problem()), (waiting.clone(), None));
    assert!(editor.undo().is_some() && *editor.plan() == plan && !editor.can_undo());
    assert_eq!(editor.move_to(0, To::New), Some(2));
    assert_eq!((editor.plan().parts[2].units.clone(), editor.place()), (waiting, Some(2)));
}

#[test]
fn a_file_the_model_was_not_shown_is_told_apart_from_one_it_forgot() {
    let (f, commit) = trail();
    let mut source = (*opened(&f.repo, &commit)).clone();
    let at = |source: &Source, path: &str| source.cut.files.iter().position(|file| file.path == Path::new(path)).unwrap();
    let map = at(&source, "map.txt");
    source.cut.regroup(map, Form::Whole);
    let mut plan = planned(&Arc::new(source.clone()));
    let (hidden, forgotten) = (plan.parts[2].units.pop().unwrap(), plan.parts[1].units.pop().unwrap());
    plan.unplaced = vec![forgotten, hidden];
    let mended = Mended { missing: vec![forgotten], hidden: vec![hidden], ..Mended::default() };
    let mut editor = Editor::new(Arc::new(source), plan, mended);
    let unshown = |editor: &Editor| -> Vec<(String, bool)> {
        let files = editor.rows().iter().filter_map(|row| if let Row::File(file) = row { Some(file) } else { None });
        files.map(|file| (file.path.display().to_string(), file.unshown)).collect()
    };
    assert_eq!(unshown(&editor), [("guide.txt".to_owned(), false), ("map.txt".to_owned(), true)]);
    assert!(!editor.unshown());
    let row = row(&editor, "Added map.txt 1/1");
    editor.highlight(row);
    assert!(editor.unshown());
    editor.move_to(row, To::Part(0));
    editor.highlight(1);
    assert!(unshown(&editor).iter().all(|(_, unshown)| !unshown), "once placed it is a file like any other");
}

#[test]
fn what_was_mended_in_a_plan_is_told_until_the_first_edit() {
    let (f, commit) = trail();
    let source = opened(&f.repo, &commit);
    let plan = planned(&source);
    let one = plan.parts[0].units[0];
    let mended = Mended { missing: vec![one], hidden: vec![one, one], gathered: vec![one, one], dropped: 1, ..Mended::default() };
    let mut editor = Editor::new(source, plan, mended);
    assert_eq!(
        editor.mended().unwrap(),
        "1 change was missing from the plan. 2 changes were not shown to the model. 2 changes were moved to stay with the changes they are tied to. 1 commit without changes was left out."
    );
    editor.shift(1);
    assert_eq!(editor.mended(), None);
}

#[test]
fn trees_rebuilt_from_the_first_changed_commit_match_trees_built_whole_after_any_edit() {
    let (f, commit) = awkward();
    let source = opened(&f.repo, &commit);
    let mut dice = Dice(0x5eed_cafe);
    let plan = dice.plan(&source.cut);
    let mut editor = Editor::new(source.clone(), plan.clone(), Mended::default());
    let mut built = trees(&f.repo, &source.cut, &plan.parts, 0).unwrap();
    for turn in 0..60 {
        editor.highlight(dice.below(editor.rows().len()));
        let at = dice.below(editor.rows().len());
        let parts = editor.plan().parts.len();
        let first = match dice.below(8) {
            0 => editor.join(),
            1 => editor.shift(if turn % 2 == 0 { 1 } else { -1 }),
            2 => editor.move_to(at, To::New),
            3 => editor.move_to(at, To::Unplaced),
            4 => editor.undo(),
            5 => editor.redo(),
            6 => editor.remove(),
            _ => editor.move_to(at, To::Part(dice.below(parts.max(1)))),
        };
        let Some(first) = first else { continue };
        built.truncate(first);
        let from = built.len();
        built.extend(trees(&f.repo, &source.cut, &editor.plan().parts, from).unwrap());
        assert_eq!(built, trees(&f.repo, &source.cut, &editor.plan().parts, 0).unwrap(), "turn {turn}");
        let held = editor.plan().parts.iter().map(|part| part.units.len()).sum::<usize>() + editor.plan().unplaced.len();
        assert_eq!(held, source.cut.units().count(), "turn {turn}");
        assert!(editor.highlighted() < editor.rows().len());
    }
    while editor.undo().is_some() {}
    assert_eq!(*editor.plan(), plan);
    assert_eq!(editor.problem(), plan.problem(&source.cut));
}

#[test]
fn what_holds_a_split_back_follows_every_edit() {
    let (f, commit) = trail();
    let mut editor = editor(&f, &commit);
    assert_eq!(editor.problem(), None);
    editor.move_to(1, To::New);
    assert_eq!(editor.problem().unwrap(), "Commit 1 holds no changes. Move a change into it or remove it.");
    editor.highlight(0);
    editor.remove();
    assert_eq!(editor.problem().unwrap(), "Commit 1 has no summary.");
    editor.edit(0, "Move the notes", "");
    assert_eq!(editor.problem(), None);
    editor.undo();
    assert_eq!(editor.problem().unwrap(), "Commit 1 has no summary.");
}
