use super::{
    Change, Local,
    citing::Reference,
    crew::{Tool, Tools},
    leaf::{Leaf, PAGE, RECORDED},
    limits::Limits,
    local::Found,
    manifest::Mistake,
    material::{listed, plural, safe},
    request::Basis,
    secrets,
    vocabulary::SOURCE,
    walkthrough::Walkthrough,
};
use crate::repository::Run;
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    ops::Range,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard, atomic::AtomicBool},
};

const HITS: usize = 70;
const EACH: usize = 20;
const HIT: usize = 220;
const LINE: usize = 600;
const NAMED: usize = 60;
const EDGE: usize = 30;
const WHY: usize = 60;
const SAID: usize = 260;
const CITED: usize = 160;
const STUBBORN: usize = 3;
const FINDINGS: usize = 12;
const LOOKED: usize = 40;
const HIDDEN: &str = "(this line may hold a secret, so it is not shown)";

pub(super) struct Ground {
    pub(super) leaves: Vec<Leaf>,
    pub(super) basis: Basis,
    local: Local,
    ends: Change,
    closed: HashSet<PathBuf>,
    most: usize,
    owners: HashMap<String, usize>,
    seen: Mutex<Seen>,
}

type Seen = BTreeMap<usize, BTreeSet<usize>>;
pub(super) type Share = BTreeMap<usize, Range<usize>>;

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Idea {
    pub(super) idea: String,
    pub(super) told: String,
    pub(super) weight: u8,
    pub(super) sources: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Passed {
    pub(super) parts: Vec<usize>,
    pub(super) why: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Notes {
    pub(super) ideas: Vec<Idea>,
    #[serde(default)]
    pub(super) passed_over: Vec<Passed>,
    #[serde(skip)]
    pub(super) untold: BTreeSet<usize>,
    #[serde(skip)]
    pub(super) cut: BTreeSet<usize>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Finding {
    pub(super) kind: String,
    #[serde(rename = "where")]
    pub(super) place: String,
    pub(super) problem: String,
    #[serde(default)]
    pub(super) parts: Vec<usize>,
}

pub(super) struct Reader {
    ground: Arc<Ground>,
    share: Share,
    most: usize,
    opened: Mutex<Seen>,
    refused: Mutex<Refused>,
    taken: Mutex<Option<Notes>>,
}

#[derive(Default)]
struct Refused {
    times: usize,
    least: Option<(usize, usize)>,
}

struct Draft {
    text: String,
    clean: bool,
}

pub(super) struct Writer {
    ground: Arc<Ground>,
    opened: Mutex<Seen>,
    drafts: Mutex<Vec<Draft>>,
    taken: Mutex<Option<usize>>,
}

pub(super) struct Reviewer {
    ground: Arc<Ground>,
    looks: bool,
    opened: Mutex<Seen>,
    taken: Mutex<Option<Vec<Finding>>>,
}

type Said = Result<String, String>;

fn guard<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|held| held.into_inner())
}

fn read<T: DeserializeOwned>(given: &Value) -> Result<T, String> {
    serde_json::from_value(given.clone()).map_err(|error| format!("The arguments do not fit: {error}."))
}

fn object(properties: Value, required: &[&str]) -> Value {
    json!({"type": "object", "properties": properties, "required": required, "additionalProperties": false})
}

fn side() -> Value {
    json!({"type": "string", "enum": ["before", "after"], "default": "after"})
}

pub(super) fn numbers(numbers: &[usize]) -> String {
    let runs: Vec<&[usize]> = numbers.chunk_by(|a, b| a + 1 == *b).collect();
    let one = |run: &&[usize]| match run {
        [first, .., last] if run.len() > 2 => vec![format!("{first} to {last}")],
        few => few.iter().map(usize::to_string).collect(),
    };
    let mut told: Vec<String> = runs.iter().take(NAMED).flat_map(one).collect();
    let more: usize = runs.iter().skip(NAMED).map(|run| run.len()).sum();
    if more > 0 {
        told.push(format!("{more} more"));
    }
    listed(&told)
}

fn short(text: &str, most: usize) -> &str {
    &text[..text.floor_char_boundary(most)]
}

fn clipped(line: &str, most: usize) -> String {
    let near = short(line, most);
    if near.len() == line.len() { safe(line) } else { format!("{} (and {} more bytes)", safe(near), line.len() - near.len()) }
}

fn around(line: &str, text: &str) -> String {
    let line = line.trim();
    let at = line.find(text).unwrap_or(0);
    let from = if at + text.len() > HIT { line.floor_char_boundary(at.saturating_sub(HIT / 4)) } else { 0 };
    format!("{}{}", if from > 0 { "… " } else { "" }, clipped(&line[from..], HIT))
}

impl Notes {
    fn size(&self) -> usize {
        let ideas = self.ideas.iter().map(|idea| idea.idea.len() + idea.told.len() + idea.sources.iter().map(|source| source.len() + 2).sum::<usize>());
        ideas.chain(self.passed_over.iter().map(|passed| passed.why.len() + numbers(&passed.parts).len())).map(|size| size + EDGE).sum()
    }
}

impl Ground {
    pub(super) fn new(leaves: Vec<Leaf>, basis: Basis, local: Local, ends: Change, closed: HashSet<PathBuf>, limits: &Limits) -> Self {
        let owners = leaves.iter().enumerate().flat_map(|(at, leaf)| leaf.ids.iter().map(move |id| (id.clone(), at + 1))).collect();
        Self { leaves, basis, local, ends, closed, most: *limits.words.end(), owners, seen: Mutex::default() }
    }

    pub(super) fn leaf(&self, number: usize) -> Option<&Leaf> {
        self.leaves.get(number.checked_sub(1)?)
    }

    pub(super) fn opened(&self, number: usize, pages: impl IntoIterator<Item = usize>) {
        guard(&self.seen).entry(number).or_default().extend(pages);
    }

    pub(super) fn seen(&self, number: usize) -> usize {
        guard(&self.seen).get(&number).map_or(0, BTreeSet::len)
    }

    fn tools() -> Vec<Tool> {
        vec![
            Tool {
                name: "read_part",
                told: "Read one message or one changed file by its number in the list. A long one comes in pages. The text carries the source references and line numbers to cite. Call it several times at once to read several parts.",
                takes: object(json!({"number": {"type": "integer", "minimum": 1}, "page": {"type": "integer", "minimum": 1, "default": 1}}), &["number"]),
            },
            Tool {
                name: "read_file",
                told: "Read a file of the project, changed or not, as it is after these changes or as it was before them. For context only. Lines that may hold a secret are not shown.",
                takes: object(json!({"path": {"type": "string"}, "side": side(), "from_line": {"type": "integer", "minimum": 1, "default": 1}}), &["path"]),
            },
            Tool {
                name: "search",
                told: "Find the lines of the project that hold a text, exactly as written. Says which part a changed file is. Recorded data and lock files are searched only when path names them or their folder. Lines that may hold a secret, and files that are held back, are left out.",
                takes: object(json!({"text": {"type": "string"}, "side": side(), "path": {"type": "string", "description": "A file or folder to search in. All of the project when left out."}}), &["text"]),
            },
        ]
    }

    fn call(&self, name: &str, given: &Value, opened: &Mutex<Seen>) -> Option<Said> {
        Some(match name {
            "read_part" => self.read_part(given, opened),
            "read_file" => self.read_file(given),
            "search" => self.search(given),
            _ => return None,
        })
    }

    fn read_part(&self, given: &Value, opened: &Mutex<Seen>) -> Said {
        #[derive(Deserialize)]
        struct Asked {
            number: usize,
            page: Option<usize>,
        }
        let Asked { number, page } = read(given)?;
        let leaf = self.leaf(number).ok_or_else(|| format!("There is no part {number}. Parts are numbered 1 to {}.", self.leaves.len()))?;
        let page = page.unwrap_or(1).max(1) - 1;
        if page >= leaf.pages.len() {
            return Err(format!("Part {number} has {}.", plural(leaf.pages.len(), "page")));
        }
        guard(opened).entry(number).or_default().insert(page);
        Ok(leaf.shown(number, page..page + 1))
    }

    fn closed(&self, path: &Path) -> bool {
        self.closed.contains(path) || secrets::named(path)
    }

    fn at(&self, side: Option<&str>) -> (&str, &'static str) {
        if side == Some("before") { (&self.ends.from, "before") } else { (&self.ends.to, "after") }
    }

    fn covered(&self, commit: &str, path: &Path) -> Vec<bool> {
        let Ok(Found::File { contents, .. }) = self.local.file(commit, path) else { return Vec::new() };
        secrets::covered(&String::from_utf8_lossy(&contents.bytes).lines().collect::<Vec<_>>())
    }

    fn read_file(&self, given: &Value) -> Said {
        #[derive(Deserialize)]
        struct Asked {
            path: PathBuf,
            side: Option<String>,
            from_line: Option<usize>,
        }
        let Asked { path, side, from_line } = read(given)?;
        let ((commit, side), name) = (self.at(side.as_deref()), safe(&path.to_string_lossy()));
        if self.closed(&path) {
            return Err(format!("{name} may hold credentials, so it is not shown."));
        }
        let contents = match self.local.file(commit, &path) {
            Ok(Found::File { contents, .. }) => contents,
            Ok(_) => return Err(format!("{name} is not a text file {side} these changes.")),
            Err(_) => return Err(format!("{name} does not exist {side} these changes.")),
        };
        if contents.bytes.contains(&0) {
            return Err(format!("{name} is a binary file."));
        }
        let text = String::from_utf8_lossy(&contents.bytes);
        let lines: Vec<&str> = text.lines().collect();
        let covered = secrets::covered(&lines);
        let (mut told, mut at) = (String::new(), from_line.unwrap_or(1).max(1));
        while let Some(line) = lines.get(at - 1).filter(|_| told.len() + LINE < PAGE) {
            let line = if covered[at - 1] { HIDDEN.to_owned() } else { clipped(line, LINE) };
            told.push_str(&format!("{at} | {line}\n"));
            at += 1;
        }
        let more = if at <= lines.len() { format!(" There is more: read on from line {at}.") } else { String::new() };
        let cut = if contents.cut { " The file is larger than this and only its start can be read." } else { "" };
        Ok(format!("{name}, {side} these changes, {}.{cut}{more} For context only: cite lines through the references read_part gives.\n{told}", plural(lines.len(), "line")))
    }

    fn search(&self, given: &Value) -> Said {
        #[derive(Deserialize)]
        struct Asked {
            text: String,
            side: Option<String>,
            path: Option<String>,
        }
        let Asked { text, side, path } = read(given)?;
        if text.trim().is_empty() || text.contains(['\n', '\0']) {
            return Err("Give one line of text to look for.".to_owned());
        }
        let (commit, side) = self.at(side.as_deref());
        let path = path.as_deref().map(|path| path.trim_matches('/')).filter(|path| !path.is_empty());
        if let Some(path) = path {
            let name = safe(short(path, LINE));
            if self.closed(Path::new(path)) {
                return Err(format!("{name} may hold credentials, so it is not searched."));
            }
            let mut there = self.local.repository().command();
            there.args(["--no-optional-locks", "cat-file", "-e", &format!("{commit}:{path}")]);
            if !there.run().is_ok_and(|output| output.status.success()) {
                return Err(format!("There is no file or folder {name} {side} these changes. Leave path out to search all of the project."));
            }
        }
        let mut command = self.local.repository().command();
        command.args(["--no-optional-locks", "grep", "--null", "-n", "-I", "-F", "-m", &EACH.to_string(), "--no-color", "-e", &text, commit, "--"]);
        match path {
            Some(path) => command.arg(format!(":(top,literal){path}")),
            None => command.arg(":(top)").args(RECORDED.map(|ending| format!(":(top,exclude,glob)**/*{ending}"))),
        };
        let output = command.run().map_err(|error| format!("The search failed. {error}"))?;
        if !matches!(output.status.code(), Some(0 | 1)) {
            return Err("The search could not be made. Try another text.".to_owned());
        }
        let found = String::from_utf8_lossy(&output.stdout);
        let hits = found.lines().filter_map(|row| {
            let mut fields = row.strip_prefix(commit)?.strip_prefix(':')?.splitn(3, '\0');
            Some((Path::new(fields.next()?), fields.next()?, fields.next()?))
        });
        let mut keys: HashMap<&Path, Vec<bool>> = HashMap::new();
        let mut inside = |path, number: &str| {
            if keys.len() >= LOOKED && !keys.contains_key(path) {
                return true;
            }
            let covered = keys.entry(path).or_insert_with(|| self.covered(commit, path));
            number.parse::<usize>().ok().and_then(|number| covered.get(number.checked_sub(1)?).copied()).unwrap_or(true)
        };
        let hits: Vec<_> = hits.filter(|(path, number, line)| !self.closed(path) && secrets::written(line).is_none() && !(secrets::encoded(line) && inside(path, number))).collect();
        if hits.is_empty() {
            let left = if path.is_none() { " Recorded data and lock files were not searched." } else { "" };
            return Ok(format!("Nothing that can be shown holds that text {side} these changes.{left}"));
        }
        let mut parts: HashMap<&Path, Vec<usize>> = HashMap::new();
        for (at, path) in self.leaves.iter().enumerate().filter_map(|(at, leaf)| Some((at, leaf.path()?))) {
            parts.entry(path).or_default().push(at + 1);
        }
        let one = |(path, number, line): &(&Path, &str, &str)| {
            let part = parts.get(path).map(|parts| format!("   [part{} {}]", if parts.len() > 1 { "s" } else { "" }, numbers(parts))).unwrap_or_default();
            format!("{}:{number}: {}{part}\n", safe(&path.to_string_lossy()), around(line, &text))
        };
        let (mut told, mut shown) = (String::new(), 0);
        for hit in hits.iter().take(HITS).map(one) {
            if told.len() + hit.len() > PAGE {
                break;
            }
            told.push_str(&hit);
            shown += 1;
        }
        let more = hits.len() - shown;
        if more > 0 {
            told.push_str(&format!("({} not shown. Look for something narrower.)\n", plural(more, "more line")));
        }
        let mut held: BTreeMap<&Path, usize> = BTreeMap::new();
        hits.iter().for_each(|(path, ..)| *held.entry(path).or_default() += 1);
        let full: Vec<String> = held.iter().filter(|(_, count)| **count >= EACH).map(|(path, _)| safe(&path.to_string_lossy())).collect();
        if !full.is_empty() {
            told.push_str(&format!("(Only the first {EACH} lines of a file are looked up, so there can be more in {}.)\n", listed(&full[..full.len().min(5)])));
        }
        Ok(told)
    }

    fn owner(&self, written: &str) -> Result<usize, String> {
        let written = written.trim().trim_start_matches(SOURCE);
        let told = |mistake: Mistake| format!("{} {}", safe(short(written, 60)), wrong(mistake));
        let reference = Reference::read(&format!("{SOURCE}{written}")).filter(|reference| reference.whole).ok_or_else(|| told(Mistake::Misspelled))?;
        self.basis.manifest.cite(&reference.id, reference.lines).map_err(told)?;
        self.owners.get(&reference.id).copied().ok_or_else(|| told(Mistake::Unknown))
    }

    pub(super) fn parts_of(&self, idea: &Idea) -> BTreeSet<usize> {
        idea.sources.iter().filter_map(|source| self.owner(source).ok()).collect()
    }

    pub(super) fn article(&self, text: &str) -> Result<Walkthrough, super::walkthrough::Fault> {
        Walkthrough::read(&self.local, text, &self.basis, &AtomicBool::new(false))
    }

    pub(super) fn finished(&self, text: &str) -> Result<Walkthrough, super::walkthrough::Fault> {
        Walkthrough::read(&self.local, text, &Basis { quiet: false, ..self.basis.clone() }, &AtomicBool::new(false))
    }
}

fn wrong(mistake: Mistake) -> &'static str {
    match mistake {
        Mistake::Misspelled => "is not written like a reference. Write REFERENCE#L10-L24.",
        Mistake::Unknown => "names a reference that does not exist.",
        Mistake::Beyond => "names lines that the reference does not cover.",
    }
}

