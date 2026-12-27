use super::{
    Result, commits, configured, listed,
    plan::{Part, STALE, fits},
    reading,
    units::{Change, Cut, File, Id, Kind, woven},
    writing,
};
use crate::{
    notice,
    operation::with_input,
    repository::{Repository, checked, checked_recording_failure, validate_oid},
    rewrite::same_tree,
};
use std::{
    collections::{BTreeSet, HashMap, HashSet},
    ffi::OsStr,
    fs,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};

const FOLDER: &str = "fastkraken-split-";
const FORGOTTEN: Duration = Duration::from_secs(24 * 60 * 60);

const SCRATCH: &[&str] = &[
    "-c",
    "core.splitIndex=false",
    "-c",
    "core.fsmonitor=false",
    "-c",
    "core.untrackedCache=false",
    "-c",
    "index.sparse=false",
];

enum Content {
    Known(String),
    Woven(Vec<u8>),
}

struct Held {
    path: PathBuf,
    mode: String,
    content: Content,
}

fn held(file: &File, taken: &HashSet<Id>) -> Option<Held> {
    let old = || Held { path: file.old.clone(), mode: file.old_mode.clone(), content: Content::Known(file.old_oid.clone()) };
    let new = || Held { path: file.path.clone(), mode: file.mode.clone(), content: Content::Known(file.oid.clone()) };
    let units = file.units();
    let count = units.iter().filter(|unit| taken.contains(&unit.id)).count();
    if count == 0 {
        return (file.change != Change::Added).then(old);
    }
    if count == units.len() {
        return (file.change != Change::Deleted).then(new);
    }
    let text = file.text.as_ref()?;
    let took = |kind: Kind| units.iter().any(|unit| unit.kind == kind && taken.contains(&unit.id));
    let added = file.change == Change::Added;
    let path = if added || took(Kind::Rename) { &file.path } else { &file.old };
    let mode = if added || took(Kind::Mode) { &file.mode } else { &file.old_mode };
    let bytes = woven(text, units.iter().map(|unit| (unit, taken.contains(&unit.id))));
    Some(Held { path: path.clone(), mode: mode.clone(), content: Content::Woven(bytes) })
}

struct Step {
    left: BTreeSet<PathBuf>,
    kept: Vec<(PathBuf, String, std::result::Result<String, usize>)>,
}

fn steps(cut: &Cut, parts: &[Part], from: usize, folder: &Path) -> Result<(Vec<Step>, usize)> {
    let homes: HashMap<Id, usize> = cut.units().map(|unit| (unit.id, unit.file)).collect();
    let mut taken = HashSet::new();
    let mut at: Vec<Option<PathBuf>> = cut.files.iter().map(|file| (file.change != Change::Added).then(|| file.old.clone())).collect();
    let mut touched: BTreeSet<usize> = BTreeSet::new();
    let (mut found, mut written) = (Vec::new(), 0);
    for (index, part) in parts.iter().enumerate() {
        taken.extend(part.units.iter().copied());
        touched.extend(part.units.iter().filter_map(|id| homes.get(id)));
        if index < from {
            continue;
        }
        let mut step = Step { left: BTreeSet::new(), kept: Vec::new() };
        for file in std::mem::take(&mut touched) {
            let now = held(&cut.files[file], &taken);
            let path = now.as_ref().map(|now| now.path.clone());
            let before = std::mem::replace(&mut at[file], path.clone());
            step.left.extend(before.filter(|before| Some(before) != path.as_ref()));
            let Some(now) = now else { continue };
            let content = match now.content {
                Content::Known(oid) => Ok(oid),
                Content::Woven(bytes) => {
                    fs::write(folder.join(written.to_string()), bytes).map_err(|e| format!("Write a step of the split: {e}"))?;
                    written += 1;
                    Err(written - 1)
                }
            };
            step.kept.push((now.path, now.mode, content));
        }
        for (path, _, _) in &step.kept {
            step.left.remove(path);
        }
        found.push(step);
    }
    Ok((found, written))
}

fn stored(repo: &Repository, folder: &Path, count: usize) -> Result<Vec<String>> {
    if count == 0 {
        return Ok(Vec::new());
    }
    let mut input = Vec::new();
    for name in 0..count {
        input.extend_from_slice(folder.join(name.to_string()).as_os_str().as_bytes());
        input.push(b'\n');
    }
    let stored = listed(&with_input(writing(repo).args(["hash-object", "-w", "--no-filters", "--stdin-paths"]), input)?);
    if stored.len() != count {
        return Err("Git did not store every file of the split.".to_owned());
    }
    Ok(stored)
}

