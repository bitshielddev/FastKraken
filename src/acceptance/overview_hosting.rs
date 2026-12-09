use super::{
    hosting_mock::{Hosting, TOKEN},
    *,
};
use crate::{
    overview::{self, Condition, fetch},
    repos::{Page, panel, table},
};
use serde_json::{Value, json};

fn hosted(root: &Path, url: &str, current: &str, tracking: &str) -> Result<String> {
    record(root, "trail.txt", TRAIL, "Mark the trail")?;
    if current != "main" {
        git(root, &["switch", "-qc", current])?;
    }
    let head = oid(root, "HEAD")?;
    git(root, &["remote", "add", "origin", url])?;
    git(
        root,
        &[
            "update-ref",
            &format!("refs/remotes/origin/{tracking}"),
            &head,
        ],
    )?;
    git(
        root,
        &[
            "branch",
            "--set-upstream-to",
            &format!("origin/{tracking}"),
            current,
        ],
    )?;
    Ok(head)
}

fn requested(query: &Value, owner: &str, name: &str, branch: &str) -> bool {
    let Some(operation) = query["query"].as_str() else {
        return false;
    };
    let Some(variables) = query["variables"].as_object() else {
        return false;
    };
    variables.iter().any(|(key, value)| {
        let Some(index) = key.strip_prefix("owner") else {
            return false;
        };
        value == owner
            && variables
                .get(&format!("name{index}"))
                .and_then(Value::as_str)
                == Some(name)
            && variables
                .get(&format!("head{index}"))
                .and_then(Value::as_str)
                == Some(branch)
            && operation.contains(&format!("r{index}: repository"))
    })
}

impl Replay<'_> {
    pub(super) async fn overview_hosting(&mut self, base: &Path) -> Result<()> {
        self.start("OVW59");
        self.cx.update(|cx| {
            let model = overview::model(cx);
            model.update(cx, |overview, cx| {
                overview.set_fetching(false, None, fetch::Timing::default(), cx)
            });
        })?;
        let base = base.join("hosting");
        fs::create_dir_all(&base)?;
        let map = fs::canonicalize(init(&base, "Field Map")?)?;
        let gear = fs::canonicalize(init(&base, "Field Gear")?)?;
        let map_sha = hosted(
            &map,
            "git@github.com:cedar/field-map.git",
            "local-map",
            "feature/map",
        )?;
        let gear_sha = hosted(
            &gear,
            "https://github.com/cedar/field-gear.git",
            "main",
            "main",
        )?;
        let hosting = Hosting::start()?;
        crate::github::serve_replay_from(&hosting.base())?;
        let client = crate::auth::configure("replay-client", "fastkraken-replay")?;
        crate::auth::save(
            &client,
            11,
            &crate::github::Tokens {
                access_token: TOKEN.into(),
                refresh_token: None,
                expires_at: None,
            },
        )?;
        hosting.change(|state| {
            state.graphql.insert("cedar/field-map".to_owned(), json!({
                "nameWithOwner": "cedar/field-map",
                "current": {"associatedPullRequests": {"nodes": [{
                    "number": 42, "title": "Add a field map", "state": "OPEN", "isDraft": false,
                    "headRefName": "feature/map", "headRefOid": map_sha,
                    "repository": {"nameWithOwner": "cedar/field-map"},
                    "headRepository": {"nameWithOwner": "cedar/field-map"},
                    "statusCheckRollup": {"state": "FAILURE", "contexts": {
                        "checkRunCountsByState": [{"state": "SUCCESS", "count": 1}, {"state": "FAILURE", "count": 1}],
                        "nodes": [{"__typename": "CheckRun", "name": "lint", "status": "COMPLETED", "conclusion": "FAILURE"}]
                    }}
                }]}},
            }));
            state.graphql.insert("cedar/field-gear".to_owned(), json!({
                "nameWithOwner": "cedar/field-gear",
                "defaultBranchRef": {"name": "main", "target": {"oid": gear_sha, "statusCheckRollup": {
                    "state": "SUCCESS", "contexts": {"statusContextCountsByState": [{"state": "SUCCESS", "count": 1}]}
                }}}
            }));
        });
        let id = self.watch_as("Field Work", &[map.clone(), gear.clone()])?;
        self.until("the Field Work collection shown", |tab| {
            tab.ui.repos.page() == Page::Collection(id)
        })
        .await?;
        self.until_overview(
            "both GitHub repository rows checked locally",
            |_, model, _| {
                [&map, &gear].iter().all(|path| {
                    model
                        .cache()
                        .record(path)
                        .is_some_and(|record| record.summary().is_some())
                })
            },
        )
        .await?;
        if !self.cx.update(overview::replay_hosting)? {
            return Err("The Overview did not enable its loopback hosting poll".into());
        }
        self.until_overview(
            "the pull request and default branch checks loaded",
            |_, model, _| {
                [&map, &gear].iter().all(|path| {
                    model
                        .cache()
                        .record(path)
                        .and_then(overview::Record::hosted)
                        .is_some_and(|row| row.checks().is_some())
                })
            },
        )
        .await?;
        let queries = hosting.graphql_queries();
        if !queries.iter().any(|query| {
            requested(query, "cedar", "field-map", "feature/map")
                && requested(query, "cedar", "field-gear", "main")
        }) {
            return Err(
                "No GitHub request queried both repositories and their tracking branches".into(),
            );
        }
        let ranked = self.ranked(&map)?;
        let (labels, next) = self.overview_read(|tab, model, _| {
            let record = model.cache().record(&map);
            let labels = record
                .and_then(overview::Record::hosted)
                .map(|row| (row.request_text(), row.checks_text()));
            let next = table::next_action(&ranked, &panel::offered(&tab.ui.repos, record, false));
            (labels, next)
        })?;
        if ranked.condition() != Some(Condition::ChecksFailed)
            || labels.as_ref().and_then(|labels| labels.0.as_deref()) != Some("#42 Failed")
            || !labels
                .as_ref()
                .and_then(|labels| labels.1.as_deref())
                .is_some_and(|line| line.contains("lint"))
        {
            return Err(format!(
                "The Overview presented the failed check as {:?}, {labels:?}",
                ranked.verdict
            )
            .into());
        }
        let Some(("View checks", action)) = next else {
            return Err("The failed check row did not offer View checks".into());
        };
        self.action(Action::Repos(action))?;
        if crate::handoff::opened().last().map(String::as_str)
            != Some("https://github.com/cedar/field-map/pull/42/checks")
        {
            return Err("View checks did not open the pull request's checks page".into());
        }
        self.pass();
        Ok(())
    }
}
