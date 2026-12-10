use anyhow::{Context, Result};
use std::collections::HashMap;

use super::DiffData;
use super::comments::{build_comment_threads, comment_watch_endpoints, fetch_pr_comments};
use super::fetch::fetch_pr_metadata;
use crate::types::DiffFile;

fn comment_threads_or_empty(
    body: &str,
    thread_status: &HashMap<u64, (String, bool, bool)>,
) -> HashMap<String, Vec<crate::types::CommentThread>> {
    build_comment_threads(body, thread_status).unwrap_or_else(|e| {
        tracing::warn!("build_comment_threads failed: {e:#}");
        HashMap::new()
    })
}

#[tracing::instrument(skip_all)]
pub fn fetch_pr_commits(
    owner: &str,
    repo: &str,
    number: u64,
) -> Result<Vec<crate::types::PrCommit>> {
    let endpoint = format!("repos/{owner}/{repo}/pulls/{number}/commits");
    let items = super::http::array_pages(&endpoint).context("Failed to fetch PR commits")?;

    let mut commits = Vec::new();
    for item in items {
        let sha = item["sha"].as_str().unwrap_or("").to_string();
        let short_sha = sha.get(..7).unwrap_or(&sha).to_string();
        let message = item["commit"]["message"].as_str().unwrap_or("");
        let message_headline = message.lines().next().unwrap_or("").to_string();
        let author_login = item["author"]["login"].as_str().unwrap_or("");
        let commit_author = item["commit"]["author"]["name"].as_str().unwrap_or("");
        let author = if author_login.is_empty() {
            commit_author.to_string()
        } else {
            author_login.to_string()
        };
        let committed_at = item["commit"]["author"]["date"]
            .as_str()
            .unwrap_or("")
            .to_string();
        commits.push(crate::types::PrCommit {
            sha,
            short_sha,
            message_headline,
            author,
            committed_at,
        });
    }

    Ok(commits)
}

#[tracing::instrument(skip_all)]
pub fn fetch_compare_files(
    owner: &str,
    repo: &str,
    base: &str,
    head: &str,
) -> Result<Vec<DiffFile>> {
    let endpoint = format!("repos/{owner}/{repo}/compare/{base}...{head}");
    let output = super::http::request(reqwest::Method::GET, &endpoint, None)?;

    let body = String::from_utf8(output)?;
    let json: serde_json::Value =
        super::http::parse_json(&body).context("Failed to parse compare response")?;

    let mut diff_files = Vec::new();
    if let Some(files) = json["files"].as_array() {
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
    }

    Ok(diff_files)
}

fn comment_etag(
    review: Option<&str>,
    issue: Option<&str>,
    reviews: Option<&str>,
) -> Option<String> {
    match (review, issue, reviews) {
        (Some(review), Some(issue), Some(reviews)) => Some(format!("{review}\n{issue}\n{reviews}")),
        _ => None,
    }
}

#[tracing::instrument(skip_all)]
pub fn fetch_all_diff_data(
    owner: &str,
    repo: &str,
    number: u64,
    need_files: bool,
) -> Result<DiffData> {
    std::thread::scope(|s| {
        let h_files = need_files.then(|| {
            let owner = owner.to_string();
            let repo = repo.to_string();
            s.spawn(crate::telemetry::with_current_context(
                "fetch_diff_files",
                move || {
                    crate::pipeline::github_diff_pipeline::run_default_github_pr_diff_pipeline(
                        crate::pipeline::model::GitHubPrFilesRequest {
                            owner,
                            repo,
                            number,
                            auto_generated: Vec::new(),
                            test_patterns: Vec::new(),
                        },
                        &crate::pipeline::model::PipelineContext::default(),
                    )
                },
            ))
        });
        let h_metadata = s.spawn(crate::telemetry::with_current_context(
            "fetch_pr_metadata",
            || fetch_pr_metadata(owner, repo, number),
        ));
        let h_pr_comments = s.spawn(crate::telemetry::with_current_context(
            "fetch_pr_comments",
            || fetch_pr_comments(owner, repo, number).unwrap_or_default(),
        ));
        let h_commits = s.spawn(crate::telemetry::with_current_context(
            "fetch_pr_commits",
            || fetch_pr_commits(owner, repo, number).unwrap_or_default(),
        ));
        let h_rest_comments = s.spawn(crate::telemetry::with_current_context(
            "fetch_rest_comments",
            || {
                let endpoint = comment_watch_endpoints(owner, repo, number)[0].clone();
                super::comments::fetch_comment_array(&endpoint).ok()
            },
        ));
        let (files, gen_patterns, documentation_patterns) = match h_files {
            Some(h) => {
                let prepared = h
                    .join()
                    .map_err(|_| anyhow::anyhow!("diff files worker panicked"))??;
                (
                    prepared.files,
                    prepared.generated_patterns,
                    prepared.documentation_patterns,
                )
            }
            None => (Vec::new(), Vec::new(), Vec::new()),
        };

        let metadata = h_metadata
            .join()
            .map_err(|_| anyhow::anyhow!("PR metadata worker panicked"))?;
        let pr_comments = h_pr_comments
            .join()
            .map_err(|_| anyhow::anyhow!("PR comments worker panicked"))?;
        let commits = h_commits
            .join()
            .map_err(|_| anyhow::anyhow!("commits worker panicked"))?;
        let rest_comments = h_rest_comments
            .join()
            .map_err(|_| anyhow::anyhow!("REST comments worker panicked"))?;
        let review_etag = rest_comments.as_ref().and_then(|page| page.etag.clone());
        let rest_comments_body = rest_comments.map(|page| page.body);
        let last_review_sha = pr_comments.last_review_sha.clone();
        let comment_etag = comment_etag(
            review_etag.as_deref(),
            pr_comments.issue_etag.as_deref(),
            pr_comments.reviews_etag.as_deref(),
        );
        let pr_comments = pr_comments.comments;
        let metadata = metadata.ok();
        let no_thread_status = HashMap::new();
        let thread_status = metadata
            .as_ref()
            .map_or(&no_thread_status, |m| &m.thread_status);
        let comments = rest_comments_body
            .map(|body| comment_threads_or_empty(&body, thread_status))
            .unwrap_or_default();
        let fetched = metadata.is_some();
        let metadata = metadata.unwrap_or_default();

        Ok(DiffData {
            files,
            viewed: fetched.then_some((metadata.node_id, metadata.viewed)),
            generated_patterns: gen_patterns,
            documentation_patterns,
            comments,
            pr_comments,
            pr_body: fetched.then_some(metadata.body),
            pr_reactions: fetched.then_some(metadata.reactions),
            head_sha: metadata.head_sha,
            base_sha: metadata.base_sha,
            head_ref_name: metadata.head_ref_name,
            base_ref_name: metadata.base_ref_name,
            additions: metadata.additions,
            deletions: metadata.deletions,
            changed_files: metadata.changed_files,
            commits,
            last_review_sha,
            comment_etag,
        })
    })
}

