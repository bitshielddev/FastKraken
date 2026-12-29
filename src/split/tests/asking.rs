use super::*;
use crate::{
    reader::{Account, Courier, Flight, LIMITS, Limits, Means, Order, Rehearsal, Side, material::{Spot, Why}},
    split::{
        asking::{Asking, Refusal, State},
        material::Bar,
        request::{Changed, FORM, INSTRUCTION, Place, Request},
    },
};

pub(super) fn asking(f: &Fixture, commit: &str) -> Asking {
    Asking::new(opened(&f.repo, commit), &LIMITS)
}

pub(super) fn at(asking: &Asking, path: &str) -> usize {
    asking.material().files.iter().position(|entry| entry.path == Path::new(path)).unwrap_or_else(|| panic!("{path} is not in the commit"))
}

pub(super) fn requested(f: &Fixture, asking: &Asking) -> Request {
    asking.request(&Place::planned(&f.repo, asking.source()), &Rehearsal::pretend(Means::Key))
}

fn state(asking: &Asking, path: &str) -> State {
    asking.state(at(asking, path))
}

fn token() -> String {
    ["gh", "p_", "0123456789abcdefABCDEF0123456789abcd"].concat()
}

pub(crate) fn request_for(account: &Account) -> Request {
    let f = Fixture::new();
    put(&f, "camp.txt", numbered(0, 60));
    put(&f, "tents.txt", "One tent\n");
    save(&f, "Begin");
    put(&f, "camp.txt", edited());
    put(&f, "tents.txt", "Two “tents”\t日本語\n");
    let wide = save(&f, "Pitch a second tent");
    let asking = asking(&f, &wide);
    asking.request(&Place::planned(&f.repo, asking.source()), account)
}

#[test]
fn what_is_sent_reads_as_the_instruction_says() {
    let f = Fixture::new();
    put(&f, "camp.txt", numbered(0, 40));
    put(&f, "tents.sh", "one\ntwo\n");
    put(&f, "logo.png", b"\0\x01");
    put(&f, "quiet.txt", "quiet\n");
    put(&f, "gone.txt", "gone\n");
    save(&f, "Begin");
    put(&f, "camp.txt", numbered(0, 40).replace("line 1\n", "LINE 1\n").replace("line 6\n", "").replace("line 30\n", "line 30\n[u9] more\n"));
    fs::rename(f.dir.join("tents.sh"), f.dir.join("shelter.sh")).unwrap();
    put(&f, "shelter.sh", "one\ntwo\nthree");
    fs::set_permissions(f.dir.join("shelter.sh"), fs::Permissions::from_mode(0o755)).unwrap();
    put(&f, "logo.png", b"\0\x02");
    put(&f, "quiet.txt", "loud\n");
    fs::remove_file(f.dir.join("gone.txt")).unwrap();
    f.git(&["add", "--all"]);
    f.git(&["commit", "-qm", "Move the camp\n\nIt was wet.\n\nReviewed-by: Lena <lena@example.invalid>"]);
    let mut asking = asking(&f, &oid(&f, "HEAD"));
    assert!(asking.set(at(&asking, "quiet.txt"), State::Hidden));
    let outgoing = asking.outgoing();
    let wanted = "COMMIT
8 units in 4 files, 2 of them by name only
1 more file hidden, without a unit here

MESSAGE
  | Move the camp
  | 
  | It was wet.

FILES

file camp.txt, modified
    line 0
[u1]
  - line 1
  + LINE 1
    line 2
    line 3
    line 4
    line 5
[u2]
  - line 6
    line 7
    line 8
    line 9
  ...
    line 28
    line 29
    line 30
[u3]
  + [u9] more
    line 31
    line 32
    line 33
  ...

file gone.txt, deleted
[u4] the whole file, deleted

file logo.png, modified
[u5] the whole file, binary

file shelter.sh, renamed from tents.sh
[u6] the file is renamed
[u7] the file mode changes from 100644 to 100755
    one
    two
[u8]
  + three
  \\ no newline at the end
";
    assert_eq!(outgoing.input, wanted);
    assert_eq!((outgoing.instruction.as_str(), outgoing.form), (INSTRUCTION, FORM));
    assert_eq!(outgoing.whole(), format!("{INSTRUCTION}\n{wanted}\n{FORM}\n"));
    let tally = asking.tally();
    assert_eq!(tally.bytes, INSTRUCTION.len() + FORM.len() + wanted.len());
    assert_eq!((tally.full, tally.named, tally.hidden, tally.units, asking.material().message.people), (2, 2, 1, 8, 1));
    asking.show_message(false);
    assert!(asking.outgoing().input.contains("\nMESSAGE\nnot shown\n\nFILES\n") && !asking.outgoing().input.contains("wet"));
}

