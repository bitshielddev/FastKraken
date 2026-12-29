use super::{
    atlas::{self, Atlas, Edit, Remote},
    brief::Format,
    courier::{Account, Answered, Courier, Flight, Help, Means, Order, Rehearsal, Told, Way},
    crew::{Ended, Pass, Role, Talk, Tools, Usage},
    errand::{Errand, Review, plan},
    limits::{LIMITS, Limits},
    material::{Key, Material},
    request::{Identity, Outgoing},
    story,
    walkthrough::Walkthrough,
    *,
};
use crate::repository::tests::{opened, private_command};
use serde_json::json;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Mutex},
};

struct Desk {
    _dir: tempfile::TempDir,
    atlas: Atlas,
    local: Local,
}

impl Desk {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let atlas = Atlas::build(dir.path(), Remote::Absent, private_command).unwrap();
        let local = Local::of(&opened(&atlas.root).unwrap());
        Self { _dir: dir, atlas, local }
    }

    fn feature(&self) -> Errand {
        self.errand(&Scope::Branch { branch: atlas::FEATURE.into(), base: Base::Ref("refs/heads/main".into()) })
    }

    fn errand(&self, scope: &Scope) -> Errand {
        let limits = LIMITS.lifted();
        let resolved = self.local.resolve(scope, None).unwrap();
        let material = Material::read(&self.local, scope, &resolved, &limits).unwrap();
        let included: BTreeSet<Key> = material.parts.iter().filter(|part| part.findings.is_empty()).map(|part| part.key.clone()).collect();
        let account = Account { way: Way::Agents, ..Rehearsal::pretend(Means::Plan) };
        let identity = Identity::of(scope, &resolved, &account, Format::Html, &included, &material);
        Errand { identity, material: Arc::new(material), included, limits }
    }

    fn run(&self, errand: &Errand, troupe: &Troupe, flight: &Flight) -> Result<Walkthrough, Told> {
        errand.run(self.local.clone(), troupe, flight)
    }

    fn story(&self, errand: &Errand) -> String {
        let scope = Scope::Branch { branch: atlas::FEATURE.into(), base: Base::Ref("refs/heads/main".into()) };
        let resolved = self.local.resolve(&scope, None).unwrap();
        let account = Rehearsal::pretend(Means::Plan);
        story::atlas(&Outgoing::new(&errand.material, &errand.included, Format::Html, &LIMITS).addressed(&scope, &resolved, &account, &errand.material, &LIMITS))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Part {
    Reader,
    Writer,
    Reviewer,
}

struct Cue<'a> {
    part: Part,
    turn: usize,
    prompt: &'a str,
    tools: &'a dyn Tools,
    flight: &'a Flight,
}

type Play = Arc<dyn Fn(&Cue) -> Ended + Send + Sync>;

struct Troupe {
    play: Play,
    asked: Arc<Mutex<Vec<(Part, String)>>>,
}

struct Actor {
    part: Part,
    turn: usize,
    role: Role,
    play: Play,
    asked: Arc<Mutex<Vec<(Part, String)>>>,
}

impl Troupe {
    fn new(play: impl Fn(&Cue) -> Ended + Send + Sync + 'static) -> Self {
        Self { play: Arc::new(play), asked: Arc::default() }
    }

    fn asked(&self, part: Part) -> Vec<String> {
        self.asked.lock().unwrap().iter().filter(|(asked, _)| *asked == part).map(|(_, prompt)| prompt.clone()).collect()
    }
}

impl Courier for Troupe {
    fn account(&self) -> Option<Account> {
        None
    }

    fn send(&self, _: Order, _: &Flight) -> Answered {
        panic!("agents take no single request")
    }

    fn engage(&self, role: Role, _: &Flight) -> Result<Box<dyn Talk>, Told> {
        let names: Vec<&str> = role.tools.offered().iter().map(|tool| tool.name).collect();
        let has = |name| names.contains(&name);
        let part = if has("hand_in_notes") { Part::Reader } else if has("submit_article") { Part::Writer } else { Part::Reviewer };
        Ok(Box::new(Actor { part, turn: 0, role, play: self.play.clone(), asked: self.asked.clone() }))
    }
}

impl Talk for Actor {
    fn ask(&mut self, prompt: &str, flight: &Flight) -> Ended {
        self.asked.lock().unwrap().push((self.part, prompt.to_owned()));
        flight.ledger().add(Usage { taken: 1_000, held: 500, wrote: 100 });
        let ended = (self.play)(&Cue { part: self.part, turn: self.turn, prompt, tools: &*self.role.tools, flight });
        self.turn += 1;
        ended
    }
}

impl Cue<'_> {
    fn call(&self, name: &str, given: serde_json::Value) -> Result<String, String> {
        self.tools.call(name, &given)
    }

    fn write(&self, article: &str) -> Ended {
        let told = self.call("check_article", json!({"article": article})).unwrap();
        let number = told.split("This is draft ").nth(1).and_then(|rest| rest.split(',').next()).unwrap_or_else(|| panic!("{told}")).parse::<usize>().unwrap();
        self.call("submit_article", json!({"draft": number})).unwrap();
        Ended::Settled
    }

    fn sources(&self) -> BTreeMap<usize, Option<String>> {
        let (mut parts, mut at) = (BTreeMap::new(), 0);
        for line in self.prompt.lines() {
            if let Some(number) = line.strip_prefix("PART ") {
                at = number.split(',').next().unwrap().parse().unwrap();
                parts.entry(at).or_insert(None);
            } else if let Some((id, rest)) = line.strip_prefix('[').and_then(|line| line.split_once("] "))
                && at > 0
                && let Some(first) = rest.split_once("line").and_then(|(_, rest)| rest.trim_start_matches('s').trim_start().split(|c: char| !c.is_ascii_digit()).next()).filter(|first| !first.is_empty())
            {
                parts.get_mut(&at).unwrap().get_or_insert_with(|| format!("{id}#L{first}"));
            }
        }
        parts
    }

    fn notes(&self, parts: impl IntoIterator<Item = String>) -> serde_json::Value {
        json!([{"idea": "The tide table is new.", "told": "Each sheet keeps its own.", "weight": 3, "sources": parts.into_iter().collect::<Vec<_>>()}])
    }
}