fn unknown(name: &str) -> Said {
    Err(format!("There is no tool called {name}."))
}

impl Reader {
    pub(super) fn new(ground: Arc<Ground>, share: Share, most: usize) -> Self {
        Self { ground, share, most, opened: Mutex::default(), refused: Mutex::default(), taken: Mutex::default() }
    }

    pub(super) fn notes(&self) -> Option<Notes> {
        guard(&self.taken).clone()
    }

    fn unopened(&self, part: usize, given: &Range<usize>) -> Vec<usize> {
        let Some(leaf) = self.ground.leaf(part).filter(|leaf| leaf.recorded) else { return Vec::new() };
        let opened = guard(&self.opened).get(&part).cloned().unwrap_or_default();
        (given.end..leaf.pages.len()).filter(|page| !opened.contains(page)).map(|page| page + 1).collect()
    }

    fn untold(&self, notes: &Notes) -> BTreeSet<usize> {
        let passed = notes.passed_over.iter().flat_map(|passed| passed.parts.iter().copied());
        let told: BTreeSet<usize> = notes.ideas.iter().flat_map(|idea| self.ground.parts_of(idea)).chain(passed).collect();
        self.share.keys().copied().filter(|part| !told.contains(part)).collect()
    }

    fn hand_in(&self, given: &Value) -> Said {
        let mut notes: Notes = read(given)?;
        let ground = &self.ground;
        let passed: BTreeSet<usize> = notes.passed_over.iter().flat_map(|passed| passed.parts.iter().copied()).collect();
        let mut wrong: Vec<String> = notes.ideas.iter().flat_map(|idea| &idea.sources).filter_map(|source| ground.owner(source).err()).collect();
        let missing: Vec<usize> = self.untold(&notes).into_iter().collect();
        let mut count = wrong.len() + missing.len();
        if !missing.is_empty() {
            wrong.insert(0, format!("Your share also holds parts {}. Cite each in an idea, or name it in passed_over and say why.", numbers(&missing)));
        }
        for (part, given) in self.share.iter().filter(|(part, _)| !passed.contains(part)) {
            let unopened = self.unopened(*part, given);
            if !unopened.is_empty() {
                count += 1;
                wrong.push(format!("Part {part} has pages you have not opened: {}. Read them, or name the part in passed_over and say what the rest holds.", numbers(&unopened)));
            }
        }
        let size = notes.size();
        if size > self.most {
            count += 1;
            wrong.push(format!("The notes are {size} bytes long with their references, and {} is the most. Tell the lighter ideas in fewer words, cite only the lines that bear them out, and pass over in one entry what is alike.", self.most));
        }
        let mut refused = guard(&self.refused);
        if count > 0 {
            let (few, small) = refused.least.unwrap_or((usize::MAX, usize::MAX));
            let better = count < few || (size > self.most && size < small - small / 10);
            refused.least = Some((few.min(count), if size > self.most { small.min(size) } else { small }));
            if better || refused.times < STUBBORN {
                refused.times += usize::from(!better);
                return Err(format!("The notes were not taken.\n{}", wrong.into_iter().take(NAMED).collect::<Vec<_>>().join("\n")));
            }
        }
        notes.ideas.iter_mut().for_each(|idea| idea.sources.retain(|source| ground.owner(source).is_ok()));
        notes.ideas.sort_by_key(|idea| std::cmp::Reverse(idea.weight));
        notes.untold = self.untold(&notes);
        if notes.size() > self.most {
            notes.passed_over.iter_mut().for_each(|passed| passed.why = short(&passed.why, WHY).to_owned());
        }
        while notes.size() > self.most && notes.ideas.len() > 1 {
            notes.ideas.pop();
        }
        while notes.size() > self.most && notes.passed_over.pop().is_some() {}
        notes.cut = self.untold(&notes).difference(&notes.untold).copied().collect();
        for (part, given) in self.share.iter().filter(|(part, _)| !notes.untold.contains(part) && !notes.cut.contains(part)) {
            ground.opened(*part, given.clone());
            ground.opened(*part, guard(&self.opened).get(part).cloned().unwrap_or_default());
        }
        *guard(&self.taken) = Some(notes);
        Ok("Taken. You are done.".to_owned())
    }
}

