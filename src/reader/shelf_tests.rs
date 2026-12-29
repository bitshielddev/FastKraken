use super::{
    brief::Format,
    shelf::{Keeping, Shelf},
    walkthrough_tests::Desk,
    *,
};
use crate::storage::tests::Folder;
use serde_json::Value;
use std::{collections::{BTreeMap, BTreeSet}, fs, os::unix::fs::PermissionsExt, path::Path};

const FIRST: i64 = 1_700_000_000_000;
const SHAPE: &[&str] = &[
    "Code: from number, language text, text text",
    "Excerpt: file number, rows number, rows text, text text",
    "File: side text",
    "Heading: level number",
    "List: first number, loose bool",
    "Message: oid text",
    "Paragraph: text text",
    "Quote: note text",
    "Ref: Unix number",
    "Set: text text",
    "Table: aligned text",
    "anchor: nth number, print number, under number",
    "at: Commit text",
    "blocks: kind text",
    "body: cut bool, format text, painted number, painted text, writer text",
    "both: colours number, colours text",
    "branch: Unix number",
    "cells: text text",
    "change: from text, to text",
    "cites: Held number",
    "coverage: files number, messages number, omitted number",
    "evidence: at text, label text, message text, unsaid number",
    "file: path text, status text",
    "files: path text, status text",
    "head: about text, commits number, covers text, files number, print text, repository text, title text, version number, writer text, written number",
    "kind: Cutout text, Set text",
    "left: more number, others number",
    "lines: end number, start number",
    "links: picture bool",
    "name: text text",
    "passage: file number, rows number, rows text, text text",
    "range: end number, start number",
    "resolved: commits text, onto text, title text",
    "side: colours number, colours text",
    "styles: code bool, end number, picture bool, raw bool, slanted bool, start number, strong bool, struck bool",
    "to: Cite number",
    "value: text text",
    "words: text text",
];

fn pages(told: &super::walkthrough::Walkthrough) -> String {
    told.prose.units.iter().map(|unit| format!("{:?} {} {:?}\n", unit.role, unit.words.text, unit.words.links)).collect()
}

fn coloured(told: &super::walkthrough::Walkthrough) -> Vec<(usize, usize)> {
    let mut held: Vec<(usize, usize)> = told.prose.colours.iter().map(|(unit, lines)| (*unit, lines.iter().map(Vec::len).sum())).collect();
    held.sort_unstable();
    held
}

fn branch(base: Base) -> Scope {
    Scope::Branch { branch: atlas::FEATURE.into(), base }
}

fn main() -> Base {
    Base::Ref("refs/heads/main".into())
}

#[test]
fn a_saved_article_reads_as_it_did_with_its_sources_open_and_its_colours() {
    let (desk, folder) = (Desk::new(), Folder::new());
    let (shelf, repository) = (Shelf::under(&folder.0), Path::new("/work/atlas/.git"));
    for (index, format) in Format::ALL.into_iter().enumerate() {
        let request = desk.request(format);
        let mut told = desk.told(&request);
        let saved = shelf.save(repository, &branch(main()), &told, FIRST + index as i64).unwrap();
        assert_eq!((saved.covers.as_str(), saved.writer.as_str()), (request.identity.resolved().title.as_str(), told.writer.as_str()));
        let (read, mut again) = shelf.read(&saved.id).unwrap();
        assert_eq!(read, saved);
        assert_eq!(again.kept, Keeping::Here(saved.id.clone()));
        assert_eq!((again.resolved.clone(), again.covered(), again.strays().to_vec()), (told.resolved.clone(), told.covered(), told.strays().to_vec()));
        assert_eq!((pages(&again), coloured(&again)), (pages(&told), coloured(&told)));
        assert!(!coloured(&again).is_empty());
        assert_eq!((told.toggle(0), again.toggle(0)), (Some(true), Some(true)));
        assert_eq!((pages(&again), coloured(&again)), (pages(&told), coloured(&told)));
        assert_eq!(again.errand(0), told.errand(0));
    }
    let listed = shelf.list(repository);
    assert_eq!(listed.saved.iter().map(|saved| (saved.written, saved.id.starts_with(&FIRST.to_string()))).collect::<Vec<_>>(), [(FIRST / 1_000, false), (FIRST / 1_000, true)]);
    assert!(shelf.list(Path::new("/work/other/.git")).saved.is_empty());
}