#[test]
fn a_change_that_fits_goes_to_one_writer_whose_article_another_agent_checks() {
    let desk = Desk::new();
    let errand = desk.feature();
    assert_eq!(plan(&errand.material, &errand.included, None).readers, 0);
    let story = desk.story(&errand);
    let troupe = Troupe::new(move |cue| match (cue.part, cue.turn) {
        (Part::Writer, 0) => {
            let spoilt = story.replacen("<cite source=\"", "<cite source=\"wrong", 1);
            let told = cue.call("check_article", json!({"article": spoilt})).unwrap();
            assert!(told.starts_with("Draft 1 is not clean.") && told.contains("is not written like a reference"), "{told}");
            assert!(cue.call("submit_article", json!({"draft": 1})).unwrap_err().contains("There is none yet"));
            assert!(!cue.tools.settled());
            cue.write(&story)
        }
        (Part::Writer, _) => {
            assert!(cue.prompt.contains("your draft 2") && cue.prompt.contains("1. [thin] Which contours get a label?: It does not say who counts. (parts 2, 3)"), "{}", cue.prompt);
            let told = cue.call("change_draft", json!({"draft": 2, "changes": [{"old": "The count is the whole trick.", "new": "The program counts them, and that is the whole trick."}]})).unwrap();
            assert!(told.contains("This is draft 3, and it is clean") && told.contains("LABEL_EVERY"), "{told}");
            assert!(told.contains("  The message of commit 2 of 3, "), "{told}");
            assert!(cue.call("change_draft", json!({"draft": 2, "changes": [{"old": "nowhere in it", "new": ""}]})).unwrap_err().contains("is not in draft 2"));
            cue.call("submit_article", json!({"draft": 3})).unwrap();
            Ended::Settled
        }
        (Part::Reviewer, _) => {
            let finding = json!({"kind": "thin", "where": "Which contours get a label?", "problem": "It does not say who counts.", "parts": [2, 3]});
            cue.call("report_findings", json!({"findings": [finding]})).unwrap();
            Ended::Settled
        }
        (Part::Reader, _) => panic!("one agent reads all of it"),
    });
    let flight = Flight::new();
    let told = desk.run(&errand, &troupe, &flight).unwrap();
    assert!(told.prose.source.contains("The program counts them, and that is the whole trick."), "the mended draft is the one shown");
    let [first, _] = &troupe.asked(Part::Writer)[..] else { panic!("the writer is asked twice") };
    for part in errand.material.parts.iter() {
        assert!(first.contains(part.text.trim_end()), "{} is handed over whole", part.title);
    }
    let review = &troupe.asked(Part::Reviewer)[0];
    let shorts: Vec<String> = errand.identity.resolved().commits.iter().map(|oid| oid[..7].to_owned()).collect();
    assert!(review.contains("[The message of commit 2 of 3, ") && shorts.iter().all(|short| !review.contains(short)), "the agents hear no commit IDs");
    assert!(told.prose.source.contains(&format!("[The message of commit {}, ", shorts[1])), "the reader of the article does");
    assert!(review.contains("\nARTICLE\n") && review.contains(errand.material.parts[0].text.trim_end()));
    let record = told.record.as_ref().unwrap();
    let files = errand.material.file_count();
    assert_eq!((record.files, record.readers, &record.review, record.asked), ((files, files), 0, &Review::Mended(1), 3));
    assert_eq!(record.usage, Usage { taken: 3_000, held: 1_500, wrote: 300 });
    assert!(record.whole());
    assert_eq!(told.covered(), format!("Written by Rehearsal Large. 3 messages and {files} files read."));
    let lines: Vec<String> = record.told().into_iter().flat_map(|(_, lines)| lines).collect();
    assert_eq!(lines[1], "A second agent checked the article against the code and raised 1 point. The writer then went over the article again.");
    assert!(lines[2].starts_with("3,300 tokens, 300 of them written, in 3 requests over ") && lines[2].ends_with(". Another 1,500 were read again from the service's cache."), "{}", lines[2]);
    let progress = flight.ledger().progress().unwrap();
    assert_eq!((progress.pass, progress.findings, progress.readers), (Pass::Mending, 1, 0));
}

fn big(desk: &Desk) -> Errand {
    let row = |file: usize, at: usize| format!("pub const TIDE_{file}_{at}: &str = \"sheet {file}, mark {at}, {}\";\n", (file * 7919 + at * 104_729) % 99_991);
    let text = |file: usize, rows: usize| (0..rows).map(|at| row(file, at)).collect::<String>();
    let mut edits: Vec<Edit> = (0..150).map(|file| Edit::write(format!("src/tides/sheet_{file:03}.rs"), text(file, 40))).collect();
    edits.push(Edit::write("src/tides/all.rs", text(900, 1_200)));
    edits.push(Edit::write("data/recorded.json", text(901, 1_200)));
    edits.push(Edit::write(".env", "REGION=north\n"));
    edits.push(Edit::write("art/chart.png", [0u8, 159, 146, 150].repeat(40)));
    let tip = desk.atlas.commit(65, &[&desk.atlas.guide], &edits, "Keep a tide table for every sheet").unwrap();
    desk.errand(&Scope::Commit(tip))
}

fn article(source: &str) -> String {
    format!("<article><h1>Tides</h1><p>Every sheet now has a tide table.<cite source=\"{source}\"></cite></p><section><h2>Where it is kept</h2><p>In a file of its own.<cite source=\"{source}\"></cite></p></section></article>")
}

fn first_source(errand: &Errand) -> String {
    let part = errand.material.parts.iter().find(|part| part.title.contains("sheet_000")).unwrap();
    format!("{}#L1", part.ids[0])
}

