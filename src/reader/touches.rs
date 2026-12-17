use super::{Local, Problem};
use crate::repository::{ChangedFile, RENAMED, parse_changed_files, run_with_input, validate_oid};
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::atomic::Ordering,
};

const BATCH: usize = 200;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Touch {
    pub(crate) oid: String,
    pub(crate) path: PathBuf,
}

struct Moved {
    file: usize,
    from: PathBuf,
    at: usize,
}

struct Names(HashMap<PathBuf, Vec<usize>>);

impl Names {
    fn add(&mut self, path: &Path, file: usize) {
        let held = self.0.entry(path.to_path_buf()).or_default();
        if !held.contains(&file) {
            held.push(file);
        }
    }

    fn held(&self, change: &ChangedFile) -> Vec<usize> {
        let mut found: Vec<usize> = Vec::new();
        for path in std::iter::once(&change.path).chain(&change.from) {
            for &file in self.0.get(path).into_iter().flatten() {
                if !found.contains(&file) {
                    found.push(file);
                }
            }
        }
        found
    }

    fn moved(&mut self, from: &Path, to: &Path, both: bool) -> Vec<usize> {
        let files = if both { self.0.get(from).cloned() } else { self.0.remove(from) }.unwrap_or_default();
        for &file in &files {
            self.add(to, file);
        }
        files
    }
}

type Listed = (String, Vec<ChangedFile>);

fn follow<'a>(
    commits: impl Iterator<Item = (usize, &'a Listed)>,
    mut names: Names,
    merged: impl Fn(usize) -> bool,
    until: Option<&HashSet<&Path>>,
    found: &mut [Vec<Touch>],
) -> Vec<Moved> {
    let mut renamed = Vec::new();
    for (at, (oid, changes)) in commits {
        for change in changes {
            for file in names.held(change) {
                if found[file].last().is_none_or(|last| last.oid != *oid) {
                    found[file].push(Touch { oid: oid.clone(), path: change.path.clone() });
                }
            }
        }
        for change in changes {
            let Some(from) = change.from.as_deref().filter(|_| change.status == RENAMED) else { continue };
            match until {
                None => {
                    let files = names.moved(&change.path, from, merged(at));
                    renamed.extend(files.into_iter().map(|file| Moved { file, from: from.to_path_buf(), at }));
                }
                Some(listed) if listed.contains(change.path.as_path()) => drop(names.0.remove(from)),
                Some(_) => drop(names.moved(from, &change.path, false)),
            }
        }
    }
    renamed
}

fn since<'a>(commits: &'a [Listed], parents: &[Vec<String>], at: usize) -> HashSet<&'a str> {
    let mut after = HashSet::from([commits[at].0.as_str()]);
    for ((oid, _), parents) in commits.iter().zip(parents).skip(at + 1) {
        if parents.iter().any(|parent| after.contains(parent.as_str())) {
            after.insert(oid);
        }
    }
    after
}

fn beside(commits: &[Listed], parents: &[Vec<String>], renamed: &[Moved], found: &mut [Vec<Touch>]) {
    if renamed.is_empty() {
        return;
    }
    let mut named: HashMap<&Path, Vec<(usize, &ChangedFile)>> = HashMap::new();
    for (at, (_, changes)) in commits.iter().enumerate() {
        for change in changes {
            for path in std::iter::once(&change.path).chain(&change.from) {
                named.entry(path).or_default().push((at, change));
            }
        }
    }
    let order: HashMap<&str, usize> = commits.iter().enumerate().map(|(at, (oid, _))| (oid.as_str(), at)).collect();
    let mut descended: HashMap<usize, HashSet<&str>> = HashMap::new();
    for moved in renamed {
        let touches = &mut found[moved.file];
        let mut grown = false;
        for &(at, change) in named.get(moved.from.as_path()).into_iter().flatten().filter(|(at, _)| *at > moved.at) {
            let oid = &commits[at].0;
            let after = descended.entry(moved.at).or_insert_with(|| since(commits, parents, moved.at));
            if !after.contains(oid.as_str()) && touches.iter().all(|touch| touch.oid != *oid) {
                touches.push(Touch { oid: oid.clone(), path: change.path.clone() });
                grown = true;
            }
        }
        if grown {
            touches.sort_by_key(|touch| order.get(touch.oid.as_str()).copied());
        }
    }
}

