pub(crate) mod answer;
pub(crate) mod asking;
pub(crate) mod build;
pub(crate) mod carried;
pub(crate) mod editor;
mod exact;
pub(crate) mod material;
pub(crate) mod proposal;
mod proposal_page;
pub(crate) mod rehearsal;
pub(crate) mod view;
pub(crate) mod plan;
pub(crate) mod request;
#[cfg(test)]
mod tests;
#[cfg(test)]
pub(crate) use tests::asking::request_for;
pub(crate) mod units;

use crate::{
    guard::{Seen, display},
    journal::{Change, Mode},
    notice::{self, Failure, Outcome},
    repository::{Repository, checked, validate_oid},
};
use build::Wanted;
use carried::Carried;
use plan::{Part, Plan};
use std::{
    collections::{BTreeSet, HashMap},
    ffi::{OsStr, OsString},
    os::unix::ffi::OsStrExt,
    process::Command,
    sync::Arc,
};
use units::Cut;

type Result<T> = std::result::Result<T, String>;

const NO_BRANCH: &str = "Check out a branch first.";
const MERGE: &str = "This is a merge commit. Only a commit with one parent can be split.";
const REPLACED: &str = "Replaced or grafted commits change this part of the history, so it cannot be split here.";
const NOTHING: &str = "This commit changes no files, so there is nothing to split.";
const ONE_CHANGE: &str = "This commit holds a single change, so there is nothing to split.";
const NO_IDENTITY: &str = "Git has no name and email for your commits yet. Add them in the commit panel first.";
const UNWRITABLE: &str = "Git no longer writes the files of this commit exactly as they are recorded, so it cannot be split.";
const OTHER_FILES: &str = "The split did not end with the files of the original commit, so nothing was changed.";
const DAMAGED: &str = "Git returned a commit FastKraken cannot read.";

fn reading(repo: &Repository) -> Command {
    let mut command = repo.read_command();
    command.env("GIT_NO_REPLACE_OBJECTS", "1");
    command
}

fn writing(repo: &Repository) -> Command {
    let mut command = repo.command();
    command.env("GIT_NO_REPLACE_OBJECTS", "1");
    command
}

fn blobs(repo: &Repository, ids: &[String]) -> Result<HashMap<String, Vec<u8>>> {
    Repository::objects(reading(repo), "blob", ids)
}

fn listed(output: &[u8]) -> Vec<String> {
    String::from_utf8_lossy(output).lines().map(str::to_owned).collect()
}

fn legible(bytes: &[u8]) -> Option<&str> {
    let reserved = |c: char| matches!(c, '\u{fdd0}'..='\u{fdef}') || c as u32 & 0xfffe == 0xfffe;
    std::str::from_utf8(bytes).ok().filter(|text| !text.contains(reserved))
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Raw {
    tree: String,
    parents: Vec<String>,
    author: Vec<u8>,
    encoding: Option<Vec<u8>>,
    signatures: usize,
    headers: usize,
    message: Vec<u8>,
}

impl Raw {
    fn parse(bytes: &[u8]) -> Option<Self> {
        let end = bytes.windows(2).position(|pair| pair == b"\n\n")?;
        let mut raw = Self {
            tree: String::new(),
            parents: Vec::new(),
            author: Vec::new(),
            encoding: None,
            signatures: 0,
            headers: 0,
            message: bytes[end + 2..].to_vec(),
        };
        for line in bytes[..end].split(|&b| b == b'\n').filter(|line| !line.starts_with(b" ")) {
            let (name, value) = line.split_at(line.iter().position(|&b| b == b' ')?);
            let value = &value[1..];
            match name {
                b"tree" => raw.tree = String::from_utf8(value.to_vec()).ok()?,
                b"parent" => raw.parents.push(String::from_utf8(value.to_vec()).ok()?),
                b"author" => raw.author = value.to_vec(),
                b"encoding" => raw.encoding = Some(value.to_vec()),
                b"gpgsig" | b"gpgsig-sha256" | b"mergetag" => raw.signatures += 1,
                b"committer" => {}
                _ => raw.headers += 1,
            }
        }
        validate_oid(&raw.tree).ok()?;
        raw.parents.iter().all(|parent| validate_oid(parent).is_ok()).then_some(raw)
    }

    fn foreign(&self) -> Option<&[u8]> {
        self.encoding.as_deref().filter(|name| !name.eq_ignore_ascii_case(b"utf-8") && !name.eq_ignore_ascii_case(b"utf8"))
    }

    fn altered_by_git(&self) -> Option<&'static str> {
        let kept = |bytes: &[u8]| self.foreign().is_some() || legible(bytes).is_some();
        if !kept(&self.author) {
            return Some("author");
        }
        (self.message.contains(&0) || !kept(&self.message)).then_some("message")
    }
}

