use std::{cmp::Reverse, sync::Arc};

use super::{get_username, is_review_requested};
use crate::pipeline::ci::{AnnotationLevel, CiAnnotation};
use crate::types::{CheckRun, ChecksState, PullRequest, ReviewState, ReviewerInfo, ReviewerState};
use anyhow::{Context, Result};

#[tracing::instrument(skip_all)]
pub fn fetch_checks(prs: &mut [PullRequest]) {
    if prs.is_empty() {
        return;
    }

    const BATCH_SIZE: usize = 15;
    let keys: Vec<(String, String, u64)> = prs
        .iter()
        .map(|pr| (pr.owner.clone(), pr.repo.clone(), pr.number))
        .collect();

    let batch_results: Vec<Option<serde_json::Value>> = std::thread::scope(|s| {
        let handles: Vec<_> = keys
            .chunks(BATCH_SIZE)
            .enumerate()
            .map(|(batch_idx, chunk)| {
                let offset = batch_idx * BATCH_SIZE;
                s.spawn(crate::telemetry::with_current_context(
                    "fetch_checks_batch",
                    move || fetch_checks_batch(offset, chunk),
                ))
            })
            .collect();
        handles
            .into_iter()
            .map(|h| h.join().unwrap_or(None))
            .collect()
    });

    let username = get_username().ok();

    for (batch_idx, json_opt) in batch_results.into_iter().enumerate() {
        let Some(json) = json_opt else { continue };
        let offset = batch_idx * BATCH_SIZE;
        let count = (prs.len() - offset).min(BATCH_SIZE);
        for i in 0..count {
            let pr = &mut prs[offset + i];
            if let Some(update) =
                parse_checks_data(&json, offset + i, pr.draft, pr.review_state, &username)
            {
                apply_checks_update(pr, update);
            }
        }
    }
}

pub struct ChecksKey {
    pub owner: String,
    pub repo: String,
    pub number: u64,
    pub draft: bool,
    pub review_state: ReviewState,
}

pub struct ChecksRefresh {
    pub updates: Vec<Option<ChecksUpdate>>,
    pub rate_limit: Option<super::RateLimit>,
}

#[tracing::instrument(skip_all)]
pub fn refresh_checks_with_rate_limit(keys: &[ChecksKey]) -> ChecksRefresh {
    if keys.is_empty() {
        return ChecksRefresh {
            updates: Vec::new(),
            rate_limit: None,
        };
    }

    const BATCH_SIZE: usize = 15;
    let query_keys: Vec<(String, String, u64)> = keys
        .iter()
        .map(|k| (k.owner.clone(), k.repo.clone(), k.number))
        .collect();

    let batch_results: Vec<Option<serde_json::Value>> = std::thread::scope(|s| {
        let handles: Vec<_> = query_keys
            .chunks(BATCH_SIZE)
            .enumerate()
            .map(|(batch_idx, chunk)| {
                let offset = batch_idx * BATCH_SIZE;
                s.spawn(crate::telemetry::with_current_context(
                    "fetch_checks_batch",
                    move || fetch_checks_batch(offset, chunk),
                ))
            })
            .collect();
        handles
            .into_iter()
            .map(|h| h.join().unwrap_or(None))
            .collect()
    });

    let username = get_username().ok();
    let mut results = Vec::with_capacity(keys.len());
    let mut rate_limit: Option<super::RateLimit> = None;

    for (batch_idx, json_opt) in batch_results.into_iter().enumerate() {
        let offset = batch_idx * BATCH_SIZE;
        let count = (keys.len() - offset).min(BATCH_SIZE);
        if let Some(batch_limit) = json_opt.as_ref().and_then(parse_checks_rate_limit) {
            rate_limit = Some(match rate_limit {
                Some(mut total) => {
                    total.cost = total.cost.saturating_add(batch_limit.cost);
                    total.remaining = total.remaining.min(batch_limit.remaining);
                    total.reset_at = batch_limit.reset_at;
                    total
                }
                None => batch_limit,
            });
        }
        for i in 0..count {
            let k = &keys[offset + i];
            let update = json_opt.as_ref().and_then(|json| {
                parse_checks_data(json, offset + i, k.draft, k.review_state, &username)
            });
            results.push(update);
        }
    }

    ChecksRefresh {
        updates: results,
        rate_limit,
    }
}

fn fetch_checks_batch(offset: usize, keys: &[(String, String, u64)]) -> Option<serde_json::Value> {
    fetch_checks_batch_with(offset, keys, run_graphql)
}

fn fetch_checks_batch_with(
    offset: usize,
    keys: &[(String, String, u64)],
    mut fetch: impl FnMut(&str) -> Option<serde_json::Value>,
) -> Option<serde_json::Value> {
    let query = checks_batch_query(offset, keys);
    let mut json = fetch(&query)?;
    for index in offset..offset + keys.len() {
        let alias = format!("pr{index}");
        let mut rollup = json["data"][&alias]["pullRequest"]["commits"]["nodes"][0]["commit"]
            ["statusCheckRollup"]
            .clone();
        if rollup.is_null() {
            continue;
        }
        let mut seen = std::collections::HashSet::new();
        let complete = (|| {
            while rollup["contexts"]["pageInfo"]["hasNextPage"].as_bool()? {
                let id = rollup["id"].as_str()?;
                let cursor = rollup["contexts"]["pageInfo"]["endCursor"]
                    .as_str()
                    .filter(|cursor| !cursor.is_empty())?;
                if !seen.insert(cursor.to_owned()) {
                    return None;
                }
                let page = fetch(&checks_context_page_query(id, cursor))?;
                if page["errors"]
                    .as_array()
                    .is_some_and(|errors| !errors.is_empty())
                {
                    return None;
                }
                if let (Some(total), Some(limit)) = (
                    parse_checks_rate_limit(&json),
                    parse_checks_rate_limit(&page),
                ) {
                    json["data"]["rateLimit"] = serde_json::json!({
                        "cost": total.cost.saturating_add(limit.cost),
                        "remaining": total.remaining.min(limit.remaining),
                        "resetAt": limit.reset_at,
                    });
                }
                let contexts = &page["data"]["node"]["contexts"];
                rollup["contexts"]["nodes"]
                    .as_array_mut()?
                    .extend(contexts["nodes"].as_array()?.iter().cloned());
                rollup["contexts"]["pageInfo"] = contexts["pageInfo"].clone();
            }
            Some(())
        })();
        if complete.is_some() {
            json["data"][&alias]["pullRequest"]["commits"]["nodes"][0]["commit"]["statusCheckRollup"] =
                rollup;
        } else {
            json["data"][&alias] = serde_json::Value::Null;
        }
    }
    Some(json)
}

const CHECK_CONTEXT_FIELDS: &str = r#"
    __typename
    ... on CheckRun {
        databaseId
        name
        status
        conclusion
        detailsUrl
        startedAt
        completedAt
    }
    ... on StatusContext {
        context
        state
        targetUrl
        createdAt
    }
"#;

fn checks_context_page_query(rollup_id: &str, cursor: &str) -> String {
    format!(
        r#"{{
            rateLimit {{ cost remaining resetAt }}
            node(id: "{rollup_id}") {{
                ... on StatusCheckRollup {{
                    contexts(first: 100, after: "{cursor}") {{
                        nodes {{ {CHECK_CONTEXT_FIELDS} }}
                        pageInfo {{ hasNextPage endCursor }}
                    }}
                }}
            }}
        }}"#,
        rollup_id = graphql_string(rollup_id),
        cursor = graphql_string(cursor),
    )
}

fn checks_batch_query(offset: usize, keys: &[(String, String, u64)]) -> String {
    let fragments: Vec<String> = keys
        .iter()
        .enumerate()
        .map(|(i, (owner, repo, number))| {
            let idx = offset + i;
            format!(
                r#"pr{idx}: repository(owner: "{owner}", name: "{repo}") {{
                    pullRequest(number: {number}) {{
                        isDraft
                        mergeable
                        reviewDecision
                        mergeStateStatus
                        headRefName
                        headRefOid
                        baseRef {{
                            branchProtectionRule {{
                                requiresApprovingReviews
                                requiredApprovingReviewCount
                                requiresCodeOwnerReviews
                            }}
                            rules(first: 20) {{
                                nodes {{
                                    parameters {{
                                        ... on PullRequestParameters {{ requireCodeOwnerReview requiredApprovingReviewCount }}
                                    }}
                                }}
                            }}
                        }}
                        commits(last: 1) {{
                            nodes {{ commit {{
                                statusCheckRollup {{
                                    id
                                    state
                                    contexts(first: 100) {{
                                        nodes {{ {CHECK_CONTEXT_FIELDS} }}
                                        pageInfo {{ hasNextPage endCursor }}
                                    }}
                                }}
                            }} }}
                        }}
                        latestReviews(first: 10) {{
                            nodes {{ author {{ login __typename }} state }}
                        }}
                        reviewRequests(first: 100) {{
                            nodes {{ requestedReviewer {{ __typename ... on User {{ login }} ... on Team {{ slug }} ... on Bot {{ login }} }} }}
                        }}
                    }}
                }}"#,
            )
        })
        .collect();

    format!(
        "{{ rateLimit {{ cost remaining resetAt }}\n{} }}",
        fragments.join("\n")
    )
}

fn parse_checks_rate_limit(json: &serde_json::Value) -> Option<super::RateLimit> {
    if json["errors"]
        .as_array()
        .is_some_and(|errors| !errors.is_empty())
    {
        return None;
    }
    let rate_limit = json["data"]["rateLimit"].as_object()?;
    Some(super::RateLimit {
        cost: rate_limit.get("cost")?.as_u64()?,
        remaining: rate_limit.get("remaining")?.as_u64()?,
        reset_at: rate_limit.get("resetAt")?.as_str()?.to_string(),
    })
}

pub struct ChecksUpdate {
    pub checks_state: ChecksState,
    pub check_runs: Vec<CheckRun>,
    pub draft: bool,
    pub conflicting: bool,
    pub mergeable_state: Option<String>,
    pub review_decision: Option<String>,
    pub merge_state_status: Option<String>,
    pub reviewers: Vec<ReviewerInfo>,
    pub review_state: ReviewState,
    pub directly_requested: bool,
    pub head_ref_name: String,
    pub head_oid: String,
    pub required_approving_review_count: u64,
    pub requires_code_owner_reviews: bool,
}

