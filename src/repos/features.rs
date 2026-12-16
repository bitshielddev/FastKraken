use crate::{
    guard::Seen,
    notice, remotes,
    repository::{Repository, Run, checked, unrecorded, validate_oid},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::OsStr,
    fs,
    hash::{DefaultHasher, Hash, Hasher},
    path::{Path, PathBuf},
    time::Instant,
};

type Result<T> = std::result::Result<T, String>;
const LIST_REFS: &str = "%(refname)%00%(objectname)%00%(committerdate:unix)%00%(symref)%00%(upstream)%00%(upstream:remotename)";

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Tip {
    pub(crate) oid: String,
    pub(crate) time: i64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Branch {
    pub(crate) local: Option<Tip>,
    pub(crate) remote: BTreeMap<String, Tip>,
    upstream: Option<String>,
}

impl Branch {
    fn newest(&self) -> i64 {
        self.local
            .iter()
            .chain(self.remote.values())
            .map(|tip| tip.time)
            .max()
            .unwrap_or(0)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Refs {
    common: PathBuf,
    remotes: BTreeSet<String>,
    defaults: BTreeMap<String, String>,
    branches: BTreeMap<String, Branch>,
}

impl Refs {
    pub(crate) fn branch(&self, name: &str) -> Option<&Branch> {
        self.branches.get(name)
    }

    pub(crate) fn default_branch(&self, remote: Option<&str>) -> Option<&str> {
        let remote = remote.or_else(|| self.primary());
        if let Some(default) = remote.and_then(|name| self.defaults.get(name)) {
            return Some(default);
        }
        ["main", "master"]
            .into_iter()
            .find(|name| {
                self.branches.get(*name).is_some_and(|branch| {
                    remote.is_some_and(|remote| branch.remote.contains_key(remote))
                })
            })
            .or_else(|| {
                ["main", "master"].into_iter().find(|name| {
                    self.branches
                        .get(*name)
                        .is_some_and(|branch| branch.local.is_some())
                })
            })
    }

    pub(crate) fn primary(&self) -> Option<&str> {
        self.remotes
            .get("origin")
            .or_else(|| self.remotes.first())
            .map(String::as_str)
    }

    pub(crate) fn default_tip(&self) -> Option<(&str, &Tip)> {
        let remote = self.primary();
        let name = self.default_branch(remote)?;
        let branch = self.branches.get(name)?;
        let tip = remote
            .and_then(|remote| branch.remote.get(remote))
            .or(branch.local.as_ref())?;
        Some((name, tip))
    }

    pub(crate) fn hosting_target(&self, name: &str) -> Option<crate::overview::hosted::FeatureTarget> {
        use crate::overview::hosted::FeatureTarget;
        if self.default_branch(None) == Some(name) {
            return None;
        }
        let branch = self.branch(name)?;
        if let Some(upstream) = branch.upstream.as_deref()
            && let Some((remote, tracking)) = upstream.strip_prefix("refs/remotes/").and_then(|reference| remote_branch(&self.remotes, reference))
            && (tracking == name || self.default_branch(Some(remote)) != Some(tracking))
        {
            let oid = self.reference(upstream).map(|tip| tip.oid.clone());
            return Some(FeatureTarget { remote: remote.to_owned(), branch: tracking.to_owned(), oid });
        }
        let (remote, oid) = match self.remote_tip(branch) {
            Some((remote, tip)) => (remote, Some(tip.oid.clone())),
            None if branch.remote.is_empty() => (self.primary()?, None),
            None => return None,
        };
        Some(FeatureTarget { remote: remote.to_owned(), branch: name.to_owned(), oid })
    }

    fn reference(&self, name: &str) -> Option<&Tip> {
        if let Some(local) = name.strip_prefix("refs/heads/") {
            return self.branches.get(local)?.local.as_ref();
        }
        let (remote, branch) = remote_branch(&self.remotes, name.strip_prefix("refs/remotes/")?)?;
        self.branches.get(branch)?.remote.get(remote)
    }

    fn remote_tip<'a>(&'a self, branch: &'a Branch) -> Option<(&'a str, &'a Tip)> {
        let mut found = branch.remote.iter();
        if branch.remote.len() == 1 {
            return found.next().map(|(remote, tip)| (remote.as_str(), tip));
        }
        let name = self.primary()?;
        branch.remote.get(name).map(|tip| (name, tip))
    }
}

fn remote_branch<'a>(remotes: &BTreeSet<String>, name: &'a str) -> Option<(&'a str, &'a str)> {
    name.match_indices('/')
        .rev()
        .filter_map(|(index, _)| name.split_at_checked(index))
        .find_map(|(remote, tail)| remotes.contains(remote).then_some((remote, &tail[1..])))
        .or_else(|| name.split_once('/'))
}

pub(crate) fn read(repo: &Repository, deadline: Instant) -> Result<Refs> {
    let config = fs::read_to_string(repo.common_dir().join("config")).unwrap_or_default();
    let mut command = repo.read_command();
    command.args([
        "for-each-ref",
        &format!("--format={LIST_REFS}"),
        "refs/heads",
        "refs/remotes",
    ]);
    let bytes = unrecorded(&mut command, deadline)?;
    Ok(parse(
        repo.common_dir(),
        crate::overview::fingerprint::remotes(&config),
        &bytes,
    ))
}

fn parse(common: &Path, remotes: Vec<String>, bytes: &[u8]) -> Refs {
    let mut refs = Refs {
        common: common.to_owned(),
        remotes: remotes.into_iter().collect(),
        ..Refs::default()
    };
    let rows: Vec<[&str; 6]> = bytes
        .split(|&byte| byte == b'\n')
        .filter_map(|row| {
            str::from_utf8(row)
                .ok()?
                .split('\0')
                .collect::<Vec<_>>()
                .try_into()
                .ok()
        })
        .collect();
    for [reference, _, _, symbolic, _, upstream_remote] in &rows {
        if let Some(remote) = reference
            .strip_prefix("refs/remotes/")
            .and_then(|name| name.strip_suffix("/HEAD"))
            && let Some(target) = symbolic.strip_prefix(&format!("refs/remotes/{remote}/"))
            && target != "HEAD"
        {
            refs.remotes.insert(remote.to_owned());
            refs.defaults.insert(remote.to_owned(), target.to_owned());
        }
        if !upstream_remote.is_empty() && *upstream_remote != "." {
            refs.remotes.insert((*upstream_remote).to_owned());
        }
    }
    for [reference, oid, time, symbolic, upstream, _] in rows {
        if !symbolic.is_empty() || validate_oid(oid).is_err() {
            continue;
        }
        let tip = Tip {
            oid: oid.to_owned(),
            time: time.parse().unwrap_or(0),
        };
        if let Some(name) = reference.strip_prefix("refs/heads/") {
            let branch = refs.branches.entry(name.to_owned()).or_default();
            branch.local = Some(tip);
            branch.upstream = (!upstream.is_empty()).then(|| upstream.to_owned());
        } else if let Some((remote, name)) = reference
            .strip_prefix("refs/remotes/")
            .and_then(|name| remote_branch(&refs.remotes, name))
            && name != "HEAD"
        {
            refs.branches
                .entry(name.to_owned())
                .or_default()
                .remote
                .insert(remote.to_owned(), tip);
        }
    }
    refs
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Feature {
    pub(crate) name: String,
    pub(crate) repositories: usize,
    pub(crate) activity: i64,
}

pub(crate) fn catalog<'a>(
    repositories: impl IntoIterator<Item = (&'a Path, &'a Refs)>,
    pinned: &[String],
) -> Vec<Feature> {
    let mut found: BTreeMap<&str, (BTreeSet<&Path>, i64)> = BTreeMap::new();
    for (path, refs) in repositories {
        let default = refs.default_branch(None);
        for (name, branch) in &refs.branches {
            if default == Some(name.as_str()) || name == "HEAD" {
                continue;
            }
            let (unique, activity) = found.entry(name).or_default();
            let common = if refs.common.as_os_str().is_empty() {
                path
            } else {
                refs.common.as_path()
            };
            unique.insert(common);
            *activity = (*activity).max(branch.newest());
        }
    }
    for name in pinned {
        found.entry(name).or_default();
    }
    let mut features: Vec<Feature> = found
        .into_iter()
        .filter(|(name, (unique, _))| {
            unique.len() > 1 || pinned.iter().any(|pinned| pinned == name)
        })
        .map(|(name, (unique, activity))| Feature {
            name: name.to_owned(),
            repositories: unique.len(),
            activity,
        })
        .collect();
    features.sort_by(|one, two| {
        two.activity
            .cmp(&one.activity)
            .then_with(|| one.name.cmp(&two.name))
    });
    features
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct Matrix {
    pub(crate) upstream: Option<(usize, usize)>,
    pub(crate) default: Option<(usize, usize)>,
}

pub(crate) fn matrix(
    repo: &Repository,
    refs: &Refs,
    name: &str,
    deadline: Instant,
) -> Result<Matrix> {
    let Some(branch) = refs.branch(name) else {
        return Ok(Matrix::default());
    };
    let (reference, tip) = match &branch.local {
        Some(tip) => (format!("refs/heads/{name}"), tip),
        None => {
            let Some((remote, tip)) = refs.remote_tip(branch) else {
                return Ok(Matrix::default());
            };
            (format!("refs/remotes/{remote}/{name}"), tip)
        }
    };
    let upstream = branch
        .upstream
        .as_deref()
        .and_then(|name| refs.reference(name));
    let default = refs.default_tip().map(|(_, tip)| tip);
    let mut format = "%(refname)%00%(objectname)".to_owned();
    for base in [upstream, default].into_iter().flatten() {
        format.push_str(&format!("%00%(ahead-behind:{})", base.oid));
    }
    if upstream.is_none() && default.is_none() {
        return Ok(Matrix::default());
    }
    let mut command = repo.read_command();
    command.args([
        "for-each-ref",
        "--count=1",
        &format!("--format={format}"),
        "--",
        &reference,
    ]);
    let raw = unrecorded(&mut command, deadline)?;
    let line = str::from_utf8(&raw).map_err(|err| err.to_string())?;
    let mut fields = line.trim_end_matches('\n').split('\0');
    if fields.next() != Some(reference.as_str()) || fields.next() != Some(tip.oid.as_str()) {
        return Err(format!("{name} changed since it was checked."));
    }
    Ok(Matrix {
        upstream: upstream.and_then(|_| fields.next().and_then(counts)),
        default: default.and_then(|_| fields.next().and_then(counts)),
    })
}

fn counts(value: &str) -> Option<(usize, usize)> {
    let mut numbers = value.split_ascii_whitespace();
    Some((numbers.next()?.parse().ok()?, numbers.next()?.parse().ok()?))
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Action {
    Create,
    Push,
    PullRequest,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct Plan {
    name: String,
    reference: String,
    tip: String,
    push: Option<Push>,
    page: Option<String>,
    action: Action,
}

impl Plan {
    pub(super) fn tips(&self) -> (String, String) {
        let before = self
            .push
            .as_ref()
            .and_then(|push| push.before.clone())
            .unwrap_or_else(|| self.tip.clone());
        (before, self.tip.clone())
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct Push {
    remote: String,
    branch: String,
    before: Option<String>,
    track: bool,
    address: u64,
}

fn config(repo: &Repository, key: &str) -> Result<Option<String>> {
    let result = repo
        .read_command()
        .args(["config", "--get", "--", key])
        .run()
        .map_err(|err| err.to_string())?;
    match result.status.code() {
        Some(0) => Ok(Some(
            String::from_utf8_lossy(&result.stdout)
                .trim_end()
                .to_owned(),
        )),
        Some(1) => Ok(None),
        _ => Err(crate::repository::git_error(&result.stderr, result.status)),
    }
}

fn choose_remote(repo: &Repository, branch: &str) -> Result<String> {
    let named = checked(repo.read_command().arg("remote"))?;
    let listed: Vec<&str> = str::from_utf8(&named)
        .map_err(|err| err.to_string())?
        .lines()
        .collect();
    for setting in [
        format!("branch.{branch}.pushRemote"),
        "remote.pushDefault".into(),
    ] {
        if let Some(remote) = config(repo, &setting)? {
            return listed
                .contains(&remote.as_str())
                .then_some(remote)
                .ok_or_else(|| format!("{setting} names a remote that no longer exists."));
        }
    }
    match listed.as_slice() {
        _ if listed.contains(&"origin") => Ok("origin".into()),
        [only] => Ok((*only).to_owned()),
        [] => Err("No remotes are configured.".into()),
        _ => Err("This repository has several remotes. Choose where to push from its tab.".into()),
    }
}

fn comparison(repo: &Repository, here: &str, there: &str) -> Result<(usize, usize)> {
    let raw = checked(repo.read_command().args([
        "rev-list",
        "--left-right",
        "--count",
        &format!("{here}...{there}"),
        "--",
    ]))?;
    counts(&String::from_utf8_lossy(&raw))
        .ok_or_else(|| "Git did not return ahead and behind counts.".to_owned())
}

fn push_for(repo: &Repository, branch: &str, tip: &str, open: bool) -> Result<(Push, bool)> {
    let upstream = remotes::checked_branch(repo, branch, tip, false)?;
    let (remote, destination, before, track) = match upstream {
        Some(upstream) => {
            let remote = upstream
                .remote
                .to_str()
                .filter(|remote| *remote != ".")
                .ok_or("This branch tracks a local branch. Set a remote upstream from its tab.")?;
            let there = upstream
                .remote_ref
                .to_str()
                .and_then(|reference| reference.strip_prefix("refs/heads/"))
                .ok_or("The upstream is not a remote branch.")?;
            let before = repo.resolve(&upstream.tracking_ref).map_err(|_| {
                format!(
                    "{remote}/{there} no longer exists. Fetch or choose its upstream from its tab."
                )
            })?;
            (remote.to_owned(), there.to_owned(), Some(before), false)
        }
        None => {
            let remote = choose_remote(repo, branch)?;
            let before = repo
                .resolve(OsStr::new(&format!("refs/remotes/{remote}/{branch}")))
                .ok();
            (remote, branch.to_owned(), before, true)
        }
    };
    remotes::validate_name(&remote)?;
    let needs_push = match &before {
        Some(before) => {
            let (ahead, behind) = comparison(repo, tip, before)?;
            if behind > 0 && (!open || ahead > 0) {
                return Err(format!(
                    "{remote}/{destination} has {} this branch does not. Pull first.",
                    notice::commits(behind)
                ));
            }
            ahead > 0
        }
        None => true,
    };
    let mut hash = DefaultHasher::new();
    checked(
        repo.read_command()
            .args(["remote", "get-url", "--all", "--push", "--", &remote]),
    )?
    .hash(&mut hash);
    Ok((
        Push {
            remote,
            branch: destination,
            before,
            track,
            address: hash.finish(),
        },
        needs_push,
    ))
}

fn github_page(repo: &Repository, remote: &str, push: bool) -> Option<String> {
    let mut command = repo.read_command();
    command.args(["remote", "get-url", "--all"]);
    if push {
        command.arg("--push");
    }
    let urls = checked(command.args(["--", remote])).ok()?;
    let mut urls = str::from_utf8(&urls).ok()?.lines();
    let url = urls.next().filter(|_| urls.next().is_none())?;
    crate::address::web_address(url).filter(|page| crate::auth::github_repo(page).is_some())
}

fn request_page(repo: &Repository, refs: &Refs, remote: &str, destination: &str) -> Result<String> {
    let head =
        github_page(repo, remote, true).ok_or("The feature branch has no GitHub destination.")?;
    let parent =
        github_page(repo, "upstream", false).filter(|page| !page.eq_ignore_ascii_case(&head));
    let base = parent.as_deref().unwrap_or(&head);
    let base_remote = if parent.is_some() { "upstream" } else { remote };
    let branch = refs.default_branch(Some(base_remote)).unwrap_or("main");
    if branch == destination && base == head {
        return Err("This branch is the default branch on GitHub.".into());
    }
    crate::pull_request::page(base, &head, branch, destination)
        .ok_or_else(|| "GitHub has no compare page for this branch.".to_owned())
}

pub(super) fn prepare(
    repo: &Repository,
    action: Action,
    name: &str,
    head: &str,
) -> Result<(Plan, String)> {
    if let Some(problem) = crate::refs::name_problem(crate::refs::Kind::Branch, name, []) {
        return Err(problem);
    }
    let read_refs = || read(repo, Instant::now() + crate::overview::DEADLINE);
    if action == Action::Create {
        let refs = read_refs()?;
        if refs.branch(name).is_some() {
            return Err(format!("{name} already exists here or on a remote."));
        }
        let detail = format!("Create and switch to {name} from {}.", notice::short(head));
        return Ok((
            Plan {
                name: name.to_owned(),
                reference: "HEAD".into(),
                tip: head.to_owned(),
                action,
                push: None,
                page: None,
            },
            detail,
        ));
    }
    let reference = format!("refs/heads/{name}");
    let local = repo.resolve(OsStr::new(&reference));
    if action == Action::PullRequest && local.is_err() {
        let refs = read_refs()?;
        let (remote, tip) = refs
            .branch(name)
            .and_then(|branch| refs.remote_tip(branch))
            .ok_or_else(|| format!("No published branch named {name} was found."))?;
        let reference = format!("refs/remotes/{remote}/{name}");
        let page = request_page(repo, &refs, remote, name)?;
        let plan = Plan {
            name: name.to_owned(),
            reference,
            tip: tip.oid.clone(),
            action,
            push: None,
            page: Some(page),
        };
        return Ok((plan, "Open the comparison on GitHub.".into()));
    }
    let tip = local.map_err(|_| format!("Create a local branch for {name} first."))?;
    let (push, needs_push) = push_for(repo, name, &tip, action == Action::PullRequest)?;
    let destination = format!("{}/{}", push.remote, push.branch);
    let mut page = None;
    let detail = match action {
        Action::Push if !needs_push => return Err(format!("{destination} is already up to date.")),
        Action::Push if push.before.is_none() => format!("Publish {name} to {destination}."),
        Action::Push => format!("Push {name} to {destination}."),
        Action::PullRequest => {
            page = Some(request_page(
                repo,
                &read_refs()?,
                &push.remote,
                &push.branch,
            )?);
            if needs_push {
                format!("Push {name} to {destination}, then open GitHub.")
            } else {
                "Open the comparison on GitHub.".into()
            }
        }
        Action::Create => unreachable!(),
    };
    Ok((
        Plan {
            name: name.to_owned(),
            reference,
            tip,
            action,
            push: needs_push.then_some(push),
            page,
        },
        detail,
    ))
}

pub(super) fn execute(
    repo: &Repository,
    seen: &Seen,
    plan: &Plan,
) -> Result<(String, Option<String>)> {
    repo.expect_no_operation()?;
    repo.expect_checkout(seen)?;
    let branch = OsStr::new(&plan.name);
    if plan.action == Action::Create {
        checked(repo.command().args([
            "switch",
            "--no-guess",
            "--no-track",
            "--no-overwrite-ignore",
            "-c",
            &plan.name,
            &plan.tip,
        ]))?;
        return Ok((format!("Created and switched to {}.", plan.name), None));
    }
    repo.expect_ref(OsStr::new(&plan.reference), &plan.tip)?;
    let detail = if let Some(push) = &plan.push {
        let (sent, _) = crate::push_to::send_tracked(
            repo,
            branch,
            &plan.tip,
            &push.remote,
            OsStr::new(&push.branch),
            push.track,
        )?;
        match sent {
            crate::push_to::Sent::Created => format!("Published {}/{}.", push.remote, push.branch),
            crate::push_to::Sent::Already => {
                format!("{}/{} is up to date.", push.remote, push.branch)
            }
            crate::push_to::Sent::Moved(count) => format!(
                "Pushed {} to {}/{}.",
                notice::commits(count),
                push.remote,
                push.branch
            ),
        }
    } else {
        "GitHub comparison is ready.".into()
    };
    Ok((detail, plan.page.clone()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::repository::tests::Fixture;

    const OID: &str = "1111111111111111111111111111111111111111";

    #[test]
    fn feature_discovery_uses_distinct_repositories_remote_defaults_and_newest_tips() {
        let row = |refname: &str, time: i64, symbolic: &str| {
            format!("{refname}\0{OID}\0{time}\0{symbolic}\0\0\n")
        };
        let one = parse(
            Path::new("/r/one/.git"),
            vec!["team/lake".into()],
            [
                row(
                    "refs/remotes/team/lake/HEAD",
                    0,
                    "refs/remotes/team/lake/trunk",
                ),
                row("refs/remotes/team/lake/trunk", 150, ""),
                row("refs/remotes/team/lake/feature/ice", 50, ""),
                row("refs/heads/old", 12, ""),
            ]
            .concat()
            .as_bytes(),
        );
        let two = parse(
            Path::new("/r/two/.git"),
            vec!["origin".into()],
            [
                row("refs/heads/main", 160, ""),
                row("refs/heads/trunk", 148, ""),
                row("refs/heads/feature/ice", 75, ""),
                row("refs/remotes/origin/old", 20, ""),
            ]
            .concat()
            .as_bytes(),
        );
        assert_eq!(one.default_branch(None), Some("trunk"));
        assert!(
            one.branch("feature/ice")
                .unwrap()
                .remote
                .contains_key("team/lake")
        );
        assert!(
            catalog(
                [
                    (Path::new("/r/one"), &one),
                    (Path::new("/r/worktree"), &one)
                ],
                &[]
            )
            .is_empty()
        );
        let features = catalog(
            [(Path::new("/r/one"), &one), (Path::new("/r/two"), &two)],
            &["waiting".into()],
        );
        assert_eq!(
            features
                .into_iter()
                .map(|feature| (feature.name, feature.repositories, feature.activity))
                .collect::<Vec<_>>(),
            [
                ("feature/ice".to_owned(), 2, 75),
                ("old".to_owned(), 2, 20),
                ("waiting".to_owned(), 0, 0)
            ]
        );
    }

    #[test]
    fn feature_creation_starts_at_each_checkout_and_push_publishes_without_forcing() {
        let f = Fixture::new();
        f.git(&["commit", "--allow-empty", "-m", "Begin on main"]);
        let bare = f.dir.join("remote.git");
        checked(
            f.repo
                .command()
                .args(["init", "--quiet", "--bare"])
                .arg(&bare),
        )
        .unwrap();
        f.git(&["remote", "add", "origin", bare.to_str().unwrap()]);
        f.git(&["push", "-u", "origin", "main"]);
        f.git(&["switch", "-c", "other"]);
        f.git(&["commit", "--allow-empty", "-m", "Move the current branch"]);
        let head = f.repo.resolve(OsStr::new("HEAD")).unwrap();
        let other = Seen {
            head_ref: Some("refs/heads/other".into()),
            head: Some(head.clone()),
        };
        let (create, _) = prepare(&f.repo, Action::Create, "feature/ice", &head).unwrap();
        execute(&f.repo, &other, &create).unwrap();
        let feature = Seen {
            head_ref: Some("refs/heads/feature/ice".into()),
            head: Some(head.clone()),
        };
        f.repo.expect_checkout(&feature).unwrap();
        assert!(
            remotes::checked_branch(&f.repo, "feature/ice", &head, true)
                .unwrap()
                .is_none()
        );
        assert!(prepare(&f.repo, Action::Create, "feature/ice", &head).is_err());
        let (push, _) = prepare(&f.repo, Action::Push, "feature/ice", &head).unwrap();
        execute(&f.repo, &feature, &push).unwrap();
        assert!(
            remotes::checked_branch(&f.repo, "feature/ice", &head, true)
                .unwrap()
                .is_some()
        );
        assert!(
            prepare(&f.repo, Action::Push, "feature/ice", &head)
                .unwrap_err()
                .contains("already up to date")
        );
        let until = Instant::now() + crate::overview::DEADLINE;
        let found = read(&f.repo, until).unwrap();
        assert_eq!(
            matrix(&f.repo, &found, "feature/ice", until).unwrap(),
            Matrix {
                upstream: Some((0, 0)),
                default: Some((1, 0))
            }
        );
    }

    #[test]
    fn published_remote_feature_opens_the_existing_github_compare_flow_without_pushing() {
        let f = Fixture::new();
        f.git(&["commit", "--allow-empty", "-m", "Begin on main"]);
        f.git(&["remote", "add", "origin", "git@github.com:Cedar/trail.git"]);
        let head = f.repo.resolve(OsStr::new("HEAD")).unwrap();
        f.git(&["update-ref", "refs/remotes/origin/main", &head]);
        f.git(&["update-ref", "refs/remotes/origin/feature/ice", &head]);
        let seen = Seen {
            head_ref: Some("refs/heads/main".into()),
            head: Some(head.clone()),
        };
        let (plan, _) = prepare(&f.repo, Action::PullRequest, "feature/ice", &head).unwrap();
        assert!(plan.push.is_none());
        assert_eq!(
            execute(&f.repo, &seen, &plan).unwrap().1.as_deref(),
            Some("https://github.com/Cedar/trail/compare/main...feature/ice?expand=1")
        );
        f.repo.expect_checkout(&seen).unwrap();
    }
}