fn commits(repo: &Repository, ids: &[String]) -> Result<Vec<Raw>> {
    let mut found = Repository::objects(reading(repo), "commit", ids)?;
    ids.iter()
        .map(|id| {
            let bytes = found.remove(id).ok_or_else(|| format!("Commit {} is missing from the repository.", notice::short(id)))?;
            Raw::parse(&bytes).ok_or_else(|| DAMAGED.to_owned())
        })
        .collect()
}

fn rewritten_by_git(oid: &str, what: &str) -> String {
    format!("Git can no longer write the {what} of {} exactly as it is, so splitting would change it.", notice::short(oid))
}

struct Range {
    chosen: Raw,
    later: Vec<(String, Raw)>,
}

fn range(repo: &Repository, commit: &str, tip: &str, branch: &str) -> Result<std::result::Result<Range, String>> {
    validate_oid(commit)?;
    validate_oid(tip)?;
    if !repo.is_ancestor(commit, tip)? {
        return Ok(Err(format!("{} is not on {branch}. Only commits on the checked-out branch can be split.", notice::short(commit))));
    }
    let Some(chosen) = commits(repo, &[commit.to_owned()])?.pop() else { return Err(DAMAGED.to_owned()) };
    if chosen.parents.len() > 1 {
        return Ok(Err(MERGE.to_owned()));
    }
    if !chosen.parents.is_empty() && crate::rewrite::shallow_at(repo, commit)? {
        return Ok(Err(crate::rewrite::SHALLOW.to_owned()));
    }
    let after = format!("{commit}..{tip}");
    let own = checked(reading(repo).args(["rev-list", "--parents", "--max-count=1", commit, "--"]))?;
    let after = checked(reading(repo).args(["rev-list", "--parents", "--topo-order", "--reverse", "--ancestry-path", &after, "--"]))?;
    let mut ids = Vec::new();
    let mut parents = Vec::new();
    for line in listed(&own).iter().chain(&listed(&after)) {
        let mut names = line.split(' ').map(str::to_owned);
        ids.extend(names.next());
        parents.push(names.collect::<Vec<_>>());
    }
    let raws = commits(repo, &ids)?;
    let replaced = checked(reading(repo).args(["for-each-ref", "--format=%(refname:lstrip=2)", "refs/replace/"]))?;
    let replaced: BTreeSet<String> = listed(&replaced).into_iter().collect();
    let touched = ids.iter().chain(&chosen.parents).any(|id| replaced.contains(id));
    if touched || raws.iter().zip(&parents).any(|(raw, parents)| raw.parents != *parents) {
        return Ok(Err(REPLACED.to_owned()));
    }
    let later: Vec<(String, Raw)> = ids.into_iter().zip(raws).skip(1).collect();
    if let Some((oid, what)) = later.iter().find_map(|(oid, raw)| Some((oid, raw.altered_by_git()?))) {
        return Ok(Err(rewritten_by_git(oid, what)));
    }
    Ok(Ok(Range { chosen, later }))
}

