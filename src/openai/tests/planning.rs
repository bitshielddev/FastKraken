use super::*;
use crate::{
    acceptance::openai_mock::{Act, Script, Unshaped, started},
    openai::generate::SENDS,
    reader::{Account, Help, Order, Stage, Told},
    split::{answer, request::{FORM, Request}, request_for as split_for},
};

struct Planner {
    desk: Desk,
    directory: PathBuf,
    connection: Connection,
}

impl Planner {
    fn new(means: Means, path: Option<&str>, chat_only: bool) -> Self {
        let desk = Desk::new();
        desk.fake.set(|stage| {
            stage.keys.insert(KEY.to_owned());
            stage.chat_only = chat_only;
        });
        let endpoint = path.map(|path| format!("{}{path}", desk.fake.base()));
        let connection = match means {
            Means::Plan => desk.connected(),
            Means::Key => desk.office.keep_key(None, "Work", KEY, endpoint.as_deref()).unwrap(),
        };
        let directory = desk.repository("atlas");
        desk.office.assign(&directory, Some(&connection.id)).unwrap();
        desk.office.find_models(&connection.id).unwrap();
        Self { desk, directory, connection }
    }

    fn all() -> [Self; 4] {
        [
            Self::new(Means::Plan, None, false),
            Self::new(Means::Key, None, false),
            Self::new(Means::Key, Some("gateway/v1"), false),
            Self::new(Means::Key, Some("gateway/v1"), true),
        ]
    }

    fn courier(&self) -> Connected {
        Connected { office: self.desk.office.clone(), directory: self.directory.clone() }
    }

    fn account(&self) -> Account {
        self.courier().account().unwrap()
    }

    fn request(&self) -> Request {
        let request = split_for(&self.account());
        self.desk.fake.set(|stage| stage.article = halves(&request));
        request
    }

    fn send(&self, request: &Request, flight: &Flight) -> Result<String, Told> {
        self.courier().send(Order::Split(request), flight).map(Option::unwrap)
    }

    fn statuses(&self) -> Vec<u16> {
        self.desk.fake.generations().iter().map(|made| made.status).collect()
    }
}

fn halves(request: &Request) -> String {
    let names: Vec<String> = request.units().into_iter().map(|(name, _)| name).collect();
    let (first, second) = names.split_at(names.len() / 2);
    let commit = |summary: &str, units: &[String]| json!({"summary": summary, "body": "", "why": "It comes first.", "units": units});
    json!({"commits": [commit("Begin", first), commit("Finish “it” 日本語", second)]}).to_string()
}