fn check_run_duration_seconds(run: &CheckRun) -> Option<i64> {
    let started = parse_github_timestamp_seconds(run.started_at.as_deref()?)?;
    let Some(completed_at) = run.completed_at.as_deref() else {
        return Some(i64::MAX);
    };
    let completed = parse_github_timestamp_seconds(completed_at)?;
    Some((completed - started).max(0))
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct CheckRecency {
    database_id: Option<u64>,
    primary_timestamp: Option<i64>,
    secondary_timestamp: Option<i64>,
}

impl CheckRecency {
    fn from_check_run_node(node: &serde_json::Value) -> Self {
        let database_id = parse_database_id(&node["databaseId"]);
        let started = node["startedAt"]
            .as_str()
            .and_then(parse_github_timestamp_seconds);
        let completed = node["completedAt"]
            .as_str()
            .and_then(parse_github_timestamp_seconds);
        Self {
            database_id,
            primary_timestamp: started.or(completed),
            secondary_timestamp: completed,
        }
    }

    fn from_status_context_node(node: &serde_json::Value) -> Self {
        let created = node["createdAt"]
            .as_str()
            .and_then(parse_github_timestamp_seconds);
        Self {
            database_id: None,
            primary_timestamp: created,
            secondary_timestamp: created,
        }
    }

    fn is_at_least_as_recent_as(&self, other: &Self) -> bool {
        match (self.database_id, other.database_id) {
            (Some(a), Some(b)) if a != b => a > b,
            _ => {
                (self.primary_timestamp, self.secondary_timestamp)
                    >= (other.primary_timestamp, other.secondary_timestamp)
            }
        }
    }
}

fn parse_database_id(value: &serde_json::Value) -> Option<u64> {
    value
        .as_u64()
        .or_else(|| value.as_str()?.parse::<u64>().ok())
}

fn latest_check_run_indices(nodes: &[serde_json::Value]) -> Vec<usize> {
    let mut seen: std::collections::HashMap<&str, (usize, CheckRecency)> =
        std::collections::HashMap::new();
    for (i, node) in nodes.iter().enumerate() {
        let Some(name) = node["name"].as_str().filter(|name| !name.is_empty()) else {
            continue;
        };
        let recency = CheckRecency::from_check_run_node(node);
        let replace = seen
            .get(name)
            .is_none_or(|(_, previous)| recency.is_at_least_as_recent_as(previous));
        if replace {
            seen.insert(name, (i, recency));
        }
    }
    let mut keep: Vec<usize> = seen.into_values().map(|(i, _)| i).collect();
    keep.sort_unstable();
    keep
}

fn parse_github_timestamp_seconds(timestamp: &str) -> Option<i64> {
    let timestamp = timestamp.trim_end_matches('Z');
    let (date, time) = timestamp.split_once('T')?;
    let mut date_parts = date.split('-');
    let year: i64 = date_parts.next()?.parse().ok()?;
    let month: i64 = date_parts.next()?.parse().ok()?;
    let day: i64 = date_parts.next()?.parse().ok()?;
    let mut time_parts = time.split(':');
    let hour: i64 = time_parts.next()?.parse().ok()?;
    let minute: i64 = time_parts.next()?.parse().ok()?;
    let second: i64 = time_parts
        .next()
        .and_then(|part| part.split('.').next())?
        .parse()
        .ok()?;

    if !(0..=23).contains(&hour) || !(0..=59).contains(&minute) || !(0..=59).contains(&second) {
        return None;
    }

    let days = days_since_year_zero(year, month, day)?;
    Some(days * 86_400 + hour * 3_600 + minute * 60 + second)
}

pub fn parse_github_timestamp_unix_seconds(timestamp: &str) -> Option<i64> {
    let epoch = days_since_year_zero(1970, 1, 1)? * 86_400;
    parse_github_timestamp_seconds(timestamp)?.checked_sub(epoch)
}

fn days_since_year_zero(year: i64, month: i64, day: i64) -> Option<i64> {
    if !(1..=12).contains(&month) {
        return None;
    }

    let days_in_month = [
        31,
        if is_leap_year(year) { 29 } else { 28 },
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
        31,
    ];
    let month_index = usize::try_from(month - 1).ok()?;
    let max_day = days_in_month[month_index];
    if day < 1 || day > max_day {
        return None;
    }

    let prior_year = year - 1;
    let days_before_year = prior_year * 365 + prior_year / 4 - prior_year / 100 + prior_year / 400;
    let days_before_month: i64 = days_in_month[..month_index].iter().sum();
    Some(days_before_year + days_before_month + day - 1)
}

fn is_leap_year(year: i64) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

fn parse_checks_data(
    json: &serde_json::Value,
    index: usize,
    current_draft: bool,
    current_review_state: ReviewState,
    username: &Option<Arc<str>>,
) -> Option<ChecksUpdate> {
    if json["errors"]
        .as_array()
        .is_some_and(|errors| !errors.is_empty())
    {
        return None;
    }
    let pr_data = &json["data"][format!("pr{index}")]["pullRequest"];
    if pr_data.is_null() {
        return None;
    }

    let state = pr_data["commits"]["nodes"][0]["commit"]["statusCheckRollup"]["state"]
        .as_str()
        .unwrap_or("");
    let mut checks_state = match state {
        "SUCCESS" => ChecksState::Success,
        "FAILURE" | "ERROR" => ChecksState::Failure,
        "PENDING" | "EXPECTED" => ChecksState::Pending,
        _ => ChecksState::Unknown,
    };
    let draft = pr_data["isDraft"].as_bool().unwrap_or(current_draft);
    let mergeable_state = pr_data["mergeable"].as_str().map(str::to_owned);
    let conflicting = mergeable_state.as_deref() == Some("CONFLICTING");
    let review_decision = pr_data["reviewDecision"].as_str().map(|s| s.to_string());
    let merge_state_status = pr_data["mergeStateStatus"].as_str().map(|s| s.to_string());
    let head_ref_name = pr_data["headRefName"].as_str().unwrap_or("").to_string();
    let (required_approving_review_count, requires_code_owner_reviews) =
        super::fetch::parse_review_requirements(&pr_data["baseRef"]);

    let mut parsed_runs = Vec::new();
    let rollup = &pr_data["commits"]["nodes"][0]["commit"]["statusCheckRollup"];
    if let Some(nodes) = rollup["contexts"]["nodes"].as_array() {
        for node in nodes {
            match node["__typename"].as_str().unwrap_or("") {
                "CheckRun" => {
                    let name = node["name"].as_str().unwrap_or("").to_string();
                    if name.is_empty() {
                        continue;
                    }
                    let status = node["status"].as_str().unwrap_or("").to_string();
                    let conclusion_str = node["conclusion"].as_str().unwrap_or("");
                    let state = match conclusion_str {
                        "SUCCESS" => ChecksState::Success,
                        "FAILURE" | "TIMED_OUT" | "ACTION_REQUIRED" | "STARTUP_FAILURE"
                        | "CANCELLED" => ChecksState::Failure,
                        "NEUTRAL" | "SKIPPED" => ChecksState::Success,
                        "" => ChecksState::Pending,
                        _ => ChecksState::Unknown,
                    };
                    let details_url = node["detailsUrl"].as_str().unwrap_or("").to_string();
                    let conclusion = conclusion_str.to_string();
                    let started_at = node["startedAt"].as_str().map(|s| s.to_string());
                    let completed_at = node["completedAt"].as_str().map(|s| s.to_string());
                    let output_summary = node["summary"].as_str().unwrap_or("").to_string();
                    let recency = CheckRecency::from_check_run_node(node);
                    parsed_runs.push((
                        CheckRun {
                            name,
                            state,
                            status,
                            details_url,
                            conclusion,
                            started_at,
                            completed_at,
                            output_summary,
                        },
                        recency,
                    ));
                }
                "StatusContext" => {
                    let name = node["context"].as_str().unwrap_or("").to_string();
                    if name.is_empty() {
                        continue;
                    }
                    let ctx_state = node["state"].as_str().unwrap_or("");
                    let state = match ctx_state {
                        "SUCCESS" => ChecksState::Success,
                        "FAILURE" | "ERROR" => ChecksState::Failure,
                        "PENDING" | "EXPECTED" => ChecksState::Pending,
                        _ => ChecksState::Unknown,
                    };
                    let details_url = node["targetUrl"].as_str().unwrap_or("").to_string();
                    let recency = CheckRecency::from_status_context_node(node);
                    parsed_runs.push((
                        CheckRun {
                            name,
                            state,
                            status: ctx_state.to_string(),
                            details_url,
                            conclusion: String::new(),
                            started_at: None,
                            completed_at: None,
                            output_summary: String::new(),
                        },
                        recency,
                    ));
                }
                _ => {}
            }
        }
    }
    // Deduplicate by name: use databaseId and timestamps because GraphQL response order is not recency order.
    let mut check_runs: Vec<CheckRun> = {
        let mut seen = std::collections::HashMap::new();
        for (i, (run, recency)) in parsed_runs.iter().enumerate() {
            let replace = seen.get(&run.name).is_none_or(|&previous: &usize| {
                recency.is_at_least_as_recent_as(&parsed_runs[previous].1)
            });
            if replace {
                seen.insert(run.name.clone(), i);
            }
        }
        let mut keep: Vec<usize> = seen.into_values().collect();
        keep.sort_unstable();
        keep.into_iter().map(|i| parsed_runs[i].0.clone()).collect()
    };
    check_runs.sort_by_key(|run| {
        (
            run.sort_priority(),
            Reverse(check_run_duration_seconds(run)),
        )
    });
    if !check_runs.is_empty() {
        if check_runs.iter().any(|c| c.state == ChecksState::Failure) {
            checks_state = ChecksState::Failure;
        } else if check_runs.iter().any(|c| c.state == ChecksState::Pending) {
            checks_state = ChecksState::Pending;
        } else if check_runs
            .iter()
            .all(|c| matches!(c.state, ChecksState::Success))
        {
            checks_state = ChecksState::Success;
        }
    }

    let mut reviewers = Vec::new();
    if let Some(reviews) = pr_data["latestReviews"]["nodes"].as_array() {
        for review in reviews {
            let login = review["author"]["login"].as_str().unwrap_or("").to_string();
            if login.is_empty() {
                continue;
            }
            let is_bot = super::is_bot_reviewer(&review["author"], &login);
            let state = match review["state"].as_str().unwrap_or("") {
                "APPROVED" => ReviewerState::Approved,
                "CHANGES_REQUESTED" => ReviewerState::ChangesRequested,
                "COMMENTED" => ReviewerState::Commented,
                "DISMISSED" => ReviewerState::Dismissed,
                _ => ReviewerState::Pending,
            };
            reviewers.push(ReviewerInfo {
                login,
                state,
                is_bot,
                is_team: false,
            });
        }
    }
    if let Some(requests) = pr_data["reviewRequests"]["nodes"].as_array() {
        for node in requests {
            let reviewer = &node["requestedReviewer"];
            let display = reviewer["login"]
                .as_str()
                .or_else(|| reviewer["slug"].as_str());
            if let Some(name) = display
                && !reviewers
                    .iter()
                    .any(|r| r.login == name && r.state == ReviewerState::Pending)
            {
                reviewers.push(ReviewerInfo {
                    login: name.to_string(),
                    state: ReviewerState::Pending,
                    is_bot: super::is_bot_reviewer(reviewer, name),
                    is_team: super::is_team_reviewer(reviewer),
                });
            }
        }
    }

    let mut review_state = current_review_state;
    let mut directly_requested = false;
    if let Some(username) = username {
        if let Some(requests) = pr_data["reviewRequests"]["nodes"].as_array() {
            directly_requested = requests
                .iter()
                .any(|node| node["requestedReviewer"]["login"].as_str() == Some(&**username));
        }
        // Re-check review_state using team slugs and current review requests
        // but never downgrade Mine (author/assignee) to Requested
        if current_review_state != ReviewState::Mine
            && let Some(requests) = pr_data["reviewRequests"]["nodes"].as_array()
        {
            let team_slugs = super::get_user_teams_cached();
            if is_review_requested(requests, username, team_slugs) {
                review_state = ReviewState::Requested;
            } else if review_state == ReviewState::Requested
                && reviewers
                    .iter()
                    .any(|r| r.login.as_str() == &**username && r.state != ReviewerState::Pending)
            {
                review_state = ReviewState::Reviewed;
            }
        }
    }

    let head_oid = pr_data["headRefOid"].as_str()?.to_string();
    if head_oid.is_empty() {
        return None;
    }

    Some(ChecksUpdate {
        checks_state,
        check_runs,
        draft,
        conflicting,
        mergeable_state,
        review_decision,
        merge_state_status,
        reviewers,
        review_state,
        directly_requested,
        head_ref_name,
        head_oid,
        required_approving_review_count,
        requires_code_owner_reviews,
    })
}

pub(crate) fn preserve_check_summaries(previous: &[CheckRun], runs: &mut [CheckRun]) {
    for run in runs {
        if !run.output_summary.is_empty() {
            continue;
        }
        let Some(kept) = previous.iter().find(|previous| {
            previous.name == run.name
                && previous.conclusion == run.conclusion
                && previous.completed_at == run.completed_at
        }) else {
            continue;
        };
        run.output_summary.clone_from(&kept.output_summary);
    }
}

pub fn apply_checks_update(pr: &mut PullRequest, mut update: ChecksUpdate) {
    preserve_check_summaries(&pr.check_runs, &mut update.check_runs);
    pr.checks_state = update.checks_state;
    pr.status_hydrated = true;
    pr.check_runs = update.check_runs;
    pr.draft = update.draft;
    if pr.state != crate::types::PrState::Open {
        pr.conflicting = false;
    } else if update
        .mergeable_state
        .as_deref()
        .is_some_and(|state| state != "UNKNOWN")
    {
        pr.conflicting = update.conflicting;
    }
    let merge_status_unknown = update.merge_state_status.as_deref() == Some("UNKNOWN");
    if !merge_status_unknown || update.review_decision.is_some() {
        pr.review_decision = update.review_decision;
    }
    pr.merge_state_status = update.merge_state_status;
    pr.reviewers = update.reviewers;
    pr.review_state = update.review_state;
    pr.directly_requested = update.directly_requested;
    pr.required_approving_review_count = update.required_approving_review_count;
    pr.requires_code_owner_reviews = update.requires_code_owner_reviews;
    if !update.head_ref_name.is_empty() {
        pr.head_ref_name = update.head_ref_name;
    }
    if !update.head_oid.is_empty() {
        pr.head_oid = update.head_oid;
    }
}

fn actions_run_id(details_url: &str) -> Option<&str> {
    let marker = "/actions/runs/";
    let idx = details_url.find(marker)?;
    let rest = &details_url[idx + marker.len()..];
    let run_id = rest.split(|ch| ['/', '?', '#'].contains(&ch)).next()?;
    if run_id.is_empty() || !run_id.chars().all(|ch| ch.is_ascii_digit()) {
        return None;
    }
    Some(run_id)
}

/// Pull the job id out of an Actions check-run URL
/// (".../actions/runs/{run_id}/job/{job_id}").
///
/// Avoid listing all jobs when the URL already identifies one.
fn actions_job_id_from_details_url(details_url: &str) -> Option<u64> {
    actions_run_id(details_url)?;
    let marker = "/job/";
    let idx = details_url.find(marker)?;
    let rest = &details_url[idx + marker.len()..];
    let job_id = rest.split(|ch| ['/', '?', '#'].contains(&ch)).next()?;
    job_id.parse().ok()
}

fn actions_rerun_endpoint(owner: &str, repo: &str, details_url: &str) -> Option<String> {
    let run_id = actions_run_id(details_url)?;
    Some(format!("repos/{owner}/{repo}/actions/runs/{run_id}/rerun"))
}

fn failed_actions_rerun_endpoints(owner: &str, repo: &str, details_urls: &[String]) -> Vec<String> {
    details_urls
        .iter()
        .filter_map(|url| actions_run_id(url))
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .map(|run_id| format!("repos/{owner}/{repo}/actions/runs/{run_id}/rerun-failed-jobs"))
        .collect()
}

#[tracing::instrument(skip_all)]
pub fn rerun_ci(owner: &str, repo: &str, details_url: &str) -> Result<()> {
    let endpoint = actions_rerun_endpoint(owner, repo, details_url)
        .ok_or_else(|| anyhow::anyhow!("CI rerun is not supported for this check URL"))?;
    super::http::request(reqwest::Method::POST, &endpoint, None)?;
    Ok(())
}

#[tracing::instrument(skip_all)]
pub fn rerun_failed_ci(owner: &str, repo: &str, details_urls: &[String]) -> Result<()> {
    let endpoints = failed_actions_rerun_endpoints(owner, repo, details_urls);
    if endpoints.is_empty() {
        anyhow::bail!("No supported failed GitHub Actions runs");
    }
    for endpoint in endpoints {
        super::http::request(reqwest::Method::POST, &endpoint, None)?;
    }
    Ok(())
}

fn select_actions_job_id(
    jobs: &serde_json::Value,
    check_name: &str,
    details_url: &str,
) -> Option<u64> {
    let jobs = jobs.as_array()?;
    let normalized_details_url = details_url.split(['?', '#']).next().unwrap_or(details_url);
    if !normalized_details_url.is_empty()
        && let Some(id) = jobs.iter().find_map(|job| {
            let url = job["html_url"].as_str()?.split(['?', '#']).next()?;
            (url == normalized_details_url)
                .then(|| job["id"].as_u64())
                .flatten()
        })
    {
        return Some(id);
    }

    let mut matching_ids = jobs.iter().filter_map(|job| {
        (job["name"].as_str() == Some(check_name))
            .then(|| job["id"].as_u64())
            .flatten()
    });
    let id = matching_ids.next()?;
    matching_ids.next().is_none().then_some(id)
}

const MAX_CI_LOG_BYTES: usize = 10 * 1024 * 1024;
const TRUNCATED_CI_LOG_PREFIX: &str = "[earlier log truncated at 10 MiB]\n\n";

fn truncate_ci_log(mut log: String) -> String {
    if log.len() <= MAX_CI_LOG_BYTES {
        return log;
    }
    let retained_bytes = MAX_CI_LOG_BYTES - TRUNCATED_CI_LOG_PREFIX.len();
    let mut start = log.len() - retained_bytes;
    while !log.is_char_boundary(start) {
        start += 1;
    }
    let tail = log.split_off(start);
    format!("{TRUNCATED_CI_LOG_PREFIX}{tail}")
}

fn is_zip_bytes(bytes: &[u8]) -> bool {
    bytes.len() >= 4
        && bytes[0] == b'P'
        && bytes[1] == b'K'
        && (bytes[2] == 3 || bytes[2] == 5 || bytes[2] == 7)
}

fn looks_like_html_error(text: &str) -> bool {
    let trimmed = text.trim_start();
    trimmed.starts_with("<!DOCTYPE")
        || trimmed.starts_with("<!doctype")
        || trimmed.starts_with("<html")
        || trimmed.starts_with("<HTML")
}

/// Decode GitHub Actions job-log API bytes into plain text.
/// The endpoint may return either plain text or a ZIP of step logs.
pub(crate) fn decode_ci_log_bytes(bytes: &[u8]) -> Result<String> {
    if bytes.is_empty() {
        return Ok(String::new());
    }
    if is_zip_bytes(bytes) {
        return Ok(truncate_ci_log(extract_ci_log_from_zip(bytes)?));
    }
    let text = String::from_utf8_lossy(bytes).into_owned();
    if looks_like_html_error(&text) {
        anyhow::bail!("job logs API returned an HTML error page instead of log text");
    }
    Ok(truncate_ci_log(text))
}

fn extract_ci_log_from_zip(bytes: &[u8]) -> Result<String> {
    use std::io::{Cursor, Read};

    let cursor = Cursor::new(bytes);
    let mut archive = zip::ZipArchive::new(cursor).context("Failed to open job logs ZIP")?;
    let mut entries: Vec<(String, usize)> = (0..archive.len())
        .filter_map(|i| {
            let file = archive.by_index(i).ok()?;
            if file.is_dir() {
                return None;
            }
            let name = file.name().ok()?.into_owned();
            if !name.ends_with(".txt") {
                return None;
            }
            Some((name, i))
        })
        .collect();
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    if entries.is_empty() {
        anyhow::bail!("job logs ZIP contained no .txt step logs");
    }

    let mut combined = String::new();
    for (name, index) in entries {
        if combined.len() > MAX_CI_LOG_BYTES {
            break;
        }
        let remaining = MAX_CI_LOG_BYTES - combined.len();
        let file = archive
            .by_index(index)
            .with_context(|| format!("Failed to read ZIP entry {name}"))?;
        let mut buf = Vec::new();
        file.take(remaining as u64 + 1)
            .read_to_end(&mut buf)
            .with_context(|| format!("Failed to read ZIP entry {name}"))?;
        let text = String::from_utf8_lossy(&buf);
        if !combined.is_empty() && !combined.ends_with('\n') {
            combined.push('\n');
        }
        combined.push_str(&text);
        if !combined.ends_with('\n') {
            combined.push('\n');
        }
    }
    Ok(combined)
}

fn actions_job_logs_endpoint(owner: &str, repo: &str, job_id: u64) -> String {
    // Prefer the job-logs API over `gh run view --log`: the latter sanitizes
    // ESC into caret notation ("^[[31m"), which shows up as raw junk in the TUI.
    // The API keeps real ANSI so we can render colors via ansi-to-tui.
    format!("repos/{owner}/{repo}/actions/jobs/{job_id}/logs")
}

fn fetch_job_log(owner: &str, repo: &str, job_id: u64) -> Result<String> {
    let endpoint = actions_job_logs_endpoint(owner, repo, job_id);
    let bytes = super::http::download(&endpoint, super::http::MAX_API_BODY_BYTES)
        .context("Failed to fetch Actions job log")?;
    decode_ci_log_bytes(&bytes)
}

fn fetch_actions_jobs(endpoint: &str) -> Result<serde_json::Value> {
    let mut endpoint = endpoint.to_string();
    let mut jobs = Vec::new();
    let mut seen = std::collections::HashSet::new();
    loop {
        anyhow::ensure!(
            seen.insert(endpoint.clone()),
            "GitHub jobs pagination repeated a page"
        );
        let response = super::http::request_raw(reqwest::Method::GET, &endpoint, None, &[])?;
        let next = super::http::next_url(response.headers());
        let json: serde_json::Value =
            super::http::parse_json(super::http::response_body(response)?)?;
        jobs.extend(
            json["jobs"]
                .as_array()
                .context("Actions jobs missing")?
                .iter()
                .cloned(),
        );
        match next {
            Some(next) => endpoint = next,
            None => break,
        }
    }
    Ok(serde_json::Value::Array(jobs))
}

#[tracing::instrument(skip_all)]
pub fn fetch_ci_log(
    owner: &str,
    repo: &str,
    details_url: &str,
    check_name: &str,
) -> Result<String> {
    // The URL usually names the job outright; only pay for the job listing when
    // it does not, or when the id it carried turned out to be unusable.
    if let Some(job_id) = actions_job_id_from_details_url(details_url)
        && let Ok(log) = fetch_job_log(owner, repo, job_id)
    {
        return Ok(log);
    }

    let run_id = actions_run_id(details_url)
        .ok_or_else(|| anyhow::anyhow!("CI logs are not supported for this check URL"))?;
    let endpoint = format!("repos/{owner}/{repo}/actions/runs/{run_id}/jobs?per_page=100");
    let jobs = fetch_actions_jobs(&endpoint)?;
    let job_id = select_actions_job_id(&jobs, check_name, details_url)
        .ok_or_else(|| anyhow::anyhow!("Could not uniquely identify Actions job '{check_name}'"))?;
    fetch_job_log(owner, repo, job_id)
}

const FAILED_CHECK_CONCLUSIONS: [&str; 4] =
    ["FAILURE", "TIMED_OUT", "ACTION_REQUIRED", "STARTUP_FAILURE"];

pub(super) fn graphql_string(value: &str) -> String {
    value.replace('\\', "\\\\").replace('"', "\\\"")
}

fn run_graphql(query: &str) -> Option<serde_json::Value> {
    let output = super::http::graphql_query(query).ok()?;
    let json = output;
    if json["errors"]
        .as_array()
        .is_some_and(|errors| !errors.is_empty())
    {
        return None;
    }
    Some(json)
}

const ANNOTATION_CONTEXT_FIELDS: &str = r#"
    nodes {
        ... on CheckRun {
            id
            databaseId
            name
            conclusion
            startedAt
            completedAt
            annotations(first: 100) {
                nodes {
                    path
                    annotationLevel
                    message
                    title
                    location { start { line } end { line } }
                }
                pageInfo { hasNextPage endCursor }
            }
        }
    }
    pageInfo { hasNextPage endCursor }
"#;

fn failed_annotation_query(owner: &str, repo: &str, sha: &str) -> String {
    format!(
        r#"query {{
            repository(owner: "{owner}", name: "{repo}") {{
                object(oid: "{sha}") {{
                    ... on Commit {{
                        statusCheckRollup {{
                            id
                            contexts(first: 100) {{ {ANNOTATION_CONTEXT_FIELDS} }}
                        }}
                    }}
                }}
            }}
        }}"#,
        owner = graphql_string(owner),
        repo = graphql_string(repo),
        sha = graphql_string(sha),
    )
}