fn identified(repo: &Repository) -> bool {
    crate::init::identified(repo.read_command(), "GIT_COMMITTER_IDENT")
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Facts {
    pub(crate) later: usize,
    pub(crate) signatures: usize,
    pub(crate) headers: usize,
    pub(crate) signing: bool,
    pub(crate) upstream: Option<String>,
    pub(crate) staying: Vec<String>,
}

impl Facts {
    pub(crate) fn signed(&self, parts: usize) -> usize {
        if self.signing { parts + self.later } else { 0 }
    }
}

fn facts(repo: &Repository, commit: &str, head_ref: &OsStr, range: &Range) -> Result<Facts> {
    let upstream = match crate::rebase::upstream_of(repo, head_ref)? {
        Some((shown, oid)) if repo.is_ancestor(commit, &oid)? => Some(shown),
        _ => None,
    };
    let holding = format!("--contains={commit}");
    let names = checked(reading(repo).args(["for-each-ref", "--format=%(refname)", &holding, "refs/heads", "refs/tags"]))?;
    let lost = |count: fn(&Raw) -> usize| count(&range.chosen) + range.later.iter().map(|(_, raw)| count(raw)).sum::<usize>();
    let others = names.split(|&b| b == b'\n').filter(|name| !name.is_empty() && *name != head_ref.as_bytes());
    Ok(Facts {
        later: range.later.len(),
        signatures: lost(|raw| raw.signatures),
        headers: lost(|raw| raw.headers),
        signing: crate::identity::of(repo)?.signing.commits,
        upstream,
        staying: others.map(|name| display(OsStr::from_bytes(name))).collect(),
    })
}

#[derive(Clone, Debug)]
pub(crate) struct Source {
    pub(crate) branch: String,
    pub(crate) seen: Seen,
    pub(crate) commit: String,
    pub(crate) summary: String,
    pub(crate) body: String,
    pub(crate) carried: Carried,
    pub(crate) cut: Cut,
    pub(crate) facts: Facts,
    author: Vec<u8>,
}

fn attached(seen: &Seen) -> Option<(&OsStr, &str)> {
    let head_ref = seen.head_ref.as_deref().filter(|name| name.as_bytes().starts_with(b"refs/heads/"))?;
    Some((head_ref, seen.head.as_deref()?))
}

fn told(repo: &Repository, commit: &str) -> Result<(Vec<u8>, Option<String>)> {
    let shown = checked(reading(repo).args([
        "log",
        "--max-count=1",
        "--no-notes",
        "--no-show-signature",
        "--no-color",
        "--encoding=UTF-8",
        "--format=format:%an <%ae>%x00%B",
        commit,
        "--",
    ]))?;
    let end = shown.iter().position(|&b| b == 0).ok_or(DAMAGED)?;
    Ok((shown[..end].to_vec(), legible(&shown[end + 1..]).map(str::to_owned)))
}

pub(crate) fn open(repo: &Repository, commit: &str, branch: &str, seen: &Seen) -> Result<std::result::Result<Source, String>> {
    build::tidy(&std::env::temp_dir());
    let Some((head_ref, tip)) = attached(seen) else { return Ok(Err(NO_BRANCH.to_owned())) };
    let range = match range(repo, commit, tip, branch)? {
        Ok(range) => range,
        Err(refusal) => return Ok(Err(refusal)),
    };
    if !identified(repo) {
        return Ok(Err(NO_IDENTITY.to_owned()));
    }
    let (person, message) = told(repo, commit)?;
    let (_, _, date) = build::signature(&range.chosen.author).ok_or(DAMAGED)?;
    let author = match range.chosen.foreign() {
        Some(_) => [person.as_slice(), b" ", date].concat(),
        None => range.chosen.author.clone(),
    };
    if legible(&author).is_none() || !build::keeps_author(repo, &author) {
        return Ok(Err(rewritten_by_git(commit, "author")));
    }
    let Some(message) = message else { return Ok(Err(rewritten_by_git(commit, "message"))) };
    let mut kept = BTreeSet::from([author.as_slice()]);
    if let Some((oid, _)) = range.later.iter().find(|(_, raw)| kept.insert(&raw.author) && !build::keeps_author(repo, &raw.author)) {
        return Ok(Err(rewritten_by_git(oid, "author")));
    }
    let cut = units::cut(repo, commit, range.chosen.parents.first().map(String::as_str))?;
    match cut.choices() {
        0 => return Ok(Err(NOTHING.to_owned())),
        1 => return Ok(Err(ONE_CHANGE.to_owned())),
        _ => {}
    }
    let everything = Part { units: cut.units().map(|unit| unit.id).collect(), ..Part::default() };
    if build::trees(repo, &cut, &[everything], 0)? != [range.chosen.tree.as_str()] {
        return Ok(Err(UNWRITABLE.to_owned()));
    }
    let (summary, body) = crate::rewrite::split(&message);
    Ok(Ok(Source {
        branch: branch.to_owned(),
        seen: seen.clone(),
        commit: commit.to_owned(),
        summary,
        body,
        carried: Carried::read(&message),
        cut,
        facts: facts(repo, commit, head_ref, &range)?,
        author,
    }))
}

pub(crate) struct Applied {
    pub(crate) outcome: Outcome,
    pub(crate) last: String,
}

#[derive(Clone, Debug)]
pub(crate) struct Split {
    pub(crate) source: Arc<Source>,
    pub(crate) plan: Plan,
}

impl Split {
    pub(crate) fn undo_title(&self) -> String {
        format!("Split '{}'", self.source.summary)
    }

    pub(crate) fn apply(&self, repo: &Repository) -> std::result::Result<Applied, Failure> {
        self.made(repo).map_err(Failure::changing_nothing)
    }

    fn made(&self, repo: &Repository) -> std::result::Result<Applied, Failure> {
        let source = &self.source;
        let (branch, commit) = (&source.branch, source.commit.as_str());
        let (head_ref, tip) = attached(&source.seen).ok_or_else(|| NO_BRANCH.to_owned())?;
        if let Some(problem) = self.plan.problem(&source.cut) {
            return Err(Failure::from(problem));
        }
        repo.expect_no_operation()?;
        repo.expect_checkout(&source.seen)?;
        let range = range(repo, commit, tip, branch)??;
        if !identified(repo) {
            return Err(Failure::from(NO_IDENTITY.to_owned()));
        }
        let sign = crate::identity::of(repo)?.signing.commits;
        let count = self.plan.parts.len();
        let trees = build::trees(repo, &source.cut, &self.plan.parts, 0)?;
        if trees.len() != count || trees.last() != Some(&range.chosen.tree) {
            return Err(Failure::from(OTHER_FILES.to_owned()));
        }
        let total = count + range.later.len();
        let mut made = Vec::with_capacity(total);
        let mut parents = range.chosen.parents.clone();
        for (at, (part, tree)) in self.plan.parts.iter().zip(trees).enumerate() {
            let message = source.carried.message(part, at + 1 == count).into_bytes();
            let wanted = Wanted { tree, parents, author: source.author.clone(), encoding: None, message };
            let oid = build::commit(repo, &wanted, sign, true)?;
            parents = vec![oid.clone()];
            made.push((oid, wanted));
            reached(made.len(), total);
        }
        let last = parents.concat();
        let mut moved = HashMap::from([(commit.to_owned(), last.clone())]);
        for (oid, raw) in &range.later {
            let parents = raw.parents.iter().map(|parent| moved.get(parent).unwrap_or(parent).clone()).collect();
            let (tree, author, message) = (raw.tree.clone(), raw.author.clone(), raw.message.clone());
            let wanted = Wanted { tree, parents, author, encoding: raw.foreign().map(<[u8]>::to_vec), message };
            let new = build::commit(repo, &wanted, sign, false)?;
            moved.insert(oid.clone(), new.clone());
            made.push((new, wanted));
            reached(made.len(), total);
        }
        let head = moved.get(tip).cloned().ok_or_else(|| DAMAGED.to_owned())?;
        build::prove(repo, &made, commit, &last, tip, &head)?;
        repo.expect_no_operation()?;
        repo.expect_checkout(&source.seen)?;
        let reason = format!("split: {} into {}", notice::short(commit), notice::commits(count));
        if let Err(error) = build::advance(repo, head_ref, &head, tip, &reason) {
            repo.expect_checkout(&source.seen)?;
            return Err(Failure::from(error));
        }
        let mut detail = match range.later.len() {
            0 => format!("{branch} is at {}.", notice::short(&head)),
            1 => format!("1 later commit was rewritten. {branch} is at {}.", notice::short(&head)),
            n => format!("{n} later commits were rewritten. {branch} is at {}.", notice::short(&head)),
        };
        if build::copy_notes(repo, moved.iter()).is_err() {
            detail.push_str(" The notes on the commits it replaces could not be copied.");
        }
        let change = head_ref.to_str().map(|name| Change::MoveBranch { reference: name.to_owned(), before: tip.to_owned(), after: head.clone(), mode: Mode::Soft });
        let outcome = Outcome::titled(format!("Split one commit into {count}"), detail)
            .undone_as(self.undo_title())
            .changing_only(change);
        Ok(Applied { outcome: crate::operation::backend::offer_force_push(repo, outcome), last })
    }
}

fn reached(at: usize, of: usize) {
    if let Some(link) = crate::jobs::Link::current() {
        link.heard(&format!("Rewriting commits: {}% ({at}/{of})", at * 100 / of));
    }
}

fn configured(name: &str, value: &[u8]) -> OsString {
    let mut setting = OsString::from(format!("{name}="));
    setting.push(OsStr::from_bytes(value));
    setting
}
