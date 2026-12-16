use super::{Local, Problem};
use crate::repository::{ChangedFile, parse_changed_files, run_with_input, validate_oid};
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

    fn moved(&mut self, from: &Path, to: &Path) {
        for file in self.0.remove(from).unwrap_or_default() {
            self.add(to, file);
        }
    }
}

fn follow<'a>(
    commits: impl Iterator<Item = &'a (String, Vec<ChangedFile>)>,
    mut names: Names,
    until: Option<&HashSet<&Path>>,
    found: &mut [Vec<Touch>],
) {
    for (oid, changes) in commits {
        for change in changes {
            for file in names.held(change) {
                if found[file].last().is_none_or(|last| last.oid != *oid) {
                    found[file].push(Touch { oid: oid.clone(), path: change.path.clone() });
                }
            }
        }
        for change in changes {
            let Some(from) = change.from.as_deref().filter(|_| change.status == crate::repository::RENAMED) else { continue };
            match until {
                None => names.moved(&change.path, from),
                Some(listed) if listed.contains(change.path.as_path()) => drop(names.0.remove(from)),
                Some(_) => names.moved(from, &change.path),
            }
        }
    }
}

fn touching(commits: &[(String, Vec<ChangedFile>)], files: &[ChangedFile]) -> Vec<Vec<Touch>> {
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
    follow(commits.iter().rev(), kept, None, &mut found);
    for (touches, file) in found.iter_mut().zip(files) {
        if file.status != "Deleted" {
            touches.reverse();
        }
    }
    let listed = files.iter().filter(|file| file.status != "Deleted").map(|file| file.path.as_path()).collect();
    follow(commits.iter(), gone, Some(&listed), &mut found);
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
        Ok(touching(&listed, files))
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
