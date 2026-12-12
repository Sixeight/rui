use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use anyhow::{Context, Result};

use super::{
    get_user_teams, get_user_teams_for, get_username, is_review_requested, parse_hex_color,
};
use crate::types::{
    ChecksState, DiffFile, GitAttributesPatterns, PrLabel, PrListScope, PullRequest, ReviewState,
    ReviewerInfo, ReviewerState, is_org_wide,
};

#[derive(Clone, Debug, Default)]
pub struct RateLimit {
    pub cost: u64,
    pub remaining: u64,
    pub reset_at: String,
}

#[derive(Debug)]
pub struct PrListFetch {
    pub prs: Vec<PullRequest>,
    pub rate_limit: Option<RateLimit>,
    pub fetched_at: u64,
    pub scope: PrListScope,
}

#[tracing::instrument(skip_all)]
pub fn fetch_diff_patch(owner: &str, repo: &str, number: u64) -> Result<String> {
    let endpoint = format!("repos/{owner}/{repo}/pulls/{number}");
    let response = super::http::request_raw(
        reqwest::Method::GET,
        &endpoint,
        None,
        &[("Accept", "application/vnd.github.v3.diff")],
    )?;
    Ok(String::from_utf8(super::http::response_body(response)?)?)
}

#[tracing::instrument(skip_all)]
pub fn fetch_review_requests(owner: &str, repo: &str, scope: PrListScope) -> Result<PrListFetch> {
    match scope {
        PrListScope::AllOpen | PrListScope::Involved if is_org_wide(repo) => {
            fetch_org_pr_list(owner, scope)
        }
        PrListScope::AllOpen => fetch_all_open_pr_list(owner, repo),
        PrListScope::Involved | PrListScope::Mine => {
            fetch_searched_pr_list(owner, repo, scope, None)
        }
    }
}

pub fn fetch_review_requests_with_cache(
    owner: &str,
    repo: &str,
    scope: PrListScope,
    full_refresh: bool,
    progress: Option<std::sync::mpsc::Sender<Vec<PullRequest>>>,
) -> Result<PrListFetch> {
    if scope != PrListScope::Mine {
        return fetch_review_requests(owner, repo, scope);
    }
    let username = get_username()?;
    let cache = super::cache::load_pr_history(owner, repo, &username);
    super::history::refresh_pr_history_pages(
        cache,
        full_refresh,
        |since, on_page| {
            fetch_history_pages(
                owner,
                repo,
                |cursor| {
                    let after =
                        cursor.map_or_else(String::new, |cursor| format!(r#", after: "{cursor}""#));
                    let query = involved_prs_query(owner, repo, "author:@me", &after, scope, since);
                    let output = run_graphql_query(&query)?;
                    if !output.success() {
                        anyhow::bail!("{}", format_graphql_failure(&output));
                    }
                    parse_involved_pr_list_page(&output.into_json()?)
                },
                on_page,
            )
        },
        |result| super::cache::save_pr_history(owner, repo, &username, result),
        |prs| {
            if let Some(sender) = &progress {
                let _ = sender.send(prs.to_vec());
            }
        },
    )
}

fn fetch_history_pages(
    owner: &str,
    repo: &str,
    mut fetch: impl FnMut(Option<&str>) -> Result<PrListPage>,
    progress: &mut dyn FnMut(&[PullRequest]),
) -> Result<PrListFetch> {
    let mut result = PrListFetch {
        prs: Vec::new(),
        rate_limit: None,
        fetched_at: unix_timestamp_secs(),
        scope: PrListScope::Mine,
    };
    let mut cursor = None;
    let mut seen_cursors = std::collections::HashSet::new();
    loop {
        let page = fetch(cursor.as_deref())?;
        let prs = page
            .nodes
            .iter()
            .map(|node| {
                let (owner, repo, default_branch_name) =
                    node_repository(node, owner, repo, &page.default_branch_name);
                parse_pr_node(
                    node,
                    &owner,
                    &repo,
                    &page.viewer_login,
                    &Default::default(),
                    &default_branch_name,
                )
                .context("Failed to parse a PR history node")
            })
            .collect::<Result<Vec<_>>>()?;
        result.rate_limit = merge_rate_limit(result.rate_limit, page.rate_limit);
        progress(&prs);
        result.prs.extend(prs);
        if result.prs.len() >= 1_000 {
            break;
        }
        let Some(next) = page.next_cursor else { break };
        if !seen_cursors.insert(next.clone()) {
            anyhow::bail!("Repeated PR history cursor: {next}");
        }
        cursor = Some(next);
    }
    result.prs.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
    Ok(result)
}

fn build_pr_details_query(
    owner: &str,
    repo: &str,
    number: u64,
    state: crate::types::PrState,
) -> String {
    let counts = if state == crate::types::PrState::Merged {
        ""
    } else {
        "comments { totalCount } commits { totalCount }"
    };
    format!(
        r#"query {{
        repository(owner: "{owner}", name: "{repo}") {{
            pullRequest(number: {number}) {{
                number state title author {{ login }} updatedAt headRefOid
                body additions deletions changedFiles
                {counts}
            }}
        }}
    }}"#
    )
}

pub fn fetch_pr_details(
    owner: &str,
    repo: &str,
    number: u64,
    state: crate::types::PrState,
) -> Result<PullRequest> {
    let query = build_pr_details_query(owner, repo, number, state);
    let output = run_graphql_query(&query)?;
    if !output.success() {
        anyhow::bail!("{}", format_graphql_failure(&output));
    }
    let json = output.into_json()?;
    if json["errors"]
        .as_array()
        .is_some_and(|errors| !errors.is_empty())
    {
        anyhow::bail!("PR details: {}", json["errors"]);
    }
    parse_pr_node(
        &json["data"]["repository"]["pullRequest"],
        owner,
        repo,
        "",
        &Default::default(),
        "",
    )
    .filter(|pr| pr.details_hydrated)
    .context("Missing PR details")
}

fn merge_rate_limit(current: Option<RateLimit>, page: Option<RateLimit>) -> Option<RateLimit> {
    match (current, page) {
        (Some(mut total), Some(page_limit)) => {
            total.cost = total.cost.saturating_add(page_limit.cost);
            total.remaining = total.remaining.min(page_limit.remaining);
            total.reset_at = page_limit.reset_at;
            Some(total)
        }
        (current @ Some(_), None) => current,
        (None, page_limit) => page_limit,
    }
}

fn fetch_all_open_pr_list(owner: &str, repo: &str) -> Result<PrListFetch> {
    let username = get_username()?;
    let team_slugs = get_user_teams(owner);

    let mut prs = Vec::new();
    let mut rate_limit: Option<RateLimit> = None;
    let pages = fetch_all_open_pr_pages(|cursor, page_size| {
        let after_clause = match cursor {
            Some(c) => format!(r#", after: "{c}""#),
            None => String::new(),
        };
        let query = review_requests_query(owner, repo, &after_clause, page_size);
        run_graphql_query_once(&query)
    })?;

    for page in pages {
        rate_limit = merge_rate_limit(rate_limit, page.rate_limit);
        for node in &page.nodes {
            let pr = parse_pr_node(
                node,
                owner,
                repo,
                &username,
                team_slugs,
                &page.default_branch_name,
            )
            .context("Failed to parse a PR list node")?;
            prs.push(pr);
        }
    }

    Ok(PrListFetch {
        prs,
        rate_limit,
        fetched_at: unix_timestamp_secs(),
        scope: PrListScope::AllOpen,
    })
}

fn fetch_all_open_pr_pages<F>(mut fetch_page: F) -> Result<Vec<PrListPage>>
where
    F: FnMut(Option<&str>, usize) -> Result<GraphqlResponse>,
{
    const PAGE_SIZES: &[usize] = &[25, 10, 5, 1];
    const MAX_ATTEMPTS: u32 = 4;
    const BASE_DELAY: Duration = Duration::from_millis(300);

    let mut pages = Vec::new();
    let mut cursor: Option<String> = None;
    let mut seen_cursors = std::collections::HashSet::new();
    let mut page_size_index = 0;
    let mut attempt = 0;

    loop {
        let output = fetch_page(cursor.as_deref(), PAGE_SIZES[page_size_index])
            .context("Failed to fetch PR list")?;
        if attempt + 1 < MAX_ATTEMPTS && should_retry_pr_list_page(&output) {
            page_size_index = (page_size_index + 1).min(PAGE_SIZES.len() - 1);
            std::thread::sleep(BASE_DELAY * 2u32.pow(attempt));
            attempt += 1;
            continue;
        }
        if !output.success() {
            anyhow::bail!("{}", format_graphql_failure(&output));
        }

        let json = output
            .into_json()
            .context("Failed to parse PR list response")?;
        let page = parse_pr_list_page(&json)?;
        let next_cursor = page.next_cursor.clone();
        pages.push(page);
        attempt = 0;

        match next_cursor {
            Some(next_cursor) => {
                if !seen_cursors.insert(next_cursor.clone()) {
                    anyhow::bail!("Repeated PR list cursor: {next_cursor}");
                }
                cursor = Some(next_cursor);
            }
            None => break,
        }
    }

    Ok(pages)
}

fn fetch_searched_pr_list(
    owner: &str,
    repo: &str,
    scope: PrListScope,
    updated_since: Option<u64>,
) -> Result<PrListFetch> {
    let fetched_at = unix_timestamp_secs();
    let mut prs = Vec::new();
    let mut seen_numbers = std::collections::HashSet::new();
    let mut rate_limit: Option<RateLimit> = None;
    let mut default_branch_name = String::new();

    // GitHub search returns 0 hits for `repo:X (author:@me OR …)`.
    // Query each involvement qualifier separately, but overlap their network waits.
    let qualifiers: &[&str] = match scope {
        PrListScope::Mine => &["author:@me"],
        PrListScope::AllOpen => &[""],
        PrListScope::Involved => INVOLVED_SEARCH_QUALIFIERS,
    };
    let page_groups = fetch_involved_qualifier_pages(qualifiers, &|qualifier, cursor| {
        let after_clause = match &cursor {
            Some(c) => format!(r#", after: "{c}""#),
            None => String::new(),
        };
        let query = involved_prs_query(owner, repo, qualifier, &after_clause, scope, updated_since);
        let output = run_graphql_query(&query).context("Failed to fetch PR list")?;
        if !output.success() {
            anyhow::bail!("{}", format_graphql_failure(&output));
        }

        let json = output.into_text_json("Failed to parse PR list response")?;
        parse_involved_pr_list_page(&json)
    })?;

    let username = page_groups
        .iter()
        .flatten()
        .find_map(|page| (!page.viewer_login.is_empty()).then_some(page.viewer_login.clone()))
        .context("Missing viewer login in involved PR list response")?;
    let owner_type = page_groups
        .iter()
        .flatten()
        .find_map(|page| page.owner_type.as_deref());
    let team_slugs = if scope != PrListScope::Mine && should_fetch_user_teams(owner_type) {
        get_user_teams_for(owner, &username)
    } else {
        static NO_TEAMS: OnceLock<std::collections::HashSet<String>> = OnceLock::new();
        NO_TEAMS.get_or_init(std::collections::HashSet::new)
    };

    for pages in page_groups {
        for page in pages {
            rate_limit = merge_rate_limit(rate_limit, page.rate_limit);
            if !page.default_branch_name.is_empty() {
                default_branch_name = page.default_branch_name;
            }
            for node in &page.nodes {
                let (node_owner, node_repo, node_default_branch) =
                    node_repository(node, owner, repo, &default_branch_name);
                let pr = parse_pr_node(
                    node,
                    &node_owner,
                    &node_repo,
                    &username,
                    team_slugs,
                    &node_default_branch,
                )
                .context("Failed to parse a PR list node")?;
                if seen_numbers.insert((pr.owner.clone(), pr.repo.clone(), pr.number)) {
                    prs.push(pr);
                }
            }
        }
    }

    prs.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));

    Ok(PrListFetch {
        prs,
        rate_limit,
        fetched_at,
        scope,
    })
}

/// Search pages of an org-wide list only carry ids; details are fetched in
/// parallel batches so the list does not wait on one heavy page after another.
const ORG_SEARCH_PAGE_SIZE: usize = 100;
const ORG_DETAIL_BATCH_SIZE: usize = 25;
const ORG_DETAIL_PARALLELISM: usize = 10;

fn org_search_ids_query(owner: &str, search_query: &str, after_clause: &str) -> String {
    format!(
        r#"query {{
                rateLimit {{ cost remaining resetAt }}
                viewer {{ login }}
                search(type: ISSUE, query: "{search_query}", first: {ORG_SEARCH_PAGE_SIZE}{after_clause}) {{
                    nodes {{ ... on PullRequest {{ id number }} }}
                    pageInfo {{ hasNextPage endCursor }}
                }}
                repositoryOwner(login: "{owner}") {{ __typename }}
            }}"#
    )
}

fn org_pr_details_query(ids: &[String]) -> String {
    let ids = ids
        .iter()
        .map(|id| format!("\"{id}\""))
        .collect::<Vec<_>>()
        .join(", ");
    // Merge state is the slow part of the list query; the checks refresh that
    // follows every list fetch fills it in.
    let fields = pr_list_node_fields()
        .lines()
        .filter(|line| !matches!(line.trim(), "mergeable" | "mergeStateStatus"))
        .collect::<Vec<_>>()
        .join("\n");
    format!(
        r#"query {{
                rateLimit {{ cost remaining resetAt }}
                nodes(ids: [{ids}]) {{
                    ... on PullRequest {{
                        {fields}
                        repository {{ name owner {{ login }} defaultBranchRef {{ name }} }}
                    }}
                }}
            }}"#
    )
}

fn parse_rate_limit(json: &serde_json::Value) -> Option<RateLimit> {
    let rate_limit = json["data"]["rateLimit"].as_object()?;
    Some(RateLimit {
        cost: rate_limit.get("cost")?.as_u64()?,
        remaining: rate_limit.get("remaining")?.as_u64()?,
        reset_at: rate_limit.get("resetAt")?.as_str()?.to_owned(),
    })
}

/// Unique ids in first-seen order across every qualifier's search pages.
fn unique_search_ids(page_groups: &[Vec<PrListPage>]) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    page_groups
        .iter()
        .flatten()
        .flat_map(|page| page.nodes.iter())
        .filter_map(|node| node["id"].as_str())
        .filter(|id| seen.insert(id.to_string()))
        .map(str::to_string)
        .collect()
}

fn fetch_org_pr_list(owner: &str, scope: PrListScope) -> Result<PrListFetch> {
    let fetched_at = unix_timestamp_secs();
    let qualifiers: &[&str] = match scope {
        PrListScope::AllOpen => &[""],
        _ => INVOLVED_SEARCH_QUALIFIERS,
    };
    let page_groups = fetch_involved_qualifier_pages(qualifiers, &|qualifier, cursor| {
        let after_clause = cursor.map_or_else(String::new, |c| format!(r#", after: "{c}""#));
        let search_query = involved_prs_search_query(
            owner,
            crate::types::ORG_WIDE_REPO,
            qualifier,
            PrListScope::Involved,
        );
        let query = org_search_ids_query(owner, &search_query, &after_clause);
        let output = run_graphql_query(&query).context("Failed to fetch PR list")?;
        if !output.success() {
            anyhow::bail!("{}", format_graphql_failure(&output));
        }
        let json = output.into_text_json("Failed to parse PR list response")?;
        parse_involved_pr_list_page(&json)
    })?;

    let username = page_groups
        .iter()
        .flatten()
        .find_map(|page| (!page.viewer_login.is_empty()).then_some(page.viewer_login.clone()))
        .context("Missing viewer login in org PR list response")?;
    let owner_type = page_groups
        .iter()
        .flatten()
        .find_map(|page| page.owner_type.as_deref());
    let team_slugs = if should_fetch_user_teams(owner_type) {
        get_user_teams_for(owner, &username)
    } else {
        static NO_TEAMS: OnceLock<std::collections::HashSet<String>> = OnceLock::new();
        NO_TEAMS.get_or_init(std::collections::HashSet::new)
    };
    let mut rate_limit = page_groups.iter().flatten().fold(None, |acc, page| {
        merge_rate_limit(acc, page.rate_limit.clone())
    });

    let ids = unique_search_ids(&page_groups);
    let batches: Vec<&[String]> = ids.chunks(ORG_DETAIL_BATCH_SIZE).collect();
    let mut detail_pages: Vec<Result<serde_json::Value>> = Vec::with_capacity(batches.len());
    for wave in batches.chunks(ORG_DETAIL_PARALLELISM) {
        let results = std::thread::scope(|scope| {
            let handles = wave
                .iter()
                .map(|batch| {
                    scope.spawn(move || {
                        let output = run_graphql_query(&org_pr_details_query(batch))
                            .context("Failed to fetch PR details")?;
                        if !output.success() {
                            anyhow::bail!("{}", format_graphql_failure(&output));
                        }
                        output.into_text_json("Failed to parse PR details response")
                    })
                })
                .collect::<Vec<_>>();
            handles
                .into_iter()
                .map(|handle| {
                    handle
                        .join()
                        .map_err(|_| anyhow::anyhow!("PR details worker panicked"))?
                })
                .collect::<Vec<_>>()
        });
        detail_pages.extend(results);
    }

    let mut prs = Vec::with_capacity(ids.len());
    for page in detail_pages {
        let json = page?;
        rate_limit = merge_rate_limit(rate_limit, parse_rate_limit(&json));
        for node in json["data"]["nodes"].as_array().into_iter().flatten() {
            if node["number"].as_u64().is_none() {
                continue;
            }
            let (node_owner, node_repo, default_branch) = node_repository(node, owner, "", "");
            let pr = parse_pr_node(
                node,
                &node_owner,
                &node_repo,
                &username,
                team_slugs,
                &default_branch,
            )
            .context("Failed to parse a PR list node")?;
            prs.push(pr);
        }
    }
    prs.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));

    Ok(PrListFetch {
        prs,
        rate_limit,
        fetched_at,
        scope,
    })
}

/// Owner, repository and default branch of a searched PR node. Org-wide searches
/// select them per node; single-repository searches fall back to the list's repo.
fn node_repository(
    node: &serde_json::Value,
    owner: &str,
    repo: &str,
    default_branch_name: &str,
) -> (String, String, String) {
    let repository = &node["repository"];
    let node_owner = repository["owner"]["login"].as_str().unwrap_or(owner);
    let node_repo = repository["name"].as_str().unwrap_or(repo);
    let node_default_branch = repository["defaultBranchRef"]["name"]
        .as_str()
        .unwrap_or(default_branch_name);
    (
        node_owner.to_string(),
        node_repo.to_string(),
        node_default_branch.to_string(),
    )
}

fn should_fetch_user_teams(owner_type: Option<&str>) -> bool {
    owner_type != Some("User")
}

fn fetch_involved_qualifier_pages<F>(
    qualifiers: &[&str],
    fetch_page: &F,
) -> Result<Vec<Vec<PrListPage>>>
where
    F: Fn(&str, Option<&str>) -> Result<PrListPage> + Sync,
{
    std::thread::scope(|scope| {
        let handles = qualifiers
            .iter()
            .map(|qualifier| {
                scope.spawn(move || {
                    let mut pages = Vec::new();
                    let mut result_count = 0;
                    let mut cursor: Option<String> = None;
                    let mut seen_cursors = std::collections::HashSet::new();
                    loop {
                        let page = fetch_page(qualifier, cursor.as_deref())?;
                        let next_cursor = page.next_cursor.clone();
                        result_count += page.nodes.len();
                        pages.push(page);
                        if result_count >= 1_000 {
                            break;
                        }
                        let Some(next_cursor) = next_cursor else {
                            break;
                        };
                        if !seen_cursors.insert(next_cursor.clone()) {
                            anyhow::bail!("Repeated PR list cursor: {next_cursor}");
                        }
                        cursor = Some(next_cursor);
                    }
                    Ok(pages)
                })
            })
            .collect::<Vec<_>>();
        handles
            .into_iter()
            .map(|handle| {
                handle
                    .join()
                    .map_err(|_| anyhow::anyhow!("PR list fetch worker panicked"))?
            })
            .collect()
    })
}

fn unix_timestamp_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

#[derive(Debug)]
struct PrListPage {
    nodes: Vec<serde_json::Value>,
    default_branch_name: String,
    next_cursor: Option<String>,
    rate_limit: Option<RateLimit>,
    viewer_login: String,
    owner_type: Option<String>,
}