fn named(output: &[u8]) -> Result<String> {
    let oid = String::from_utf8_lossy(output).trim().to_owned();
    validate_oid(&oid)?;
    Ok(oid)
}

pub(super) fn tidy(folder: &Path) {
    let Ok(held) = fs::read_dir(folder) else { return };
    for entry in held.flatten().filter(|entry| entry.file_name().as_bytes().starts_with(FOLDER.as_bytes())) {
        let made = entry.metadata().ok().filter(fs::Metadata::is_dir).and_then(|made| made.modified().ok());
        if made.and_then(|made| made.elapsed().ok()).is_some_and(|age| age > FORGOTTEN) {
            let _ = fs::remove_dir_all(entry.path());
        }
    }
}

pub(crate) fn trees(repo: &Repository, cut: &Cut, parts: &[Part], from: usize) -> Result<Vec<String>> {
    if !fits(cut, parts) {
        return Err(STALE.to_owned());
    }
    if from >= parts.len() {
        return Ok(Vec::new());
    }
    let scratch = tempfile::Builder::new()
        .prefix(FOLDER)
        .tempdir()
        .map_err(|e| format!("Make a private folder for the split: {e}"))?;
    let index = scratch.path().join("index");
    let on_index = |args: &[&str]| -> Command {
        let mut command = writing(repo);
        command.env("GIT_INDEX_FILE", &index).args(SCRATCH).args(args);
        command
    };
    let (steps, written) = steps(cut, parts, from, scratch.path())?;
    let stored = stored(repo, scratch.path(), written)?;
    match &cut.base {
        Some(base) => checked(on_index(&["read-tree", "--no-sparse-checkout"]).arg(base))?,
        None => checked(&mut on_index(&["read-tree", "--empty"]))?,
    };
    let nothing = "0".repeat(cut.commit.len());
    let mut found = Vec::with_capacity(steps.len());
    for step in steps {
        let mut input = Vec::new();
        let mut line = |head: String, path: &Path| {
            input.extend_from_slice(head.as_bytes());
            input.extend_from_slice(path.as_os_str().as_bytes());
            input.push(0);
        };
        for path in &step.left {
            line(format!("0 {nothing}\t"), path);
        }
        for (path, mode, content) in &step.kept {
            let oid = content.as_ref().unwrap_or_else(|&at| &stored[at]);
            line(format!("{mode} {oid}\t"), path);
        }
        if !input.is_empty() {
            with_input(&mut on_index(&["update-index", "-z", "--index-info"]), input)?;
        }
        found.push(named(&checked(&mut on_index(&["write-tree", "--missing-ok"]))?)?);
    }
    Ok(found)
}

#[derive(Clone, Debug)]
pub(super) struct Wanted {
    pub(super) tree: String,
    pub(super) parents: Vec<String>,
    pub(super) author: Vec<u8>,
    pub(super) encoding: Option<Vec<u8>>,
    pub(super) message: Vec<u8>,
}

pub(super) fn signature(line: &[u8]) -> Option<(&[u8], &[u8], &[u8])> {
    let open = line.iter().position(|&b| b == b'<')?;
    let close = line.iter().rposition(|&b| b == b'>').filter(|&close| close > open)?;
    let date = line[close + 1..].strip_prefix(b" ")?;
    Some((line[..open].trim_ascii_end(), &line[open + 1..close], date))
}

fn authored(mut command: Command, author: &[u8]) -> Result<Command> {
    let (name, email, date) = signature(author).ok_or(super::DAMAGED)?;
    let date = [b"@", date].concat();
    command
        .env("GIT_AUTHOR_NAME", OsStr::from_bytes(name))
        .env("GIT_AUTHOR_EMAIL", OsStr::from_bytes(email))
        .env("GIT_AUTHOR_DATE", OsStr::from_bytes(&date))
        .args(["-c", "user.useConfigOnly=true"]);
    Ok(command)
}

pub(super) fn keeps_author(repo: &Repository, author: &[u8]) -> bool {
    let shown = authored(reading(repo), author).and_then(|mut command| checked_recording_failure(command.args(["var", "GIT_AUTHOR_IDENT"]), Vec::new()));
    shown.is_ok_and(|shown| shown.strip_suffix(b"\n") == Some(author))
}

