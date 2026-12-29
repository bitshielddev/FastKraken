use super::{Change, Local};
use crate::{
    compare::{NO_COMBINED_CHANGE, Rev, empty_tree_like},
    guard::display,
    notice::{commits, short},
    picked::Picked,
    pull_request::Known,
    repository::{ChangedFile, Commit, validate_oid},
    storage,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeSet, HashMap, HashSet},
    ffi::{OsStr, OsString},
    path::PathBuf,
};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum Base {
    Suggested,
    Ref(OsString),
    Commit(String),
}

impl Base {
    pub(crate) fn place(&self) -> Option<String> {
        match self {
            Self::Suggested => None,
            Self::Ref(name) => Some(display(name)),
            Self::Commit(oid) => Some(short(oid).to_owned()),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum Scope {
    Branch { branch: OsString, base: Base },
    Pushed { place: String, old: String, new: String },
    Commit(String),
    Commits(BTreeSet<String>),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Net {
    pub(crate) change: Change,
    pub(crate) files: Vec<ChangedFile>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Resolved {
    pub(crate) title: String,
    pub(crate) onto: Option<String>,
    pub(crate) commits: Vec<String>,
    pub(crate) net: Option<Net>,
    pub(crate) lost: Option<Problem>,
    pub(crate) notes: Vec<Note>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Empty {
    Commits,
    Files,
    Unchanged,
}

impl Empty {
    pub(crate) fn text(self) -> &'static str {
        match self {
            Self::Commits => "No commits to read",
            Self::Files => "No net file changes",
            Self::Unchanged => "This commit changes no files",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum Note {
    SeveralBases,
    Replaced(usize),
    FirstParent(String),
    NotOneLine,
    EarlierMissing(String),
    HistoryCut(String),
    RenamesUnseen,
}

impl Note {
    pub(crate) fn text(&self) -> String {
        match self {
            Self::SeveralBases => {
                "These branches have merged into each other, so there is more than one place where they split. The first one Git names is used.".to_owned()
            }
            Self::Replaced(count) => format!("This push replaced {} that the branch had before.", commits(*count)),
            Self::FirstParent(parent) => format!("This is a merge. It is compared with its first parent, {}.", short(parent)),
            Self::NotOneLine => NO_COMBINED_CHANGE.to_owned(),
            Self::EarlierMissing(oid) => {
                format!("This clone holds no history before {}, so every file there is listed as added.", short(oid))
            }
            Self::HistoryCut(base) => {
                format!("This clone holds only part of the history, so the commits listed or counted here may be wrong. Some may be missing, and some may already be in {base}.")
            }
            Self::RenamesUnseen => {
                "Some contents are not downloaded, so a file that was renamed and edited is listed as deleted and added.".to_owned()
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Remedy {
    ChooseBase,
    ChooseCommits,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum Problem {
    WorkingTree,
    PicksLoading,
    BranchGone(String),
    BaseGone(String),
    NoBase(String),
    Unrelated { source: String, base: String, shallow: bool },
    Missing { oid: String, partial: bool },
    NoFile { #[serde(with = "storage::path")] path: PathBuf, at: String, folder: bool },
    Git(String),
}

impl Problem {
    pub(crate) fn text(&self) -> String {
        match self {
            Self::WorkingTree => {
                "Your uncommitted changes are part of this selection. Only commits can be read here, so pick commits alone.".to_owned()
            }
            Self::PicksLoading => {
                "Some of the commits you picked are not shown in the graph. They may still be loading, or a filter may be hiding them. Show them, or pick the commits you want again.".to_owned()
            }
            Self::BranchGone(name) => format!("The branch {name} no longer exists."),
            Self::BaseGone(name) => format!("{name} no longer exists. Choose another branch to compare with."),
            Self::NoBase(name) => {
                format!("FastKraken cannot tell which branch {name} would merge into. Choose a branch or a commit to compare it with.")
            }
            Self::Unrelated { source, base, shallow } => {
                let why = if *shallow { " This clone holds only recent history, so an earlier commit may be missing." } else { "" };
                format!("{source} and {base} have no commit in common, so there is nowhere to start reading from.{why}")
            }
            Self::Missing { oid, partial: true } => {
                format!("{} has not been downloaded to this clone. Reading here never downloads anything.", short(oid))
            }
            Self::Missing { oid, partial: false } => {
                format!("{} is not in this repository, so it cannot be read.", short(oid))
            }
            Self::NoFile { path, at, folder: true } => format!("{} is a folder at {}.", path.display(), short(at)),
            Self::NoFile { path, at, folder: false } => format!("{} is not a file at {}.", path.display(), short(at)),
            Self::Git(error) => error.clone(),
        }
    }
}

impl Resolved {
    pub(crate) fn empty(&self) -> Option<Empty> {
        if self.commits.is_empty() {
            return Some(Empty::Commits);
        }
        self.net.as_ref().is_some_and(|net| net.files.is_empty()).then_some(Empty::Files)
    }
}

impl Scope {
    pub(crate) fn picked(picked: &Picked<Rev>, listed: &[String]) -> Result<Self, Problem> {
        let commits = picked.keys.iter().map(|rev| rev.oid().map(str::to_owned)).collect::<Option<BTreeSet<_>>>();
        let commits = commits.ok_or(Problem::WorkingTree)?;
        let listed: HashSet<&str> = listed.iter().map(String::as_str).collect();
        if commits.is_empty() || !commits.iter().all(|oid| listed.contains(oid.as_str())) {
            return Err(Problem::PicksLoading);
        }
        Ok(match commits.len() {
            1 => Self::Commit(commits.into_iter().next().unwrap_or_default()),
            _ => Self::Commits(commits),
        })
    }

    pub(crate) fn pushed(place: &str, old: &str, new: &str) -> Option<Self> {
        let usable = |oid: &str| validate_oid(oid).is_ok() && oid.bytes().any(|b| b != b'0');
        (usable(old) && usable(new) && old != new)
            .then(|| Self::Pushed { place: place.to_owned(), old: old.to_owned(), new: new.to_owned() })
    }

    pub(crate) fn settled_by(&self, found: &Resolved) -> Option<String> {
        match (self, &found.onto) {
            (Self::Branch { branch, .. }, Some(onto)) => {
                Some(format!("Every commit on {} is already in {onto}.", branch.to_string_lossy()))
            }
            _ => None,
        }
    }

    pub(crate) fn suggestion(&self, known: Known) -> Option<OsString> {
        match self {
            Self::Branch { branch, base: Base::Suggested } => known.destination(branch),
            _ => None,
        }
    }

    pub(crate) fn remedy(&self, problem: &Problem) -> Option<Remedy> {
        let branch = matches!(self, Self::Branch { .. });
        match problem {
            Problem::NoBase(_) | Problem::BaseGone(_) => Some(Remedy::ChooseBase),
            Problem::Unrelated { .. } if branch => Some(Remedy::ChooseBase),
            Problem::Missing { .. } if branch => Some(Remedy::ChooseBase),
            Problem::NoFile { .. } | Problem::Git(_) => None,
            _ => Some(Remedy::ChooseCommits),
        }
    }
}

struct Between {
    start: String,
    commits: Vec<String>,
    net: Result<Net, Problem>,
    notes: Vec<Note>,
}

fn kept(net: Result<Net, Problem>) -> (Option<Net>, Option<Problem>) {
    match net {
        Ok(net) => (Some(net), None),
        Err(problem) => (None, Some(problem)),
    }
}

impl Local {
    pub(crate) fn resolve(&self, scope: &Scope, suggested: Option<&OsStr>) -> Result<Resolved, Problem> {
        match scope {
            Scope::Branch { branch, base } => self.branch(branch, base, suggested),
            Scope::Pushed { place, old, new } => self.pushed(place, old, new),
            Scope::Commit(oid) => self.single(oid),
            Scope::Commits(picks) => self.several(picks),
        }
    }

    fn branch(&self, branch: &OsStr, base: &Base, suggested: Option<&OsStr>) -> Result<Resolved, Problem> {
        let shown = branch.to_string_lossy().into_owned();
        let mut full = OsString::from("refs/heads/");
        full.push(branch);
        let source = self.tip(&full)?.ok_or_else(|| Problem::BranchGone(shown.clone()))?;
        let name = match base {
            Base::Ref(name) => Some(name.as_os_str()),
            Base::Suggested => suggested,
            Base::Commit(_) => None,
        };
        let (place, onto) = match (base, name) {
            (Base::Commit(oid), _) => (short(oid).to_owned(), self.commit_id(oid)?),
            (_, Some(name)) => {
                let place = base.place().unwrap_or_else(|| display(name));
                let onto = self.tip(name)?.ok_or_else(|| Problem::BaseGone(place.clone()))?;
                (place, onto)
            }
            (_, None) => return Err(Problem::NoBase(shown)),
        };
        let between = self.between((&onto, &place), (&source, &shown))?;
        let (net, lost) = kept(between.net);
        Ok(Resolved {
            title: format!("{place} ← {shown}"),
            onto: Some(place),
            commits: between.commits,
            net,
            lost,
            notes: between.notes,
        })
    }

    fn pushed(&self, place: &str, old: &str, new: &str) -> Result<Resolved, Problem> {
        let (old, new) = (self.commit_id(old)?, self.commit_id(new)?);
        let mut between = self.between((&old, short(&old)), (&new, short(&new)))?;
        if between.start != old {
            between.notes.insert(0, Note::Replaced(self.listed(&old, &new)?.len()));
            let cut = Note::HistoryCut(short(&old).to_owned());
            if !between.notes.contains(&cut) && self.cut_short(&old, &new)? {
                between.notes.push(cut);
            }
        }
        let (net, lost) = kept(between.net);
        Ok(Resolved {
            title: format!("Pushed to {place}"),
            onto: None,
            commits: between.commits,
            net,
            lost,
            notes: between.notes,
        })
    }

    fn between(&self, (from, base): (&str, &str), (to, source): (&str, &str)) -> Result<Between, Problem> {
        let bases = self.merge_bases(from, to)?;
        let Some(start) = bases.first() else {
            let shallow = !self.shallow().is_empty();
            return Err(Problem::Unrelated { source: source.to_owned(), base: base.to_owned(), shallow });
        };
        let commits = self.listed(to, from)?;
        let mut notes = Vec::new();
        if bases.len() > 1 {
            notes.push(Note::SeveralBases);
        }
        if self.cut_short(to, from)? {
            notes.push(Note::HistoryCut(base.to_owned()));
        }
        let net = self.net(Change { from: start.clone(), to: to.to_owned() }, &mut notes);
        Ok(Between { start: start.clone(), commits, net, notes })
    }

    fn net(&self, change: Change, notes: &mut Vec<Note>) -> Result<Net, Problem> {
        let (files, exact) = self.changed(&change)?;
        if exact {
            notes.push(Note::RenamesUnseen);
        }
        Ok(Net { change, files })
    }

    fn single(&self, oid: &str) -> Result<Resolved, Problem> {
        let oid = self.commit_id(oid)?;
        let commit = self.commits(std::slice::from_ref(&oid))?.pop().ok_or_else(|| self.missing(&oid))?;
        let (net, notes) = match self.group(&commit) {
            Ok(group) => (Some(Net { change: group.change, files: group.files }), group.notes),
            Err(_) => (None, Vec::new()),
        };
        Ok(Resolved { title: format!("Commit {}", short(&oid)), onto: None, commits: vec![oid], net, lost: None, notes })
    }

    fn several(&self, picks: &BTreeSet<String>) -> Result<Resolved, Problem> {
        let ids: Vec<String> = picks.iter().cloned().collect();
        if let [one] = ids.as_slice() {
            return self.single(one);
        }
        let rows = self.commits(&ids)?;
        let title = format!("{} selected commits", ids.len());
        let mut notes = Vec::new();
        let Some(chain) = chain(&rows) else {
            notes.push(Note::NotOneLine);
            return Ok(Resolved { title, onto: None, commits: self.in_order(&ids)?, net: None, lost: None, notes });
        };
        let (Some(oldest), Some(newest)) = (chain.first(), chain.last()) else { return Err(Problem::PicksLoading) };
        let from = self.start_of(oldest, &mut notes);
        let (net, lost) = kept(self.net(Change { from, to: newest.oid.clone() }, &mut notes));
        Ok(Resolved { title, onto: None, commits: chain.iter().map(|commit| commit.oid.clone()).collect(), net, lost, notes })
    }

    pub(super) fn start_of(&self, commit: &Commit, notes: &mut Vec<Note>) -> String {
        match commit.parents.as_slice() {
            [] => {
                if self.shallow().contains(&commit.oid) {
                    notes.push(Note::EarlierMissing(commit.oid.clone()));
                }
                empty_tree_like(&commit.oid)
            }
            [parent] => parent.clone(),
            [first, ..] => {
                notes.push(Note::FirstParent(first.clone()));
                first.clone()
            }
        }
    }
}

fn chain(picks: &[Commit]) -> Option<Vec<&Commit>> {
    if picks.iter().any(|commit| commit.parents.len() > 1) {
        return None;
    }
    let by_id: HashMap<&str, &Commit> = picks.iter().map(|commit| (commit.oid.as_str(), commit)).collect();
    let parents: HashSet<&str> = picks.iter().flat_map(|commit| commit.parents.first()).map(String::as_str).collect();
    let mut tips = picks.iter().filter(|commit| !parents.contains(commit.oid.as_str()));
    let (Some(newest), None) = (tips.next(), tips.next()) else { return None };
    let mut line = vec![newest];
    while let Some(parent) = line.last().and_then(|commit| commit.parents.first()).and_then(|oid| by_id.get(oid.as_str())) {
        line.push(parent);
    }
    (line.len() == picks.len()).then(|| {
        line.reverse();
        line
    })
}