#[tracing::instrument(skip_all)]
pub fn fetch_after_post(owner: &str, repo: &str, number: u64) -> Result<DiffData> {
    std::thread::scope(|s| {
        let h_metadata = s.spawn(crate::telemetry::with_current_context(
            "fetch_pr_metadata",
            || fetch_pr_metadata(owner, repo, number),
        ));
        let h_rest_comments = s.spawn(crate::telemetry::with_current_context(
            "fetch_rest_comments",
            || {
                let endpoint = comment_watch_endpoints(owner, repo, number)[0].clone();
                super::comments::fetch_comment_array(&endpoint).ok()
            },
        ));
        let h_pr_comments = s.spawn(crate::telemetry::with_current_context(
            "fetch_pr_comments",
            || fetch_pr_comments(owner, repo, number).unwrap_or_default(),
        ));

        let metadata = h_metadata
            .join()
            .map_err(|_| anyhow::anyhow!("PR metadata worker panicked"))?;
        let rest_comments = h_rest_comments
            .join()
            .map_err(|_| anyhow::anyhow!("REST comments worker panicked"))?;
        let pr_comment_fetch = h_pr_comments
            .join()
            .map_err(|_| anyhow::anyhow!("PR comments worker panicked"))?;
        let review_etag = rest_comments.as_ref().and_then(|page| page.etag.clone());
        let rest_comments_body = rest_comments.map(|page| page.body);
        let comment_etag = comment_etag(
            review_etag.as_deref(),
            pr_comment_fetch.issue_etag.as_deref(),
            pr_comment_fetch.reviews_etag.as_deref(),
        );
        let last_review_sha = pr_comment_fetch.last_review_sha;
        let pr_comments = pr_comment_fetch.comments;

        let metadata = metadata.ok();
        let no_thread_status = HashMap::new();
        let thread_status = metadata
            .as_ref()
            .map_or(&no_thread_status, |m| &m.thread_status);
        let comments = rest_comments_body
            .map(|body| comment_threads_or_empty(&body, thread_status))
            .unwrap_or_default();
        let fetched = metadata.is_some();
        let metadata = metadata.unwrap_or_default();

        Ok(DiffData {
            files: Vec::new(),
            viewed: fetched.then_some((metadata.node_id, metadata.viewed)),
            generated_patterns: Vec::new(),
            documentation_patterns: Vec::new(),
            comments,
            pr_comments,
            pr_body: fetched.then_some(metadata.body),
            pr_reactions: fetched.then_some(metadata.reactions),
            head_sha: metadata.head_sha,
            base_sha: metadata.base_sha,
            head_ref_name: metadata.head_ref_name,
            base_ref_name: metadata.base_ref_name,
            additions: metadata.additions,
            deletions: metadata.deletions,
            changed_files: metadata.changed_files,
            commits: Vec::new(),
            last_review_sha,
            comment_etag,
        })
    })
}

#[cfg(test)]
mod tests {
    use super::comment_threads_or_empty;
    use std::collections::HashMap;

    #[test]
    fn comment_threads_or_empty_returns_empty_on_invalid_json() {
        let comments = comment_threads_or_empty("not json", &HashMap::new());
        assert!(comments.is_empty());
    }
}
