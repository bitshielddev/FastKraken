use super::{
    session::{Session, neutral},
    *,
};
use crate::reader::{Ended, Tool, Tools, Usage};
use serde_json::json;
use std::{
    fs,
    sync::atomic::{AtomicBool, Ordering},
};

const PI: &str = r#"#!/bin/sh
here=$(dirname "$0")
if [ "$1" = --version ]; then cat "$here/version"; exit 0; fi
printf '%s\n' "$@" > "$here/args"
pwd > "$here/folder"
env > "$here/env"
cp .pi/mcp.json "$here/servers" 2>/dev/null
say() { printf '%s\n' "$1"; }
while IFS= read -r line; do
  printf '%s\n' "$line" >> "$here/heard"
  id=$(printf '%s' "$line" | sed -n 's/.*"id":"\([^"]*\)".*/\1/p')
  case "$line" in
    *get_state*) say "{\"type\":\"response\",\"id\":\"$id\",\"success\":true,\"data\":$(cat "$here/state")}" ;;
    *get_available_models*) say "{\"type\":\"response\",\"id\":\"$id\",\"success\":true,\"data\":{\"models\":$(cat "$here/models")}}" ;;
    *'"type":"prompt"'*) say "{\"type\":\"response\",\"id\":\"$id\",\"success\":true}"; . "$here/play" ;;
    *'"type":"abort"'*) say '{"type":"agent_settled","aborted":true}' ;;
  esac
done
"#;
const SPOKE: &str = r#"say '{"type":"message_end","message":{"role":"assistant","stopReason":"toolUse","usage":{"input":900,"cacheRead":4000,"cacheWrite":100,"output":50}}}'
"#;

struct Bench {
    dir: tempfile::TempDir,
}

struct Shelf(AtomicBool);

impl Tools for Shelf {
    fn offered(&self) -> Vec<Tool> {
        vec![Tool { name: "read_part", told: "Read a part.", takes: json!({"type": "object"}) }]
    }

    fn call(&self, _: &str, _: &Value) -> Result<String, String> {
        Ok("PART 1".to_owned())
    }

    fn settled(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }
}