#[test]
fn the_text_that_was_approved_is_what_leaves_on_every_way_out() {
    for (at, planner) in Planner::all().into_iter().enumerate() {
        let request = planner.request();
        let answered = planner.send(&request, &Flight::new()).unwrap();
        assert!(matches!(answer::read(&request, &answered), Ok(answer::Answer::Split(plan, _)) if plan.parts.len() == 2 && plan.unplaced.is_empty()), "{answered}");
        let generations = planner.desk.fake.generations();
        assert_eq!((generations.len(), generations[0].status), (1, 200));
        let slug = &request.identity.account().model.as_ref().unwrap().slug;
        let (instruction, input) = (json!(request.instruction), json!(request.input));
        let form = format!(r#""name":"split_plan","strict":true,"schema":{FORM}"#);
        let capped = if at == 0 { "" } else { r#","max_output_tokens":64000"# };
        let wanted = match at {
            3 => format!(r#"{{"model":"{slug}","messages":[{{"role":"system","content":{instruction}}},{{"role":"user","content":{input}}}],"store":false,"stream":true,"max_completion_tokens":64000,"response_format":{{"type":"json_schema","json_schema":{{{form}}}}}}}"#),
            _ => format!(r#"{{"model":"{slug}","instructions":{instruction},"input":[{{"role":"user","content":{input}}}],"store":false,"stream":true{capped},"text":{{"format":{{"type":"json_schema",{form}}}}}}}"#),
        };
        assert_eq!(generations[0].text, wanted);
    }
}

#[test]
fn a_form_that_is_refused_changes_nothing_else_that_is_sent() {
    for (planner, unshaped) in Planner::all().into_iter().zip([Unshaped::Plan, Unshaped::Named, Unshaped::Listed, Unshaped::Told]) {
        planner.desk.fake.set(|stage| stage.unshaped = Some(unshaped));
        let request = planner.request();
        for _ in 0..2 {
            assert!(answer::read(&request, &planner.send(&request, &Flight::new()).unwrap()).is_ok());
        }
        let generations = planner.desk.fake.generations();
        assert_eq!(generations.len(), 3, "{unshaped:?}");
        let mut first = generations[0].body.clone();
        first.as_object_mut().unwrap().retain(|name, _| !matches!(name.as_str(), "text" | "response_format"));
        assert!(generations[1].body == first && generations[2].text == generations[1].text, "{unshaped:?}");
    }
}

#[test]
fn a_renewed_sign_in_and_a_refused_form_together_send_three_times_at_most() {
    let planner = Planner::new(Means::Plan, None, false);
    let request = planner.request();
    planner.desk.fake.set(|stage| {
        stage.unshaped = Some(Unshaped::Plan);
        stage.end_access();
    });
    let flight = Flight::new();
    assert!(planner.send(&request, &flight).is_ok());
    assert_eq!((planner.statuses(), flight.sends()), (vec![401, 400, 200], SENDS));

    let planner = Planner::new(Means::Plan, None, false);
    let request = planner.request();
    let refusal = |status: u16, body: Value| planner.desk.fake.answer(Script::refused(status, &body));
    let formless = || json!({"error": {"code": "invalid_value", "param": "text.format", "message": "No"}});
    let doubted = || json!({"error": {"code": "invalid_token", "message": "No"}});
    refusal(400, formless());
    refusal(401, doubted());
    refusal(401, doubted());
    let flight = Flight::new();
    assert!(planner.send(&request, &flight).is_err());
    assert_eq!((planner.statuses(), flight.sends()), (vec![400, 401, 401], SENDS), "then it is over");
}

#[test]
fn a_failure_after_a_second_send_does_not_say_that_nothing_was_sent_again() {
    let formless = || Script::refused(400, &json!({"error": {"code": "invalid_value", "param": "text.format", "message": "No"}}));
    let cut = || Script::streamed([started("{\"commits\": ["), vec![Act::Cut]].concat());
    for (scripts, wanted) in [
        (vec![cut()], "Nothing was asked again by itself. Plan the split asks for a new one."),
        (vec![formless(), cut()], "The request was sent twice, because the first was turned away. Nothing more is sent until you choose Plan the split."),
        (vec![formless(), Script::streamed(started("{"))], "The request was sent twice, because the first was turned away. Nothing more is sent until you choose Plan the split."),
    ] {
        let planner = Planner::new(Means::Key, None, false);
        let request = planner.request();
        let sends = scripts.len();
        scripts.into_iter().for_each(|script| planner.desk.fake.answer(script));
        let told = planner.send(&request, &Flight::new()).unwrap_err().text;
        assert_eq!(planner.statuses().len(), sends);
        assert!(told.contains(wanted) && told.contains("asked again") == (sends == 1), "{told}");
    }
}

#[test]
fn a_page_hears_from_the_connection_that_the_form_was_refused_for_this_model() {
    for (planner, unshaped) in Planner::all().into_iter().zip([Unshaped::Plan, Unshaped::Named, Unshaped::Listed, Unshaped::Told]) {
        let request = planner.request();
        assert!(!planner.courier().offer().formless);
        planner.send(&request, &Flight::new()).unwrap();
        assert!(!planner.courier().offer().formless, "{unshaped:?}");
        planner.desk.fake.set(|stage| stage.unshaped = Some(unshaped));
        planner.send(&request, &Flight::new()).unwrap();
        assert!(planner.courier().offer().formless, "{unshaped:?}");
    }
}

#[test]
fn a_plan_is_never_asked_for_again_after_a_cut_a_wait_or_an_error() {
    let planner = Planner::new(Means::Key, None, false);
    let request = planner.request();
    let scripts = [
        Script::streamed([started("{\"commits\": ["), vec![Act::Cut]].concat()),
        Script::streamed(started("{\"commits\": [")),
        Script::refused(500, &json!({"error": {"code": "server_error", "message": "text.format"}})),
        Script::refused(429, &json!({"error": {"code": "rate_limit_exceeded", "message": "response_format"}})),
    ];
    for (count, script) in scripts.into_iter().enumerate() {
        planner.desk.fake.answer(script);
        let told = planner.send(&request, &Flight::new()).unwrap_err();
        assert!(!told.text.contains("alkthrough") && !told.text.contains("article"), "{}", told.text);
        assert_eq!(planner.statuses().len(), count + 1);
    }
}

#[test]
fn a_form_that_is_ignored_leaves_the_answer_to_be_read_as_it_is() {
    let planner = Planner::new(Means::Key, Some("gateway/v1"), true);
    let request = planner.request();
    let plan = halves(&request);
    planner.desk.fake.answer(Script::chat(&format!("```json\n{plan}\n```")));
    assert!(answer::read(&request, &planner.send(&request, &Flight::new()).unwrap()).is_ok());
    planner.desk.fake.answer(Script::chat("I would keep the tents apart."));
    let prose = planner.send(&request, &Flight::new()).unwrap();
    let told = answer::read(&request, &prose).unwrap_err().told(&prose);
    assert!(told.answer.as_deref() == Some("I would keep the tents apart.") && told.help == Some(Help::Model), "{told:?}");
    assert_eq!(planner.statuses(), [200, 200], "an answer that cannot be used is paid for and not asked for again");
}

#[test]
fn letting_go_of_a_plan_between_two_sends_stops_the_second() {
    let planner = Planner::new(Means::Key, None, false);
    let request = planner.request();
    planner.desk.fake.set(|stage| stage.paused = true);
    let refusal = json!({"error": {"code": "invalid_value", "param": "text.format", "message": "No"}}).to_string().into_bytes();
    planner.desk.fake.answer(Script { status: 400, kind: "application/json", heads: Vec::new(), acts: vec![Act::Hold, Act::Say(refusal)] });
    let (flight, courier) = (Flight::new(), planner.courier());
    let (leash, sent) = (flight.held(), flight.clone());
    let worker = thread::spawn(move || courier.send(Order::Split(&request), &sent));
    let until = Instant::now() + Duration::from_secs(5);
    while (flight.stage() != Stage::Waiting || planner.statuses().is_empty()) && Instant::now() < until {
        thread::sleep(Duration::from_millis(2));
    }
    drop(leash);
    planner.desk.fake.set(|stage| stage.paused = false);
    assert!(worker.join().unwrap().unwrap_err().text.starts_with("Planning the split was cancelled."));
    assert_eq!((planner.statuses(), flight.sends()), (vec![400], 1));
}

#[test]
fn a_connection_or_model_changed_after_approval_sends_no_plan() {
    let planner = Planner::new(Means::Key, None, false);
    let request = planner.request();
    planner.courier().pick(&Model { slug: "gpt-api-small".into(), name: "gpt-api-small".into() }).unwrap();
    assert_eq!(planner.send(&request, &Flight::new()).unwrap_err().text, "The model for this connection changed. Nothing was sent.");
    planner.desk.office.assign(&planner.directory, None).unwrap();
    assert!(planner.send(&request, &Flight::new()).unwrap_err().text.ends_with("Nothing was sent."));
    assert!(planner.statuses().is_empty() && planner.desk.office.find(&planner.connection.id).is_some());
}
