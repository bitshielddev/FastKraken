use super::*;
use crate::{
    acceptance::openai_mock::{Script, Unshaped, chunk},
    openai::{
        generate::{Asked, refused},
        stream::{End, Events, Writing},
        wire::{endpoint, named},
    },
    reader::{Account, Help, Shape, Task, Told},
};

const ARTICLE: &str = "<h1>Contours</h1>\n<p>Every fifth line “speaks”.</p>";

struct Elsewhere {
    desk: Desk,
    base: String,
    host: String,
    directory: PathBuf,
    connection: Connection,
}

impl Elsewhere {
    fn new(path: &str, chat_only: bool) -> Self {
        let desk = Desk::new();
        let base = format!("{}{path}", desk.fake.base());
        let host = named(&base);
        desk.fake.set(|stage| {
            stage.keys.insert(KEY.to_owned());
            stage.chat_only = chat_only;
            stage.article = ARTICLE.to_owned();
        });
        let connection = desk.office.keep_key(None, "Work", KEY, Some(&base)).unwrap();
        let directory = desk.repository("atlas");
        desk.office.assign(&directory, Some(&connection.id)).unwrap();
        Self { desk, base, host, directory, connection }
    }

    fn courier(&self) -> Connected {
        Connected { office: self.desk.office.clone(), directory: self.directory.clone() }
    }

    fn account(&self) -> Account {
        self.courier().account().unwrap()
    }

    fn send(&self) -> Result<String, Told> {
        self.courier().send(Order::Walkthrough(&request_for(&self.account())), &Flight::new()).map(Option::unwrap)
    }

    fn asked(&self, tail: &str) -> usize {
        self.desk.fake.asked(tail)
    }
}

fn heard(stream: &[u8], size: usize, longest: usize) -> (Option<End>, Writing<'static>) {
    let (mut events, mut writing) = (Events::default(), Writing::new(longest, &[]).chatting());
    let end = stream.chunks(size).find_map(|part| events.take(part, |name, data| writing.hear(name, data)));
    (end, writing)
}

fn said(text: &str) -> Vec<u8> {
    chunk(&json!({"object": "chat.completion.chunk", "choices": [{"index": 0, "delta": {"content": text}, "finish_reason": null}]}))
}

fn stopped(reason: &str) -> Vec<u8> {
    chunk(&json!({"object": "chat.completion.chunk", "choices": [{"index": 0, "delta": {}, "finish_reason": reason}]}))
}

#[test]
fn an_endpoint_is_read_the_way_people_paste_it() {
    for typed in ["", "   ", "https://api.openai.com/v1", "https://api.openai.com/v1/", "api.openai.com/v1", "https://api.openai.com/v1/responses"] {
        assert_eq!(endpoint(typed), Ok(None), "{typed:?} is OpenAI itself");
    }
    for typed in ["https://models.example.com/v1", "models.example.com/v1", " https://Models.Example.com/v1/ ", "https://models.example.com/v1/chat/completions", "https://models.example.com/v1/models"] {
        assert_eq!(endpoint(typed), Ok(Some("https://models.example.com/v1".to_owned())), "{typed:?}");
    }
    assert_eq!(endpoint("https://models.example.com"), Ok(Some("https://models.example.com".to_owned())));
    assert!(endpoint("http://models.example.com/v1").unwrap_err().contains("https://"));
    for typed in ["https://lena:secret@models.example.com/v1", "https://models.example.com/v1?key=1", "https://models.example.com/v1#here", "two words", "https://", &format!("https://{}.example.com", "a".repeat(300))] {
        assert!(endpoint(typed).is_err(), "{typed:?}");
    }
    assert_eq!((named("https://models.example.com/v1"), named("https://models.example.com:8443/v1")), ("models.example.com".to_owned(), "models.example.com:8443".to_owned()));
}