impl Bench {
    fn new() -> Self {
        let bench = Self { dir: tempfile::tempdir().unwrap() };
        bench.put("pi", PI);
        fs::set_permissions(bench.dir.path().join("pi"), fs::Permissions::from_mode(0o755)).unwrap();
        bench.put("version", "1.5.2\n");
        bench.put("state", r#"{"model":{"provider":"openai","id":"gpt-6.1-sol"}}"#);
        bench.put("models", r#"[{"provider":"openai","id":"gpt-6.1-sol","name":"GPT-6.1 Sol","reasoning":true,"contextWindow":272000}]"#);
        bench.put("play", "");
        bench
    }

    fn put(&self, name: &str, text: &str) {
        fs::write(self.dir.path().join(name), text).unwrap();
    }

    fn read(&self, name: &str) -> String {
        fs::read_to_string(self.dir.path().join(name)).unwrap_or_default()
    }

    fn look(&self) -> Standing {
        look(&[PathBuf::from("/nowhere/at/all"), self.dir.path().to_owned()])
    }

    fn office(&self) -> Office {
        let office = Office::default();
        office.found(self.look());
        office
    }

    fn session(&self, settled: bool, flight: &Flight) -> Session {
        let program = found(&[self.dir.path().to_owned()]).unwrap();
        let role = Role { instruction: "Write it.".to_owned(), model: Model { slug: "openai/gpt-6.1-sol".into(), name: "GPT-6.1 Sol".into() }, tools: Arc::new(Shelf(AtomicBool::new(settled))) };
        Session::open(&program, Path::new("/opt/FastKraken"), role, flight).unwrap()
    }

    fn asked(&self, play: &str, settled: bool) -> (Ended, Usage) {
        self.put("play", play);
        let flight = Flight::new();
        let ended = self.session(settled, &flight).ask("Go on.", &flight);
        (ended, flight.ledger().usage())
    }
}

fn until(what: &str, done: impl Fn() -> bool) {
    let end = Instant::now() + Duration::from_secs(10);
    while !done() {
        assert!(Instant::now() < end, "{what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn pi_is_looked_for_and_what_is_missing_is_named() {
    let lacking = |standing| {
        let office = Office::default();
        *guard(&office.standing) = standing;
        assert!(office.account().is_none() && office.offer().models.is_empty());
        office.lacking()
    };
    assert_eq!(lacking(None), "Looking for Pi on this Mac…");
    assert_eq!(look(&[PathBuf::from("/nowhere/at/all")]), Standing::Absent);
    assert!(lacking(Some(Standing::Absent)).contains("Install it from pi.dev"));
    let bench = Bench::new();
    bench.put("version", "0.9.4\n");
    assert_eq!(bench.look(), Standing::Old("0.9.4".into()));
    assert_eq!(lacking(Some(bench.look())), "Pi 0.9.4 is too old for this. Run pi update in Terminal. It takes version 1.1 or newer.");
    bench.put("version", "hello\n");
    assert_eq!(bench.look(), Standing::Broken("Pi did not say which version it is.".into()));
    bench.put("version", "v2.0.1\n");
    bench.put("models", "[]");
    assert_eq!(bench.look(), Standing::Unsigned);
    assert!(lacking(Some(Standing::Unsigned)).ends_with("sign in with /login."));
    fs::set_permissions(bench.dir.path().join("pi"), fs::Permissions::from_mode(0o644)).unwrap();
    assert_eq!(bench.look(), Standing::Absent, "a file that cannot be run is not Pi");
}

#[test]
fn the_account_is_whatever_pi_is_signed_in_with_and_a_pick_is_kept() {
    let bench = Bench::new();
    let model = |provider: &str, id: &str, name: &str, room: u64, thinks: bool| json!({"provider": provider, "id": id, "name": name, "reasoning": thinks, "contextWindow": room});
    let models = json!([
        model("anthropic", "claude-large-5", "Claude Large 5", 400_000, true),
        model("openai", "gpt-5.9", "GPT-5.9", 272_000, true),
        model("openai", "gpt-6.1-sol", "GPT-6.1 Sol", 272_000, true),
        model("openai", "gpt-10-sol", "GPT-10 Sol", 272_000, true),
        model("openai", "gpt-tiny", "GPT Tiny", 32_000, true),
        model("openai", "gpt-chat", "GPT Chat", 272_000, false),
        model("openai", "o9", "o9", 272_000, true),
    ]);
    bench.put("models", &models.to_string());
    let office = bench.office();
    let account = office.account().unwrap();
    assert_eq!(account.shown(), "OpenAI, through Pi 1.5.2 on this Mac");
    assert_eq!((account.id.as_str(), account.way), ("pi:openai", Way::Agents));
    assert_eq!(account.model.unwrap().name, "GPT-6.1 Sol", "Pi's own choice comes first");
    let names: Vec<String> = office.offer().models.into_iter().map(|model| model.name).collect();
    assert_eq!(names, ["GPT-10 Sol", "GPT-6.1 Sol", "GPT-5.9", "o9", "Claude Large 5, Anthropic"]);
    assert!(!office.offer().stale && !office.offer().picked);
    assert_eq!(account_room(&office), Some(272_000));
    *guard(&office.looked) = Instant::now().checked_sub(FRESH * 2);
    assert!(office.offer().stale, "what Pi offers is asked again after a while");
    let other = office.offer().models.pop().unwrap();
    office.pick(&other).unwrap();
    let account = office.account().unwrap();
    assert_eq!((account.service.as_str(), account.model.unwrap().slug), ("Anthropic", "anthropic/claude-large-5".to_owned()));
    assert!(office.stands_by(&Account { model: None, ..office.account().unwrap() }), "a pick in one tab leaves the run of another alone");
    office.pick(&Model { slug: "openai/gone".into(), name: "Gone".into() }).unwrap();
    assert_eq!(office.account().unwrap().model.unwrap().slug, "openai/gpt-6.1-sol", "a model that is gone falls back to Pi's own");
    let args = bench.read("args");
    assert!(args.contains("--no-tools\n") && args.contains("--offline\n") && args.contains("--no-session\n"), "{args}");
    until("the folder of the look-up goes", || !Path::new(bench.read("folder").trim()).exists());
}

fn account_room(office: &Office) -> Option<usize> {
    office.account().unwrap().room
}

#[test]
fn the_servers_of_the_reader_stay_off_and_what_pi_sums_up_is_counted() {
    let home = tempfile::tempdir().unwrap();
    fs::write(home.path().join("mcp.json"), "\u{feff}{\"mcpServers\": {\"files\": {\"command\": \"npx\"}, \"fastkraken\": {\"command\": \"old\"}}}").unwrap();
    let given = super::session::servers(Some(home.path().to_owned()), json!({"command": "new"}));
    assert_eq!(given, json!({"autoEnableCodemode": false, "mcpServers": {"files": {"enabled": false}, "fastkraken": {"command": "new"}}}));
    assert_eq!(super::session::servers(None, json!(1))["mcpServers"], json!({"fastkraken": 1}));

    let bench = Bench::new();
    let play = "say '{\"type\":\"compaction_end\",\"result\":{\"summary\":\"s\",\"usage\":{\"input\":700,\"output\":30}}}'\nsay '{\"type\":\"compaction_end\",\"aborted\":true}'\nsay '{\"type\":\"agent_settled\"}'\n";
    bench.put("play", play);
    let flight = Flight::new();
    assert_eq!(bench.session(false, &flight).ask("Go on.", &flight), Ended::Quiet);
    assert_eq!((flight.ledger().usage(), flight.ledger().squeezed()), (Usage { taken: 700, held: 0, wrote: 30 }, 1));
}

#[test]
fn pi_starts_in_an_empty_folder_with_only_the_tools_it_is_given() {
    let bench = Bench::new();
    let (ended, usage) = bench.asked(&format!("{SPOKE}say '{{\"type\":\"tool_execution_end\"}}'\n"), true);
    assert_eq!(ended, Ended::Settled);
    assert_eq!(usage, Usage { taken: 1_000, held: 4_000, wrote: 50 });
    assert!(bench.read("heard").contains(r#""type":"abort""#), "what is handed in ends the turn");
    let args = bench.read("args");
    let args: Vec<&str> = args.lines().collect();
    let after = |name: &str| args[args.iter().position(|arg| *arg == name).unwrap() + 1];
    for off in ["--no-session", "--no-skills", "--no-context-files", "--no-prompt-templates", "--no-themes", "-ne"] {
        assert!(args.contains(&off), "{off}");
    }
    assert_eq!(after("--append-system-prompt"), "", "nothing of the reader's own is added to the instruction");
    assert_eq!((after("--tools"), after("-e"), after("--model")), ("mcp__fastkraken__*", "builtin:mcp", "openai/gpt-6.1-sol"));
    let folder = PathBuf::from(bench.read("folder").trim());
    assert!(folder.starts_with("/private/tmp") && folder.ends_with("work"), "{}", folder.display());
    let servers: Value = serde_json::from_str(&bench.read("servers")).unwrap();
    let server = &servers["mcpServers"]["fastkraken"];
    assert_eq!((server["command"].as_str(), &server["args"]), (Some("/opt/FastKraken"), &json!(["--mcp"])));
    assert_eq!(server["env"]["FASTKRAKEN_MCP_TOKEN"].as_str().unwrap().len(), 64);
    let env = bench.read("env");
    assert!(!env.lines().any(|line| line.starts_with("FASTKRAKEN_")) && env.contains("PI_TELEMETRY=0"), "{env}");
    until("the folder goes with the session", || !folder.parent().unwrap().exists());
}

#[test]
fn a_turn_that_goes_wrong_says_so_in_words() {
    let bench = Bench::new();
    let failed = |said: &str| format!("say '{{\"type\":\"message_end\",\"message\":{{\"role\":\"assistant\",\"stopReason\":\"error\",\"errorMessage\":\"{said}\"}}}}'\nsay '{{\"type\":\"agent_settled\"}}'\n");
    let told = |play: &str| match bench.asked(play, false).0 {
        Ended::Failed(told) => (told.text, told.help),
        ended => panic!("{ended:?}"),
    };
    assert_eq!(told(&failed("You have hit your ChatGPT usage limit.")), ("Pi's request to OpenAI failed: You have hit your ChatGPT usage limit.".to_owned(), Some(Help::Usage)));
    assert_eq!(told(&failed("429 subscription_sharing_usage_limit_exceeded")).1, Some(Help::Usage));
    assert_eq!(told(&failed("No such model")).1, Some(Help::Model));
    let (text, help) = told(&failed("No API key found for openai. Use /login, or see docs/models.md"));
    assert!(text.starts_with("Pi is not signed in to OpenAI any more") && help == Some(Help::Look), "{text}");
    assert_eq!(told(&failed("")).0, "Pi's request to OpenAI failed, and no reason was given.");
    assert_eq!(told("echo 'Cannot find module' >&2\nexit 3\n").0, "Pi ended before it was done. It said: Cannot find module");
    assert_eq!(told("exit 0\n").0, "Pi ended before it was done.");
    assert_eq!(bench.asked("say '{\"type\":\"agent_settled\"}'\n", false).0, Ended::Quiet);
    let recovered = format!("{}{SPOKE}say '{{\"type\":\"agent_settled\"}}'\n", failed("Overloaded").lines().next().unwrap().to_owned() + "\n");
    assert_eq!(bench.asked(&recovered, false).0, Ended::Quiet, "an answer after a retry clears the failure");
}

#[test]
fn a_run_past_its_cap_is_ended_and_says_that_it_was() {
    let bench = Bench::new();
    bench.put("play", SPOKE);
    let flight = Flight::new();
    flight.ledger().within(crate::reader::Cap { tokens: 1_000, time: Duration::from_secs(60) });
    assert_eq!(bench.session(false, &flight).ask("Go on.", &flight), Ended::Spent);
    assert!(bench.read("heard").contains(r#""type":"abort""#));
}

#[test]
fn stopping_ends_pi_and_everything_it_started() {
    let bench = Bench::new();
    let here = bench.dir.path().display().to_string();
    bench.put("play", &format!("sleep 60 &\necho $! > '{here}/child'\nwait\n"));
    let flight = Flight::new();
    let leash = flight.held();
    let mut session = bench.session(false, &flight);
    let began = Instant::now();
    let ended = std::thread::scope(|scope| {
        let asked = scope.spawn(|| session.ask("Go on.", &flight));
        until("Pi starts something of its own", || bench.read("child").ends_with('\n'));
        drop(leash);
        asked.join().unwrap()
    });
    assert!(matches!(ended, Ended::Failed(_)) && began.elapsed() < Duration::from_secs(8));
    let child: libc::pid_t = bench.read("child").trim().parse().unwrap();
    until("what Pi started is gone", || unsafe { libc::kill(child, 0) } != 0);
    let folder = PathBuf::from(bench.read("folder").trim());
    drop(session);
    until("the folder goes", || !folder.exists());
}

#[test]
fn a_folder_for_a_run_is_private_and_says_nothing() {
    let folder = neutral().unwrap();
    assert_eq!(folder.path().metadata().unwrap().permissions().mode() & 0o777, 0o700);
    assert!(folder.path().file_name().unwrap().to_string_lossy().starts_with("walkthrough-"));
}