fn rollup_contexts_page_query(fields: &str, rollup_id: &str, cursor: &str) -> String {
    format!(
        r#"query {{
            node(id: "{rollup_id}") {{
                ... on StatusCheckRollup {{
                    contexts(first: 100, after: "{cursor}") {{ {fields} }}
                }}
            }}
        }}"#,
        rollup_id = graphql_string(rollup_id),
        cursor = graphql_string(cursor),
    )
}

fn annotation_page_query(check_run_id: &str, cursor: &str) -> String {
    format!(
        r#"query {{
            node(id: "{check_run_id}") {{
                ... on CheckRun {{
                    annotations(first: 100, after: "{cursor}") {{
                        nodes {{
                            path
                            annotationLevel
                            message
                            title
                            location {{ start {{ line }} end {{ line }} }}
                        }}
                        pageInfo {{ hasNextPage endCursor }}
                    }}
                }}
            }}
        }}"#,
        check_run_id = graphql_string(check_run_id),
        cursor = graphql_string(cursor),
    )
}

struct AnnotationContinuation {
    check_run_id: String,
    check_name: String,
    cursor: String,
}

fn annotation_level(value: &str) -> Option<AnnotationLevel> {
    match value {
        "FAILURE" => Some(AnnotationLevel::Failure),
        "WARNING" => Some(AnnotationLevel::Warning),
        "NOTICE" => Some(AnnotationLevel::Notice),
        _ => None,
    }
}

fn parse_annotation_connection(
    check_name: &str,
    check_run_id: &str,
    connection: &serde_json::Value,
) -> Option<(Vec<CiAnnotation>, Option<AnnotationContinuation>)> {
    let mut annotations = Vec::new();
    for ann in connection["nodes"].as_array()? {
        let Some(path) = ann["path"].as_str() else {
            continue;
        };
        let Some(level) = annotation_level(ann["annotationLevel"].as_str().unwrap_or("")) else {
            continue;
        };
        let start_line = ann["location"]["start"]["line"].as_u64().unwrap_or(0);
        let end_line = ann["location"]["end"]["line"]
            .as_u64()
            .unwrap_or(start_line);
        annotations.push(CiAnnotation {
            path: path.to_string(),
            start_line,
            end_line,
            level,
            message: ann["message"].as_str().unwrap_or("").to_string(),
            title: ann["title"].as_str().unwrap_or("").to_string(),
            check_name: check_name.to_string(),
        });
    }
    let more = connection["pageInfo"]["hasNextPage"]
        .as_bool()
        .unwrap_or(false)
        .then(|| AnnotationContinuation {
            check_run_id: check_run_id.to_string(),
            check_name: check_name.to_string(),
            cursor: connection["pageInfo"]["endCursor"]
                .as_str()
                .unwrap_or("")
                .to_string(),
        })
        .filter(|more| !more.cursor.is_empty());
    Some((annotations, more))
}

/// Reads rollup context nodes, keeping only the latest check run per name that failed.
fn parse_failed_annotations_from_nodes(
    nodes: &[serde_json::Value],
) -> Option<(Vec<CiAnnotation>, Vec<AnnotationContinuation>)> {
    let mut annotations = Vec::new();
    let mut more = Vec::new();
    for index in latest_check_run_indices(nodes) {
        let run = &nodes[index];
        if !is_failed_conclusion(run) {
            continue;
        }
        let check_name = run["name"].as_str().unwrap_or("");
        let check_run_id = run["id"].as_str().unwrap_or("");
        let (page, next) =
            parse_annotation_connection(check_name, check_run_id, &run["annotations"])?;
        annotations.extend(page);
        if let Some(next) = next {
            more.push(next);
        }
    }
    Some((annotations, more))
}