#[test]
fn the_files_can_be_read_by_nobody_else() {
    let (desk, folder) = (Desk::new(), Folder::new());
    let shelf = Shelf::under(&folder.0);
    let saved = shelf.save(Path::new("/work/atlas/.git"), &branch(main()), &desk.told(&desk.request(Format::Html)), FIRST).unwrap();
    let held = folder.0.join("walkthroughs");
    let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
    assert_eq!((mode(&held), mode(&held.join(format!("{}.jsonl", saved.id)))), (0o700, 0o600));
    assert_eq!(fs::read_dir(&held).unwrap().count(), 1);
    shelf.remove(&saved.id).unwrap();
    shelf.remove(&saved.id).unwrap();
    assert_eq!(fs::read_dir(&held).unwrap().count(), 0);
    assert_eq!(shelf.read(&saved.id).err().as_deref(), Some("It has been deleted."));
}

#[test]
fn the_article_about_these_very_commits_comes_before_a_newer_one_about_others() {
    let (desk, folder) = (Desk::new(), Folder::new());
    let (shelf, repository) = (Shelf::under(&folder.0), Path::new("/work/atlas/.git"));
    let (scope, request) = (branch(main()), desk.request(Format::Html));
    let now = request.identity.resolved().clone();
    let mut moved = desk.told(&request);
    moved.resolved.commits.pop();
    let first = shelf.save(repository, &scope, &desk.told(&request), FIRST).unwrap();
    let second = shelf.save(repository, &scope, &moved, FIRST + 60).unwrap();
    let kept = |scope: &Scope, resolved: Option<&Resolved>| shelf.find(repository, scope, resolved).map(|told| told.kept);
    assert_eq!(kept(&scope, Some(&now)), Some(Keeping::Here(first.id.clone())));
    assert_eq!(kept(&branch(Base::Suggested), Some(&now)), Some(Keeping::Here(first.id.clone())));
    let later = Resolved { commits: Vec::new(), ..now.clone() };
    assert_eq!(kept(&scope, Some(&later)), Some(Keeping::Here(second.id.clone())));
    assert_eq!(kept(&scope, None), Some(Keeping::Here(second.id)));
    assert_eq!(kept(&branch(Base::Suggested), None), None);
    assert!(shelf.find(Path::new("/work/other/.git"), &scope, Some(&now)).is_none());
}

#[test]
fn a_damaged_or_newer_file_is_never_shown_and_never_lost() {
    let (desk, folder) = (Desk::new(), Folder::new());
    let (shelf, repository) = (Shelf::under(&folder.0), Path::new("/work/atlas/.git"));
    let (scope, request) = (branch(main()), desk.request(Format::Markdown));
    let earlier = shelf.save(repository, &scope, &desk.told(&request), FIRST).unwrap();
    let damaged = shelf.save(repository, &scope, &desk.told(&request), FIRST + 1).unwrap();
    let newer = shelf.save(repository, &scope, &desk.told(&request), FIRST + 2).unwrap();
    let file = |id: &str| folder.0.join("walkthroughs").join(format!("{id}.jsonl"));
    let alter = |id: &str, from: &str, to: &str| {
        let text = fs::read_to_string(file(id)).unwrap();
        assert!(text.contains(from));
        fs::write(file(id), text.replacen(from, to, 1)).unwrap();
    };
    alter(&damaged.id, "\"blocks\":", "\"blocks\": ");
    alter(&newer.id, "{\"version\":1,", "{\"version\":2,");
    fs::write(file("0-odd"), "not an article\n").unwrap();
    fs::write(folder.0.join("walkthroughs/.DS_Store"), "x").unwrap();
    let listed = shelf.list(repository);
    assert_eq!(listed.saved.iter().map(|saved| saved.id.clone()).collect::<Vec<_>>(), [damaged.id.clone(), earlier.id.clone()]);
    assert_eq!(listed.unread, [newer.id.clone()]);
    assert_eq!(shelf.read(&damaged.id).err().as_deref(), Some("Its file is damaged."));
    assert_eq!(shelf.read(&newer.id).err().as_deref(), Some("Another version of FastKraken saved it."));
    assert_eq!(shelf.find(repository, &scope, None).map(|told| told.kept), Some(Keeping::Here(earlier.id)));
    assert!(file(&damaged.id).exists() && file(&newer.id).exists());
}