impl Tools for Reader {
    fn offered(&self) -> Vec<Tool> {
        let text = |told: &str| json!({"type": "string", "description": told});
        let idea = object(
            json!({
                "idea": text("What is different now, in one plain sentence."),
                "told": text("How it works, what it was before, and why where the material says so. Names, numbers and limits exactly as the code has them. Two to six sentences."),
                "weight": {"type": "integer", "minimum": 1, "maximum": 3, "description": "3 when a returning developer would be surprised without it, 1 when it is a detail."},
                "sources": {"type": "array", "minItems": 1, "items": {"type": "string"}, "description": "References with lines, such as REFERENCE#L10-L24."},
            }),
            &["idea", "told", "weight", "sources"],
        );
        let passed = object(json!({"parts": {"type": "array", "items": {"type": "integer"}}, "why": text("What they hold, in a few words.")}), &["parts", "why"]);
        let mut tools = Ground::tools();
        tools.push(Tool {
            name: "hand_in_notes",
            told: "Hand in your notes, once, when you have read your whole share. Every part of your share is either cited in an idea or named in passed_over.",
            takes: object(json!({"ideas": {"type": "array", "items": idea}, "passed_over": {"type": "array", "items": passed}}), &["ideas", "passed_over"]),
        });
        tools
    }

