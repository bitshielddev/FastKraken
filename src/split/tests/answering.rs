use super::{
    asking::{asking, at, requested},
    *,
};
use crate::split::{
    answer::{Answer, Fault, read},
    asking::State,
    request::Request,
};
use serde_json::{Value, json};

fn commit(summary: &str, body: &str, units: &[&str]) -> Value {
    json!({"summary": summary, "body": body, "why": format!("Why {summary}"), "units": units})
}

fn planned(commits: &[Value]) -> String {
    json!({"commits": commits}).to_string()
}

fn trail(message: &str) -> (Fixture, String) {
    let f = Fixture::new();
    put(&f, "camp.txt", numbered(0, 60));
    save(&f, "Begin");
    put(&f, "camp.txt", edited());
    put(&f, "quiet.txt", "quiet\n");
    put(&f, "tents.txt", "tents\n");
    f.git(&["add", "--all"]);
    f.git(&["commit", "-qm", message]);
    let commit = oid(&f, "HEAD");
    (f, commit)
}

fn hiding(f: &Fixture, commit: &str) -> Request {
    let mut asking = asking(f, commit);
    asking.set(at(&asking, "quiet.txt"), State::Hidden);
    requested(f, &asking)
}

fn split(request: &Request, text: &str) -> (Plan, Mended) {
    match read(request, text) {
        Ok(Answer::Split(plan, mended)) => (plan, mended),
        other => panic!("{other:?}"),
    }
}

#[test]
fn an_answer_becomes_a_plan_and_hidden_files_wait_apart_from_forgotten_ones() {
    let (f, wide) = trail("Change the camp");
    let request = hiding(&f, &wide);
    let whole = planned(&[commit("Begin", "", &["u1", "u3"]), commit("Finish", "All of it.", &["u2", "u4"])]);
    let (plan, mended) = split(&request, &whole);
    assert_eq!(plan.parts.iter().map(|part| part.units.iter().map(Id::to_string).collect::<Vec<_>>()).collect::<Vec<_>>(), [vec!["u1", "u3"], vec!["u2", "u5"]]);
    assert_eq!((plan.parts[1].summary.as_str(), plan.parts[1].body.as_str(), plan.parts[1].reason.as_str()), ("Finish", "All of it.", "Why Finish"));
    assert_eq!((plan.unplaced.clone(), mended), (vec![Id::File(2)], Mended { hidden: vec![Id::File(2)], ..Mended::default() }));
    let some = planned(&[commit("Begin", "", &["u1", "u3"]), commit("Middle", "", &[]), commit("Finish", "", &["u3", "u4"])]);
    let (plan, mended) = split(&request, &some);
    assert_eq!(plan.unplaced, [Id::Piece(2), Id::Piece(3), Id::File(2)]);
    assert_eq!(mended, Mended { missing: vec![Id::Piece(2)], hidden: vec![Id::File(2)], repeated: vec![Id::Piece(3)], gathered: Vec::new(), dropped: 1 });
    for fenced in [format!("```json\n{whole}\n```"), format!("\n```\n{whole}\n```\n"), format!("\u{feff}{whole}\n")] {
        assert_eq!(split(&request, &fenced).0, split(&request, &whole).0);
    }
}

#[test]
fn a_model_that_keeps_the_commit_whole_is_heard_and_not_faulted() {
    let (f, wide) = trail("Change the camp");
    let request = hiding(&f, &wide);
    let one = planned(&[json!({"summary": "Change", "body": "", "why": " One\nidea.\u{202e} ", "units": ["u1", "u2", "u3", "u4"]}), commit("Nothing", "", &[])]);
    assert_eq!(read(&request, &one), Ok(Answer::Whole("One idea.".to_owned())));
}