#[test]
fn every_kind_of_file_starts_in_the_state_it_can_be_sent_in() {
    let (f, big) = awkward();
    let mut asking = asking(&f, &big);
    let shown: Vec<String> = asking.material().files.iter().enumerate().map(|(at, entry)| format!("{} {:?} {}", entry.path.display(), asking.state(at), asking.held_back(at).unwrap_or_default())).collect();
    for wanted in [
        "bin Named Binary file",
        "case.txt Full ",
        "clash/inside Full ",
        "crlf.txt Full ",
        "gone.txt Named Deleted, so there are no new lines to show",
        "latin.txt Full ",
        "long.rs Full ",
        "mod Named Submodule",
        "mode.sh Full ",
        "new-empty Named No lines changed",
        "renamed.txt Full ",
        "to-link Named Changed from a file to a symbolic link",
    ] {
        assert!(shown.iter().any(|shown| shown == wanted), "{wanted}: {shown:#?}");
    }
    for path in ["bin", "gone.txt", "mod", "new-empty", "to-link"] {
        let file = at(&asking, path);
        assert!(!asking.set(file, State::Full) && asking.set(file, State::Hidden) && asking.set(file, State::Named), "{path}");
    }
    let input = asking.outgoing().input;
    assert!(input.contains("file latin.txt, modified, \u{fffd} stands for bytes that are not UTF-8 text\n") && input.contains("  + th\u{fffd}\n"));
    assert!(input.contains("  - line 5\n  + LINE 5\n") && !input.contains('\u{240d}'), "line endings that are the same everywhere are not drawn");
    assert!(input.contains("file sp ace\u{2409}\"q\".txt, modified\n") || input.contains("file sp ace\t\"q\".txt, modified\n"), "{input}");
}

#[test]
fn large_files_kept_elsewhere_links_and_text_nobody_can_read_are_named_with_the_reason() {
    let f = Fixture::new();
    let pointer = |digit: &str| format!("version https://git-lfs.github.com/spec/v1\noid sha256:{}\nsize 12\n", digit.repeat(64));
    put(&f, "map.bin", pointer("1"));
    put(&f, "ends.txt", "a\nb\nc\n");
    symlink("one", f.dir.join("way")).unwrap();
    save(&f, "Begin");
    put(&f, "map.bin", pointer("2"));
    put(&f, "new.bin", pointer("3"));
    put(&f, "ends.txt", "a\r\nb\r\nc\r\n");
    put(&f, "odd.txt", [b"\x82\xa0\x82\xa2\x82\xa4 a\n".repeat(20), b"plain\n".to_vec()].concat());
    fs::remove_file(f.dir.join("way")).unwrap();
    symlink("two", f.dir.join("way")).unwrap();
    let asking = asking(&f, &save(&f, "Change"));
    let bar = |path: &str| asking.material().files[at(&asking, path)].bar.clone();
    assert_eq!((bar("map.bin"), bar("new.bin"), bar("way")), (Some(Bar::Kept(Why::Pointer)), Some(Bar::Kept(Why::Pointer)), Some(Bar::Kept(Why::Link))));
    assert!(matches!(bar("odd.txt"), Some(Bar::Kept(Why::Unread(_)))));
    let input = asking.outgoing().input;
    assert!(input.contains("  - a\n  - b\n  - c\n  + a\u{240d}\n"), "{input}");
    assert!(input.contains("] the whole file, kept in Git LFS\n") && input.contains("] the whole file, not readable as text\n") && input.contains("] the whole file, a symbolic link\n"));
}