    fn call(&self, name: &str, given: &Value) -> Said {
        match name {
            "hand_in_notes" => self.hand_in(given),
            _ => self.ground.call(name, given, &self.opened).unwrap_or_else(|| unknown(name)),
        }
    }

    fn settled(&self) -> bool {
        guard(&self.taken).is_some()
    }

    fn begin(&self) {
        guard(&self.opened).clear();
        *guard(&self.refused) = Refused::default();
    }
}

fn claimed(told: &Walkthrough) -> String {
    let claims = told.claims();
    let mut each = Vec::new();
    for (most, length) in [(8, SAID), (6, SAID), (4, SAID), (3, SAID), (2, SAID), (1, SAID), (1, SAID / 2)] {
        let one = |claim: &super::walkthrough::Claim| {
            let from = claim.said.len().saturating_sub(length);
            let said = &claim.said[claim.said.ceil_char_boundary(from)..];
            let unshown = claim.unshown + claim.lines.len().saturating_sub(most);
            let more = if unshown > 0 { format!("  ({})\n", plural(unshown, "more line")) } else { String::new() };
            let lines: String = claim.lines.iter().take(most).map(|line| format!("  {}\n", short(line, CITED))).collect();
            format!("“{said}”\n  {}\n{lines}{more}", claim.label)
        };
        each = claims.iter().map(one).collect::<Vec<_>>();
        if each.iter().map(|claim| claim.len() + 1).sum::<usize>() < PAGE {
            return each.join("\n");
        }
    }
    let mut size = 0;
    let fit = each.iter().take_while(|claim| { size += claim.len() + 1; size < PAGE }).count();
    format!("{}\n(The last {} do not fit here. Compare them with their lines yourself, with read_part.)", each[..fit].join("\n"), plural(each.len() - fit, "claim"))
}

