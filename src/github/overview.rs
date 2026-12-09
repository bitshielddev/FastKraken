use super::{
    Client, Error, PullState, RunState, branch_name, clean_secret, epoch_of, full_name,
    invalid_response, plain_text, rate_limited, read_reply, status_error, validate_destination,
};
use serde_json::{Map, Value, json};
use std::time::{SystemTime, UNIX_EPOCH};
use ureq::http::HeaderMap;

const LOW_BUDGET: u64 = 500;
const MIN_RETRY: i64 = 60;
const PULL_FIELDS: &str = r#"
fragment OverviewPull on PullRequest {
  number
  title
  state
  isDraft
  headRefName
  headRefOid
  headRepository { nameWithOwner }
  repository { nameWithOwner }
  statusCheckRollup { ...OverviewChecks }
}"#;
const CHECK_FIELDS: &str = r#"
fragment OverviewChecks on StatusCheckRollup {
  state
  contexts(first: 30) {
    checkRunCountsByState { state count }
    statusContextCountsByState { state count }
    nodes {
      __typename
      ... on CheckRun { name conclusion status }
      ... on StatusContext { context state }
    }
  }
}"#;

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub(crate) struct Target {
    pub(crate) owner: String,
    pub(crate) name: String,
    pub(crate) branch: Option<String>,
}

