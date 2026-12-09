use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::{self, BufRead, BufReader, Read, Write},
    net::{SocketAddr, TcpListener, TcpStream},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::Duration,
};

pub(super) const TOKEN: &str = "hosting-replay-token";

#[derive(Clone, Debug)]
pub(super) struct Asked {
    pub(super) path: String,
    pub(super) since: Option<String>,
    pub(super) status: u16,
}

#[derive(Default)]
pub(super) struct Hosted {
    pub(super) open: BTreeMap<String, Vec<Value>>,
    pub(super) closed: BTreeMap<String, Vec<Value>>,
    pub(super) checks: BTreeMap<String, Vec<Value>>,
    pub(super) commits: BTreeMap<String, Vec<Value>>,
    pub(super) denied_pulls: BTreeSet<String>,
    pub(super) denied_checks: BTreeSet<String>,
    pub(super) user: Option<(u64, String)>,
    pub(super) installations: Vec<Installed>,
    pub(super) repositories: BTreeMap<String, Value>,
    pub(super) graphql: BTreeMap<String, Value>,
    queries: Vec<Value>,
    version: u64,
    pub(super) asked: Vec<Asked>,
}

pub(super) struct Installed {
    pub(super) id: u64,
    pub(super) owner: String,
    pub(super) repositories: Vec<Value>,
}

pub(super) fn listed(full_name: &str, private: bool, pushed: &str) -> Value {
    json!({"full_name": full_name, "private": private, "pushed_at": pushed})
}

pub(super) fn repository(full_name: &str, parent: Option<&str>) -> Value {
    match parent {
        Some(parent) => json!({"full_name": full_name, "private": false, "fork": true, "parent": {"full_name": parent}}),
        None => json!({"full_name": full_name, "private": false, "fork": false}),
    }
}

pub(super) struct Hosting {
    address: SocketAddr,
    state: Arc<Mutex<Hosted>>,
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

pub(super) struct Pull<'a> {
    pub(super) number: u64,
    pub(super) title: &'a str,
    pub(super) author: &'a str,
    pub(super) head: &'a str,
    pub(super) sha: &'a str,
    pub(super) repo: &'a str,
    pub(super) state: &'a str,
}

impl Pull<'_> {
    pub(super) fn json(&self) -> Value {
        let (state, draft, merged) = match self.state {
            "draft" => ("open", true, None),
            "merged" => ("closed", false, Some("2026-11-20T10:00:00Z")),
            "closed" => ("closed", false, None),
            _ => ("open", false, None),
        };
        json!({
            "number": self.number,
            "title": self.title,
            "state": state,
            "draft": draft,
            "merged_at": merged,
            "user": {"login": self.author},
            "head": {"ref": self.head, "sha": self.sha, "repo": {"full_name": self.repo}},
            "base": {"ref": "trunk"},
            "html_url": format!("https://github.com/cedar/badge-trail/pull/{}", self.number),
        })
    }
}

pub(super) fn run(name: &str, status: &str, conclusion: Option<&str>) -> Value {
    json!({"name": name, "status": status, "conclusion": conclusion})
}

impl Hosting {
    pub(super) fn start() -> io::Result<Self> {
        let listener = TcpListener::bind(("127.0.0.1", 0))?;
        let address = listener.local_addr()?;
        let state = Arc::new(Mutex::new(Hosted::default()));
        let stop = Arc::new(AtomicBool::new(false));
        let (worker_stop, worker_state) = (stop.clone(), state.clone());
        let worker = thread::Builder::new().name("hosting-replay".into()).spawn(move || {
            for stream in listener.incoming() {
                if worker_stop.load(Ordering::Acquire) {
                    break;
                }
                let Ok(stream) = stream else { break };
                let _ = handle(stream, &worker_state);
            }
        })?;
        Ok(Self { address, state, stop, worker: Some(worker) })
    }

    pub(super) fn base(&self) -> String {
        format!("http://{}/", self.address)
    }

    pub(super) fn change(&self, change: impl FnOnce(&mut Hosted)) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        change(&mut state);
        state.version += 1;
    }

    pub(super) fn asked(&self) -> Vec<Asked> {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).asked.clone()
    }

    pub(super) fn graphql_queries(&self) -> Vec<Value> {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).queries.clone()
    }
}