#[test]
fn a_change_too_large_for_one_agent_is_shared_out_and_every_part_is_accounted_for() {
    let desk = Desk::new();
    let errand = big(&desk);
    let readers = plan(&errand.material, &errand.included, None).readers;
    assert!(readers >= 2, "{readers}");
    assert!(Limits { files: 10, ..LIMITS }.lifted().files > errand.material.file_count());
    let source = first_source(&errand);
    let troupe = Troupe::new(move |cue| match cue.part {
        Part::Reader => {
            let parts = cue.sources();
            let cited: Vec<String> = parts.values().flatten().cloned().collect();
            let missing = cue.call("hand_in_notes", json!({"ideas": cue.notes(cited.iter().skip(1).cloned()), "passed_over": []})).unwrap_err();
            assert!(missing.contains("Your share also holds part"), "{missing}");
            assert!(!cue.tools.settled());
            let long: Vec<(usize, usize)> = cue.prompt.lines().filter_map(|line| line.strip_prefix("PART ")?.split_once(", page 1 of ")).map(|(part, of)| (part.parse().unwrap(), of.parse().unwrap())).collect();
            let all = json!({"ideas": cue.notes(cited), "passed_over": []});
            if !long.is_empty() {
                let unopened = cue.call("hand_in_notes", all.clone()).unwrap_err();
                assert!(unopened.contains("has pages you have not opened: 4"), "{unopened}");
            }
            let passed: Vec<usize> = long.iter().filter(|(part, _)| cue.prompt.split(&format!("PART {part}, page 1")).nth(1).unwrap().lines().nth(1).unwrap().contains("recorded.json")).map(|(part, _)| *part).collect();
            for (part, of) in long.iter().filter(|(part, _)| !passed.contains(part)) {
                for page in 4..=*of {
                    assert!(cue.call("read_part", json!({"number": part, "page": page})).unwrap().starts_with(&format!("PART {part}, page {page} of {of}\n")));
                }
            }
            let over: Vec<_> = passed.iter().map(|part| json!({"parts": [part], "why": "Recorded marks, all alike"})).collect();
            assert_eq!(cue.call("hand_in_notes", json!({"ideas": all["ideas"], "passed_over": over})).unwrap(), "Taken. You are done.");
            Ended::Settled
        }
        Part::Writer => cue.write(&article(&source)),
        Part::Reviewer => {
            assert!(cue.call("report_findings", json!({"findings": []})).unwrap_err().starts_with("You have not opened a part yet"));
            assert!(!cue.tools.settled(), "a check that looked at nothing is none");
            cue.call("read_part", json!({"number": 2})).unwrap();
            cue.call("report_findings", json!({"findings": []})).unwrap();
            Ended::Settled
        }
    });
    let flight = Flight::new();
    let told = desk.run(&errand, &troupe, &flight).unwrap();
    let shares = troupe.asked(Part::Reader);
    assert_eq!(shares.len(), readers);
    for part in errand.material.parts.iter().filter(|part| errand.included.contains(&part.key)) {
        let start: String = part.text.lines().take(6).collect::<Vec<_>>().join("\n");
        assert_eq!(shares.iter().filter(|share| share.contains(&start)).count(), 1, "{} is in one share", part.title);
    }
    let given = &troupe.asked(Part::Writer)[0];
    assert!(given.contains("NOTES, the weightiest first") && given.contains("[weight 3] The tide table is new.") && given.contains("PASSED OVER"));
    assert!(given.contains("sheet_149.rs added +40 -0") && !given.contains("TIDE_149_3"), "the writer gets the list and the notes, and opens what it needs");
    assert!(shares.iter().chain([given]).all(|prompt| !prompt.contains("REGION=north")));
    let record = told.record.as_ref().unwrap();
    assert_eq!((record.readers, &record.review), (readers, &Review::Clean));
    assert_eq!(record.files, (152, 154));
    assert_eq!(record.messages, (1, 1));
    let unread: Vec<&str> = record.unread.iter().map(|(title, _)| title.as_str()).collect();
    assert_eq!(unread, [".env", "art/chart.png"]);
    let [(title, seen, of)] = &record.partly[..] else { panic!("{:?}", record.partly) };
    assert!(title == "data/recorded.json" && *seen == 3 && *of > 3);
    assert_eq!(told.covered(), "Written by Rehearsal Large. 1 message and 152 of 154 files read, and the end of the article names what was not.");
    let names: Vec<&str> = record.told().into_iter().map(|(name, _)| name).collect();
    assert_eq!(names, ["Read", "Not read", "Read in part", "Checked", "Used"]);
    let progress = flight.ledger().progress().unwrap();
    assert_eq!((progress.read, progress.files, progress.readers), (152, 152, readers));
}