fn touching(commits: &[Listed], parents: &[Vec<String>], files: &[ChangedFile]) -> Vec<Vec<Touch>> {
    let mut found = vec![Vec::new(); files.len()];
    let (mut kept, mut gone) = (Names(HashMap::new()), Names(HashMap::new()));
    for (index, file) in files.iter().enumerate() {
        if file.status == "Deleted" {
            gone.add(&file.path, index);
            continue;
        }
        kept.add(&file.path, index);
        if let Some(from) = &file.from {
            kept.add(from, index);
        }
    }
    let merged = |at: usize| parents.get(at).is_some_and(|parents| parents.len() > 1);
    let renamed = follow(commits.iter().enumerate().rev(), kept, merged, None, &mut found);
    for (touches, file) in found.iter_mut().zip(files) {
        if file.status != "Deleted" {
            touches.reverse();
        }
    }
    let listed = files.iter().filter(|file| file.status != "Deleted").map(|file| file.path.as_path()).collect();
    follow(commits.iter().enumerate(), gone, merged, Some(&listed), &mut found);
    beside(commits, parents, &renamed, &mut found);
    found
}

fn records(listed: &[u8], into: &mut Vec<(String, Vec<ChangedFile>)>) -> Result<(), String> {
    let mut rest = listed;
    while !rest.is_empty() {
        let end = rest.iter().position(|&b| b == 0).ok_or("Incomplete list of commits")?;
        let oid = String::from_utf8_lossy(&rest[..end]).into_owned();
        validate_oid(&oid)?;
        rest = &rest[end + 1..];
        let mut length = 0;
        while let Some(size) = record(&rest[length..]) {
            length += size;
        }
        into.push((oid, parse_changed_files(&rest[..length])?));
        rest = &rest[length..];
    }
    Ok(())
}

fn record(bytes: &[u8]) -> Option<usize> {
    let mut ends = bytes.iter().enumerate().filter(|(_, b)| **b == 0).map(|(at, _)| at);
    let code = ends.next()?;
    crate::repository::changed_status(&bytes[..code])?;
    let paths = if crate::repository::paired_status(&bytes[..code]) { 2 } else { 1 };
    ends.nth(paths - 1).map(|end| end + 1)
}

impl Local {
    pub(crate) fn touches(&self, commits: &[String], files: &[ChangedFile]) -> Result<Vec<Vec<Touch>>, Problem> {
        let mut listed = Vec::with_capacity(commits.len());
        for batch in commits.chunks(BATCH) {
            if self.stop().load(Ordering::Relaxed) {
                return Err(Problem::Git("Reading stopped.".to_owned()));
            }
            let output = match self.listing(batch, "--find-renames") {
                Ok(output) => output,
                Err(_) => self.listing(batch, "--find-renames=100%")?,
            };
            records(&output, &mut listed).map_err(Problem::Git)?;
        }
        let moves = listed.iter().flat_map(|(_, changes)| changes).any(|change| change.status == RENAMED);
        let parents = if moves { self.commits(commits)?.into_iter().map(|commit| commit.parents).collect() } else { Vec::new() };
        Ok(touching(&listed, &parents, files))
    }

    fn listing(&self, commits: &[String], renames: &str) -> Result<Vec<u8>, Problem> {
        let mut command = self.repository().read_command();
        command
            .args(["diff-tree", "--stdin", "-r", "-z", "--root", "--always", "--diff-merges=first-parent"])
            .args(["--name-status", "--ignore-submodules=none", "--no-ext-diff", renames]);
        let output = run_with_input(&mut command, (commits.join("\n") + "\n").into_bytes())
            .map_err(|error| Problem::Git(format!("Run bundled Git: {error}")))?;
        if !output.status.success() {
            return Err(self.explain(crate::repository::git_error(&output.stderr, output.status)));
        }
        Ok(output.stdout)
    }
}