#[cfg(test)]
fn parse_failed_annotations(
    contexts: &serde_json::Value,
) -> Option<(Vec<CiAnnotation>, Vec<AnnotationContinuation>)> {
    parse_failed_annotations_from_nodes(contexts["nodes"].as_array()?)
}

fn next_page_cursor(connection: &serde_json::Value) -> Option<String> {
    connection["pageInfo"]["hasNextPage"]
        .as_bool()
        .unwrap_or(false)
        .then(|| connection["pageInfo"]["endCursor"].as_str())
        .flatten()
        .filter(|cursor| !cursor.is_empty())
        .map(str::to_string)
}

/// `None` when any request failed: an incomplete answer must not be mistaken
/// for "this commit has no annotations".
#[tracing::instrument(skip_all)]
pub fn fetch_check_annotations(owner: &str, repo: &str, sha: &str) -> Option<Vec<CiAnnotation>> {
    fetch_check_annotations_with(owner, repo, sha, run_graphql)
}

fn fetch_check_annotations_with(
    owner: &str,
    repo: &str,
    sha: &str,
    mut fetch: impl FnMut(&str) -> Option<serde_json::Value>,
) -> Option<Vec<CiAnnotation>> {
    if sha.is_empty() {
        return None;
    }
    let json = fetch(&failed_annotation_query(owner, repo, sha))?;
    let rollup = json["data"]["repository"]["object"].get("statusCheckRollup")?;
    if rollup.is_null() {
        return Some(Vec::new());
    }
    let rollup_id = rollup["id"].as_str()?.to_string();
    let mut all_nodes = rollup["contexts"]["nodes"].as_array()?.clone();
    let mut contexts_cursor = next_page_cursor(&rollup["contexts"]);
    let mut seen_cursors = std::collections::HashSet::new();
    while let Some(cursor) = contexts_cursor {
        if !seen_cursors.insert((rollup_id.clone(), cursor.clone())) {
            return None;
        }
        let json = fetch(&rollup_contexts_page_query(
            ANNOTATION_CONTEXT_FIELDS,
            &rollup_id,
            &cursor,
        ))?;
        let contexts = &json["data"]["node"]["contexts"];
        all_nodes.extend(contexts["nodes"].as_array()?.iter().cloned());
        contexts_cursor = next_page_cursor(contexts);
    }
    let (mut annotations, mut pending) = parse_failed_annotations_from_nodes(&all_nodes)?;
    while let Some(next) = pending.pop() {
        if !seen_cursors.insert((next.check_run_id.clone(), next.cursor.clone())) {
            return None;
        }
        let json = fetch(&annotation_page_query(&next.check_run_id, &next.cursor))?;
        let connection = &json["data"]["node"]["annotations"];
        let (page, rest) =
            parse_annotation_connection(&next.check_name, &next.check_run_id, connection)?;
        annotations.extend(page);
        if let Some(rest) = rest {
            pending.push(rest);
        }
    }
    Some(annotations)
}

pub struct CheckSummaryQuery {
    pub owner: String,
    pub repo: String,
    pub number: u64,
    pub failures_only: bool,
}

pub struct CheckSummaryRow {
    pub name: String,
    pub summary: String,
}

pub struct CheckSummaryPage {
    pub owner: String,
    pub repo: String,
    pub number: u64,
    pub head_oid: String,
    pub failures_only: bool,
    pub rows: Vec<CheckSummaryRow>,
}

const SUMMARY_CONTEXT_FIELDS: &str = r#"
    nodes { ... on CheckRun { databaseId name conclusion summary startedAt completedAt } }
    pageInfo { hasNextPage endCursor }
"#;

fn is_failed_conclusion(run: &serde_json::Value) -> bool {
    run["conclusion"]
        .as_str()
        .is_some_and(|conclusion| FAILED_CHECK_CONCLUSIONS.contains(&conclusion))
}

fn summary_rows_from_nodes(
    nodes: &[serde_json::Value],
    failures_only: bool,
) -> Vec<CheckSummaryRow> {
    latest_check_run_indices(nodes)
        .into_iter()
        .map(|index| &nodes[index])
        .filter(|run| !failures_only || is_failed_conclusion(run))
        .filter_map(|run| {
            let name = run["name"].as_str().filter(|name| !name.is_empty())?;
            Some(CheckSummaryRow {
                name: name.to_string(),
                summary: run["summary"].as_str().unwrap_or("").to_string(),
            })
        })
        .collect()
}

struct SummaryContinuation {
    page: usize,
    rollup_id: String,
    cursor: String,
}

fn check_summary_query(queries: &[CheckSummaryQuery]) -> String {
    let parts: Vec<String> = queries
        .iter()
        .enumerate()
        .map(|(index, query)| {
            format!(
                r#"p{index}: repository(owner: "{owner}", name: "{repo}") {{
                    pullRequest(number: {number}) {{
                        headRefOid
                        commits(last: 1) {{
                            nodes {{ commit {{
                                statusCheckRollup {{
                                    id
                                    contexts(first: 100) {{ {SUMMARY_CONTEXT_FIELDS} }}
                                }}
                            }} }}
                        }}
                    }}
                }}"#,
                owner = graphql_string(&query.owner),
                repo = graphql_string(&query.repo),
                number = query.number,
            )
        })
        .collect();
    format!("query {{\n{}\n}}", parts.join("\n"))
}

struct PendingSummaryPage {
    page: CheckSummaryPage,
    nodes: Vec<serde_json::Value>,
}

fn parse_check_summaries_nodes(
    json: &serde_json::Value,
    queries: &[CheckSummaryQuery],
) -> Option<(Vec<PendingSummaryPage>, Vec<SummaryContinuation>)> {
    if json["errors"]
        .as_array()
        .is_some_and(|errors| !errors.is_empty())
    {
        return None;
    }
    let mut pages = Vec::with_capacity(queries.len());
    let mut more = Vec::new();
    for (index, query) in queries.iter().enumerate() {
        let pr = &json["data"][&format!("p{index}")]["pullRequest"];
        if pr.is_null() {
            continue;
        }
        let rollup = &pr["commits"]["nodes"][0]["commit"]["statusCheckRollup"];
        let contexts = &rollup["contexts"];
        if let (Some(rollup_id), Some(cursor)) = (rollup["id"].as_str(), next_page_cursor(contexts))
        {
            more.push(SummaryContinuation {
                page: pages.len(),
                rollup_id: rollup_id.to_string(),
                cursor,
            });
        }
        let nodes = contexts["nodes"].as_array().cloned().unwrap_or_default();
        pages.push(PendingSummaryPage {
            page: CheckSummaryPage {
                owner: query.owner.clone(),
                repo: query.repo.clone(),
                number: query.number,
                head_oid: pr["headRefOid"].as_str().unwrap_or("").to_string(),
                failures_only: query.failures_only,
                rows: Vec::new(),
            },
            nodes,
        });
    }
    Some((pages, more))
}

#[cfg(test)]
fn parse_check_summaries(
    json: &serde_json::Value,
    queries: &[CheckSummaryQuery],
) -> Option<(Vec<CheckSummaryPage>, Vec<SummaryContinuation>)> {
    let (pages, more) = parse_check_summaries_nodes(json, queries)?;
    let pages = pages
        .into_iter()
        .map(|mut pending| {
            pending.page.rows = summary_rows_from_nodes(&pending.nodes, pending.page.failures_only);
            pending.page
        })
        .collect();
    Some((pages, more))
}

#[tracing::instrument(skip_all)]
pub fn fetch_check_summaries(queries: &[CheckSummaryQuery]) -> Option<Vec<CheckSummaryPage>> {
    fetch_check_summaries_with(queries, run_graphql)
}

