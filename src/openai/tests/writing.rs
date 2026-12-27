use super::*;
use crate::{
    acceptance::openai_mock::{Act, Script, Unshaped, event, started},
    openai::{
        generate::{Asked, PATIENCE, Patience, SENDS, body, chat, refused, written},
        stream::{End, Events, Writing},
        wire::Route,
    },
    reader::{Account, Flight, Help, Request, Shape, Task, Told},
};

const ARTICLE: &str = "<h1>Höhenlinien 日本語 🗺</h1>\n<p>Every fifth line “speaks”.</p>\r\n<p>data: not an event</p>";

fn quick() -> Patience {
    Patience { connect: Duration::from_secs(2), idle: Duration::from_millis(250), overall: Duration::from_secs(20) }
}

fn model(slug: &str) -> Model {
    Model { slug: slug.to_owned(), name: slug.to_uppercase() }
}

fn heard(stream: &[u8], size: usize, longest: usize) -> Option<End> {
    let (mut events, mut writing) = (Events::default(), Writing::new(longest, &[]));
    stream.chunks(size).find_map(|part| events.take(part, |name, data| writing.hear(name, data)))
}

fn finished() -> Vec<u8> {
    event(&json!({"type": "response.completed", "response": {"status": "completed"}}))
}

fn delta(text: &str) -> Vec<u8> {
    event(&json!({"type": "response.output_text.delta", "output_index": 0, "content_index": 0, "delta": text}))
}

fn article(text: &str) -> Vec<u8> {
    let parts: Vec<u8> = text.chars().flat_map(|c| format!("data: {{\"type\":\"response.output_text.delta\",\"delta\":{}}}\n\n", json!(c.to_string())).into_bytes()).collect();
    [parts, finished()].concat()
}

#[test]
fn a_stream_reads_the_same_however_it_is_cut_up() {
    let stream = article(ARTICLE);
    let returns: Vec<u8> = String::from_utf8(stream.clone()).unwrap().replace('\n', "\r\n").into_bytes();
    let old: Vec<u8> = String::from_utf8(stream.clone()).unwrap().replace('\n', "\r").into_bytes();
    let marked = [b"\xef\xbb\xbf: hello\nretry: 10\nid: 4\n\n".as_slice(), &stream].concat();
    for stream in [stream, returns, old, marked] {
        for size in [1, 2, 3, 5, 64, 4096, usize::MAX] {
            assert_eq!(heard(&stream, size, 1_000), Some(End::Whole(ARTICLE.to_owned())), "{size}");
        }
    }
    let lines = b"event: response.output_text.delta\ndata: {\"delta\":\ndata: \"two lines\"}\n\ndata: [DONE]\n\nevent: keepalive\ndata:\n\ndata\n\nevent: response.completed\ndata: {\"response\":{\"status\":\"completed\"}}\n\n";
    assert_eq!(heard(lines, 1, 100), Some(End::Whole("two lines".to_owned())));
    assert_eq!(heard(&delta("no end"), 1, 100), None);
    let unfinished = finished();
    assert_eq!(heard(&unfinished[..unfinished.len() - 1], 8, 100), None, "an event counts once its blank line has come");
}

#[test]
fn only_the_answer_itself_becomes_the_article() {
    let aside = event(&json!({"type": "response.output_item.added", "output_index": 0, "item": {"type": "message", "phase": "commentary"}}));
    let at = |index: u64, text: &str| event(&json!({"type": "response.output_text.delta", "output_index": index, "content_index": 0, "delta": text}));
    let done = event(&json!({"type": "response.output_text.done", "output_index": 1, "content_index": 0, "text": "the whole text"}));
    let stream = [aside, at(0, "Let me look."), at(1, "the whole"), done, finished()].concat();
    assert_eq!(heard(&stream, 9, 100), Some(End::Whole("the whole text".to_owned())));
    let message = |phase: &str, text: &str| json!({"type": "message", "phase": phase, "content": [{"type": "output_text", "text": text}]});
    let output = json!([{"type": "reasoning", "summary": []}, message("commentary", "Looking."), message("final_answer", "from the end")]);
    let stream = event(&json!({"type": "response.completed", "response": {"status": "completed", "output": output}}));
    assert_eq!(heard(&stream, 9, 100), Some(End::Whole("from the end".to_owned())));
    let declined = [event(&json!({"type": "response.refusal.delta", "delta": "I can"})), event(&json!({"type": "response.refusal.done", "refusal": "I cannot."})), finished()].concat();
    assert_eq!(heard(&declined, 9, 100), Some(End::Declined("I cannot.".to_owned())));
    let mut writing = Writing::new(100, &[]);
    for part in ["One tw", "o  three", "\nfour "] {
        writing.hear("", &json!({"type": "response.output_text.delta", "delta": part}).to_string());
    }
    assert_eq!(writing.words(), 4);
}

