use super::{Note, Problem};
use crate::{
    compare::Rev,
    file_view::{Contents, FILE_LIMIT},
    repository::{
        ChangedFile, Commit, Diff, DiffOptions, Repository, Run, STOPPED, checked, git_error, parse_changed_files, patch_options, raw_path,
        read_diff, validate_oid, validate_path,
    },
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    ffi::{OsStr, OsString},
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
    process::{Command, Output},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

const PAGE: usize = 200;

#[derive(Clone, Debug)]
pub(crate) struct Local(Repository, Arc<AtomicBool>);

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Change {
    pub(crate) from: String,
    pub(crate) to: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Group {
    pub(crate) commit: Commit,
    pub(crate) change: Change,
    pub(crate) files: Vec<ChangedFile>,
    pub(crate) notes: Vec<Note>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Message {
    pub(crate) subject: String,
    pub(crate) body: String,
    pub(crate) raw: String,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Found {
    File { executable: bool, contents: Contents },
    Link(PathBuf),
    Module(String),
}

impl Message {
    fn parse(raw: &str) -> Self {
        let mut lines = raw.lines().skip_while(|line| line.trim().is_empty());
        let subject = lines.next().unwrap_or_default().trim().to_owned();
        let body = lines.skip_while(|line| line.trim().is_empty()).collect::<Vec<_>>().join("\n");
        Self { subject, body: body.trim_end().to_owned(), raw: raw.trim_end().to_owned() }
    }
}

fn line(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).trim_end().to_owned()
}

fn ask(command: &mut Command) -> Result<Output, Problem> {
    command.run().map_err(|error| Problem::Git(format!("Run bundled Git: {error}")))
}

fn named_ids(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c: char| !c.is_ascii_hexdigit()).filter(|word| validate_oid(word).is_ok())
}

impl Local {
    pub(crate) fn of(repo: &Repository) -> Self {
        Self(repo.confined(), Arc::default())
    }

    pub(crate) fn stopped_by(self, stop: Arc<AtomicBool>) -> Self {
        Self(self.0, stop)
    }

    pub(crate) fn repository(&self) -> &Repository {
        &self.0
    }

    pub(super) fn stop(&self) -> &AtomicBool {
        &self.1
    }

    fn wanted(&self) -> Result<(), Problem> {
        if self.1.load(Ordering::Relaxed) { Err(Problem::Git(STOPPED.to_owned())) } else { Ok(()) }
    }

    fn at<T>(&self, commit: &str, read: impl FnOnce(&Repository) -> Result<T, String>) -> Result<T, Problem> {
        self.wanted()?;
        self.0.confined_at(commit).and_then(|repo| read(&repo)).map_err(|error| self.explain(error))
    }

    fn read(&self, command: &mut Command) -> Result<Vec<u8>, Problem> {
        self.wanted()?;
        checked(command).map_err(|error| self.explain(error))
    }

    fn partial(&self) -> bool {
        self.0
            .read_command()
            .args(["config", "--get-regexp", r"^(remote\..*\.promisor|extensions\.partialclone)$"])
            .run()
            .is_ok_and(|output| output.status.success())
    }

    fn lacks(&self, oid: &str) -> bool {
        self.0.read_command().args(["cat-file", "-e", oid]).run().is_ok_and(|output| output.status.code() == Some(1))
    }

    pub(super) fn missing(&self, oid: &str) -> Problem {
        Problem::Missing { oid: oid.to_owned(), partial: self.partial() }
    }

    pub(super) fn explain(&self, error: String) -> Problem {
        let missing = named_ids(&error).find(|oid| self.lacks(oid)).map(|oid| self.missing(oid));
        missing.unwrap_or(Problem::Git(error))
    }

    pub(super) fn shallow(&self) -> HashSet<String> {
        std::fs::read_to_string(self.0.common_dir().join("shallow"))
            .map(|text| text.lines().map(str::to_owned).collect())
            .unwrap_or_default()
    }

    pub(super) fn tip(&self, name: &OsStr) -> Result<Option<String>, Problem> {
        if !name.as_bytes().starts_with(b"refs/") {
            return Err(Problem::Git("Select a branch or tag by its full ref name.".to_owned()));
        }
        let named = ask(self.0.read_command().args(["rev-parse", "--verify", "--quiet", "--end-of-options"]).arg(name))?;
        match named.status.code() {
            Some(0) => self.commit_id(&line(&named.stdout)).map(Some),
            Some(1) => Ok(None),
            _ => Err(self.explain(git_error(&named.stderr, named.status))),
        }
    }

    pub(super) fn commit_id(&self, oid: &str) -> Result<String, Problem> {
        validate_oid(oid).map_err(Problem::Git)?;
        let peeled = ask(
            self.0.read_command().args(["rev-parse", "--verify", "--end-of-options"]).arg(format!("{oid}^{{commit}}")),
        )?;
        if peeled.status.success() {
            return Ok(line(&peeled.stdout));
        }
        Err(if self.lacks(oid) { self.missing(oid) } else { self.explain(git_error(&peeled.stderr, peeled.status)) })
    }

    pub(super) fn merge_bases(&self, from: &str, to: &str) -> Result<Vec<String>, Problem> {
        let output = ask(self.0.read_command().args(["merge-base", "--all", from, to]))?;
        match output.status.code() {
            Some(0) => Ok(String::from_utf8_lossy(&output.stdout).lines().map(str::to_owned).collect()),
            Some(1) => Ok(Vec::new()),
            _ => Err(self.explain(git_error(&output.stderr, output.status))),
        }
    }

    pub(super) fn listed(&self, to: &str, from: &str) -> Result<Vec<String>, Problem> {
        let output = self.read(self.0.read_command().args(["rev-list", "--topo-order", "--reverse", to, "--not", from, "--"]))?;
        Ok(String::from_utf8_lossy(&output).lines().map(str::to_owned).collect())
    }

    pub(super) fn cut_short(&self, to: &str, from: &str) -> Result<bool, Problem> {
        let shallow = self.shallow();
        if shallow.is_empty() {
            return Ok(false);
        }
        let output = self.read(self.0.read_command().args(["rev-list", "--parents", to, "--not", from, "--"]))?;
        let output = String::from_utf8_lossy(&output);
        let family: HashMap<&str, Vec<&str>> = output
            .lines()
            .filter_map(|line| {
                let mut ids = line.split(' ');
                Some((ids.next()?, ids.collect()))
            })
            .collect();
        if family.keys().any(|oid| shallow.contains(*oid)) {
            return Ok(true);
        }
        for (oldest, _) in family.iter().filter(|(_, parents)| !parents.iter().any(|parent| family.contains_key(parent))) {
            if self.listed(from, oldest)?.iter().any(|oid| shallow.contains(oid)) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub(super) fn in_order(&self, picks: &[String]) -> Result<Vec<String>, Problem> {
        let wanted: HashSet<String> = picks.iter().cloned().collect();
        let mut command = self.0.read_command();
        command.args(["rev-list", "--topo-order", "--stdin"]);
        let at = Repository::places(command, (picks.join("\n") + "\n").into_bytes(), &wanted, &self.1)
            .map_err(|error| self.explain(error))?;
        let mut ordered = picks.to_vec();
        ordered.sort_by_key(|oid| std::cmp::Reverse(at.get(oid).copied()));
        Ok(ordered)
    }

    pub(crate) fn commits(&self, ids: &[String]) -> Result<Vec<Commit>, Problem> {
        let mut rows = Vec::with_capacity(ids.len());
        for page in ids.chunks(PAGE) {
            rows.extend(self.0.named_commits(page).map_err(|error| self.explain(error))?);
        }
        Ok(rows)
    }

    pub(crate) fn message(&self, oid: &str) -> Result<Message, Problem> {
        validate_oid(oid).map_err(Problem::Git)?;
        let raw = self.read(self.0.read_command().args([
            "log", "--no-walk=unsorted", "--no-patch", "--no-notes", "--no-show-signature", "--format=format:%B", oid, "--",
        ]))?;
        Ok(Message::parse(&String::from_utf8_lossy(&raw)))
    }

    pub(super) fn changed(&self, change: &Change) -> Result<(Vec<ChangedFile>, bool), Problem> {
        let (from, to) = (Rev::Commit(change.from.clone()), Rev::Commit(change.to.clone()));
        let missing = match self.at(&change.to, |repo| repo.compared_files(&from, &to, false)) {
            Ok((_, files)) => return Ok((files, false)),
            Err(missing @ Problem::Missing { .. }) => missing,
            Err(problem) => return Err(problem),
        };
        let listed = self.read(
            self.0
                .read_command()
                .args(["diff-tree", "-r", "--name-status", "--find-renames=100%", "--ignore-submodules=none", "--no-ext-diff", "-z"])
                .args([&change.from, &change.to])
                .arg("--"),
        )
        .map_err(|_| missing)?;
        Ok((parse_changed_files(&listed).map_err(Problem::Git)?, true))
    }

    pub(crate) fn group(&self, commit: &Commit) -> Result<Group, Problem> {
        let mut notes = Vec::new();
        let change = Change { from: self.start_of(commit, &mut notes), to: commit.oid.clone() };
        let (files, exact) = self.changed(&change)?;
        if exact {
            notes.push(Note::RenamesUnseen);
        }
        Ok(Group { commit: commit.clone(), change, files, notes })
    }

    pub(crate) fn patch(&self, change: &Change, file: Option<&ChangedFile>, options: DiffOptions) -> Result<Diff, Problem> {
        let (from, to) = (Rev::Commit(change.from.clone()), Rev::Commit(change.to.clone()));
        let Some(file) = file else {
            return self.at(&change.to, |repo| repo.compared_patch((&from, &to, false), None, None, options));
        };
        let mut first = OsString::from("--skip-to=");
        first.push(&file.path);
        self.at(&change.to, |repo| {
            for path in std::iter::once(&file.path).chain(&file.from) {
                validate_path(path)?;
            }
            repo.compared_ends(&from, &to, false)?;
            let mut command = repo.diff_command();
            command.args(patch_options(file.from.is_some(), options)).arg(first).args([&change.from, &change.to]).arg("--");
            command.args(&file.from).arg(&file.path);
            Ok(read_diff(command, None, false)?.shown_with(options).first_file())
        })
    }

    fn unlisted(&self, at: &str, error: String) -> Problem {
        let commit = match self.commit_id(at) {
            Ok(commit) => commit,
            Err(problem) => return problem,
        };
        match self.read(self.0.read_command().args(["log", "--no-walk=unsorted", "--no-patch", "--format=%T", &commit, "--"])) {
            Ok(tree) if self.lacks(&line(&tree)) => self.missing(&line(&tree)),
            _ => self.explain(error),
        }
    }

    pub(crate) fn file(&self, at: &str, path: &Path) -> Result<Found, Problem> {
        self.wanted()?;
        validate_oid(at).and_then(|()| validate_path(path)).map_err(Problem::Git)?;
        let nothing = |folder| Problem::NoFile { path: path.to_path_buf(), at: at.to_owned(), folder };
        let listed = checked(self.0.read_command().args(["ls-tree", "--full-tree", "-z", at, "--"]).arg(path));
        let listed = listed.map_err(|error| self.unlisted(at, error))?;
        let (mode, id) = entry(&listed, path).ok_or_else(|| nothing(false))?;
        if mode == b"160000" {
            return Ok(Found::Module(id));
        }
        if !matches!(mode, b"100644" | b"100755" | b"100664" | b"120000") {
            return Err(nothing(mode == b"040000"));
        }
        if self.lacks(&id) {
            return Err(self.missing(&id));
        }
        let contents = self.0.blob_head(&id, FILE_LIMIT).map_err(|error| self.explain(error))?;
        Ok(match mode {
            b"120000" => Found::Link(raw_path(&contents.bytes)),
            _ => Found::File { executable: mode == b"100755", contents },
        })
    }
}

fn entry<'a>(listed: &'a [u8], path: &Path) -> Option<(&'a [u8], String)> {
    listed.split(|&b| b == 0).find_map(|record| {
        let (fields, name) = record.split_at(record.iter().position(|&b| b == b'\t')?);
        if &name[1..] != path.as_os_str().as_bytes() {
            return None;
        }
        let mut fields = fields.split(|&b| b == b' ');
        let (mode, _, id) = (fields.next()?, fields.next()?, fields.next()?);
        Some((mode, String::from_utf8_lossy(id).into_owned()))
    })
}