#[test]
fn a_reader_that_fails_is_asked_once_more_and_then_its_share_is_named() {
    let desk = Desk::new();
    let errand = big(&desk);
    let (readers, source) = (plan(&errand.material, &errand.included, None).readers, first_source(&errand));
    let lost = Arc::new(Mutex::new(Vec::new()));
    let seen = lost.clone();
    let troupe = Troupe::new(move |cue| match cue.part {
        Part::Reader if cue.prompt.contains("You are reader 2 of") => {
            seen.lock().unwrap().push(cue.sources().len());
            Ended::Failed("The service said no.".to_owned().into())
        }
        Part::Reader => {
            let passed = json!([{"parts": cue.sources().keys().collect::<Vec<_>>(), "why": "Marks"}]);
            cue.call("hand_in_notes", json!({"ideas": [], "passed_over": passed})).unwrap();
            Ended::Settled
        }
        Part::Writer => cue.write(&article(&source)),
        Part::Reviewer => Ended::Failed("The service said no.".to_owned().into()),
    });
    let told = desk.run(&errand, &troupe, &Flight::new()).unwrap();
    let lost = lost.lock().unwrap().clone();
    assert_eq!(lost.len(), 2, "one more try, and no third");
    assert_eq!(troupe.asked(Part::Reader).len(), readers + 1);
    let record = told.record.as_ref().unwrap();
    assert_eq!(record.unread.iter().filter(|(_, why)| why == "The agent that had it did not finish").count(), lost[0]);
    assert_eq!(record.review, Review::Missed);
    assert!(record.told().iter().any(|(name, lines)| *name == "Not read" && lines.iter().any(|line| line.starts_with("The agent that had it did not finish: ") && line.matches("; ").count() + 1 == lost[0])));
    assert_eq!(record.checked(), "The check by a second agent did not finish, so only the sources were checked.");

    let none = Troupe::new(|_| Ended::Failed(Told::helped("The usage limit is reached.", Help::Usage)));
    let failed = desk.run(&errand, &none, &Flight::new()).err().unwrap();
    assert_eq!((failed.text.as_str(), failed.help), ("The usage limit is reached.", Some(Help::Usage)));
    assert_eq!(none.asked(Part::Reader).len(), readers, "a limit is not asked twice");
    assert!(none.asked(Part::Writer).is_empty());

    let given = &troupe.asked(Part::Writer)[0];
    assert!(given.contains("\nIN NO NOTE, because a reader did not finish, left them out or wrote too much."), "the writer hears of the lost share");
    let costly = Troupe::new(|cue| {
        cue.flight.ledger().add(Usage { taken: 500_000, held: 0, wrote: 0 });
        Ended::Spent
    });
    let failed = desk.run(&errand, &costly, &Flight::new()).err().unwrap();
    assert!(failed.text.starts_with("The run came to its cap of ") && failed.help.is_none(), "{failed:?}");
}

fn passing(cue: &Cue) -> serde_json::Value {
    json!({"ideas": [], "passed_over": [{"parts": cue.sources().keys().collect::<Vec<_>>(), "why": "Marks"}]})
}

fn roomed(errand: &Errand, room: usize) -> Errand {
    let scope = Scope::Commit(errand.identity.resolved().commits[0].clone());
    let account = Account { room: Some(room), ..errand.identity.account().clone() };
    Errand { identity: Identity::of(&scope, errand.identity.resolved(), &account, Format::Html, &errand.included, &errand.material), ..errand.clone() }
}

#[test]
fn a_model_with_little_room_gets_small_shares_a_short_list_and_a_long_file_in_pieces() {
    let desk = Desk::new();
    let errand = roomed(&big(&desk), 40_000);
    let readers = plan(&errand.material, &errand.included, Some(40_000)).readers;
    assert!(readers > plan(&errand.material, &errand.included, None).readers);
    let source = first_source(&errand);
    let troupe = Troupe::new(move |cue| match cue.part {
        Part::Reader => {
            cue.call("hand_in_notes", passing(cue)).unwrap();
            Ended::Settled
        }
        Part::Writer => cue.write(&article(&source)),
        Part::Reviewer => Ended::Quiet,
    });
    let flight = Flight::new();
    let told = desk.run(&errand, &troupe, &flight).unwrap();
    let shares = troupe.asked(Part::Reader);
    assert_eq!(shares.len(), readers);
    assert!(shares.iter().all(|share| super::limits::tokens(share) < 16_000 + 2_000), "{:?}", shares.iter().map(|share| super::limits::tokens(share)).collect::<Vec<_>>());
    let long = errand.material.parts.iter().find(|part| part.title == "src/tides/all.rs").unwrap();
    assert!(shares.iter().filter(|share| share.contains("file src/tides/all.rs, added")).count() > 1);
    for row in long.text.lines().filter(|line| line.starts_with('+')) {
        assert_eq!(shares.iter().filter(|share| share.contains(row)).count(), 1, "{row}");
    }
    assert!(!troupe.asked(Part::Writer)[0].contains("A folder stands for its files"), "the list fits as it is");
    let record = told.record.unwrap();
    assert_eq!((record.files, record.partly.len()), ((152, 154), 1), "a file read in pieces is read whole");
    let progress = flight.ledger().progress().unwrap();
    assert_eq!((progress.read, progress.files), (152, 152));

    let tight = Troupe::new({
        let play = troupe.play.clone();
        move |cue| play(cue)
    });
    desk.run(&roomed(&errand, 9_000), &tight, &Flight::new()).unwrap();
    let given = &tight.asked(Part::Writer)[0];
    assert!(given.contains("A folder stands for its files") && given.contains(" files in src/tides/ +7200 -0\n"), "{given}");

    let source = first_source(&errand);
    let wordy = Troupe::new(move |cue| match cue.part {
        Part::Reader => {
            let mut notes = cue.notes(cue.sources().into_values().flatten());
            notes[0]["told"] = json!("t".repeat(900));
            if cue.call("hand_in_notes", json!({"ideas": notes, "passed_over": []})).is_err() {
                cue.call("hand_in_notes", passing(cue)).unwrap();
            }
            Ended::Settled
        }
        Part::Writer => cue.write(&article(&source)),
        Part::Reviewer => Ended::Quiet,
    });
    desk.run(&roomed(&errand, 9_000), &wordy, &Flight::new()).unwrap();
    let given = &wordy.asked(Part::Writer)[0];
    assert!(wordy.asked(Part::Reader).len() * 300 > 9_000, "all the notes together are longer than the window");
    assert!(super::limits::tokens(given) < 9_000 * 3 / 4 && given.contains("[weight 3]") && given.contains("IN NO NOTE"), "{} tokens", super::limits::tokens(given));
}