impl Target {
    pub(crate) fn from_remote(url: &str, branch: Option<String>) -> Option<Self> {
        let page = crate::address::web_address(url)?;
        let (owner, name) = page.strip_prefix("https://github.com/")?.split_once('/')?;
        validate_destination(owner, name).ok()?;
        Some(Self {
            owner: owner.to_owned(),
            name: name.to_owned(),
            branch,
        })
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct Batch {
    pub(crate) repositories: Vec<RepositoryResult>,
    pub(crate) retry_at: Option<i64>,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct RepositoryResult {
    pub(crate) pull: Option<Pull>,
    pub(crate) default_branch: Option<CommitChecks>,
    pub(crate) unavailable: Option<Unavailable>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Unavailable {
    Access,
    Response,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Pull {
    pub(crate) number: u64,
    pub(crate) title: String,
    pub(crate) state: PullState,
    pub(crate) page: String,
    pub(crate) head_sha: String,
    pub(crate) checks: Option<Checks>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct CommitChecks {
    pub(crate) branch: String,
    pub(crate) oid: String,
    pub(crate) checks: Option<Checks>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Checks {
    pub(crate) state: RunState,
    pub(crate) counts: Counts,
    pub(crate) failed_names: Vec<String>,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct Counts {
    pub(crate) running: u32,
    pub(crate) passed: u32,
    pub(crate) failed: u32,
    pub(crate) skipped: u32,
}

impl Checks {
    pub(crate) fn from_runs(runs: &[super::CheckRun]) -> Option<Self> {
        let mut counts = Counts::default();
        let mut failed_names = Vec::new();
        for run in runs {
            counts.add(run.state, 1);
            if run.state == RunState::Failed && failed_names.len() < 3 {
                failed_names.push(run.name.chars().take(160).collect());
            }
        }
        Some(Self { state: counts.state()?, counts, failed_names })
    }
}

impl Counts {
    fn add(&mut self, state: RunState, count: u32) {
        let slot = match state {
            RunState::Running => &mut self.running,
            RunState::Passed => &mut self.passed,
            RunState::Failed => &mut self.failed,
            RunState::Skipped => &mut self.skipped,
        };
        *slot = slot.saturating_add(count);
    }

    pub(crate) fn total(self) -> u32 {
        self.running
            .saturating_add(self.passed)
            .saturating_add(self.failed)
            .saturating_add(self.skipped)
    }

    fn state(self) -> Option<RunState> {
        if self.failed > 0 {
            Some(RunState::Failed)
        } else if self.running > 0 {
            Some(RunState::Running)
        } else if self.passed > 0 {
            Some(RunState::Passed)
        } else if self.skipped > 0 {
            Some(RunState::Skipped)
        } else {
            None
        }
    }
}

fn query(targets: &[Target]) -> Result<Value, Error> {
    let mut definitions = Vec::new();
    let mut values = Map::new();
    let mut fields = String::new();
    for (index, target) in targets.iter().enumerate() {
        validate_destination(&target.owner, &target.name)?;
        let owner = format!("owner{index}");
        let name = format!("name{index}");
        definitions.extend([format!("${owner}: String!"), format!("${name}: String!")]);
        values.insert(owner.clone(), json!(target.owner));
        values.insert(name.clone(), json!(target.name));

        fields.push_str(&format!(
            "r{index}: repository(owner: ${owner}, name: ${name}) {{
               nameWithOwner
               defaultBranchRef {{ name target {{ ... on Commit {{ oid statusCheckRollup {{ ...OverviewChecks }} }} }} }}"
        ));
        if let Some(branch) = &target.branch {
            let head = format!("head{index}");
            let qualified = format!("ref{index}");
            definitions.extend([
                format!("${head}: String!"),
                format!("${qualified}: String!"),
            ]);
            values.insert(head.clone(), json!(branch));
            values.insert(qualified.clone(), json!(format!("refs/heads/{branch}")));
            fields.push_str(&format!(
                " current: ref(qualifiedName: ${qualified}) {{
                    associatedPullRequests(states: [OPEN, MERGED, CLOSED], first: 1, orderBy: {{field: UPDATED_AT, direction: DESC}}) {{ nodes {{ ...OverviewPull }} }}
                  }}
                  closed: pullRequests(headRefName: ${head}, states: [MERGED, CLOSED], first: 1, orderBy: {{field: UPDATED_AT, direction: DESC}}) {{ nodes {{ ...OverviewPull }} }}"
            ));
        }
        fields.push_str(" } ");
    }
    let pull_fields = if targets.iter().any(|target| target.branch.is_some()) {
        PULL_FIELDS
    } else {
        ""
    };
    Ok(json!({
        "query": format!("query Overview({}) {{ rateLimit {{ cost remaining resetAt }} {fields} }} {pull_fields} {CHECK_FIELDS}", definitions.join(", ")),
        "variables": values
    }))
}

#[derive(Default)]
struct Limits {
    retry_after: Option<i64>,
    remaining: Option<u64>,
    reset: Option<i64>,
}

impl Limits {
    fn read(headers: &HeaderMap) -> Self {
        let value = |name| headers.get(name).and_then(|header| header.to_str().ok());
        Self {
            retry_after: value("retry-after")
                .and_then(|value| value.parse().ok())
                .filter(|value| *value >= 0),
            remaining: value("x-ratelimit-remaining").and_then(|value| value.parse().ok()),
            reset: value("x-ratelimit-reset").and_then(|value| value.parse().ok()),
        }
    }

    fn retry_at(&self, status: u16, data: &Value, errors: &[Value], now: i64) -> Option<i64> {
        let remaining = self
            .remaining
            .or_else(|| data["data"]["rateLimit"]["remaining"].as_u64());
        let primary = remaining.is_some_and(|remaining| remaining < LOW_BUDGET);
        let limited = rate_limited(status, data) || errors.iter().any(limit_error);
        if !(primary || limited) {
            return None;
        }
        let reset = self.reset.or_else(|| {
            data["data"]["rateLimit"]["resetAt"]
                .as_str()
                .and_then(epoch_of)
        });
        let retry_after = self
            .retry_after
            .map(|seconds| now.saturating_add(seconds.max(1)));
        let primary_reset = reset.filter(|reset| primary && *reset > now);
        Some(
            retry_after
                .max(primary_reset)
                .unwrap_or_else(|| now.saturating_add(MIN_RETRY)),
        )
    }
}

impl Client {
    pub(crate) fn overview(&self, token: &str, targets: &[Target]) -> Result<Batch, Error> {
        if targets.is_empty() {
            return Ok(Batch::default());
        }
        self.offline()?;
        if !clean_secret(token) {
            return Err(Error::Unauthorized(
                "The GitHub authorisation is unavailable.".into(),
            ));
        }
        let payload = query(targets)?;
        let raw = self
            .http
            .post(format!("{}/graphql", self.api))
            .header("Authorization", format!("Bearer {token}"))
            .header("Accept", "application/json")
            .header("Content-Type", "application/json")
            .send(payload.to_string());
        let limits = raw
            .as_ref()
            .ok()
            .map(|response| Limits::read(response.headers()))
            .unwrap_or_default();
        let reply = read_reply(raw, false)?;
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |since| since.as_secs() as i64);
        response(reply.status, &reply.json, targets, &limits, now)
    }
}

fn error_type(error: &Value) -> Option<&str> {
    error["type"]
        .as_str()
        .or_else(|| error["extensions"]["type"].as_str())
        .or_else(|| error["extensions"]["code"].as_str())
}

fn limit_error(error: &Value) -> bool {
    error_type(error) == Some("RATE_LIMITED")
        || error["message"]
            .as_str()
            .is_some_and(|message| message.to_ascii_lowercase().contains("rate limit"))
}

fn access_error(error: &Value) -> bool {
    matches!(
        error_type(error),
        Some("NOT_FOUND" | "FORBIDDEN" | "UNAUTHORIZED" | "INSUFFICIENT_SCOPES")
    ) || error["message"].as_str().is_some_and(|message| {
        message
            .to_ascii_lowercase()
            .contains("resource not accessible")
    })
}

fn response(
    status: u16,
    body: &Value,
    targets: &[Target],
    limits: &Limits,
    now: i64,
) -> Result<Batch, Error> {
    let errors = body["errors"]
        .as_array()
        .map_or([].as_slice(), Vec::as_slice);
    let retry_at = limits.retry_at(status, body, errors, now);
    let limited =
        rate_limited(status, body) || limits.remaining == Some(0) || errors.iter().any(limit_error);
    if status != 200 {
        return if limited {
            Ok(Batch {
                repositories: Vec::new(),
                retry_at,
            })
        } else {
            Err(status_error(status, body))
        };
    }
    let Some(data) = body["data"].as_object() else {
        if limited {
            return Ok(Batch {
                repositories: Vec::new(),
                retry_at,
            });
        }
        if errors.iter().any(access_error) {
            return Err(Error::Denied(
                "GitHub did not grant access to the requested information.".into(),
            ));
        }
        return Err(invalid_response());
    };
    let repositories = targets
        .iter()
        .enumerate()
        .map(|(index, target)| {
            let alias = format!("r{index}");
            let unavailable = errors
                .iter()
                .filter(|error| {
                    error["path"].get(0).and_then(Value::as_str) == Some(alias.as_str())
                })
                .fold(None, |found, error| {
                    if access_error(error) {
                        Some(Unavailable::Access)
                    } else {
                        found.or(Some(Unavailable::Response))
                    }
                });
            repository(
                data.get(&alias).unwrap_or(&Value::Null),
                target,
                unavailable,
            )
        })
        .collect();
    Ok(Batch {
        repositories,
        retry_at,
    })
}

fn repository(
    value: &Value,
    target: &Target,
    unavailable: Option<Unavailable>,
) -> RepositoryResult {
    let Some(repository) = full_name(&value["nameWithOwner"]) else {
        return RepositoryResult {
            unavailable: unavailable.or(Some(Unavailable::Response)),
            ..RepositoryResult::default()
        };
    };
    let pull = target.branch.as_deref().and_then(|branch| {
        let current = &value["current"]["associatedPullRequests"]["nodes"][0];
        let closed = &value["closed"]["nodes"][0];
        pull(current, branch).or_else(|| {
            let head = closed["headRepository"]["nameWithOwner"].as_str()?;
            head.eq_ignore_ascii_case(&repository)
                .then(|| pull(closed, branch))
                .flatten()
        })
    });
    let default = &value["defaultBranchRef"];
    let default_branch = branch_name(&default["name"])
        .zip(oid(&default["target"]["oid"]))
        .map(|(branch, oid)| CommitChecks {
            branch,
            oid,
            checks: checks(&default["target"]["statusCheckRollup"]),
        });
    RepositoryResult {
        pull,
        default_branch,
        unavailable,
    }
}

fn oid(value: &Value) -> Option<String> {
    let oid = value.as_str()?;
    (matches!(oid.len(), 40 | 64) && oid.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .then(|| oid.to_ascii_lowercase())
}

fn pull(value: &Value, branch: &str) -> Option<Pull> {
    if value["headRefName"] != branch {
        return None;
    }
    let number = value["number"].as_u64().filter(|number| *number > 0)?;
    let repository = full_name(&value["repository"]["nameWithOwner"])?;
    let state = match value["state"].as_str()? {
        "OPEN" if value["isDraft"].as_bool().unwrap_or(false) => PullState::Draft,
        "OPEN" => PullState::Open,
        "MERGED" => PullState::Merged,
        "CLOSED" => PullState::Closed,
        _ => return None,
    };
    Some(Pull {
        number,
        title: plain_text(&value["title"], 300)
            .unwrap_or_else(|| format!("Pull request #{number}")),
        state,
        page: format!("https://github.com/{repository}/pull/{number}"),
        head_sha: oid(&value["headRefOid"])?,
        checks: checks(&value["statusCheckRollup"]),
    })
}

fn status_state(state: &str) -> Option<RunState> {
    match state {
        "SUCCESS" => Some(RunState::Passed),
        "FAILURE" | "ERROR" => Some(RunState::Failed),
        "EXPECTED" | "PENDING" => Some(RunState::Running),
        _ => None,
    }
}

fn check_state(state: &str) -> Option<RunState> {
    match state {
        "SUCCESS" => Some(RunState::Passed),
        "NEUTRAL" | "SKIPPED" | "STALE" => Some(RunState::Skipped),
        "ACTION_REQUIRED" | "CANCELLED" | "FAILURE" | "STARTUP_FAILURE" | "TIMED_OUT" => {
            Some(RunState::Failed)
        }
        "IN_PROGRESS" | "PENDING" | "QUEUED" | "REQUESTED" | "WAITING" => Some(RunState::Running),
        _ => None,
    }
}

fn checks(value: &Value) -> Option<Checks> {
    let rollup = value["state"].as_str().and_then(status_state)?;
    let contexts = &value["contexts"];
    let mut totals = Counts::default();
    let mut failed_names = Vec::new();
    let check_counts = contexts["checkRunCountsByState"].as_array();
    let status_counts = contexts["statusContextCountsByState"].as_array();
    for (entries, state_of) in [
        (check_counts, check_state as fn(&str) -> Option<RunState>),
        (status_counts, status_state),
    ] {
        for entry in entries.into_iter().flatten() {
            let state = entry["state"].as_str().and_then(state_of);
            let count = entry["count"]
                .as_u64()
                .and_then(|count| u32::try_from(count).ok());
            if let Some((state, count)) = state.zip(count) {
                totals.add(state, count);
            }
        }
    }
    for node in contexts["nodes"].as_array().into_iter().flatten() {
        let (name, state, summarized) = match node["__typename"].as_str() {
            Some("CheckRun") => {
                let result = if node["status"] == "COMPLETED" {
                    &node["conclusion"]
                } else {
                    &node["status"]
                };
                (
                    &node["name"],
                    result.as_str().and_then(check_state),
                    check_counts.is_some(),
                )
            }
            Some("StatusContext") => (
                &node["context"],
                node["state"].as_str().and_then(status_state),
                status_counts.is_some(),
            ),
            _ => continue,
        };
        let Some(state) = state else { continue };
        if !summarized {
            totals.add(state, 1);
        }
        if state == RunState::Failed
            && failed_names.len() < 3
            && let Some(name) = plain_text(name, 160)
            && !failed_names.contains(&name)
        {
            failed_names.push(name);
        }
    }
    let state = if rollup == RunState::Failed {
        RunState::Failed
    } else {
        totals.state().unwrap_or(rollup)
    };
    Some(Checks {
        state,
        counts: totals,
        failed_names,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::github::tests as http;

    const OID: &str = "1111111111111111111111111111111111111111";

    fn target(owner: &str, name: &str, branch: Option<&str>) -> Target {
        Target {
            owner: owner.into(),
            name: name.into(),
            branch: branch.map(str::to_owned),
        }
    }

    fn example_pull(state: &str, owner: &str) -> Value {
        json!({
            "number": 17, "title": "Build the pier", "state": state, "isDraft": true,
            "headRefName": "feature/pier", "headRefOid": OID,
            "headRepository": {"nameWithOwner": owner},
            "repository": {"nameWithOwner": "Harbour/boats"},
            "statusCheckRollup": {"state": "FAILURE", "contexts": {
                "checkRunCountsByState": [{"state": "SUCCESS", "count": 52}, {"state": "QUEUED", "count": 2}],
                "statusContextCountsByState": [{"state": "FAILURE", "count": 5}],
                "nodes": [
                    {"__typename": "StatusContext", "context": "types", "state": "FAILURE"},
                    {"__typename": "StatusContext", "context": "lint", "state": "FAILURE"},
                    {"__typename": "StatusContext", "context": "unit", "state": "FAILURE"},
                    {"__typename": "StatusContext", "context": "docs", "state": "FAILURE"}
                ]
            }}
        })
    }

    #[test]
    fn github_ssh_and_https_addresses_share_a_target_and_names_stay_in_variables() {
        let branch = target("Harbour", "boats", Some("feature/pier"));
        for url in [
            "https://github.com/Harbour/boats.git",
            "git@github.com:Harbour/boats.git",
            "ssh://git@ssh.github.com:443/Harbour/boats",
        ] {
            assert_eq!(
                Target::from_remote(url, branch.branch.clone()),
                Some(branch.clone())
            );
        }
        assert!(
            Target::from_remote("https://github.com.example/Harbour/boats.git", None).is_none()
        );
        assert_eq!(
            Target::from_remote("git@github.com:Harbour/boats.git.git", None)
                .unwrap()
                .name,
            "boats.git"
        );
        let payload = query(&[branch, target("Harbour", "boats", None)]).unwrap();
        let text = payload["query"].as_str().unwrap();
        assert!(
            text.contains("r0: repository(owner: $owner0, name: $name0)")
                && text.contains("r1: repository(owner: $owner1, name: $name1)")
        );
        assert!(
            !text.contains("Harbour") && !text.contains("feature/pier") && !text.contains("$head1")
        );
        assert_eq!(payload["variables"]["ref0"], "refs/heads/feature/pier");
        let detached = query(&[target("Harbour", "boats", None)]).unwrap();
        assert!(!detached["query"].as_str().unwrap().contains("OverviewPull"));
    }

    #[test]
    fn one_graphql_request_returns_draft_fork_pull_checks_and_quiet_partial_access_errors() {
        let payload = json!({
            "data": {
                "r0": {"nameWithOwner": "Tide/boats", "current": {"associatedPullRequests": {"nodes": [example_pull("OPEN", "Tide/boats")]}},
                    "defaultBranchRef": {"name": "main", "target": {"oid": OID, "statusCheckRollup": {
                        "state": "PENDING", "contexts": {"nodes": [{"__typename": "CheckRun", "name": "build", "status": "WAITING", "conclusion": null}]}
                    }}}},
                "r1": null,
                "r2": {"nameWithOwner": "Harbour/tools", "defaultBranchRef": {"name": "trunk", "target": {"oid": OID}}}
            },
            "errors": [{"type": "NOT_FOUND", "path": ["r1"]}, {"type": "FORBIDDEN", "path": ["r2", "defaultBranchRef", "target", "statusCheckRollup"]}]
        });
        let requests = http::mock(vec![http::response(200, payload)], |client| {
            let batch = client
                .overview(
                    "fixture-token",
                    &[
                        target("Tide", "boats", Some("feature/pier")),
                        target("Harbour", "secret", Some("feature/pier")),
                        target("Harbour", "tools", None),
                    ],
                )
                .unwrap();
            let pull = batch.repositories[0].pull.as_ref().unwrap();
            assert_eq!(pull.state, PullState::Draft);
            assert_eq!(pull.page, "https://github.com/Harbour/boats/pull/17");
            let checks = pull.checks.as_ref().unwrap();
            assert_eq!(
                (checks.counts.total(), checks.state),
                (59, RunState::Failed)
            );
            assert_eq!(checks.failed_names, ["types", "lint", "unit"]);
            let default = batch.repositories[0].default_branch.as_ref().unwrap();
            assert_eq!(
                (default.branch.as_str(), default.oid.as_str()),
                ("main", OID)
            );
            assert_eq!(default.checks.as_ref().unwrap().counts.running, 1);
            assert_eq!(batch.repositories[1].unavailable, Some(Unavailable::Access));
            assert_eq!(batch.repositories[2].unavailable, Some(Unavailable::Access));
            assert_eq!(
                batch.repositories[2]
                    .default_branch
                    .as_ref()
                    .unwrap()
                    .branch,
                "trunk"
            );
        });
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].line, "POST /graphql HTTP/1.1");
        assert!(
            requests[0]
                .headers
                .iter()
                .any(|header| header.eq_ignore_ascii_case("authorization: Bearer fixture-token"))
        );
    }

    #[test]
    fn closed_pull_on_the_deleted_local_branch_ignores_other_forks_with_the_same_branch_name() {
        let target = target("Harbour", "boats", Some("feature/pier"));
        let mut value = json!({"nameWithOwner": "Harbour/boats", "current": null, "closed": {"nodes": [example_pull("MERGED", "Harbour/boats")]}});
        assert_eq!(
            repository(&value, &target, None).pull.unwrap().state,
            PullState::Merged
        );
        value["closed"]["nodes"][0]["headRepository"]["nameWithOwner"] = json!("Stranger/boats");
        assert!(repository(&value, &target, None).pull.is_none());
    }

    #[test]
    fn rate_limits_keep_partial_results_and_honour_the_reset_or_retry_header() {
        let now = 1_800_000_000;
        let repos = [target("Harbour", "boats", None)];
        let payload = json!({"data": {"r0": {"nameWithOwner": "Harbour/boats"}, "rateLimit": {"cost": 1, "remaining": 499, "resetAt": "2027-01-16T09:00:00Z"}}});
        let low = response(200, &payload, &repos, &Limits::default(), now).unwrap();
        assert_eq!(low.retry_at, epoch_of("2027-01-16T09:00:00Z"));
        assert_eq!(low.repositories.len(), 1);
        let limited =
            json!({"errors": [{"type":"RATE_LIMITED", "message":"API rate limit exceeded"}]});
        let primary = response(
            200,
            &limited,
            &repos,
            &Limits {
                remaining: Some(0),
                reset: Some(now + 120),
                ..Limits::default()
            },
            now,
        )
        .unwrap();
        assert_eq!(
            primary,
            Batch {
                repositories: Vec::new(),
                retry_at: Some(now + 120)
            }
        );
        let secondary = response(
            403,
            &limited,
            &repos,
            &Limits {
                retry_after: Some(90),
                ..Limits::default()
            },
            now,
        )
        .unwrap();
        assert_eq!(secondary.retry_at, Some(now + 90));
        assert_eq!(
            response(429, &Value::Null, &repos, &Limits::default(), now)
                .unwrap()
                .retry_at,
            Some(now + 60)
        );
        assert!(matches!(
            response(
                403,
                &json!({"message":"Resource not accessible by integration"}),
                &repos,
                &Limits::default(),
                now
            ),
            Err(Error::Denied(_))
        ));
    }
}