#[test]
fn a_secret_in_a_name_a_changed_line_an_old_line_or_beside_a_change_keeps_the_text_back() {
    let f = Fixture::new();
    let secret = token();
    put(&f, "old.txt", format!("{secret}\n{}", numbered(0, 30)));
    put(&f, "near.txt", format!("one\n{secret}\ntwo\nthree\nfour\n"));
    put(&f, "far.txt", format!("{secret}\n{}", numbered(0, 30)));
    put(&f, "plain.txt", "plain\n");
    save(&f, "Begin");
    put(&f, "old.txt", numbered(0, 30));
    put(&f, "near.txt", format!("one\n{secret}\ntwo\nthree\nFOUR\n"));
    put(&f, "far.txt", format!("{secret}\n{}", numbered(0, 30).replace("line 20\n", "LINE 20\n")));
    put(&f, "plain.txt", "plainer\n");
    put(&f, "new.txt", format!("one\npass\u{200b}\n{}\u{200b}{}\n", &secret[..9], &secret[9..]));
    put(&f, ".env", "HARBOUR=quiet\n");
    f.git(&["add", "--all"]);
    f.git(&["commit", "-qm", &format!("Change\n\nThe key was {secret}.")]);
    let mut asking = asking(&f, &oid(&f, "HEAD"));
    let spot = |path: &str| asking.material().files[at(&asking, path)].findings.first().map(|found| found.spot);
    let line = |path: &str| match spot(path) {
        Some(Spot::Line(place)) => (place.side, place.line),
        other => panic!("{path}: {other:?}"),
    };
    assert_eq!((line("old.txt"), line("near.txt"), line("new.txt")), ((Side::Old, 1), (Side::New, 2), (Side::New, 3)));
    assert_eq!((spot(".env"), spot("far.txt"), spot("plain.txt")), (Some(Spot::Name), None, None), "a line that is not sent is no finding");
    assert_eq!(["old.txt", "near.txt", "new.txt", ".env", "far.txt", "plain.txt"].map(|path| state(&asking, path)), [State::Named, State::Named, State::Named, State::Named, State::Full, State::Full]);
    assert!(!asking.shows_message() && !asking.material().message.findings.is_empty());
    let whole = asking.outgoing().whole();
    assert!(!whole.contains(&secret) && !whole.contains("quiet") && !whole.contains(&secret[9..]), "{whole}");
    assert!(whole.contains("] the whole file, withheld\n") && whole.contains("file .env, new\n"));
    assert!(asking.set(at(&asking, "near.txt"), State::Full), "a person may send it all the same");
    assert!(asking.outgoing().input.contains(&secret));
}

#[test]
fn a_change_in_the_middle_of_a_private_key_keeps_the_text_back() {
    let f = Fixture::new();
    let rows = |changed: usize| (0..26).map(|at| format!("{}{}\n", if at == changed { "Zz8k" } else { "Qm9h" }, "aB3d".repeat(15))).collect::<String>();
    let key = |changed: usize| format!("KEY = 'here'\n-----BEGIN {0} KEY-----\n{1}-----END {0} KEY-----\nberth = 1\n", "PRIVATE", rows(changed));
    put(&f, "conf.py", key(99));
    put(&f, "picture.py", rows(99));
    save(&f, "Begin");
    put(&f, "conf.py", key(12));
    put(&f, "picture.py", rows(12));
    let asking = asking(&f, &save(&f, "Change"));
    let marked = &asking.material().files[at(&asking, "conf.py")].findings;
    assert!(marked.len() == 8 && marked.iter().all(|found| found.what == "a private key"), "{marked:?}");
    assert_eq!((state(&asking, "conf.py"), state(&asking, "picture.py")), (State::Named, State::Full));
}

#[test]
fn a_file_whose_name_is_a_secret_starts_hidden_and_one_with_a_telling_name_by_name_only() {
    let f = Fixture::new();
    put(&f, format!("dump/{}/old.txt", token()).as_str(), numbered(0, 30));
    save(&f, "Begin");
    f.git(&["mv", &format!("dump/{}/old.txt", token()), "moved.txt"]);
    put(&f, &format!("dump/{}/new.txt", token()), "new\n");
    put(&f, ".env", "HARBOUR=quiet\n");
    put(&f, "plain.txt", "plain\n");
    let mut asking = asking(&f, &save(&f, "Change"));
    let new = at(&asking, &format!("dump/{}/new.txt", token()));
    assert_eq!((asking.state(new), state(&asking, "moved.txt"), state(&asking, ".env"), state(&asking, "plain.txt")), (State::Hidden, State::Hidden, State::Named, State::Full));
    assert!(!asking.outgoing().whole().contains(&token()));
    assert!(asking.set(new, State::Named), "a person may send the name all the same");
    assert!(asking.outgoing().input.contains(&token()));
}

