use std::collections::HashMap;

use anyhow::{Context, Result};

use crate::types::{
    CommentThread, MergeMethod, PendingReviewComment, PrComment, PrCommentType, ReactionTarget,
    ReviewComment,
};

const REACTION_KEYS: &[&str] = &[
    "+1", "-1", "laugh", "confused", "heart", "hooray", "rocket", "eyes",
];

fn parse_reactions(item: &serde_json::Value) -> HashMap<String, u64> {
    let mut reactions = HashMap::new();
    let obj = &item["reactions"];
    for &key in REACTION_KEYS {
        if let Some(count) = obj[key].as_u64()
            && count > 0
        {
            reactions.insert(key.to_string(), count);
        }
    }
    reactions
}

pub(super) fn parse_reaction_groups(item: &serde_json::Value) -> HashMap<String, u64> {
    let mut reactions = HashMap::new();
    for group in item["reactionGroups"].as_array().into_iter().flatten() {
        let key = match group["content"].as_str() {
            Some("THUMBS_UP") => "+1".to_string(),
            Some("THUMBS_DOWN") => "-1".to_string(),
            Some(content) => content.to_ascii_lowercase(),
            None => continue,
        };
        if !REACTION_KEYS.contains(&key.as_str()) {
            continue;
        }
        if let Some(count) = group["reactors"]["totalCount"].as_u64()
            && count > 0
        {
            reactions.insert(key, count);
        }
    }
    reactions
}

#[derive(Debug, Default)]
pub struct PrCommentFetch {
    pub comments: Vec<PrComment>,
    pub last_review_sha: Option<String>,
    pub issue_etag: Option<String>,
    pub reviews_etag: Option<String>,
}

pub fn comment_watch_endpoints(owner: &str, repo: &str, number: u64) -> [String; 3] {
    [
        format!(
            "repos/{owner}/{repo}/pulls/{number}/comments?per_page=100&sort=created&direction=desc"
        ),
        format!("repos/{owner}/{repo}/issues/{number}/comments?per_page=100"),
        format!("repos/{owner}/{repo}/pulls/{number}/reviews?per_page=100"),
    ]
}

pub(super) fn last_review_commit_sha(
    reviews: &[serde_json::Value],
    username: &str,
) -> Option<String> {
    reviews.iter().rev().find_map(|review| {
        if review["user"]["login"].as_str() != Some(username) {
            return None;
        }
        let sha = review["commit_id"].as_str()?;
        if sha.is_empty() {
            None
        } else {
            Some(sha.to_string())
        }
    })
}

fn comment_is_minimized(item: &serde_json::Value) -> bool {
    item["isMinimized"]
        .as_bool()
        .unwrap_or_else(|| item["minimized"].is_object())
}

fn comment_minimization_query(ids: &[&str]) -> String {
    let ids = ids
        .iter()
        .map(|id| serde_json::Value::String((*id).to_string()).to_string())
        .collect::<Vec<_>>()
        .join(",");
    format!("query {{ nodes(ids: [{ids}]) {{ id ... on Minimizable {{ isMinimized }} }} }}")
}

fn comment_minimization(json: &serde_json::Value) -> Result<HashMap<String, bool>> {
    if let Some(errors) = json["errors"].as_array()
        && !errors.is_empty()
    {
        anyhow::bail!("Comment minimization query failed: {}", json["errors"]);
    }
    let nodes = json["data"]["nodes"]
        .as_array()
        .context("Comment minimization response had no nodes")?;
    Ok(nodes
        .iter()
        .filter_map(|node| {
            Some((
                node["id"].as_str()?.to_string(),
                node["isMinimized"].as_bool()?,
            ))
        })
        .collect())
}

fn populate_comment_minimization(items: &mut [serde_json::Value]) {
    let ids = items
        .iter()
        .filter_map(|item| item["node_id"].as_str())
        .filter(|id| !id.is_empty())
        .collect::<Vec<_>>();
    let mut status = HashMap::new();
    for batch in ids.chunks(100) {
        let result = (|| -> Result<HashMap<String, bool>> {
            let query = comment_minimization_query(batch);
            let output = super::http::graphql_query(&query)
                .context("Failed to fetch comment minimization")?;
            comment_minimization(&output)
        })();
        match result {
            Ok(batch) => status.extend(batch),
            Err(error) => tracing::warn!(%error, "Could not fetch comment minimization"),
        }
    }
    for item in items {
        if let Some(minimized) = item["node_id"]
            .as_str()
            .and_then(|id| status.get(id))
            .copied()
        {
            item["isMinimized"] = minimized.into();
        }
    }
}

pub(super) fn fetch_comment_array(endpoint: &str) -> Result<RestArray> {
    let mut page = fetch_rest_array(endpoint)?;
    let mut items = parse_json_array_stream(&page.body)?;
    populate_comment_minimization(&mut items);
    page.body = serde_json::to_string(&items)?;
    Ok(page)
}

fn issue_comments_from_items(items: &[serde_json::Value]) -> Vec<PrComment> {
    items
        .iter()
        .filter_map(|item| {
            let body_text = item["body"].as_str().unwrap_or("");
            if body_text.is_empty() {
                return None;
            }
            let created_at = item["created_at"].as_str().unwrap_or("").to_string();
            let updated_at = item["updated_at"]
                .as_str()
                .filter(|s| !s.is_empty())
                .unwrap_or(&created_at)
                .to_string();
            Some(PrComment {
                is_minimized: comment_is_minimized(item),
                id: item["id"].as_u64(),
                node_id: item["node_id"].as_str().unwrap_or_default().to_string(),
                html_url: item["html_url"].as_str().unwrap_or_default().to_string(),
                author: item["user"]["login"]
                    .as_str()
                    .unwrap_or("unknown")
                    .to_string(),
                body: body_text.to_string(),
                created_at,
                updated_at,
                comment_type: PrCommentType::IssueComment,
                review_id: None,
                commit_id: None,
                reactions: parse_reactions(item),
            })
        })
        .collect()
}