#[test]
fn a_key_for_another_service_sends_everything_there_and_names_it() {
    let line = Elsewhere::new("gateway/v1", false);
    assert_eq!(line.desk.office.try_key(KEY, Some(&line.base)).unwrap(), None);
    assert_eq!((line.connection.endpoint.as_deref(), line.connection.host()), (Some(line.base.as_str()), Some(line.host.clone())));
    assert!(line.desk.file().contains("gateway/v1") && !line.desk.file().contains(KEY));
    line.courier().find_models().unwrap();
    let account = line.account();
    assert_eq!((account.service.as_str(), account.model.as_ref().map(|model| model.slug.as_str())), (line.host.as_str(), Some("gpt-api")));
    assert!(account.charge.contains(&line.host) && account.shown().starts_with(&line.host), "{account:?}");

    assert_eq!(line.send(), Ok(ARTICLE.to_owned()));
    assert_eq!(line.send(), Ok(ARTICLE.to_owned()));
    let generations = line.desk.fake.generations();
    assert_eq!(generations.iter().map(|made| (made.body["messages"].is_array(), made.bearer, made.status)).collect::<Vec<_>>(), [(false, Bearer::Key, 200); 2]);
    assert_eq!((line.asked("/responses"), generations.len()), (1, 2), "the route is asked about once, with nothing in it");
    assert!(line.desk.fake.seen().iter().all(|seen| seen.path.starts_with("/gateway/v1/")), "nothing goes to OpenAI itself");

    line.desk.fake.answer(Script::refused(429, &json!({"error": {"code": "rate_limit_exceeded", "message": "Slow down"}})));
    let told = line.send().unwrap_err();
    assert!(told.text.contains(&format!("{} is limiting requests", line.host)) && told.text.contains(&format!("{} answered 429", line.host)), "{}", told.text);
    assert!(told.text.contains("(request req_written)") && !told.text.contains("OpenAI"), "{}", told.text);
    line.desk.fake.answer(Script::refused(429, &json!({"error": {"code": "insufficient_quota", "message": "No credit"}})));
    let told = line.send().unwrap_err();
    assert!(told.help.is_none() && told.text.contains(&format!("Ask whoever runs {} for more", line.host)), "{told:?}");

    let refused = line.desk.office.try_key(OTHER_KEY, Some(&line.base)).unwrap_err();
    assert!(refused.kind == Kind::KeyRefused && refused.text().contains(&format!("{} did not accept this API key", line.host)) && !refused.text().contains("platform.openai.com"), "{}", refused.text());

    let back = line.desk.office.keep_key(Some(&line.connection.id), "", KEY, None).unwrap();
    assert_eq!((back.host(), back.endpoint, line.account().service), (None, None, "OpenAI".to_owned()));
    assert!(line.desk.office.keep_key(None, "Plain", KEY, Some("http://models.example.com/v1")).is_err());
}