#[test]
fn a_form_that_will_not_be_sent_is_not_in_what_is_shown_counted_or_approved() {
    let (f, commits) = camp();
    let mut asking = asking(&f, &commits[1]);
    let (with, place) = (asking.tally(), Place::planned(&f.repo, asking.source()));
    let approved = requested(&f, &asking);
    assert!(asking.leave_form_out(true) && !asking.leave_form_out(true));
    let without = requested(&f, &asking);
    let outgoing = asking.outgoing();
    assert_eq!((outgoing.form, outgoing.whole()), ("", format!("{INSTRUCTION}\n{}\n", outgoing.input)));
    assert_eq!(with.bytes - asking.tally().bytes, FORM.len());
    assert_eq!(approved.identity.changed(&without.identity), Some(Changed::Text));
    assert_eq!((without.letter().shape, approved.letter().shape == without.letter().shape), (crate::reader::Shape::Described, false));
    let mut again = self::asking(&f, &commits[1]);
    again.resume(&asking);
    assert_eq!(again.identity(&place, without.identity.account(), &again.outgoing()), without.identity);
}

#[test]
fn the_largest_files_go_by_name_only_until_the_rest_fits() {
    let f = Fixture::new();
    put(&f, "seed", "seed\n");
    save(&f, "Begin");
    let sized = |lines: usize| (0..lines).map(|line| format!("a line of text, number {line}\n")).collect::<String>();
    for (path, lines) in [("a.txt", 40), ("b.txt", 400), ("c.txt", 200), ("d.txt", 300), ("huge.txt", 2_000)] {
        put(&f, path, sized(lines));
    }
    let wide = save(&f, "Change");
    let source = opened(&f.repo, &wide);
    let limits = Limits { request: 24_000, ..LIMITS };
    let mut asking = Asking::new(source.clone(), &limits);
    let account = Rehearsal::pretend(Means::Key);
    let states = |asking: &Asking| ["a.txt", "b.txt", "c.txt", "d.txt", "huge.txt"].map(|path| state(asking, path));
    assert_eq!(states(&asking), [State::Full, State::Named, State::Full, State::Full, State::Named]);
    assert_eq!(asking.trimmed().iter().copied().collect::<Vec<_>>(), [at(&asking, "b.txt")], "one that can never fit is not a matter of room");
    assert_eq!(asking.held_back(at(&asking, "huge.txt")).unwrap(), "Too long for a whole request");
    assert_eq!(asking.held_back(at(&asking, "b.txt")).unwrap(), "Too long beside all the other files");
    assert_eq!(asking.refusal(&asking.tally(), Some(&account)), None);
    assert!(asking.set(at(&asking, "b.txt"), State::Full));
    let refusal = asking.refusal(&asking.tally(), Some(&account)).unwrap();
    assert!(matches!(&refusal, Refusal::Large { largest, .. } if largest[0].0 == "b.txt"), "{refusal:?}");
    assert!(refusal.text(&limits).contains("a request holds 24.0 KB at most. Send more files by name only, or hide some. The largest: b.txt ("), "{}", refusal.text(&limits));
    assert!(asking.set(at(&asking, "d.txt"), State::Named), "one is traded for another");
    assert_eq!(asking.refusal(&asking.tally(), Some(&account)), None);
    assert!(asking.trimmed().is_empty());

    let exact = asking.tally();
    let fit = |request: usize, input: usize| {
        let limits = Limits { request, input, ..LIMITS };
        let mut again = Asking::new(source.clone(), &limits);
        again.resume(&asking);
        again.refusal(&again.tally(), Some(&account)).is_none()
    };
    assert!(fit(exact.bytes, exact.tokens) && !fit(exact.bytes - 1, exact.tokens) && !fit(exact.bytes, exact.tokens - 1));

    let none = Asking::new(source, &Limits { request: 100, ..LIMITS });
    let refusal = none.refusal(&none.tally(), Some(&account)).unwrap();
    assert!(refusal.text(&Limits { request: 100, ..LIMITS }).contains("so hide some of them"), "{refusal:?}");
}