fn parse_pr_list_page(json: &serde_json::Value) -> Result<PrListPage> {
    if json["errors"]
        .as_array()
        .is_some_and(|errors| !errors.is_empty())
    {
        anyhow::bail!("GraphQL errors in PR list response: {}", json["errors"]);
    }

    let repository = json["data"]["repository"]
        .as_object()
        .context("Missing repository in PR list response")?;
    let pull_requests = repository
        .get("pullRequests")
        .and_then(serde_json::Value::as_object)
        .context("Missing pullRequests in PR list response")?;
    let nodes = pull_requests
        .get("nodes")
        .and_then(serde_json::Value::as_array)
        .context("Missing PR list nodes")?
        .clone();
    let page_info = pull_requests
        .get("pageInfo")
        .and_then(serde_json::Value::as_object)
        .context("Missing PR list pageInfo")?;
    let has_next_page = page_info
        .get("hasNextPage")
        .and_then(serde_json::Value::as_bool)
        .context("Missing PR list hasNextPage")?;
    let next_cursor = if has_next_page {
        Some(
            page_info
                .get("endCursor")
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned)
                .context("Missing PR list cursor")?,
        )
    } else {
        None
    };
    let default_branch_name = repository
        .get("defaultBranchRef")
        .and_then(|value| value.get("name"))
        .and_then(serde_json::Value::as_str)
        .unwrap_or("")
        .to_owned();
    let rate_limit = json["data"]["rateLimit"]
        .as_object()
        .context("Missing PR list rate-limit data")?;
    let rate_limit = Some(RateLimit {
        cost: rate_limit
            .get("cost")
            .and_then(serde_json::Value::as_u64)
            .context("Missing PR list rate-limit cost")?,
        remaining: rate_limit
            .get("remaining")
            .and_then(serde_json::Value::as_u64)
            .context("Missing PR list rate-limit remaining")?,
        reset_at: rate_limit
            .get("resetAt")
            .and_then(serde_json::Value::as_str)
            .context("Missing PR list rate-limit resetAt")?
            .to_owned(),
    });

    Ok(PrListPage {
        nodes,
        default_branch_name,
        next_cursor,
        rate_limit,
        viewer_login: String::new(),
        owner_type: None,
    })
}

fn parse_involved_pr_list_page(json: &serde_json::Value) -> Result<PrListPage> {
    if json["errors"]
        .as_array()
        .is_some_and(|errors| !errors.is_empty())
    {
        anyhow::bail!("GraphQL errors in PR list response: {}", json["errors"]);
    }

    let search = json["data"]["search"]
        .as_object()
        .context("Missing search in involved PR list response")?;
    let nodes = search
        .get("nodes")
        .and_then(serde_json::Value::as_array)
        .context("Missing involved PR list nodes")?
        .iter()
        .filter(|node| {
            node.get("number")
                .and_then(serde_json::Value::as_u64)
                .is_some()
        })
        .cloned()
        .collect();
    let page_info = search
        .get("pageInfo")
        .and_then(serde_json::Value::as_object)
        .context("Missing involved PR list pageInfo")?;
    let has_next_page = page_info
        .get("hasNextPage")
        .and_then(serde_json::Value::as_bool)
        .context("Missing involved PR list hasNextPage")?;
    let next_cursor = if has_next_page {
        Some(
            page_info
                .get("endCursor")
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned)
                .context("Missing involved PR list cursor")?,
        )
    } else {
        None
    };
    let default_branch_name = json["data"]["repository"]
        .get("defaultBranchRef")
        .and_then(|value| value.get("name"))
        .and_then(serde_json::Value::as_str)
        .unwrap_or("")
        .to_owned();
    let rate_limit = json["data"]["rateLimit"]
        .as_object()
        .context("Missing involved PR list rate-limit data")?;
    let rate_limit = Some(RateLimit {
        cost: rate_limit
            .get("cost")
            .and_then(serde_json::Value::as_u64)
            .context("Missing involved PR list rate-limit cost")?,
        remaining: rate_limit
            .get("remaining")
            .and_then(serde_json::Value::as_u64)
            .context("Missing involved PR list rate-limit remaining")?,
        reset_at: rate_limit
            .get("resetAt")
            .and_then(serde_json::Value::as_str)
            .context("Missing involved PR list rate-limit resetAt")?
            .to_owned(),
    });
    let viewer_login = json["data"]["viewer"]["login"]
        .as_str()
        .context("Missing viewer login in involved PR list response")?
        .to_owned();
    let owner_type = json["data"]["repository"]["owner"]["__typename"]
        .as_str()
        .or_else(|| json["data"]["repositoryOwner"]["__typename"].as_str())
        .map(str::to_owned);

    Ok(PrListPage {
        nodes,
        default_branch_name,
        next_cursor,
        rate_limit,
        viewer_login,
        owner_type,
    })
}

#[tracing::instrument(skip_all)]
pub fn fetch_unresolved_review_thread_counts(keys: &[(String, String, u64)]) -> Vec<Result<u64>> {
    fetch_unresolved_review_thread_counts_with(keys, |query| {
        run_graphql_query_accepting(|| run_graphql_query_once(query), GraphqlResponse::has_data)?
            .into_text_json("Failed to parse review thread count response")
    })
}

/// The first page of every PR shares one query (one GraphQL point); only PRs
/// with more than 100 threads page on their own.
fn fetch_unresolved_review_thread_counts_with(
    keys: &[(String, String, u64)],
    mut fetch: impl FnMut(&str) -> Result<serde_json::Value>,
) -> Vec<Result<u64>> {
    if keys.is_empty() {
        return Vec::new();
    }
    let aliases: Vec<String> = keys
        .iter()
        .enumerate()
        .map(|(index, (owner, repo, number))| {
            format!(
                r#"p{index}: repository(owner: "{owner}", name: "{repo}") {{
                    pullRequest(number: {number}) {{ {UNRESOLVED_THREAD_FIELDS} }}
                }}"#,
                owner = super::checks::graphql_string(owner),
                repo = super::checks::graphql_string(repo),
                UNRESOLVED_THREAD_FIELDS = unresolved_thread_fields(""),
            )
        })
        .collect();
    let json = match fetch(&format!("query {{\n{}\n}}", aliases.join("\n"))) {
        Ok(json) => json,
        Err(error) => {
            let message = format!("{error:#}");
            return keys
                .iter()
                .map(|_| Err(anyhow::anyhow!("{message}")))
                .collect();
        }
    };
    keys.iter()
        .enumerate()
        .map(|(index, (owner, repo, number))| {
            let threads = &json["data"][format!("p{index}")]["pullRequest"]["reviewThreads"];
            let (mut count, mut cursor) = parse_unresolved_review_thread_page(threads)?;
            while let Some(after) = cursor {
                let after_clause =
                    format!(r#", after: "{}""#, super::checks::graphql_string(&after));
                let query = format!(
                    r#"query {{
                        repository(owner: "{owner}", name: "{repo}") {{
                            pullRequest(number: {number}) {{ {fields} }}
                        }}
                    }}"#,
                    owner = super::checks::graphql_string(owner),
                    repo = super::checks::graphql_string(repo),
                    fields = unresolved_thread_fields(&after_clause),
                );
                let json = fetch(&query)?;
                let (page_count, next) = parse_unresolved_review_thread_page(
                    &json["data"]["repository"]["pullRequest"]["reviewThreads"],
                )?;
                count += page_count;
                cursor = next;
            }
            Ok(count)
        })
        .collect()
}

fn unresolved_thread_fields(after_clause: &str) -> String {
    format!(
        r#"reviewThreads(first: 100{after_clause}) {{
            nodes {{ isResolved }}
            pageInfo {{ hasNextPage endCursor }}
        }}"#
    )
}

fn parse_unresolved_review_thread_page(
    threads: &serde_json::Value,
) -> Result<(u64, Option<String>)> {
    let nodes = threads["nodes"]
        .as_array()
        .context("Missing review thread nodes")?;
    let unresolved_count = nodes
        .iter()
        .filter(|thread| !thread["isResolved"].as_bool().unwrap_or(false))
        .count() as u64;
    let has_next_page = threads["pageInfo"]["hasNextPage"]
        .as_bool()
        .context("Missing review thread pagination")?;
    let next_cursor = if has_next_page {
        Some(
            threads["pageInfo"]["endCursor"]
                .as_str()
                .map(str::to_owned)
                .context("Missing review thread cursor")?,
        )
    } else {
        None
    };

    Ok((unresolved_count, next_cursor))
}

#[cfg(test)]
thread_local! { static GRAPHQL_BODY_PARSE_COUNT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }
fn parse_graphql_response_body(body: &[u8]) -> serde_json::Result<serde_json::Value> {
    #[cfg(test)]
    GRAPHQL_BODY_PARSE_COUNT.with(|count| count.set(count.get() + 1));
    super::http::parse_json(body)
}
#[derive(Debug)]
struct GraphqlResponse {
    status: reqwest::StatusCode,
    body: Vec<u8>,
    parsed_body: serde_json::Result<serde_json::Value>,
}
impl GraphqlResponse {
    fn new(status: reqwest::StatusCode, body: Vec<u8>) -> Self {
        let parsed_body = parse_graphql_response_body(&body);
        Self {
            status,
            body,
            parsed_body,
        }
    }
    fn success(&self) -> bool {
        self.status.is_success()
            && self.parsed_body.as_ref().is_ok_and(|json| {
                json["errors"]
                    .as_array()
                    .is_none_or(|errors| errors.is_empty())
            })
    }
    /// Aliased batch queries answer the aliases that resolved and list the
    /// rest under `errors`.
    fn has_data(&self) -> bool {
        self.status.is_success()
            && self
                .parsed_body
                .as_ref()
                .is_ok_and(|json| json["data"].is_object())
    }
    fn into_json(self) -> Result<serde_json::Value> {
        Ok(self.parsed_body?)
    }
    fn into_text_json(self, context: &'static str) -> Result<serde_json::Value> {
        if self.parsed_body.is_err() {
            String::from_utf8(self.body)?;
        }
        self.parsed_body.context(context)
    }
}

#[cfg(test)]
fn graphql_request(
    client: &reqwest::blocking::Client,
    endpoint: &str,
    token: &str,
    query: &str,
) -> reqwest::blocking::RequestBuilder {
    client
        .post(endpoint)
        .bearer_auth(token)
        .header(reqwest::header::USER_AGENT, "rui")
        .header(reqwest::header::ACCEPT, "application/vnd.github+json")
        .json(&serde_json::json!({ "query": query }))
}

fn should_retry_graphql_status(status: reqwest::StatusCode) -> bool {
    matches!(status.as_u16(), 500 | 502 | 503 | 504)
}

fn should_retry_graphql_response(output: &GraphqlResponse) -> bool {
    should_retry_graphql_status(output.status)
        || (output.status.is_success()
            && output
                .parsed_body
                .as_ref()
                .is_err_and(|error| error.is_eof()))
}

fn run_graphql_query_once(query: &str) -> Result<GraphqlResponse> {
    let response = super::http::request_raw_query(&serde_json::json!({"query": query}))?;
    let status = response.status();
    let length = response.content_length();
    let body = super::http::read_capped(response, length, super::http::MAX_API_BODY_BYTES)?;
    Ok(GraphqlResponse::new(status, body))
}

#[cfg(test)]
fn send_graphql_request(
    client: &reqwest::blocking::Client,
    endpoint: &str,
    token: &str,
    query: &str,
) -> Result<GraphqlResponse> {
    let response = graphql_request(client, endpoint, token, query)
        .send()
        .context("Failed to send GitHub GraphQL request")?;
    let status = response.status();
    let body = response
        .bytes()
        .context("Failed to read GitHub GraphQL response")?
        .to_vec();
    Ok(GraphqlResponse::new(status, body))
}

fn run_graphql_query(query: &str) -> Result<GraphqlResponse> {
    run_graphql_query_with(|| run_graphql_query_once(query))
}

fn run_graphql_query_with(
    fetch: impl FnMut() -> Result<GraphqlResponse>,
) -> Result<GraphqlResponse> {
    run_graphql_query_accepting(fetch, GraphqlResponse::success)
}

fn run_graphql_query_accepting(
    mut fetch: impl FnMut() -> Result<GraphqlResponse>,
    accept: impl Fn(&GraphqlResponse) -> bool,
) -> Result<GraphqlResponse> {
    const MAX_ATTEMPTS: u32 = 4;
    const BASE_DELAY: Duration = Duration::from_millis(300);

    for attempt in 0..MAX_ATTEMPTS {
        let output = fetch()?;
        if accept(&output) {
            return Ok(output);
        }
        let last_attempt = attempt + 1 == MAX_ATTEMPTS;
        if !last_attempt && should_retry_graphql_response(&output) {
            std::thread::sleep(BASE_DELAY * 2u32.pow(attempt));
            continue;
        }
        anyhow::bail!("{}", format_graphql_failure(&output));
    }
    unreachable!()
}

fn should_retry_pr_list_page(output: &GraphqlResponse) -> bool {
    if should_retry_graphql_response(output) {
        return true;
    }
    let Ok(json) = &output.parsed_body else {
        return false;
    };
    json["errors"].as_array().is_some_and(|errors| {
        errors.iter().any(|error| {
            error["message"].as_str().is_some_and(|message| {
                message.contains("Resource limits for this query exceeded")
                    || message.contains("We couldn't respond to your request in time")
            })
        })
    })
}

fn format_graphql_failure(output: &GraphqlResponse) -> String {
    let body = if output.body.iter().all(u8::is_ascii_whitespace) {
        "Empty response body".to_string()
    } else if output.status.is_success()
        && let Err(error) = &output.parsed_body
    {
        format!("Invalid JSON response: {error}")
    } else {
        compact_graphql_body(
            &String::from_utf8_lossy(&output.body),
            output.parsed_body.as_ref().ok(),
        )
    };
    format!(
        "GitHub GraphQL request failed\nHTTP {}\n{body}",
        output.status
    )
}

fn compact_graphql_errors(output: &str) -> String {
    let mut seen = std::collections::HashSet::new();
    output
        .trim()
        .lines()
        .filter(|line| seen.insert(line.strip_prefix("gh: ").unwrap_or(line).to_string()))
        .collect::<Vec<_>>()
        .join("\n")
}

fn compact_graphql_body(output: &str, json: Option<&serde_json::Value>) -> String {
    let output = output.trim();
    let Some(json) = json else {
        return output.to_string();
    };
    let Some(errors) = json.get("errors").and_then(serde_json::Value::as_array) else {
        return output.to_string();
    };
    let messages = errors
        .iter()
        .filter_map(|error| error.get("message").and_then(serde_json::Value::as_str))
        .collect::<Vec<_>>()
        .join("\n");
    compact_graphql_errors(&messages)
}

fn parse_pr_node(
    node: &serde_json::Value,
    owner: &str,
    repo: &str,
    username: &str,
    team_slugs: &std::collections::HashSet<String>,
    default_branch_name: &str,
) -> Option<PullRequest> {
    let number = node["number"].as_u64()?;
    let title = node["title"].as_str().unwrap_or("").to_string();
    let body_text = node["body"].as_str().unwrap_or("").to_string();
    let author = node["author"]["login"].as_str().unwrap_or("").to_string();
    let created_at = node["createdAt"].as_str().unwrap_or("").to_string();
    let updated_at = node["updatedAt"].as_str().unwrap_or("").to_string();
    let draft = node["isDraft"].as_bool().unwrap_or(false);
    let state = match node["state"].as_str() {
        Some("OPEN") | None => crate::types::PrState::Open,
        Some("CLOSED") => crate::types::PrState::Closed,
        Some("MERGED") => crate::types::PrState::Merged,
        Some(_) => return None,
    };
    let head_ref_name = node["headRefName"].as_str().unwrap_or("").to_string();
    let head_oid = node["headRefOid"].as_str().unwrap_or("").to_string();
    let base_ref_name = node["baseRefName"].as_str().unwrap_or("").to_string();
    let stacked_base_ref_name = if !base_ref_name.is_empty()
        && !default_branch_name.is_empty()
        && base_ref_name != default_branch_name
    {
        base_ref_name.clone()
    } else {
        String::new()
    };
    let stack_number = node["stack"]["number"].as_u64();
    let stack_size = node["stack"]["size"].as_u64();
    let stack_position = node["stackEntry"]["position"].as_u64();
    let additions = node["additions"].as_u64().unwrap_or(0);
    let deletions = node["deletions"].as_u64().unwrap_or(0);
    let changed_files = node["changedFiles"].as_u64().unwrap_or(0);
    let review_decision = node["reviewDecision"].as_str().map(|s| s.to_string());
    let merge_state_status = node["mergeStateStatus"].as_str().map(|s| s.to_string());
    let comment_count = node["comments"]["totalCount"].as_u64().unwrap_or(0);
    let commit_count = node["commits"]["totalCount"].as_u64().unwrap_or(0);
    let review_thread_count = node["reviewThreads"]["totalCount"].as_u64().unwrap_or(0);
    let unresolved_review_thread_count = node["reviewThreads"]["nodes"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .filter(|thread| !thread["isResolved"].as_bool().unwrap_or(false))
                .count() as u64
        })
        .unwrap_or(0);
    let merge_queue_position = node["mergeQueueEntry"]["position"].as_u64();
    let merge_queue_state = node["mergeQueueEntry"]["state"]
        .as_str()
        .map(|s| s.to_string());
    let auto_merge_enabled =
        !node["autoMergeRequest"].is_null() || !node["stackAutoMergeRequest"].is_null();
    let (required_approving_review_count, requires_code_owner_reviews) =
        parse_review_requirements(&node["baseRef"]);

    let labels: Vec<PrLabel> = node["labels"]["nodes"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .filter_map(|l| {
                    Some(PrLabel {
                        name: l["name"].as_str()?.to_string(),
                        color: parse_hex_color(l["color"].as_str().unwrap_or("")),
                    })
                })
                .collect()
        })
        .unwrap_or_default();

    let mut reviewers: Vec<ReviewerInfo> = node["latestReviews"]["nodes"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .filter_map(|review| {
                    let author = &review["author"];
                    let login = author["login"].as_str()?.to_string();
                    let state = match review["state"].as_str().unwrap_or("") {
                        "APPROVED" => ReviewerState::Approved,
                        "CHANGES_REQUESTED" => ReviewerState::ChangesRequested,
                        "COMMENTED" => ReviewerState::Commented,
                        "DISMISSED" => ReviewerState::Dismissed,
                        _ => ReviewerState::Pending,
                    };
                    Some(ReviewerInfo {
                        is_bot: super::is_bot_reviewer(author, &login),
                        is_team: false,
                        login,
                        state,
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    if let Some(requests) = node["reviewRequests"]["nodes"].as_array() {
        for request in requests {
            let reviewer = &request["requestedReviewer"];
            let login = reviewer["login"]
                .as_str()
                .or_else(|| reviewer["slug"].as_str());
            if let Some(login) = login
                && !reviewers.iter().any(|reviewer| {
                    reviewer.login == login && reviewer.state == ReviewerState::Pending
                })
            {
                reviewers.push(ReviewerInfo {
                    login: login.to_string(),
                    state: ReviewerState::Pending,
                    is_bot: super::is_bot_reviewer(reviewer, login),
                    is_team: super::is_team_reviewer(reviewer),
                });
            }
        }
    }

    let assignees: Vec<String> = node["assignees"]["nodes"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .filter_map(|a| a["login"].as_str().map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_default();

    let is_requested = node["reviewRequests"]["nodes"]
        .as_array()
        .is_some_and(|arr| is_review_requested(arr, username, team_slugs));

    let directly_requested = node["reviewRequests"]["nodes"]
        .as_array()
        .is_some_and(|arr| {
            arr.iter()
                .any(|request| request["requestedReviewer"]["login"].as_str() == Some(username))
        });

    let is_reviewed = node["latestReviews"]["nodes"]
        .as_array()
        .is_some_and(|arr| {
            arr.iter().any(|r| {
                r["author"]["login"].as_str() == Some(username)
                    && r["state"].as_str() != Some("PENDING")
            })
        });

    let is_author = author == username;
    let is_assignee = assignees.iter().any(|a| a == username);

    let review_state = if is_author {
        ReviewState::Mine
    } else if is_requested {
        ReviewState::Requested
    } else if is_reviewed || is_assignee {
        ReviewState::Reviewed
    } else {
        ReviewState::Other
    };

    Some(PullRequest {
        owner: owner.to_string(),
        repo: repo.to_string(),
        number,
        title,
        body: body_text,
        author,
        is_author,
        is_assignee,
        state,
        created_at,
        updated_at,
        checks_state: parse_check_rollup_state(node),
        status_hydrated: false,
        details_hydrated: node["body"].is_string()
            && node["additions"].is_u64()
            && node["deletions"].is_u64()
            && node["changedFiles"].is_u64(),
        labels,
        review_state,
        draft,
        reviewers,
        check_runs: Vec::new(),
        head_ref_name,
        head_oid,
        base_ref_name,
        stacked_base_ref_name,
        stack_number,
        stack_size,
        stack_position,
        additions,
        deletions,
        changed_files,
        directly_requested,
        assignees,
        conflicting: node["mergeable"].as_str() == Some("CONFLICTING"),
        review_decision,
        merge_state_status,
        comment_count,
        commit_count,
        review_thread_count,
        unresolved_review_thread_count,
        unresolved_threads_hydrated: node["reviewThreads"].is_object(),
        merge_queue_position,
        merge_queue_state,
        auto_merge_enabled,
        required_approving_review_count,
        requires_code_owner_reviews,
        reactions: Default::default(),
    })
}

fn parse_check_rollup_state(node: &serde_json::Value) -> ChecksState {
    match node["commits"]["nodes"][0]["commit"]["statusCheckRollup"]["state"].as_str() {
        Some("SUCCESS") => ChecksState::Success,
        Some("FAILURE") | Some("ERROR") => ChecksState::Failure,
        Some("PENDING") | Some("EXPECTED") => ChecksState::Pending,
        _ => ChecksState::Unknown,
    }
}

/// Required approval count and code owner requirement of a base ref, taking
/// the stricter of branch protection and rulesets.
pub(super) fn parse_review_requirements(base_ref: &serde_json::Value) -> (u64, bool) {
    let branch_protection_rule = &base_ref["branchProtectionRule"];
    let mut required_approving_review_count = if branch_protection_rule["requiresApprovingReviews"]
        .as_bool()
        .unwrap_or(false)
    {
        branch_protection_rule["requiredApprovingReviewCount"]
            .as_u64()
            .unwrap_or(0)
    } else {
        0
    };
    let mut requires_code_owner_reviews = branch_protection_rule["requiresCodeOwnerReviews"]
        .as_bool()
        .unwrap_or(false);
    for rule in base_ref["rules"]["nodes"].as_array().into_iter().flatten() {
        let parameters = &rule["parameters"];
        required_approving_review_count = required_approving_review_count.max(
            parameters["requiredApprovingReviewCount"]
                .as_u64()
                .unwrap_or(0),
        );
        requires_code_owner_reviews |= parameters["requireCodeOwnerReview"]
            .as_bool()
            .unwrap_or(false);
    }
    (required_approving_review_count, requires_code_owner_reviews)
}

fn pr_list_node_fields() -> &'static str {
    r#"number
                            state
                            title
                            body
                            author { login }
                            createdAt
                            updatedAt
                            isDraft
                            mergeable
                            reviewDecision
                            mergeStateStatus
                            headRefName
                            headRefOid
                            baseRefName
                            baseRef {
                                branchProtectionRule {
                                    requiresApprovingReviews
                                    requiredApprovingReviewCount
                                    requiresCodeOwnerReviews
                                }
                                rules(first: 20) {
                                    nodes {
                                        parameters {
                                            ... on PullRequestParameters { requireCodeOwnerReview requiredApprovingReviewCount }
                                        }
                                    }
                                }
                            }
                            additions
                            deletions
                            changedFiles
                            comments { totalCount }
                            commits { totalCount }
                            mergeQueueEntry { position state }
                            autoMergeRequest { enabledAt }
                            stackAutoMergeRequest: autoMergeRequest(includeStack: true) { enabledAt }
                            stack { number size }
                            stackEntry { position }
                            labels(first: 20) { nodes { name color } }
                            assignees(first: 10) { nodes { login } }
                            reviewRequests(first: 100) {
                                nodes {
                                    requestedReviewer {
                                        __typename
                                        ... on User { login }
                                        ... on Team { slug }
                                        ... on Bot { login }
                                    }
                                }
                            }
                            latestReviews(first: 10) {
                                nodes { author { login __typename } state }
                            }"#
}

fn review_requests_query(owner: &str, repo: &str, after_clause: &str, page_size: usize) -> String {
    let fields = pr_list_node_fields();
    format!(
        r#"query {{
                rateLimit {{ cost remaining resetAt }}
                repository(owner: "{owner}", name: "{repo}") {{
                    pullRequests(states: OPEN, first: {page_size}, orderBy: {{field: UPDATED_AT, direction: DESC}}{after_clause}) {{
                        nodes {{
                            {fields}
                        }}
                        pageInfo {{ hasNextPage endCursor }}
                    }}
                    defaultBranchRef {{ name }}
                }}
            }}"#
    )
}

/// Qualifiers queried one-by-one. Do not OR these under `repo:` — GitHub Search
/// returns zero results for `repo:X (author:@me OR review-requested:@me …)`.
const INVOLVED_SEARCH_QUALIFIERS: &[&str] = &[
    "author:@me",
    "assignee:@me",
    "review-requested:@me",
    "reviewed-by:@me",
];

fn involved_prs_search_query(
    owner: &str,
    repo: &str,
    qualifier: &str,
    scope: PrListScope,
) -> String {
    let target = if is_org_wide(repo) {
        format!("org:{owner}")
    } else {
        format!("repo:{owner}/{repo}")
    };
    if scope == PrListScope::Mine {
        format!("is:pr {target} author:@me sort:updated-desc")
    } else {
        format!("is:pr is:open {target} {qualifier}")
            .trim_end()
            .to_string()
    }
}

fn involved_prs_query(
    owner: &str,
    repo: &str,
    qualifier: &str,
    after_clause: &str,
    scope: PrListScope,
    updated_since: Option<u64>,
) -> String {
    // GraphQL charges for `first` × nested connections, not rows returned:
    // these sizes keep each page at 1 point.
    let page_size = if scope == PrListScope::Mine { 50 } else { 20 };
    let base_fields = if scope == PrListScope::Mine {
        r#"number state title author { login }
            createdAt updatedAt isDraft
            headRefName headRefOid baseRefName
            labels(first: 20) { nodes { name color } }
            assignees(first: 10) { nodes { login } }
            stack { number size }
            stackEntry { position }
            autoMergeRequest { enabledAt }
            stackAutoMergeRequest: autoMergeRequest(includeStack: true) { enabledAt }"#
    } else {
        pr_list_node_fields()
    };
    let org_wide = is_org_wide(repo);
    let fields = if org_wide {
        format!(
            "{base_fields}\n repository {{ name owner {{ login }} defaultBranchRef {{ name }} }}"
        )
    } else {
        base_fields.to_string()
    };
    let repository_selection = if org_wide {
        format!(r#"repositoryOwner(login: "{owner}") {{ __typename }}"#)
    } else {
        format!(
            r#"repository(owner: "{owner}", name: "{repo}") {{
                    defaultBranchRef {{ name }}
                    owner {{ __typename }}
                }}"#
        )
    };
    let mut search_query = involved_prs_search_query(owner, repo, qualifier, scope);
    if scope == PrListScope::Mine
        && let Some(timestamp) = updated_since
            .and_then(|seconds| i64::try_from(seconds).ok())
            .and_then(|seconds| time::OffsetDateTime::from_unix_timestamp(seconds).ok())
            .and_then(|date| {
                date.format(&time::format_description::well_known::Rfc3339)
                    .ok()
            })
    {
        search_query.push_str(&format!(" updated:>={timestamp}"));
    }
    format!(
        r#"query {{
                rateLimit {{ cost remaining resetAt }}
                viewer {{ login }}
                search(type: ISSUE, query: "{search_query}", first: {page_size}{after_clause}) {{
                    nodes {{
                        ... on PullRequest {{
                            {fields}
                        }}
                    }}
                    pageInfo {{ hasNextPage endCursor }}
                }}
                {repository_selection}
            }}"#
    )
}