#[test]
fn a_folder_that_cannot_be_written_says_why() {
    let (desk, folder) = (Desk::new(), Folder::new());
    fs::write(folder.0.join("walkthroughs"), "in the way").unwrap();
    let shelf = Shelf::under(&folder.0);
    let told = desk.told(&desk.request(Format::Html));
    assert!(shelf.save(Path::new("/work/atlas/.git"), &branch(main()), &told, FIRST).is_err());
    assert!(shelf.list(Path::new("/work/atlas/.git")).saved.is_empty());
}

fn shape(value: &Value, within: &str, name: &str, found: &mut BTreeMap<String, BTreeSet<String>>) {
    let told = match value {
        Value::Object(fields) if name == "painted" => return fields.values().for_each(|held| shape(held, within, name, found)),
        Value::Object(fields) => {
            let inside = if name.is_empty() { within } else { name };
            return fields.iter().for_each(|(name, held)| shape(held, inside, name, found));
        }
        Value::Array(items) => return items.iter().for_each(|held| shape(held, within, name, found)),
        Value::Null => return,
        Value::Bool(_) => "bool",
        Value::Number(_) => "number",
        Value::String(_) => "text",
    };
    found.entry(within.to_owned()).or_default().insert(format!("{name} {told}"));
}

#[test]
fn files_saved_before_can_be_read_until_their_version_changes() {
    let (desk, folder) = (Desk::new(), Folder::new());
    let shelf = Shelf::under(&folder.0);
    let mut found = BTreeMap::new();
    for format in Format::ALL {
        let saved = shelf.save(Path::new("/work/atlas/.git"), &branch(main()), &desk.told(&desk.request(format)), FIRST).unwrap();
        let text = fs::read_to_string(folder.0.join("walkthroughs").join(format!("{}.jsonl", saved.id))).unwrap();
        let parts: Vec<Value> = text.lines().map(|line| serde_json::from_str(line).unwrap()).collect();
        assert_eq!((parts.len(), &parts[0]["version"]), (2, &Value::from(1)));
        shape(&parts[0], "head", "", &mut found);
        shape(&parts[1], "body", "", &mut found);
    }
    let found: Vec<String> = found.into_iter().map(|(within, held)| format!("{within}: {}", held.into_iter().collect::<Vec<_>>().join(", "))).collect();
    assert_eq!(found, SHAPE, "Raise VERSION if files saved before can no longer be read");
}

#[test]
fn the_question_before_leaving_names_what_would_be_lost() {
    let told = |leaving, writing: &[&str]| {
        let spec = describe(&Ask::new(leaving, writing.iter().map(|covers| (*covers).to_owned()).collect()));
        (spec.title, spec.confirm.to_string(), spec.lines, spec.danger)
    };
    let (title, confirm, lines, danger) = told(Leaving::Quit, &["main ← feature/contours"]);
    assert_eq!((title.as_str(), confirm.as_str(), danger), ("Quit while a walkthrough is being written?", "Quit anyway", true));
    assert_eq!(lines, ["It is about main ← feature/contours.", "Quitting stops it, and it cannot be continued later. What has been sent may still count toward your usage."]);
    let (title, confirm, lines, _) = told(Leaving::Tab, &["one", "two"]);
    assert_eq!((title.as_str(), confirm.as_str()), ("Close this tab while 2 walkthroughs are being written?", "Close anyway"));
    assert_eq!((&lines[..2], lines[2].starts_with("Closing the tab stops them, and they cannot")), (&["one".to_owned(), "two".to_owned()][..], true));
}