#[test]
fn nothing_but_a_completed_answer_of_a_fair_length_counts() {
    let short = |reason: &str| event(&json!({"type": "response.incomplete", "response": {"incomplete_details": {"reason": reason}}}));
    assert_eq!(heard(&[delta("half"), short("max_output_tokens")].concat(), 7, 100), Some(End::Short("max_output_tokens".to_owned())));
    let odd = event(&json!({"type": "response.completed", "response": {"status": "in_progress"}}));
    assert_eq!(heard(&odd, 7, 100), Some(End::Garbled("It was called complete, with the status in_progress.".to_owned())));
    assert_eq!(heard(b"event: response.created\ndata: {\"type\": \n\n", 7, 100), Some(End::Garbled("The event response.created in it could not be read.".to_owned())));
    assert_eq!(heard(b"data: \"\xff\xfe\"\n\n", 7, 100), Some(End::Garbled("One event in it could not be read.".to_owned())));
    assert_eq!(heard(&[delta("0123456789"), delta("0"), finished()].concat(), 7, 10), Some(End::Long));
    assert_eq!(heard(&[delta("0123456789"), finished()].concat(), 7, 10), Some(End::Whole("0123456789".to_owned())));
    let late = event(&json!({"type": "response.completed", "response": {"output": [{"type": "message", "content": [{"type": "output_text", "text": "0123456789A"}]}]}}));
    assert_eq!(heard(&late, 7, 10), Some(End::Long));
    let failed = event(&json!({"type": "response.failed", "response": {"error": {"code": "server_error", "message": "It broke"}}}));
    let error = event(&json!({"type": "error", "code": "server_error", "message": "It broke", "param": null}));
    for stream in [failed, error] {
        let Some(End::Failed(said)) = heard(&stream, 7, 100) else { panic!("a failure inside the stream") };
        assert_eq!(said.text(), "OpenAI stopped, server_error: “It broke”.");
    }
    let endless = [b"data: ".to_vec(), vec![b'a'; 9 * 1024 * 1024]].concat();
    assert_eq!(heard(&endless, 65_536, 100), Some(End::Garbled("One event in it was longer than FastKraken reads.".to_owned())), "one event may not grow without end");
}

struct Line {
    desk: Desk,
    directory: PathBuf,
    connection: Connection,
}

impl Line {
    fn new(means: Means) -> Self {
        let desk = Desk::new();
        let connection = match means {
            Means::Plan => desk.connected(),
            Means::Key => with_key(&desk, "Work", KEY),
        };
        let directory = desk.repository("atlas");
        desk.office.assign(&directory, Some(&connection.id)).unwrap();
        desk.office.find_models(&connection.id).unwrap();
        desk.fake.set(|stage| stage.article = ARTICLE.to_owned());
        Self { desk, directory, connection }
    }

    fn courier(&self) -> Connected {
        Connected { office: self.desk.office.clone(), directory: self.directory.clone() }
    }

    fn account(&self) -> Account {
        self.courier().account().unwrap()
    }

    fn request(&self) -> Request {
        request_for(&self.account())
    }

    fn send(&self) -> Result<String, Told> {
        self.courier().send(Order::Walkthrough(&self.request()), &Flight::new()).map(Option::unwrap)
    }

    fn write(&self, script: Script, patience: &Patience) -> Result<String, Trouble> {
        self.desk.fake.answer(script);
        let loan = self.desk.office.lend(&self.connection.id).map_err(|trouble| trouble.text()).unwrap();
        let model = self.account().model.unwrap();
        let asked = Asked { means: loan.means, bearer: loan.bearer(), model: &model, instruction: "Write", input: "The changes", longest: 2_000, task: Task::Walkthrough, shape: Shape::Free };
        self.desk.office.service.generate(&asked, patience, &Flight::new())
    }

    fn generated(&self) -> usize {
        self.desk.fake.generations().len()
    }
}