#[test]
fn generated_files_go_by_name_only_before_any_that_someone_wrote() {
    let f = Fixture::new();
    put(&f, "seed", "seed\n");
    save(&f, "Begin");
    let sized = |lines: usize| (0..lines).map(|line| format!("a line of text, number {line}\n")).collect::<String>();
    for file in 0..60 {
        put(&f, &format!("client/{file:02}.rs"), format!("// Code generated by a tool. DO NOT EDIT.\n{}", sized(10 + file % 5)));
    }
    put(&f, "Cargo.lock", sized(12));
    put(&f, "web/app.snap", sized(12));
    put(&f, "short.rs", sized(4));
    for (path, lines) in [("long.rs", 300), ("longer.rs", 400)] {
        put(&f, path, sized(lines));
    }
    let source = opened(&f.repo, &save(&f, "Change"));
    let named = |request: usize| {
        let asking = Asking::new(source.clone(), &Limits { request, ..LIMITS });
        assert!(asking.tally().bytes <= request);
        let left: Vec<String> = asking.trimmed().iter().map(|file| asking.material().files[*file].path.display().to_string()).collect();
        (asking, left)
    };
    let (asking, left) = named(36_000);
    assert!(left.iter().all(|path| path.starts_with("client/") || path == "Cargo.lock" || path == "web/app.snap"), "{left:?}");
    assert!(asking.outgoing().input.contains("the whole file, generated, not shown") && !asking.outgoing().input.contains("too long to show"));
    assert_eq!(asking.held_back(at(&asking, &left[0])).unwrap(), "Generated, so left out first to make room");
    let (asking, left) = named(24_000);
    assert_eq!((left.len(), left.iter().any(|path| path == "longer.rs"), left.iter().any(|path| path == "long.rs")), (63, true, false));
    assert_eq!(state(&asking, "long.rs"), State::Full);
}

#[test]
fn a_commit_too_large_even_by_name_only_can_hide_just_enough_files_to_fit() {
    let f = Fixture::new();
    put(&f, "seed", "seed\n");
    save(&f, "Begin");
    for file in 0..300 {
        put(&f, &format!("many/{file:03}/{}.txt", "deep".repeat(1 + file % 7)), format!("this is file {file}\n").repeat(9));
    }
    put(&f, "go.sum", "one\n".repeat(60));
    let limits = Limits { request: 24_000, ..LIMITS };
    let mut asking = Asking::new(opened(&f.repo, &save(&f, "Change")), &limits);
    let account = Rehearsal::pretend(Means::Key);
    let refusal = asking.refusal(&asking.tally(), Some(&account));
    assert!(matches!(&refusal, Some(Refusal::Large { largest, .. }) if largest.is_empty()), "{refusal:?}");
    assert!(asking.hide_to_fit());
    let tally = asking.tally();
    assert_eq!((asking.refusal(&tally, Some(&account)), state(&asking, "go.sum")), (None, State::Hidden));
    assert!(tally.hidden < 150 && tally.bytes > limits.request - 200, "{tally:?}");
    assert!(!asking.hide_to_fit() && asking.tally() == tally, "nothing more is hidden once it fits");
}

#[test]
fn thousands_of_files_are_no_reason_to_refuse() {
    let f = Fixture::new();
    put(&f, "seed", "seed\n");
    save(&f, "Begin");
    for file in 0..4_000 {
        put(&f, &format!("many/{file}.txt"), format!("this is file {file}\n").repeat(1 + file % 20));
    }
    let source = opened(&f.repo, &save(&f, "Change"));
    let began = std::time::Instant::now();
    let mut asking = Asking::new(source, &LIMITS);
    asking.set(7, State::Hidden);
    let tally = asking.tally();
    assert!(began.elapsed() < std::time::Duration::from_secs(5), "{:?}", began.elapsed());
    assert_eq!((tally.full + tally.named, tally.hidden, tally.units), (3_999, 1, 3_999));
    assert!(tally.bytes <= LIMITS.request && tally.bytes > LIMITS.request * 98 / 100 && !asking.trimmed().is_empty(), "{tally:?}");
    let shortest = asking.trimmed().iter().map(|file| asking.material().files[*file].bytes).min().unwrap();
    let longest = (0..4_000).filter(|file| asking.state(*file) == State::Full).map(|file| asking.material().files[file].bytes).max().unwrap();
    assert!(longest <= shortest, "the largest go first");
}