impl Writer {
    pub(super) fn new(ground: Arc<Ground>) -> Self {
        Self { ground, opened: Mutex::default(), drafts: Mutex::default(), taken: Mutex::default() }
    }

    pub(super) fn count(&self) {
        guard(&self.opened).iter().for_each(|(part, pages)| self.ground.opened(*part, pages.iter().copied()));
    }

    pub(super) fn again(&self) {
        *guard(&self.taken) = None;
    }

    pub(super) fn draft(&self) -> Option<(usize, String)> {
        let drafts = guard(&self.drafts);
        let at = guard(&self.taken).or_else(|| drafts.iter().rposition(|draft| draft.clean).map(|at| at + 1))?;
        Some((at, drafts.get(at - 1)?.text.clone()))
    }

    fn check(&self, text: String) -> Said {
        let read = self.ground.article(&text);
        let (clean, mut told) = match &read {
            Err(fault) => (false, fault.text()),
            Ok(told) => {
                let mut wrong: Vec<String> = told.strays().iter().map(|(written, mistake)| format!("{} {}", safe(short(written.trim_start_matches(SOURCE), 60)), wrong(*mistake))).collect();
                if told.cut {
                    wrong.push("The article is too long, and its end is thrown away.".to_owned());
                }
                let (length, most) = (told.length(), self.ground.most);
                if length > most + most / 10 {
                    wrong.push(format!("The article has {length} words, and {most} is the most. Leave out what matters least instead of pressing it together."));
                }
                (wrong.is_empty(), if wrong.is_empty() { format!("The article has {} and {} words.", plural(told.sections.len(), "section"), told.length()) } else { wrong.join("\n") })
            }
        };
        let mut drafts = guard(&self.drafts);
        drafts.push(Draft { text, clean });
        let number = drafts.len();
        if let (true, Ok(read)) = (clean, &read) {
            told.push_str(&format!(
                " This is draft {number}, and it is clean.\n\nThe citations hold. Whether the lines bear out what you wrote is yours to judge. Here is each claim beside the start of the lines it cites. Where the lines do not say it, correct the claim or cite better lines, then check again. When every claim stands, hand in the draft by its number.\n\n{}",
                claimed(read)
            ));
            return Ok(told);
        }
        Ok(format!("Draft {number} is not clean.\n{told}\nMend it with change_draft, or check a new article."))
    }