#[test]
fn one_request_carries_what_was_approved_and_nothing_else() {
    for (means, slug, bearer) in [(Means::Plan, "gpt-plan", Bearer::Plan), (Means::Key, "gpt-api", Bearer::Key)] {
        let line = Line::new(means);
        let request = line.request();
        assert_eq!(line.courier().send(Order::Walkthrough(&request), &Flight::new()), Ok(Some(ARTICLE.to_owned())));
        let generations = line.desk.fake.generations();
        assert_eq!((generations.len(), generations[0].bearer, generations[0].status, generations[0].hung_up), (1, bearer, 200, false));
        let mut wanted = json!({
            "model": slug,
            "instructions": request.instruction,
            "input": [{"role": "user", "content": request.input}],
            "store": false,
            "stream": true,
        });
        if means == Means::Key {
            wanted["max_output_tokens"] = json!(64_000);
        }
        assert_eq!(generations[0].body, wanted);
        let input = json!([{"role": "user", "content": request.input}]);
        let capped = if means == Means::Key { r#","max_output_tokens":64000"# } else { "" };
        let bytes = format!(r#"{{"model":"{slug}","instructions":{},"input":{input},"store":false,"stream":true{capped}}}"#, json!(request.instruction));
        assert_eq!(generations[0].text, bytes);
    }
}

#[test]
fn every_way_a_stream_can_break_is_told_after_one_request() {
    let line = Line::new(Means::Plan);
    let with = |end: Vec<u8>| Script::streamed([started("<p>Half of</p>"), vec![Act::Say(end)]].concat());
    let failed = |code: &str| with(event(&json!({"type": "response.failed", "response": {"error": {"code": code, "message": "As OpenAI put it"}}})));
    let short = |reason: &str| with(event(&json!({"type": "response.incomplete", "response": {"incomplete_details": {"reason": reason}}})));
    let wrong = |status, kind| Script { status, kind, heads: Vec::new(), acts: vec![Act::Say(b"<html>".to_vec())] };
    let cases = [
        (Script::streamed(started("<p>Half")), Kind::Cut, "ended early"),
        (Script::streamed([started("<p>Half"), vec![Act::Cut]].concat()), Kind::Cut, "stopped before its end"),
        (Script::streamed([started("<p>Half"), vec![Act::Wait(Duration::from_secs(3))]].concat()), Kind::Cut, "sent nothing more"),
        (Script::streamed(vec![Act::Say(b"data: {oops\n\n".to_vec())]), Kind::Cut, "One event in it could not be read."),
        (Script::streamed(vec![Act::Say(b": waiting\n\neve".to_vec())]), Kind::Cut, "ended early"),
        (wrong(200, "text/html"), Kind::Cut, "It was not a stream of events, but text/html."),
        (wrong(200, ""), Kind::Cut, "It was not a stream of events."),
        (Script { kind: "", ..Script::refused(200, &json!({"error": "no"})) }, Kind::Cut, "It was not a stream of events."),
        (wrong(502, "text/html"), Kind::Busy, "OpenAI answered 502"),
        (Script::article(&"long ".repeat(500)), Kind::Cut, "grew past 2.0 KB"),
        (short("max_output_tokens"), Kind::Cut, "longest one allowed"),
        (short("content_filter"), Kind::Content, "content filter"),
        (short("steered"), Kind::Cut, "the reason steered"),
        (failed("server_error"), Kind::Busy, "As OpenAI put it"),
        (failed("rate_limit_exceeded"), Kind::Busy, "limiting requests"),
        (failed("subscription_sharing_usage_limit_exceeded"), Kind::Limit, "usage limit was reached"),
        (failed("bio_policy"), Kind::Content, "safety check"),
        (failed("chatpass_v2_scope_not_authorized"), Kind::Registration, "the way FastKraken is registered"),
    ];
    for (count, (script, kind, words)) in cases.into_iter().enumerate() {
        let trouble = line.write(script, &quick()).expect_err(words);
        assert!(trouble.text().contains("req_written"), "{}", trouble.text());
        assert!(trouble.kind == kind && trouble.text().contains(words), "{words}: {:?} {}", trouble.kind, trouble.text());
        let streamed = trouble.kind == Kind::Cut || trouble.answer.as_deref().is_some_and(|answer| answer.contains("stopped"));
        assert_eq!(trouble.text().contains("may count toward your usage"), streamed || words == "content filter", "{}", trouble.text());
        assert_eq!(line.generated(), count + 1, "{words} was asked once");
    }
    assert_eq!(line.desk.fake.asked("/token"), 1, "nothing was renewed for a broken stream");
    let overall = Patience { overall: Duration::from_millis(400), idle: Duration::from_secs(5), ..quick() };
    let slow = (0..40).flat_map(|_| [Act::Say(delta("word ")), Act::Wait(Duration::from_millis(50))]).collect();
    let trouble = line.write(Script::streamed(slow), &overall).unwrap_err();
    assert!(trouble.text().contains("as long as FastKraken waits"), "{}", trouble.text());
}

#[test]
fn a_request_that_never_arrived_says_so_and_one_that_may_have_says_that() {
    let line = Line::new(Means::Key);
    let trouble = line.write(Script::streamed(vec![Act::Wait(Duration::from_secs(2))]), &quick()).unwrap_err();
    assert_eq!(trouble.kind, Kind::Cut);
    let model = model("gpt-api");
    let asked = Asked { means: Means::Key, bearer: KEY, model: &model, instruction: "Write", input: "The changes", longest: 2_000, task: Task::Walkthrough, shape: Shape::Free };
    let silent = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let base = format!("http://{}/", silent.local_addr().unwrap());
    let trouble = Service::for_test(&base).generate(&asked, &quick(), &Flight::new()).unwrap_err();
    assert!(trouble.kind == Kind::Cut && trouble.text().contains("cannot tell whether OpenAI had begun"), "{}", trouble.text());
    let line = std::net::TcpStream::connect(silent.local_addr().unwrap()).unwrap();
    let base = format!("http://{}/", line.local_addr().unwrap());
    let trouble = Service::for_test(&base).generate(&asked, &quick(), &Flight::new()).unwrap_err();
    assert!(trouble.kind == Kind::Unreachable && trouble.text().contains("could not send the request"), "{}", trouble.text());
    assert!(!trouble.text().contains("usage"), "{}", trouble.text());
}

#[test]
fn an_answer_is_read_by_what_it_holds_and_not_by_what_it_is_called() {
    for means in [Means::Plan, Means::Key] {
        for kind in ["", "text/event-stream", "Text/Event-Stream; charset=utf-8", "text/plain", "application/octet-stream"] {
            let line = Line::new(means);
            assert_eq!(line.write(Script { kind, ..Script::article(ARTICLE) }, &quick()), Ok(ARTICLE.to_owned()), "{means:?} {kind:?}");
            assert_eq!(line.generated(), 1);
        }
    }
}

#[test]
fn the_id_openai_gave_a_request_is_found_under_each_of_its_labels() {
    let line = Line::new(Means::Plan);
    for label in ["x-request-id", "x-oai-request-id", "openai-request-id"] {
        let script = Script { heads: vec![(label, "req_labelled".to_owned())], ..Script::streamed(started("<p>Half")) };
        let trouble = line.write(script, &quick()).unwrap_err();
        assert!(trouble.text().contains("OpenAI's ID for the request is req_labelled."), "{label}: {}", trouble.text());
    }
}

fn read_head(stream: &mut std::net::TcpStream) {
    use std::io::Read;
    let mut head = Vec::new();
    let mut byte = [0];
    while !head.ends_with(b"\r\n\r\n") && stream.read(&mut byte).unwrap() > 0 {
        head.push(byte[0]);
    }
}

#[test]
fn a_request_that_is_not_taken_whole_says_so() {
    let model = model("gpt-api");
    let input = "a line of source\n".repeat(1_000_000);
    let asked = Asked { means: Means::Key, bearer: KEY, model: &model, instruction: "Write", input: &input, longest: 2_000, task: Task::Walkthrough, shape: Shape::Free };
    let server = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let base = format!("http://{}/", server.local_addr().unwrap());
    let door = thread::spawn(move || {
        let (mut early, _) = server.accept().unwrap();
        read_head(&mut early);
        std::io::Write::write_all(&mut early, b"HTTP/1.1 413 Too Large\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
        drop(early);
        let (mut slow, _) = server.accept().unwrap();
        read_head(&mut slow);
        slow
    });
    let trouble = Service::for_test(&base).generate(&asked, &quick(), &Flight::new()).unwrap_err();
    assert!(trouble.kind == Kind::Cut && trouble.text().contains("closed the connection before the whole request had arrived"), "{}", trouble.text());
    assert!(!trouble.text().contains("usage") && !trouble.text().contains("internet"), "{}", trouble.text());
    let flight = Flight::new();
    let leash = flight.held();
    thread::scope(|scope| {
        let made = scope.spawn(|| Service::for_test(&base).generate(&asked, &PATIENCE, &flight));
        let slow = door.join().unwrap();
        let until = Instant::now() + Duration::from_secs(5);
        while flight.stage() == crate::reader::Stage::Preparing && Instant::now() < until {
            thread::sleep(Duration::from_millis(2));
        }
        assert_eq!(flight.stage(), crate::reader::Stage::Sending, "some of it has left, and not all");
        drop(leash);
        assert_eq!(made.join().unwrap().unwrap_err().kind, Kind::Cancelled);
        drop(slow);
    });
}

#[test]
fn each_refusal_says_what_happened_and_what_helps() {
    let said = |status: u16, code: &str, param: Value, message: &str| Said::read(status, &json!({"error": {"code": code, "param": param, "message": message}}), Some("req_1".into()), &[]);
    let plan = [
        (429, "subscription_sharing_usage_limit_exceeded", Kind::Limit, "Manage usage"),
        (503, "subscription_sharing_usage_unavailable", Kind::Busy, "Try again"),
        (503, "subscription_sharing_user_unavailable", Kind::Busy, "Try again"),
        (403, "subscription_sharing_user_not_eligible", Kind::NotEligible, "cannot use its plan in other apps"),
        (403, "chatpass_v2_scope_not_authorized", Kind::Registration, "not in your account"),
        (403, "subscription_sharing_route_not_supported", Kind::Refused, "The fault is in FastKraken"),
        (404, "subscription_sharing_route_not_supported", Kind::Refused, "The fault is in FastKraken"),
        (400, "subscription_sharing_unsupported_capability", Kind::Model, "Choose another model"),
        (401, "subscription_sharing_invalid_user", Kind::Doubted, "sign in again"),
    ];
    let key = [
        (401, "invalid_api_key", Kind::KeyRefused, "did not accept this API key"),
        (401, "ip_not_authorized", Kind::Refused, "did not let this API key in"),
        (403, "missing_scope", Kind::Refused, "may not ask for a walkthrough"),
        (404, "model_not_found", Kind::Model, "does not offer Model One"),
        (429, "insufficient_quota", Kind::Funds, "no credit left"),
        (429, "credit_balance_exhausted", Kind::Funds, "Open billing"),
        (429, "project_spend_limit_exceeded", Kind::Spend, "set for the project"),
        (429, "organization_spend_limit_exceeded", Kind::Spend, "set for the organization"),
        (429, "api_key_spend_limit_exceeded", Kind::Spend, "set for this API key"),
        (429, "slow_down", Kind::Busy, "Wait a while"),
        (400, "context_length_exceeded", Kind::Large, "more than Model One can read"),
        (413, "too_large", Kind::Large, "read fewer commits"),
        (503, "server_is_overloaded", Kind::Busy, "just now"),
        (500, "server_error", Kind::Busy, "just now"),
        (400, "invalid_prompt", Kind::Content, "safety check"),
        (418, "new_code", Kind::Other, "did not accept the request"),
    ];
    let model = Model { slug: "model-1".into(), name: "Model One".into() };
    let cases = plan.map(|case| (Means::Plan, case)).into_iter().chain(key.map(|case| (Means::Key, case)));
    for (means, (status, code, kind, words)) in cases {
        let asked = Asked { means, bearer: KEY, model: &model, instruction: "", input: "", longest: 1, task: Task::Walkthrough, shape: Shape::Free };
        let trouble = refused(&asked, &said(status, code, Value::Null, "In OpenAI's words"), None);
        let text = trouble.text();
        assert!(trouble.kind == kind && text.contains(words), "{code}: {kind:?} {:?} {text}", trouble.kind);
        assert!(text.contains(&format!("OpenAI answered {status}, {code}: “In OpenAI's words” (request req_1).")), "{text}");
        assert!(!trouble.next.is_empty(), "{code} says what to try");
    }
    let asked = Asked { means: Means::Key, bearer: KEY, model: &model, instruction: "", input: "", longest: 1, task: Task::Walkthrough, shape: Shape::Free };
    let setting = refused(&asked, &said(400, "invalid_value", json!("max_output_tokens"), "Too many"), None);
    assert!(setting.kind == Kind::Model && setting.what.contains("one setting of the request, max_output_tokens, for Model One"), "{}", setting.what);
    let minute = refused(&asked, &said(429, "rate_limit_exceeded", Value::Null, "Request too large for model-1 on tokens per min (TPM): Limit 30000, Requested 50000."), Some(3));
    assert!(minute.kind == Kind::Large && minute.text().contains("in one minute") && minute.text().contains("Limit 30000"), "{}", minute.text());
    let soon = refused(&asked, &said(429, "rate_limit_exceeded", Value::Null, "Slow"), Some(12));
    assert!(soon.next.contains("Wait 12 seconds"), "{}", soon.next);
    let soon = refused(&asked, &said(503, "server_is_overloaded", Value::Null, "Busy"), Some(30));
    assert!(soon.kind == Kind::Busy && soon.next.contains("Wait 30 seconds"), "{}", soon.next);
    let verify = "Your organization must be verified to stream this model. Please go to: https://platform.openai.com/settings/organization/general and click on Verify Organization.";
    let unverified = refused(&asked, &said(400, "unsupported_value", json!("stream"), verify), None);
    assert!(unverified.text().contains(verify) && unverified.next.starts_with("Verify the organization at platform.openai.com, in Settings under General."), "{}", unverified.text());
    assert!(!unverified.what.contains("one setting"), "{}", unverified.what);
}

#[test]
fn a_request_openai_took_is_told_apart_from_one_nobody_answered() {
    let line = Line::new(Means::Plan);
    line.desk.fake.set(|stage| stage.paused = true);
    let created = event(&json!({"type": "response.created", "response": {"status": "in_progress"}}));
    line.desk.fake.answer(Script::streamed([vec![Act::Say(created), Act::Hold], started(ARTICLE), vec![Act::Say(finished())]].concat()));
    let (flight, request, courier) = (Flight::new(), line.request(), line.courier());
    let sent = flight.clone();
    let worker = thread::spawn(move || courier.send(Order::Walkthrough(&request), &sent));
    let until = Instant::now() + Duration::from_secs(5);
    while flight.stage() != crate::reader::Stage::Thinking && Instant::now() < until {
        thread::sleep(Duration::from_millis(2));
    }
    assert_eq!(flight.stage(), crate::reader::Stage::Thinking);
    line.desk.fake.set(|stage| stage.paused = false);
    assert_eq!(worker.join().unwrap(), Ok(Some(ARTICLE.to_owned())));
    assert_eq!(flight.stage(), crate::reader::Stage::Checking, "the article is whole, and its sources are still to be checked");
}

#[test]
fn letting_go_of_a_request_hangs_up_at_once() {
    let line = Line::new(Means::Plan);
    line.desk.fake.set(|stage| stage.paused = true);
    line.desk.fake.answer(Script::streamed([started("<p>One two three"), vec![Act::Hold]].concat()));
    let (flight, request, courier) = (Flight::new(), line.request(), line.courier());
    let (leash, sent) = (flight.held(), flight.clone());
    let worker = thread::spawn(move || courier.send(Order::Walkthrough(&request), &sent));
    let until = Instant::now() + Duration::from_secs(5);
    while !matches!(flight.stage(), crate::reader::Stage::Writing(3)) && Instant::now() < until {
        thread::sleep(Duration::from_millis(2));
    }
    assert_eq!(flight.stage(), crate::reader::Stage::Writing(3));
    let began = Instant::now();
    drop(leash);
    let told = worker.join().unwrap().unwrap_err();
    assert!(began.elapsed() < Duration::from_secs(1), "{:?}", began.elapsed());
    assert!(told.text.contains("cancelled") && told.help.is_none(), "{}", told.text);
    let hung_up = || line.desk.fake.generations()[0].hung_up;
    while !hung_up() && Instant::now() < until {
        thread::sleep(Duration::from_millis(2));
    }
    assert!(hung_up(), "OpenAI sees the connection close");
    assert!(line.courier().send(Order::Walkthrough(&line.request()), &flight).is_err());
    assert_eq!(line.generated(), 1, "a request let go before it left is never made");
}

#[test]
fn a_sign_in_refused_before_writing_is_renewed_once_and_nothing_is_written_twice() {
    let line = Line::new(Means::Plan);
    let key = with_key(&line.desk, "Work", KEY);
    let renewals = line.desk.fake.asked("/token");
    for code in ["invalid_api_key", "token_expired"] {
        let before = line.generated();
        let failed = event(&json!({"type": "response.failed", "response": {"error": {"code": code, "message": "No"}}}));
        line.desk.fake.answer(Script::streamed(vec![Act::Say(failed)]));
        let told = line.send().unwrap_err();
        assert!(told.text.contains("was not finished"), "{}", told.text);
        assert_eq!((line.generated(), line.desk.fake.asked("/token")), (before + 1, renewals), "a request OpenAI took is never asked again");
    }
    let before = line.generated();
    line.desk.fake.set(|stage| stage.end_access());
    assert_eq!(line.send().unwrap(), ARTICLE);
    let made = |line: &Line| line.desk.fake.generations().iter().map(|made| (made.bearer, made.status)).collect::<Vec<_>>();
    assert_eq!(made(&line)[before..], [(Bearer::Unknown, 401), (Bearer::Plan, 200)]);
    assert_eq!(line.desk.fake.asked("/token"), renewals + 1);

    let upset = |told: &Told| told.text.contains("had been sent to OpenAI by then") && told.text.contains("wrote nothing") && !told.text.contains("Nothing was sent");
    let before = line.generated();
    line.desk.fake.set(|stage| {
        stage.end_access();
        stage.renewal = Some((503, Value::Null));
    });
    let told = line.send().unwrap_err();
    assert!(upset(&told) && told.text.contains("could not be renewed"), "{}", told.text);
    assert_eq!(made(&line)[before..], [(Bearer::Unknown, 401)]);
    line.desk.fake.set(|stage| {
        stage.renewal = None;
        stage.end_sessions();
    });
    let request = line.request();
    let told = line.send().unwrap_err();
    assert!(told.text.contains("Sign in again") && upset(&told) && told.help == Some(Help::Connection), "{}", told.text);
    assert_eq!(made(&line)[before..], [(Bearer::Unknown, 401); 2]);
    let told = line.courier().send(Order::Walkthrough(&request), &Flight::new()).unwrap_err();
    assert!(told.text.contains("Nothing was sent."), "{}", told.text);
    assert_eq!(line.generated(), before + 2, "a connection that has ended sends nothing");
    assert_eq!(line.desk.office.find(&line.connection.id).unwrap().health, Health::Over);
    assert_eq!(line.desk.office.find(&key.id).unwrap().health, Health::Ready);
    assert!(made(&line).iter().all(|(bearer, _)| *bearer != Bearer::Key), "the key beside it is never used");
}

#[test]
fn a_failing_connection_never_turns_to_the_other_one_or_tells_its_secret() {
    let refusals = |means| match means {
        Means::Plan => [(429, "subscription_sharing_usage_limit_exceeded", Help::Usage), (403, "subscription_sharing_user_not_eligible", Help::Connection), (404, "model_not_found", Help::Model)],
        Means::Key => [(429, "insufficient_quota", Help::Billing), (401, "invalid_api_key", Help::Connection), (404, "model_not_found", Help::Model)],
    };
    for (means, other) in [(Means::Plan, Bearer::Key), (Means::Key, Bearer::Plan)] {
        for (status, code, help) in refusals(means) {
            let line = Line::new(means);
            match means {
                Means::Plan => drop(with_key(&line.desk, "Other", OTHER_KEY)),
                Means::Key => drop(line.desk.connected()),
            }
            let bearer = line.desk.office.lend(&line.connection.id).map_err(|trouble| trouble.text()).unwrap().bearer().to_owned();
            line.desk.fake.answer(Script::refused(status, &json!({"error": {"code": code, "message": format!("Refused for {bearer}")}})));
            let told = line.send().unwrap_err();
            assert_eq!(told.help, Some(help), "{}", told.text);
            assert!(told.text.contains(code) && told.text.contains("Refused for [hidden]"), "{}", told.text);
            let generations = line.desk.fake.generations();
            assert_eq!((generations.len(), generations.iter().filter(|made| made.bearer == other).count()), (1, 0), "{code}");
            assert!(!line.desk.file().contains(&bearer));
            assert_eq!(line.desk.office.chosen(&line.directory), Choice::One(line.desk.office.find(&line.connection.id).unwrap()));
        }
    }
}

#[test]
fn a_model_is_suggested_remembered_for_each_connection_and_asked_for_again_when_gone() {
    let line = Line::new(Means::Key);
    let other = with_key(&line.desk, "Home", OTHER_KEY);
    let slug = |line: &Line| line.account().model.map(|model| model.slug);
    assert_eq!((slug(&line).as_deref(), line.courier().offer().picked), (Some("gpt-api"), false));
    line.courier().pick(&Model { slug: "gpt-api-small".into(), name: "gpt-api-small".into() }).unwrap();
    assert_eq!((slug(&line).as_deref(), line.courier().offer().picked), (Some("gpt-api-small"), true));
    let reopened = line.desk.reopened();
    assert_eq!(reopened.find(&line.connection.id).unwrap().model.unwrap().slug, "gpt-api-small");
    assert_eq!(reopened.find(&other.id).unwrap().model, None);
    line.desk.office.keep_key(Some(&line.connection.id), "", KEY, None).unwrap();
    assert!(line.courier().offer().stale, "a new key may offer other models");
    assert_eq!(slug(&line).as_deref(), Some("gpt-api-small"), "the choice outlives a new key");

    line.desk.fake.set(|stage| stage.models = Some((200, json!({"data": [{"id": "gpt-6.2-sol"}, {"id": "gpt-6-luna"}, {"id": "gpt-image-3"}]}))));
    line.courier().find_models().unwrap();
    assert_eq!(slug(&line), None);
    assert!(line.courier().offer().note.unwrap().contains("gpt-api-small is no longer offered"));
    assert_eq!(line.courier().offer().models.len(), 2);
    let told = line.send().unwrap_err();
    assert_eq!((told.help, line.generated()), (Some(Help::Model), 0));
}

#[test]
fn a_key_that_may_not_list_models_is_still_offered_some() {
    let line = Line::new(Means::Key);
    line.desk.office.keep_key(Some(&line.connection.id), "", KEY, None).unwrap();
    line.desk.fake.set(|stage| stage.models = Some((403, json!({"error": {"code": "missing_scope", "message": "No models here"}}))));
    line.courier().find_models().unwrap();
    let offer = line.courier().offer();
    assert!(offer.note.unwrap().contains("may not list its models"));
    assert_eq!((offer.models[0].slug.as_str(), line.account().model.unwrap().slug.as_str()), ("gpt-6.2-sol", "gpt-6.2-sol"));
    assert_eq!(line.desk.office.find(&line.connection.id).unwrap().health, Health::Ready, "a list that is refused does not condemn the key");
    line.desk.fake.set(|stage| stage.models = Some((503, Value::Null)));
    line.desk.office.keep_key(Some(&line.connection.id), "", KEY, None).unwrap();
    let told = line.courier().find_models().unwrap_err();
    assert!(told.help == Some(Help::Again) && told.text.contains("which models"), "{}", told.text);
}

#[test]
fn a_list_without_a_model_that_writes_is_a_failure_to_ask_about_again() {
    let line = Line::new(Means::Key);
    for data in [json!([]), json!([{"id": "text-embedding-3-large"}, {"id": "gpt-5.5-pro"}])] {
        line.desk.fake.set(|stage| stage.models = Some((200, json!({"data": data}))));
        let told = line.courier().find_models().unwrap_err();
        assert!(told.help == Some(Help::Again) && told.text.contains("none that can write"), "{}", told.text);
        let offer = line.courier().offer();
        assert!(offer.models.is_empty() && offer.stale, "it is asked for again the next time");
        assert_eq!(line.account().model, None);
    }
    line.desk.fake.set(|stage| stage.models = None);
    line.courier().find_models().unwrap();
    assert_eq!(line.account().model.unwrap().slug, "gpt-api");
}

#[test]
fn a_model_changed_after_approval_is_not_used() {
    let line = Line::new(Means::Key);
    let request = line.request();
    line.courier().pick(&Model { slug: "gpt-api-small".into(), name: "gpt-api-small".into() }).unwrap();
    let told = line.courier().send(Order::Walkthrough(&request), &Flight::new()).unwrap_err();
    assert_eq!((told.text.as_str(), line.generated()), ("The model for this connection changed. Nothing was sent.", 0));
}

#[test]
fn a_walkthrough_that_takes_longer_than_twenty_seconds_is_still_read() {
    assert!(PATIENCE.overall >= Duration::from_secs(15 * 60) && PATIENCE.idle >= Duration::from_secs(3 * 60) && PATIENCE.idle < PATIENCE.overall);
    let line = Line::new(Means::Plan);
    let slow = [vec![Act::Wait(Duration::from_secs(11))], started(ARTICLE), vec![Act::Wait(Duration::from_secs(11)), Act::Say(finished())]].concat();
    line.desk.fake.answer(Script::streamed(slow));
    let began = Instant::now();
    assert_eq!(line.send().unwrap(), ARTICLE);
    assert!(began.elapsed() > Duration::from_secs(21));
    assert_eq!(line.generated(), 1);
}

#[test]
fn the_body_never_names_a_setting_a_plan_does_not_take() {
    let model = model("gpt-plan");
    let asked = |means| Asked { means, bearer: "secret", model: &model, instruction: "Write", input: "Changes", longest: 1, task: Task::Walkthrough, shape: Shape::Free };
    let names = |means| {
        let mut names: Vec<String> = body(&asked(means)).as_object().unwrap().keys().cloned().collect();
        names.sort();
        names
    };
    assert_eq!(names(Means::Plan), ["input", "instructions", "model", "store", "stream"]);
    assert_eq!(names(Means::Key), ["input", "instructions", "max_output_tokens", "model", "store", "stream"]);
    assert!(!body(&asked(Means::Key)).to_string().contains("secret"));
}

#[test]
fn a_walkthrough_is_asked_for_with_the_same_bytes_as_ever() {
    let model = model("gpt-api");
    let text = "Say “hello”\n\tto \\ 日本語 \u{1}\u{2421} / <b>\"x\"</b>\r\n";
    let quoted = r#""Say “hello”\n\tto \\ 日本語 \u0001␡ / <b>\"x\"</b>\r\n""#;
    let asked = |means| Asked { means, bearer: "secret", model: &model, instruction: text, input: text, longest: 80_000, task: Task::Walkthrough, shape: Shape::Free };
    let start = format!(r#"{{"model":"gpt-api","instructions":{quoted},"input":[{{"role":"user","content":{quoted}}}],"store":false,"stream":true"#);
    assert_eq!(body(&asked(Means::Plan)).to_string(), format!("{start}}}"));
    assert_eq!(body(&asked(Means::Key)).to_string(), format!(r#"{start},"max_output_tokens":64000}}"#));
    let messages = format!(r#"[{{"role":"system","content":{quoted}}},{{"role":"user","content":{quoted}}}]"#);
    let chatted = format!(r#"{{"model":"gpt-api","messages":{messages},"store":false,"stream":true,"max_completion_tokens":64000}}"#);
    assert_eq!(chat(&asked(Means::Key)).to_string(), chatted);
    for shaped in [false, true] {
        assert_eq!(written(&asked(Means::Plan), Route::Responses, shaped), format!("{start}}}"));
        assert_eq!(written(&asked(Means::Key), Route::Responses, shaped), format!(r#"{start},"max_output_tokens":64000}}"#));
        assert_eq!(written(&asked(Means::Key), Route::Chat, shaped), chatted);
    }
}

const FORM: &str = r#"{"type":"object","properties":{"commits":{"type":"array","items":{"type":"string"}}},"required":["commits"],"additionalProperties":false}"#;
const PLANNED: &str = r#"{"commits":["Begin","Finish"]}"#;

fn planning(line: &Line, patience: &Patience, flight: &Flight) -> Result<String, Trouble> {
    let loan = line.desk.office.lend(&line.connection.id).map_err(|trouble| trouble.text()).unwrap();
    let model = line.account().model.unwrap();
    let shape = Shape::Json { name: "commits", schema: FORM };
    let asked = Asked { means: loan.means, bearer: loan.bearer(), model: &model, instruction: "Plan", input: "The changes", longest: 16_000, task: Task::Split, shape };
    loan.service.generate(&asked, patience, flight)
}

fn formed(line: &Line) -> Vec<(bool, u16)> {
    line.desk.fake.generations().iter().map(|made| (!made.body["text"].is_null() || !made.body["response_format"].is_null(), made.status)).collect()
}

#[test]
fn a_form_is_asked_for_beside_the_text_and_is_part_of_the_same_bytes() {
    for means in [Means::Plan, Means::Key] {
        let line = Line::new(means);
        line.desk.fake.set(|stage| stage.article = PLANNED.to_owned());
        assert_eq!(planning(&line, &quick(), &Flight::new()), Ok(PLANNED.to_owned()));
        let (slug, capped) = if means == Means::Key { ("gpt-api", r#","max_output_tokens":64000"#) } else { ("gpt-plan", "") };
        let start = format!(r#"{{"model":"{slug}","instructions":"Plan","input":[{{"role":"user","content":"The changes"}}],"store":false,"stream":true{capped}"#);
        let wanted = format!(r#"{start},"text":{{"format":{{"type":"json_schema","name":"commits","strict":true,"schema":{FORM}}}}}}}"#);
        assert_eq!(line.desk.fake.generations()[0].text, wanted);
    }
}

#[test]
fn a_refused_form_is_left_out_once_and_from_then_on() {
    for (means, unshaped) in [(Means::Plan, Unshaped::Plan), (Means::Plan, Unshaped::Named), (Means::Key, Unshaped::Named), (Means::Key, Unshaped::Told), (Means::Key, Unshaped::Listed)] {
        let line = Line::new(means);
        line.desk.fake.set(|stage| (stage.article, stage.unshaped) = (PLANNED.to_owned(), Some(unshaped)));
        let flight = Flight::new();
        assert_eq!(planning(&line, &quick(), &flight), Ok(PLANNED.to_owned()), "{unshaped:?}");
        assert_eq!((flight.sends(), formed(&line)[1]), (2, (false, 200)), "{unshaped:?}");
        assert_eq!(planning(&line, &quick(), &Flight::new()), Ok(PLANNED.to_owned()));
        assert_eq!(formed(&line).iter().map(|(form, _)| *form).collect::<Vec<_>>(), [true, false, false], "{unshaped:?} is remembered");
        if means == Means::Key {
            line.courier().pick(&Model { slug: "gpt-api-small".into(), name: "gpt-api-small".into() }).unwrap();
            assert_eq!(planning(&line, &quick(), &Flight::new()), Ok(PLANNED.to_owned()));
            assert_eq!(formed(&line).len(), 5, "another model is asked about on its own");
        }
    }
}

#[test]
fn nothing_but_a_refused_form_is_ever_asked_twice() {
    let error = |code: &str, param: Value, message: &str| json!({"error": {"code": code, "param": param, "message": message}});
    let cases = [
        (400, error("context_length_exceeded", json!("messages"), "This is too long (9 in the response_format schemas)")),
        (400, error("invalid_value", Value::Null, "The maximum context length is 9 tokens, 3 of them in the response_format schemas")),
        (400, error("model_not_found", json!("model"), "This model has no json_schema")),
        (400, error("invalid_value", json!("max_output_tokens"), "Too many")),
        (400, error("invalid_prompt", Value::Null, "Not with json_schema")),
        (400, error("subscription_sharing_unsupported_capability", json!("model"), "Not this one")),
        (422, json!({"detail": [{"loc": ["body", "input", 0, "content", "text"], "msg": "Input should be shorter than the text"}]})),
        (404, error("not_found", json!("text.format"), "json_schema")),
        (429, error("rate_limit_exceeded", json!("text.format"), "json_schema")),
        (500, error("server_error", json!("text.format"), "json_schema")),
    ];
    let line = Line::new(Means::Plan);
    for (count, (status, body)) in cases.into_iter().enumerate() {
        line.desk.fake.answer(Script::refused(status, &body));
        planning(&line, &quick(), &Flight::new()).expect_err("a refusal");
        assert_eq!(line.generated(), count + 1, "{status} {body}");
    }
    let before = line.generated();
    let failed = |body: Value| Script::streamed(vec![Act::Say(event(&json!({"type": "response.failed", "response": body})))]);
    let scripts = [
        Script::streamed(vec![Act::Wait(Duration::from_secs(2))]),
        Script::streamed([started("{\"commits\""), vec![Act::Cut]].concat()),
        failed(error("invalid_value", json!("text.format"), "json_schema")),
    ];
    for (count, script) in scripts.into_iter().enumerate() {
        line.desk.fake.answer(script);
        planning(&line, &quick(), &Flight::new()).expect_err("a broken stream");
        assert_eq!(line.generated(), before + count + 1);
    }
    assert!(formed(&line).iter().all(|(form, _)| *form), "the form is still asked for");
    line.desk.fake.set(|stage| stage.unshaped = Some(Unshaped::Named));
    line.write(Script::article("<p>One</p>"), &quick()).unwrap();
    assert_eq!(line.generated(), before + 4, "a walkthrough asks for no form, so none is refused");
}

#[test]
fn a_form_refused_twice_over_ends_the_request() {
    let line = Line::new(Means::Key);
    let refusal = json!({"error": {"code": "invalid_value", "param": "text.format", "message": "No"}});
    line.desk.fake.answer(Script::refused(400, &refusal));
    line.desk.fake.answer(Script::refused(400, &refusal));
    let flight = Flight::new();
    let trouble = planning(&line, &quick(), &flight).unwrap_err();
    assert!(trouble.kind == Kind::Model && (2..=SENDS).contains(&flight.sends()), "{}", trouble.text());
    assert_eq!(line.generated(), 2);
}

#[test]
fn what_goes_wrong_with_a_plan_never_speaks_of_a_walkthrough() {
    let line = Line::new(Means::Key);
    let error = |status: u16, code: &str| Script::refused(status, &json!({"error": {"code": code, "message": "No"}}));
    let short = |reason: &str| Script::streamed(vec![Act::Say(event(&json!({"type": "response.incomplete", "response": {"incomplete_details": {"reason": reason}}})))]);
    let endless = Script::streamed([started("{\"commits\": ["), vec![Act::Say(delta(&"\n ".repeat(3_000)))]].concat());
    let cases = [
        (error(404, "model_not_found"), "then Plan the split."),
        (error(413, "too_large"), "Send more files by name only"),
        (error(503, "server_error"), "could not plan the split just now"),
        (error(403, "missing_scope"), "may not ask for a split"),
        (error(400, "invalid_prompt"), "Send what may have caused it by name only"),
        (error(429, "subscription_sharing_usage_limit_exceeded"), "so no split was planned"),
        (Script::streamed(started("{")), "The plan stopped before its end"),
        (Script::streamed(vec![Act::Say(b"data: {oops\n\n".to_vec())]), "so there is no plan to use"),
        (short("max_output_tokens"), "The plan was cut off"),
        (short("content_filter"), "stopped the plan before its end"),
        (Script::article(&"long ".repeat(5_000)), "The plan grew past 16.0 KB, the longest FastKraken reads"),
        (endless, "nothing but empty space"),
        (Script::streamed(vec![Act::Say(event(&json!({"type": "response.refusal.done", "refusal": "I cannot."}))), Act::Say(finished())]), "declined to plan a split"),
    ];
    for (script, words) in cases {
        line.desk.fake.answer(script);
        let text = planning(&line, &quick(), &Flight::new()).expect_err(words).text();
        assert!(text.contains(words), "{words}: {text}");
        assert!(["article", "alkthrough", "ntick", "commits,"].iter().all(|word| !text.contains(word)), "{text}");
    }
    let flight = Flight::new();
    drop(flight.held());
    assert_eq!(planning(&line, &quick(), &flight).unwrap_err().text(), "Planning the split was cancelled.");
}
