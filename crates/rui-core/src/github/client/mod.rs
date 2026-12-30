mod async_merge;
mod cache;
mod checks;
mod code_owners;
mod comments;
mod commits;
mod diff;
mod fetch;
mod gitattributes;
mod graphql;
mod history;
mod http;
mod labels;
mod media;
mod pr_titles;

pub(crate) use cache::pr_cache_path;
pub use cache::{
    PrCache, load_muted_prs, load_pr_cache, load_pr_groups, save_muted_prs, save_pr_cache,
    save_pr_groups,
};
pub use checks::{
    CheckSummaryPage, CheckSummaryQuery, ChecksKey, ChecksRefresh, ChecksUpdate,
    fetch_check_annotations, fetch_check_summaries, fetch_checks, fetch_ci_log,
    refresh_checks_with_rate_limit, rerun_ci, rerun_failed_ci,
};
pub use checks::{apply_checks_update, parse_github_timestamp_unix_seconds};
pub use code_owners::fetch_code_owner_groups;
pub use comments::{
    AutoMergeActionResult, ClosePrOutcome, CommentRefresh, DisableAutoMergeOutcome,
    EtagCheckResult, EtagUpdate, add_reaction, check_etags, checkout_stack_for_pr, close_pr,
    comment_watch_endpoints, comments_from_etag_pages, disable_pr_auto_merge, enable_pr_auto_merge,
    mark_file_viewed, merge_pr, minimize_comment, post_issue_comment, post_line_comment,
    post_reply_comment, request_reviewers, resolve_review_thread, submit_review, sync_stack,
    toggle_pr_draft, unmark_file_viewed, unresolve_review_thread, update_pr_branch,
};
pub use commits::{fetch_after_post, fetch_all_diff_data, fetch_compare_files};
pub use diff::{fetch_diff_files, fetch_raw_diff};
pub use fetch::{
    PrListFetch, RateLimit, fetch_closed_pr_numbers, fetch_pr_details, fetch_pr_merged,
    fetch_review_requests_with_cache, fetch_single_pr, fetch_unresolved_review_thread_counts,
};
#[allow(unused_imports)]
pub use gitattributes::fetch_generated_patterns;
pub(crate) use gitattributes::parse_linguist_patterns;
pub use gitattributes::{
    fetch_linguist_patterns, is_documentation_by_attrs, is_generated_by_attrs, is_generated_path,
};
pub use labels::{fetch_repo_labels, set_pr_labels};
pub use media::{RemoteMedia, fetch_blob_content, fetch_remote_media};
pub use pr_titles::fetch_pr_titles;

use std::collections::HashMap;
use std::sync::{Arc, OnceLock};

use crate::types::{CommentThread, DiffFile, PrComment, PrCommit};
use anyhow::{Context, Result};

pub struct DiffData {
    pub files: Vec<DiffFile>,
    pub viewed: Option<(String, HashMap<String, bool>)>,
    pub generated_patterns: Vec<(String, bool)>,
    pub documentation_patterns: Vec<(String, bool)>,
    pub comments: HashMap<String, Vec<CommentThread>>,
    pub pr_comments: Vec<PrComment>,
    pub pr_body: Option<String>,
    pub pr_reactions: Option<HashMap<String, u64>>,
    pub head_sha: String,
    pub base_sha: String,
    pub head_ref_name: String,
    pub base_ref_name: String,
    pub additions: u64,
    pub deletions: u64,
    pub changed_files: u64,
    pub commits: Vec<PrCommit>,
    pub last_review_sha: Option<String>,
    pub comment_etag: Option<String>,
}

pub(super) fn parse_hex_color(hex: &str) -> Option<(u8, u8, u8)> {
    let hex = hex.trim_start_matches('#');
    if hex.len() == 6
        && hex.is_ascii()
        && let (Ok(r), Ok(g), Ok(b)) = (
            u8::from_str_radix(&hex[0..2], 16),
            u8::from_str_radix(&hex[2..4], 16),
            u8::from_str_radix(&hex[4..6], 16),
        )
    {
        return Some((r, g, b));
    }
    None
}

static CACHED_USERNAME: OnceLock<Arc<str>> = OnceLock::new();

pub(super) fn cache_username(username: &str) {
    if !username.is_empty() {
        let _ = CACHED_USERNAME.set(Arc::from(username));
    }
}

pub fn get_username() -> Result<Arc<str>> {
    if let Some(username) = CACHED_USERNAME.get() {
        return Ok(Arc::clone(username));
    }

    let body = http::request(reqwest::Method::GET, "user", None)
        .context("Failed to get GitHub username")?;
    let user: serde_json::Value = serde_json::from_slice(&body)?;
    let username: Arc<str> = user["login"]
        .as_str()
        .context("GitHub username missing")?
        .into();
    CACHED_USERNAME.set(Arc::clone(&username)).ok();
    Ok(username)
}