#[tracing::instrument(skip_all)]
pub fn fetch_closed_pr_numbers(owner: &str, repo: &str, numbers: &[u64]) -> Result<Vec<u64>> {
    fetch_closed_pr_numbers_with(owner, repo, numbers, 100, |query| {
        run_graphql_query_accepting(|| run_graphql_query_once(query), GraphqlResponse::has_data)?
            .into_text_json("Failed to parse PR state response")
    })
}

/// A missing or inaccessible PR counts as not closed.
fn fetch_closed_pr_numbers_with(
    owner: &str,
    repo: &str,
    numbers: &[u64],
    batch_size: usize,
    mut fetch: impl FnMut(&str) -> Result<serde_json::Value>,
) -> Result<Vec<u64>> {
    let mut closed = Vec::new();
    for batch in numbers.chunks(batch_size) {
        let aliases: Vec<String> = batch
            .iter()
            .enumerate()
            .map(|(index, number)| format!("p{index}: pullRequest(number: {number}) {{ state }}"))
            .collect();
        let json = fetch(&format!(
            r#"query {{ repository(owner: "{owner}", name: "{repo}") {{ {aliases} }} }}"#,
            owner = super::checks::graphql_string(owner),
            repo = super::checks::graphql_string(repo),
            aliases = aliases.join(" "),
        ))?;
        let repository = &json["data"]["repository"];
        closed.extend(batch.iter().enumerate().filter_map(|(index, &number)| {
            matches!(
                repository[format!("p{index}")]["state"].as_str(),
                Some("CLOSED" | "MERGED")
            )
            .then_some(number)
        }));
    }
    Ok(closed)
}

pub fn fetch_pr_merged(owner: &str, repo: &str, number: u64) -> Result<bool> {
    let endpoint = format!("repos/{owner}/{repo}/pulls/{number}");
    let bytes = super::http::request(reqwest::Method::GET, &endpoint, None)?;
    let pr: serde_json::Value = serde_json::from_slice(&bytes)?;
    pr["merged"].as_bool().context("Invalid PR merge status")
}

/// Fetch a single PR by number (any state: OPEN/CLOSED/MERGED).
#[tracing::instrument(skip_all)]
pub fn fetch_single_pr(owner: &str, repo: &str, number: u64) -> Result<PullRequest> {
    let username = get_username()?;
    let team_slugs = get_user_teams(owner);

    let query = format!(
        r#"query {{
            repository(owner: "{owner}", name: "{repo}") {{
                pullRequest(number: {number}) {{
                    number
                    state
                    title
                    body
                    author {{ login }}
                    createdAt
                    updatedAt
                    isDraft
                    reviewDecision
                    mergeStateStatus
                    headRefName
                    headRefOid
                    baseRefName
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
                    stack {{ number size }}
                    stackEntry {{ position }}
                    labels(first: 20) {{ nodes {{ name color }} }}
                    assignees(first: 10) {{ nodes {{ login }} }}
                    reviewRequests(first: 100) {{
                        nodes {{
                            requestedReviewer {{
                                __typename
                                ... on User {{ login }}
                                ... on Team {{ slug }}
                                ... on Bot {{ login }}
                            }}
                        }}
                    }}
                    latestReviews(first: 10) {{
                        nodes {{ author {{ login __typename }} state }}
                    }}
                }}
                defaultBranchRef {{ name }}
            }}
        }}"#
    );

    let output = super::http::graphql_query(&query).context("Failed to fetch single PR")?;

    let json = output;

    let node = &json["data"]["repository"]["pullRequest"];
    let default_branch_name = json["data"]["repository"]["defaultBranchRef"]["name"]
        .as_str()
        .unwrap_or("");
    if node.is_null() {
        anyhow::bail!("PR #{number} not found in {owner}/{repo}");
    }

    parse_pr_node(
        node,
        owner,
        repo,
        &username,
        team_slugs,
        default_branch_name,
    )
    .ok_or_else(|| anyhow::anyhow!("Failed to parse PR #{number}"))
}

/// Combined GraphQL query: viewed_state + thread_status + head/base metadata + body + reactions in one call.
#[derive(Default)]
pub(super) struct PrMetadata {
    pub node_id: String,
    pub viewed: HashMap<String, bool>,
    pub thread_status: HashMap<u64, (String, bool, bool)>,
    pub head_sha: String,
    pub base_sha: String,
    pub head_ref_name: String,
    pub base_ref_name: String,
    pub additions: u64,
    pub deletions: u64,
    pub changed_files: u64,
    pub body: String,
    pub reactions: HashMap<String, u64>,
}

#[tracing::instrument(skip_all)]
pub fn fetch_pr_metadata(owner: &str, repo: &str, number: u64) -> Result<PrMetadata> {
    let query = format!(
        r#"query {{
            repository(owner: "{owner}", name: "{repo}") {{
                pullRequest(number: {number}) {{
                    id
                    body
                    reactionGroups {{ content reactors {{ totalCount }} }}
                    headRefName
                    baseRefName
                    headRefOid
                    baseRefOid
                    additions
                    deletions
                    changedFiles
                    files(first: 100) {{
                        nodes {{ path viewerViewedState }}
                        pageInfo {{ hasNextPage endCursor }}
                    }}
                    reviewThreads(first: 100) {{
                        nodes {{
                            id
                            isResolved
                            isOutdated
                            comments(first: 1) {{
                                nodes {{ databaseId }}
                            }}
                        }}
                        pageInfo {{ hasNextPage endCursor }}
                    }}
                }}
            }}
        }}"#
    );

    let output = super::http::graphql_query(&query).context("Failed to fetch PR metadata")?;

    let json = output;

    let pr_data = &json["data"]["repository"]["pullRequest"];
    let pr_node_id = pr_data["id"].as_str().unwrap_or("").to_string();
    let pr_body = pr_data["body"].as_str().unwrap_or("").to_string();
    let pr_reactions = super::comments::parse_reaction_groups(pr_data);
    let head_ref_name = pr_data["headRefName"].as_str().unwrap_or("").to_string();
    let base_ref_name = pr_data["baseRefName"].as_str().unwrap_or("").to_string();
    let head_sha = pr_data["headRefOid"].as_str().unwrap_or("").to_string();
    let base_sha = pr_data["baseRefOid"].as_str().unwrap_or("").to_string();
    let additions = pr_data["additions"].as_u64().unwrap_or(0);
    let deletions = pr_data["deletions"].as_u64().unwrap_or(0);
    let changed_files = pr_data["changedFiles"].as_u64().unwrap_or(0);

    // Parse viewed state
    let mut viewed = HashMap::new();
    if let Some(nodes) = pr_data["files"]["nodes"].as_array() {
        for node in nodes {
            let path = node["path"].as_str().unwrap_or("");
            let state = node["viewerViewedState"].as_str().unwrap_or("UNVIEWED");
            viewed.insert(path.to_string(), state == "VIEWED");
        }
    }

    // Paginate files if needed
    let mut files_cursor = pr_data["files"]["pageInfo"]["endCursor"]
        .as_str()
        .map(|s| s.to_string());
    let mut files_has_next = pr_data["files"]["pageInfo"]["hasNextPage"]
        .as_bool()
        .unwrap_or(false);

    while files_has_next {
        let after = files_cursor.as_deref().unwrap_or("");
        let page_query = format!(
            r#"query {{
                repository(owner: "{owner}", name: "{repo}") {{
                    pullRequest(number: {number}) {{
                        files(first: 100, after: "{after}") {{
                            nodes {{ path viewerViewedState }}
                            pageInfo {{ hasNextPage endCursor }}
                        }}
                    }}
                }}
            }}"#
        );

        let output = super::http::graphql_query(&page_query)
            .context("Failed to fetch viewed state (pagination)")?;

        let page_json = output;
        let files = &page_json["data"]["repository"]["pullRequest"]["files"];

        if let Some(nodes) = files["nodes"].as_array() {
            for node in nodes {
                let path = node["path"].as_str().unwrap_or("");
                let state = node["viewerViewedState"].as_str().unwrap_or("UNVIEWED");
                viewed.insert(path.to_string(), state == "VIEWED");
            }
        }

        files_has_next = files["pageInfo"]["hasNextPage"].as_bool().unwrap_or(false);
        files_cursor = files["pageInfo"]["endCursor"]
            .as_str()
            .map(|s| s.to_string());
    }

    // Parse thread status
    let mut thread_status: HashMap<u64, (String, bool, bool)> = HashMap::new();
    if let Some(nodes) = pr_data["reviewThreads"]["nodes"].as_array() {
        for node in nodes {
            let thread_id = node["id"].as_str().unwrap_or("").to_string();
            let is_resolved = node["isResolved"].as_bool().unwrap_or(false);
            let is_outdated = node["isOutdated"].as_bool().unwrap_or(false);
            if let Some(comment_id) = node["comments"]["nodes"][0]["databaseId"].as_u64() {
                thread_status.insert(comment_id, (thread_id, is_resolved, is_outdated));
            }
        }
    }

    // Paginate review threads if needed
    let mut threads_cursor = pr_data["reviewThreads"]["pageInfo"]["endCursor"]
        .as_str()
        .map(|s| s.to_string());
    let mut threads_has_next = pr_data["reviewThreads"]["pageInfo"]["hasNextPage"]
        .as_bool()
        .unwrap_or(false);

    while threads_has_next {
        let after = threads_cursor.as_deref().unwrap_or("");
        let page_query = format!(
            r#"query {{
                repository(owner: "{owner}", name: "{repo}") {{
                    pullRequest(number: {number}) {{
                        reviewThreads(first: 100, after: "{after}") {{
                            nodes {{
                                id
                                isResolved
                                isOutdated
                                comments(first: 1) {{
                                    nodes {{ databaseId }}
                                }}
                            }}
                            pageInfo {{ hasNextPage endCursor }}
                        }}
                    }}
                }}
            }}"#
        );

        let Ok(output) = super::http::graphql_query(&page_query) else {
            break;
        };

        let page_json = output;

        let threads = &page_json["data"]["repository"]["pullRequest"]["reviewThreads"];
        if let Some(nodes) = threads["nodes"].as_array() {
            for node in nodes {
                let thread_id = node["id"].as_str().unwrap_or("").to_string();
                let is_resolved = node["isResolved"].as_bool().unwrap_or(false);
                let is_outdated = node["isOutdated"].as_bool().unwrap_or(false);
                if let Some(comment_id) = node["comments"]["nodes"][0]["databaseId"].as_u64() {
                    thread_status.insert(comment_id, (thread_id, is_resolved, is_outdated));
                }
            }
        }

        threads_has_next = threads["pageInfo"]["hasNextPage"]
            .as_bool()
            .unwrap_or(false);
        threads_cursor = threads["pageInfo"]["endCursor"]
            .as_str()
            .map(|s| s.to_string());
    }

    Ok(PrMetadata {
        node_id: pr_node_id,
        viewed,
        thread_status,
        head_sha,
        base_sha,
        head_ref_name,
        base_ref_name,
        additions,
        deletions,
        changed_files,
        body: pr_body,
        reactions: pr_reactions,
    })
}

static LINGUIST_PATTERNS_CACHE: OnceLock<Mutex<HashMap<String, GitAttributesPatterns>>> =
    OnceLock::new();

pub(crate) fn parse_linguist_patterns(content: &str) -> GitAttributesPatterns {
    let mut patterns = GitAttributesPatterns::default();
    for line in content.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut parts = line.split_whitespace();
        let Some(raw_pattern) = parts.next() else {
            continue;
        };
        let mut generated = None;
        let mut documentation = None;
        for attr in parts {
            if attr == "linguist-generated"
                || attr == "linguist-generated=true"
                || attr == "linguist-vendored"
                || attr == "linguist-vendored=true"
            {
                generated = Some(true);
            } else if attr == "linguist-generated=false"
                || attr == "-linguist-generated"
                || attr == "linguist-vendored=false"
                || attr == "-linguist-vendored"
            {
                generated = Some(false);
            } else if attr == "linguist-documentation" || attr == "linguist-documentation=true" {
                documentation = Some(true);
            } else if attr == "linguist-documentation=false" || attr == "-linguist-documentation" {
                documentation = Some(false);
            }
        }
        let pattern = raw_pattern.replace(r"\(", "(").replace(r"\)", ")");
        if let Some(value) = generated {
            patterns.generated.push((pattern.clone(), value));
        }
        if let Some(value) = documentation {
            patterns.documentation.push((pattern, value));
        }
    }
    patterns
}

#[allow(dead_code)]
pub(crate) fn parse_gitattributes_patterns(content: &str) -> Vec<(String, bool)> {
    parse_linguist_patterns(content).generated
}

#[tracing::instrument(skip_all)]
pub fn fetch_linguist_patterns(owner: &str, repo: &str) -> GitAttributesPatterns {
    let cache = LINGUIST_PATTERNS_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let repo_key = format!("{owner}/{repo}");
    if let Ok(guard) = cache.lock()
        && let Some(cached) = guard.get(&repo_key)
    {
        return cached.clone();
    }
    let endpoint = format!("repos/{owner}/{repo}/contents/.gitattributes");
    let Ok(response) = super::http::request_raw(reqwest::Method::GET, &endpoint, None, &[]) else {
        return GitAttributesPatterns::default();
    };
    if response.status() == reqwest::StatusCode::NOT_FOUND {
        let empty = GitAttributesPatterns::default();
        if let Ok(mut guard) = cache.lock() {
            guard.insert(repo_key, empty.clone());
        }
        return empty;
    }
    if !response.status().is_success() {
        return GitAttributesPatterns::default();
    }
    let Ok(output) = super::http::response_body(response) else {
        return GitAttributesPatterns::default();
    };
    let Ok(json) = serde_json::from_slice::<serde_json::Value>(&output) else {
        return GitAttributesPatterns::default();
    };
    let Some(encoded) = json["content"].as_str() else {
        return GitAttributesPatterns::default();
    };

    let clean: String = encoded.chars().filter(|c| !c.is_whitespace()).collect();
    use base64::Engine;
    let Ok(decoded) = base64::engine::general_purpose::STANDARD.decode(&clean) else {
        return GitAttributesPatterns::default();
    };
    let Ok(content) = String::from_utf8(decoded) else {
        return GitAttributesPatterns::default();
    };

    let patterns = parse_linguist_patterns(&content);
    if let Ok(mut guard) = cache.lock() {
        guard.insert(repo_key, patterns.clone());
    }
    patterns
}

#[allow(dead_code)]
pub fn fetch_generated_patterns(owner: &str, repo: &str) -> Vec<(String, bool)> {
    fetch_linguist_patterns(owner, repo).generated
}

