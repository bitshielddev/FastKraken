use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    ffi::OsString,
    fs,
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
    thread,
    time::Duration,
};

pub(crate) const FLAG: &str = "--acceptance-pi";
pub(crate) const VERSION: &str = "1.5.2";
const TICK: Duration = Duration::from_millis(20);
const TOOL: &str = "mcp__fastkraken__";

struct Helper {
    child: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
    asked: u64,
}

struct Stage {
    folder: PathBuf,
    model: String,
    helper: Option<Helper>,
    talk: Vec<String>,
}

fn say(record: Value) {
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{record}").and_then(|()| out.flush());
}

impl Helper {
    fn start() -> Option<Self> {
        let servers: Value = serde_json::from_str(&fs::read_to_string(".pi/mcp.json").ok()?).ok()?;
        let server = &servers["mcpServers"]["fastkraken"];
        let mut command = Command::new(server["command"].as_str()?);
        command.args(server["args"].as_array()?.iter().filter_map(Value::as_str));
        command.envs(server["env"].as_object()?.iter().filter_map(|(name, value)| Some((name, value.as_str()?))));
        let mut child = command.stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().ok()?;
        let (input, output) = (child.stdin.take()?, BufReader::new(child.stdout.take()?));
        let mut helper = Self { child, input, output, asked: 0 };
        helper.request("initialize", json!({"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "pi", "version": VERSION}}))?;
        writeln!(helper.input, "{}", json!({"jsonrpc": "2.0", "method": "notifications/initialized"})).ok()?;
        Some(helper)
    }

    fn request(&mut self, method: &str, params: Value) -> Option<Value> {
        self.asked += 1;
        writeln!(self.input, "{}", json!({"jsonrpc": "2.0", "id": self.asked, "method": method, "params": params})).ok()?;
        self.input.flush().ok()?;
        let mut line = String::new();
        while self.output.read_line(&mut line).ok()? > 0 {
            let answer: Value = serde_json::from_str(&line).ok()?;
            if answer["id"] == self.asked {
                return Some(answer["result"].clone());
            }
            line.clear();
        }
        None
    }
}

impl Drop for Helper {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn sources(prompt: &str) -> BTreeMap<usize, Option<String>> {
    let (mut parts, mut at) = (BTreeMap::new(), None);
    for line in prompt.lines() {
        if let Some(number) = line.strip_prefix("PART ").and_then(|rest| rest.split(',').next()?.parse::<usize>().ok()) {
            at = Some(number);
            parts.entry(number).or_insert(None);
        } else if let (Some(at), Some((id, rest))) = (at, line.strip_prefix('[').and_then(|line| line.split_once("] "))) {
            let first: String = rest.split_once("line").map(|(_, rest)| rest.trim_start_matches(['s', ' ']).chars().take_while(char::is_ascii_digit).collect()).unwrap_or_default();
            if let Some(held @ None) = parts.get_mut(&at).filter(|_| !first.is_empty()) {
                *held = Some(format!("{id}#L{first}"));
            }
        }
    }
    parts
}

fn noted(prompt: &str) -> Option<String> {
    let line = prompt.lines().find(|line| line.starts_with("parts ") && line.contains("#L"))?;
    line.split_once(": ")?.1.split(", ").next().map(str::to_owned)
}

impl Stage {
    fn read(&self, name: &str) -> Option<String> {
        fs::read_to_string(self.folder.join(name)).ok()
    }

    fn call(&mut self, name: &str, given: Value) -> String {
        let usage = json!({"input": 1_200, "cacheRead": 300, "output": 40});
        say(json!({"type": "message_end", "message": {"role": "assistant", "stopReason": "toolUse", "usage": usage}}));
        let answer = self.helper.as_mut().and_then(|helper| helper.request("tools/call", json!({"name": name, "arguments": given}))).unwrap_or_default();
        say(json!({"type": "tool_execution_end", "toolName": format!("{TOOL}{name}")}));
        answer["content"][0]["text"].as_str().unwrap_or_default().to_owned()
    }

    fn check(&mut self, name: &str, given: Value) -> Option<u64> {
        let told = self.call(name, given);
        told.split_once("This is draft ")?.1.split(',').next()?.parse().ok()
    }

    fn act(&mut self, prompt: &str) -> Option<()> {
        if self.helper.is_none() {
            self.helper = Helper::start();
        }
        let tools = self.helper.as_mut()?.request("tools/list", json!({}))?;
        let has = |name: &str| tools["tools"].as_array().is_some_and(|tools| tools.iter().any(|tool| tool["name"] == name));
        let role = if has("hand_in_notes") { "reader" } else if has("submit_article") { "writer" } else { "reviewer" };
        let log = json!({"role": role, "model": self.model, "prompt": prompt, "turn": self.talk.len()});
        let mut file = fs::OpenOptions::new().create(true).append(true).open(self.folder.join("log")).ok()?;
        file.write_all(format!("{log}\n").as_bytes()).ok()?;
        while self.read("hold").is_some_and(|held| held.trim() == role) && std::os::unix::process::parent_id() != 1 {
            thread::sleep(TICK);
        }
        self.talk.push(prompt.to_owned());
        match role {
            "reader" => {
                let parts = sources(prompt);
                let (cited, bare): (Vec<_>, Vec<_>) = parts.iter().partition(|(_, source)| source.is_some());
                let ideas = json!([{"idea": "Every sheet is listed.", "told": "Each has a file of its own.", "weight": 3, "sources": cited.iter().filter_map(|(_, source)| source.as_ref()).collect::<Vec<_>>()}]);
                let over = json!([{"parts": bare.iter().map(|(part, _)| part).collect::<Vec<_>>(), "why": "Nothing to tell"}]);
                self.call("hand_in_notes", json!({"ideas": ideas, "passed_over": if bare.is_empty() { json!([]) } else { over }}));
            }
            "writer" if self.talk.len() == 1 => {
                let source = noted(prompt).or_else(|| sources(prompt).into_values().flatten().next())?;
                let article = format!(
                    "<article><header><h1>The sheets have names now</h1><p class=\"standfirst\">Each sheet can be found without opening it.</p></header><p>The change began with one message.<cite source=\"{source}\"></cite></p><section><h2>How a sheet is found</h2><p>Its name says where it lies.<cite source=\"{source}\"></cite></p></section></article>"
                );
                let draft = self.check("check_article", json!({"article": article}))?;
                self.call("submit_article", json!({"draft": draft}));
            }
            "writer" => {
                let draft = self.check("change_draft", json!({"draft": 1, "changes": [{"old": "Its name says where it lies.", "new": "Its name says where it lies, row before column."}]}))?;
                self.call("submit_article", json!({"draft": draft}));
            }
            _ => {
                self.call("read_part", json!({"number": 1}));
                self.call("report_findings", json!({"findings": [{"kind": "thin", "where": "How a sheet is found", "problem": "It does not say what comes first.", "parts": [1]}]}));
            }
        }
        Some(())
    }

    fn answer(&mut self, record: &Value) {
        let given = |data: Value| say(json!({"type": "response", "id": record["id"], "success": true, "data": data}));
        let model = |id: &str, name: &str| json!({"provider": "openai", "id": id, "name": name, "reasoning": true, "contextWindow": 272_000});
        match record["type"].as_str() {
            Some("get_state") => given(json!({"model": model("sheet-large", "Sheet Large")})),
            Some("get_available_models") if self.read("signed-out").is_some() => given(json!({"models": []})),
            Some("get_available_models") => given(json!({"models": [model("sheet-small", "Sheet Small"), model("sheet-large", "Sheet Large")]})),
            Some("prompt") => {
                given(Value::Null);
                match self.read("fail") {
                    Some(said) => say(json!({"type": "message_end", "message": {"role": "assistant", "stopReason": "error", "errorMessage": said.trim()}})),
                    None => drop(self.act(record["message"].as_str().unwrap_or_default())),
                }
                say(json!({"type": "agent_settled"}));
            }
            _ => given(Value::Null),
        }
    }
}

pub(crate) fn play(args: &[OsString]) -> i32 {
    let Some(folder) = args.first().map(PathBuf::from) else { return 2 };
    let args: Vec<String> = args[1..].iter().map(|arg| arg.to_string_lossy().into_owned()).collect();
    if args.first().is_some_and(|arg| arg == "--version") {
        println!("{VERSION}");
        return 0;
    }
    let model = args.iter().position(|arg| arg == "--model").and_then(|at| args.get(at + 1)).cloned().unwrap_or_default();
    let mut stage = Stage { folder, model, helper: None, talk: Vec::new() };
    for line in std::io::stdin().lines().map_while(std::result::Result::ok) {
        if let Ok(record) = serde_json::from_str(&line) {
            stage.answer(&record);
        }
    }
    0
}

pub(crate) fn install(bin: &Path, folder: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    fs::create_dir_all(bin)?;
    fs::create_dir_all(folder)?;
    let app = std::env::current_exe()?;
    let path = bin.join("pi");
    fs::write(&path, format!("#!/bin/sh\nexec '{}' {FLAG} '{}' \"$@\"\n", app.display(), folder.display()))?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o755))
}

pub(crate) fn pose(bin: &Path, folder: &Path, how: &str) -> std::io::Result<()> {
    if how == "absent" {
        return fs::create_dir_all(bin);
    }
    install(bin, folder)?;
    match how.split_once('=') {
        Some((name, text)) => fs::write(folder.join(name), text),
        None => Ok(()),
    }
}