impl Drop for Hosting {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        let _ = TcpStream::connect(self.address);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

fn handle(mut stream: TcpStream, state: &Mutex<Hosted>) -> io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(2)))?;
    stream.set_write_timeout(Some(Duration::from_secs(2)))?;
    let mut reader = BufReader::new((&stream).take(128 * 1024));
    let mut first = String::new();
    reader.read_line(&mut first)?;
    let (mut authorized, mut since, mut length) = (false, None, None);
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line)? == 0 {
            return Ok(());
        }
        if line == "\r\n" {
            break;
        }
        if let Some((key, value)) = line.trim_end().split_once(':') {
            if key.eq_ignore_ascii_case("authorization") {
                authorized = value.trim() == format!("Bearer {TOKEN}");
            }
            if key.eq_ignore_ascii_case("if-none-match") {
                since = Some(value.trim().to_owned());
            }
            if key.eq_ignore_ascii_case("content-length") {
                length = value.trim().parse::<usize>().ok();
            }
        }
    }
    let mut parts = first.split_ascii_whitespace();
    let (method, path) = (parts.next().unwrap_or_default().to_owned(), parts.next().unwrap_or_default().to_owned());
    let query = if authorized && method == "POST" && path == "/graphql" {
        if let Some(length) = length.filter(|length| *length <= 64 * 1024) {
            let mut body = vec![0; length];
            reader.read_exact(&mut body)?;
            serde_json::from_slice::<Value>(&body).ok()
        } else {
            None
        }
    } else {
        None
    };
    let mut state = state.lock().unwrap_or_else(|e| e.into_inner());
    let etag = format!("\"replay-{}\"", state.version);
    let (status, body) = if !authorized {
        (401, json!({"message": "Bad credentials"}))
    } else if method == "POST" && path == "/graphql" {
        match query {
            Some(query) => {
                let reply = graphql(&state, &query);
                state.queries.push(query);
                reply
            }
            None => (400, json!({"message": "Missing GraphQL request"})),
        }
    } else if method != "GET" {
        (404, json!({}))
    } else {
        route(&state, &path)
    };
    let (status, body) = match (status, &since) {
        (200, Some(since)) if *since == etag => (304, Value::Null),
        found => (found.0, body),
    };
    state.asked.push(Asked { path, since, status });
    drop(state);
    let body = if status == 304 { String::new() } else { body.to_string() };
    write!(
        stream,
        "HTTP/1.1 {status} Replay\r\nContent-Type: application/json\r\nETag: {etag}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
}

fn graphql(state: &Hosted, query: &Value) -> (u16, Value) {
    let Some(variables) = query["variables"].as_object() else {
        return (400, json!({"message": "Missing GraphQL variables"}));
    };
    let mut data = serde_json::Map::new();
    for (key, owner) in variables {
        let Some((index, owner)) = key.strip_prefix("owner").and_then(|index| index.parse::<usize>().ok()).zip(owner.as_str()) else { continue };
        let Some(name) = variables.get(&format!("name{index}")).and_then(Value::as_str) else { continue };
        let repository = format!("{owner}/{name}").to_ascii_lowercase();
        data.insert(format!("r{index}"), state.graphql.get(&repository).cloned().unwrap_or(Value::Null));
    }
    data.insert("rateLimit".to_owned(), json!({"cost": 1, "remaining": 4999, "resetAt": "2027-01-16T09:00:00Z"}));
    (200, json!({"data": data}))
}

fn route(state: &Hosted, path: &str) -> (u16, Value) {
    let missing = (404, json!({"message": "Not Found"}));
    if path == "/user" {
        return state.user.as_ref().map_or(missing, |(id, login)| (200, json!({"id": id, "login": login})));
    }
    if let Some(page) = path.strip_prefix("/user/installations?per_page=100&page=") {
        let installations: Vec<Value> = state
            .installations
            .iter()
            .filter(|_| page == "1")
            .map(|install| {
                json!({"id": install.id, "account": {"login": install.owner, "id": install.id, "type": "Organization"}, "permissions": {"contents": "write"}, "suspended_at": null})
            })
            .collect();
        return (200, json!({"installations": installations}));
    }
    if let Some((id, page)) = path.strip_prefix("/user/installations/").and_then(|rest| rest.split_once("/repositories?per_page=100&page=")) {
        let Some(install) = state.installations.iter().find(|install| install.id.to_string() == id) else { return missing };
        let repositories = if page == "1" { install.repositories.clone() } else { Vec::new() };
        return (200, json!({"total_count": install.repositories.len(), "repositories": repositories}));
    }
    let Some(rest) = path.strip_prefix("/repos/") else { return (404, json!({})) };
    let mut parts = rest.splitn(3, '/');
    let (Some(owner), Some(name)) = (parts.next(), parts.next()) else { return (404, json!({})) };
    let repo = format!("{owner}/{name}").to_ascii_lowercase();
    let Some(tail) = parts.next() else {
        return state.repositories.get(&repo).map_or(missing, |record| (200, record.clone()));
    };
    let denied = json!({"message": "Resource not accessible by integration"});
    if tail == "pulls?state=open&per_page=100" || tail == "pulls?state=closed&sort=updated&direction=desc&per_page=50" {
        if state.denied_pulls.contains(&repo) {
            return (403, denied);
        }
        let listed = if tail.contains("state=open") { &state.open } else { &state.closed };
        return (200, Value::Array(listed.get(&repo).cloned().unwrap_or_default()));
    }
    if tail == "commits?per_page=100" {
        return (200, Value::Array(state.commits.get(&repo).cloned().unwrap_or_default()));
    }
    if let Some(sha) = tail.strip_prefix("commits/").and_then(|rest| rest.strip_suffix("/check-runs?per_page=100")) {
        if state.denied_checks.contains(&repo) {
            return (403, denied);
        }
        let runs = state.checks.get(sha).cloned().unwrap_or_default();
        return (200, json!({"total_count": runs.len(), "check_runs": runs}));
    }
    (404, json!({}))
}