/// Fetch file content from a GitHub blob URL and return the requested line range.
///
/// URL format: `https://github.com/{owner}/{repo}/blob/{ref}/{path}#L{start}(-L{end})`
#[tracing::instrument(skip_all)]
pub fn fetch_blob_content(blob_url: &str) -> Result<Vec<String>> {
    let info = crate::blob_url::parse_blob_url(blob_url)
        .ok_or_else(|| anyhow::anyhow!("invalid blob URL: {blob_url}"))?;

    let endpoint = format!(
        "repos/{}/{}/contents/{}?ref={}",
        info.owner, info.repo, info.path, info.git_ref
    );
    let output = super::http::request(reqwest::Method::GET, &endpoint, None)?;
    let json: serde_json::Value = serde_json::from_slice(&output)?;
    let encoded = json["content"]
        .as_str()
        .context("GitHub blob content missing")?;
    let clean: String = encoded.chars().filter(|c| !c.is_whitespace()).collect();
    use base64::Engine;
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(&clean)
        .context("Failed to decode base64 blob content")?;
    let content = String::from_utf8(decoded)?;
    Ok(select_lines(&content, info.start_line, info.end_line))
}

/// Lines `start_line..=end_line` (1-based) of `content`.
fn select_lines(content: &str, start_line: u64, end_line: Option<u64>) -> Vec<String> {
    let all_lines: Vec<&str> = content.lines().collect();
    let start = (start_line as usize).saturating_sub(1);
    let end = end_line.map_or(start + 1, |e| e as usize);
    let end = end.min(all_lines.len());

    all_lines
        .get(start..end)
        .unwrap_or_default()
        .iter()
        .map(|s| crate::terminal_text::strip_control_chars(s))
        .collect()
}

/// Result of downloading a remote media URL for the conversation panel.
pub enum RemoteMedia {
    Image(Vec<u8>),
    /// Content-Type was video/* — caller should show a placeholder only.
    Video,
}

fn github_auth_token() -> Option<String> {
    super::http::auth_token(false).ok()
}

/// Largest media body worth downloading and decoding. A decoded image is held
/// at full resolution in memory, so an oversized attachment costs far more
/// than the bytes on the wire.
const MAX_MEDIA_BYTES: u64 = 16 * 1024 * 1024;

/// Download an image (or detect video) from a URL, authenticating with `gh` when possible.
#[tracing::instrument(skip_all)]
pub fn fetch_remote_media(url: &str, repo_context: Option<(&str, &str)>) -> Result<RemoteMedia> {
    let resolved_url = resolve_github_relative_media_url(url, repo_context);
    let url = resolved_url.as_deref().unwrap_or(url);
    check_media_url(url)?;
    let client = media_client()?;

    let mut is_primary = true;
    fetch_media_with_fallback(
        url,
        repo_context,
        |target| {
            if !is_primary {
                check_media_url(target)?;
            }
            is_primary = false;
            fetch_media_url(client, target)
        },
        |attachment_url| {
            let repo_context = repo_context
                .ok_or_else(|| anyhow::anyhow!("repository context required for attachment"))?;
            let rendered = render_github_markdown(attachment_url, repo_context)?;
            extract_signed_attachment_url(&rendered, attachment_url)
                .ok_or_else(|| anyhow::anyhow!("GitHub did not return a signed attachment URL"))
        },
    )
}

fn fetch_media_with_fallback<F, R>(
    url: &str,
    repo_context: Option<(&str, &str)>,
    mut fetch: F,
    mut resolve_signed_attachment: R,
) -> Result<RemoteMedia>
where
    F: FnMut(&str) -> Result<RemoteMedia>,
    R: FnMut(&str) -> Result<String>,
{
    match fetch(url) {
        Ok(media) => Ok(media),
        Err(error) => {
            if !should_resolve_github_attachment(&error) {
                return Err(error);
            }
            if let Some(raw_url) = github_raw_file_url(url) {
                return fetch(&raw_url);
            }
            if github_attachment_asset_id(url).is_none() || repo_context.is_none() {
                return Err(error);
            }
            let signed_url = resolve_signed_attachment(url)?;

            // The signed URL is short lived. Resolve it inside this image
            // fetch, consume it immediately, and never include it in errors.
            fetch(&signed_url)
        }
    }
}

fn media_client() -> Result<&'static reqwest::blocking::Client> {
    static CLIENT: OnceLock<Result<reqwest::blocking::Client, String>> = OnceLock::new();
    CLIENT
        .get_or_init(|| {
            reqwest::blocking::Client::builder()
                // The budget covers the redirect chain and the whole body; a tight one
                // turns a slow moment on a multi-megabyte screenshot into a failure.
                .connect_timeout(Duration::from_secs(10))
                .timeout(Duration::from_secs(60))
                .dns_resolver(std::sync::Arc::new(PublicOnlyResolver))
                .redirect(reqwest::redirect::Policy::custom(|attempt| {
                    if attempt.previous().len() >= 10 {
                        attempt.error("too many redirects")
                    } else if let Err(error) = check_media_target(attempt.url()) {
                        attempt.error(error.to_string())
                    } else {
                        attempt.follow()
                    }
                }))
                .build()
                .map_err(|error| error.to_string())
        })
        .as_ref()
        .map_err(|error| anyhow::anyhow!("Failed to build HTTP client for media fetch: {error}"))
}

/// Whether a media fetch may connect to `ip`. Image URLs come from PR
/// comments, so loopback, LAN, link-local (cloud metadata) and other
/// non-global ranges are refused.
fn is_public_ip(ip: std::net::IpAddr) -> bool {
    use std::net::{IpAddr, Ipv4Addr};
    match ip {
        IpAddr::V4(v4) => {
            let [a, b, c, _] = v4.octets();
            !(a == 0
                || v4.is_private()
                || v4.is_loopback()
                || v4.is_link_local()
                || v4.is_documentation()
                || (a == 100 && (64..128).contains(&b))
                || (a == 192 && b == 0 && c == 0)
                || (a == 198 && (b & 0xfe) == 18)
                || a >= 224)
        }
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return is_public_ip(IpAddr::V4(v4));
            }
            let s = v6.segments();
            let embedded = |high: u16, low: u16| {
                is_public_ip(IpAddr::V4(Ipv4Addr::new(
                    (high >> 8) as u8,
                    high as u8,
                    (low >> 8) as u8,
                    low as u8,
                )))
            };
            match s {
                // NAT64 well-known prefix carries an IPv4 address in the low 32 bits.
                [0x64, 0xff9b, 0, 0, 0, 0, high, low] => embedded(high, low),
                // 6to4 carries one in bits 16..48.
                [0x2002, high, low, ..] => embedded(high, low),
                // Teredo and other IETF assignments, and documentation.
                [0x2001, second, ..] if second < 0x200 || second == 0xdb8 => false,
                // Only global unicast (2000::/3) is reachable on the internet.
                [first, ..] => first & 0xe000 == 0x2000,
            }
        }
    }
}

/// Media is fetched only over https and only from hosts whose addresses are
/// all public. `PublicOnlyResolver` checks again at connect time.
fn check_media_url(url: &str) -> Result<()> {
    let parsed = reqwest::Url::parse(url).map_err(|_| anyhow::anyhow!("invalid media URL"))?;
    check_media_target(&parsed)
}

fn check_media_target(url: &reqwest::Url) -> Result<()> {
    anyhow::ensure!(url.scheme() == "https", "media URL must use https");
    let host = url
        .host_str()
        .ok_or_else(|| anyhow::anyhow!("media URL has no host"))?;
    let literal = host.trim_start_matches('[').trim_end_matches(']');
    if let Ok(ip) = literal.parse::<std::net::IpAddr>() {
        anyhow::ensure!(is_public_ip(ip), "media host is not a public address");
        return Ok(());
    }
    // A configured proxy resolves the name itself and never consults
    // PublicOnlyResolver, so check the name here too.
    public_socket_addrs(host).map(|_| ())
}

fn public_socket_addrs(host: &str) -> Result<Vec<std::net::SocketAddr>> {
    use std::net::ToSocketAddrs;
    let addrs: Vec<_> = (host, 0).to_socket_addrs()?.collect();
    anyhow::ensure!(
        !addrs.is_empty() && addrs.iter().all(|addr| is_public_ip(addr.ip())),
        "media host does not resolve to a public address"
    );
    Ok(addrs)
}

/// Refuses host names that resolve to any non-public address, so a DNS name
/// pointing at the LAN cannot be used to reach it.
struct PublicOnlyResolver;

impl reqwest::dns::Resolve for PublicOnlyResolver {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        let host = name.as_str().to_string();
        Box::pin(async move {
            let addrs = tokio::task::spawn_blocking(move || public_socket_addrs(&host))
                .await
                .map_err(|error| Box::new(error) as Box<dyn std::error::Error + Send + Sync>)?
                .map_err(|error| {
                    Box::<dyn std::error::Error + Send + Sync>::from(error.to_string())
                })?;
            Ok(Box::new(addrs.into_iter()) as reqwest::dns::Addrs)
        })
    }
}

fn should_resolve_github_attachment(error: &anyhow::Error) -> bool {
    if error.chain().any(|cause| {
        cause
            .downcast_ref::<reqwest::Error>()
            .and_then(reqwest::Error::status)
            .is_some_and(should_resolve_github_attachment_status)
    }) {
        return true;
    }
    error.to_string() == "media URL returned HTML (likely auth/redirect failure)"
}

fn should_resolve_github_attachment_status(status: reqwest::StatusCode) -> bool {
    matches!(status.as_u16(), 400 | 401 | 403 | 404)
}

fn fetch_media_url(client: &reqwest::blocking::Client, url: &str) -> Result<RemoteMedia> {
    // Only GitHub gets the token. A presigned asset URL rejects the header
    // outright ("only one auth mechanism allowed"), and an image hosted
    // anywhere else has no business seeing it.
    let token = takes_github_token(url).then(github_auth_token).flatten();
    let mut attempt = 0;
    let response = loop {
        let mut request = client.get(url);
        if let Some(token) = &token {
            request = request.header(reqwest::header::AUTHORIZATION, format!("Bearer {token}"));
        }
        match request.send() {
            Ok(response) => break response,
            Err(error) if attempt < 2 && super::http::retryable_read_error(&error) => {
                attempt += 1;
                tracing::warn!(attempt, "retrying_media_read");
                std::thread::sleep(Duration::from_millis(150 * attempt));
            }
            Err(error) => return Err(anyhow::anyhow!(error.without_url())),
        }
    }
    .error_for_status()
    .map_err(|error| anyhow::anyhow!(error.without_url()))?;

    let content_type = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_ascii_lowercase();
    if content_type.starts_with("video/") {
        return Ok(RemoteMedia::Video);
    }
    if let Some(length) = response.content_length()
        && length > MAX_MEDIA_BYTES
    {
        anyhow::bail!("Media is too large to display ({length} bytes)");
    }

    use std::io::Read;
    let mut bytes = Vec::new();
    // The read error can carry the (possibly signed) URL, so keep only its kind.
    response
        .take(MAX_MEDIA_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| anyhow::anyhow!("Failed to read media body: {}", error.kind()))?;
    if bytes.len() as u64 > MAX_MEDIA_BYTES {
        anyhow::bail!("Media is too large to display (over {MAX_MEDIA_BYTES} bytes)");
    }
    if content_type.starts_with("text/html") {
        anyhow::bail!("media URL returned HTML (likely auth/redirect failure)");
    }

    Ok(RemoteMedia::Image(bytes))
}

fn render_github_markdown(url: &str, repo_context: (&str, &str)) -> Result<String> {
    let context = format!("{}/{}", repo_context.0, repo_context.1);
    let text = format!("![image]({url})");
    let body = serde_json::json!({"text": text, "mode": "gfm", "context": context});
    let bytes = super::http::request(reqwest::Method::POST, "markdown", Some(&body))?;
    String::from_utf8(bytes).context("GitHub Markdown API returned invalid UTF-8")
}

fn is_plain_github_segment(segment: &str) -> bool {
    let lower = segment.to_ascii_lowercase();
    if lower.contains(['?', '\\']) || lower.contains("%2f") || lower.contains("%5c") {
        return false;
    }
    let decoded_dots = lower.replace("%2e", ".");
    !matches!(decoded_dots.as_str(), "" | "." | "..")
}

/// Resolve GitHub repo-relative media paths (e.g. `/{owner}/{repo}/raw/...` or
/// `../blob/...?raw=true`) against the current PR page on `github.com`.
fn resolve_github_relative_media_url(
    url: &str,
    repo_context: Option<(&str, &str)>,
) -> Option<String> {
    let (owner, repo) = repo_context?;
    if !is_plain_github_segment(owner) || !is_plain_github_segment(repo) {
        return None;
    }
    let is_root_relative = url.starts_with('/') && !url.starts_with("//");
    let is_dot_relative = url.starts_with("../") || url.starts_with("./");
    if !is_root_relative && !is_dot_relative {
        return None;
    }
    let base = reqwest::Url::parse(&format!("https://github.com/{owner}/{repo}/pull/0")).ok()?;
    let joined = base.join(url).ok()?;
    if joined.scheme() != "https"
        || !joined
            .host_str()
            .is_some_and(|host| host.eq_ignore_ascii_case("github.com"))
        || joined.port().is_some()
        || !joined.username().is_empty()
        || joined.password().is_some()
    {
        return None;
    }
    Some(joined.into())
}

/// Rewrite a GitHub repository `blob`/`raw` URL or a tokenized
/// `raw.githubusercontent.com` URL into a direct `raw.githubusercontent.com`
/// URL that authenticates with the `gh` Bearer token.
fn github_raw_file_url(url: &str) -> Option<String> {
    let parsed = reqwest::Url::parse(url).ok()?;
    if parsed.scheme() != "https"
        || parsed.port().is_some()
        || !parsed.username().is_empty()
        || parsed.password().is_some()
    {
        return None;
    }
    let host = parsed.host_str()?;
    if host.eq_ignore_ascii_case("raw.githubusercontent.com") {
        let has_token = parsed
            .query_pairs()
            .any(|(name, _)| name.eq_ignore_ascii_case("token"));
        if !has_token {
            return None;
        }
        let mut stripped = parsed.clone();
        stripped.set_fragment(None);
        let kept: Vec<(String, String)> = parsed
            .query_pairs()
            .filter(|(name, _)| !name.eq_ignore_ascii_case("token"))
            .map(|(k, v)| (k.into_owned(), v.into_owned()))
            .collect();
        if kept.is_empty() {
            stripped.set_query(None);
        } else {
            stripped.query_pairs_mut().clear().extend_pairs(kept);
        }
        return Some(stripped.into());
    }
    if !host.eq_ignore_ascii_case("github.com") {
        return None;
    }
    let segments: Vec<&str> = parsed.path_segments()?.collect();
    let [owner, repo, kind, rest @ ..] = segments.as_slice() else {
        return None;
    };
    if !matches!(*kind, "blob" | "raw") || rest.len() < 2 {
        return None;
    }
    if !is_plain_github_segment(owner)
        || !is_plain_github_segment(repo)
        || rest.iter().any(|segment| segment.is_empty())
    {
        return None;
    }
    let mut raw = reqwest::Url::parse("https://raw.githubusercontent.com").ok()?;
    raw.set_path(&format!("/{owner}/{repo}/{}", rest.join("/")));
    Some(raw.into())
}

fn github_attachment_asset_id(url: &str) -> Option<String> {
    let parsed = reqwest::Url::parse(url).ok()?;
    if parsed.scheme() != "https" || parsed.host_str()? != "github.com" {
        return None;
    }
    let segments: Vec<&str> = parsed.path_segments()?.collect();
    match segments.as_slice() {
        ["user-attachments", "assets", asset_id] if !asset_id.is_empty() => {
            Some((*asset_id).to_string())
        }
        [owner, repo, "assets", user_id, asset_id]
            if is_plain_github_segment(owner)
                && is_plain_github_segment(repo)
                && !user_id.is_empty()
                && user_id.bytes().all(|byte| byte.is_ascii_digit())
                && !asset_id.is_empty() =>
        {
            Some((*asset_id).to_string())
        }
        _ => None,
    }
}

fn extract_signed_attachment_url(rendered: &str, canonical_url: &str) -> Option<String> {
    let asset_id = github_attachment_asset_id(canonical_url)?;
    let mut remaining = rendered;
    while let Some(image_start) = remaining.find("<img") {
        remaining = &remaining[image_start..];
        let tag_end = remaining.find('>')?;
        let tag = &remaining[..=tag_end];
        if let Some(src) = html_attribute(tag, "src")
            && is_signed_attachment_url(&src, &asset_id)
        {
            return Some(src);
        }
        remaining = &remaining[tag_end + 1..];
    }
    None
}

fn html_attribute(tag: &str, target: &str) -> Option<String> {
    let bytes = tag.as_bytes();
    let mut index = tag.find("<img")? + 4;
    while index < bytes.len() {
        while bytes.get(index).is_some_and(u8::is_ascii_whitespace)
            || bytes.get(index) == Some(&b'/')
        {
            index += 1;
        }
        if bytes.get(index).is_none_or(|byte| *byte == b'>') {
            return None;
        }

        let name_start = index;
        while bytes
            .get(index)
            .is_some_and(|byte| !byte.is_ascii_whitespace() && !matches!(*byte, b'=' | b'/' | b'>'))
        {
            index += 1;
        }
        if name_start == index {
            index += 1;
            continue;
        }
        let name = &tag[name_start..index];
        while bytes.get(index).is_some_and(u8::is_ascii_whitespace) {
            index += 1;
        }
        if bytes.get(index) != Some(&b'=') {
            continue;
        }
        index += 1;
        while bytes.get(index).is_some_and(u8::is_ascii_whitespace) {
            index += 1;
        }
        let (value_start, value_end) = match bytes.get(index).copied()? {
            quote @ (b'\'' | b'"') => {
                index += 1;
                let start = index;
                while bytes.get(index).is_some_and(|byte| *byte != quote) {
                    index += 1;
                }
                let end = index;
                index += usize::from(bytes.get(index) == Some(&quote));
                (start, end)
            }
            _ => {
                let start = index;
                while bytes
                    .get(index)
                    .is_some_and(|byte| !byte.is_ascii_whitespace() && *byte != b'>')
                {
                    index += 1;
                }
                (start, index)
            }
        };
        if name.eq_ignore_ascii_case(target) {
            return Some(
                tag[value_start..value_end]
                    .replace("&amp;", "&")
                    .replace("&quot;", "\"")
                    .replace("&#39;", "'")
                    .replace("&lt;", "<")
                    .replace("&gt;", ">"),
            );
        }
    }
    None
}

fn is_signed_attachment_url(url: &str, asset_id: &str) -> bool {
    let Ok(parsed) = reqwest::Url::parse(url) else {
        return false;
    };
    parsed.scheme() == "https"
        && parsed.host_str() == Some("private-user-images.githubusercontent.com")
        && parsed.path().contains(asset_id)
        && parsed.query_pairs().any(|(name, _)| name == "jwt")
}

/// Whether a media URL is a GitHub host that authenticates with the `gh` token.
///
/// A URL that already carries its own credential is excluded: presigned hosts
/// reject a request that also sends `Authorization` ("only one auth mechanism
/// allowed"), and the signature is what grants access anyway.
fn takes_github_token(url: &str) -> bool {
    let Ok(parsed) = reqwest::Url::parse(url) else {
        return false;
    };
    if parsed.scheme() != "https" {
        return false;
    }
    let Some(host) = parsed.host_str().map(str::to_ascii_lowercase) else {
        return false;
    };
    let github_host = host == "github.com"
        || host.ends_with(".github.com")
        || host.ends_with(".githubusercontent.com");
    if !github_host {
        return false;
    }
    !parsed.query_pairs().any(|(name, _)| {
        let name = name.to_ascii_lowercase();
        name == "jwt" || name == "token" || name.starts_with("x-amz-")
    })
}

fn pattern_matches(pattern: &str, path: &str) -> bool {
    crate::diff_analysis::path_pattern_matches(pattern, path)
}

pub fn is_generated_path(path: &str, patterns: &[String]) -> bool {
    path.to_ascii_lowercase().ends_with(".har") || patterns.iter().any(|p| pattern_matches(p, path))
}

/// Like `is_generated_path` but supports gitattributes-style override
/// where `linguist-generated=false` can negate a broader `=true` pattern.
/// Uses last-match-wins semantics matching gitattributes behavior.
pub fn is_generated_by_attrs(path: &str, patterns: &[(String, bool)]) -> bool {
    is_attr_enabled(path, patterns)
}

pub fn is_documentation_by_attrs(path: &str, patterns: &[(String, bool)]) -> bool {
    is_attr_enabled(path, patterns)
}

fn is_attr_enabled(path: &str, patterns: &[(String, bool)]) -> bool {
    let mut result = false;
    for (pattern, enabled) in patterns {
        if pattern_matches(pattern, path) {
            result = *enabled;
        }
    }
    result
}

#[tracing::instrument(skip_all)]
pub fn fetch_diff_files(owner: &str, repo: &str, number: u64) -> Result<Vec<DiffFile>> {
    let endpoint = format!("repos/{owner}/{repo}/pulls/{number}/files?per_page=100");
    let items = super::http::array_pages(&endpoint)?;
    Ok(parse_diff_files_values(items))
}