#[test]
fn a_service_without_responses_is_written_to_by_chat_completions() {
    let line = Elsewhere::new("gateway/v1", true);
    line.courier().find_models().unwrap();
    let request = request_for(&line.account());
    assert_eq!(line.courier().send(Order::Walkthrough(&request), &Flight::new()), Ok(Some(ARTICLE.to_owned())));
    assert_eq!(line.send(), Ok(ARTICLE.to_owned()));
    let generations = line.desk.fake.generations();
    assert_eq!(generations.iter().map(|made| (made.body["messages"].is_array(), made.status)).collect::<Vec<_>>(), [(true, 200); 2]);
    let wanted = json!({
        "model": "gpt-api",
        "messages": [{"role": "system", "content": request.instruction}, {"role": "user", "content": request.input}],
        "store": false,
        "stream": true,
        "max_completion_tokens": 64_000,
    });
    assert_eq!(generations[0].body, wanted);
    let messages = json!([{"role": "system", "content": request.instruction}, {"role": "user", "content": request.input}]);
    assert_eq!(generations[0].text, format!(r#"{{"model":"gpt-api","messages":{messages},"store":false,"stream":true,"max_completion_tokens":64000}}"#));
    assert_eq!(line.asked("/responses"), 1, "a missing route is remembered");

    let cut = [said("<p>Half"), stopped("length"), b"data: [DONE]\n\n".to_vec()].concat();
    line.desk.fake.answer(Script::streamed(vec![crate::acceptance::openai_mock::Act::Say(cut)]));
    let told = line.send().unwrap_err();
    assert!(told.text.contains("cut off") && told.text.contains(&format!("What {} had already written", line.host)), "{}", told.text);
}

#[test]
fn a_gateway_that_does_not_know_the_form_is_asked_again_without_it() {
    let schema = r#"{"type":"object","properties":{"note":{"type":"string"}},"required":["note"],"additionalProperties":false}"#;
    for (chat_only, unshaped) in [(true, Unshaped::Named), (true, Unshaped::Told), (true, Unshaped::Listed), (false, Unshaped::Listed)] {
        let line = Elsewhere::new("gateway/v1", chat_only);
        line.courier().find_models().unwrap();
        let (account, loan) = (line.account(), line.desk.office.lend(&line.connection.id).map_err(|trouble| trouble.text()).unwrap());
        let shape = Shape::Json { name: "note", schema };
        let asked = Asked { means: loan.means, bearer: loan.bearer(), model: account.model.as_ref().unwrap(), instruction: "Plan", input: "Changes", longest: 2_000, task: Task::Split, shape };
        let ask = || loan.service.generate(&asked, &crate::openai::generate::PATIENCE, &Flight::new());
        assert_eq!(ask(), Ok(ARTICLE.to_owned()));
        line.desk.fake.set(|stage| stage.unshaped = Some(unshaped));
        assert_eq!(ask(), Ok(ARTICLE.to_owned()), "{unshaped:?}");
        assert_eq!(ask(), Ok(ARTICLE.to_owned()));
        let generations = line.desk.fake.generations();
        assert_eq!(generations.iter().map(|made| made.status / 100).collect::<Vec<_>>(), [2, 4, 2, 2], "{unshaped:?}");
        let setting = |at: usize| ["text", "response_format"].map(|name| !generations[at].body[name].is_null());
        assert_eq!([0, 1, 2, 3].map(setting), [[!chat_only, chat_only], [!chat_only, chat_only], [false; 2], [false; 2]]);
        if chat_only {
            let end = format!(r#","max_completion_tokens":64000,"response_format":{{"type":"json_schema","json_schema":{{"name":"note","strict":true,"schema":{schema}}}}}}}"#);
            assert!(generations[0].text.ends_with(&end), "{}", generations[0].text);
        }
    }
}

#[test]
fn the_wrong_endpoint_says_so_before_and_after_saving() {
    let desk = Desk::new();
    let base = format!("{}nowhere/v1", desk.fake.base());
    desk.fake.set(|stage| stage.keys.insert(KEY.to_owned()));
    let told = desk.office.try_key(KEY, Some(&base)).unwrap().expect("a note about the list of models");
    assert!(told.text().contains("has no list of models at this endpoint") && told.text().contains("ends in /v1"), "{}", told.text());
    let connection = desk.office.keep_key(None, "Work", KEY, Some(&base)).unwrap();
    let directory = desk.repository("atlas");
    desk.office.assign(&directory, Some(&connection.id)).unwrap();
    let courier = Connected { office: desk.office.clone(), directory };
    courier.find_models().unwrap();
    let told = courier.send(Order::Walkthrough(&request_for(&courier.account().unwrap())), &Flight::new()).unwrap_err();
    assert!(told.help == Some(Help::Connection) && told.text.contains("has nothing at this endpoint that can write a walkthrough"), "{told:?}");
    assert!(desk.fake.generations().is_empty() && desk.fake.seen().iter().all(|seen| seen.path.starts_with("/nowhere/")));
}

#[test]
fn a_refused_key_is_found_out_before_the_changes_leave() {
    let line = Elsewhere::new("gateway/v1", false);
    line.courier().find_models().unwrap();
    line.desk.fake.set(|stage| stage.keys.clear());
    let told = line.send().unwrap_err();
    assert!(told.text.contains(&format!("{} did not accept this API key", line.host)), "{}", told.text);
    assert_eq!((line.desk.fake.generations().len(), line.desk.office.find(&line.connection.id).unwrap().health), (0, Health::Over));
}

#[test]
fn an_endpoint_changed_behind_its_back_is_never_used() {
    let line = Elsewhere::new("gateway/v1", false);
    line.desk.office.alter(&line.connection.id, |connection| connection.endpoint = Some("http://models.example.com/v1".to_owned())).unwrap();
    let trouble = line.desk.office.lend(&line.connection.id).err().unwrap();
    assert!(trouble.kind == Kind::Unsafe && trouble.text().contains("nothing was sent"), "{}", trouble.text());
    let before = line.desk.fake.seen().len();
    assert!(line.desk.office.models(&line.connection.id).is_err());
    assert_eq!(line.desk.fake.seen().len(), before);
}

#[test]
fn chat_chunks_become_the_article_or_say_why_not() {
    let whole = [chunk(&json!({"object": "chat.completion.chunk", "choices": []})), said("Höhen"), said("linien 🗺"), stopped("stop"), b"data: [DONE]\n\n".to_vec()].concat();
    for size in [1, 3, 64, usize::MAX] {
        let (end, writing) = heard(&whole, size, 100);
        assert_eq!((end, writing.words(), writing.begun()), (Some(End::Whole("Höhenlinien 🗺".to_owned())), 2, true), "{size}");
    }
    assert_eq!(heard(&[said("half"), stopped("length"), b"data: [DONE]\n\n".to_vec()].concat(), 5, 100).0, Some(End::Short("max_output_tokens".to_owned())));
    assert_eq!(heard(&[said("half"), stopped("content_filter"), b"data: [DONE]\n\n".to_vec()].concat(), 5, 100).0, Some(End::Short("content_filter".to_owned())));
    let declined = chunk(&json!({"choices": [{"index": 0, "delta": {"refusal": "I cannot."}, "finish_reason": "stop"}]}));
    assert_eq!(heard(&[declined, b"data: [DONE]\n\n".to_vec()].concat(), 7, 100).0, Some(End::Declined("I cannot.".to_owned())));
    assert!(matches!(heard(&chunk(&json!({"error": {"code": "server_error", "message": "Down"}})), 9, 100).0, Some(End::Failed(said)) if said.code.as_deref() == Some("server_error")));
    assert_eq!(heard(&said("a long, long answer"), 4, 5).0, Some(End::Long));
    assert_eq!(heard(b"data: {\"neither\": 1}\n\n", 4, 5).0, Some(End::Garbled("One event in it could not be read.".to_owned())));

    let (end, mut writing) = heard(&[said("no end mark"), stopped("stop")].concat(), 8, 100);
    assert_eq!((end, writing.closed()), (None, Some(End::Whole("no end mark".to_owned()))), "a finished answer counts once the stream closes");
    let (end, mut writing) = heard(&said("no reason"), 8, 100);
    assert_eq!((end, writing.closed()), (None, None), "an answer that never finished does not");
}

#[test]
fn refusals_from_another_service_send_people_there() {
    let model = Model { slug: "model-1".into(), name: "Model One".into() };
    let asked = Asked { means: Means::Key, bearer: KEY, model: &model, instruction: "", input: "", longest: 1, task: Task::Walkthrough, shape: Shape::Free };
    let elsewhere = |status: u16, code: &str| {
        let said = Said::read(status, &json!({"error": {"code": code, "message": "In its words"}}), Some("req_1".into()), &[]).by(Some("models.example.com"));
        refused(&asked, &said, None)
    };
    for (status, code, kind) in [
        (401, "invalid_api_key", Kind::KeyRefused),
        (401, "ip_not_authorized", Kind::Refused),
        (403, "missing_scope", Kind::Refused),
        (429, "insufficient_quota", Kind::Funds),
        (429, "project_spend_limit_exceeded", Kind::Spend),
        (404, "model_not_found", Kind::Model),
        (404, "not_found", Kind::Refused),
        (503, "server_is_overloaded", Kind::Busy),
    ] {
        let trouble = elsewhere(status, code);
        let text = trouble.text();
        assert!(trouble.kind == kind && !text.contains("OpenAI") && !text.contains("Open billing") && !text.contains("Open limits"), "{code}: {kind:?} {:?} {text}", trouble.kind);
        assert!(text.contains(&format!("models.example.com answered {status}, {code}")), "{text}");
    }
}