fn fetch_check_summaries_with(
    queries: &[CheckSummaryQuery],
    mut fetch: impl FnMut(&str) -> Option<serde_json::Value>,
) -> Option<Vec<CheckSummaryPage>> {
    if queries.is_empty() {
        return Some(Vec::new());
    }
    let json = fetch(&check_summary_query(queries))?;
    let (mut pages, mut pending) = parse_check_summaries_nodes(&json, queries)?;
    let mut seen_cursors = std::collections::HashSet::new();
    while let Some(next) = pending.pop() {
        if !seen_cursors.insert((next.rollup_id.clone(), next.cursor.clone())) {
            return None;
        }
        let json = fetch(&rollup_contexts_page_query(
            SUMMARY_CONTEXT_FIELDS,
            &next.rollup_id,
            &next.cursor,
        ))?;
        let contexts = &json["data"]["node"]["contexts"];
        let page = &mut pages[next.page];
        if let Some(nodes) = contexts["nodes"].as_array() {
            page.nodes.extend(nodes.iter().cloned());
        }
        if let Some(cursor) = next_page_cursor(contexts) {
            pending.push(SummaryContinuation { cursor, ..next });
        }
    }
    Some(
        pages
            .into_iter()
            .map(|mut pending| {
                pending.page.rows =
                    summary_rows_from_nodes(&pending.nodes, pending.page.failures_only);
                pending.page
            })
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn checks_page(nodes: Vec<serde_json::Value>, cursor: Option<&str>) -> serde_json::Value {
        serde_json::json!({
            "nodes": nodes,
            "pageInfo": { "hasNextPage": cursor.is_some(), "endCursor": cursor }
        })
    }

    fn checks_batch_fixture(contexts: serde_json::Value) -> serde_json::Value {
        serde_json::json!({
            "data": {
                "rateLimit": { "cost": 2, "remaining": 100, "resetAt": "reset" },
                "pr15": { "pullRequest": {
                    "headRefOid": "head-1",
                    "commits": { "nodes": [{ "commit": { "statusCheckRollup": {
                        "id": "rollup-1", "state": "FAILURE", "contexts": contexts
                    } } }] }
                } }
            }
        })
    }

    #[test]
    fn fetch_checks_batch_keeps_single_page_and_absent_rollup_without_followups() {
        let mut first = checks_batch_fixture(checks_page(
            vec![serde_json::json!({
                "__typename": "CheckRun", "name": "test", "conclusion": "SUCCESS"
            })],
            None,
        ));
        first["data"]["pr16"] = serde_json::json!({ "pullRequest": {
            "headRefOid": "head-2", "commits": { "nodes": [] }
        } });
        let expected = first.clone();
        let mut page = Some(first);
        let result = fetch_checks_batch_with(
            15,
            &[
                ("owner".into(), "repo".into(), 1),
                ("owner".into(), "repo".into(), 2),
            ],
            |_| Some(page.take().expect("single request")),
        )
        .unwrap();

        assert_eq!(result, expected);
        let update = parse_checks_data(&result, 16, false, ReviewState::Mine, &None).unwrap();
        assert_eq!(update.checks_state, ChecksState::Unknown);
    }

    #[test]
    fn fetch_checks_batch_includes_failures_after_first_hundred_checks() {
        let first = checks_batch_fixture(checks_page(
            (0..100).map(|i| serde_json::json!({
                "__typename": "CheckRun", "name": format!("pass-{i}"), "conclusion": "SUCCESS"
            })).collect(),
            Some("cursor-100"),
        ));
        let second = serde_json::json!({ "data": {
            "rateLimit": { "cost": 1, "remaining": 99, "resetAt": "reset" },
            "node": { "contexts": checks_page(vec![serde_json::json!({
                "__typename": "CheckRun", "name": "failed-test", "conclusion": "FAILURE"
            })], Some("cursor-101")) }
        } });
        let third = serde_json::json!({ "data": {
            "rateLimit": { "cost": 1, "remaining": 98, "resetAt": "reset" },
            "node": { "contexts": checks_page(vec![serde_json::json!({
                "__typename": "StatusContext", "context": "external-check", "state": "SUCCESS"
            })], None) }
        } });
        let mut pages = [first, second, third].into_iter();
        let mut queries = Vec::new();
        let result = fetch_checks_batch_with(15, &[("owner".into(), "repo".into(), 1)], |query| {
            queries.push(query.to_owned());
            pages.next()
        })
        .unwrap();
        let update = parse_checks_data(&result, 15, false, ReviewState::Mine, &None).unwrap();

        assert_eq!(update.checks_state, ChecksState::Failure);
        assert_eq!(update.check_runs.len(), 102);
        assert_eq!(queries.len(), 3);
        assert!(queries[1].contains("node(id: \"rollup-1\")"));
        assert!(queries[1].contains("after: \"cursor-100\""));
        assert!(queries[2].contains("after: \"cursor-101\""));
        let limit = parse_checks_rate_limit(&result).unwrap();
        assert_eq!(limit.cost, 4);
        assert_eq!(limit.remaining, 98);
    }

    #[test]
    fn fetch_checks_batch_discards_incomplete_pr_when_followup_fails() {
        for followup in [
            None,
            Some(serde_json::json!({
                "errors": [{ "message": "unavailable" }],
                "data": { "node": { "contexts": checks_page(vec![], None) } }
            })),
            Some(serde_json::json!({ "data": { "node": null } })),
        ] {
            let mut first = checks_batch_fixture(checks_page(vec![], Some("cursor-100")));
            first["data"]["pr16"] = first["data"]["pr15"].clone();
            first["data"]["pr16"]["pullRequest"]["commits"]["nodes"][0]["commit"]["statusCheckRollup"]
                ["contexts"] = checks_page(vec![], None);
            let mut pages = [Some(first), followup].into_iter();
            let result = fetch_checks_batch_with(
                15,
                &[
                    ("owner".into(), "repo".into(), 1),
                    ("owner".into(), "repo".into(), 2),
                ],
                |_| pages.next().flatten(),
            )
            .unwrap();

            assert!(parse_checks_data(&result, 15, false, ReviewState::Mine, &None).is_none());
            assert!(parse_checks_data(&result, 16, false, ReviewState::Mine, &None).is_some());
        }
    }

    #[test]
    fn fetch_checks_batch_rejects_missing_or_repeated_cursor() {
        for cursor in [serde_json::Value::Null, serde_json::json!("cursor-100")] {
            let mut first = checks_batch_fixture(checks_page(vec![], Some("cursor-100")));
            first["data"]["pr15"]["pullRequest"]["commits"]["nodes"][0]["commit"]["statusCheckRollup"]
                ["contexts"]["pageInfo"]["endCursor"] = cursor;
            let second = serde_json::json!({ "data": { "node": {
                "contexts": checks_page(vec![], Some("cursor-100"))
            } } });
            let mut pages = [first, second].into_iter();
            let result = fetch_checks_batch_with(15, &[("owner".into(), "repo".into(), 1)], |_| {
                pages.next()
            })
            .unwrap();

            assert!(parse_checks_data(&result, 15, false, ReviewState::Mine, &None).is_none());
        }
    }

    fn check_run(
        name: &str,
        conclusion: &str,
        completed_at: Option<&str>,
        summary: &str,
    ) -> CheckRun {
        CheckRun {
            name: name.to_string(),
            state: ChecksState::Failure,
            status: String::new(),
            details_url: String::new(),
            conclusion: conclusion.to_string(),
            started_at: None,
            completed_at: completed_at.map(str::to_string),
            output_summary: summary.to_string(),
        }
    }

    #[test]
    fn test_parse_checks_data_includes_head_ref_name() {
        let json: serde_json::Value = serde_json::json!({
            "data": {
                "pr0": {
                    "pullRequest": {
                        "headRefOid": "head-1",
                        "isDraft": false,
                        "mergeStateStatus": "CLEAN",
                        "headRefName": "feature/my-branch",
                        "baseRef": {
                            "branchProtectionRule": {
                                "requiresApprovingReviews": true,
                                "requiredApprovingReviewCount": 2,
                                "requiresCodeOwnerReviews": true
                            }
                        },
                        "commits": { "nodes": [{ "commit": { "statusCheckRollup": { "state": "SUCCESS", "contexts": { "nodes": [] } } } }] },
                        "latestReviews": { "nodes": [] },
                        "reviewRequests": { "nodes": [] }
                    }
                }
            }
        });

        let result = parse_checks_data(&json, 0, false, ReviewState::Requested, &None).unwrap();
        assert_eq!(result.head_ref_name, "feature/my-branch");
        assert_eq!(result.merge_state_status.as_deref(), Some("CLEAN"));
        assert_eq!(result.required_approving_review_count, 2);
        assert!(result.requires_code_owner_reviews);
    }

    #[test]
    fn parse_checks_data_reads_review_requirements_from_rulesets() {
        let json: serde_json::Value = serde_json::json!({
            "data": {
                "pr0": {
                    "pullRequest": {
                        "headRefOid": "head-1",
                        "baseRef": {
                            "branchProtectionRule": null,
                            "rules": { "nodes": [
                                { "parameters": { "requireCodeOwnerReview": true, "requiredApprovingReviewCount": 1 } }
                            ] }
                        },
                        "commits": { "nodes": [{ "commit": { "statusCheckRollup": { "state": "SUCCESS", "contexts": { "nodes": [] } } } }] },
                        "latestReviews": { "nodes": [] },
                        "reviewRequests": { "nodes": [] }
                    }
                }
            }
        });

        let result = parse_checks_data(&json, 0, false, ReviewState::Requested, &None).unwrap();
        assert_eq!(result.required_approving_review_count, 1);
        assert!(result.requires_code_owner_reviews);
    }

    #[test]
    fn checks_batch_query_asks_for_ruleset_review_requirements() {
        let query = checks_batch_query(0, &[("owner".to_string(), "repo".to_string(), 1)]);
        assert!(query.contains("requireCodeOwnerReview requiredApprovingReviewCount"));
    }

    #[test]
    fn parse_checks_data_sorts_check_runs_by_longest_duration_first() {
        let json: serde_json::Value = serde_json::json!({
            "data": {
                "pr0": {
                    "pullRequest": {
                        "headRefOid": "head-1",
                        "isDraft": false,
                        "headRefName": "feature/my-branch",
                        "baseRef": {
                            "branchProtectionRule": {
                                "requiresApprovingReviews": false,
                                "requiredApprovingReviewCount": 0,
                                "requiresCodeOwnerReviews": false
                            }
                        },
                        "commits": { "nodes": [{ "commit": { "statusCheckRollup": {
                            "state": "SUCCESS",
                            "contexts": { "nodes": [
                                {
                                    "__typename": "CheckRun",
                                    "name": "short",
                                    "conclusion": "SUCCESS",
                                    "detailsUrl": "",
                                    "startedAt": "2024-01-15T12:00:00Z",
                                    "completedAt": "2024-01-15T12:01:00Z",
                                    "summary": ""
                                },
                                {
                                    "__typename": "StatusContext",
                                    "context": "legacy-status",
                                    "state": "SUCCESS",
                                    "targetUrl": ""
                                },
                                {
                                    "__typename": "CheckRun",
                                    "name": "long",
                                    "conclusion": "SUCCESS",
                                    "detailsUrl": "",
                                    "startedAt": "2024-01-15T12:00:00Z",
                                    "completedAt": "2024-01-15T12:10:00Z",
                                    "summary": "line 1\nline 2\nline 3\nline 4\nline 5\nline 6"
                                },
                                {
                                    "__typename": "CheckRun",
                                    "name": "medium",
                                    "conclusion": "SUCCESS",
                                    "detailsUrl": "",
                                    "startedAt": "2024-01-15T12:00:00Z",
                                    "completedAt": "2024-01-15T12:03:00Z",
                                    "summary": ""
                                },
                                {
                                    "__typename": "CheckRun",
                                    "name": "running",
                                    "conclusion": null,
                                    "detailsUrl": "",
                                    "startedAt": "2024-01-15T12:00:00Z",
                                    "completedAt": null,
                                    "summary": ""
                                }
                            ] }
                        } } }] },
                        "latestReviews": { "nodes": [] },
                        "reviewRequests": { "nodes": [] }
                    }
                }
            }
        });

        let result = parse_checks_data(&json, 0, false, ReviewState::Requested, &None).unwrap();
        let names: Vec<&str> = result
            .check_runs
            .iter()
            .map(|run| run.name.as_str())
            .collect();
        assert_eq!(
            names,
            vec!["running", "long", "medium", "short", "legacy-status"]
        );
        assert!(result.check_runs[1].output_summary.contains("line 6"));
    }

    #[test]
    fn parse_checks_data_prioritizes_failures_and_actionable_checks_before_passing() {
        let json: serde_json::Value = serde_json::json!({
            "data": {
                "pr0": {
                    "pullRequest": {
                        "headRefOid": "head-1",
                        "commits": { "nodes": [{ "commit": { "statusCheckRollup": {
                            "state": "FAILURE",
                            "contexts": { "nodes": [
                                {
                                    "__typename": "CheckRun",
                                    "name": "pass-long",
                                    "status": "COMPLETED",
                                    "conclusion": "SUCCESS",
                                    "detailsUrl": "",
                                    "startedAt": "2024-01-15T12:00:00Z",
                                    "completedAt": "2024-01-15T12:10:00Z",
                                    "summary": ""
                                },
                                {
                                    "__typename": "CheckRun",
                                    "name": "skipped",
                                    "status": "COMPLETED",
                                    "conclusion": "SKIPPED",
                                    "detailsUrl": "",
                                    "startedAt": "2024-01-15T12:00:00Z",
                                    "completedAt": "2024-01-15T12:00:05Z",
                                    "summary": ""
                                },
                                {
                                    "__typename": "CheckRun",
                                    "name": "neutral",
                                    "status": "COMPLETED",
                                    "conclusion": "NEUTRAL",
                                    "detailsUrl": "",
                                    "startedAt": "2024-01-15T12:00:00Z",
                                    "completedAt": "2024-01-15T12:01:00Z",
                                    "summary": ""
                                },
                                {
                                    "__typename": "CheckRun",
                                    "name": "stale",
                                    "status": "COMPLETED",
                                    "conclusion": "STALE",
                                    "detailsUrl": "",
                                    "startedAt": "2024-01-15T12:00:00Z",
                                    "completedAt": "2024-01-15T12:02:00Z",
                                    "summary": ""
                                },
                                {
                                    "__typename": "CheckRun",
                                    "name": "queued",
                                    "status": "QUEUED",
                                    "conclusion": null,
                                    "detailsUrl": "",
                                    "startedAt": null,
                                    "completedAt": null,
                                    "summary": ""
                                },
                                {
                                    "__typename": "CheckRun",
                                    "name": "running",
                                    "status": "IN_PROGRESS",
                                    "conclusion": null,
                                    "detailsUrl": "",
                                    "startedAt": "2024-01-15T12:00:00Z",
                                    "completedAt": null,
                                    "summary": ""
                                },
                                {
                                    "__typename": "CheckRun",
                                    "name": "deploy-approval",
                                    "status": "WAITING",
                                    "conclusion": null,
                                    "detailsUrl": "",
                                    "startedAt": "2024-01-15T12:00:00Z",
                                    "completedAt": null,
                                    "summary": ""
                                },
                                {
                                    "__typename": "CheckRun",
                                    "name": "cancelled",
                                    "status": "COMPLETED",
                                    "conclusion": "CANCELLED",
                                    "detailsUrl": "",
                                    "startedAt": "2024-01-15T12:00:00Z",
                                    "completedAt": "2024-01-15T12:05:00Z",
                                    "summary": ""
                                },
                                {
                                    "__typename": "CheckRun",
                                    "name": "fail-fast",
                                    "status": "COMPLETED",
                                    "conclusion": "FAILURE",
                                    "detailsUrl": "",
                                    "startedAt": "2024-01-15T12:00:00Z",
                                    "completedAt": "2024-01-15T12:00:10Z",
                                    "summary": ""
                                },
                                {
                                    "__typename": "CheckRun",
                                    "name": "action-needed",
                                    "status": "COMPLETED",
                                    "conclusion": "ACTION_REQUIRED",
                                    "detailsUrl": "",
                                    "startedAt": "2024-01-15T12:00:00Z",
                                    "completedAt": "2024-01-15T12:01:00Z",
                                    "summary": ""
                                },
                                {
                                    "__typename": "StatusContext",
                                    "context": "legacy-error",
                                    "state": "ERROR",
                                    "targetUrl": ""
                                }
                            ] }
                        } } }] },
                        "latestReviews": { "nodes": [] },
                        "reviewRequests": { "nodes": [] }
                    }
                }
            }
        });

        let result = parse_checks_data(&json, 0, false, ReviewState::Mine, &None).unwrap();
        let names: Vec<&str> = result
            .check_runs
            .iter()
            .map(|run| run.name.as_str())
            .collect();
        assert_eq!(
            names,
            vec![
                "action-needed",
                "fail-fast",
                "legacy-error",
                "cancelled",
                "deploy-approval",
                "running",
                "queued",
                "stale",
                "pass-long",
                "neutral",
                "skipped",
            ]
        );
    }

    #[test]
    fn parse_checks_data_keeps_newest_duplicate_check_run() {
        let json: serde_json::Value = serde_json::json!({
            "data": { "pr0": { "pullRequest": {
                "headRefOid": "head-1",
                "commits": { "nodes": [{ "commit": { "statusCheckRollup": {
                    "state": "FAILURE",
                    "contexts": { "nodes": [
                        { "__typename": "CheckRun", "name": "test", "conclusion": "SUCCESS", "detailsUrl": "", "startedAt": "2024-01-15T12:00:00Z", "completedAt": "2024-01-15T12:10:00Z", "summary": "" },
                        { "__typename": "CheckRun", "name": "test", "conclusion": "FAILURE", "detailsUrl": "", "startedAt": "2024-01-15T12:00:00Z", "completedAt": "2024-01-15T12:05:00Z", "summary": "" }
                    ] }
                } } }] },
                "latestReviews": { "nodes": [] },
                "reviewRequests": { "nodes": [] }
            } } }
        });

        let result = parse_checks_data(&json, 0, false, ReviewState::Requested, &None).unwrap();

        assert_eq!(result.checks_state, ChecksState::Success);
        assert_eq!(result.check_runs[0].state, ChecksState::Success);
    }

    #[test]
    fn parse_checks_data_marks_team_review_request_as_team() {
        let json = serde_json::json!({
            "data": { "pr0": { "pullRequest": {
                "headRefOid": "head-1",
                "commits": { "nodes": [] },
                "latestReviews": { "nodes": [] },
                "reviewRequests": { "nodes": [
                    { "requestedReviewer": { "__typename": "Team", "slug": "frontend" } },
                    { "requestedReviewer": { "__typename": "User", "login": "alice" } }
                ] }
            } } }
        });

        let result = parse_checks_data(&json, 0, false, ReviewState::Requested, &None).unwrap();

        assert_eq!(result.reviewers.len(), 2);
        assert_eq!(result.reviewers[0].login, "frontend");
        assert!(result.reviewers[0].is_team);
        assert_eq!(result.reviewers[1].login, "alice");
        assert!(!result.reviewers[1].is_team);
    }

    #[test]
    fn parse_checks_data_rejects_graphql_errors_or_missing_head_oid() {
        let graphql_error = serde_json::json!({
            "errors": [{ "message": "partial response" }],
            "data": { "pr0": { "pullRequest": {} } }
        });
        let missing_head = serde_json::json!({
            "data": { "pr0": { "pullRequest": {} } }
        });

        assert!(
            parse_checks_data(&graphql_error, 0, false, ReviewState::Requested, &None).is_none()
        );
        assert!(
            parse_checks_data(&missing_head, 0, false, ReviewState::Requested, &None).is_none()
        );
    }

    #[test]
    fn cancelled_only_checks_are_treated_as_failure() {
        let json = serde_json::json!({
            "data": { "pr0": { "pullRequest": {
                "headRefOid": "head-1",
                "commits": { "nodes": [{ "commit": { "statusCheckRollup": {
                    "state": "FAILURE",
                    "contexts": { "nodes": [{
                        "__typename": "CheckRun",
                        "name": "cancelled job",
                        "conclusion": "CANCELLED",
                        "detailsUrl": "",
                        "startedAt": "2026-07-16T00:00:00Z",
                        "completedAt": "2026-07-16T00:01:00Z",
                        "summary": ""
                    }] }
                } } }] },
                "latestReviews": { "nodes": [] },
                "reviewRequests": { "nodes": [] }
            } } }
        });

        let result = parse_checks_data(&json, 0, false, ReviewState::Requested, &None).unwrap();

        assert_eq!(result.checks_state, ChecksState::Failure);
        assert_eq!(result.check_runs[0].state, ChecksState::Failure);
        assert_eq!(result.check_runs[0].conclusion, "CANCELLED");
    }

    #[test]
    fn a_failed_check_wins_over_checks_still_running() {
        let json = serde_json::json!({
            "data": { "pr0": { "pullRequest": {
                "headRefOid": "head-1",
                "commits": { "nodes": [{ "commit": { "statusCheckRollup": {
                    "state": "PENDING",
                    "contexts": { "nodes": [
                        {
                            "__typename": "CheckRun", "name": "lint",
                            "conclusion": "FAILURE", "detailsUrl": "",
                            "startedAt": "2026-11-11T00:00:00Z",
                            "completedAt": "2026-11-11T00:01:00Z"
                        },
                        {
                            "__typename": "CheckRun", "name": "test",
                            "conclusion": null, "detailsUrl": "",
                            "startedAt": "2026-11-11T00:00:00Z",
                            "completedAt": null
                        }
                    ] }
                } } }] }
            } } }
        });

        let result = parse_checks_data(&json, 0, false, ReviewState::Mine, &None).unwrap();

        assert_eq!(result.checks_state, ChecksState::Failure);
    }

    #[test]
    fn cancelled_checks_only_yield_to_a_later_run_with_the_same_name() {
        for conclusion in ["SUCCESS", "", "CANCELLED"] {
            for reverse in [false, true] {
                let mut nodes = vec![
                    serde_json::json!({
                        "__typename": "CheckRun", "name": "preview",
                        "conclusion": "CANCELLED", "detailsUrl": "cancelled",
                        "startedAt": "2026-10-22T00:00:00Z",
                        "completedAt": "2026-10-22T00:02:00Z"
                    }),
                    serde_json::json!({
                        "__typename": "CheckRun", "name": "preview",
                        "conclusion": conclusion, "detailsUrl": "replacement",
                        "startedAt": "2026-10-22T00:01:00Z",
                        "completedAt": if conclusion.is_empty() { None } else { Some("2026-10-22T00:03:00Z") }
                    }),
                ];
                if reverse {
                    nodes.reverse();
                }
                let mut json = serde_json::json!({
                    "data": { "pr0": { "pullRequest": {
                        "headRefOid": "head-1",
                        "commits": { "nodes": [{ "commit": { "statusCheckRollup": {
                            "state": "FAILURE", "contexts": { "nodes": nodes }
                        } } }] }
                    } } }
                });
                let result = parse_checks_data(&json, 0, false, ReviewState::Mine, &None).unwrap();
                let expected = match conclusion {
                    "SUCCESS" => ChecksState::Success,
                    "" => ChecksState::Pending,
                    _ => ChecksState::Failure,
                };
                assert_eq!(
                    result.checks_state, expected,
                    "{conclusion}, reverse={reverse}"
                );
                assert_eq!(result.check_runs.len(), 1);
                assert_eq!(result.check_runs[0].details_url, "replacement");

                let nodes = json["data"]["pr0"]["pullRequest"]["commits"]["nodes"][0]["commit"]
                    ["statusCheckRollup"]["contexts"]["nodes"]
                    .as_array_mut()
                    .unwrap();
                let replacement = nodes
                    .iter_mut()
                    .find(|node| node["detailsUrl"] == "replacement")
                    .unwrap();
                replacement["name"] = "test".into();
                let result = parse_checks_data(&json, 0, false, ReviewState::Mine, &None).unwrap();
                assert_eq!(result.check_runs.len(), 2);
                assert_eq!(
                    result
                        .check_runs
                        .iter()
                        .find(|run| run.name == "preview")
                        .unwrap()
                        .state,
                    ChecksState::Failure
                );
            }
        }
    }

    #[test]
    fn checks_batch_query_requests_rate_limit_data() {
        let query = checks_batch_query(0, &[("owner".to_string(), "repo".to_string(), 1)]);

        assert!(query.contains("rateLimit { cost remaining resetAt }"));
        assert!(query.contains("reviewRequests(first: 100)"));
        assert!(
            !query.contains("summary"),
            "check summaries are loaded for failures and the CI popup, not every poll"
        );
    }

    #[test]
    fn checks_batch_query_requests_check_run_status() {
        let query = checks_batch_query(0, &[("owner".to_string(), "repo".to_string(), 1)]);

        assert!(query.contains("status\n") || query.contains("status "));
    }

    #[test]
    fn checks_batch_query_requests_recency_fields() {
        let query = checks_batch_query(0, &[("owner".to_string(), "repo".to_string(), 1)]);

        assert!(query.contains("databaseId"));
        assert!(query.contains("createdAt"));
    }

    #[test]
    fn parse_checks_data_keeps_newest_duplicate_status_context_by_created_at() {
        for reverse in [false, true] {
            let mut nodes = vec![
                serde_json::json!({
                    "__typename": "StatusContext",
                    "context": "ci/deploy",
                    "state": "FAILURE",
                    "targetUrl": "https://ci.example/1",
                    "createdAt": "2026-12-10T09:00:00Z"
                }),
                serde_json::json!({
                    "__typename": "StatusContext",
                    "context": "ci/deploy",
                    "state": "SUCCESS",
                    "targetUrl": "https://ci.example/2",
                    "createdAt": "2026-12-10T09:05:00Z"
                }),
            ];
            if reverse {
                nodes.reverse();
            }
            let json = serde_json::json!({
                "data": { "pr0": { "pullRequest": {
                    "headRefOid": "head-1",
                    "commits": { "nodes": [{ "commit": { "statusCheckRollup": {
                        "state": "FAILURE",
                        "contexts": { "nodes": nodes }
                    } } }] }
                } } }
            });

            let result = parse_checks_data(&json, 0, false, ReviewState::Mine, &None).unwrap();

            assert_eq!(
                result.checks_state,
                ChecksState::Success,
                "reverse={reverse}"
            );
            assert_eq!(result.check_runs.len(), 1);
            assert_eq!(result.check_runs[0].state, ChecksState::Success);
            assert_eq!(result.check_runs[0].details_url, "https://ci.example/2");
        }
    }

    #[test]
    fn parse_checks_data_prefers_queued_rerun_over_older_completed_check_run() {
        for reverse in [false, true] {
            let mut nodes = vec![
                serde_json::json!({
                    "__typename": "CheckRun",
                    "databaseId": 100,
                    "name": "test",
                    "status": "COMPLETED",
                    "conclusion": "FAILURE",
                    "detailsUrl": "https://github.com/acme/rocket/actions/runs/1/job/100",
                    "startedAt": "2026-12-10T09:00:00Z",
                    "completedAt": "2026-12-10T09:05:00Z"
                }),
                serde_json::json!({
                    "__typename": "CheckRun",
                    "databaseId": 200,
                    "name": "test",
                    "status": "QUEUED",
                    "conclusion": null,
                    "detailsUrl": "https://github.com/acme/rocket/actions/runs/2/job/200",
                    "startedAt": null,
                    "completedAt": null
                }),
            ];
            if reverse {
                nodes.reverse();
            }
            let json = serde_json::json!({
                "data": { "pr0": { "pullRequest": {
                    "headRefOid": "head-1",
                    "commits": { "nodes": [{ "commit": { "statusCheckRollup": {
                        "state": "FAILURE",
                        "contexts": { "nodes": nodes }
                    } } }] }
                } } }
            });

            let result = parse_checks_data(&json, 0, false, ReviewState::Mine, &None).unwrap();

            assert_eq!(
                result.checks_state,
                ChecksState::Pending,
                "reverse={reverse}"
            );
            assert_eq!(result.check_runs.len(), 1);
            assert_eq!(result.check_runs[0].status, "QUEUED");
            assert_eq!(
                result.check_runs[0].details_url,
                "https://github.com/acme/rocket/actions/runs/2/job/200"
            );
        }
    }

    #[test]
    fn parse_checks_data_populates_status_for_check_run_and_status_context() {
        let json = serde_json::json!({
            "data": { "pr0": { "pullRequest": {
                "headRefOid": "head-1",
                "commits": { "nodes": [{ "commit": { "statusCheckRollup": {
                    "state": "PENDING",
                    "contexts": { "nodes": [
                        {
                            "__typename": "CheckRun",
                            "name": "test",
                            "status": "IN_PROGRESS",
                            "conclusion": null,
                            "detailsUrl": "",
                            "startedAt": "2026-11-11T00:00:00Z",
                            "completedAt": null
                        },
                        {
                            "__typename": "CheckRun",
                            "name": "approval",
                            "status": "WAITING",
                            "conclusion": null,
                            "detailsUrl": "",
                            "startedAt": "2026-11-11T00:00:00Z",
                            "completedAt": null
                        },
                        {
                            "__typename": "StatusContext",
                            "context": "external/gate",
                            "state": "PENDING",
                            "targetUrl": ""
                        }
                    ] }
                } } }] }
            } } }
        });

        let result = parse_checks_data(&json, 0, false, ReviewState::Mine, &None).unwrap();
        let find = |name: &str| {
            result
                .check_runs
                .iter()
                .find(|run| run.name == name)
                .unwrap()
        };

        assert_eq!(find("test").status, "IN_PROGRESS");
        assert!(find("test").is_running());
        assert_eq!(find("approval").status, "WAITING");
        assert!(!find("approval").is_running());
        assert_eq!(find("external/gate").status, "PENDING");
        assert!(!find("external/gate").is_running());
    }

    #[test]
    fn preserve_check_summaries_keeps_text_for_the_same_completion() {
        let previous = check_run("test", "FAILURE", Some("t1"), "boom");
        let mut incoming = vec![check_run("test", "FAILURE", Some("t1"), "")];

        preserve_check_summaries(&[previous], &mut incoming);

        assert_eq!(incoming[0].output_summary, "boom");
    }

    #[test]
    fn preserve_check_summaries_drops_text_when_the_run_completes_again() {
        let previous = check_run("test", "FAILURE", Some("t1"), "boom");
        let mut incoming = vec![check_run("test", "FAILURE", Some("t2"), "")];

        preserve_check_summaries(&[previous], &mut incoming);

        assert!(incoming[0].output_summary.is_empty());
    }

    #[test]
    fn failed_annotation_query_reads_the_rollup_within_graphql_node_limit() {
        let query = failed_annotation_query("acme", "rocket", "abc123");

        assert!(query.contains("statusCheckRollup"));
        assert!(query.contains("conclusion"));
        assert!(query.contains("annotations(first: 100)"));
        assert!(
            !query.contains("checkSuites"),
            "checkSuites × checkRuns × annotations exceeds GitHub's 500,000 node limit"
        );
    }

    #[test]
    fn parse_failed_annotations_reads_locations_and_further_pages() {
        let json = serde_json::json!({
            "data": { "repository": { "object": { "statusCheckRollup": { "id": "SCR_1", "contexts": {
                "pageInfo": { "hasNextPage": true, "endCursor": "contexts-2" },
                "nodes": [
                    {
                        "id": "CR_0",
                        "name": "build",
                        "conclusion": "SUCCESS",
                        "annotations": {
                            "nodes": [{
                                "path": "src/main.rs",
                                "annotationLevel": "WARNING",
                                "message": "deprecated",
                                "title": "build",
                                "location": { "start": { "line": 1 }, "end": { "line": 1 } }
                            }],
                            "pageInfo": { "hasNextPage": true, "endCursor": "ignored" }
                        }
                    },
                    {},
                    {
                        "id": "CR_1",
                        "name": "lint",
                        "conclusion": "FAILURE",
                        "annotations": {
                            "nodes": [{
                                "path": "src/lib.rs",
                                "annotationLevel": "FAILURE",
                                "message": "unused",
                                "title": "lint",
                                "location": { "start": { "line": 4 }, "end": { "line": 6 } }
                            }],
                            "pageInfo": { "hasNextPage": true, "endCursor": "cursor-2" }
                        }
                    },
                    {
                        "id": "CR_2",
                        "name": "test",
                        "conclusion": "TIMED_OUT",
                        "annotations": {
                            "nodes": [],
                            "pageInfo": { "hasNextPage": false, "endCursor": null }
                        }
                    }
                ]
            } } } } }
        });

        let contexts = &json["data"]["repository"]["object"]["statusCheckRollup"]["contexts"];
        let (annotations, more) = parse_failed_annotations(contexts).unwrap();

        assert_eq!(annotations.len(), 1);
        assert_eq!(annotations[0].path, "src/lib.rs");
        assert_eq!(annotations[0].start_line, 4);
        assert_eq!(annotations[0].end_line, 6);
        assert_eq!(annotations[0].check_name, "lint");
        assert_eq!(more.len(), 1);
        assert_eq!(more[0].check_run_id, "CR_1");
        assert_eq!(more[0].cursor, "cursor-2");
    }

    #[test]
    fn fetch_failed_annotations_follows_rollup_context_pages() {
        let first = serde_json::json!({
            "data": { "repository": { "object": { "statusCheckRollup": { "id": "SCR_1", "contexts": {
                "pageInfo": { "hasNextPage": true, "endCursor": "contexts-2" },
                "nodes": []
            } } } } }
        });
        let second = serde_json::json!({
            "data": { "node": { "contexts": {
                "pageInfo": { "hasNextPage": false, "endCursor": null },
                "nodes": [{
                    "id": "CR_9",
                    "name": "e2e",
                    "conclusion": "FAILURE",
                    "annotations": {
                        "nodes": [{
                            "path": "web/app.ts",
                            "annotationLevel": "FAILURE",
                            "message": "timeout",
                            "title": "e2e",
                            "location": { "start": { "line": 9 }, "end": { "line": 9 } }
                        }],
                        "pageInfo": { "hasNextPage": false, "endCursor": null }
                    }
                }]
            } } }
        });
        let mut queries = Vec::new();
        let mut responses = vec![second, first];

        let annotations = fetch_check_annotations_with("acme", "rocket", "abc123", |query| {
            queries.push(query.to_string());
            responses.pop()
        })
        .unwrap();

        assert_eq!(annotations.len(), 1);
        assert_eq!(annotations[0].check_name, "e2e");
        assert!(queries[1].contains(r#"node(id: "SCR_1")"#));
        assert!(queries[1].contains(r#"after: "contexts-2""#));
    }

    #[test]
    fn fetch_failed_annotations_pages_runs_that_share_a_positional_cursor() {
        let failed_run = |id: &str| {
            serde_json::json!({
                "id": id,
                "name": id,
                "conclusion": "FAILURE",
                "annotations": {
                    "nodes": [],
                    "pageInfo": { "hasNextPage": true, "endCursor": "MQ" }
                }
            })
        };
        let first = serde_json::json!({
            "data": { "repository": { "object": { "statusCheckRollup": { "id": "SCR_1", "contexts": {
                "pageInfo": { "hasNextPage": true, "endCursor": "MQ" },
                "nodes": [failed_run("CR_A")]
            } } } } }
        });
        let contexts_page = serde_json::json!({ "data": { "node": { "contexts": {
            "pageInfo": { "hasNextPage": false, "endCursor": null },
            "nodes": [failed_run("CR_B")]
        } } } });
        let annotation_page = || {
            serde_json::json!({ "data": { "node": { "annotations": {
                "nodes": [{
                    "path": "a.rs",
                    "annotationLevel": "FAILURE",
                    "message": "m",
                    "title": "t",
                    "location": { "start": { "line": 1 }, "end": { "line": 1 } }
                }],
                "pageInfo": { "hasNextPage": false, "endCursor": null }
            } } } })
        };
        let mut responses = vec![annotation_page(), annotation_page(), contexts_page, first];

        let annotations =
            fetch_check_annotations_with("acme", "rocket", "abc123", |_| responses.pop()).unwrap();

        assert_eq!(annotations.len(), 2);
    }

    #[test]
    fn fetch_failed_annotations_treats_a_commit_without_checks_as_empty() {
        let json = serde_json::json!({
            "data": { "repository": { "object": { "statusCheckRollup": null } } }
        });
        let mut responses = vec![json];

        let annotations =
            fetch_check_annotations_with("acme", "rocket", "abc123", |_| responses.pop()).unwrap();

        assert!(annotations.is_empty());
    }

    #[test]
    fn fetch_failed_annotations_fails_when_the_commit_is_not_found() {
        for object in [serde_json::Value::Null, serde_json::json!({})] {
            let json = serde_json::json!({
                "data": { "repository": { "object": object } }
            });
            let mut responses = vec![json];

            let annotations =
                fetch_check_annotations_with("acme", "rocket", "abc123", |_| responses.pop());

            assert!(annotations.is_none());
        }
    }

    #[test]
    fn fetch_failed_annotations_keeps_only_the_latest_run_per_check_name() {
        let first = serde_json::json!({
            "data": { "repository": { "object": { "statusCheckRollup": { "id": "SCR_1", "contexts": {
                "pageInfo": { "hasNextPage": true, "endCursor": "contexts-2" },
                "nodes": [
                    {
                        "id": "CR_OLD_FAIL",
                        "databaseId": 100,
                        "name": "lint",
                        "conclusion": "FAILURE",
                        "startedAt": "2026-12-10T09:00:00Z",
                        "completedAt": "2026-12-10T09:01:00Z",
                        "annotations": {
                            "nodes": [{
                                "path": "src/old.rs",
                                "annotationLevel": "FAILURE",
                                "message": "stale lint failure",
                                "title": "lint",
                                "location": { "start": { "line": 1 }, "end": { "line": 1 } }
                            }],
                            "pageInfo": { "hasNextPage": true, "endCursor": "stale-cursor" }
                        }
                    },
                    {
                        "id": "CR_NEW_FAIL",
                        "databaseId": 200,
                        "name": "test",
                        "conclusion": "FAILURE",
                        "startedAt": "2026-12-10T09:05:00Z",
                        "completedAt": "2026-12-10T09:06:00Z",
                        "annotations": {
                            "nodes": [{
                                "path": "src/new.rs",
                                "annotationLevel": "FAILURE",
                                "message": "latest test failure",
                                "title": "test",
                                "location": { "start": { "line": 7 }, "end": { "line": 7 } }
                            }],
                            "pageInfo": { "hasNextPage": false, "endCursor": null }
                        }
                    }
                ]
            } } } } }
        });
        let second = serde_json::json!({
            "data": { "node": { "contexts": {
                "pageInfo": { "hasNextPage": false, "endCursor": null },
                "nodes": [
                    {
                        "id": "CR_NEW_PASS",
                        "databaseId": 300,
                        "name": "lint",
                        "conclusion": "SUCCESS",
                        "startedAt": "2026-12-10T09:05:00Z",
                        "completedAt": "2026-12-10T09:06:00Z",
                        "annotations": {
                            "nodes": [],
                            "pageInfo": { "hasNextPage": false, "endCursor": null }
                        }
                    },
                    {
                        "id": "CR_OLD_TEST_FAIL",
                        "databaseId": 150,
                        "name": "test",
                        "conclusion": "FAILURE",
                        "startedAt": "2026-12-10T09:00:00Z",
                        "completedAt": "2026-12-10T09:01:00Z",
                        "annotations": {
                            "nodes": [{
                                "path": "src/stale_test.rs",
                                "annotationLevel": "FAILURE",
                                "message": "stale test failure",
                                "title": "test",
                                "location": { "start": { "line": 2 }, "end": { "line": 2 } }
                            }],
                            "pageInfo": { "hasNextPage": false, "endCursor": null }
                        }
                    }
                ]
            } } }
        });
        let mut queries = Vec::new();
        let mut responses = vec![second, first];

        let annotations = fetch_check_annotations_with("acme", "rocket", "abc123", |query| {
            queries.push(query.to_string());
            responses.pop()
        })
        .unwrap();

        assert_eq!(
            queries.len(),
            2,
            "stale failed run must not page annotations"
        );
        assert!(queries[0].contains("databaseId"));
        assert!(queries[0].contains("startedAt"));
        assert!(queries[0].contains("completedAt"));
        assert_eq!(annotations.len(), 1);
        assert_eq!(annotations[0].check_name, "test");
        assert_eq!(annotations[0].message, "latest test failure");
    }

    fn summary_query(failures_only: bool) -> Vec<CheckSummaryQuery> {
        vec![CheckSummaryQuery {
            owner: "acme".into(),
            repo: "rocket".into(),
            number: 7,
            failures_only,
        }]
    }

    fn summary_response(contexts: serde_json::Value) -> serde_json::Value {
        serde_json::json!({
            "data": { "p0": { "pullRequest": {
                "headRefOid": "head-9",
                "commits": { "nodes": [{ "commit": {
                    "statusCheckRollup": { "id": "SCR_7", "contexts": contexts }
                } }] }
            } } }
        })
    }

    #[test]
    fn summary_query_reads_the_rollup_instead_of_every_check_suite() {
        let query = check_summary_query(&summary_query(true));

        assert!(query.contains("statusCheckRollup"));
        assert!(query.contains("summary"));
        assert!(query.contains("conclusion"));
        assert!(
            !query.contains("checkSuites"),
            "checkSuites(first: 100) costs a GraphQL point per PR"
        );
    }

    #[test]
    fn parse_check_summaries_keeps_the_head_the_response_names() {
        let json = summary_response(serde_json::json!({
            "nodes": [
                { "name": "test", "conclusion": "FAILURE", "summary": "failed here" },
                { "name": "lint", "conclusion": "SUCCESS", "summary": "clean" },
                {}
            ],
            "pageInfo": { "hasNextPage": false, "endCursor": null }
        }));

        let (pages, more) = parse_check_summaries(&json, &summary_query(true)).unwrap();

        assert_eq!(pages[0].head_oid, "head-9");
        assert_eq!(pages[0].rows.len(), 1);
        assert_eq!(pages[0].rows[0].name, "test");
        assert_eq!(pages[0].rows[0].summary, "failed here");
        assert!(more.is_empty());

        let (pages, _) = parse_check_summaries(&json, &summary_query(false)).unwrap();
        assert_eq!(pages[0].rows.len(), 2);
    }

    #[test]
    fn fetch_check_summaries_pages_two_prs_that_share_a_positional_cursor() {
        let rollup = |id: &str| {
            serde_json::json!({ "pullRequest": {
                "headRefOid": "head",
                "commits": { "nodes": [{ "commit": { "statusCheckRollup": {
                    "id": id,
                    "contexts": {
                        "nodes": [],
                        "pageInfo": { "hasNextPage": true, "endCursor": "MQ" }
                    }
                } } }] }
            } })
        };
        let batch = serde_json::json!({ "data": { "p0": rollup("SCR_A"), "p1": rollup("SCR_B") } });
        let last_page = || {
            serde_json::json!({ "data": { "node": { "contexts": {
                "nodes": [{ "name": "test", "conclusion": "FAILURE", "summary": "boom" }],
                "pageInfo": { "hasNextPage": false, "endCursor": null }
            } } } })
        };
        let mut queries = summary_query(true);
        queries.push(CheckSummaryQuery {
            number: 8,
            ..summary_query(true).remove(0)
        });
        let mut responses = vec![last_page(), last_page(), batch];

        let pages = fetch_check_summaries_with(&queries, |_| responses.pop()).unwrap();

        assert_eq!(pages[0].rows.len(), 1);
        assert_eq!(pages[1].rows.len(), 1);
    }

    #[test]
    fn fetch_check_summaries_follows_rollup_context_pages() {
        let first = summary_response(serde_json::json!({
            "nodes": [{ "name": "test", "conclusion": "FAILURE", "summary": "first" }],
            "pageInfo": { "hasNextPage": true, "endCursor": "contexts-2" }
        }));
        let second = serde_json::json!({
            "data": { "node": { "contexts": {
                "nodes": [{ "name": "e2e", "conclusion": "TIMED_OUT", "summary": "second" }],
                "pageInfo": { "hasNextPage": false, "endCursor": null }
            } } }
        });
        let mut queries = Vec::new();
        let mut responses = vec![second, first];

        let pages = fetch_check_summaries_with(&summary_query(true), |query| {
            queries.push(query.to_string());
            responses.pop()
        })
        .unwrap();

        let names: Vec<_> = pages[0].rows.iter().map(|row| row.name.as_str()).collect();
        assert_eq!(names, ["test", "e2e"]);
        assert!(queries[1].contains(r#"node(id: "SCR_7")"#));
        assert!(queries[1].contains(r#"after: "contexts-2""#));
    }

    #[test]
    fn fetch_check_summaries_keeps_only_the_latest_run_per_check_name() {
        for failures_only in [false, true] {
            let first = summary_response(serde_json::json!({
                "nodes": [
                    {
                        "databaseId": 200,
                        "name": "test",
                        "conclusion": "FAILURE",
                        "summary": "latest failure",
                        "startedAt": "2026-12-10T09:05:00Z",
                        "completedAt": "2026-12-10T09:06:00Z"
                    },
                    {
                        "databaseId": 100,
                        "name": "lint",
                        "conclusion": "FAILURE",
                        "summary": "stale lint failure",
                        "startedAt": "2026-12-10T09:00:00Z",
                        "completedAt": "2026-12-10T09:01:00Z"
                    }
                ],
                "pageInfo": { "hasNextPage": true, "endCursor": "contexts-2" }
            }));
            let second = serde_json::json!({
                "data": { "node": { "contexts": {
                    "nodes": [
                        {
                            "databaseId": 150,
                            "name": "test",
                            "conclusion": "FAILURE",
                            "summary": "stale failure",
                            "startedAt": "2026-12-10T09:00:00Z",
                            "completedAt": "2026-12-10T09:01:00Z"
                        },
                        {
                            "databaseId": 300,
                            "name": "lint",
                            "conclusion": "SUCCESS",
                            "summary": "clean",
                            "startedAt": "2026-12-10T09:05:00Z",
                            "completedAt": "2026-12-10T09:06:00Z"
                        }
                    ],
                    "pageInfo": { "hasNextPage": false, "endCursor": null }
                } } }
            });
            let mut queries = Vec::new();
            let mut responses = vec![second, first];

            let pages = fetch_check_summaries_with(&summary_query(failures_only), |query| {
                queries.push(query.to_string());
                responses.pop()
            })
            .unwrap();

            assert!(queries[0].contains("databaseId"));
            assert!(queries[0].contains("startedAt"));
            assert!(queries[0].contains("completedAt"));
            if failures_only {
                assert_eq!(pages[0].rows.len(), 1);
                assert_eq!(pages[0].rows[0].name, "test");
                assert_eq!(pages[0].rows[0].summary, "latest failure");
            } else {
                let rows: Vec<(&str, &str)> = pages[0]
                    .rows
                    .iter()
                    .map(|row| (row.name.as_str(), row.summary.as_str()))
                    .collect();
                assert_eq!(rows, [("test", "latest failure"), ("lint", "clean")]);
            }
        }
    }

    #[test]
    fn parse_checks_rate_limit_requires_complete_data_without_graphql_errors() {
        let valid = serde_json::json!({
            "data": { "rateLimit": { "cost": 7, "remaining": 900, "resetAt": "2026-07-21T12:00:00Z" } }
        });
        let incomplete = serde_json::json!({
            "data": { "rateLimit": { "cost": 7, "remaining": 900 } }
        });
        let errored = serde_json::json!({
            "errors": [{ "message": "secondary rate limit" }],
            "data": { "rateLimit": { "cost": 7, "remaining": 900, "resetAt": "2026-07-21T12:00:00Z" } }
        });

        let parsed = parse_checks_rate_limit(&valid).unwrap();
        assert_eq!(parsed.cost, 7);
        assert_eq!(parsed.remaining, 900);
        assert!(parse_checks_rate_limit(&incomplete).is_none());
        assert!(parse_checks_rate_limit(&errored).is_none());
    }

    #[test]
    fn actions_rerun_endpoint_extracts_run_id_from_job_url() {
        let endpoint = actions_rerun_endpoint(
            "acme",
            "rocket",
            "https://github.com/acme/rocket/actions/runs/123456789/job/999999999",
        );
        assert_eq!(
            endpoint.as_deref(),
            Some("repos/acme/rocket/actions/runs/123456789/rerun")
        );
    }

    #[test]
    fn failed_actions_rerun_endpoints_deduplicate_runs() {
        let urls = vec![
            "https://github.com/acme/rocket/actions/runs/123/job/1".to_string(),
            "https://github.com/acme/rocket/actions/runs/123/job/2".to_string(),
            "https://github.com/acme/rocket/actions/runs/456".to_string(),
        ];

        assert_eq!(
            failed_actions_rerun_endpoints("acme", "rocket", &urls),
            vec![
                "repos/acme/rocket/actions/runs/123/rerun-failed-jobs",
                "repos/acme/rocket/actions/runs/456/rerun-failed-jobs",
            ]
        );
    }

    #[test]
    fn actions_rerun_endpoint_returns_none_for_non_actions_url() {
        let endpoint = actions_rerun_endpoint(
            "acme",
            "rocket",
            "https://github.com/acme/rocket/checks?check_run_id=42",
        );
        assert!(endpoint.is_none());
    }

    #[test]
    fn actions_rerun_endpoint_extracts_run_id_with_query() {
        let endpoint = actions_rerun_endpoint(
            "acme",
            "rocket",
            "https://github.com/acme/rocket/actions/runs/987654321?check_suite_focus=true",
        );
        assert_eq!(
            endpoint.as_deref(),
            Some("repos/acme/rocket/actions/runs/987654321/rerun")
        );
    }

    #[test]
    fn select_actions_job_id_prefers_the_details_url() {
        let jobs = serde_json::json!([
            {
                "id": 111,
                "name": "test",
                "html_url": "https://github.com/acme/rocket/actions/runs/123/job/111"
            },
            {
                "id": 222,
                "name": "test",
                "html_url": "https://github.com/acme/rocket/actions/runs/123/job/222"
            }
        ]);

        assert_eq!(
            select_actions_job_id(
                &jobs,
                "test",
                "https://github.com/acme/rocket/actions/runs/123/job/222",
            ),
            Some(222)
        );
    }

    #[test]
    fn select_actions_job_id_uses_only_a_unique_name_match() {
        let unique = serde_json::json!([
            { "id": 111, "name": "build" },
            { "id": 222, "name": "test" }
        ]);
        let ambiguous = serde_json::json!([
            { "id": 111, "name": "test" },
            { "id": 222, "name": "test" }
        ]);

        assert_eq!(select_actions_job_id(&unique, "test", ""), Some(222));
        assert_eq!(select_actions_job_id(&ambiguous, "test", ""), None);
    }

    #[test]
    fn actions_job_id_comes_straight_from_the_details_url() {
        assert_eq!(
            actions_job_id_from_details_url(
                "https://github.com/acme/rocket/actions/runs/123/job/456"
            ),
            Some(456)
        );
        assert_eq!(
            actions_job_id_from_details_url(
                "https://github.com/acme/rocket/actions/runs/123/job/456?check_suite_focus=true"
            ),
            Some(456)
        );
        assert_eq!(
            actions_job_id_from_details_url(
                "https://github.com/acme/rocket/actions/runs/123/job/456#step:3:1"
            ),
            Some(456)
        );
    }

    #[test]
    fn actions_job_id_is_absent_when_the_url_does_not_carry_one() {
        // A run-level URL, an attempt URL, and the plural "/jobs/" listing page
        // all lack a usable job id, so the caller must fall back to the API.
        for url in [
            "https://github.com/acme/rocket/actions/runs/123",
            "https://github.com/acme/rocket/actions/runs/123/attempts/2",
            "https://github.com/acme/rocket/actions/runs/123/jobs/456",
            "https://github.com/acme/rocket/actions/runs/123/job/abc",
            "https://github.com/acme/rocket/actions/runs/123/job/",
            "https://circleci.com/acme/rocket/job/456",
            "",
        ] {
            assert_eq!(actions_job_id_from_details_url(url), None, "url = {url}");
        }
    }

    #[test]
    fn truncate_ci_log_keeps_the_utf8_tail_within_the_limit() {
        let mut log = format!("discarded\n{}", "界".repeat(MAX_CI_LOG_BYTES / 3));
        log.push_str("\nFAILURE: last command failed");

        let truncated = truncate_ci_log(log);

        assert!(truncated.len() <= MAX_CI_LOG_BYTES);
        assert!(truncated.starts_with("[earlier log truncated at 10 MiB]\n\n"));
        assert!(!truncated.contains("discarded"));
        assert!(truncated.ends_with("FAILURE: last command failed"));
    }

    #[test]
    fn truncate_ci_log_leaves_logs_at_the_limit_unchanged() {
        let log = "a".repeat(MAX_CI_LOG_BYTES);

        assert_eq!(truncate_ci_log(log.clone()), log);
    }

    #[test]
    fn actions_job_logs_endpoint_targets_raw_job_logs_api() {
        assert_eq!(
            actions_job_logs_endpoint("acme", "rocket", 456),
            "repos/acme/rocket/actions/jobs/456/logs"
        );
    }

    #[test]
    fn decode_ci_log_bytes_passes_through_plain_text() {
        let log = decode_ci_log_bytes(b"hello\nworld\n").unwrap();
        assert_eq!(log, "hello\nworld\n");
    }

    #[test]
    fn decode_ci_log_bytes_rejects_html_error_pages() {
        let err = decode_ci_log_bytes(b"<!DOCTYPE html><html>error</html>").unwrap_err();
        assert!(err.to_string().contains("HTML error page"));
    }

    #[test]
    fn decode_ci_log_bytes_extracts_txt_entries_from_zip() {
        use std::io::{Cursor, Write};

        let mut buffer = Cursor::new(Vec::new());
        {
            let mut zip = zip::ZipWriter::new(&mut buffer);
            let options = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Stored);
            zip.start_file("job/1_Setup.txt", options).unwrap();
            zip.write_all(b"setup ok\n").unwrap();
            zip.start_file("job/2_Build.txt", options).unwrap();
            zip.write_all(b"build failed\n").unwrap();
            zip.finish().unwrap();
        }
        let bytes = buffer.into_inner();
        let log = decode_ci_log_bytes(&bytes).unwrap();
        assert!(log.contains("setup ok"));
        assert!(log.contains("build failed"));
    }

    #[test]
    fn extract_ci_log_from_zip_stops_inflating_at_the_log_limit() {
        use std::io::{Cursor, Write};

        let mut buffer = Cursor::new(Vec::new());
        {
            let mut zip = zip::ZipWriter::new(&mut buffer);
            let options = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Deflated);
            let chunk = vec![b'a'; 1024 * 1024];
            for name in ["job/1_Setup.txt", "job/2_Build.txt"] {
                zip.start_file(name, options).unwrap();
                for _ in 0..MAX_CI_LOG_BYTES / chunk.len() {
                    zip.write_all(&chunk).unwrap();
                }
            }
            zip.finish().unwrap();
        }
        let bytes = buffer.into_inner();

        let combined = extract_ci_log_from_zip(&bytes).unwrap();
        assert!(combined.len() <= MAX_CI_LOG_BYTES + 2, "{}", combined.len());

        let log = decode_ci_log_bytes(&bytes).unwrap();
        assert!(log.len() <= MAX_CI_LOG_BYTES);
        assert!(log.starts_with(TRUNCATED_CI_LOG_PREFIX));
    }

    #[test]
    fn apply_checks_update_clears_conflict_on_closed_and_merged_prs() {
        for state in [crate::types::PrState::Merged, crate::types::PrState::Closed] {
            let mut pr = PullRequest::for_test("owner", "repo", 42015);
            pr.state = state;
            pr.conflicting = true;

            apply_checks_update(
                &mut pr,
                ChecksUpdate {
                    checks_state: ChecksState::Success,
                    check_runs: Vec::new(),
                    draft: false,
                    conflicting: true,
                    mergeable_state: Some("CONFLICTING".to_string()),
                    review_decision: None,
                    merge_state_status: Some("DIRTY".to_string()),
                    reviewers: Vec::new(),
                    review_state: ReviewState::Mine,
                    directly_requested: false,
                    head_ref_name: String::new(),
                    head_oid: String::new(),
                    required_approving_review_count: 0,
                    requires_code_owner_reviews: false,
                },
            );

            assert!(!pr.conflicting, "{state:?} PR must not be conflicting");
        }
    }
}