#[cfg_attr(not(test), allow(dead_code))]
fn parse_diff_files_response(body: &str) -> Result<Vec<DiffFile>> {
    let files: Vec<serde_json::Value> =
        serde_json::from_str(body).context("Failed to parse PR files response")?;
    Ok(parse_diff_files_values(files))
}

fn parse_diff_files_values(files: Vec<serde_json::Value>) -> Vec<DiffFile> {
    let mut diff_files = Vec::with_capacity(files.len());
    for file in files {
        let path = file["filename"].as_str().unwrap_or("unknown").to_string();
        let previous_path = file["previous_filename"].as_str().map(|s| s.to_string());
        let patch = file["patch"].as_str().unwrap_or("");
        let status = file["status"].as_str().unwrap_or("");

        let mut diff_file = if patch.is_empty() {
            DiffFile::from_status(&path, status)
        } else {
            let expected_add = file["additions"].as_u64().map(|v| v as usize);
            let expected_del = file["deletions"].as_u64().map(|v| v as usize);
            DiffFile::from_patch_with_expected(&path, patch, status, expected_add, expected_del)
        };

        if status == "renamed" {
            diff_file.previous_path = previous_path;
        }

        diff_files.push(diff_file);
    }

    diff_files
}

#[tracing::instrument(skip_all)]
pub fn fetch_raw_diff(owner: &str, repo: &str, number: u64) -> Result<HashMap<String, DiffFile>> {
    let raw = fetch_diff_patch(owner, repo, number)?;
    Ok(parse_raw_diff(&raw))
}

fn parse_raw_diff(raw: &str) -> HashMap<String, DiffFile> {
    let mut result = HashMap::new();

    // Split into per-file sections by "diff --git" boundaries
    let mut sections: Vec<&str> = Vec::new();
    let mut last = 0;
    for (i, _) in raw.match_indices("\ndiff --git ") {
        sections.push(&raw[last..i]);
        last = i + 1; // skip the leading newline
    }
    if last < raw.len() {
        sections.push(&raw[last..]);
    }

    for section in sections {
        if !section.starts_with("diff --git ") {
            continue;
        }

        // Extract path from "diff --git a/path b/path"
        let first_line = section.lines().next().unwrap_or("");
        let path = parse_diff_git_path(first_line);
        if path.is_empty() {
            continue;
        }

        // Extract the status from the diff header lines
        let status = if section.contains("\nnew file mode ") {
            "added"
        } else if section.contains("\ndeleted file mode ") {
            "removed"
        } else if section.contains("\nrename from ") {
            "renamed"
        } else {
            "modified"
        };

        // Extract the patch portion (from first @@ line onwards)
        let patch = if let Some(hunk_start) = section.find("\n@@") {
            &section[hunk_start + 1..]
        } else {
            continue;
        };

        let file = DiffFile::from_patch(&path, patch, status);
        result.insert(path, file);
    }

    result
}