    fn change(&self, given: &Value) -> Said {
        #[derive(Deserialize)]
        struct Swap {
            old: String,
            new: String,
        }
        #[derive(Deserialize)]
        struct Asked {
            draft: usize,
            changes: Vec<Swap>,
        }
        let Asked { draft, changes } = read(given)?;
        let held = draft.checked_sub(1).and_then(|at| guard(&self.drafts).get(at).map(|draft| draft.text.clone()));
        let mut text = held.ok_or_else(|| format!("There is no draft {draft}."))?;
        for (at, Swap { old, new }) in changes.iter().enumerate() {
            match text.matches(old.as_str()).count() {
                _ if old.is_empty() => return Err(format!("Change {} has no old text. Nothing was changed.", at + 1)),
                1 => text = text.replacen(old.as_str(), new, 1),
                0 => return Err(format!("The old text of change {} is not in draft {draft}. Nothing was changed.", at + 1)),
                count => return Err(format!("The old text of change {} is in draft {draft} {count} times. Give more of it. Nothing was changed.", at + 1)),
            }
        }
        self.check(text)
    }

    fn submit(&self, given: &Value) -> Said {
        #[derive(Deserialize)]
        struct Asked {
            draft: usize,
        }
        let Asked { draft } = read(given)?;
        let drafts = guard(&self.drafts);
        let clean: Vec<usize> = drafts.iter().enumerate().filter(|(_, draft)| draft.clean).map(|(at, _)| at + 1).collect();
        if !clean.contains(&draft) {
            let which = if clean.is_empty() { "There is none yet.".to_owned() } else { format!("Clean drafts: {}.", numbers(&clean)) };
            return Err(format!("Draft {draft} was not found clean. {which}"));
        }
        *guard(&self.taken) = Some(draft);
        Ok(format!("Taken: draft {draft}."))
    }
}