fn review_comments_from_items(items: &[serde_json::Value]) -> Vec<PrComment> {
    items
        .iter()
        .map(|item| {
            let state = item["state"].as_str().unwrap_or("COMMENTED").to_string();
            let created_at = item["submitted_at"].as_str().unwrap_or("").to_string();
            PrComment {
                is_minimized: comment_is_minimized(item),
                id: None,
                node_id: item["node_id"].as_str().unwrap_or_default().to_string(),
                html_url: item["html_url"].as_str().unwrap_or_default().to_string(),
                author: item["user"]["login"]
                    .as_str()
                    .unwrap_or("unknown")
                    .to_string(),
                body: item["body"].as_str().unwrap_or("").to_string(),
                updated_at: created_at.clone(),
                created_at,
                comment_type: PrCommentType::ReviewSummary(state),
                review_id: item["id"].as_u64(),
                commit_id: item["commit_id"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .map(ToString::to_string),
                reactions: HashMap::new(),
            }
        })
        .collect()
}

fn parse_issue_comments(body: &str) -> Result<Vec<PrComment>> {
    let items: Vec<serde_json::Value> =
        super::http::parse_json(body).context("Failed to parse issue comments")?;
    Ok(issue_comments_from_items(&items))
}

fn parse_review_comments(body: &str) -> Result<Vec<PrComment>> {
    let items: Vec<serde_json::Value> =
        super::http::parse_json(body).context("Failed to parse pull request reviews")?;
    Ok(review_comments_from_items(&items))
}

pub(super) fn merge_pr_comments(
    existing: &[PrComment],
    issue_comments: Option<Vec<PrComment>>,
    review_comments: Option<Vec<PrComment>>,
) -> Option<Vec<PrComment>> {
    if issue_comments.is_none() && review_comments.is_none() {
        return None;
    }
    let mut comments = issue_comments.unwrap_or_else(|| {
        existing
            .iter()
            .filter(|comment| matches!(comment.comment_type, PrCommentType::IssueComment))
            .cloned()
            .collect()
    });
    comments.extend(review_comments.unwrap_or_else(|| {
        existing
            .iter()
            .filter(|comment| matches!(comment.comment_type, PrCommentType::ReviewSummary(_)))
            .cloned()
            .collect()
    }));
    comments.sort_by(|a, b| a.created_at.cmp(&b.created_at));
    Some(comments)
}

#[tracing::instrument(skip_all)]
pub fn fetch_pr_comments(owner: &str, repo: &str, number: u64) -> Result<PrCommentFetch> {
    let endpoints = comment_watch_endpoints(owner, repo, number);
    let issue_endpoint = endpoints[1].clone();
    let reviews_endpoint = endpoints[2].clone();
    let (issue, reviews) = std::thread::scope(|s| {
        let h_issue = s.spawn(crate::telemetry::with_current_context(
            "fetch_issue_comments",
            move || fetch_comment_array(&issue_endpoint).ok(),
        ));
        let h_reviews = s.spawn(crate::telemetry::with_current_context(
            "fetch_reviews",
            move || fetch_comment_array(&reviews_endpoint).ok(),
        ));
        (
            h_issue.join().unwrap_or(None),
            h_reviews.join().unwrap_or(None),
        )
    });

    let issue_comments = issue
        .as_ref()
        .and_then(|page| parse_issue_comments(&page.body).ok())
        .unwrap_or_default();
    let review_items = reviews
        .as_ref()
        .and_then(|page| super::http::parse_json::<Vec<serde_json::Value>>(&page.body).ok());
    let review_comments = review_items
        .as_ref()
        .map(|items| review_comments_from_items(items))
        .unwrap_or_default();
    let last_review_sha = review_items.as_ref().and_then(|items| {
        let username = super::get_username().ok()?;
        last_review_commit_sha(items, &username)
    });
    let mut comments = issue_comments;
    comments.extend(review_comments);
    comments.sort_by(|a, b| a.created_at.cmp(&b.created_at));
    Ok(PrCommentFetch {
        comments,
        last_review_sha,
        issue_etag: issue.and_then(|page| page.etag),
        reviews_etag: reviews.and_then(|page| page.etag),
    })
}

fn fetch_thread_status(
    owner: &str,
    repo: &str,
    number: u64,
) -> std::collections::HashMap<u64, (String, bool, bool)> {
    let mut result = HashMap::new();
    let mut cursor: Option<String> = None;

    loop {
        let after_clause = match &cursor {
            Some(c) => format!(r#", after: "{c}""#),
            None => String::new(),
        };
        let query = format!(
            r#"query {{
                repository(owner: "{owner}", name: "{repo}") {{
                    pullRequest(number: {number}) {{
                        reviewThreads(first: 100{after_clause}) {{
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

        let Ok(output) = super::http::graphql_query(&query) else {
            break;
        };

        let json = output;

        let threads = &json["data"]["repository"]["pullRequest"]["reviewThreads"];
        if let Some(nodes) = threads["nodes"].as_array() {
            for node in nodes {
                let thread_id = node["id"].as_str().unwrap_or("").to_string();
                let is_resolved = node["isResolved"].as_bool().unwrap_or(false);
                let is_outdated = node["isOutdated"].as_bool().unwrap_or(false);
                if let Some(comment_id) = node["comments"]["nodes"][0]["databaseId"].as_u64() {
                    result.insert(comment_id, (thread_id, is_resolved, is_outdated));
                }
            }
        }

        let has_next = threads["pageInfo"]["hasNextPage"]
            .as_bool()
            .unwrap_or(false);
        if !has_next {
            break;
        }
        cursor = threads["pageInfo"]["endCursor"]
            .as_str()
            .map(|s| s.to_string());
    }

    result
}

/// Build CommentThread map from raw REST JSON body and pre-fetched thread status.
pub(super) fn build_comment_threads(
    body: &str,
    thread_status: &HashMap<u64, (String, bool, bool)>,
) -> Result<HashMap<String, Vec<CommentThread>>> {
    let items: Vec<serde_json::Value> =
        super::http::parse_json(body).context("Failed to parse PR comments response")?;

    let mut comments: Vec<ReviewComment> = Vec::new();
    let mut id_map: HashMap<u64, usize> = HashMap::new();

    for item in &items {
        let id = item["id"].as_u64().unwrap_or(0);
        let node_id = item["node_id"].as_str().unwrap_or("").to_string();
        let created_at = item["created_at"].as_str().unwrap_or("").to_string();
        let updated_at = item["updated_at"]
            .as_str()
            .filter(|s| !s.is_empty())
            .unwrap_or(&created_at)
            .to_string();
        let comment = ReviewComment {
            is_minimized: comment_is_minimized(item),
            id,
            node_id,
            html_url: item["html_url"].as_str().unwrap_or_default().to_string(),
            review_id: item["pull_request_review_id"].as_u64(),
            author: item["user"]["login"]
                .as_str()
                .unwrap_or("unknown")
                .to_string(),
            body: item["body"].as_str().unwrap_or("").to_string(),
            created_at,
            updated_at,
            path: item["path"].as_str().unwrap_or("").to_string(),
            line: item["line"].as_u64(),
            original_line: item["original_line"].as_u64(),
            side: item["side"].as_str().unwrap_or("RIGHT").to_string(),
            reactions: parse_reactions(item),
        };
        id_map.insert(id, comments.len());
        comments.push(comment);
    }

    let mut thread_map: HashMap<usize, Vec<usize>> = HashMap::new();

    for i in 0..items.len() {
        let mut root = i;
        let mut visited = std::collections::HashSet::new();
        while visited.insert(root) {
            let Some(parent_id) = items[root]["in_reply_to_id"].as_u64() else {
                break;
            };
            let Some(&parent_idx) = id_map.get(&parent_id) else {
                break;
            };
            if parent_idx == root {
                break;
            }
            root = parent_idx;
        }
        thread_map.entry(root).or_default();
        if root != i {
            thread_map.entry(root).or_default().push(i);
        }
    }

    for replies in thread_map.values_mut() {
        replies.sort_by(|a, b| {
            comments[*a]
                .created_at
                .cmp(&comments[*b].created_at)
                .then_with(|| comments[*a].id.cmp(&comments[*b].id))
        });
    }

    let mut result: HashMap<String, Vec<CommentThread>> = HashMap::new();
    let mut roots: Vec<usize> = thread_map.keys().copied().collect();
    roots.sort_by(|a, b| {
        comments[*a]
            .created_at
            .cmp(&comments[*b].created_at)
            .then_with(|| comments[*a].id.cmp(&comments[*b].id))
    });

    for root in roots {
        let root_comment = &comments[root];
        let mut thread_comments = vec![root_comment.clone()];
        if let Some(replies) = thread_map.get(&root) {
            for &idx in replies {
                thread_comments.push(comments[idx].clone());
            }
        }
        let thread = CommentThread {
            node_id: String::new(),
            path: root_comment.path.clone(),
            line: root_comment.line,
            original_line: root_comment.original_line,
            side: root_comment.side.clone(),
            comments: thread_comments,
            is_resolved: false,
            is_outdated: false,
        };
        result.entry(thread.path.clone()).or_default().push(thread);
    }

    for threads in result.values_mut() {
        for thread in threads {
            if let Some(first_comment) = thread.comments.first()
                && let Some((thread_node_id, resolved, outdated)) =
                    thread_status.get(&first_comment.id)
            {
                thread.node_id = thread_node_id.clone();
                thread.is_resolved = *resolved;
                thread.is_outdated = *outdated;
            }
        }
    }

    Ok(result)
}

#[tracing::instrument(skip_all)]
pub fn post_issue_comment(owner: &str, repo: &str, number: u64, body: &str) -> Result<()> {
    let endpoint = format!("repos/{owner}/{repo}/issues/{number}/comments");
    super::http::request(
        reqwest::Method::POST,
        &endpoint,
        Some(&serde_json::json!({"body": body})),
    )?;

    Ok(())
}

#[allow(clippy::too_many_arguments)]
#[tracing::instrument(skip_all)]
pub fn post_line_comment(
    owner: &str,
    repo: &str,
    number: u64,
    commit_id: &str,
    path: &str,
    line: Option<u64>,
    side: &str,
    body: &str,
    start_line: Option<u64>,
    start_side: Option<&str>,
) -> Result<()> {
    let endpoint = format!("repos/{owner}/{repo}/pulls/{number}/reviews");
    let mut comment = serde_json::json!({
        "path": path,
        "body": body,
    });
    if let Some(line) = line {
        comment["line"] = serde_json::json!(line);
        comment["side"] = serde_json::json!(side);
    } else {
        comment["subject_type"] = serde_json::json!("file");
    }
    if let (Some(sl), Some(ss)) = (start_line, start_side) {
        comment["start_line"] = serde_json::json!(sl);
        comment["start_side"] = serde_json::json!(ss);
    }
    let json_body = serde_json::json!({
        "commit_id": commit_id,
        "event": "COMMENT",
        "body": "",
        "comments": [comment]
    });
    super::http::request(reqwest::Method::POST, &endpoint, Some(&json_body))?;

    Ok(())
}

#[tracing::instrument(skip_all)]
pub fn post_reply_comment(
    owner: &str,
    repo: &str,
    number: u64,
    comment_id: u64,
    body: &str,
) -> Result<()> {
    let endpoint = format!("repos/{owner}/{repo}/pulls/{number}/comments/{comment_id}/replies");
    super::http::request(
        reqwest::Method::POST,
        &endpoint,
        Some(&serde_json::json!({"body": body})),
    )?;

    Ok(())
}

#[tracing::instrument(skip_all)]
pub fn submit_review(
    owner: &str,
    repo: &str,
    number: u64,
    commit_id: &str,
    event: &str,
    body: &str,
    comments: &[PendingReviewComment],
) -> Result<()> {
    let (line_comments, reply_comments): (Vec<_>, Vec<_>) =
        comments.iter().partition(|c| c.in_reply_to.is_none());

    let endpoint = format!("repos/{owner}/{repo}/pulls/{number}/reviews");
    let json_comments: Vec<serde_json::Value> = line_comments
        .iter()
        .map(|c| {
            let mut obj = serde_json::json!({
                "path": c.path,
                "body": c.body,
            });
            if let Some(line) = c.line {
                obj["line"] = serde_json::json!(line);
                obj["side"] = serde_json::json!(c.side);
            } else {
                obj["subject_type"] = serde_json::json!("file");
            }
            if let (Some(sl), Some(ss)) = (c.start_line, c.start_side.as_deref()) {
                obj["start_line"] = serde_json::json!(sl);
                obj["start_side"] = serde_json::json!(ss);
            }
            obj
        })
        .collect();
    let json_body = serde_json::json!({
        "commit_id": commit_id,
        "event": event,
        "body": body,
        "comments": json_comments,
    });
    super::http::request(reqwest::Method::POST, &endpoint, Some(&json_body))?;

    for rc in &reply_comments {
        let comment_id = rc.in_reply_to.unwrap();
        post_reply_comment(owner, repo, number, comment_id, &rc.body)?;
    }

    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EtagPage {
    pub etag: String,
    pub body: String,
    pub next_url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EtagUpdate {
    pub etag: String,
    pub pages: Vec<Option<EtagPage>>,
}

#[derive(Debug)]
pub enum EtagCheckResult {
    NotModified,
    Modified(EtagUpdate),
    Error,
}

#[derive(Debug)]
pub struct CommentRefresh {
    pub review_threads: Option<HashMap<String, Vec<CommentThread>>>,
    pub pr_comments: Option<Vec<PrComment>>,
    pub last_review_sha: Option<Option<String>>,
}

#[derive(Debug)]
enum SingleEtag {
    NotModified,
    Modified(EtagPage),
    Error,
}

pub(super) struct RestArray {
    pub body: String,
    pub etag: Option<String>,
}

fn parse_single_etag(response: reqwest::blocking::Response) -> SingleEtag {
    if response.status() == reqwest::StatusCode::NOT_MODIFIED {
        return SingleEtag::NotModified;
    }
    if !response.status().is_success() {
        return SingleEtag::Error;
    }
    let Some(etag) = response
        .headers()
        .get(reqwest::header::ETAG)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string)
    else {
        return SingleEtag::Error;
    };
    let next_url = super::http::next_url(response.headers());
    let length = response.content_length();
    let Ok(body) = super::http::read_capped(response, length, super::http::MAX_API_BODY_BYTES)
        .and_then(|bytes| Ok(String::from_utf8(bytes)?))
    else {
        return SingleEtag::Error;
    };
    SingleEtag::Modified(EtagPage {
        etag,
        body,
        next_url,
    })
}

pub(super) fn parse_json_array_stream(body: &str) -> Result<Vec<serde_json::Value>> {
    let mut items = Vec::new();
    for value in serde_json::Deserializer::from_str(body.trim()).into_iter::<serde_json::Value>() {
        let value = value.context("Failed to parse a JSON page")?;
        let page = value
            .as_array()
            .context("GitHub list response was not a JSON array")?;
        items.extend(page.iter().cloned());
    }
    Ok(items)
}

fn fetch_following_arrays(next_url: &str) -> Result<Vec<serde_json::Value>> {
    super::http::array_pages(next_url)
}

pub(super) fn fetch_rest_array(endpoint: &str) -> Result<RestArray> {
    let response = super::http::request_raw(reqwest::Method::GET, endpoint, None, &[])?;
    let etag = response
        .headers()
        .get(reqwest::header::ETAG)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    let next_url = super::http::next_url(response.headers());
    let bytes = super::http::response_body(response)?;
    let mut items = parse_json_array_stream(std::str::from_utf8(&bytes)?)?;
    if let Some(next) = next_url {
        items.extend(fetch_following_arrays(&next)?);
    }
    Ok(RestArray {
        body: serde_json::to_string(&items)?,
        etag,
    })
}

fn load_etag_page(page: Option<&EtagPage>) -> Result<Option<String>> {
    let Some(page) = page else {
        return Ok(None);
    };
    let mut items = parse_json_array_stream(&page.body)?;
    if let Some(next) = &page.next_url {
        items.extend(fetch_following_arrays(next)?);
    }
    populate_comment_minimization(&mut items);
    Ok(Some(serde_json::to_string(&items)?))
}

pub fn comments_from_etag_pages(
    owner: &str,
    repo: &str,
    number: u64,
    pages: &[Option<EtagPage>],
    existing_pr_comments: &[PrComment],
) -> Result<CommentRefresh> {
    if pages.len() != 3 {
        anyhow::bail!("comment etag update did not cover the three comment endpoints");
    }
    let review_body = load_etag_page(pages[0].as_ref())?;
    let issue_body = load_etag_page(pages[1].as_ref())?;
    let reviews_body = load_etag_page(pages[2].as_ref())?;

    let review_threads = if let Some(body) = review_body.as_deref() {
        let thread_status = fetch_thread_status(owner, repo, number);
        Some(build_comment_threads(body, &thread_status)?)
    } else {
        None
    };
    let issue_comments = issue_body
        .as_deref()
        .map(parse_issue_comments)
        .transpose()?;
    let review_comments = reviews_body
        .as_deref()
        .map(parse_review_comments)
        .transpose()?;
    let last_review_sha = if let Some(body) = reviews_body.as_deref() {
        let items: Vec<serde_json::Value> =
            super::http::parse_json(body).context("Failed to parse pull request reviews")?;
        let username = super::get_username().unwrap_or_default();
        Some(last_review_commit_sha(&items, &username))
    } else {
        None
    };
    Ok(CommentRefresh {
        review_threads,
        pr_comments: merge_pr_comments(existing_pr_comments, issue_comments, review_comments),
        last_review_sha,
    })
}

fn check_etag(endpoint: &str, etag: Option<&str>) -> SingleEtag {
    let headers = etag
        .map(|etag| vec![("If-None-Match", etag)])
        .unwrap_or_default();
    let Ok(response) = super::http::request_raw(reqwest::Method::GET, endpoint, None, &headers)
    else {
        return SingleEtag::Error;
    };
    parse_single_etag(response)
}

/// Checks several endpoints as one unit. The stored etag is the per-endpoint
/// etags joined by `\n`, in the same order as `endpoints`.
pub fn check_etags(endpoints: &[String], etag: Option<&str>) -> EtagCheckResult {
    let stored = split_stored_etag(etag, endpoints.len());
    let results = std::thread::scope(|s| {
        let handles: Vec<_> = endpoints
            .iter()
            .zip(&stored)
            .map(|(endpoint, etag)| s.spawn(move || check_etag(endpoint, *etag)))
            .collect();
        handles
            .into_iter()
            .map(|handle| handle.join().unwrap_or(SingleEtag::Error))
            .collect()
    });
    let combined = combine_etag_results(etag, results);
    if matches!(combined, EtagCheckResult::Error) {
        tracing::warn!(?endpoints, "comment_etag_check_failed");
    }
    combined
}

fn split_stored_etag(etag: Option<&str>, count: usize) -> Vec<Option<&str>> {
    let parts: Vec<&str> = etag
        .map(|etag| etag.split('\n').collect())
        .unwrap_or_default();
    if parts.len() == count {
        parts.into_iter().map(Some).collect()
    } else {
        vec![None; count]
    }
}

fn combine_etag_results(etag: Option<&str>, results: Vec<SingleEtag>) -> EtagCheckResult {
    if results
        .iter()
        .all(|result| matches!(result, SingleEtag::NotModified))
    {
        return EtagCheckResult::NotModified;
    }
    let stored = split_stored_etag(etag, results.len());
    let mut combined = Vec::with_capacity(results.len());
    let mut pages = Vec::with_capacity(results.len());
    for (result, stored) in results.into_iter().zip(stored) {
        match (result, stored) {
            (SingleEtag::Modified(page), _) => {
                combined.push(page.etag.clone());
                pages.push(Some(page));
            }
            (SingleEtag::NotModified, Some(etag)) => {
                combined.push(etag.to_string());
                pages.push(None);
            }
            _ => return EtagCheckResult::Error,
        }
    }
    EtagCheckResult::Modified(EtagUpdate {
        etag: combined.join("\n"),
        pages,
    })
}

fn run_graphql_mutation(query: &str) -> Result<()> {
    super::http::graphql_mutation(query)?;
    Ok(())
}

fn pull_request_id_query(owner: &str, repo: &str, number: u64) -> String {
    format!(
        r#"{{ repository(owner: "{owner}", name: "{repo}") {{ pullRequest(number: {number}) {{ id }} }} }}"#
    )
}

fn fetch_pull_request_node_id(owner: &str, repo: &str, number: u64) -> Result<String> {
    let id_query = pull_request_id_query(owner, repo, number);
    let output = super::http::graphql_query(&id_query).context("Failed to get PR node ID")?;
    let json = output;
    let node_id = json["data"]["repository"]["pullRequest"]["id"]
        .as_str()
        .context("PR node ID not found")?;
    Ok(node_id.to_string())
}

fn enable_auto_merge_mutation(node_id: &str, method: &str, include_stack: bool) -> String {
    if include_stack {
        format!(
            r#"mutation {{ enablePullRequestAutoMerge(input: {{pullRequestId: "{node_id}", mergeMethod: {method}, includeStack: true}}) {{ pullRequest {{ autoMergeRequest(includeStack: true) {{ enabledAt }} }} }} }}"#
        )
    } else {
        format!(
            r#"mutation {{ enablePullRequestAutoMerge(input: {{pullRequestId: "{node_id}", mergeMethod: {method}}}) {{ pullRequest {{ autoMergeRequest {{ enabledAt }} }} }} }}"#
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DisableAutoMergeOutcome {
    Single,
    Stack { top_pr_number: u64 },
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct DisableAutoMergeContext {
    node_id: String,
    outcome: DisableAutoMergeOutcome,
}

fn disable_auto_merge_context_query(owner: &str, repo: &str, number: u64) -> String {
    format!(
        r#"{{ repository(owner: "{owner}", name: "{repo}") {{ pullRequest(number: {number}) {{ id stackAutoMergeRequest: autoMergeRequest(includeStack: true) {{ enabledAt pullRequest {{ number }} }} }} }} }}"#
    )
}

fn disable_auto_merge_context(
    json: &serde_json::Value,
    fallback_number: u64,
) -> Result<DisableAutoMergeContext> {
    let pr = &json["data"]["repository"]["pullRequest"];
    let node_id = pr["id"].as_str().context("PR node ID not found")?;
    let stack_request = &pr["stackAutoMergeRequest"];
    let outcome = if stack_request.is_null() {
        DisableAutoMergeOutcome::Single
    } else {
        let top_pr_number = stack_request["pullRequest"]["number"]
            .as_u64()
            .unwrap_or(fallback_number);
        DisableAutoMergeOutcome::Stack { top_pr_number }
    };
    Ok(DisableAutoMergeContext {
        node_id: node_id.to_string(),
        outcome,
    })
}

fn fetch_disable_auto_merge_context(
    owner: &str,
    repo: &str,
    number: u64,
) -> Result<DisableAutoMergeContext> {
    let query = disable_auto_merge_context_query(owner, repo, number);
    let output = super::http::graphql_query(&query).context("Failed to get PR node ID")?;
    disable_auto_merge_context(&output, number)
}

fn disable_auto_merge_mutation(node_id: &str, include_stack: bool) -> String {
    if include_stack {
        format!(
            r#"mutation {{ disablePullRequestAutoMerge(input: {{pullRequestId: "{node_id}", includeStack: true}}) {{ pullRequest {{ autoMergeRequest(includeStack: true) {{ enabledAt }} }} }} }}"#
        )
    } else {
        format!(
            r#"mutation {{ disablePullRequestAutoMerge(input: {{pullRequestId: "{node_id}"}}) {{ pullRequest {{ autoMergeRequest {{ enabledAt }} }} }} }}"#
        )
    }
}

/// GitHub refuses `enablePullRequestAutoMerge` when there is nothing left to
/// wait for (CLEAN / UNSTABLE) and when the repository has auto-merge turned
/// off, but the wording of those rejections is not contractual. So the rule is
/// inverted: try an immediate merge for anything except failures where merging
/// cannot work either — an unusable token, a rate limit, a missing PR. Worst
/// case GitHub rejects the merge itself, which is what happened before anyway.
fn is_auto_merge_unavailable_error(message: &str) -> bool {
    let message = message.to_ascii_lowercase();
    let hopeless = [
        "rate limit",
        "rate_limit",
        "not accessible",
        "permission",
        "forbidden",
        "authentication",
        "bad credentials",
        "token",
        "could not resolve to a node",
        "not found",
        "scope may be required",
    ];
    !hopeless.iter().any(|needle| message.contains(needle))
}

/// GitHub fails a merge closed with 403 when the token lacks the `workflow`
/// OAuth scope and it cannot confirm within its timeout that the merge leaves
/// `.github/workflows/` alone. The web UI never hits this because it is not
/// scope-limited. Neither waiting nor an immediate merge helps — only the token
/// can change — so this failure gets its own instruction instead of the generic
/// "wait for checks to settle".
fn workflow_scope_hint(message: &str) -> Option<&'static str> {
    message
        .to_ascii_lowercase()
        .contains("scope may be required")
        .then_some("Run `gh auth refresh -h github.com -s workflow`, then retry")
}

fn format_workflow_scope_error(message: &str) -> String {
    let hint = workflow_scope_hint(message).unwrap_or_default();
    format!(
        "Auto-merge blocked: the gh token lacks the `workflow` scope ({}). {hint}.",
        strip_error_prefix(message)
    )
}

fn format_auto_merge_fallback_error(auto_err: &str, merge_err: &str) -> String {
    let auto_err = strip_error_prefix(auto_err);
    let merge_err = strip_error_prefix(merge_err);
    format!(
        "Auto-merge unavailable ({auto_err}). Immediate merge also failed: {merge_err}. Wait for checks to settle and retry."
    )
}

fn strip_error_prefix(message: &str) -> &str {
    let message = message.trim();
    for prefix in ["Merge failed:", "gh api graphql failed:", "gh api failed:"] {
        if let Some(rest) = message.strip_prefix(prefix) {
            return rest.trim();
        }
    }
    message
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AutoMergeActionResult {
    Enabled,
    MergedInstead,
}

fn resolve_review_thread_query(thread_node_id: &str) -> String {
    format!(
        r#"mutation {{ resolveReviewThread(input: {{threadId: "{thread_node_id}"}}) {{ thread {{ isResolved }} }} }}"#
    )
}

fn unresolve_review_thread_query(thread_node_id: &str) -> String {
    format!(
        r#"mutation {{ unresolveReviewThread(input: {{threadId: "{thread_node_id}"}}) {{ thread {{ isResolved }} }} }}"#
    )
}

#[tracing::instrument(skip_all)]
pub fn resolve_review_thread(thread_node_id: &str) -> Result<()> {
    let query = resolve_review_thread_query(thread_node_id);
    run_graphql_mutation(&query)
}

#[tracing::instrument(skip_all)]
pub fn unresolve_review_thread(thread_node_id: &str) -> Result<()> {
    let query = unresolve_review_thread_query(thread_node_id);
    run_graphql_mutation(&query)
}

#[tracing::instrument(skip_all)]
pub fn add_reaction(owner: &str, repo: &str, target: &ReactionTarget, content: &str) -> Result<()> {
    let endpoint = reaction_endpoint(owner, repo, target);
    super::http::request(
        reqwest::Method::POST,
        &endpoint,
        Some(&serde_json::json!({"content": content})),
    )?;

    Ok(())
}

fn reaction_endpoint(owner: &str, repo: &str, target: &ReactionTarget) -> String {
    match target {
        ReactionTarget::ReviewComment(id) => {
            format!("repos/{owner}/{repo}/pulls/comments/{id}/reactions")
        }
        ReactionTarget::IssueComment(id) => {
            format!("repos/{owner}/{repo}/issues/comments/{id}/reactions")
        }
        ReactionTarget::PullRequest(number) => {
            format!("repos/{owner}/{repo}/issues/{number}/reactions")
        }
    }
}

#[tracing::instrument(skip_all)]
pub fn minimize_comment(comment_node_id: &str, classifier: &str) -> Result<()> {
    let query = format!(
        r#"mutation {{ minimizeComment(input: {{subjectId: "{comment_node_id}", classifier: {classifier}}}) {{ minimizedComment {{ isMinimized }} }} }}"#
    );
    super::http::graphql_mutation(&query).context("Failed to minimize comment")?;
    Ok(())
}

#[tracing::instrument(skip_all)]
pub fn mark_file_viewed(pr_node_id: &str, path: &str) {
    let query = file_viewed_query(pr_node_id, path, true);
    let _ = super::http::graphql_mutation(&query);
}

#[tracing::instrument(skip_all)]
pub fn unmark_file_viewed(pr_node_id: &str, path: &str) {
    let query = file_viewed_query(pr_node_id, path, false);
    let _ = super::http::graphql_mutation(&query);
}

fn file_viewed_query(pr_node_id: &str, path: &str, viewed: bool) -> String {
    let operation = if viewed {
        "markFileAsViewed"
    } else {
        "unmarkFileAsViewed"
    };
    let node_id = serde_json::Value::String(pr_node_id.to_string()).to_string();
    let path = serde_json::Value::String(path.to_string()).to_string();
    format!(
        "mutation {{ {operation}(input: {{pullRequestId: {node_id}, path: {path}}}) {{ clientMutationId }} }}"
    )
}

#[cfg(test)]
mod viewed_query_tests {
    use super::file_viewed_query;

    #[test]
    fn path_is_escaped_in_file_viewed_mutation() {
        let query = file_viewed_query("PR_1", "a\"b\\c.rs", true);
        assert!(query.contains("path: \"a\\\"b\\\\c.rs\""));
        assert!(query.contains("markFileAsViewed"));
    }
}

#[tracing::instrument(skip_all)]
pub fn toggle_pr_draft(owner: &str, repo: &str, number: u64, make_draft: bool) -> Result<bool> {
    let node_id = fetch_pull_request_node_id(owner, repo, number)?;

    let mutation = if make_draft {
        format!(
            r#"mutation {{ convertPullRequestToDraft(input: {{pullRequestId: "{node_id}"}}) {{ pullRequest {{ isDraft }} }} }}"#
        )
    } else {
        format!(
            r#"mutation {{ markPullRequestReadyForReview(input: {{pullRequestId: "{node_id}"}}) {{ pullRequest {{ isDraft }} }} }}"#
        )
    };
    super::http::graphql_mutation(&mutation).context("Failed to toggle PR draft status")?;

    Ok(make_draft)
}

/// What happened to the head branch after the PR was closed. Closing is the
/// irreversible-adjacent half (a close can be reopened, a deleted branch cannot
/// be restored from here), so the deletion runs second and never turns a
/// successful close into a failure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClosePrOutcome {
    BranchDeleted,
    BranchKept(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct CloseContext {
    node_id: String,
    head_ref_name: String,
    /// `None` once the head fork is gone.
    head_owner: Option<String>,
    head_repo: Option<String>,
}

fn close_context_query(owner: &str, repo: &str, number: u64) -> String {
    format!(
        r#"{{ repository(owner: "{owner}", name: "{repo}") {{ pullRequest(number: {number}) {{ id headRefName headRepository {{ name owner {{ login }} }} }} }} }}"#
    )
}

fn close_context(json: &serde_json::Value) -> Result<CloseContext> {
    let pr = &json["data"]["repository"]["pullRequest"];
    let node_id = pr["id"].as_str().context("PR node ID not found")?;
    Ok(CloseContext {
        node_id: node_id.to_string(),
        head_ref_name: pr["headRefName"].as_str().unwrap_or("").to_string(),
        head_owner: pr["headRepository"]["owner"]["login"]
            .as_str()
            .map(str::to_string),
        head_repo: pr["headRepository"]["name"].as_str().map(str::to_string),
    })
}

fn fetch_close_context(owner: &str, repo: &str, number: u64) -> Result<CloseContext> {
    let query = close_context_query(owner, repo, number);
    let output = super::http::graphql_query(&query).context("Failed to fetch PR close context")?;
    close_context(&output)
}

/// The head repo owns the branch, so a fork PR must delete the ref in the fork.
/// Aiming at the base repo would target a same-named branch that belongs to
/// someone else.
fn branch_delete_target(ctx: &CloseContext) -> Result<(String, String, String), String> {
    if ctx.head_ref_name.is_empty() {
        return Err("no head branch".to_string());
    }
    match (&ctx.head_owner, &ctx.head_repo) {
        (Some(owner), Some(repo)) => Ok((owner.clone(), repo.clone(), ctx.head_ref_name.clone())),
        _ => Err("head repository is gone".to_string()),
    }
}

/// Escape ref names so `#` and `%` cannot change the DELETE target.
/// Slashes remain literal separators within the ref.
fn encode_ref_path(branch: &str) -> String {
    let mut encoded = String::with_capacity(branch.len());
    for byte in branch.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' | b'/' => {
                encoded.push(byte as char);
            }
            _ => encoded.push_str(&format!("%{byte:02X}")),
        }
    }
    encoded
}

fn delete_ref_endpoint(owner: &str, repo: &str, branch: &str) -> String {
    let branch = encode_ref_path(branch);
    format!("repos/{owner}/{repo}/git/refs/heads/{branch}")
}

/// A ref that is already gone is the outcome we wanted. GitHub reports that as
/// 422 "Reference does not exist"; a 404 means something else (a private or
/// deleted fork, a missing scope), so treating it as success would claim a
/// branch was deleted when it still exists.
fn is_ref_already_deleted_error(message: &str) -> bool {
    message.contains("Reference does not exist")
}

/// Keep API failures on one line for the flash message.
fn branch_delete_failure_reason(stderr: &[u8]) -> String {
    String::from_utf8_lossy(stderr)
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("unknown error")
        .to_string()
}

fn delete_head_branch(ctx: &CloseContext) -> ClosePrOutcome {
    let (owner, repo, branch) = match branch_delete_target(ctx) {
        Ok(target) => target,
        Err(reason) => return ClosePrOutcome::BranchKept(reason),
    };
    let endpoint = delete_ref_endpoint(&owner, &repo, &branch);
    match super::http::request(reqwest::Method::DELETE, &endpoint, None) {
        Ok(_) => ClosePrOutcome::BranchDeleted,
        Err(error) => {
            let message = format!("{error:#}");
            if is_ref_already_deleted_error(&message) {
                ClosePrOutcome::BranchDeleted
            } else {
                ClosePrOutcome::BranchKept(branch_delete_failure_reason(message.as_bytes()))
            }
        }
    }
}

#[tracing::instrument(skip_all)]
pub fn close_pr(owner: &str, repo: &str, number: u64) -> Result<ClosePrOutcome> {
    let ctx = fetch_close_context(owner, repo, number)?;
    let node_id = &ctx.node_id;
    let mutation = format!(
        r#"mutation {{ closePullRequest(input: {{pullRequestId: "{node_id}"}}) {{ pullRequest {{ closed }} }} }}"#
    );
    run_graphql_mutation(&mutation)?;
    Ok(delete_head_branch(&ctx))
}

#[tracing::instrument(skip_all)]
pub fn enable_pr_auto_merge(
    owner: &str,
    repo: &str,
    number: u64,
    method: MergeMethod,
    comment: &str,
    include_stack: bool,
) -> Result<AutoMergeActionResult> {
    let node_id = fetch_pull_request_node_id(owner, repo, number)?;
    let mutation = enable_auto_merge_mutation(&node_id, method.graphql_method(), include_stack);
    let outcome = match run_graphql_mutation(&mutation) {
        Ok(()) => AutoMergeActionResult::Enabled,
        Err(err) => {
            let message = format!("{err:#}");
            if workflow_scope_hint(&message).is_some() {
                return Err(anyhow::Error::msg(format_workflow_scope_error(&message)));
            }
            if !is_auto_merge_unavailable_error(&message) {
                return Err(err);
            }
            // Auto-merge can be unavailable even when branch protection permits
            // a direct merge, including when the repository disables auto-merge.
            match merge_pr_now(owner, repo, number, method) {
                Ok(()) => AutoMergeActionResult::MergedInstead,
                Err(merge_err) => {
                    return Err(anyhow::Error::msg(format_auto_merge_fallback_error(
                        &message,
                        &format!("{merge_err:#}"),
                    )));
                }
            }
        }
    };

    let done = match outcome {
        AutoMergeActionResult::Enabled => "Auto-merge enabled",
        AutoMergeActionResult::MergedInstead => "Merged",
    };
    post_merge_comment(owner, repo, number, comment, done)?;
    Ok(outcome)
}

#[tracing::instrument(skip_all)]
pub fn disable_pr_auto_merge(
    owner: &str,
    repo: &str,
    number: u64,
) -> Result<DisableAutoMergeOutcome> {
    let ctx = fetch_disable_auto_merge_context(owner, repo, number)?;
    let include_stack = matches!(ctx.outcome, DisableAutoMergeOutcome::Stack { .. });
    run_graphql_mutation(&disable_auto_merge_mutation(&ctx.node_id, include_stack))?;
    Ok(ctx.outcome)
}

/// Posts the merge comment only once the merge itself landed, so a rejected
/// merge does not leave a comment behind (and does not duplicate it on retry).
/// A blank body is skipped: an untouched textarea still yields newlines, and
/// GitHub rejects a blank comment with 422.
fn post_merge_comment(
    owner: &str,
    repo: &str,
    number: u64,
    comment: &str,
    done: &str,
) -> Result<()> {
    if comment.trim().is_empty() {
        return Ok(());
    }
    post_issue_comment(owner, repo, number, comment).map_err(|err| {
        anyhow::Error::msg(format!("{done}, but the comment failed to post: {err:#}"))
    })
}

#[tracing::instrument(skip_all)]
pub fn merge_pr(
    owner: &str,
    repo: &str,
    number: u64,
    method: MergeMethod,
    comment: &str,
) -> Result<Option<String>> {
    merge_pr_now(owner, repo, number, method)?;
    Ok(post_merge_comment(owner, repo, number, comment, "Merged")
        .err()
        .map(|error| format!("{error:#}")))
}

fn stack_sync_args() -> [&'static str; 2] {
    ["stack", "sync"]
}

fn stack_checkout_args(owner: &str, repo: &str, number: u64) -> Vec<String> {
    vec![
        "stack".to_string(),
        "checkout".to_string(),
        format!("https://github.com/{owner}/{repo}/pull/{number}"),
    ]
}

pub fn checkout_stack_for_pr(
    root: &std::path::Path,
    owner: &str,
    repo: &str,
    number: u64,
) -> Result<()> {
    let output = std::process::Command::new("gh")
        .args(stack_checkout_args(owner, repo, number))
        .current_dir(root)
        .output()
        .context("Failed to spawn gh")?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stdout = String::from_utf8_lossy(&output.stdout);
        let message = if !stderr.is_empty() { stderr } else { stdout };
        anyhow::bail!("Failed to prepare stack sync: {}", message.trim());
    }
    Ok(())
}

pub fn sync_stack(root: &std::path::Path) -> Result<()> {
    let output = std::process::Command::new("gh")
        .args(stack_sync_args())
        .current_dir(root)
        .output()
        .context("Failed to spawn gh")?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stdout = String::from_utf8_lossy(&output.stdout);
        let message = if !stderr.is_empty() { stderr } else { stdout };
        anyhow::bail!("{}", message.trim());
    }
    Ok(())
}

fn merge_pr_now(owner: &str, repo: &str, number: u64, method: MergeMethod) -> Result<()> {
    super::async_merge::merge_pr_now(owner, repo, number, method.api_method()).map_err(|error| {
        let message = format!("{error:#}");
        let hint = workflow_scope_hint(&message).unwrap_or_default();
        anyhow::Error::msg(format!("Merge failed: {message} {hint}"))
    })
}

/// Teams must go in `team_reviewers`; a team slug in `reviewers` makes GitHub
/// reject the whole request as a non-collaborator user.
fn reviewer_request_body(users: &[String], teams: &[String]) -> serde_json::Value {
    let mut body = serde_json::json!({ "reviewers": users });
    if !teams.is_empty() {
        body["team_reviewers"] = serde_json::json!(teams);
    }
    body
}

fn is_not_collaborator_error(msg: &str) -> bool {
    msg.contains("Reviews may only be requested from collaborators")
}

fn post_reviewer_request(
    owner: &str,
    repo: &str,
    number: u64,
    json_body: &serde_json::Value,
) -> Result<()> {
    let endpoint = format!("repos/{owner}/{repo}/pulls/{number}/requested_reviewers");
    super::http::request(reqwest::Method::POST, &endpoint, Some(json_body))?;

    Ok(())
}

#[tracing::instrument(skip_all)]
pub fn request_reviewers(
    owner: &str,
    repo: &str,
    number: u64,
    users: &[String],
    teams: &[String],
) -> Result<String> {
    let first = post_reviewer_request(owner, repo, number, &reviewer_request_body(users, teams));
    let Err(err) = first else {
        return Ok("Review requested".to_string());
    };
    // One non-collaborator (e.g. a reviewer who left the org) rejects the
    // whole batch; retry one by one so the rest still get requested.
    if users.len() + teams.len() < 2 || !is_not_collaborator_error(&format!("{err:#}")) {
        return Err(err);
    }

    let mut results: Vec<(&str, Result<()>)> = Vec::new();
    for user in users {
        let body = reviewer_request_body(std::slice::from_ref(user), &[]);
        results.push((user, post_reviewer_request(owner, repo, number, &body)));
    }
    for team in teams {
        let body = reviewer_request_body(&[], std::slice::from_ref(team));
        results.push((team, post_reviewer_request(owner, repo, number, &body)));
    }
    fallback_outcome(results, err)
}

/// Skip only confirmed non-collaborators; any other per-reviewer failure
/// (network, rate limit) is a real error and outranks partial success —
/// labeling it "non-collaborator" would send the user down the wrong path.
fn fallback_outcome(results: Vec<(&str, Result<()>)>, batch_err: anyhow::Error) -> Result<String> {
    let mut requested = 0usize;
    let mut skipped: Vec<&str> = Vec::new();
    for (name, result) in results {
        match result {
            Ok(()) => requested += 1,
            Err(err) if is_not_collaborator_error(&format!("{err:#}")) => skipped.push(name),
            Err(err) => return Err(err),
        }
    }

    if requested == 0 {
        return Err(batch_err);
    }
    if skipped.is_empty() {
        Ok("Review requested".to_string())
    } else {
        Ok(format!(
            "Review requested (skipped non-collaborators: {})",
            skipped.join(", ")
        ))
    }
}

fn update_branch_endpoint(owner: &str, repo: &str, number: u64) -> String {
    format!("repos/{owner}/{repo}/pulls/{number}/update-branch")
}

#[tracing::instrument(skip_all)]
pub fn update_pr_branch(
    owner: &str,
    repo: &str,
    number: u64,
    expected_head_sha: &str,
) -> Result<()> {
    let endpoint = update_branch_endpoint(owner, repo, number);
    let json_body = serde_json::json!({ "expected_head_sha": expected_head_sha });
    super::http::request(reqwest::Method::PUT, &endpoint, Some(&json_body))?;

    Ok(())
}

#[cfg(test)]
mod tests {
    fn http_fixture(raw: &str) -> reqwest::blocking::Response {
        use std::io::Write;
        let (headers, body) = raw.split_once("\n\n").unwrap();
        let status = headers
            .lines()
            .next()
            .unwrap()
            .replace("HTTP/2.0", "HTTP/1.1");
        let headers = headers.lines().skip(1).collect::<Vec<_>>().join("\r\n");
        let wire = format!(
            "{status}\r\n{headers}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            use std::io::Read;
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(std::time::Duration::from_secs(5)))
                .unwrap();
            let mut headers = Vec::new();
            while !headers.ends_with(b"\r\n\r\n") {
                let mut byte = [0];
                stream.read_exact(&mut byte).unwrap();
                headers.push(byte[0]);
            }
            stream.write_all(wire.as_bytes()).unwrap();
        });
        let response = reqwest::blocking::Client::builder()
            .no_proxy()
            .build()
            .unwrap()
            .get(url)
            .send()
            .unwrap();
        server.join().unwrap();
        response
    }

    use super::*;

    fn etag_page(etag: &str, body: &str) -> SingleEtag {
        SingleEtag::Modified(EtagPage {
            etag: etag.to_string(),
            body: body.to_string(),
            next_url: None,
        })
    }

    #[test]
    fn combined_etag_reports_modified_when_any_endpoint_changed() {
        let result = combine_etag_results(
            Some("a\nb\nc"),
            vec![
                SingleEtag::NotModified,
                etag_page("b2", "[{\"id\":2}]"),
                SingleEtag::NotModified,
            ],
        );
        let EtagCheckResult::Modified(update) = result else {
            panic!("expected a modified etag");
        };
        assert_eq!(update.etag, "a\nb2\nc");
        assert!(update.pages[0].is_none());
        assert_eq!(update.pages[1].as_ref().unwrap().body, "[{\"id\":2}]");
        assert!(update.pages[2].is_none());
    }

    #[test]
    fn combined_etag_is_not_modified_only_when_every_endpoint_is_unchanged() {
        let result = combine_etag_results(
            Some("a\nb"),
            vec![SingleEtag::NotModified, SingleEtag::NotModified],
        );
        assert!(matches!(result, EtagCheckResult::NotModified));
    }

    #[test]
    fn combined_etag_errors_when_any_endpoint_fails_or_shape_mismatches() {
        let failed =
            combine_etag_results(Some("a\nb"), vec![etag_page("a2", "[]"), SingleEtag::Error]);
        assert!(matches!(failed, EtagCheckResult::Error));
        // A 304 without a stored etag for that endpoint cannot be carried forward.
        let mismatched =
            combine_etag_results(None, vec![SingleEtag::NotModified, etag_page("b", "[]")]);
        assert!(matches!(mismatched, EtagCheckResult::Error));
    }

    #[test]
    fn http_headers_expose_etag_body_and_next_link() {
        let raw = "HTTP/2.0 200 OK\nEtag: W/\"abc\"\nLink: <https://api.github.com/next>; rel=\"next\", <https://api.github.com/last>; rel=\"last\"\n\n[{\"id\":1}]";
        let SingleEtag::Modified(page) = parse_single_etag(http_fixture(raw)) else {
            panic!("expected the page");
        };
        assert_eq!(page.etag, "W/\"abc\"");
        assert_eq!(page.body, "[{\"id\":1}]");
        assert_eq!(
            page.next_url.as_deref(),
            Some("https://api.github.com/next")
        );
    }

    #[test]
    fn http_304_is_not_modified() {
        let raw = "HTTP/2.0 304 Not Modified\nEtag: W/\"abc\"\n\n";
        assert!(matches!(
            parse_single_etag(http_fixture(raw)),
            SingleEtag::NotModified
        ));
    }

    #[test]
    fn json_array_pages_are_concatenated() {
        let items = parse_json_array_stream(r#"[{"id":1}][{"id":2},{"id":3}]"#).unwrap();
        let ids: Vec<u64> = items
            .iter()
            .filter_map(|item| item["id"].as_u64())
            .collect();
        assert_eq!(ids, vec![1, 2, 3]);
    }

    #[test]
    fn last_review_commit_sha_uses_the_viewers_newest_review() {
        let reviews = vec![
            serde_json::json!({"user": {"login": "me"}, "commit_id": "aaa"}),
            serde_json::json!({"user": {"login": "other"}, "commit_id": "bbb"}),
            serde_json::json!({"user": {"login": "me"}, "commit_id": "ccc"}),
        ];
        assert_eq!(
            last_review_commit_sha(&reviews, "me").as_deref(),
            Some("ccc")
        );
        assert_eq!(last_review_commit_sha(&reviews, "nobody"), None);
    }

    #[test]
    fn comment_minimization_query_uses_minimizable_nodes_and_escapes_ids() {
        let query = comment_minimization_query(&["first", "second\"id"]);
        assert!(query.contains(r#"nodes(ids: ["first","second\"id"])"#));
        assert!(query.contains("... on Minimizable { isMinimized }"));
    }

    #[test]
    fn comment_minimization_response_matches_node_ids_and_rejects_graphql_errors() {
        let status = parse_comment_minimization(br#"{"data":{"nodes":[{"id":"second","isMinimized":false},null,{"id":"first","isMinimized":true}]}}"#).unwrap();
        assert_eq!(status.get("first"), Some(&true));
        assert_eq!(status.get("second"), Some(&false));
        assert_eq!(status.len(), 2);
        assert!(
            parse_comment_minimization(br#"{"errors":[{"message":"denied"}],"data":{"nodes":[]}}"#)
                .is_err()
        );
        assert!(parse_comment_minimization(br#"{"data":null}"#).is_err());
    }

    #[test]
    fn comment_minimization_keeps_unknown_comments_visible_and_reads_rest_metadata() {
        assert!(!comment_is_minimized(&serde_json::json!({})));
        assert!(!comment_is_minimized(
            &serde_json::json!({"minimized":null})
        ));
        assert!(comment_is_minimized(
            &serde_json::json!({"minimized":{"reason":"outdated"}})
        ));
        assert!(!comment_is_minimized(
            &serde_json::json!({"isMinimized":false,"minimized":{"reason":"outdated"}})
        ));
    }

    #[test]
    fn comment_parsers_preserve_minimization_without_resolving_threads() {
        let body = r#"[{"id":1,"body":"hidden","isMinimized":true},{"id":2,"body":"visible","isMinimized":false}]"#;
        let issue = parse_issue_comments(body).unwrap();
        assert!(issue[0].is_minimized);
        assert!(!issue[1].is_minimized);
        let reviews = parse_review_comments(body).unwrap();
        assert!(reviews[0].is_minimized);
        assert!(!reviews[1].is_minimized);
        let threads = build_comment_threads(body, &HashMap::new()).unwrap();
        let hidden = threads
            .values()
            .flatten()
            .find(|thread| thread.comments[0].id == 1)
            .unwrap();
        assert!(hidden.comments[0].is_minimized);
        assert!(!hidden.is_resolved);
        assert!(!hidden.is_outdated);
    }

    #[test]
    fn parse_review_comments_extracts_commit_id() {
        let body = r#"[
            {"id":10,"user":{"login":"alice"},"state":"APPROVED","body":"","commit_id":"abcdef1234567890","submitted_at":"2026-08-04T01:00:00Z"},
            {"id":11,"user":{"login":"bob"},"state":"DISMISSED","body":"","commit_id":"","submitted_at":"2026-08-04T02:00:00Z"},
            {"id":12,"user":{"login":"carol"},"state":"CHANGES_REQUESTED","body":"fix","submitted_at":"2026-08-04T03:00:00Z"}
        ]"#;
        let reviews = parse_review_comments(body).unwrap();
        assert_eq!(reviews.len(), 3);
        assert_eq!(reviews[0].commit_id.as_deref(), Some("abcdef1234567890"));
        assert_eq!(reviews[1].commit_id, None);
        assert_eq!(reviews[2].commit_id, None);
    }

    #[test]
    fn parse_issue_comments_and_threads_preserve_updated_at() {
        let issue_body = r#"[
            {
                "id": 1,
                "node_id": "IC_1",
                "html_url": "https://example.com/1",
                "user": {"login": "bot"},
                "body": "summary",
                "created_at": "2026-08-04T01:00:00Z",
                "updated_at": "2026-08-04T09:00:00Z"
            }
        ]"#;
        let issue_comments = parse_issue_comments(issue_body).unwrap();
        assert_eq!(issue_comments.len(), 1);
        assert_eq!(issue_comments[0].created_at, "2026-08-04T01:00:00Z");
        assert_eq!(issue_comments[0].updated_at, "2026-08-04T09:00:00Z");

        let thread_body = r#"[
            {
                "id": 10,
                "node_id": "RC_10",
                "html_url": "https://example.com/10",
                "pull_request_review_id": 99,
                "user": {"login": "alice"},
                "body": "edited inline",
                "created_at": "2026-08-04T02:00:00Z",
                "updated_at": "2026-08-04T08:00:00Z",
                "path": "src/lib.rs",
                "line": 12,
                "original_line": 12,
                "side": "RIGHT"
            }
        ]"#;
        let threads = build_comment_threads(thread_body, &HashMap::new()).unwrap();
        let comment = &threads["src/lib.rs"][0].comments[0];
        assert_eq!(comment.created_at, "2026-08-04T02:00:00Z");
        assert_eq!(comment.updated_at, "2026-08-04T08:00:00Z");
    }

    #[test]
    fn merge_pr_comments_replaces_only_the_changed_kind() {
        let existing = vec![
            PrComment {
                is_minimized: false,
                id: Some(1),
                node_id: String::new(),
                html_url: String::new(),
                author: "ann".into(),
                body: "old issue".into(),
                created_at: "1".into(),
                updated_at: String::new(),
                comment_type: PrCommentType::IssueComment,
                review_id: None,
                commit_id: None,
                reactions: HashMap::new(),
            },
            PrComment {
                is_minimized: false,
                id: None,
                node_id: String::new(),
                html_url: String::new(),
                author: "bob".into(),
                body: "approved".into(),
                created_at: "2".into(),
                updated_at: String::new(),
                comment_type: PrCommentType::ReviewSummary("APPROVED".into()),
                review_id: Some(9),
                commit_id: None,
                reactions: HashMap::new(),
            },
        ];
        let issue = vec![PrComment {
            is_minimized: false,
            id: Some(3),
            node_id: String::new(),
            html_url: String::new(),
            author: "cam".into(),
            body: "new issue".into(),
            created_at: "3".into(),
            updated_at: String::new(),
            comment_type: PrCommentType::IssueComment,
            review_id: None,
            commit_id: None,
            reactions: HashMap::new(),
        }];

        let merged = merge_pr_comments(&existing, Some(issue), None).unwrap();

        assert_eq!(merged.len(), 2);
        assert_eq!(merged[0].body, "approved");
        assert_eq!(merged[1].body, "new issue");
    }

    #[test]
    fn comment_watch_endpoints_read_the_newest_review_comment_page() {
        let endpoints = comment_watch_endpoints("acme", "rocket", 5);
        assert!(endpoints[0].contains("pulls/5/comments"));
        assert!(endpoints[0].contains("per_page=100"));
        assert!(endpoints[0].contains("sort=created"));
        assert!(endpoints[0].contains("direction=desc"));
        assert!(endpoints[1].contains("issues/5/comments?per_page=100"));
        assert!(endpoints[2].contains("pulls/5/reviews?per_page=100"));
    }

    #[test]
    fn stored_etag_is_split_per_endpoint_only_when_the_count_matches() {
        assert_eq!(
            split_stored_etag(Some("a\nb"), 2),
            vec![Some("a"), Some("b")]
        );
        assert_eq!(split_stored_etag(Some("a"), 2), vec![None, None]);
        assert_eq!(split_stored_etag(None, 2), vec![None, None]);
    }

    #[test]
    fn reviewer_request_body_splits_teams_from_users() {
        let users = vec!["alice".to_string()];
        let teams = vec!["frontend".to_string()];
        let body = reviewer_request_body(&users, &teams);
        assert_eq!(body["reviewers"], serde_json::json!(["alice"]));
        assert_eq!(body["team_reviewers"], serde_json::json!(["frontend"]));
    }

    #[test]
    fn reviewer_request_body_omits_team_field_when_no_teams() {
        let users = vec!["alice".to_string()];
        let body = reviewer_request_body(&users, &[]);
        assert!(body.get("team_reviewers").is_none());
    }

    const NOT_COLLABORATOR_ERR: &str = "Request reviewers failed: gh: Reviews may only be requested from collaborators. (HTTP 422)";

    #[test]
    fn fallback_outcome_skips_only_confirmed_non_collaborators() {
        let results = vec![
            ("alice", Ok(())),
            ("ghost", Err(anyhow::anyhow!(NOT_COLLABORATOR_ERR))),
        ];
        let outcome = fallback_outcome(results, anyhow::anyhow!("batch failed")).unwrap();
        assert_eq!(
            outcome,
            "Review requested (skipped non-collaborators: ghost)"
        );
    }

    #[test]
    fn fallback_outcome_propagates_unexpected_errors_instead_of_mislabeling() {
        let results = vec![
            ("alice", Ok(())),
            (
                "bob",
                Err(anyhow::anyhow!("gh: API rate limit exceeded (HTTP 403)")),
            ),
        ];
        let err = fallback_outcome(results, anyhow::anyhow!("batch failed")).unwrap_err();
        assert!(format!("{err:#}").contains("rate limit"));
    }

    #[test]
    fn fallback_outcome_returns_original_error_when_nothing_was_requested() {
        let results = vec![("ghost", Err(anyhow::anyhow!(NOT_COLLABORATOR_ERR)))];
        let err = fallback_outcome(results, anyhow::anyhow!("batch failed")).unwrap_err();
        assert!(format!("{err:#}").contains("batch failed"));
    }

    #[test]
    fn fallback_outcome_reports_plain_success_when_all_requests_landed() {
        let results = vec![("alice", Ok(())), ("frontend", Ok(()))];
        let outcome = fallback_outcome(results, anyhow::anyhow!("batch failed")).unwrap();
        assert_eq!(outcome, "Review requested");
    }

    #[test]
    fn not_collaborator_error_is_detected_from_gh_message() {
        assert!(is_not_collaborator_error(
            "Request reviewers failed: gh: Reviews may only be requested from collaborators. \
             One or more of the users or teams you specified is not a collaborator of the \
             acme/rocket repository. (HTTP 422)"
        ));
        assert!(!is_not_collaborator_error(
            "Request reviewers failed: gh: Not Found (HTTP 404)"
        ));
    }

    #[test]
    fn update_branch_endpoint_targets_pull_request() {
        assert_eq!(
            update_branch_endpoint("acme", "rocket", 42),
            "repos/acme/rocket/pulls/42/update-branch"
        );
    }

    #[test]
    fn parse_reactions_extracts_nonzero_counts() {
        let item: serde_json::Value = serde_json::json!({
            "reactions": {
                "+1": 3,
                "-1": 0,
                "laugh": 1,
                "confused": 0,
                "heart": 0,
                "hooray": 0,
                "rocket": 2,
                "eyes": 0,
            }
        });
        let reactions = parse_reactions(&item);
        assert_eq!(reactions.get("+1"), Some(&3));
        assert_eq!(reactions.get("laugh"), Some(&1));
        assert_eq!(reactions.get("rocket"), Some(&2));
        assert!(!reactions.contains_key("-1"));
        assert!(!reactions.contains_key("heart"));
    }

    #[test]
    fn parse_reaction_groups_maps_graphql_content_to_rest_keys() {
        let item: serde_json::Value = serde_json::json!({
            "reactionGroups": [
                {"content": "THUMBS_UP", "reactors": {"totalCount": 2}},
                {"content": "THUMBS_DOWN", "reactors": {"totalCount": 0}},
                {"content": "HEART", "reactors": {"totalCount": 1}},
                {"content": "EYES", "reactors": {"totalCount": 4}},
                {"content": "UNKNOWN", "reactors": {"totalCount": 9}},
            ]
        });
        let reactions = parse_reaction_groups(&item);
        assert_eq!(reactions.len(), 3);
        assert_eq!(reactions.get("+1"), Some(&2));
        assert_eq!(reactions.get("heart"), Some(&1));
        assert_eq!(reactions.get("eyes"), Some(&4));
    }

    #[test]
    fn parse_reactions_empty_when_no_reactions_field() {
        let item: serde_json::Value = serde_json::json!({});
        let reactions = parse_reactions(&item);
        assert!(reactions.is_empty());
    }

    #[test]
    fn build_comment_threads_parses_reactions() {
        let body = serde_json::to_string(&vec![serde_json::json!({
            "id": 1,
            "node_id": "n1",
            "pull_request_review_id": null,
            "user": {"login": "alice"},
            "body": "test",
            "created_at": "2024-01-01",
            "path": "src/main.rs",
            "line": 10,
            "original_line": 10,
            "side": "RIGHT",
            "reactions": {
                "+1": 2,
                "-1": 0,
                "laugh": 0,
                "confused": 0,
                "heart": 1,
                "hooray": 0,
                "rocket": 0,
                "eyes": 0,
            }
        })])
        .unwrap();
        let thread_status = HashMap::new();
        let result = build_comment_threads(&body, &thread_status).unwrap();
        let threads = result.get("src/main.rs").unwrap();
        assert_eq!(threads.len(), 1);
        let comment = &threads[0].comments[0];
        assert_eq!(comment.reactions.get("+1"), Some(&2));
        assert_eq!(comment.reactions.get("heart"), Some(&1));
        assert!(!comment.reactions.contains_key("-1"));
    }

    fn review_comment_item(
        id: u64,
        in_reply_to_id: Option<u64>,
        author: &str,
        body: &str,
        created_at: &str,
    ) -> serde_json::Value {
        let mut item = serde_json::json!({
            "id": id,
            "user": {"login": author},
            "body": body,
            "created_at": created_at,
            "path": "src/main.rs",
            "line": 10,
            "side": "RIGHT"
        });
        if let Some(parent_id) = in_reply_to_id {
            item["in_reply_to_id"] = serde_json::json!(parent_id);
        }
        item
    }

    #[test]
    fn build_comment_threads_orders_descending_api_replies_chronologically() {
        let body = serde_json::to_string(&[
            review_comment_item(3, Some(1), "newer", "later reply", "2026-09-24T13:26:00Z"),
            review_comment_item(2, Some(1), "older", "earlier reply", "2026-09-24T13:16:00Z"),
            review_comment_item(1, None, "root", "root comment", "2026-09-24T13:00:00Z"),
        ])
        .unwrap();

        let result = build_comment_threads(&body, &HashMap::new()).unwrap();
        let threads = result.get("src/main.rs").unwrap();

        assert_eq!(threads.len(), 1);
        assert_eq!(
            threads[0]
                .comments
                .iter()
                .map(|comment| comment.id)
                .collect::<Vec<_>>(),
            vec![1, 2, 3]
        );
    }

    #[test]
    fn build_comment_threads_flattens_reply_chains_independent_of_api_order() {
        let body = serde_json::to_string(&[
            review_comment_item(3, Some(2), "third", "third comment", "2026-09-24T13:20:00Z"),
            review_comment_item(
                2,
                Some(1),
                "second",
                "second comment",
                "2026-09-24T13:10:00Z",
            ),
            review_comment_item(1, None, "root", "root comment", "2026-09-24T13:00:00Z"),
        ])
        .unwrap();

        let result = build_comment_threads(&body, &HashMap::new()).unwrap();
        let threads = result.get("src/main.rs").unwrap();

        assert_eq!(threads.len(), 1);
        assert_eq!(
            threads[0]
                .comments
                .iter()
                .map(|comment| comment.id)
                .collect::<Vec<_>>(),
            vec![1, 2, 3]
        );
    }

    #[test]
    fn graphql_response_accepts_success_json() {
        let stdout = br#"{"data":{"resolveReviewThread":{"thread":{"isResolved":true}}}}"#;
        assert!(super::super::http::validate_graphql_response(stdout).is_ok());
    }

    #[test]
    fn resolve_review_thread_query_uses_thread_payload() {
        let query = resolve_review_thread_query("THREAD_ID");
        assert!(query.contains("thread { isResolved }"));
        assert!(!query.contains("reviewThread"));
    }

    #[test]
    fn unresolve_review_thread_query_uses_thread_payload() {
        let query = unresolve_review_thread_query("THREAD_ID");
        assert!(query.contains("thread { isResolved }"));
        assert!(!query.contains("reviewThread"));
    }

    #[test]
    fn graphql_response_rejects_graphql_errors() {
        let stdout = br#"{"errors":[{"message":"Resource not accessible by integration"}]}"#;
        let err = super::super::http::validate_graphql_response(stdout).unwrap_err();
        assert!(
            err.to_string()
                .contains("Resource not accessible by integration")
        );
    }

    #[test]
    fn enable_auto_merge_mutation_uses_pull_request_id_and_method() {
        let query = enable_auto_merge_mutation("PR_node_123", "SQUASH", false);

        assert!(query.contains(r#"pullRequestId: "PR_node_123""#));
        assert!(query.contains("mergeMethod: SQUASH"));
        assert!(query.contains("enablePullRequestAutoMerge"));
        assert!(!query.contains("includeStack"));
    }

    #[test]
    fn enable_auto_merge_mutation_sets_include_stack_for_stacked_prs() {
        let query = enable_auto_merge_mutation("PR_node_123", "SQUASH", true);

        assert!(query.contains(r#"pullRequestId: "PR_node_123""#));
        assert!(query.contains("mergeMethod: SQUASH"));
        assert!(query.contains("includeStack: true"));
        assert!(query.contains("autoMergeRequest(includeStack: true)"));
    }

    #[test]
    fn disable_auto_merge_mutation_uses_pull_request_id() {
        let query = disable_auto_merge_mutation("PR_node_123", false);

        assert!(query.contains(r#"pullRequestId: "PR_node_123""#));
        assert!(query.contains("disablePullRequestAutoMerge"));
        assert!(!query.contains("mergeMethod"));
        assert!(!query.contains("includeStack"));
    }

    #[test]
    fn disable_auto_merge_mutation_sets_include_stack_for_stack_requests() {
        let query = disable_auto_merge_mutation("PR_node_123", true);

        assert!(query.contains(r#"pullRequestId: "PR_node_123""#));
        assert!(query.contains("disablePullRequestAutoMerge"));
        assert!(query.contains("includeStack: true"));
        assert!(query.contains("autoMergeRequest(includeStack: true)"));
    }

    #[test]
    fn disable_auto_merge_context_reads_covering_stack_pr_number() {
        let query = disable_auto_merge_context_query("owner", "repo", 11);
        assert!(query.contains("autoMergeRequest(includeStack: true)"));

        let stacked = serde_json::json!({
            "data": {
                "repository": {
                    "pullRequest": {
                        "id": "PR_node_11",
                        "stackAutoMergeRequest": {
                            "enabledAt": "2026-11-20T01:44:41Z",
                            "pullRequest": { "number": 12 }
                        }
                    }
                }
            }
        });
        assert_eq!(
            disable_auto_merge_context(&stacked, 11).unwrap(),
            DisableAutoMergeContext {
                node_id: "PR_node_11".to_string(),
                outcome: DisableAutoMergeOutcome::Stack { top_pr_number: 12 },
            }
        );

        let single = serde_json::json!({
            "data": {
                "repository": {
                    "pullRequest": {
                        "id": "PR_node_11",
                        "stackAutoMergeRequest": null
                    }
                }
            }
        });
        assert_eq!(
            disable_auto_merge_context(&single, 11).unwrap(),
            DisableAutoMergeContext {
                node_id: "PR_node_11".to_string(),
                outcome: DisableAutoMergeOutcome::Single,
            }
        );
    }

    #[test]
    fn is_auto_merge_unavailable_error_falls_back_on_github_rejections() {
        assert!(is_auto_merge_unavailable_error(
            "gh api graphql failed: gh: Pull request Pull request is in unstable status"
        ));
        assert!(is_auto_merge_unavailable_error(
            "GitHub GraphQL mutation failed: Pull request Pull request is in clean status"
        ));
        assert!(is_auto_merge_unavailable_error(
            "GitHub GraphQL mutation failed: Auto merge is not allowed for this repository"
        ));
    }

    #[test]
    fn is_auto_merge_unavailable_error_keeps_failures_a_merge_cannot_fix() {
        assert!(!is_auto_merge_unavailable_error(
            "GitHub GraphQL mutation failed: Resource not accessible by integration"
        ));
        assert!(!is_auto_merge_unavailable_error(
            "gh api graphql failed: gh: API rate limit exceeded"
        ));
        assert!(!is_auto_merge_unavailable_error(
            "Failed to get PR node ID: gh: Bad credentials"
        ));
        assert!(!is_auto_merge_unavailable_error(
            "GitHub GraphQL mutation failed: Could not resolve to a node with the global id"
        ));
    }

    #[test]
    fn workflow_scope_failure_is_not_something_an_immediate_merge_can_fix() {
        let message = "gh: Pull request Unable to determine if workflow can be created or updated due to timeout; `workflows` scope may be required.";

        assert!(!is_auto_merge_unavailable_error(message));
        assert!(workflow_scope_hint(message).is_some());
    }

    #[test]
    fn format_workflow_scope_error_tells_the_user_which_scope_to_grant() {
        let msg = format_workflow_scope_error(
            "gh api graphql failed: gh: Pull request Unable to determine if workflow can be created or updated due to timeout; `workflows` scope may be required.",
        );

        assert!(msg.starts_with("Auto-merge"));
        assert!(msg.contains("gh auth refresh -h github.com -s workflow"));
        assert!(msg.contains("due to timeout"));
        assert!(!msg.contains("gh api graphql failed:"));
    }

    #[test]
    fn ordinary_merge_rejections_carry_no_scope_hint() {
        assert!(workflow_scope_hint("Merge failed: required status checks are pending").is_none());
        assert!(workflow_scope_hint("gh: Pull request is in clean status").is_none());
    }

    #[test]
    fn stack_sync_args_delegate_restacking_to_gh_stack() {
        assert_eq!(stack_sync_args(), ["stack", "sync"]);
    }

    #[test]
    fn stack_checkout_args_identify_the_pr_without_number_ambiguity() {
        assert_eq!(
            stack_checkout_args("Sixeight", "rui", 42),
            [
                "stack",
                "checkout",
                "https://github.com/Sixeight/rui/pull/42"
            ]
        );
    }

    #[test]
    fn format_auto_merge_fallback_error_keeps_both_causes() {
        let msg = format_auto_merge_fallback_error(
            "gh api graphql failed: gh: Pull request is in clean status",
            "Merge failed: required status checks are pending",
        );
        assert!(msg.contains("Auto-merge unavailable"));
        assert!(msg.contains("clean status"));
        assert!(msg.contains("required status checks are pending"));
        assert!(!msg.contains("Merge failed:"));
        assert!(!msg.contains("gh api graphql failed:"));
    }

    #[test]
    fn post_merge_comment_skips_blank_bodies() {
        // GitHub rejects a blank comment body with 422; an untouched textarea
        // still yields newlines, so trimming is what keeps the merge from failing.
        assert!(post_merge_comment("o", "r", 1, "", "Merged").is_ok());
        assert!(post_merge_comment("o", "r", 1, "\n\n", "Merged").is_ok());
        assert!(post_merge_comment("o", "r", 1, "   ", "Merged").is_ok());
    }

    #[test]
    fn close_context_query_asks_for_the_head_repository() {
        let query = close_context_query("owner", "repo", 42);

        assert!(query.contains(r#"repository(owner: "owner", name: "repo")"#));
        assert!(query.contains("pullRequest(number: 42)"));
        assert!(query.contains("headRefName"));
        assert!(query.contains("headRepository"));
    }

    #[test]
    fn parse_close_context_reads_the_head_repository_of_a_fork() {
        let stdout = br#"{"data":{"repository":{"pullRequest":{
            "id":"PR_node_1","headRefName":"sixeight/feature",
            "headRepository":{"name":"rui","owner":{"login":"contributor"}}}}}}"#;

        let ctx = parse_close_context(stdout).unwrap();

        assert_eq!(ctx.node_id, "PR_node_1");
        assert_eq!(ctx.head_ref_name, "sixeight/feature");
        assert_eq!(ctx.head_owner.as_deref(), Some("contributor"));
        assert_eq!(ctx.head_repo.as_deref(), Some("rui"));
    }

    #[test]
    fn parse_close_context_tolerates_a_deleted_head_repository() {
        // A fork can be gone by the time the PR is closed. The node ID still
        // has to come back so the close itself can run.
        let stdout = br#"{"data":{"repository":{"pullRequest":{
            "id":"PR_node_1","headRefName":"gone","headRepository":null}}}}"#;

        let ctx = parse_close_context(stdout).unwrap();

        assert_eq!(ctx.node_id, "PR_node_1");
        assert_eq!(ctx.head_owner, None);
        assert_eq!(ctx.head_repo, None);
    }

    #[test]
    fn branch_delete_target_needs_a_branch_and_a_repository() {
        let full = CloseContext {
            node_id: "id".to_string(),
            head_ref_name: "topic".to_string(),
            head_owner: Some("o".to_string()),
            head_repo: Some("r".to_string()),
        };
        assert_eq!(
            branch_delete_target(&full),
            Ok(("o".to_string(), "r".to_string(), "topic".to_string()))
        );

        let no_branch = CloseContext {
            head_ref_name: String::new(),
            ..full.clone()
        };
        assert!(branch_delete_target(&no_branch).is_err());

        let no_repo = CloseContext {
            head_owner: None,
            head_repo: None,
            ..full
        };
        assert!(branch_delete_target(&no_repo).is_err());
    }

    #[test]
    fn delete_ref_endpoint_keeps_slashes_in_the_branch_name() {
        assert_eq!(
            delete_ref_endpoint("owner", "repo", "sixeight/close-pr"),
            "repos/owner/repo/git/refs/heads/sixeight/close-pr"
        );
    }

    #[test]
    fn delete_ref_endpoint_escapes_characters_a_url_would_swallow() {
        // `#` is legal in a ref name and would truncate the URL at the
        // fragment, aiming the DELETE at a different branch.
        assert_eq!(
            delete_ref_endpoint("owner", "repo", "fix/issue#12"),
            "repos/owner/repo/git/refs/heads/fix/issue%2312"
        );
        assert_eq!(
            delete_ref_endpoint("owner", "repo", "a%41b"),
            "repos/owner/repo/git/refs/heads/a%2541b"
        );
    }

    #[test]
    fn a_branch_that_is_already_gone_counts_as_deleted() {
        // GitHub answers a missing ref with 422 "Reference does not exist",
        // not 404. Reporting that as a failure would be noise on every PR
        // whose branch the repository already auto-deleted.
        assert!(is_ref_already_deleted_error(
            "gh: Reference does not exist (HTTP 422)"
        ));
        // A 404 is *not* proof the branch is gone — a private or deleted fork
        // and a missing scope both answer 404. Claiming "branch deleted" there
        // would be the one failure the user never double-checks.
        assert!(!is_ref_already_deleted_error("gh: Not Found (HTTP 404)"));
        assert!(!is_ref_already_deleted_error(
            "gh: Must have admin rights to Repository. (HTTP 403)"
        ));
        assert!(!is_ref_already_deleted_error(
            "gh: API rate limit exceeded (HTTP 403)"
        ));
    }

    #[test]
    fn branch_delete_failure_reason_stays_on_one_line() {
        assert_eq!(
            branch_delete_failure_reason(b"\ngh: Must have admin rights\nsee docs\n"),
            "gh: Must have admin rights"
        );
        assert_eq!(branch_delete_failure_reason(b"   \n"), "unknown error");
        assert_eq!(branch_delete_failure_reason(b""), "unknown error");
    }

    fn close_context_fixture() -> CloseContext {
        CloseContext {
            node_id: "PR_node_1".to_string(),
            head_ref_name: "topic".to_string(),
            head_owner: Some("owner".to_string()),
            head_repo: Some("repo".to_string()),
        }
    }

    #[test]
    fn encode_ref_path_escapes_every_byte_a_url_parser_would_reinterpret() {
        // Each of these is legal in a git ref name and each one changes what
        // the request targets if it reaches the URL raw: `#` starts a
        // fragment, `?` a query, `&` a second parameter, `%` an escape, `+`
        // a space in a form-encoded path.
        assert_eq!(encode_ref_path("a#b"), "a%23b");
        assert_eq!(encode_ref_path("a?b"), "a%3Fb");
        assert_eq!(encode_ref_path("a&b"), "a%26b");
        assert_eq!(encode_ref_path("a%b"), "a%25b");
        assert_eq!(encode_ref_path("a+b"), "a%2Bb");
        assert_eq!(encode_ref_path("a b"), "a%20b");
        assert_eq!(encode_ref_path("a=b"), "a%3Db");
        assert_eq!(encode_ref_path("a;b"), "a%3Bb");
        // Unreserved characters and the ref's own separators stay literal, or
        // the endpoint would name a branch that does not exist.
        assert_eq!(encode_ref_path("A-z0.9_~/x"), "A-z0.9_~/x");
    }

    #[test]
    fn encode_ref_path_escapes_a_multibyte_branch_one_byte_at_a_time() {
        // Percent-encoding is defined over bytes; encoding a `char` would
        // produce something GitHub cannot decode back to the ref.
        assert_eq!(encode_ref_path("機能"), "%E6%A9%9F%E8%83%BD");
        assert_eq!(
            encode_ref_path("feat/日本語"),
            "feat/%E6%97%A5%E6%9C%AC%E8%AA%9E"
        );
        assert_eq!(encode_ref_path("émoji-🚀"), "%C3%A9moji-%F0%9F%9A%80");

        // Round-tripping is the property that matters: decoding the escaped
        // path has to give the original ref back.
        for branch in ["機能", "feat/日本語", "émoji-🚀", "a#b", "a%41b"] {
            let encoded = encode_ref_path(branch);
            let mut decoded = Vec::new();
            let bytes = encoded.as_bytes();
            let mut i = 0;
            while i < bytes.len() {
                if bytes[i] == b'%' {
                    let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap();
                    decoded.push(u8::from_str_radix(hex, 16).unwrap());
                    i += 3;
                } else {
                    decoded.push(bytes[i]);
                    i += 1;
                }
            }
            assert_eq!(String::from_utf8(decoded).unwrap(), branch);
        }
    }

    #[test]
    fn an_empty_branch_never_reaches_the_delete_endpoint() {
        // `repos/o/r/git/refs/heads/` is the *collection* endpoint, so an
        // empty ref must be rejected before the URL is built rather than
        // relying on the server to say no.
        assert_eq!(encode_ref_path(""), "");
        let headless = CloseContext {
            head_ref_name: String::new(),
            ..close_context_fixture()
        };
        assert!(branch_delete_target(&headless).is_err());
        assert!(matches!(
            delete_head_branch(&headless),
            ClosePrOutcome::BranchKept(_)
        ));
    }

    #[test]
    fn delete_ref_endpoint_keeps_odd_slashing_verbatim() {
        // Slashes are structure, not data, so nothing collapses or trims them:
        // the endpoint has to name exactly the ref git holds.
        assert_eq!(
            delete_ref_endpoint("o", "r", "a//b"),
            "repos/o/r/git/refs/heads/a//b"
        );
        assert_eq!(
            delete_ref_endpoint("o", "r", "/lead"),
            "repos/o/r/git/refs/heads//lead"
        );
        assert_eq!(
            delete_ref_endpoint("o", "r", "trail/"),
            "repos/o/r/git/refs/heads/trail/"
        );
    }

    #[test]
    fn parse_close_context_refuses_a_response_that_names_no_pull_request() {
        // Every one of these has to fail loudly: without a node ID there is
        // nothing to close, and silently continuing would attempt a deletion
        // for a PR that was never closed.
        assert!(parse_close_context(br#"{}"#).is_err());
        assert!(parse_close_context(br#"{"data":null}"#).is_err());
        assert!(parse_close_context(br#"{"data":{"repository":null}}"#).is_err());
        assert!(parse_close_context(br#"{"data":{"repository":{"pullRequest":null}}}"#).is_err());
        assert!(
            parse_close_context(
                br#"{"data":{"repository":{"pullRequest":{"headRefName":"topic"}}}}"#
            )
            .is_err()
        );
        // A GraphQL error payload carries `data: null` alongside `errors`.
        assert!(
            parse_close_context(br#"{"data":null,"errors":[{"message":"Could not resolve"}]}"#)
                .is_err()
        );
        assert!(parse_close_context(b"").is_err());
        assert!(parse_close_context(b"not json").is_err());
    }

    #[test]
    fn a_head_repository_with_no_owner_is_treated_as_gone() {
        // GraphQL can answer with the repository node present but its owner
        // null. Taking only the name and falling back to the base repo's owner
        // would aim the DELETE at a same-named branch someone else owns.
        let stdout = br#"{"data":{"repository":{"pullRequest":{
            "id":"PR_node_1","headRefName":"topic",
            "headRepository":{"name":"rui","owner":null}}}}}"#;

        let ctx = parse_close_context(stdout).unwrap();

        assert_eq!(ctx.head_owner, None);
        assert_eq!(ctx.head_repo.as_deref(), Some("rui"));
        assert!(branch_delete_target(&ctx).is_err());
    }

    #[test]
    fn a_missing_head_ref_name_is_not_mistaken_for_a_branch() {
        let stdout = br#"{"data":{"repository":{"pullRequest":{
            "id":"PR_node_1","headRepository":{"name":"rui","owner":{"login":"o"}}}}}}"#;

        let ctx = parse_close_context(stdout).unwrap();

        assert_eq!(ctx.head_ref_name, "");
        assert_eq!(
            branch_delete_target(&ctx),
            Err("no head branch".to_string())
        );
    }

    #[test]
    fn branch_delete_target_refuses_a_half_known_head_repository() {
        // Half a coordinate is not a coordinate: filling the missing half from
        // the base repo would delete the wrong branch.
        let owner_only = CloseContext {
            head_repo: None,
            ..close_context_fixture()
        };
        assert!(branch_delete_target(&owner_only).is_err());

        let repo_only = CloseContext {
            head_owner: None,
            ..close_context_fixture()
        };
        assert!(branch_delete_target(&repo_only).is_err());
    }

    #[test]
    fn only_a_missing_reference_counts_as_already_deleted() {
        // Blank stderr proves nothing, so it must not be read as success.
        assert!(!is_ref_already_deleted_error(""));
        assert!(!is_ref_already_deleted_error("   "));
        assert!(!is_ref_already_deleted_error("\n\t "));
        // Neither does a message that merely mentions a reference.
        assert!(!is_ref_already_deleted_error(
            "gh: Reference update failed (HTTP 422)"
        ));
        assert!(!is_ref_already_deleted_error(
            "gh: Required status check does not exist (HTTP 422)"
        ));
        // The real 422 body embeds the message inside JSON.
        assert!(is_ref_already_deleted_error(
            r#"{"message":"Reference does not exist","documentation_url":"..."}"#
        ));
    }

    #[test]
    fn branch_delete_failure_reason_survives_bytes_that_are_not_utf8() {
        // `gh` stderr is whatever the remote sent; a decode panic here would
        // lose an already-successful close behind a crash.
        let reason = branch_delete_failure_reason(b"\xff\xfegh: boom\nsecond line");
        assert!(reason.contains("gh: boom"), "reason was {reason:?}");
        assert!(!reason.contains('\n'));

        let only_garbage = branch_delete_failure_reason(&[0xff, 0xfe, 0xfd]);
        assert!(!only_garbage.is_empty());
        assert!(!only_garbage.contains('\n'));
    }

    #[test]
    fn branch_delete_failure_reason_strips_carriage_returns_and_leading_blanks() {
        assert_eq!(
            branch_delete_failure_reason(b"\r\n  \r\ngh: Must have admin rights\r\nsee docs\r\n"),
            "gh: Must have admin rights"
        );
        assert!(!branch_delete_failure_reason(b"\r\n\r\n").contains('\r'));
    }

    #[test]
    fn pull_request_reaction_uses_issue_reactions_endpoint() {
        assert_eq!(
            reaction_endpoint("owner", "repo", &ReactionTarget::PullRequest(42)),
            "repos/owner/repo/issues/42/reactions"
        );
    }
}

#[cfg(test)]
fn parse_comment_minimization(body: &[u8]) -> Result<HashMap<String, bool>> {
    comment_minimization(
        &serde_json::from_slice(body).context("Failed to parse comment minimization")?,
    )
}

#[cfg(test)]
fn parse_close_context(stdout: &[u8]) -> Result<CloseContext> {
    close_context(&serde_json::from_slice(stdout)?)
}