use std::collections::HashSet;

static CACHED_USER_TEAMS: OnceLock<HashSet<String>> = OnceLock::new();

/// Fetch the team slugs the current user belongs to in the given org.
/// Returns an empty set for personal repos or on API failure.
pub fn get_user_teams(org: &str) -> &'static HashSet<String> {
    let username = match get_username() {
        Ok(username) => username,
        Err(_) => return EMPTY_TEAMS.get_or_init(HashSet::new),
    };
    get_user_teams_for(org, &username)
}

pub(super) fn get_user_teams_for(org: &str, username: &str) -> &'static HashSet<String> {
    CACHED_USER_TEAMS.get_or_init(|| {
        let query = format!(
            r#"query {{ organization(login: "{org}") {{ teams(first: 100, userLogins: ["{username}"]) {{ nodes {{ slug }} }} }} }}"#
        );
        let output = match http::graphql_query(&query) {
            Ok(body) => body,
            Err(_) => return HashSet::new(),
        };
        let json = output;
        json["data"]["organization"]["teams"]["nodes"]
            .as_array()
            .map(|arr| {
                arr.iter()
                    .filter_map(|t| t["slug"].as_str().map(|s| s.to_string()))
                    .collect()
            })
            .unwrap_or_default()
    })
}

static EMPTY_TEAMS: OnceLock<HashSet<String>> = OnceLock::new();

/// Get cached user teams (must call get_user_teams first to populate).
/// Returns empty set if not yet populated.
pub(super) fn get_user_teams_cached() -> &'static HashSet<String> {
    CACHED_USER_TEAMS
        .get()
        .unwrap_or_else(|| EMPTY_TEAMS.get_or_init(HashSet::new))
}

/// GraphQL bot logins lack the "[bot]" suffix REST uses, so `__typename` is
/// the reliable signal; the suffix check covers REST-shaped data.
pub(super) fn is_bot_reviewer(node: &serde_json::Value, login: &str) -> bool {
    node["__typename"].as_str() == Some("Bot") || login.ends_with("[bot]")
}

/// Team nodes carry `slug` instead of `login`; the slug fallback covers
/// responses missing `__typename`.
pub(super) fn is_team_reviewer(node: &serde_json::Value) -> bool {
    node["__typename"].as_str() == Some("Team") || node["slug"].as_str().is_some()
}

/// Check if any of the review request nodes match the given username or team slugs.
pub(super) fn is_review_requested(
    review_request_nodes: &[serde_json::Value],
    username: &str,
    team_slugs: &HashSet<String>,
) -> bool {
    review_request_nodes.iter().any(|r| {
        let reviewer = &r["requestedReviewer"];
        if reviewer["login"].as_str() == Some(username) {
            return true;
        }
        if let Some(slug) = reviewer["slug"].as_str() {
            return team_slugs.contains(slug);
        }
        false
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_hex_color_rejects_multibyte_input_without_panicking() {
        assert_eq!(parse_hex_color("ああ"), None);
        assert_eq!(parse_hex_color("#a1b2c3"), Some((0xa1, 0xb2, 0xc3)));
    }

    #[test]
    fn is_review_requested_matches_user_login() {
        let nodes: Vec<serde_json::Value> =
            serde_json::from_str(r#"[{"requestedReviewer": {"login": "alice"}}]"#).unwrap();
        assert!(is_review_requested(&nodes, "alice", &HashSet::new()));
        assert!(!is_review_requested(&nodes, "bob", &HashSet::new()));
    }

    #[test]
    fn is_review_requested_matches_team_slug() {
        let nodes: Vec<serde_json::Value> =
            serde_json::from_str(r#"[{"requestedReviewer": {"slug": "backend"}}]"#).unwrap();
        let teams: HashSet<String> = ["backend".to_string()].into();
        assert!(is_review_requested(&nodes, "alice", &teams));
        assert!(!is_review_requested(&nodes, "alice", &HashSet::new()));
    }

    #[test]
    fn is_review_requested_mixed_user_and_team() {
        let nodes: Vec<serde_json::Value> = serde_json::from_str(
            r#"[{"requestedReviewer": {"login": "bob"}}, {"requestedReviewer": {"slug": "frontend"}}]"#
        ).unwrap();
        let teams: HashSet<String> = ["backend".to_string()].into();
        // bob matches by login
        assert!(is_review_requested(&nodes, "bob", &teams));
        // alice is not requested by login, but frontend not in teams
        assert!(!is_review_requested(&nodes, "alice", &teams));
        // alice with frontend team
        let teams2: HashSet<String> = ["frontend".to_string()].into();
        assert!(is_review_requested(&nodes, "alice", &teams2));
    }

    #[test]
    fn is_review_requested_empty_nodes() {
        assert!(!is_review_requested(&[], "alice", &HashSet::new()));
    }
}