pub(super) fn commit(repo: &Repository, wanted: &Wanted, sign: bool, logged: bool) -> Result<String> {
    let mut command = authored(writing(repo), &wanted.author)?;
    command
        .arg("-c")
        .arg(configured("i18n.commitEncoding", wanted.encoding.as_deref().unwrap_or(b"UTF-8")))
        .args(["commit-tree", if sign { "-S" } else { "--no-gpg-sign" }]);
    for parent in &wanted.parents {
        validate_oid(parent)?;
        command.args(["-p", parent]);
    }
    validate_oid(&wanted.tree)?;
    let (command, message) = (command.arg(&wanted.tree), wanted.message.clone());
    named(&if logged { with_input(command, message) } else { checked_recording_failure(command, message) }?)
}

fn partial(repo: &Repository) -> Result<bool> {
    let asked = crate::repository::run(reading(repo).args(["config", "--get-regexp", r"^(extensions\.partialclone|remote\..*\.promisor)$"]));
    Ok(asked.map_err(|e| format!("Run bundled Git: {e}"))?.status.success())
}

fn missing(repo: &Repository, head: &str, below: &BTreeSet<String>) -> Result<BTreeSet<String>> {
    let input: String = [head.to_owned()].into_iter().chain(below.iter().map(|oid| format!("^{oid}"))).map(|line| line + "\n").collect();
    let mut command = reading(repo);
    command.env("GIT_NO_LAZY_FETCH", "1").args(["rev-list", "--objects", "--missing=print", "--stdin"]);
    let shown = with_input(&mut command, input.into_bytes())?;
    Ok(listed(&shown).iter().filter_map(|line| line.strip_prefix('?')).map(|line| line.split(' ').next().unwrap_or_default().to_owned()).collect())
}

fn whole(repo: &Repository, below: &BTreeSet<String>, tip: &str, head: &str) -> Result<()> {
    let mut missing = missing(repo, head, below)?;
    if !missing.is_empty() && partial(repo)? {
        for known in self::missing(repo, tip, below)? {
            missing.remove(&known);
        }
    }
    match missing.first() {
        Some(first) => Err(format!("Object {} is missing from the repository, so nothing was changed.", notice::short(first))),
        None => Ok(()),
    }
}

pub(super) fn prove(repo: &Repository, made: &[(String, Wanted)], old: &str, last: &str, tip: &str, head: &str) -> Result<()> {
    let ids: Vec<String> = made.iter().map(|(oid, _)| oid.clone()).collect();
    let new: HashSet<&String> = ids.iter().collect();
    let below: BTreeSet<String> = made.iter().flat_map(|(_, wanted)| &wanted.parents).filter(|parent| !new.contains(parent)).cloned().collect();
    for ((oid, wanted), raw) in made.iter().zip(commits(repo, &ids)?) {
        let differs = if raw.author != wanted.author {
            "author"
        } else if raw.message != wanted.message || raw.foreign() != wanted.encoding.as_deref() {
            "message"
        } else if raw.tree != wanted.tree || raw.parents != wanted.parents {
            "contents"
        } else {
            continue;
        };
        return Err(format!("Git wrote the {differs} of {} differently from the original, so nothing was changed.", notice::short(oid)));
    }
    if !repo.is_ancestor(last, head)? || repo.is_ancestor(old, head)? {
        return Err("The new history is not the one that was planned, so nothing was changed.".to_owned());
    }
    if !same_tree(reading(repo), last, old)? {
        return Err(super::OTHER_FILES.to_owned());
    }
    if !same_tree(reading(repo), head, tip)? {
        return Err("The branch would not end with the files it has now, so nothing was changed.".to_owned());
    }
    whole(repo, &below, tip, head)
}

pub(super) fn advance(repo: &Repository, head_ref: &OsStr, new: &str, old: &str, reason: &str) -> Result<()> {
    validate_oid(new)?;
    validate_oid(old)?;
    checked(writing(repo).args(["update-ref", "-m", reason]).arg(head_ref).args([new, old])).map(|_| ())
}

pub(super) fn copy_notes<'a>(repo: &Repository, moved: impl Iterator<Item = (&'a String, &'a String)>) -> Result<()> {
    let input: String = moved.map(|(old, new)| format!("{old} {new}\n")).collect();
    if input.is_empty() {
        return Ok(());
    }
    with_input(writing(repo).args(["notes", "copy", "--for-rewrite=rebase"]), input.into_bytes()).map(|_| ())
}