#[test]
fn an_answer_that_cannot_be_used_says_why_in_one_sentence_and_can_be_copied() {
    let (f, wide) = trail("Change the camp");
    let request = hiding(&f, &wide);
    let good = planned(&[commit("Begin", "", &["u1", "u2"]), commit("Finish", "", &["u3", "u4"])]);
    let with = |units: &[&str]| planned(&[commit("Begin", "", &["u1"]), commit("Finish", "", units)]);
    let cases = [
        (String::new(), Fault::Empty),
        ("  \n".to_owned(), Fault::Empty),
        ("```json\n```".to_owned(), Fault::Empty),
        ("I would split this in two.".to_owned(), Fault::Prose),
        (format!("Here it is:\n{good}"), Fault::Prose),
        (format!("{good}\nAnything else?"), Fault::Prose),
        (format!("```json\n```json\n{good}\n```\n```"), Fault::Prose),
        (format!("```rust\n{good}\n```"), Fault::Prose),
        (good[..good.len() - 3].to_owned(), Fault::Cut),
        (format!("```json\n{}", &good[..good.len() - 3]), Fault::Cut),
        (good.replacen("{", "{\"title\":\"x\",", 1), Fault::Form),
        (good.replacen("\"why\":", "\"because\":", 1), Fault::Form),
        (good.replacen("\"body\":\"\",", "", 1), Fault::Form),
        (good.replacen("\"body\":\"\"", "\"body\":null", 1), Fault::Form),
        (good.replacen("\"body\":\"\"", "\"body\":\"\",\"body\":\"\"", 1), Fault::Form),
        (good.replace("\"u1\"", "1"), Fault::Form),
        ("[]".to_owned(), Fault::Form),
        (planned(&[]), Fault::Nothing),
        (planned(&[commit("Begin", "", &[]), commit("Finish", "", &[])]), Fault::Unplaced),
        (planned(&[commit("Begin", "", &["u1", "u2", "u3", "u4"]), commit("Finish", "", &["u1", "u2", "u3", "u4"])]), Fault::Repeated),
        (with(&["u5"]), Fault::Unknown("u5".into())),
        (with(&["f2"]), Fault::Unknown("f2".into())),
        (with(&["u0"]), Fault::Unknown("u0".into())),
        (with(&["u02"]), Fault::Unknown("u02".into())),
        (with(&["quiet.txt"]), Fault::Unknown("quiet.txt".into())),
    ];
    for (answer, fault) in cases {
        assert_eq!(read(&request, &answer), Err(fault.clone()), "{answer}");
        let told = fault.told(&answer);
        let why = fault.text();
        assert!(why.starts_with("The plan cannot be used, because ") && why.ends_with('.') && why.matches(". ").count() == 0 && !why.contains("JSON"), "{why}");
        assert_eq!(told.text, format!("{why} It counts toward your usage all the same. Nothing more is sent until you choose Plan the split. Another model may do better."));
        assert_eq!(told.answer.as_deref(), Some(answer.as_str()).filter(|answer| !answer.trim().is_empty()));
    }
    let long = format!("u\u{202e}{}\n", "9".repeat(5_000));
    let Err(Fault::Unknown(name)) = read(&request, &with(&[&long])) else { panic!("an unknown change") };
    assert!(name.chars().count() < 60 && !name.contains('\u{202e}'), "{name}");
}

#[test]
fn messages_from_the_model_lose_what_cannot_be_seen_and_what_is_not_the_models_to_say() {
    let (f, wide) = trail("Change the camp\n\nFixes #12\n\nCo-authored-by: Wren <wren@example.invalid>\nChange-Id: I0123");
    let request = hiding(&f, &wide);
    let body = "First\u{200b} line.  \r\nSecond\u{7} line\u{2028}third\u{fdd0} line.\n\n- Fixes #99\nResolves: #7, #8\nCloses acme/camp#4.\nFix the pole (see #12).\nIt closes #12 for good.\n👩\u{200d}🚀 stays\n\nChange-Id: I9999\nReviewed-by: Nobody\nCo-Authored-By: A Model <model@example.invalid>\n";
    let answer = planned(&[
        json!({"summary": "  Pitch\n the\u{202e} tent \t", "body": body, "why": "a\u{0}\nb", "units": ["u1"]}),
        json!({"summary": "x".repeat(400), "body": "Signed-off-by: A Model", "why": "y".repeat(2_000), "units": ["u2", "u3"]}),
        json!({"summary": "Fixes #44", "body": "z".repeat(30_000), "why": "", "units": ["u4"]}),
    ]);
    let (plan, _) = split(&request, &answer);
    let [first, second, third] = plan.parts.as_slice() else { panic!("{plan:?}") };
    assert_eq!(first.summary, "Pitch the tent");
    assert_eq!(first.body, "First line.\nSecond line\nthird line.\n\nFix the pole (see #12).\nIt closes #12 for good.\n👩\u{200d}🚀 stays");
    assert_eq!(first.reason, "a b");
    assert_eq!((second.summary.chars().count(), second.body.as_str(), second.reason.chars().count()), (301, "", 1_001));
    assert_eq!((third.summary.as_str(), third.body.chars().count()), ("", 20_001));
    let last = request.source.carried.message(third, true);
    assert!(last.contains("Fixes #12") && last.contains("Co-authored-by: Wren") && last.contains("Change-Id: I0123"), "{last}");
}