#[test]
fn hiding_a_file_hides_what_is_tied_to_it_and_leaves_no_gap() {
    let f = Fixture::new();
    let other = numbered(0, 30).replace("line", "row");
    put(&f, "ours-one", numbered(0, 30));
    put(&f, "ours-two", &other);
    put(&f, "plain.txt", "plain\n");
    save(&f, "Begin");
    fs::remove_file(f.dir.join("ours-one")).unwrap();
    fs::remove_file(f.dir.join("ours-two")).unwrap();
    put(&f, "ours-two/in", numbered(0, 30));
    put(&f, "ours-one/in", other.replace("row 11\n", "ROW 11\n"));
    put(&f, "plain.txt", "plainer\n");
    put(&f, "zeal.txt", "zeal\n");
    let mut asking = asking(&f, &save(&f, "Trade places"));
    let [one, two] = ["ours-one/in", "ours-two/in"].map(|path| at(&asking, path));
    assert_eq!(asking.tied(one), [one, two]);
    let input = asking.outgoing().input;
    assert!(input.contains("[u1] the file is renamed\n") && input.contains("] the whole file, no lines changed, goes with u1\n"), "{input}");
    assert!(asking.set(one, State::Hidden));
    assert_eq!((asking.state(two), asking.tally().hidden), (State::Hidden, 2));
    let whole = asking.outgoing().whole();
    assert!(!whole.contains("ours") && !whole.contains("ROW 11") && whole.contains("2 units in 2 files, 0 of them by name only\n2 more files hidden"), "{whole}");
    let request = requested(&f, &asking);
    assert_eq!(request.hidden, [one, two].map(|file| Id::File(file + 1)));
    assert_eq!(request.units(), [("u1".to_owned(), Path::new("plain.txt")), ("u2".to_owned(), Path::new("zeal.txt"))]);
    assert!(asking.set(one, State::Full));
    assert_eq!((asking.state(two), asking.state(one)), (State::Named, State::Full), "the other one is named, and its text waits to be asked for");
    assert!(asking.outgoing().input.contains("goes with u1"));
}

#[test]
fn nothing_of_a_hidden_file_and_no_text_of_a_named_one_is_in_what_leaves() {
    let f = Fixture::new();
    let body = |word: &str| (0..30).map(|line| format!("{word} number {line}\n")).collect::<String>();
    put(&f, "harbour-was.txt", body("sentinelone"));
    put(&f, "swap-left", body("sentineltwo"));
    put(&f, "swap-right", body("sentinelthree"));
    put(&f, "cellar/wine.txt", body("sentinelfour"));
    put(&f, "Lantern.txt", body("sentinelfive"));
    put(&f, "named.txt", body("sentinelsix"));
    put(&f, "open.txt", "open\n");
    save(&f, "Begin");
    fs::rename(f.dir.join("harbour-was.txt"), f.dir.join("harbour-is.txt")).unwrap();
    put(&f, "harbour-is.txt", body("sentinelone") + "sentinelseven\n");
    fs::remove_file(f.dir.join("swap-left")).unwrap();
    fs::remove_file(f.dir.join("swap-right")).unwrap();
    put(&f, "swap-left/in", body("sentinelthree"));
    put(&f, "swap-right/in", body("sentineltwo"));
    fs::remove_dir_all(f.dir.join("cellar")).unwrap();
    put(&f, "cellar", "sentineleight\n");
    f.git(&["rm", "-q", "--cached", "Lantern.txt"]);
    fs::remove_file(f.dir.join("Lantern.txt")).unwrap();
    put(&f, "lantern.txt", "sentinelnine\n".repeat(9));
    put(&f, "named.txt", body("sentinelsix").replace("number 9\n", "sentinelten\n"));
    put(&f, "open.txt", "opened\n");
    put(&f, "other.txt", "other\n");
    let mut asking = asking(&f, &save(&f, "Change"));
    for path in ["harbour-is.txt", "swap-left/in", "cellar", "lantern.txt"] {
        assert!(asking.set(at(&asking, path), State::Hidden), "{path}");
    }
    assert!(asking.set(at(&asking, "named.txt"), State::Named));
    let request = requested(&f, &asking);
    let whole = format!("{}\n{}\n{}", request.instruction, request.input, request.form).to_lowercase();
    for word in ["sentinel", "harbour", "swap", "cellar", "wine", "lantern"] {
        assert!(!whole.contains(word), "{word}: {whole}");
    }
    assert!(whole.contains("file named.txt, modified\n[u1] the whole file, not shown\n") && whole.contains("file open.txt"), "{whole}");
    assert!(whole.contains("more files hidden"));
}