#[test]
fn what_a_failed_attempt_opened_and_what_no_note_tells_does_not_count_as_read() {
    let desk = Desk::new();
    let errand = big(&desk);
    let source = first_source(&errand);
    let number = 1 + errand.material.parts.iter().filter(|part| errand.included.contains(&part.key)).position(|part| part.title == "data/recorded.json").unwrap();
    let silent = Arc::new(Mutex::new(Vec::new()));
    let kept = silent.clone();
    let tries = Mutex::new(0);
    let troupe = Troupe::new(move |cue| match cue.part {
        Part::Reader if cue.sources().contains_key(&number) => {
            let mut tries = tries.lock().unwrap();
            *tries += 1;
            if *tries == 1 {
                for page in 4..=5 {
                    cue.call("read_part", json!({"number": number, "page": page})).unwrap();
                }
                return Ended::Failed("The service said no.".to_owned().into());
            }
            let cited: Vec<String> = cue.sources().into_values().flatten().collect();
            let unopened = cue.call("hand_in_notes", json!({"ideas": cue.notes(cited), "passed_over": []})).unwrap_err();
            assert!(unopened.contains(&format!("Part {number} has pages you have not opened: 4")), "the attempt before has read them, and this one has not: {unopened}");
            cue.call("hand_in_notes", passing(cue)).unwrap();
            Ended::Settled
        }
        Part::Reader => {
            let parts: Vec<usize> = cue.sources().into_keys().collect();
            let (told, left) = parts.split_at(parts.len() / 2);
            let given = |parts: &[usize]| json!({"ideas": [], "passed_over": [{"parts": parts, "why": "Marks"}]});
            assert!(cue.call("hand_in_notes", given(&told[..told.len() / 2])).is_err());
            for _ in 0..4 {
                let refused = cue.call("hand_in_notes", given(told)).unwrap_err();
                assert!(refused.contains("Your share also holds parts ") && refused.contains(&format!(" to {}", left[left.len() - 1])), "{refused}");
            }
            assert_eq!(cue.call("hand_in_notes", given(told)).unwrap(), "Taken. You are done.", "it does not go on for ever");
            kept.lock().unwrap().extend_from_slice(left);
            Ended::Settled
        }
        Part::Writer => {
            cue.call("read_part", json!({"number": number, "page": 4})).unwrap();
            cue.write(&article(&source))
        }
        Part::Reviewer => Ended::Quiet,
    });
    let told = desk.run(&errand, &troupe, &Flight::new()).unwrap();
    let record = told.record.unwrap();
    let silent = silent.lock().unwrap().clone();
    assert!(!silent.is_empty());
    assert_eq!(record.unread.iter().filter(|(_, why)| why == "The agent that had it gave no account of it").count(), silent.len());
    assert_eq!(record.files.0, 152 - silent.len());
    assert_eq!(record.partly.iter().map(|(title, seen, _)| (title.as_str(), *seen)).collect::<Vec<_>>(), [("data/recorded.json", 4)], "what the writer opens counts too");
}