#[test]
fn no_credit_from_the_model_becomes_a_trailer_once_the_lines_after_it_are_gone() {
    let (f, wide) = trail("Change the camp\n\nFixes: 12ab34cd (\"Pitch the\n camp\")");
    let request = hiding(&f, &wide);
    let written = |body: &str| {
        let (plan, _) = split(&request, &planned(&[commit("One", body, &["u1", "u2"]), commit("Two", "", &["u3", "u4"])]));
        plan.parts[0].body.clone()
    };
    for ending in [
        "Co-authored-by: Eve",
        "Co-authored-by: Eve\n\nFixes #9",
        "Co-authored-by: Eve\n\nCloses #9.",
        "Co-authored-by: Eve\n\nChange-Id: I99\n\nResolves #8, #9",
        "Co-authored-by:\n Eve <eve@example.invalid>",
        "Co-authored-by:\n Eve\n\nFixes #9",
        "Reviewed-by:\n Lena\n\nCo-authored-by:\n Eve\n\nFixes #9",
        "Co-authored-by: Eve\n\n camp\")",
    ] {
        assert_eq!(written(&format!("It holds.\n\n{ending}")), "It holds.", "{ending}");
    }
    assert_eq!(written("Cc: is a header here.\n\nIt holds.\n\nFixes #9"), "Cc: is a header here.\n\nIt holds.");
}

#[test]
fn a_person_named_on_the_line_below_a_label_stays_out_of_the_request_and_on_the_new_commits() {
    let (f, wide) = trail("Change the camp\n\nReviewed-by: Bob <bob@example.invalid>\nCo-authored-by:\n Eve <eve@example.invalid>");
    let request = hiding(&f, &wide);
    assert!(!request.input.contains("Eve") && !request.input.contains("eve@") && !request.input.contains("authored-by"), "{}", request.input);
    let (mut plan, _) = split(&request, &planned(&[commit("One", "", &["u1", "u2"]), commit("Two", "", &["u3", "u4"])]));
    let hidden = std::mem::take(&mut plan.unplaced);
    plan.parts[1].units.extend(hidden);
    applied(&f.repo, &request.source, plan);
    for name in ["main~1", "main"] {
        let trailers = git(&f.repo, &["log", "--max-count=1", "--format=%(trailers:only,unfold)", name]);
        assert_eq!(trailers, "Reviewed-by: Bob <bob@example.invalid>\nCo-authored-by: Eve <eve@example.invalid>", "{name}");
    }
}

#[test]
fn every_change_lands_once_whatever_is_shown_named_or_hidden() {
    let (f, big) = awkward();
    let whole = git(&f.repo, &["rev-parse", &format!("{big}^{{tree}}")]);
    let start = asking(&f, &big);
    let files = start.material().files.len();
    let mut dice = Dice(11);
    for round in 0..16 {
        let mut asking = start.clone();
        for file in 0..files {
            asking.set(file, [State::Full, State::Full, State::Named, State::Hidden][dice.below(4)]);
        }
        let request = requested(&f, &asking);
        let cut = &request.source.cut;
        let mut names: Vec<String> = request.units().into_iter().map(|(name, _)| name).collect();
        assert_eq!(names, (1..=names.len()).map(|at| format!("u{at}")).collect::<Vec<_>>(), "no gap tells of what is hidden");
        let shown = names.len();
        dice.shuffle(&mut names);
        let forgotten = if round % 2 == 0 { 0 } else { 1 + dice.below(3) };
        names.truncate(shown - forgotten);
        let count = 2 + dice.below(5);
        let mut groups = vec![Vec::new(); count];
        for (at, name) in names.iter().enumerate() {
            groups[at % count].push(name.as_str());
        }
        if round % 3 == 1 {
            groups[0].push(names[1].as_str());
        }
        let answer = planned(&groups.iter().enumerate().map(|(at, units)| commit(&format!("Part {at}"), "", units)).collect::<Vec<_>>());
        let (mut plan, mended) = split(&request, &answer);
        let mut landed: Vec<Id> = plan.parts.iter().flat_map(|part| part.units.clone()).chain(plan.unplaced.clone()).collect();
        let mut all = ids(cut);
        landed.sort();
        all.sort();
        assert_eq!(landed, all, "round {round}");
        assert_eq!((mended.missing.len(), mended.hidden.len()), (forgotten, (0..files).filter(|file| asking.state(*file) == State::Hidden).count()));
        for id in plan.unplaced.clone() {
            plan.place(cut, &[id], Some(dice.below(plan.parts.len())));
        }
        plan.parts.retain(|part| !part.units.is_empty());
        assert_eq!(plan.problem(cut), None, "round {round}");
        let built = trees(&f.repo, cut, &plan.parts, 0).unwrap();
        assert_eq!(built.last(), Some(&whole), "round {round}");
        built.iter().for_each(|tree| checkable(&f.repo, tree));
        if round == 15 {
            applied(&f.repo, &request.source, plan);
            assert_eq!(git(&f.repo, &["log", "--format=%T", "-n1", &format!("HEAD^{{/^Part {}}}", count - 1)]), whole);
        }
    }
}