impl Tools for Writer {
    fn offered(&self) -> Vec<Tool> {
        let swap = object(json!({"old": {"type": "string", "description": "Text of the draft, exactly as written and found once."}, "new": {"type": "string"}}), &["old", "new"]);
        let number = json!({"type": "integer", "minimum": 1});
        let mut tools = Ground::tools();
        tools.extend([
            Tool {
                name: "check_article",
                told: "Check a new article the way FastKraken will. Says what cannot be shown and which citations do not hold, and gives the draft a number. For a clean draft it shows every claim beside the lines it cites.",
                takes: object(json!({"article": {"type": "string"}}), &["article"]),
            },
            Tool {
                name: "change_draft",
                told: "Change passages of a draft without sending all of it again. The result is a new draft with its own number, checked like check_article does.",
                takes: object(json!({"draft": number, "changes": {"type": "array", "minItems": 1, "items": swap}}), &["draft", "changes"]),
            },
            Tool {
                name: "submit_article",
                told: "Hand in a clean draft by its number. Do not send the article again.",
                takes: object(json!({"draft": number}), &["draft"]),
            },
        ]);
        tools
    }

    fn call(&self, name: &str, given: &Value) -> Said {
        match name {
            "check_article" => {
                #[derive(Deserialize)]
                struct Asked {
                    article: String,
                }
                self.check(read::<Asked>(given)?.article)
            }
            "change_draft" => self.change(given),
            "submit_article" => self.submit(given),
            _ => self.ground.call(name, given, &self.opened).unwrap_or_else(|| unknown(name)),
        }
    }