fn parse_diff_git_path(line: &str) -> String {
    // "diff --git a/path/to/file b/path/to/file"
    let rest = match line.strip_prefix("diff --git ") {
        Some(r) => r,
        None => return String::new(),
    };
    // Find " b/" separator — handle paths that may contain spaces
    if let Some(pos) = rest.find(" b/") {
        rest[pos + 3..].to_string()
    } else {
        String::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn media_fetch_retries_connection_closed_before_response() {
        use std::io::{Read, Write};

        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            for attempt in 0..2 {
                let (mut stream, _) = listener.accept().unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                let mut request = [0; 1024];
                assert!(stream.read(&mut request).unwrap() > 0);
                if attempt == 1 {
                    write!(
                        stream,
                        "HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nContent-Length: 2\r\n\r\nok"
                    )
                    .unwrap();
                }
            }
        });

        let client = reqwest::blocking::Client::builder()
            .no_proxy()
            .build()
            .unwrap();
        let result = fetch_media_url(&client, &url);
        assert!(matches!(result, Ok(RemoteMedia::Image(bytes)) if bytes == b"ok"));
        server.join().unwrap();
    }

    #[test]
    fn only_public_addresses_are_media_hosts() {
        for ip in [
            "127.0.0.1",
            "10.1.2.3",
            "172.16.0.1",
            "192.168.1.1",
            "169.254.169.254",
            "100.64.0.1",
            "0.0.0.0",
            "255.255.255.255",
            "224.0.0.1",
            "::1",
            "::",
            "fd00::1",
            "fe80::1",
            "::ffff:127.0.0.1",
            "::ffff:10.0.0.1",
            "0.1.2.3",
            "198.18.0.1",
            "192.0.0.8",
            "240.0.0.1",
            "::7f00:1",
            "64:ff9b::7f00:1",
            "64:ff9b:1::1",
            "2002:7f00:1::1",
            "2001:0:4136:e378::1",
            "fec0::1",
            "2001:db8::1",
        ] {
            assert!(!is_public_ip(ip.parse().unwrap()), "{ip}");
        }
        for ip in [
            "140.82.112.3",
            "8.8.8.8",
            "2606:50c0:8000::154",
            "64:ff9b::8c52:7003",
            "2002:8c52:7003::1",
        ] {
            assert!(is_public_ip(ip.parse().unwrap()), "{ip}");
        }
    }

    #[test]
    fn media_urls_must_be_https_to_a_public_host() {
        for url in [
            "http://github.com/a.png",
            "https://127.0.0.1/a.png",
            "https://[::1]/a.png",
            "https://169.254.169.254/latest",
            "file:///etc/passwd",
            "not a url",
        ] {
            assert!(check_media_url(url).is_err(), "{url}");
        }
        // A proxy resolves the host itself, bypassing PublicOnlyResolver.
        assert!(check_media_url("https://localhost/a.png").is_err());
        assert!(check_media_url("https://github.com/user-attachments/assets/a").is_ok());
        assert!(check_media_url("https://140.82.112.3/a.png").is_ok());
    }

    #[test]
    fn media_host_names_resolving_to_private_addresses_are_refused() {
        assert!(public_socket_addrs("localhost").is_err());
    }

    #[test]
    fn remote_media_fetch_never_connects_to_a_private_host() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let port = listener.local_addr().unwrap().port();
        for url in [
            format!("http://127.0.0.1:{port}/a.png"),
            format!("https://127.0.0.1:{port}/a.png"),
            format!("https://localhost:{port}/a.png"),
        ] {
            assert!(fetch_remote_media(&url, None).is_err(), "{url}");
        }
        assert!(
            listener.accept().is_err(),
            "a request reached the local server"
        );
    }

    #[test]
    fn media_fetch_stops_reading_a_body_without_length_at_the_limit() {
        use std::io::{Read, Write};

        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = [0; 1024];
            assert!(stream.read(&mut request).unwrap() > 0);
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nConnection: close\r\n\r\n"
            )
            .unwrap();
            let chunk = vec![0u8; 1024 * 1024];
            let mut written = 0u64;
            while written < 4 * MAX_MEDIA_BYTES {
                if stream.write_all(&chunk).is_err() {
                    break;
                }
                written += chunk.len() as u64;
            }
            written
        });

        let client = reqwest::blocking::Client::builder()
            .no_proxy()
            .build()
            .unwrap();
        let error = fetch_media_url(&client, &url).err().unwrap();
        assert!(error.to_string().contains("too large"), "{error}");
        let written = server.join().unwrap();
        assert!(written < 4 * MAX_MEDIA_BYTES, "server sent the whole body");
    }

    #[test]
    fn graphql_response_lifecycle_parses_json_once() {
        GRAPHQL_BODY_PARSE_COUNT.with(|count| count.set(0));
        let output = GraphqlResponse::new(
            reqwest::StatusCode::OK,
            br#"{"data":{"viewer":{"login":"test"}}}"#.to_vec(),
        );
        assert!(output.success());
        assert!(output.success());
        assert!(!should_retry_pr_list_page(&output));
        let _ = format_graphql_failure(&output);
        let allocation = output.parsed_body.as_ref().unwrap()["data"]["viewer"]["login"]
            .as_str()
            .unwrap()
            .as_ptr();
        let json = output.into_json().unwrap();
        assert_eq!(json["data"]["viewer"]["login"], "test");
        assert_eq!(
            allocation,
            json["data"]["viewer"]["login"].as_str().unwrap().as_ptr()
        );
        assert_eq!(GRAPHQL_BODY_PARSE_COUNT.with(std::cell::Cell::get), 1);
    }

    #[test]
    fn graphql_response_preserves_failure_and_retry_classification() {
        let invalid = GraphqlResponse::new(reqwest::StatusCode::OK, b"invalid JSON".to_vec());
        assert!(!invalid.success());
        assert!(!should_retry_pr_list_page(&invalid));
        assert!(invalid.into_json().is_err());
        let unavailable = GraphqlResponse::new(
            reqwest::StatusCode::INTERNAL_SERVER_ERROR,
            b"  temporary error  ".to_vec(),
        );
        assert!(!unavailable.success());
        assert!(should_retry_pr_list_page(&unavailable));
        assert!(format_graphql_failure(&unavailable).ends_with("temporary error"));
        let partial = GraphqlResponse::new(reqwest::StatusCode::OK, br#"{"errors":[{"message":"Resource limits for this query exceeded."}],"data":{"private":"partial"}}"#.to_vec());
        assert!(!partial.success());
        assert!(should_retry_pr_list_page(&partial));
        let failure = format_graphql_failure(&partial);
        assert!(failure.contains("Resource limits"));
        assert!(!failure.contains("private"));
        let denied = GraphqlResponse::new(
            reqwest::StatusCode::FORBIDDEN,
            br#"{"errors":[{"message":"denied"}]}"#.to_vec(),
        );
        assert!(!denied.success());
        assert!(!should_retry_pr_list_page(&denied));
    }

    #[test]
    fn graphql_query_retries_incomplete_response() {
        for body in ["", " \r\n", r#"{"data":{"repository":"#] {
            let mut attempts = 0;
            let output = run_graphql_query_with(|| {
                attempts += 1;
                Ok(if attempts == 1 {
                    GraphqlResponse::new(reqwest::StatusCode::OK, body.as_bytes().to_vec())
                } else {
                    pr_list_page_output(0, 1, false)
                })
            })
            .unwrap();

            assert_eq!(attempts, 2, "{body:?}");
            let page = parse_pr_list_page(&output.into_json().unwrap()).unwrap();
            assert_eq!(page.nodes, vec![serde_json::json!({ "number": 1 })]);
        }
    }

    #[test]
    fn graphql_query_stops_retrying_empty_responses_with_a_clear_error() {
        let mut attempts = 0;
        let error = run_graphql_query_with(|| {
            attempts += 1;
            Ok(GraphqlResponse::new(reqwest::StatusCode::OK, Vec::new()))
        })
        .unwrap_err();

        assert_eq!(attempts, 4);
        let message = error.to_string();
        assert!(message.contains("HTTP 200 OK"), "{message}");
        assert!(message.contains("Empty response body"), "{message}");
    }

    #[test]
    fn partial_graphql_data_survives_an_error_in_another_alias() {
        let body = br#"{"data":{"p0":{"pullRequest":{}},"p1":{"pullRequest":null}},"errors":[{"message":"Could not resolve to a PullRequest","path":["p1","pullRequest"]}]}"#;
        let partial = GraphqlResponse::new(reqwest::StatusCode::OK, body.to_vec());
        let errors_only = GraphqlResponse::new(
            reqwest::StatusCode::OK,
            br#"{"errors":[{"message":"Invalid query"}]}"#.to_vec(),
        );

        assert!(!partial.success());
        assert!(partial.has_data());
        assert!(!errors_only.has_data());
        let output = run_graphql_query_accepting(
            || Ok(GraphqlResponse::new(reqwest::StatusCode::OK, body.to_vec())),
            GraphqlResponse::has_data,
        )
        .unwrap();
        assert!(output.into_json().unwrap()["data"]["p0"].is_object());
    }

    #[test]
    fn graphql_query_does_not_retry_auth_errors_or_invalid_json() {
        for (status, body) in [
            (401, ""),
            (403, ""),
            (429, ""),
            (200, "invalid JSON"),
            (200, r#"{"errors":[{"message":"Invalid query"}]}"#),
        ] {
            let mut attempts = 0;
            let result = run_graphql_query_with(|| {
                attempts += 1;
                Ok(GraphqlResponse::new(
                    reqwest::StatusCode::from_u16(status).unwrap(),
                    body.as_bytes().to_vec(),
                ))
            });
            assert!(result.is_err(), "{status}: {body:?}");
            assert_eq!(attempts, 1, "{status}: {body:?}");
        }
    }

    #[test]
    fn graphql_http_preserves_status_and_response_body() {
        use std::io::{Read, Write};
        for (status, body) in [
            ("200 OK", r#"{"data":{"viewer":{"login":"fixture"}}}"#),
            ("200 OK", r#"{"errors":[{"message":"Invalid query"}]}"#),
            ("502 Bad Gateway", "upstream timeout"),
        ] {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let endpoint = format!("http://{}/graphql", listener.local_addr().unwrap());
            let server = std::thread::spawn(move || {
                let (mut stream, _) = listener.accept().unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                let mut request = Vec::new();
                let mut buffer = [0; 1024];
                loop {
                    let size = stream.read(&mut buffer).unwrap();
                    assert!(size > 0);
                    request.extend_from_slice(&buffer[..size]);
                    if let Some(header_end) =
                        request.windows(4).position(|part| part == b"\r\n\r\n")
                    {
                        let headers =
                            String::from_utf8_lossy(&request[..header_end]).to_ascii_lowercase();
                        let length: usize = headers
                            .lines()
                            .find_map(|line| line.strip_prefix("content-length: "))
                            .unwrap()
                            .parse()
                            .unwrap();
                        if request.len() >= header_end + 4 + length {
                            assert!(headers.starts_with("post /graphql http/1.1"));
                            assert!(headers.contains("authorization: bearer fixture-token"));
                            let json: serde_json::Value =
                                serde_json::from_slice(&request[header_end + 4..]).unwrap();
                            assert_eq!(json["query"], "query { viewer { login } }");
                            break;
                        }
                    }
                }
                write!(
                    stream,
                    "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                )
                .unwrap();
            });
            let client = reqwest::blocking::Client::builder()
                .no_proxy()
                .timeout(Duration::from_secs(5))
                .build()
                .unwrap();
            let output = send_graphql_request(
                &client,
                &endpoint,
                "fixture-token",
                "query { viewer { login } }",
            )
            .unwrap();
            server.join().unwrap();
            assert_eq!(output.status.as_u16(), status[..3].parse::<u16>().unwrap());
            assert_eq!(output.body, body.as_bytes());
            assert_eq!(output.success(), body.contains("viewer"));
        }
    }

    #[test]
    #[ignore = "requires authenticated GitHub CLI and network access"]
    fn graphql_live_viewer_query() {
        let output = run_graphql_query("query { viewer { login } }").unwrap();
        let json: serde_json::Value = serde_json::from_slice(&output.body).unwrap();
        assert!(!json["data"]["viewer"]["login"].as_str().unwrap().is_empty());
    }

    #[test]
    fn graphql_request_posts_authenticated_json() {
        let client = reqwest::blocking::Client::new();
        let query = "query { viewer { login } }";
        let request = graphql_request(
            &client,
            "https://api.github.com/graphql",
            "fixture-token",
            query,
        )
        .build()
        .unwrap();
        assert_eq!(request.method(), reqwest::Method::POST);
        assert_eq!(
            request.headers()[reqwest::header::AUTHORIZATION],
            "Bearer fixture-token"
        );
        assert_eq!(request.headers()[reqwest::header::USER_AGENT], "rui");
        assert_eq!(
            request.headers()[reqwest::header::CONTENT_TYPE],
            "application/json"
        );
        let body: serde_json::Value =
            serde_json::from_slice(request.body().unwrap().as_bytes().unwrap()).unwrap();
        assert_eq!(body, serde_json::json!({"query": query}));
    }

    #[test]
    fn graphql_retry_uses_http_status() {
        for code in [500, 502, 503, 504] {
            assert!(should_retry_graphql_status(
                reqwest::StatusCode::from_u16(code).unwrap()
            ));
        }
        for code in [200, 400, 401, 403, 404, 429] {
            assert!(!should_retry_graphql_status(
                reqwest::StatusCode::from_u16(code).unwrap()
            ));
        }
    }

    #[test]
    fn merged_pr_details_query_omits_counts_and_ci() {
        let query = build_pr_details_query("owner", "repo", 42, crate::types::PrState::Merged);
        assert!(query.contains("body additions deletions changedFiles"));
        assert!(!query.contains("comments"));
        assert!(!query.contains("commits"));
        assert!(!query.contains("statusCheckRollup"));
    }

    #[test]
    fn open_pr_details_query_keeps_counts() {
        let query = build_pr_details_query("owner", "repo", 42, crate::types::PrState::Open);
        assert!(query.contains("comments { totalCount } commits { totalCount }"));
    }

    #[test]
    fn har_is_builtin_generated_even_with_custom_patterns() {
        assert!(is_generated_path(
            "fixtures/map.HAR",
            &["*.snap".to_string()]
        ));
        assert!(is_generated_path(
            "fixtures/view.snap",
            &["*.snap".to_string()]
        ));
        assert!(!is_generated_path("src/large.rs", &["*.snap".to_string()]));
    }

    #[test]
    fn truncated_added_file_stays_truncated_without_fetching_full_contents() {
        let body = serde_json::json!([{
            "filename": "fixtures/large.json",
            "status": "added",
            "additions": 400,
            "deletions": 0,
            "patch": "@@ -0,0 +1,400 @@\n+first line",
            "contents_url": "https://api.github.com/repos/example/repo/contents/large.json"
        }])
        .to_string();

        let files = parse_diff_files_response(&body).unwrap();

        assert_eq!(files.len(), 1);
        assert!(files[0].truncated);
        assert_eq!(files[0].hunks[0].lines.len(), 1);
    }

    #[test]
    fn only_github_hosts_receive_the_token() {
        assert!(takes_github_token(
            "https://github.com/user-attachments/assets/abc"
        ));
        // Already presigned: adding a Bearer is what makes these hosts 400.
        assert!(!takes_github_token(
            "https://private-user-images.githubusercontent.com/1/a.png?jwt=x"
        ));
        assert!(takes_github_token(
            "https://user-images.githubusercontent.com/1/a.png"
        ));
        // Presigned asset URLs reject a Bearer header outright.
        assert!(!takes_github_token(
            "https://github-production-user-asset-6210df.s3.amazonaws.com/a.png?X-Amz-Algorithm=x"
        ));
        assert!(!takes_github_token("https://example.com/a.png"));
        // Not a suffix match on the bare string.
        assert!(!takes_github_token("https://evil-github.com/a.png"));
        assert!(!takes_github_token("https://github.com.evil.net/a.png"));
        assert!(!takes_github_token("not a url"));
        // Plaintext would expose the token on the wire.
        assert!(!takes_github_token(
            "http://github.com/user-attachments/assets/abc"
        ));
    }

    #[test]
    fn select_lines_returns_the_requested_range() {
        let content = "a\nb\nc\nd";
        assert_eq!(select_lines(content, 2, Some(3)), vec!["b", "c"]);
        assert_eq!(select_lines(content, 4, None), vec!["d"]);
        assert_eq!(select_lines(content, 3, Some(99)), vec!["c", "d"]);
    }

    #[test]
    fn select_lines_neutralizes_terminal_control_chars() {
        assert_eq!(
            select_lines("a\n\x1b]0;title\x07\n", 2, None),
            vec!["\u{FFFD}]0;title\u{FFFD}"]
        );
    }

    #[test]
    fn select_lines_is_empty_for_an_unsatisfiable_range() {
        let content = "a\nb\nc";
        assert!(select_lines(content, 10, None).is_empty());
        assert!(select_lines(content, 3, Some(1)).is_empty());
    }

    #[test]
    fn signed_attachment_url_matches_the_canonical_asset_id() {
        let asset_id = "440a8901-bafa-44af-a1f5-2116e2a920b1";
        let canonical = format!("https://github.com/user-attachments/assets/{asset_id}");
        let rendered = "<p><img src=\"https://private-user-images.githubusercontent.com/1/other.png?jwt=other\"><a href=\"https://private-user-images.githubusercontent.com/1/440a8901-bafa-44af-a1f5-2116e2a920b1.png?jwt=secret\"><img alt=\"image\" src=\"https://private-user-images.githubusercontent.com/1/440a8901-bafa-44af-a1f5-2116e2a920b1.png?jwt=secret\"></a></p>".to_string();

        assert_eq!(
            extract_signed_attachment_url(&rendered, &canonical).as_deref(),
            Some(
                "https://private-user-images.githubusercontent.com/1/440a8901-bafa-44af-a1f5-2116e2a920b1.png?jwt=secret"
            )
        );
    }

    #[test]
    fn signed_attachment_url_rejects_unrelated_and_untrusted_images() {
        let asset_id = "440a8901-bafa-44af-a1f5-2116e2a920b1";
        let canonical = format!("https://github.com/user-attachments/assets/{asset_id}");
        let unrelated = "<img src=\"https://private-user-images.githubusercontent.com/1/other.png?jwt=secret\">";
        let untrusted = format!("<img src=\"https://evil.example/1/{asset_id}.png?jwt=secret\">");
        let unsigned = format!(
            "<img src=\"https://private-user-images.githubusercontent.com/1/{asset_id}.png\">"
        );

        assert_eq!(extract_signed_attachment_url(unrelated, &canonical), None);
        assert_eq!(extract_signed_attachment_url(&untrusted, &canonical), None);
        assert_eq!(extract_signed_attachment_url(&unsigned, &canonical), None);
        assert_eq!(
            github_attachment_asset_id("https://github.com/user-attachments/files/123/report.pdf"),
            None
        );
    }

    #[test]
    fn attachment_resolution_retries_only_auth_and_missing_statuses() {
        assert!(should_resolve_github_attachment_status(
            reqwest::StatusCode::NOT_FOUND
        ));
        assert!(should_resolve_github_attachment_status(
            reqwest::StatusCode::FORBIDDEN
        ));
        assert!(!should_resolve_github_attachment_status(
            reqwest::StatusCode::INTERNAL_SERVER_ERROR
        ));
    }

    #[test]
    fn github_raw_file_url_rewrites_blob_raw_and_tokenized_urls() {
        assert_eq!(
            github_raw_file_url(
                "https://github.com/org/repo/blob/refs/pr-assets/42242/1-screen.png?raw=true"
            )
            .as_deref(),
            Some("https://raw.githubusercontent.com/org/repo/refs/pr-assets/42242/1-screen.png")
        );
        assert_eq!(
            github_raw_file_url(
                "https://github.com/org/repo/raw/refs/pr-assets/42242/1-screen.png"
            )
            .as_deref(),
            Some("https://raw.githubusercontent.com/org/repo/refs/pr-assets/42242/1-screen.png")
        );
        assert_eq!(
            github_raw_file_url("https://github.com/org/repo/blob/abc1234/docs/shot.png")
                .as_deref(),
            Some("https://raw.githubusercontent.com/org/repo/abc1234/docs/shot.png")
        );
        assert_eq!(
            github_raw_file_url(
                "https://github.com/org/repo/blob/refs/pr-assets/42242/1-編集画面-1440px.png?raw=true"
            )
            .as_deref(),
            Some(
                "https://raw.githubusercontent.com/org/repo/refs/pr-assets/42242/1-%E7%B7%A8%E9%9B%86%E7%94%BB%E9%9D%A2-1440px.png"
            )
        );
        // Preserves existing percent-encoding without double-encoding.
        assert_eq!(
            github_raw_file_url(
                "https://github.com/org/repo/raw/refs/pr-assets/42242/1-%E7%B7%A8%E9%9B%86.png"
            )
            .as_deref(),
            Some(
                "https://raw.githubusercontent.com/org/repo/refs/pr-assets/42242/1-%E7%B7%A8%E9%9B%86.png"
            )
        );
        // Strips expired token query parameter so Bearer auth can be used.
        assert_eq!(
            github_raw_file_url(
                "https://raw.githubusercontent.com/org/repo/refs/pr-assets/42242/1.png?token=EXPIRED"
            )
            .as_deref(),
            Some("https://raw.githubusercontent.com/org/repo/refs/pr-assets/42242/1.png")
        );
    }

    #[test]
    fn github_raw_file_url_rejects_non_file_and_unsafe_urls() {
        for url in [
            "https://github.com/user-attachments/assets/440a8901-bafa-44af-a1f5-2116e2a920b1",
            "https://github.com/org/repo/issues/42242",
            "https://github.com/org/repo/blob/main",
            "https://github.com/org/repo/blob/main/",
            "https://github.com/org/repo/raw/",
            "http://github.com/org/repo/blob/main/a.png?raw=true",
            "https://evil-github.com/org/repo/blob/main/a.png?raw=true",
            "https://github.com/org%2Fother/repo/blob/main/a.png?raw=true",
            "https://raw.githubusercontent.com/org/repo/main/a.png",
        ] {
            assert_eq!(github_raw_file_url(url), None, "{url}");
        }
    }

    #[test]
    fn resolve_github_relative_media_url_handles_repo_relative_paths() {
        assert_eq!(
            resolve_github_relative_media_url(
                "/org/repo/blob/refs/pr-assets/42242/a.png?raw=true",
                Some(("org", "repo"))
            )
            .as_deref(),
            Some("https://github.com/org/repo/blob/refs/pr-assets/42242/a.png?raw=true")
        );
        assert_eq!(
            resolve_github_relative_media_url(
                "../raw/refs/pr-assets/42242/a.png",
                Some(("org", "repo"))
            )
            .as_deref(),
            Some("https://github.com/org/repo/raw/refs/pr-assets/42242/a.png")
        );
        assert_eq!(
            resolve_github_relative_media_url("//evil.example/a.png", Some(("org", "repo"))),
            None
        );
        assert_eq!(
            resolve_github_relative_media_url("https://example.com/a.png", Some(("org", "repo"))),
            None
        );
        assert_eq!(
            resolve_github_relative_media_url("/org/repo/raw/main/a.png", None),
            None
        );
    }

    #[test]
    fn github_attachment_asset_id_supports_repo_scoped_assets() {
        let asset_id = "440a8901-bafa-44af-a1f5-2116e2a920b1";
        assert_eq!(
            github_attachment_asset_id(&format!(
                "https://github.com/org/repo/assets/12345/{asset_id}"
            ))
            .as_deref(),
            Some(asset_id)
        );
        assert_eq!(
            github_attachment_asset_id("https://github.com/org/repo/assets/not-digits/abc"),
            None
        );
    }

    #[test]
    fn fetch_media_with_fallback_retries_github_blob_via_raw_githubusercontent() {
        let blob_url =
            "https://github.com/org/repo/blob/refs/pr-assets/42242/1-screen.png?raw=true";
        let expected_raw =
            "https://raw.githubusercontent.com/org/repo/refs/pr-assets/42242/1-screen.png";
        let mut seen = Vec::new();
        let result = fetch_media_with_fallback(
            blob_url,
            Some(("org", "repo")),
            |url| {
                seen.push(url.to_string());
                if url == blob_url {
                    anyhow::bail!("media URL returned HTML (likely auth/redirect failure)");
                }
                assert_eq!(url, expected_raw);
                Ok(RemoteMedia::Image(b"png".to_vec()))
            },
            |_| unreachable!("markdown API should not be called for blob/raw URLs"),
        );

        assert!(matches!(result, Ok(RemoteMedia::Image(bytes)) if bytes == b"png"));
        assert_eq!(seen, vec![blob_url.to_string(), expected_raw.to_string()]);
    }

    fn make_pr_node(
        author: &str,
        assignees: &[&str],
        requested: &[&str],
        reviewed: &[(&str, &str)],
    ) -> serde_json::Value {
        serde_json::json!({
            "number": 1,
            "title": "test",
            "body": "",
            "author": { "login": author },
            "createdAt": "2024-01-01T00:00:00Z",
            "updatedAt": "2024-01-01T00:00:00Z",
            "isDraft": false,
            "headRefName": "child-branch",
            "headRefOid": "abc123",
            "baseRefName": "parent-branch",
            "additions": 12,
            "deletions": 3,
            "changedFiles": 2,
            "reviewDecision": "CHANGES_REQUESTED",
            "mergeStateStatus": "BEHIND",
            "comments": { "totalCount": 13 },
            "commits": { "totalCount": 4 },
            "reviewThreads": {
                "totalCount": 5,
                "nodes": [
                    { "isResolved": false },
                    { "isResolved": true },
                    { "isResolved": false }
                ]
            },
            "mergeQueueEntry": { "position": 3, "state": "QUEUED" },
            "autoMergeRequest": { "enabledAt": "2024-01-01T00:00:00Z" },
            "labels": { "nodes": [] },
            "assignees": { "nodes": assignees.iter().map(|a| serde_json::json!({"login": a})).collect::<Vec<_>>() },
            "reviewRequests": { "nodes": requested.iter().map(|r| serde_json::json!({"requestedReviewer": {"login": r}})).collect::<Vec<_>>() },
            "latestReviews": { "nodes": reviewed.iter().map(|(login, state)| serde_json::json!({"author": {"login": login}, "state": state})).collect::<Vec<_>>() },
        })
    }

    #[test]
    fn ruleset_review_requirements_apply_without_branch_protection() {
        let mut node = make_pr_node("other_user", &[], &[], &[]);
        node["baseRef"] = serde_json::json!({
            "branchProtectionRule": null,
            "rules": { "nodes": [
                { "parameters": {} },
                { "parameters": { "requireCodeOwnerReview": true, "requiredApprovingReviewCount": 1 } }
            ] }
        });
        let teams = std::collections::HashSet::new();
        let pr = parse_pr_node(&node, "owner", "repo", "me", &teams, "main").unwrap();
        assert!(pr.requires_code_owner_reviews);
        assert_eq!(pr.required_approving_review_count, 1);
    }

    #[test]
    fn stricter_of_branch_protection_and_ruleset_wins() {
        let mut node = make_pr_node("other_user", &[], &[], &[]);
        node["baseRef"] = serde_json::json!({
            "branchProtectionRule": {
                "requiresApprovingReviews": true,
                "requiredApprovingReviewCount": 2,
                "requiresCodeOwnerReviews": false
            },
            "rules": { "nodes": [
                { "parameters": { "requireCodeOwnerReview": true, "requiredApprovingReviewCount": 1 } }
            ] }
        });
        let teams = std::collections::HashSet::new();
        let pr = parse_pr_node(&node, "owner", "repo", "me", &teams, "main").unwrap();
        assert!(pr.requires_code_owner_reviews);
        assert_eq!(pr.required_approving_review_count, 2);
    }

    #[test]
    fn test_assignee_is_not_the_pr_author() {
        let node = make_pr_node("other_user", &["me"], &[], &[]);
        let teams = std::collections::HashSet::new();
        let pr = parse_pr_node(&node, "owner", "repo", "me", &teams, "main").unwrap();
        assert!(!pr.is_author);
        assert!(pr.is_assignee);
        assert_eq!(pr.review_state, ReviewState::Reviewed);
    }

    #[test]
    fn test_assignee_with_review_request_gets_requested() {
        let node = make_pr_node("other_user", &["me"], &["me"], &[]);
        let teams = std::collections::HashSet::new();
        let pr = parse_pr_node(&node, "owner", "repo", "me", &teams, "main").unwrap();
        assert_eq!(pr.review_state, ReviewState::Requested);
    }

    #[test]
    fn test_assignee_with_review_gets_reviewed() {
        let node = make_pr_node("other_user", &["me"], &[], &[("me", "APPROVED")]);
        let teams = std::collections::HashSet::new();
        let pr = parse_pr_node(&node, "owner", "repo", "me", &teams, "main").unwrap();
        assert_eq!(pr.review_state, ReviewState::Reviewed);
    }

    #[test]
    fn test_pr_node_includes_approved_reviewer() {
        let node = make_pr_node("me", &[], &[], &[("reviewer", "APPROVED")]);
        let teams = std::collections::HashSet::new();
        let pr = parse_pr_node(&node, "owner", "repo", "me", &teams, "main").unwrap();

        assert_eq!(pr.reviewers.len(), 1);
        assert_eq!(pr.reviewers[0].login, "reviewer");
        assert_eq!(pr.reviewers[0].state, ReviewerState::Approved);
    }

    #[test]
    fn test_pr_node_includes_requested_reviewer() {
        let node = make_pr_node("me", &[], &["reviewer"], &[]);
        let teams = std::collections::HashSet::new();
        let pr = parse_pr_node(&node, "owner", "repo", "me", &teams, "main").unwrap();

        assert_eq!(pr.reviewers.len(), 1);
        assert_eq!(pr.reviewers[0].login, "reviewer");
        assert_eq!(pr.reviewers[0].state, ReviewerState::Pending);
    }

    /// GraphQL bot logins have no "[bot]" suffix — only __typename tells them
    /// apart from humans (e.g. Copilot code review).
    #[test]
    fn test_pr_node_marks_graphql_bot_review_author_as_bot() {
        let mut node = make_pr_node("me", &[], &[], &[]);
        node["latestReviews"]["nodes"] = serde_json::json!([{
            "author": {"login": "copilot-pull-request-reviewer", "__typename": "Bot"},
            "state": "COMMENTED"
        }]);
        let teams = std::collections::HashSet::new();
        let pr = parse_pr_node(&node, "owner", "repo", "me", &teams, "main").unwrap();

        assert_eq!(pr.reviewers.len(), 1);
        assert!(pr.reviewers[0].is_bot);
    }

    #[test]
    fn test_pr_node_marks_team_review_request_as_team() {
        let mut node = make_pr_node("me", &[], &[], &[]);
        node["reviewRequests"]["nodes"] = serde_json::json!([
            {"requestedReviewer": {"__typename": "Team", "slug": "frontend"}},
            // slug without __typename must still classify as a team
            {"requestedReviewer": {"slug": "backend"}}
        ]);
        let teams = std::collections::HashSet::new();
        let pr = parse_pr_node(&node, "owner", "repo", "me", &teams, "main").unwrap();

        assert_eq!(pr.reviewers.len(), 2);
        assert_eq!(pr.reviewers[0].login, "frontend");
        assert!(pr.reviewers[0].is_team);
        assert!(!pr.reviewers[0].is_bot);
        assert_eq!(pr.reviewers[1].login, "backend");
        assert!(pr.reviewers[1].is_team);
    }

    #[test]
    fn test_pr_node_marks_requested_bot_reviewer_as_bot() {
        let mut node = make_pr_node("me", &[], &[], &[]);
        node["reviewRequests"]["nodes"] = serde_json::json!([{
            "requestedReviewer": {"__typename": "Bot", "login": "copilot-pull-request-reviewer"}
        }]);
        let teams = std::collections::HashSet::new();
        let pr = parse_pr_node(&node, "owner", "repo", "me", &teams, "main").unwrap();

        assert_eq!(pr.reviewers.len(), 1);
        assert!(pr.reviewers[0].is_bot);
        assert!(!pr.reviewers[0].is_team);
    }

    #[test]
    fn test_author_gets_mine_state() {
        let node = make_pr_node("me", &[], &[], &[]);
        let teams = std::collections::HashSet::new();
        let pr = parse_pr_node(&node, "owner", "repo", "me", &teams, "main").unwrap();
        assert_eq!(pr.review_state, ReviewState::Mine);
        assert!(pr.is_author);
        assert!(!pr.is_assignee);
    }

    #[test]
    fn test_author_with_team_review_request_gets_mine() {
        // Even if a team the author belongs to is requested, author takes priority
        let node = make_pr_node("me", &[], &[], &[]);
        let mut teams = std::collections::HashSet::new();
        teams.insert("backend".to_string());
        let pr = parse_pr_node(&node, "owner", "repo", "me", &teams, "main").unwrap();
        assert_eq!(pr.review_state, ReviewState::Mine);
    }

    #[test]
    fn test_non_assignee_non_author_gets_other() {
        let node = make_pr_node("other_user", &["someone_else"], &[], &[]);
        let teams = std::collections::HashSet::new();
        let pr = parse_pr_node(&node, "owner", "repo", "me", &teams, "main").unwrap();
        assert_eq!(pr.review_state, ReviewState::Other);
    }

    #[test]
    fn test_review_requests_query_requests_list_summary_fields() {
        let query = review_requests_query("owner", "repo", "", 25);

        assert!(query.contains("pullRequests(states: OPEN, first: 25"));
        assert!(query.contains("reviewRequests(first: 100)"));
        assert!(query.contains("additions"));
        assert!(query.contains("deletions"));
        assert!(query.contains("changedFiles"));
        assert!(query.contains("headRefName"));
        assert!(query.contains("headRefOid"));
        assert!(query.contains("baseRefName"));
        assert!(query.contains("defaultBranchRef { name }"));
        assert!(query.contains("reviewDecision"));
        assert!(query.contains("mergeStateStatus"));
        assert!(query.contains("mergeable"));
        assert!(query.contains("requiredApprovingReviewCount"));
        assert!(query.contains("requiresCodeOwnerReviews"));
        assert!(query.contains("comments { totalCount }"));
        assert!(query.contains("commits { totalCount }"));
        assert!(!query.contains("statusCheckRollup"));
        assert!(query.contains("mergeQueueEntry { position state }"));
        assert!(query.contains("autoMergeRequest { enabledAt }"));
        assert!(
            query.contains(
                "stackAutoMergeRequest: autoMergeRequest(includeStack: true) { enabledAt }"
            )
        );
        assert!(query.contains("stack { number size }"));
        assert!(query.contains("stackEntry { position }"));
        assert!(query.contains("body"));
        assert!(!query.contains("reviewThreads(first: 100)"));
        assert!(query.contains("rateLimit { cost remaining resetAt }"));

        let mine_query =
            involved_prs_query("owner", "repo", "author:@me", "", PrListScope::Mine, None);
        assert!(mine_query.contains("autoMergeRequest { enabledAt }"));
        assert!(
            mine_query.contains(
                "stackAutoMergeRequest: autoMergeRequest(includeStack: true) { enabledAt }"
            )
        );
    }

    #[test]
    fn test_review_requests_query_defers_heavy_merge_and_check_state() {
        let query = review_requests_query("owner", "repo", "", 25);

        assert!(!query.contains("statusCheckRollup"));
        assert!(query.contains("mergeable"));
        assert!(query.contains("branchProtectionRule"));
        assert!(query.contains("requireCodeOwnerReview requiredApprovingReviewCount"));
        assert!(!query.contains("contexts(first: 100)"));
    }

    #[test]
    fn pr_history_pagination_stops_at_the_search_result_limit() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let calls = AtomicUsize::new(0);
        let pages = fetch_involved_qualifier_pages(&["author:@me"], &|_, _| {
            let page = calls.fetch_add(1, Ordering::SeqCst);
            anyhow::ensure!(page < 40, "Requested results beyond GitHub's search limit");
            Ok(PrListPage {
                nodes: (0..25)
                    .map(|index| serde_json::json!({"number": page * 25 + index + 1}))
                    .collect(),
                default_branch_name: "main".to_string(),
                next_cursor: Some((page + 1).to_string()),
                rate_limit: None,
                viewer_login: "me".to_string(),
                owner_type: Some("User".to_string()),
            })
        })
        .unwrap();

        assert_eq!(calls.load(Ordering::SeqCst), 40);
        assert_eq!(
            pages[0].iter().map(|page| page.nodes.len()).sum::<usize>(),
            1_000
        );
    }

    #[test]
    #[ignore = "requires authenticated GitHub CLI and RUI_TEST_HISTORY_REPO=owner/repo"]
    fn pr_history_live_incremental_fetch_preserves_the_cached_page() {
        let repo = std::env::var("RUI_TEST_HISTORY_REPO").unwrap();
        let (owner, repo) = repo.split_once('/').unwrap();
        let fetched_at = unix_timestamp_secs();
        let query = involved_prs_query(owner, repo, "author:@me", "", PrListScope::Mine, None);
        let output = run_graphql_query(&query).unwrap();
        assert!(output.success(), "{}", format_graphql_failure(&output));
        let json = serde_json::from_slice(&output.body).unwrap();
        let page = parse_involved_pr_list_page(&json).unwrap();
        let prs = page
            .nodes
            .iter()
            .map(|node| {
                parse_pr_node(
                    node,
                    owner,
                    repo,
                    &page.viewer_login,
                    &Default::default(),
                    &page.default_branch_name,
                )
                .unwrap()
            })
            .collect::<Vec<_>>();
        assert!(!prs.is_empty(), "Choose a repository containing your PRs");
        let numbers = prs.iter().map(|pr| pr.number).collect::<Vec<_>>();
        let cache = super::super::PrCache {
            prs,
            fetched_at,
            scope: PrListScope::Mine,
            local_mutations: Vec::new(),
        };
        let result = super::super::history::refresh_pr_history(Some(cache), |since| {
            assert_eq!(since, Some(fetched_at.saturating_sub(300)));
            fetch_searched_pr_list(owner, repo, PrListScope::Mine, since)
        })
        .unwrap();
        assert!(
            numbers
                .iter()
                .all(|number| result.prs.iter().any(|pr| pr.number == *number))
        );
        eprintln!(
            "Cached {} PRs; retained {} after a live incremental fetch",
            numbers.len(),
            result.prs.len()
        );
    }

    #[test]
    #[ignore = "requires authenticated GitHub CLI and RUI_TEST_HISTORY_REPO=owner/repo"]
    fn pr_history_live_first_page_and_selected_details() {
        let repo = std::env::var("RUI_TEST_HISTORY_REPO").unwrap();
        let (owner, repo) = repo.split_once('/').unwrap();
        let started = std::time::Instant::now();
        let mut requests = 0;
        let mut first = None;
        let mut saved_checkpoint = None;
        let result = super::super::history::refresh_pr_history_pages(
            None,
            false,
            |since, progress| {
                assert_eq!(since, None);
                fetch_history_pages(
                    owner,
                    repo,
                    |cursor| {
                        requests += 1;
                        if requests == 2 {
                            anyhow::bail!("stop after first page");
                        }
                        let after = cursor
                            .map_or_else(String::new, |cursor| format!(r#", after: "{cursor}""#));
                        let query = involved_prs_query(
                            owner,
                            repo,
                            "author:@me",
                            &after,
                            PrListScope::Mine,
                            since,
                        );
                        let output = run_graphql_query(&query)?;
                        anyhow::ensure!(output.success(), "{}", format_graphql_failure(&output));
                        parse_involved_pr_list_page(&output.into_json()?)
                    },
                    progress,
                )
            },
            |result| saved_checkpoint = Some((result.fetched_at, result.prs.len())),
            |prs| {
                assert_eq!(prs.len(), 100);
                assert!(
                    prs.iter()
                        .all(|pr| !pr.details_hydrated && pr.body.is_empty())
                );
                first = prs.first().cloned();
                eprintln!(
                    "First {} PRs available after {:.2}s",
                    prs.len(),
                    started.elapsed().as_secs_f64()
                );
            },
        );
        assert!(
            result
                .unwrap_err()
                .to_string()
                .contains("stop after first page")
        );
        assert_eq!(saved_checkpoint, Some((0, 100)));
        let first = first.unwrap();
        let started = std::time::Instant::now();
        let details = fetch_pr_details(owner, repo, first.number, first.state).unwrap();
        assert!(details.details_hydrated);
        assert_eq!(details.number, first.number);
        assert_eq!(details.updated_at, first.updated_at);
        assert_eq!(details.head_oid, first.head_oid);
        eprintln!(
            "Selected PR details loaded after {:.2}s",
            started.elapsed().as_secs_f64()
        );
    }

    #[test]
    fn pr_history_fetch_emits_first_page_before_requesting_the_next() {
        let emitted = std::cell::Cell::new(false);
        let mut calls = 0;
        let result = fetch_history_pages(
            "owner",
            "repo",
            |cursor| {
                calls += 1;
                if calls == 2 {
                    assert!(emitted.get());
                    assert_eq!(cursor, Some("next"));
                    anyhow::bail!("second page failed");
                }
                Ok(PrListPage {
                    nodes: vec![serde_json::json!({"number": 1, "author": {"login": "me"}})],
                    default_branch_name: "main".into(),
                    next_cursor: Some("next".into()),
                    rate_limit: None,
                    viewer_login: "me".into(),
                    owner_type: None,
                })
            },
            &mut |prs| {
                assert_eq!(prs.len(), 1);
                assert!(!prs[0].details_hydrated);
                emitted.set(true);
            },
        );
        assert!(result.is_err());
        assert_eq!(calls, 2);
    }

    #[test]
    fn pr_history_stream_stops_at_ten_pages_of_one_hundred_prs() {
        let mut calls = 0;
        let mut emitted = 0;
        let result = fetch_history_pages(
            "owner",
            "repo",
            |_| {
                let page = calls;
                calls += 1;
                anyhow::ensure!(calls <= 10);
                Ok(PrListPage {
                    nodes: (0..100)
                        .map(|index| serde_json::json!({"number": page * 100 + index + 1}))
                        .collect(),
                    default_branch_name: "main".into(),
                    next_cursor: Some(calls.to_string()),
                    rate_limit: None,
                    viewer_login: "me".into(),
                    owner_type: None,
                })
            },
            &mut |prs| emitted += prs.len(),
        )
        .unwrap();
        assert_eq!(calls, 10);
        assert_eq!(emitted, 1_000);
        assert_eq!(result.prs.len(), 1_000);
    }

    #[test]
    fn pr_history_incremental_query_filters_updated_timestamp_only_for_history() {
        let query = involved_prs_query(
            "owner",
            "repo",
            "author:@me",
            "",
            PrListScope::Mine,
            Some(700),
        );
        assert!(query.contains("updated:>=1970-01-01T00:11:40Z"));
        assert!(!query.contains("is:open"));
        let query = involved_prs_query(
            "owner",
            "repo",
            "author:@me",
            "",
            PrListScope::Involved,
            Some(700),
        );
        assert!(!query.contains("updated:>="));
    }

    #[test]
    fn involved_search_page_keeps_graphql_cost_at_one_point() {
        let query = involved_prs_query(
            "owner",
            "repo",
            "review-requested:@me",
            "",
            PrListScope::Involved,
            None,
        );
        assert!(query.contains("review-requested:@me\", first: 20)"));
    }

    #[test]
    fn pr_history_query_is_authored_all_states_and_paginates() {
        let query = involved_prs_query(
            "owner",
            "repo",
            "author:@me",
            ", after: \"next-page\"",
            PrListScope::Mine,
            None,
        );
        assert!(query.contains("is:pr repo:owner/repo author:@me sort:updated-desc"));
        assert!(!query.contains("is:open"));
        assert!(!query.contains("assignee:@me"));
        assert!(!query.contains("reviewRequests(first:"));
        assert!(!query.contains("latestReviews(first:"));
        assert!(!query.contains("branchProtectionRule"));
        assert!(!query.contains("body"));
        assert!(!query.contains("additions"));
        assert!(!query.contains("changedFiles"));
        assert!(!query.contains("commits { totalCount }"));
        assert!(query.contains("stack { number size }"));
        assert!(query.contains("first: 50, after: \"next-page\""));
        assert!(
            pr_list_node_fields()
                .lines()
                .any(|line| line.trim() == "state")
        );
    }

    #[test]
    fn pr_history_parses_open_merged_and_closed_without_actionable_status() {
        for (state, expected) in [
            ("OPEN", crate::types::PrState::Open),
            ("MERGED", crate::types::PrState::Merged),
            ("CLOSED", crate::types::PrState::Closed),
        ] {
            let mut node = make_pr_node("me", &[], &[], &[]);
            node["state"] = serde_json::json!(state);
            let pr =
                parse_pr_node(&node, "owner", "repo", "me", &Default::default(), "main").unwrap();
            assert_eq!(pr.state, expected);
            assert!(pr.is_author);
            if expected != crate::types::PrState::Open {
                assert!(pr.attention_flags().is_empty());
                assert!(!pr.is_ready_to_merge());
            }
            let saved = serde_json::to_string(&pr).unwrap();
            let restored: PullRequest = serde_json::from_str(&saved).unwrap();
            assert_eq!(restored.state, expected);
        }
    }

    #[test]
    fn org_wide_search_queries_span_every_repository_of_the_owner() {
        let org = crate::types::ORG_WIDE_REPO;
        assert_eq!(
            involved_prs_search_query("acme", org, "review-requested:@me", PrListScope::Involved),
            "is:pr is:open org:acme review-requested:@me"
        );
        assert_eq!(
            involved_prs_search_query("acme", org, "", PrListScope::AllOpen),
            "is:pr is:open org:acme"
        );
        let query = involved_prs_query("acme", org, "", "", PrListScope::AllOpen, None);
        assert!(query.contains("repository { name owner { login } defaultBranchRef { name } }"));
        assert!(query.contains(r#"repositoryOwner(login: "acme")"#));
        assert!(!query.contains("repository(owner:"));
    }

    #[test]
    fn node_repository_prefers_the_repository_selected_on_the_node() {
        let node = serde_json::json!({
            "number": 3,
            "repository": {
                "name": "web",
                "owner": { "login": "acme" },
                "defaultBranchRef": { "name": "develop" }
            }
        });
        assert_eq!(
            node_repository(&node, "acme", crate::types::ORG_WIDE_REPO, ""),
            ("acme".to_string(), "web".to_string(), "develop".to_string())
        );
        let bare = serde_json::json!({ "number": 3 });
        assert_eq!(
            node_repository(&bare, "acme", "api", "main"),
            ("acme".to_string(), "api".to_string(), "main".to_string())
        );
    }

    #[test]
    fn involved_prs_query_uses_single_qualifier_searches() {
        let search =
            involved_prs_search_query("owner", "repo", "author:@me", PrListScope::Involved);
        let query = involved_prs_query(
            "owner",
            "repo",
            "author:@me",
            "",
            PrListScope::Involved,
            None,
        );

        assert_eq!(search, "is:pr is:open repo:owner/repo author:@me");
        assert!(query.contains("search(type: ISSUE"));
        assert!(query.contains(&search));
        assert!(!search.contains(" OR "));
        assert!(!search.contains('('));
        assert!(query.contains("defaultBranchRef { name }"));
        assert!(query.contains("viewer { login }"));
        assert!(query.contains("owner { __typename }"));
        assert!(!query.contains("statusCheckRollup"));
        assert!(query.contains("body"));
        assert_eq!(
            INVOLVED_SEARCH_QUALIFIERS,
            [
                "author:@me",
                "assignee:@me",
                "review-requested:@me",
                "reviewed-by:@me",
            ]
        );
    }

    #[test]
    fn personal_repository_does_not_need_team_lookup() {
        assert!(!should_fetch_user_teams(Some("User")));
        assert!(should_fetch_user_teams(Some("Organization")));
        assert!(should_fetch_user_teams(None));
    }

    #[test]
    fn involved_qualifiers_are_fetched_concurrently() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::{Arc, Barrier};

        let active = Arc::new(AtomicUsize::new(0));
        let peak = Arc::new(AtomicUsize::new(0));
        let barrier = Arc::new(Barrier::new(INVOLVED_SEARCH_QUALIFIERS.len()));
        let pages = fetch_involved_qualifier_pages(INVOLVED_SEARCH_QUALIFIERS, &|_, _| {
            let current = active.fetch_add(1, Ordering::SeqCst) + 1;
            peak.fetch_max(current, Ordering::SeqCst);
            barrier.wait();
            active.fetch_sub(1, Ordering::SeqCst);
            Ok(PrListPage {
                nodes: Vec::new(),
                default_branch_name: "main".to_string(),
                next_cursor: None,
                rate_limit: None,
                viewer_login: "me".to_string(),
                owner_type: Some("User".to_string()),
            })
        })
        .unwrap();

        assert_eq!(pages.len(), INVOLVED_SEARCH_QUALIFIERS.len());
        assert_eq!(
            peak.load(Ordering::SeqCst),
            INVOLVED_SEARCH_QUALIFIERS.len()
        );
    }

    #[test]
    fn parse_involved_pr_list_page_skips_null_search_nodes() {
        let json = serde_json::json!({
            "data": {
                "rateLimit": { "cost": 1, "remaining": 5000, "resetAt": "2026-01-01T00:00:00Z" },
                "viewer": { "login": "me" },
                "search": {
                    "nodes": [
                        null,
                        {
                            "number": 7,
                            "title": "involved",
                            "author": { "login": "me" },
                            "createdAt": "2026-01-01T00:00:00Z",
                            "updatedAt": "2026-01-01T00:00:00Z",
                            "isDraft": false,
                            "headRefName": "feature",
                            "headRefOid": "abc",
                            "baseRefName": "main",
                            "additions": 1,
                            "deletions": 0,
                            "changedFiles": 1,
                            "comments": { "totalCount": 0 },
                            "commits": { "totalCount": 1 },
                            "labels": { "nodes": [] },
                            "assignees": { "nodes": [] },
                            "reviewRequests": { "nodes": [] },
                            "latestReviews": { "nodes": [] }
                        }
                    ],
                    "pageInfo": { "hasNextPage": false, "endCursor": null }
                },
                "repository": {
                    "defaultBranchRef": { "name": "main" },
                    "owner": { "__typename": "User" }
                }
            }
        });

        let page = parse_involved_pr_list_page(&json).unwrap();
        assert_eq!(page.nodes.len(), 1);
        assert_eq!(page.nodes[0]["number"], 7);
        assert_eq!(page.default_branch_name, "main");
        assert_eq!(page.viewer_login, "me");
        assert_eq!(page.owner_type.as_deref(), Some("User"));
        assert!(page.next_cursor.is_none());
    }

    fn pr_list_page_output(start: usize, end: usize, has_next: bool) -> GraphqlResponse {
        let nodes = (start..end)
            .map(|index| serde_json::json!({ "number": index + 1 }))
            .collect::<Vec<_>>();
        GraphqlResponse::new(
            reqwest::StatusCode::OK,
            serde_json::to_vec(&serde_json::json!({
                "data": {
                    "repository": {
                        "pullRequests": {
                            "nodes": nodes,
                            "pageInfo": {
                                "hasNextPage": has_next,
                                "endCursor": has_next.then(|| end.to_string())
                            }
                        },
                        "defaultBranchRef": { "name": "main" }
                    },
                    "rateLimit": { "cost": 1, "remaining": 4999, "resetAt": "later" }
                }
            }))
            .unwrap(),
        )
    }

    #[test]
    fn all_open_pr_pages_shrink_failed_page_without_losing_results() {
        let mut requests = Vec::new();
        let pages = fetch_all_open_pr_pages(|cursor, page_size| {
            let start = cursor
                .map(|value| value.parse::<usize>().unwrap())
                .unwrap_or(0);
            requests.push((start, page_size));
            if start > 0 && page_size > 5 {
                return Ok(GraphqlResponse::new(
                    reqwest::StatusCode::BAD_GATEWAY,
                    b"<html>502 Bad Gateway</html>".to_vec(),
                ));
            }
            let end = (start + page_size).min(131);
            Ok(pr_list_page_output(start, end, end < 131))
        })
        .unwrap();

        let numbers = pages
            .iter()
            .flat_map(|page| {
                page.nodes
                    .iter()
                    .map(|node| node["number"].as_u64().unwrap())
            })
            .collect::<Vec<_>>();
        assert_eq!(numbers, (1..=131).collect::<Vec<_>>());
        assert!(requests[0].1 < 100);
        assert_eq!(requests[1].0, requests[2].0);
        assert!(requests[2].1 < requests[1].1);
        assert!(requests[3..].iter().all(|(_, size)| *size <= 5));
    }

    #[test]
    fn all_open_pr_pages_retry_resource_errors_without_accepting_partial_results() {
        let mut requests = Vec::new();
        let pages = fetch_all_open_pr_pages(|cursor, page_size| {
            requests.push((cursor.map(str::to_owned), page_size));
            if requests.len() == 1 {
                let output = pr_list_page_output(998, 999, false);
                let mut json: serde_json::Value = serde_json::from_slice(&output.body).unwrap();
                json["errors"] = serde_json::json!([
                    { "message": "Resource limits for this query exceeded." }
                ]);
                return Ok(GraphqlResponse::new(
                    output.status,
                    serde_json::to_vec(&json).unwrap(),
                ));
            }
            Ok(pr_list_page_output(0, 1, false))
        })
        .unwrap();

        assert_eq!(requests.len(), 2);
        assert_eq!(requests[0].0, requests[1].0);
        assert!(requests[1].1 < requests[0].1);
        assert_eq!(pages.len(), 1);
        assert_eq!(pages[0].nodes, vec![serde_json::json!({ "number": 1 })]);
    }

    #[test]
    fn all_open_pr_pages_return_an_error_if_a_later_page_keeps_failing() {
        let mut requests = Vec::new();
        let result = fetch_all_open_pr_pages(|cursor, page_size| {
            requests.push((cursor.map(str::to_owned), page_size));
            if cursor.is_none() {
                return Ok(pr_list_page_output(0, 1, true));
            }
            Ok(GraphqlResponse::new(
                reqwest::StatusCode::BAD_GATEWAY,
                b"HTTP 504".to_vec(),
            ))
        });

        assert!(result.unwrap_err().to_string().contains("HTTP 504"));
        assert_eq!(requests.len(), 5);
        assert_eq!(requests.last().unwrap().1, 1);
        assert!(
            requests[1..]
                .iter()
                .all(|(cursor, _)| cursor.as_deref() == Some("1"))
        );
    }

    #[test]
    fn all_open_pr_pages_retry_incomplete_response_without_losing_results() {
        for body in ["", " \r\n", r#"{"data":{"repository":"#] {
            let mut requests = Vec::new();
            let pages = fetch_all_open_pr_pages(|cursor, page_size| {
                requests.push((cursor.map(str::to_owned), page_size));
                Ok(match requests.len() {
                    1 => pr_list_page_output(0, 1, true),
                    2 => GraphqlResponse::new(reqwest::StatusCode::OK, body.as_bytes().to_vec()),
                    _ => pr_list_page_output(1, 2, false),
                })
            })
            .unwrap();

            assert_eq!(
                requests,
                vec![(None, 25), (Some("1".into()), 25), (Some("1".into()), 10)]
            );
            let nodes = pages
                .into_iter()
                .flat_map(|page| page.nodes)
                .collect::<Vec<_>>();
            assert_eq!(
                nodes,
                vec![
                    serde_json::json!({ "number": 1 }),
                    serde_json::json!({ "number": 2 })
                ]
            );
        }
    }

    #[test]
    fn all_open_pr_pages_fail_if_a_later_response_stays_empty() {
        let mut attempts = 0;
        let error = fetch_all_open_pr_pages(|cursor, _| {
            attempts += 1;
            Ok(if cursor.is_none() {
                pr_list_page_output(0, 1, true)
            } else {
                GraphqlResponse::new(reqwest::StatusCode::OK, Vec::new())
            })
        })
        .unwrap_err();

        assert_eq!(attempts, 5);
        assert!(error.to_string().contains("Empty response body"), "{error}");
    }

    #[test]
    fn all_open_pr_pages_do_not_retry_auth_rate_limit_or_invalid_queries() {
        for (status, body) in [
            (401, "Bad credentials"),
            (403, "Rate limit exceeded"),
            (429, "Too many requests"),
            (
                200,
                r#"{"errors":[{"message":"Field 'missing' doesn't exist"}]}"#,
            ),
        ] {
            let mut attempts = 0;
            let result = fetch_all_open_pr_pages(|_, _| {
                attempts += 1;
                Ok(GraphqlResponse::new(
                    reqwest::StatusCode::from_u16(status).unwrap(),
                    body.as_bytes().to_vec(),
                ))
            });
            assert!(result.is_err());
            assert_eq!(attempts, 1, "{status}");
        }
    }

    #[test]
    fn parse_pr_list_page_rejects_graphql_errors() {
        let json = serde_json::json!({
            "errors": [{ "message": "Something went wrong" }],
            "data": { "repository": null }
        });

        let error = parse_pr_list_page(&json).unwrap_err();

        assert!(error.to_string().contains("GraphQL errors"));
    }

    #[test]
    fn parse_pr_list_page_rejects_incomplete_nodes() {
        let json = serde_json::json!({
            "data": { "repository": { "pullRequests": {
                "pageInfo": { "hasNextPage": false, "endCursor": null }
            } } }
        });

        let error = parse_pr_list_page(&json).unwrap_err();

        assert!(error.to_string().contains("nodes"));
    }

    #[test]
    fn parse_pr_list_page_rejects_missing_next_cursor() {
        let json = serde_json::json!({
            "data": { "repository": {
                "pullRequests": {
                    "nodes": [],
                    "pageInfo": { "hasNextPage": true, "endCursor": null }
                },
                "defaultBranchRef": { "name": "main" }
            } }
        });

        let error = parse_pr_list_page(&json).unwrap_err();

        assert!(error.to_string().contains("cursor"));
    }

    #[test]
    fn parse_pr_list_page_requires_complete_rate_limit_data() {
        let json = serde_json::json!({
            "data": {
                "rateLimit": { "cost": 3, "remaining": 4997 },
                "repository": {
                    "pullRequests": {
                        "nodes": [],
                        "pageInfo": { "hasNextPage": false, "endCursor": null }
                    },
                    "defaultBranchRef": { "name": "main" }
                }
            }
        });

        let error = parse_pr_list_page(&json).unwrap_err();

        assert!(error.to_string().contains("resetAt"));
    }

    #[test]
    fn unresolved_counts_share_one_query_and_page_each_pr_separately() {
        let threads = |nodes: serde_json::Value, cursor: Option<&str>| {
            serde_json::json!({ "pullRequest": { "reviewThreads": {
                "nodes": nodes,
                "pageInfo": { "hasNextPage": cursor.is_some(), "endCursor": cursor }
            } } })
        };
        let batch = serde_json::json!({ "data": {
            "p0": threads(serde_json::json!([{ "isResolved": false }]), None),
            "p1": threads(serde_json::json!([{ "isResolved": false }]), Some("p1-next")),
            "p2": null
        } });
        let follow = serde_json::json!({ "data": { "repository": threads(
            serde_json::json!([{ "isResolved": false }, { "isResolved": true }]),
            None,
        ) } });
        let keys = [
            ("acme".to_string(), "rocket".to_string(), 1),
            ("acme".to_string(), "rocket".to_string(), 2),
            ("acme".to_string(), "rocket".to_string(), 3),
        ];
        let mut queries = Vec::new();
        let mut responses = vec![follow, batch];

        let counts = fetch_unresolved_review_thread_counts_with(&keys, |query| {
            queries.push(query.to_string());
            responses.pop().context("unexpected request")
        });

        assert_eq!(queries.len(), 2);
        assert!(queries[0].contains("p2: repository"));
        assert!(queries[1].contains("pullRequest(number: 2)"));
        assert!(queries[1].contains(r#"after: "p1-next""#));
        assert_eq!(counts[0].as_ref().unwrap(), &1);
        assert_eq!(counts[1].as_ref().unwrap(), &2);
        assert!(counts[2].is_err());
    }

    #[test]
    fn closed_pr_lookup_batches_numbers_and_keeps_open_or_missing_prs() {
        let mut queries = Vec::new();
        let mut responses = vec![
            serde_json::json!({ "data": { "repository": {
                "p0": { "state": "CLOSED" }
            } } }),
            serde_json::json!({ "data": { "repository": {
                "p0": { "state": "MERGED" },
                "p1": { "state": "OPEN" },
                "p2": null
            } } }),
        ];

        let closed =
            fetch_closed_pr_numbers_with(r#"ac"me"#, "rocket", &[1, 2, 3, 4], 3, |query| {
                queries.push(query.to_string());
                responses.pop().context("unexpected request")
            })
            .unwrap();

        assert_eq!(closed, [1, 4]);
        assert_eq!(queries.len(), 2);
        assert!(queries[0].contains(r#"owner: "ac\"me""#));
        assert!(queries[0].contains("p2: pullRequest(number: 3)"));
        assert!(queries[1].contains("p0: pullRequest(number: 4)"));
    }

    #[test]
    fn unresolved_count_queries_escape_quoted_values() {
        let page = |cursor: Option<&str>| {
            serde_json::json!({ "pullRequest": { "reviewThreads": {
                "nodes": [],
                "pageInfo": { "hasNextPage": cursor.is_some(), "endCursor": cursor }
            } } })
        };
        let batch = serde_json::json!({ "data": { "p0": page(Some(r#"c"d"#)) } });
        let follow = serde_json::json!({ "data": { "repository": page(None) } });
        let keys = [(r#"ac"me"#.to_string(), "rocket".to_string(), 1)];
        let mut queries = Vec::new();
        let mut responses = vec![follow, batch];

        fetch_unresolved_review_thread_counts_with(&keys, |query| {
            queries.push(query.to_string());
            responses.pop().context("unexpected request")
        });

        assert!(queries[0].contains(r#"owner: "ac\"me""#));
        assert!(queries[1].contains(r#"owner: "ac\"me""#));
        assert!(queries[1].contains(r#"after: "c\"d""#));
    }

    #[test]
    fn parse_unresolved_review_thread_page_counts_open_threads_and_keeps_cursor() {
        let json = serde_json::json!({
            "data": {
                "repository": {
                    "pullRequest": {
                        "reviewThreads": {
                            "nodes": [{ "isResolved": false }, { "isResolved": true }],
                            "pageInfo": { "hasNextPage": true, "endCursor": "cursor-1" }
                        }
                    }
                }
            }
        });

        let (count, cursor) = parse_unresolved_review_thread_page(
            &json["data"]["repository"]["pullRequest"]["reviewThreads"],
        )
        .unwrap();

        assert_eq!(count, 1);
        assert_eq!(cursor.as_deref(), Some("cursor-1"));
    }

    #[test]
    fn test_parse_pr_node_reads_list_summary_fields() {
        let node = make_pr_node("other_user", &[], &[], &[]);
        let teams = std::collections::HashSet::new();
        let pr = parse_pr_node(&node, "owner", "repo", "me", &teams, "main").unwrap();

        assert_eq!(pr.additions, 12);
        assert_eq!(pr.deletions, 3);
        assert_eq!(pr.changed_files, 2);
        assert_eq!(pr.review_decision.as_deref(), Some("CHANGES_REQUESTED"));
        assert_eq!(pr.merge_state_status.as_deref(), Some("BEHIND"));
        assert_eq!(pr.comment_count, 13);
        assert_eq!(pr.commit_count, 4);
        assert_eq!(pr.review_thread_count, 5);
        assert_eq!(pr.unresolved_review_thread_count, 2);
        assert_eq!(pr.merge_queue_position, Some(3));
        assert_eq!(pr.merge_queue_state.as_deref(), Some("QUEUED"));
        assert_eq!(pr.head_ref_name, "child-branch");
        assert_eq!(pr.head_oid, "abc123");
        assert_eq!(pr.base_ref_name, "parent-branch");
        assert_eq!(pr.stacked_base_ref_name, "parent-branch");
        assert!(pr.auto_merge_enabled);
    }

    #[test]
    fn test_parse_pr_node_reads_stack_fields_when_present() {
        let mut node = make_pr_node("other_user", &[], &[], &[]);
        node["stack"] = serde_json::json!({ "number": 42, "size": 3 });
        node["stackEntry"] = serde_json::json!({ "position": 2 });
        let teams = std::collections::HashSet::new();

        let pr = parse_pr_node(&node, "owner", "repo", "me", &teams, "main").unwrap();

        assert_eq!(pr.stack_number, Some(42));
        assert_eq!(pr.stack_size, Some(3));
        assert_eq!(pr.stack_position, Some(2));
    }

    #[test]
    fn test_parse_pr_node_reads_stack_auto_merge_request() {
        let mut node = make_pr_node("other_user", &[], &[], &[]);
        node["autoMergeRequest"] = serde_json::Value::Null;
        node["stackAutoMergeRequest"] = serde_json::json!({ "enabledAt": "2026-11-20T01:44:41Z" });
        let teams = std::collections::HashSet::new();

        let pr = parse_pr_node(&node, "owner", "repo", "me", &teams, "main").unwrap();

        assert!(pr.auto_merge_enabled);
    }

    #[test]
    fn test_parse_pr_node_defaults_stack_fields_to_none_when_absent() {
        let node = make_pr_node("other_user", &[], &[], &[]);
        let teams = std::collections::HashSet::new();

        let pr = parse_pr_node(&node, "owner", "repo", "me", &teams, "main").unwrap();

        assert_eq!(pr.stack_number, None);
        assert_eq!(pr.stack_size, None);
        assert_eq!(pr.stack_position, None);
    }

    #[test]
    fn test_parse_pr_node_reads_lightweight_check_state() {
        let mut node = make_pr_node("other_user", &[], &[], &[]);
        node["commits"] = serde_json::json!({
            "totalCount": 4,
            "nodes": [{ "commit": { "statusCheckRollup": { "state": "PENDING" } } }]
        });
        let teams = std::collections::HashSet::new();

        let pr = parse_pr_node(&node, "owner", "repo", "me", &teams, "main").unwrap();

        assert_eq!(pr.checks_state, ChecksState::Pending);
    }

    #[test]
    fn test_parse_pr_node_reads_conflicting_mergeable_state() {
        let mut node = make_pr_node("other_user", &[], &[], &[]);
        node["mergeable"] = serde_json::json!("CONFLICTING");
        let teams = std::collections::HashSet::new();

        let pr = parse_pr_node(&node, "owner", "repo", "me", &teams, "main").unwrap();

        assert!(pr.conflicting);
    }

    #[test]
    fn test_pr_node_marks_direct_review_request() {
        let node = make_pr_node("other_user", &[], &["me"], &[]);
        let teams = std::collections::HashSet::new();

        let pr = parse_pr_node(&node, "owner", "repo", "me", &teams, "main").unwrap();

        assert!(pr.directly_requested);
        assert_eq!(pr.review_state, ReviewState::Requested);
    }

    #[test]
    fn test_parse_pr_node_hides_default_base_from_stacked_ref() {
        let mut node = make_pr_node("other_user", &[], &[], &[]);
        node["baseRefName"] = serde_json::json!("main");
        let teams = std::collections::HashSet::new();
        let pr = parse_pr_node(&node, "owner", "repo", "me", &teams, "main").unwrap();

        assert_eq!(pr.base_ref_name, "main");
        assert!(pr.stacked_base_ref_name.is_empty());
    }

    #[test]
    fn test_parse_pr_node_hides_stacked_ref_without_default_branch() {
        let node = make_pr_node("other_user", &[], &[], &[]);
        let teams = std::collections::HashSet::new();
        let pr = parse_pr_node(&node, "owner", "repo", "me", &teams, "").unwrap();

        assert_eq!(pr.base_ref_name, "parent-branch");
        assert!(pr.stacked_base_ref_name.is_empty());
    }

    #[test]
    fn test_parse_pr_node_defaults_missing_heavy_list_fields() {
        let mut node = make_pr_node("other_user", &[], &[], &[]);
        let obj = node.as_object_mut().unwrap();
        obj.remove("body");
        obj.remove("reviewThreads");

        let teams = std::collections::HashSet::new();
        let pr = parse_pr_node(&node, "owner", "repo", "me", &teams, "main").unwrap();

        assert!(pr.body.is_empty());
        assert_eq!(pr.review_thread_count, 0);
        assert_eq!(pr.unresolved_review_thread_count, 0);
    }

    #[test]
    fn graphql_failure_includes_http_status_and_body() {
        let output = GraphqlResponse::new(
            reqwest::StatusCode::BAD_GATEWAY,
            br#"{"message":"upstream timeout"}"#.to_vec(),
        );
        let message = format_graphql_failure(&output);
        assert!(message.contains("HTTP 502"));
        assert!(message.contains("upstream timeout"));
    }

    #[test]
    fn graphql_failure_summarizes_errors_without_partial_data() {
        let output = GraphqlResponse::new(reqwest::StatusCode::OK, br#"{"data":{"repository":{"pullRequests":{"nodes":[null,null]}}},"errors":[{"message":"Resource limits for this query exceeded."},{"message":"Resource limits for this query exceeded."}]}"#.to_vec());
        assert!(!output.success());
        let message = format_graphql_failure(&output);
        assert_eq!(
            message
                .matches("Resource limits for this query exceeded.")
                .count(),
            1
        );
        assert!(!message.contains("pullRequests"));
    }

    #[test]
    fn test_is_generated_path() {
        let patterns = vec![
            "*.lock".to_string(),
            "vendor/**".to_string(),
            "generated/".to_string(),
            "src/**/*.generated.ts".to_string(),
            "**/snapshots/*.snap".to_string(),
        ];

        // *.lock matches at any depth
        assert!(is_generated_path("Cargo.lock", &patterns));
        assert!(is_generated_path("src/Cargo.lock", &patterns));
        assert!(is_generated_path("deep/nested/file.lock", &patterns));
        assert!(!is_generated_path("src/lock.rs", &patterns));

        // vendor/** matches everything under vendor/
        assert!(is_generated_path("vendor/foo.js", &patterns));
        assert!(is_generated_path("vendor/a/b/c.js", &patterns));
        assert!(!is_generated_path("vendors/foo.js", &patterns));

        // generated/ matches everything under generated/
        assert!(is_generated_path("generated/file.ts", &patterns));
        assert!(is_generated_path("generated/sub/file.ts", &patterns));
        assert!(!is_generated_path("not-generated/file.ts", &patterns));

        // src/**/*.generated.ts
        assert!(is_generated_path("src/foo.generated.ts", &patterns));
        assert!(is_generated_path("src/deep/bar.generated.ts", &patterns));
        assert!(!is_generated_path("foo.generated.ts", &patterns));

        // **/snapshots/*.snap
        assert!(is_generated_path("snapshots/foo.snap", &patterns));
        assert!(is_generated_path("src/snapshots/foo.snap", &patterns));
    }

    #[test]
    fn test_parse_raw_diff_basic() {
        let raw = r#"diff --git a/src/main.rs b/src/main.rs
index abc1234..def5678 100644
--- a/src/main.rs
+++ b/src/main.rs
@@ -1,3 +1,4 @@
 fn main() {
+    println!("hello");
     println!("world");
 }
"#;
        let result = parse_raw_diff(raw);
        assert_eq!(result.len(), 1);
        assert!(result.contains_key("src/main.rs"));
    }

    #[test]
    fn test_parse_raw_diff_multiple_files() {
        let raw = r#"diff --git a/file1.rs b/file1.rs
index abc..def 100644
--- a/file1.rs
+++ b/file1.rs
@@ -1,2 +1,3 @@
 line1
+line2
 line3
diff --git a/file2.rs b/file2.rs
new file mode 100644
index 0000000..abc1234
--- /dev/null
+++ b/file2.rs
@@ -0,0 +1,2 @@
+new line1
+new line2
"#;
        let result = parse_raw_diff(raw);
        assert_eq!(result.len(), 2);
        assert!(result.contains_key("file1.rs"));
        assert!(result.contains_key("file2.rs"));
        assert_eq!(result["file2.rs"].status, "added");
    }

    #[test]
    fn test_parse_diff_git_path() {
        assert_eq!(
            parse_diff_git_path("diff --git a/src/main.rs b/src/main.rs"),
            "src/main.rs"
        );
        assert_eq!(
            parse_diff_git_path("diff --git a/path with spaces/file.rs b/path with spaces/file.rs"),
            "path with spaces/file.rs"
        );
        assert_eq!(parse_diff_git_path("not a diff line"), "");
    }

    #[test]
    fn test_parse_raw_diff_renamed() {
        let raw = r#"diff --git a/old_name.rs b/new_name.rs
similarity index 90%
rename from old_name.rs
rename to new_name.rs
index abc..def 100644
--- a/old_name.rs
+++ b/new_name.rs
@@ -1,2 +1,2 @@
-old line
+new line
 common
"#;
        let result = parse_raw_diff(raw);
        assert_eq!(result.len(), 1);
        assert!(result.contains_key("new_name.rs"));
        assert_eq!(result["new_name.rs"].status, "renamed");
    }

    #[test]
    fn test_parse_raw_diff_deleted() {
        let raw = r#"diff --git a/removed.rs b/removed.rs
deleted file mode 100644
index abc1234..0000000
--- a/removed.rs
+++ /dev/null
@@ -1,3 +0,0 @@
-line1
-line2
-line3
"#;
        let result = parse_raw_diff(raw);
        assert_eq!(result.len(), 1);
        assert!(result.contains_key("removed.rs"));
        assert_eq!(result["removed.rs"].status, "removed");
    }

    #[test]
    fn test_is_generated_path_deep_glob() {
        let patterns = vec!["lib/go/api/**".to_string()];

        assert!(is_generated_path("lib/go/api/client.go", &patterns));
        assert!(is_generated_path("lib/go/api/v2/client.go", &patterns));
        assert!(!is_generated_path("lib/go/other/client.go", &patterns));
    }

    #[test]
    fn test_is_generated_path_wildcard_dir() {
        let patterns = vec!["lib/typescript/api/graphql/app/*-graph/**".to_string()];

        assert!(is_generated_path(
            "lib/typescript/api/graphql/app/foo-graph/schema.ts",
            &patterns
        ));
        assert!(is_generated_path(
            "lib/typescript/api/graphql/app/bar-graph/nested/file.ts",
            &patterns
        ));
        assert!(!is_generated_path(
            "lib/typescript/api/graphql/app/other/file.ts",
            &patterns
        ));
    }

    #[test]
    fn test_parse_gitattributes_real_content() {
        let content = "\
mock_registry.json                                                                                            linguist-generated=true
lib/go/api/**                                                                                                 linguist-generated=true
lib/typescript/api/graphql/app/*-graph/**                                                                     linguist-generated=true
web/app/cms-web/src/app/\\(generated\\)/**                                                                      linguist-generated=true
web/app/cms-web/src/app/\\(generated\\)/admin/\\(custom\\)/**                                                     linguist-generated=false
**/gen-styles/**                                                                                              linguist-generated=true";

        let patterns = parse_gitattributes_patterns(content);
        assert!(patterns.contains(&("lib/go/api/**".to_string(), true)));
        assert!(patterns.contains(&(
            "lib/typescript/api/graphql/app/*-graph/**".to_string(),
            true
        )));
        assert!(patterns.contains(&("**/gen-styles/**".to_string(), true)));
        // linguist-generated=false should be included with false flag
        assert!(patterns.contains(&(
            "web/app/cms-web/src/app/(generated)/admin/(custom)/**".to_string(),
            false
        )));

        // Verify attrs-based matching works with override
        assert!(is_generated_by_attrs(
            "lib/typescript/api/graphql/app/catalog-graph/schema.ts",
            &patterns
        ));
        // Under (generated) — generated
        assert!(is_generated_by_attrs(
            "web/app/cms-web/src/app/(generated)/layout.tsx",
            &patterns
        ));
        // Under (custom) — overridden to not generated
        assert!(!is_generated_by_attrs(
            "web/app/cms-web/src/app/(generated)/admin/(custom)/posts/list/page.client.tsx",
            &patterns
        ));
    }

    #[test]
    fn test_parse_gitattributes_patterns() {
        // linguist-generated (bare) → include
        let content = "lib/go/api/** linguist-generated";
        assert_eq!(
            parse_gitattributes_patterns(content),
            vec![("lib/go/api/**".to_string(), true)]
        );

        // linguist-generated=true → include
        let content = "lib/go/api/** linguist-generated=true";
        assert_eq!(
            parse_gitattributes_patterns(content),
            vec![("lib/go/api/**".to_string(), true)]
        );

        // linguist-generated=false → included with false flag
        let content = "lib/go/api/** linguist-generated=false";
        assert_eq!(
            parse_gitattributes_patterns(content),
            vec![("lib/go/api/**".to_string(), false)]
        );

        // -linguist-generated (negation prefix) → included with false flag
        let content = "lib/go/api/** -linguist-generated";
        assert_eq!(
            parse_gitattributes_patterns(content),
            vec![("lib/go/api/**".to_string(), false)]
        );

        // linguist-vendored → include
        let content = "vendor/** linguist-vendored";
        assert_eq!(
            parse_gitattributes_patterns(content),
            vec![("vendor/**".to_string(), true)]
        );

        // Multiple attributes on one line
        let content = "*.pb.go linguist-generated=true -diff";
        assert_eq!(
            parse_gitattributes_patterns(content),
            vec![("*.pb.go".to_string(), true)]
        );

        // Comment and empty lines are skipped
        let content = "# comment\n\nlib/** linguist-generated\n";
        assert_eq!(
            parse_gitattributes_patterns(content),
            vec![("lib/**".to_string(), true)]
        );

        // Mixed lines
        let content = "\
lib/go/api/** linguist-generated
src/** linguist-generated=false
vendor/** linguist-vendored
*.pb.go linguist-generated=true -diff
# comment
manual/** -linguist-generated";
        assert_eq!(
            parse_gitattributes_patterns(content),
            vec![
                ("lib/go/api/**".to_string(), true),
                ("src/**".to_string(), false),
                ("vendor/**".to_string(), true),
                ("*.pb.go".to_string(), true),
                ("manual/**".to_string(), false),
            ]
        );
    }

    #[test]
    fn test_parse_gitattributes_documentation_patterns() {
        let patterns = parse_linguist_patterns(
            "guides/**/*.go linguist-documentation\napi/** linguist-documentation\napi/internal/** -linguist-documentation",
        );

        assert_eq!(
            patterns.documentation,
            vec![
                ("guides/**/*.go".to_string(), true),
                ("api/**".to_string(), true),
                ("api/internal/**".to_string(), false),
            ]
        );
        assert!(is_documentation_by_attrs(
            "guides/reference.go",
            &patterns.documentation
        ));
        assert!(is_documentation_by_attrs(
            "api/schema.go",
            &patterns.documentation
        ));
        assert!(!is_documentation_by_attrs(
            "api/internal/schema.go",
            &patterns.documentation
        ));
    }

    #[test]
    fn test_is_generated_by_attrs_override() {
        // linguist-generated=false should override a broader true pattern
        let patterns: Vec<(String, bool)> = vec![
            ("web/app/cms-web/src/app/(generated)/**".to_string(), true),
            (
                "web/app/cms-web/src/app/(generated)/admin/(custom)/**".to_string(),
                false,
            ),
        ];
        // Under (custom) — overridden to false
        assert!(!is_generated_by_attrs(
            "web/app/cms-web/src/app/(generated)/admin/(custom)/posts/list/page.client.tsx",
            &patterns
        ));
        // Under (generated) but not (custom) — still true
        assert!(is_generated_by_attrs(
            "web/app/cms-web/src/app/(generated)/layout.tsx",
            &patterns
        ));
    }

    #[test]
    fn test_is_generated_by_attrs_last_match_wins() {
        let patterns: Vec<(String, bool)> = vec![
            ("a/**".to_string(), true),
            ("a/b/**".to_string(), false),
            ("a/b/c/**".to_string(), true),
        ];
        assert!(is_generated_by_attrs("a/x.rs", &patterns));
        assert!(!is_generated_by_attrs("a/b/x.rs", &patterns));
        assert!(is_generated_by_attrs("a/b/c/x.rs", &patterns));
    }

    #[test]
    fn test_parse_gitattributes_patterns_returns_tuples() {
        let content = "\
lib/go/api/** linguist-generated=true
src/custom/** linguist-generated=false
vendor/** linguist-vendored";
        let patterns = parse_gitattributes_patterns(content);
        assert_eq!(
            patterns,
            vec![
                ("lib/go/api/**".to_string(), true),
                ("src/custom/**".to_string(), false),
                ("vendor/**".to_string(), true),
            ]
        );
    }

    #[test]
    fn test_parse_gitattributes_unescapes_parens() {
        let content = r"web/app/\(generated\)/** linguist-generated=true";
        let patterns = parse_gitattributes_patterns(content);
        assert_eq!(patterns, vec![("web/app/(generated)/**".to_string(), true)]);
    }

    #[test]
    fn test_parse_raw_diff_no_hunk() {
        let raw = r#"diff --git a/binary.png b/binary.png
index abc..def 100644
Binary files a/binary.png and b/binary.png differ
"#;
        let result = parse_raw_diff(raw);
        assert!(result.is_empty());
    }
}