#[test]
fn a_request_the_model_could_not_split_is_not_sent() {
    let f = Fixture::new();
    put(&f, "camp.txt", numbered(0, 40));
    save(&f, "Begin");
    put(&f, "camp.txt", numbered(0, 40).replace("line 3\n", "3\n").replace("line 30\n", "30\n"));
    let mut asking = asking(&f, &save(&f, "Change"));
    let account = Rehearsal::pretend(Means::Plan);
    assert_eq!(asking.refusal(&asking.tally(), None), Some(Refusal::Account));
    assert_eq!(asking.refusal(&asking.tally(), Some(&Account { model: None, ..account.clone() })), Some(Refusal::Model));
    assert_eq!(asking.refusal(&asking.tally(), Some(&account)), None);
    asking.set(0, State::Named);
    assert_eq!(asking.refusal(&asking.tally(), Some(&account)), Some(Refusal::Few));
}

#[test]
fn an_approval_covers_one_commit_one_branch_one_account_and_one_text() {
    let (f, commits) = camp();
    let wide = &commits[1];
    let mut asking = asking(&f, wide);
    let (key, plan) = (Rehearsal::pretend(Means::Key), Rehearsal::pretend(Means::Plan));
    let place = Place::now(&f.repo, asking.source()).unwrap();
    assert_eq!(place, Place::planned(&f.repo, asking.source()));
    let approved = asking.request(&place, &key).identity;
    let now = |asking: &Asking, place: &Place, account: &Account| asking.identity(place, account, &asking.outgoing());
    let changed = |now| approved.changed(&now);
    assert_eq!(changed(now(&asking, &place, &key)), None);
    assert_eq!(changed(now(&asking, &place, &plan)), Some(Changed::Account));
    assert_eq!(changed(now(&asking, &place, &Account { model: Rehearsal::models().pop(), ..key.clone() })), Some(Changed::Model));
    let mut outgoing = asking.outgoing();
    outgoing.input.push('.');
    assert_eq!(changed(asking.identity(&place, &key, &outgoing)), Some(Changed::Text));
    let outgoing = crate::split::asking::Outgoing { form: "{}", ..asking.outgoing() };
    assert_eq!(changed(asking.identity(&place, &key, &outgoing)), Some(Changed::Text));
    asking.show_message(false);
    assert_eq!(changed(now(&asking, &place, &key)), Some(Changed::Message));
    asking.set(0, State::Named);
    assert_eq!(changed(now(&asking, &place, &key)), Some(Changed::Files));
    f.git(&["commit", "-q", "--allow-empty", "-m", "Move on"]);
    let moved = Place::now(&f.repo, asking.source()).unwrap();
    assert_eq!(changed(now(&asking, &moved, &key)), Some(Changed::Branch));
    put(&f, "one", "1\n");
    put(&f, "two", "2\n");
    let other = self::asking(&f, &save(&f, "Another"));
    assert_eq!(changed(now(&other, &Place::planned(&f.repo, other.source()), &key)), Some(Changed::Commit));
    for changed in [Changed::Commit, Changed::Branch, Changed::Account, Changed::Model, Changed::Files, Changed::Message, Changed::Text] {
        assert!(changed.text().ends_with("changed"));
    }
}

#[test]
fn choices_are_kept_for_files_that_are_still_the_same() {
    let (f, big) = awkward();
    let mut before = asking(&f, &big);
    for (path, state) in [("crlf.txt", State::Named), ("bin", State::Hidden), ("case.txt", State::Hidden)] {
        assert!(before.set(at(&before, path), state));
    }
    before.show_message(false);
    let mut again = asking(&f, &big);
    again.resume(&before);
    assert_eq!(again.outgoing(), before.outgoing());
    assert_eq!((state(&again, "Case.txt"), again.shows_message()), (State::Hidden, false));
}

#[test]
fn a_rehearsal_plans_from_the_units_it_was_given() {
    let courier = Rehearsal::new(Some(Rehearsal::pretend(Means::Plan)));
    let request = request_for(&courier.account().unwrap());
    courier.plan(|request| request.units().iter().map(|(name, path)| format!("{name} {}\n", path.display())).collect());
    let answer = courier.send(Order::Split(&request), &Flight::new()).unwrap().unwrap();
    assert!(answer.starts_with("u1 camp.txt\n") && answer.ends_with(" tents.txt\n"), "{answer}");
    assert_eq!((courier.asked().len(), courier.sent().len(), courier.asked()[0].input == request.input), (1, 0, true));
}