    fn settled(&self) -> bool {
        guard(&self.taken).is_some()
    }

    fn begin(&self) {
        guard(&self.opened).clear();
    }
}

impl Reviewer {
    pub(super) fn new(ground: Arc<Ground>, looks: bool) -> Self {
        Self { ground, looks, opened: Mutex::default(), taken: Mutex::default() }
    }

    pub(super) fn findings(&self) -> Option<Vec<Finding>> {
        guard(&self.taken).clone()
    }
}

impl Tools for Reviewer {
    fn offered(&self) -> Vec<Tool> {
        let finding = object(
            json!({
                "kind": {"type": "string", "enum": ["wrong", "unsupported", "missing", "thin", "unclear"]},
                "where": {"type": "string", "description": "The sentence or section it is about."},
                "problem": {"type": "string", "description": "What is the matter, and what the code says instead."},
                "parts": {"type": "array", "items": {"type": "integer"}, "description": "The numbers of the parts that settle it."},
            }),
            &["kind", "where", "problem", "parts"],
        );
        let mut tools = Ground::tools();
        tools.push(Tool {
            name: "report_findings",
            told: "Report what you found, most important first, twelve at most. Call it once, when you are done. An empty list says the article is good as it is.",
            takes: object(json!({"findings": {"type": "array", "maxItems": FINDINGS, "items": finding}}), &["findings"]),
        });
        tools
    }

    fn call(&self, name: &str, given: &Value) -> Said {
        match name {
            "report_findings" => {
                #[derive(Deserialize)]
                struct Asked {
                    findings: Vec<Finding>,
                }
                let mut findings = read::<Asked>(given)?.findings;
                if self.looks && guard(&self.opened).is_empty() {
                    return Err("You have not opened a part yet, so there is nothing the article was compared with. Open the parts behind the claims that matter most, then report.".to_owned());
                }
                findings.truncate(FINDINGS);
                *guard(&self.taken) = Some(findings);
                Ok("Taken. You are done.".to_owned())
            }
            _ => self.ground.call(name, given, &self.opened).unwrap_or_else(|| unknown(name)),
        }
    }

    fn settled(&self) -> bool {
        guard(&self.taken).is_some()
    }

    fn begin(&self) {
        guard(&self.opened).clear();
    }
}