#[test]
fn what_the_cap_kept_from_being_read_and_checked_is_put_down_to_the_cap() {
    let desk = Desk::new();
    let errand = big(&desk);
    let source = first_source(&errand);
    let (first, late) = (Arc::new(Mutex::new(false)), Arc::new(Mutex::new(0)));
    let kept = late.clone();
    let troupe = Troupe::new(move |cue| match cue.part {
        Part::Reader if cue.prompt.contains("You are reader 1 of") => {
            cue.call("hand_in_notes", passing(cue)).unwrap();
            *first.lock().unwrap() = true;
            Ended::Settled
        }
        Part::Reader => {
            while !*first.lock().unwrap() {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            *kept.lock().unwrap() += cue.sources().len();
            cue.flight.ledger().add(Usage { taken: 9_000_000, held: 0, wrote: 0 });
            Ended::Spent
        }
        Part::Writer => {
            assert!(cue.prompt.contains("IN NO NOTE"));
            cue.write(&article(&source))
        }
        Part::Reviewer => panic!("nothing more is spent past the cap"),
    });
    let record = desk.run(&errand, &troupe, &Flight::new()).unwrap().record.unwrap();
    assert_eq!(record.unread.iter().filter(|(_, why)| why == "The run came to its cap before an agent had read it").count(), *late.lock().unwrap());
    assert!(record.unread.iter().all(|(_, why)| why != "The agent that had it did not finish"));
    assert_eq!(record.checked(), "The run came to its cap before a second agent had checked the article, so only the sources were checked.");
}

#[test]
fn a_line_of_a_message_that_names_someone_does_not_come_back_with_a_citation() {
    let desk = Desk::new();
    let message = "Add a quay\n\nIt is wide enough for two.\n\nCo-authored-by: Wren <wren@example.com>\n";
    let tip = desk.atlas.commit(65, &[&desk.atlas.guide], &[Edit::write("src/quay.rs", "pub const QUAY: u32 = 7;\n")], message).unwrap();
    let errand = desk.errand(&Scope::Commit(tip.clone()));
    let id = errand.material.parts.iter().find(|part| part.file.is_none()).unwrap().ids[0].clone();
    let troupe = Troupe::new(move |cue| {
        if cue.part == Part::Writer && cue.turn == 0 {
            let told = cue.call("check_article", json!({"article": article(&id)})).unwrap();
            assert!(told.contains("  The message of commit 1 of 1\n") && told.contains("It is wide enough for two.") && !told.contains("Wren"), "{told}");
            return cue.write(&article(&id));
        }
        Ended::Quiet
    });
    let told = desk.run(&errand, &troupe, &Flight::new()).unwrap();
    assert!(troupe.asked(Part::Reviewer)[0].contains("[The message of commit 1 of 1]") && !troupe.asked(Part::Reviewer)[0].contains(&tip[..7]));
    assert!(told.prose.source.contains(&format!("[The message of commit {}]", &tip[..7])));
}

#[test]
fn a_change_inside_a_private_key_is_marked_though_neither_end_is_shown() {
    let desk = Desk::new();
    let rows = |changed: usize| (0..26).map(|at| format!("{}{}\n", if at == changed { "Zz8k" } else { "Qm9h" }, "aB3d".repeat(15))).collect::<String>();
    let key = |changed: usize| format!("KEY = \"\"\"-----BEGIN {0} KEY-----\n{1}-----END {0} KEY-----\"\"\"\nberth = 1\n", "PRIVATE", rows(changed));
    let plain = |changed: usize| format!("PICTURE = \"\"\"\n{}\"\"\"\n", rows(changed));
    let edits = |changed: usize| [Edit::write("src/conf.py", key(changed)), Edit::write("src/picture.py", plain(changed))];
    let first = desk.atlas.commit(65, &[&desk.atlas.guide], &edits(99), "Add a key").unwrap();
    let second = desk.atlas.commit(66, &[&first], &edits(12), "Mend the key").unwrap();
    let errand = desk.errand(&Scope::Commit(second));
    let part = |title: &str| errand.material.parts.iter().find(|part| part.title == title).unwrap();
    let marked = part("src/conf.py");
    assert!(!marked.text.contains("PRIVATE") && marked.findings.len() == 8 && marked.findings.iter().all(|found| found.what == "a private key"), "{:?}", marked.findings);
    assert!(!errand.included.contains(&marked.key));
    assert!(part("src/picture.py").findings.is_empty(), "text that only looks encoded is not marked");
}

#[test]
fn a_file_held_back_stays_closed_under_the_name_it_had_before() {
    let desk = Desk::new();
    let key = ["AK", "IAQ2W3E4R5T6Y7U8I9"].concat();
    let rows = |last: &str| format!("{}{last}\n", (0..30).map(|at| format!("berth {at} = north quay\n")).collect::<String>());
    let many = |count: usize| "let lantern = 1;\n".repeat(count);
    let edits = [Edit::write("deploy/harbour.conf", rows("DB_PASS=hunter2")), Edit::write("src/lamp.rs", many(30)), Edit::write("src/dock.rs", many(2)), Edit::write("src/wide.rs", format!("let wide = \"{}\"; beacon();\n", "w ".repeat(500)))];
    let first = desk.atlas.commit(65, &[&desk.atlas.guide], &edits, "Describe the harbour").unwrap();
    let edits = [Edit::remove("deploy/harbour.conf"), Edit::write("deploy/quay.conf", rows(&format!("DB_PASS=hunter2\nkey = \"{key}\""))), Edit::write("src/dock.rs", many(3))];
    let second = desk.atlas.commit(66, &[&first], &edits, "Rename the harbour").unwrap();
    let errand = desk.errand(&Scope::Commit(second));
    let held = errand.material.parts.iter().find(|part| part.title == "deploy/quay.conf").unwrap();
    assert!(held.file.as_ref().unwrap().from.is_some() && !errand.included.contains(&held.key), "the fixture holds a renamed file with a key");
    let source = format!("{}#L1", errand.material.parts.iter().find(|part| part.title == "src/dock.rs").unwrap().ids[0]);
    let troupe = Troupe::new(move |cue| {
        if cue.part == Part::Writer && cue.turn == 0 {
            for (path, side) in [("deploy/harbour.conf", "before"), ("deploy/quay.conf", "after")] {
                assert_eq!(cue.call("read_file", json!({"path": path, "side": side})).unwrap_err(), format!("{path} may hold credentials, so it is not shown."));
                assert!(cue.call("search", json!({"text": "DB_PASS", "side": side})).unwrap().starts_with("Nothing that can be shown holds that text"));
            }
            let lamps = cue.call("search", json!({"text": "lantern"})).unwrap();
            assert_eq!(lamps.matches("src/lamp.rs:").count(), 20);
            assert!(lamps.ends_with("(Only the first 20 lines of a file are looked up, so there can be more in src/lamp.rs.)\n"), "{lamps}");
            let wide = cue.call("search", json!({"text": "beacon"})).unwrap();
            assert!(wide.starts_with("src/wide.rs:1: … w ") && wide.ends_with("; beacon();\n"), "{wide}");
            assert!(cue.call("read_file", json!({"path": "src/wide.rs"})).unwrap().contains(" (and "), "a cut line says so");
            assert!(cue.call("search", json!({"text": "lantern", "path": "../elsewhere"})).unwrap_err().starts_with("There is no file or folder ../elsewhere after these changes."));
            assert_eq!(cue.call("search", json!({"text": "DB", "path": "deploy/quay.conf"})).unwrap_err(), "deploy/quay.conf may hold credentials, so it is not searched.");
            assert!(cue.call("search", json!({"text": "lantern", "path": "src/"})).unwrap().contains("src/dock.rs:3:"));
            return cue.write(&article(&source));
        }
        Ended::Quiet
    });
    desk.run(&errand, &troupe, &Flight::new()).unwrap();
}

#[test]
fn a_writer_that_stops_early_is_reminded_and_its_last_clean_draft_counts() {
    let desk = Desk::new();
    let errand = desk.feature();
    let story = desk.story(&errand);
    let draft = story.clone();
    let quiet = Troupe::new(move |cue| {
        if cue.part == Part::Writer && cue.turn == 0 {
            cue.call("check_article", json!({"article": draft})).unwrap();
        }
        Ended::Quiet
    });
    let told = desk.run(&errand, &quiet, &Flight::new()).unwrap();
    assert!(quiet.asked(Part::Writer)[1].starts_with("You stopped without a call of submit_article that was taken."));
    assert_eq!(told.record.unwrap().review, Review::Missed);

    let silent = Troupe::new(|_| Ended::Quiet);
    let failed = desk.run(&errand, &silent, &Flight::new()).err().unwrap();
    assert!(failed.text.starts_with("The agents ended without handing in an article") && failed.help == Some(Help::Model));

    let costly = Troupe::new(|cue| {
        cue.flight.ledger().add(Usage { taken: 9_000_000, held: 0, wrote: 0 });
        Ended::Spent
    });
    let failed = desk.run(&errand, &costly, &Flight::new()).err().unwrap();
    assert!(failed.text.starts_with("The run came to its cap of 4") && failed.text.contains("tokens or 40 minutes before an article was ready"), "{}", failed.text);
    assert!(costly.asked(Part::Reviewer).is_empty());

    let dear = Troupe::new(move |cue| {
        cue.flight.ledger().add(Usage { taken: 9_000_000, held: 0, wrote: 0 });
        cue.write(&story)
    });
    let told = desk.run(&errand, &dear, &Flight::new()).unwrap();
    assert!(dear.asked(Part::Reviewer).is_empty(), "nothing more is spent past the cap");
    assert_eq!(told.record.unwrap().review, Review::Late);
}

#[test]
fn stopping_ends_the_run_without_an_article() {
    let desk = Desk::new();
    let errand = desk.feature();
    let story = desk.story(&errand);
    let flight = Flight::new();
    let leash = Mutex::new(Some(flight.held()));
    let troupe = Troupe::new(move |cue| {
        assert_eq!(cue.part, Part::Writer, "nobody else is asked");
        let ended = cue.write(&story);
        drop(leash.lock().unwrap().take());
        ended
    });
    assert!(desk.run(&errand, &troupe, &flight).is_err());
}

#[test]
fn the_tools_read_the_project_and_keep_what_is_held_back_closed() {
    let desk = Desk::new();
    let key = ["AK", "IAQ2W3E4R5T6Y7U8I9"].concat();
    let edits = [
        Edit::write("src/store.rs", format!("const KEY: &str = \"{key}\";\n")),
        Edit::write("src/plain.rs", "pub fn harbour() -> &'static str { \"north\" }\n"),
        Edit::write("data/plain.json", "{\"harbour\": 1}\n"),
        Edit::write("src/long.rs", "fn shouldAnswer404WhenTheBerthDoesNotExistInTheHarbourMaster() {}\n"),
        Edit::write(".env", "HARBOUR=north\nharbour\n"),
        Edit::write("src/pier.rs", format!("const PIER: &str = \"-----BEGIN {} KEY-----\n{}\n{}\n-----END {} KEY-----\";\nlet pier = 2;\n", "PRIVATE", "Qm9h".repeat(16), "dHM", "PRIVATE")),
    ];
    let first = desk.atlas.commit(65, &[&desk.atlas.guide], &edits, "Store the sheets").unwrap();
    let more = [Edit::write("src/plain.rs", "pub fn harbour() -> &'static str { \"south\" }\n"), Edit::write("src/other.rs", format!("let ok = 1;\nlet key = \"{key}\";\n"))];
    let second = desk.atlas.commit(66, &[&first], &more, "Move the harbour").unwrap();
    let errand = desk.errand(&Scope::Commit(second));
    assert!(!errand.included.contains(&errand.material.parts.iter().find(|part| part.title == "src/other.rs").unwrap().key));
    let source = {
        let part = errand.material.parts.iter().find(|part| part.title == "src/plain.rs").unwrap();
        format!("{}#L1", part.ids[0])
    };
    let secret = key.clone();
    let troupe = Troupe::new(move |cue| {
        if cue.part == Part::Writer && cue.turn == 0 {
            let read = |path: &str, side: &str| cue.call("read_file", json!({"path": path, "side": side}));
            assert!(read("src/plain.rs", "after").unwrap().contains("1 | pub fn harbour() -> &'static str { \"south\" }"));
            assert!(read("src/plain.rs", "before").unwrap().contains("\"north\""));
            for closed in [".env", "src/other.rs"] {
                assert_eq!(read(closed, "after").unwrap_err(), format!("{closed} may hold credentials, so it is not shown."));
            }
            assert!(read("src/other.rs", "before").is_err());
            let held = read("src/store.rs", "after").unwrap();
            assert!(held.contains("1 | (this line may hold a secret, so it is not shown)") && !held.contains(&secret), "{held}");
            let pier = read("src/pier.rs", "after").unwrap();
            assert_eq!((pier.matches("may hold a secret").count(), pier.contains("dHM"), pier.contains("5 | let pier = 2;")), (4, false, true), "{pier}");
            assert_eq!(read("src/none.rs", "after").unwrap_err(), "src/none.rs does not exist after these changes.");
            for outside in ["../secrets", "/etc/hosts", ":(top)src/plain.rs"] {
                assert!(read(outside, "after").is_err(), "{outside}");
            }
            let search = |text: &str, path: Option<&str>| cue.call("search", json!({"text": text, "path": path})).unwrap();
            assert_eq!(search("harbour", None).lines().collect::<Vec<_>>(), ["src/plain.rs:1: pub fn harbour() -> &'static str { \"south\" }   [part 2]"]);
            assert!(search("harbour", Some("data/plain.json")).starts_with("data/plain.json:1:"));
            assert!(search(&secret, None).starts_with("Nothing that can be shown holds that text"));
            assert!(search("Qm9h", None).starts_with("Nothing that can be shown holds that text"));
            assert!(search("shouldAnswer404When", None).starts_with("src/long.rs:1: fn shouldAnswer404When"), "a long name is not a key");
            assert!(cue.call("search", json!({"text": "two\nlines"})).is_err());
            assert_eq!(cue.call("read_part", json!({"number": 9})).unwrap_err(), "There is no part 9. Parts are numbered 1 to 2.");
            assert_eq!(cue.call("read_part", json!({"number": 1, "page": 2})).unwrap_err(), "Part 1 has 1 page.");
            assert_eq!(cue.call("write_file", json!({})).unwrap_err(), "There is no tool called write_file.");
            return cue.write(&article(&source));
        }
        Ended::Quiet
    });
    let told = desk.run(&errand, &troupe, &Flight::new()).unwrap();
    assert!(troupe.asked(Part::Writer).iter().all(|prompt| !prompt.contains(&key)));
    let record = told.record.unwrap();
    assert_eq!(record.unread, [("src/other.rs".to_owned(), "Held back, because it may hold a secret".to_owned())]);
}

#[test]
fn a_small_change_beside_a_long_recording_goes_to_the_writer_with_its_code() {
    let desk = Desk::new();
    let marks: String = (0..9_000).map(|at| format!("  {{\"mark\": {at}, \"height\": {}}},\n", (at * 104_729) % 99_991)).collect();
    let edits = [Edit::write("src/quay.rs", "pub const QUAY: u32 = 7;\n"), Edit::write("data/marks.json", format!("[\n{marks}  0\n]\n"))];
    let tip = desk.atlas.commit(65, &[&desk.atlas.guide], &edits, "Record the marks").unwrap();
    let errand = desk.errand(&Scope::Commit(tip));
    let quay = errand.material.parts.iter().find(|part| part.title == "src/quay.rs").unwrap();
    assert!(errand.material.parts.iter().map(|part| part.tokens).sum::<usize>() > 100_000);
    let plan = plan(&errand.material, &errand.included, None);
    assert_eq!((plan.readers, plan.glanced), (0, 1), "what must be read fits one agent");
    let source = format!("{}#L1", quay.ids[0]);
    let troupe = Troupe::new(move |cue| match (cue.part, cue.turn) {
        (Part::Writer, 0) => {
            assert!(cue.prompt.contains("QUAY: u32 = 7") && cue.prompt.contains(", page 3 of ") && !cue.prompt.contains(", page 4 of "));
            cue.write(&article(&source))
        }
        _ => Ended::Quiet,
    });
    let record = desk.run(&errand, &troupe, &Flight::new()).unwrap().record.unwrap();
    assert_eq!((record.readers, record.files, record.partly.len()), (0, (2, 2), 1));
    assert!(record.partly[0].0 == "data/marks.json" && record.partly[0].1 == 3 && record.partly[0].2 > 3);
}

#[test]
fn files_of_commits_picked_one_by_one_say_which_commit_changed_them() {
    let desk = Desk::new();
    let key = ["AK", "IAQ2W3E4R5T6Y7U8I9"].concat();
    let first = desk.atlas.commit(65, &[&desk.atlas.guide], &[Edit::write("src/quay.rs", "pub const QUAY: u32 = 7;\n"), Edit::write("deploy/a.conf", format!("berth = north\nkey = \"{key}\"\n"))], "Add a quay").unwrap();
    let second = desk.atlas.commit(66, &[&first], &[Edit::remove("deploy/a.conf"), Edit::write("deploy/b.conf", format!("berth = north\nkey = \"{key}\"\n"))], "Rename the berth").unwrap();
    let third = desk.atlas.commit(67, &[&second], &[Edit::write("src/quay.rs", "pub const QUAY: u32 = 8;\n")], "Move the quay").unwrap();
    let errand = desk.errand(&Scope::Commits([first, second, third].into()));
    assert!(errand.material.parts.iter().any(|part| part.title == "deploy/b.conf" && errand.included.contains(&part.key)), "a rename alone holds nothing to mark");
    let source = format!("{}#L1", errand.material.parts.iter().find(|part| part.title == "src/quay.rs").unwrap().ids[0]);
    let troupe = Troupe::new(move |cue| {
        if cue.part == Part::Writer && cue.turn == 0 {
            assert!(cue.prompt.contains("\nin commit 1 of 3\nfile src/quay.rs, added\n") && cue.prompt.contains("\nin commit 3 of 3\nfile src/quay.rs, modified\n"), "{}", cue.prompt);
            let told = cue.call("search", json!({"text": "QUAY"})).unwrap();
            assert!(told.starts_with("src/quay.rs:1: pub const QUAY: u32 = 8;   [parts "), "{told}");
            for (path, side) in [("deploy/b.conf", "after"), ("deploy/a.conf", "after")] {
                assert_eq!(cue.call("read_file", json!({"path": path, "side": side})).unwrap_err(), format!("{path} may hold credentials, so it is not shown."));
            }
            return cue.write(&article(&source));
        }
        Ended::Quiet
    });
    desk.run(&errand, &troupe, &Flight::new()).unwrap();
}

#[test]
fn notes_that_get_shorter_are_given_time_and_what_is_cut_from_them_is_named() {
    let desk = Desk::new();
    let errand = big(&desk);
    let source = first_source(&errand);
    let lost = Arc::new(Mutex::new(0));
    let (kept, tries) = (lost.clone(), Mutex::new(0));
    let troupe = Troupe::new(move |cue| match cue.part {
        Part::Reader if cue.prompt.contains("You are reader 1 of") => {
            let mut tries = tries.lock().unwrap();
            *tries += 1;
            let cited: Vec<String> = cue.sources().into_values().flatten().collect();
            let (light, heavy) = cited.split_at(3);
            let notes = |length: usize| json!({"ideas": [
                {"idea": "Light", "told": "l".repeat(length), "weight": 1, "sources": light},
                {"idea": "Heavy", "told": "h".repeat(length), "weight": 3, "sources": heavy},
            ], "passed_over": []});
            let first = json!({"ideas": [{"idea": "Heavy", "told": "h", "weight": 3, "sources": heavy}], "passed_over": []});
            assert!(cue.call("hand_in_notes", first).unwrap_err().contains("Your share also holds parts "));
            for length in [90_000, 70_000, 50_000, 40_000, 30_000, 20_000] {
                let refused = cue.call("hand_in_notes", notes(length)).unwrap_err();
                assert!(refused.contains("bytes long with their references"), "{refused}");
            }
            if *tries == 1 {
                return Ended::Failed("The service said no.".to_owned().into());
            }
            for _ in 0..3 {
                assert!(cue.call("hand_in_notes", notes(20_000)).is_err());
            }
            cue.call("hand_in_notes", notes(20_000)).unwrap();
            *kept.lock().unwrap() = light.len();
            Ended::Settled
        }
        Part::Reader => {
            cue.call("hand_in_notes", passing(cue)).unwrap();
            Ended::Settled
        }
        Part::Writer => {
            assert!(cue.prompt.contains("[weight 3] Heavy") && !cue.prompt.contains("[weight 1] Light") && cue.prompt.contains("IN NO NOTE"));
            cue.write(&article(&source))
        }
        Part::Reviewer => Ended::Quiet,
    });
    let record = desk.run(&errand, &troupe, &Flight::new()).unwrap().record.unwrap();
    assert_eq!(record.unread.iter().filter(|(_, why)| why == "The notes on it were too long to pass on").count(), *lost.lock().unwrap());
}
