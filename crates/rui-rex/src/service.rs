use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context, Result, anyhow, bail};
use rui_core::diff_analysis::lockfile::LockFileSummary;
use rui_core::github::client::{
    fetch_all_diff_data, fetch_review_requests_with_cache, fetch_single_pr, mark_file_viewed,
    post_issue_comment, post_line_comment, post_reply_comment, resolve_review_thread,
    submit_review, unmark_file_viewed, unresolve_review_thread,
};
use rui_core::local::{
    LocalDiffMode, LocalRepo, current_branch, current_commit, default_base_branch,
    detect_local_git_repo_at, detect_local_repo_at, local_mode_diff_base, merge_base,
};
use rui_core::markdown_preview::{is_markdown_path, resolve_markdown_preview_content};
use rui_core::moved::detect_moved_code;
use rui_core::pipeline::ci::CiAnnotationMap;
use rui_core::pipeline::default_pipeline::{
    AnnotationInput, run_default_annotation_pipeline_borrowed,
};
use rui_core::pipeline::local_diff_pipeline::run_default_local_diff_pipeline;
use rui_core::pipeline::model::{LocalDiffRequest, PipelineContext};
use rui_core::pipeline::preprocess::preprocess_hunks;
use rui_core::pipeline::substitution::detect_pr_substitutions;
use rui_core::pipeline::types::{AnnotatedLineKind, LineImportance};
use rui_core::types::{
    ChecksState, CommentThread, DiffFile, PrComment, PrCommentType, PrListScope, PullRequest,
    ReviewState, format_datetime,
};

use crate::protocol::{
    ActionResponse, BlockCommentThread, BlockDiffFile, BlockDiffLine, BlockPairedBlock,
    BlockPrComment, BlockPrSummary, BlockReviewComment, DiffDocumentResponse, PrDiffHeader,
    PrListResponse, RepoInfoResponse, RepoSummary,
};
use crate::render::{FileHighlighter, render_markdown_lines};

const MIN_MOVED_BLOCK_SIZE: usize = 3;

fn pipeline_context() -> PipelineContext {
    let analyzer = Arc::new(rui_tree_sitter::LanguageRegistry::with_builtins());
    PipelineContext::with_source_analyzer(analyzer)
}

fn resolve_dir(dir: Option<&Path>) -> Result<PathBuf> {
    match dir {
        Some(path) => Ok(path.to_path_buf()),
        None => std::env::current_dir().context("Failed to determine current working directory"),
    }
}

pub fn repo_info(dir: Option<&Path>) -> Result<RepoInfoResponse> {
    let dir = resolve_dir(dir)?;
    let local = detect_local_git_repo_at(&dir)?
        .ok_or_else(|| anyhow!("No git repository found at {}", dir.display()))?;
    let has_github_remote = detect_local_repo_at(&dir)?.is_some();
    let branch = current_branch(&local.root).unwrap_or_else(|_| "HEAD".to_string());
    let default_base = default_base_branch(&local.root).unwrap_or_else(|_| branch.clone());

    Ok(RepoInfoResponse {
        root: local.root.display().to_string(),
        owner: local.owner,
        repo: local.repo,
        has_github_remote,
        branch,
        default_base,
    })
}

pub fn resolve_github_repo(
    dir: Option<&Path>,
    owner: Option<&str>,
    repo: Option<&str>,
) -> Result<(String, String, Option<PathBuf>)> {
    if let (Some(owner), Some(repo)) = (owner, repo) {
        let root = dir
            .and_then(|d| detect_local_git_repo_at(d).ok().flatten())
            .map(|r| r.root);
        return Ok((owner.to_string(), repo.to_string(), root));
    }
    let dir = resolve_dir(dir)?;
    let local = detect_local_repo_at(&dir)?.ok_or_else(|| {
        anyhow!(
            "No GitHub repository detected at {} (pass --owner and --repo to override)",
            dir.display()
        )
    })?;
    Ok((local.owner, local.repo, Some(local.root)))
}

pub fn load_local_diff(
    dir: Option<&Path>,
    mode: LocalDiffMode,
    ignore_whitespace: bool,
) -> Result<DiffDocumentResponse> {
    let dir = resolve_dir(dir)?;
    let local = detect_local_git_repo_at(&dir)?
        .ok_or_else(|| anyhow!("No git repository found at {}", dir.display()))?;
    load_local_diff_for_repo(&local, mode, ignore_whitespace)
}

pub fn load_local_diff_for_repo(
    local: &LocalRepo,
    mode: LocalDiffMode,
    ignore_whitespace: bool,
) -> Result<DiffDocumentResponse> {
    let branch = current_branch(&local.root).unwrap_or_else(|_| "HEAD".to_string());
    let head_sha = current_commit(&local.root).unwrap_or_else(|_| "HEAD".to_string());
    let default_base = default_base_branch(&local.root).unwrap_or_else(|_| branch.clone());
    let merge_base_sha =
        merge_base(&local.root, &default_base, "HEAD").unwrap_or_else(|_| head_sha.clone());
    let base_sha =
        local_mode_diff_base(mode, &branch, &default_base, &merge_base_sha, &head_sha).to_string();

    let ctx = pipeline_context();
    let request = LocalDiffRequest {
        local_repo: local.clone(),
        base_sha,
        head_sha: None,
        context_lines: 3,
        auto_generated: Vec::new(),
        test_patterns: Vec::new(),
        generated_patterns: Vec::new(),
        documentation_patterns: Vec::new(),
        include_local_generated_patterns: true,
        log: None,
    };

    let prepared = run_default_local_diff_pipeline(request, &ctx)?;
    let mode_label = match mode {
        LocalDiffMode::MainBranch => "main",
        LocalDiffMode::Uncommitted => "uncommitted",
    };

    let empty_threads = HashMap::new();
    let (files, total_added, total_removed, moved_count, substitutions_count) =
        build_annotated_block_files(
            &prepared.files,
            &empty_threads,
            ignore_whitespace,
            Some(&local.root),
            Some(&local.root),
            Some(&head_sha),
            &ctx,
        )?;

    let subtitle = match mode {
        LocalDiffMode::MainBranch => format!("{branch} -> {default_base}"),
        LocalDiffMode::Uncommitted => format!("{branch} (working tree vs HEAD)"),
    };

    Ok(DiffDocumentResponse {
        kind: "local".to_string(),
        title: format!("LOCAL [{mode_label}] {}/{}", local.owner, local.repo),
        subtitle,
        repo: Some(RepoSummary {
            owner: local.owner.clone(),
            repo: local.repo.clone(),
            root: Some(local.root.display().to_string()),
        }),
        pr: None,
        local_mode: Some(mode_label.to_string()),
        ignore_whitespace,
        total_added,
        total_removed,
        substitutions_count,
        moved_count,
        files,
        pr_comments: Vec::new(),
    })
}

pub fn load_pr_list(
    dir: Option<&Path>,
    owner: Option<&str>,
    repo: Option<&str>,
    scope: PrListScope,
) -> Result<PrListResponse> {
    let (owner, repo, _) = resolve_github_repo(dir, owner, repo)?;
    let fetched = fetch_review_requests_with_cache(&owner, &repo, scope, false, None)?;

    let scope_str = match scope {
        PrListScope::Involved => "involved",
        PrListScope::AllOpen => "all_open",
        PrListScope::Mine => "mine",
    };

    let prs = fetched.prs.iter().map(summarize_pr).collect();
    Ok(PrListResponse {
        owner,
        repo,
        scope: scope_str.to_string(),
        prs,
    })
}

pub fn load_pr_diff(
    dir: Option<&Path>,
    owner: Option<&str>,
    repo: Option<&str>,
    number: u64,
    ignore_whitespace: bool,
) -> Result<DiffDocumentResponse> {
    let (owner, repo, local_root) = resolve_github_repo(dir, owner, repo)?;
    let pr = fetch_single_pr(&owner, &repo, number)?;
    let mut diff_data = fetch_all_diff_data(&owner, &repo, number, true)?;

    let pr_node_id = diff_data.viewed.as_ref().map(|(id, _)| id.clone());
    if let Some((_, viewed_map)) = &diff_data.viewed {
        for file in &mut diff_data.files {
            if let Some(&viewed) = viewed_map.get(&file.path) {
                file.viewed = viewed;
            }
        }
    }

    let ctx = pipeline_context();
    let (files, total_added, total_removed, moved_count, substitutions_count) =
        build_annotated_block_files(
            &diff_data.files,
            &diff_data.comments,
            ignore_whitespace,
            local_root.as_deref(),
            None,
            Some(&diff_data.head_sha),
            &ctx,
        )?;

    let repo_dir_str = local_root.as_ref().map(|p| p.display().to_string());
    let pr_comments = diff_data
        .pr_comments
        .iter()
        .map(convert_pr_comment)
        .collect();
    let pr_body = diff_data.pr_body.unwrap_or(pr.body);
    let pr_body_lines = render_markdown_lines(&pr_body);

    Ok(DiffDocumentResponse {
        kind: "pr".to_string(),
        title: format!("PR #{number} {}", pr.title),
        subtitle: format!(
            "by @{} · {} -> {}",
            pr.author, diff_data.head_ref_name, diff_data.base_ref_name
        ),
        repo: Some(RepoSummary {
            owner: owner.clone(),
            repo: repo.clone(),
            root: repo_dir_str,
        }),
        pr: Some(PrDiffHeader {
            number,
            node_id: pr_node_id,
            head_sha: diff_data.head_sha,
            base_sha: diff_data.base_sha,
            head_ref: diff_data.head_ref_name,
            base_ref: diff_data.base_ref_name,
            state: pr.state.label().to_string(),
            draft: pr.draft,
            author: pr.author,
            body: pr_body,
            body_lines: pr_body_lines,
        }),
        local_mode: None,
        ignore_whitespace,
        total_added,
        total_removed,
        substitutions_count,
        moved_count,
        files,
        pr_comments,
    })
}

pub struct CommentRequest<'a> {
    pub dir: Option<&'a Path>,
    pub owner: Option<&'a str>,
    pub repo: Option<&'a str>,
    pub number: u64,
    pub body: &'a str,
    pub commit_id: Option<&'a str>,
    pub path: Option<&'a str>,
    pub line: Option<u64>,
    pub side: &'a str,
    pub reply_to: Option<u64>,
}

pub fn create_comment(req: CommentRequest<'_>) -> Result<ActionResponse> {
    let body = req.body.trim();
    if body.is_empty() {
        bail!("comment body must not be empty");
    }
    let (owner, repo, _) = resolve_github_repo(req.dir, req.owner, req.repo)?;

    if let Some(comment_id) = req.reply_to {
        post_reply_comment(&owner, &repo, req.number, comment_id, body)?;
        return Ok(ActionResponse {
            ok: true,
            message: format!("Replied to comment #{comment_id}"),
        });
    }

    if let Some(path) = req.path {
        let commit_id = match req.commit_id {
            Some(sha) if !sha.is_empty() => sha.to_string(),
            _ => fetch_single_pr(&owner, &repo, req.number)?.head_oid,
        };
        post_line_comment(
            &owner, &repo, req.number, &commit_id, path, req.line, req.side, body, None, None,
        )?;
        let location = match req.line {
            Some(line) => format!("{path}:{line}"),
            None => path.to_string(),
        };
        return Ok(ActionResponse {
            ok: true,
            message: format!("Posted review comment on {location}"),
        });
    }

    post_issue_comment(&owner, &repo, req.number, body)?;
    Ok(ActionResponse {
        ok: true,
        message: format!("Posted comment on PR #{}", req.number),
    })
}

pub fn submit_pr_review(
    dir: Option<&Path>,
    owner: Option<&str>,
    repo: Option<&str>,
    number: u64,
    event: &str,
    commit_id: Option<&str>,
    body: &str,
) -> Result<ActionResponse> {
    let normalized = match event.to_ascii_uppercase().as_str() {
        "APPROVE" | "APPROVED" => "APPROVE",
        "COMMENT" => "COMMENT",
        "REQUEST_CHANGES" | "REQUEST-CHANGES" => "REQUEST_CHANGES",
        other => bail!(
            "unsupported review event '{other}' (expected APPROVE, COMMENT, or REQUEST_CHANGES)"
        ),
    };
    let (owner, repo, _) = resolve_github_repo(dir, owner, repo)?;
    let commit_id = match commit_id {
        Some(sha) if !sha.is_empty() => sha.to_string(),
        _ => fetch_single_pr(&owner, &repo, number)?.head_oid,
    };
    submit_review(&owner, &repo, number, &commit_id, normalized, body, &[])?;
    Ok(ActionResponse {
        ok: true,
        message: format!("Submitted {normalized} review on PR #{number}"),
    })
}

pub fn set_file_viewed(pr_node_id: &str, path: &str, viewed: bool) -> Result<ActionResponse> {
    if pr_node_id.trim().is_empty() {
        bail!("pr_node_id must not be empty");
    }
    if viewed {
        mark_file_viewed(pr_node_id, path);
    } else {
        unmark_file_viewed(pr_node_id, path);
    }
    Ok(ActionResponse {
        ok: true,
        message: if viewed {
            format!("Marked {path} as viewed")
        } else {
            format!("Unmarked {path} as viewed")
        },
    })
}

pub fn set_thread_resolved(thread_id: &str, resolved: bool) -> Result<ActionResponse> {
    if thread_id.trim().is_empty() {
        bail!("thread_id must not be empty");
    }
    if resolved {
        resolve_review_thread(thread_id)?;
    } else {
        unresolve_review_thread(thread_id)?;
    }
    Ok(ActionResponse {
        ok: true,
        message: if resolved {
            "Resolved review thread".to_string()
        } else {
            "Unresolved review thread".to_string()
        },
    })
}

pub(crate) fn build_annotated_block_files(
    files: &[DiffFile],
    comments_by_path: &HashMap<String, Vec<CommentThread>>,
    ignore_whitespace: bool,
    worktree_path: Option<&Path>,
    markdown_file_root: Option<&Path>,
    head_sha: Option<&str>,
    ctx: &PipelineContext,
) -> Result<(Vec<BlockDiffFile>, usize, usize, usize, usize)> {
    // Keep diff_idx identity aligned between moved-code detection and per-file annotation.
    let filtered_files: Vec<DiffFile> = if ignore_whitespace {
        files
            .iter()
            .map(|f| {
                let mut cloned = f.clone();
                cloned.hunks = preprocess_hunks(&f.hunks, true).into_owned();
                cloned
            })
            .collect()
    } else {
        Vec::new()
    };
    let effective_files = if ignore_whitespace {
        &filtered_files[..]
    } else {
        files
    };

    let moved_code = detect_moved_code(effective_files, MIN_MOVED_BLOCK_SIZE);
    let pr_substitutions = detect_pr_substitutions(files, ignore_whitespace);
    let empty_ci = CiAnnotationMap::new();
    let empty_pending = Vec::new();
    let empty_threads = Vec::new();

    let mut out_files = Vec::with_capacity(effective_files.len());
    let mut total_added = 0usize;
    let mut total_removed = 0usize;
    let mut moved_count = 0usize;
    let mut substitutions_count = 0usize;

    for (file_index, file) in effective_files.iter().enumerate() {
        total_added += file.added;
        total_removed += file.removed;

        let threads = comments_by_path.get(&file.path).unwrap_or(&empty_threads);
        let (annotated, breadcrumbs) = run_default_annotation_pipeline_borrowed(
            AnnotationInput {
                hunks: &file.hunks,
                moved_code: &moved_code,
                pr_substitutions: &pr_substitutions,
                file_index,
                threads,
                pending: &empty_pending,
                file_path: &file.path,
                is_test_file: file.is_test,
                hide_resolved: false,
                ci_map: &empty_ci,
                adaptive_context: false,
                worktree_path,
            },
            ctx,
        )?;

        substitutions_count += annotated.substitutions.len();

        let file_threads: Vec<BlockCommentThread> = annotated
            .comment_map
            .get(&usize::MAX)
            .map(|indices| {
                indices
                    .iter()
                    .filter_map(|&idx| threads.get(idx))
                    .map(convert_thread)
                    .collect()
            })
            .unwrap_or_default();

        let mut highlighter = FileHighlighter::for_path(&file.path);
        let mut lines = Vec::with_capacity(annotated.lines.len());
        let mut hunk_idx = 0usize;
        let mut active_breadcrumb: Option<String> = None;
        for line in &annotated.lines {
            if line.kind == AnnotatedLineKind::HunkHeader {
                active_breadcrumb = breadcrumbs.get(hunk_idx).and_then(|b| b.clone());
                hunk_idx += 1;
            }
            if line.is_moved {
                moved_count += 1;
            }
            let line_threads: Vec<BlockCommentThread> = annotated
                .comment_map
                .get(&line.diff_idx)
                .map(|indices| {
                    indices
                        .iter()
                        .filter_map(|&idx| threads.get(idx))
                        .map(convert_thread)
                        .collect()
                })
                .unwrap_or_default();

            let spans = match line.kind {
                AnnotatedLineKind::HunkHeader | AnnotatedLineKind::Header => Vec::new(),
                AnnotatedLineKind::Added => highlighter.highlight_spans(
                    &line.content,
                    line.paired_content.as_deref(),
                    Some(true),
                ),
                AnnotatedLineKind::Removed => highlighter.highlight_spans(
                    &line.content,
                    line.paired_content.as_deref(),
                    Some(false),
                ),
                AnnotatedLineKind::Context => {
                    highlighter.highlight_spans(&line.content, None, None)
                }
            };

            lines.push(BlockDiffLine {
                diff_idx: line.diff_idx,
                kind: match line.kind {
                    AnnotatedLineKind::HunkHeader => "hunk",
                    AnnotatedLineKind::Context => "context",
                    AnnotatedLineKind::Added => "added",
                    AnnotatedLineKind::Removed => "removed",
                    AnnotatedLineKind::Header => "header",
                }
                .to_string(),
                old_line: line.old_line,
                new_line: line.new_line,
                content: line.content.clone(),
                spans,
                breadcrumb: active_breadcrumb.clone(),
                is_moved: line.is_moved,
                is_substitution: line.is_substitution,
                is_indent_only: line.is_indent_only,
                is_adaptive_hidden: line.is_adaptive_hidden,
                importance: match line.importance {
                    LineImportance::Trivial => "trivial",
                    LineImportance::Low => "low",
                    LineImportance::Medium => "medium",
                    LineImportance::High => "high",
                    LineImportance::Critical => "critical",
                }
                .to_string(),
                threads: line_threads,
            });
        }

        let is_markdown = is_markdown_path(&file.path);
        let (markdown_source, markdown_lines) = if is_markdown {
            let resolved = if let Some(root) = worktree_path {
                resolve_markdown_preview_content(
                    &file.path,
                    markdown_file_root,
                    root,
                    head_sha,
                    file,
                )
            } else {
                let text = file.new_side_text();
                (!text.is_empty()).then_some((
                    text,
                    rui_core::markdown_preview::MarkdownPreviewSource::Diff,
                ))
            };
            match resolved {
                Some((md, src)) => (Some(src.label().to_string()), render_markdown_lines(&md)),
                None => (None, Vec::new()),
            }
        } else {
            (None, Vec::new())
        };

        let paired_blocks = annotated
            .paired_blocks
            .iter()
            .map(|pb| BlockPairedBlock {
                start: pb.start,
                removed_count: pb.removed_count,
                added_count: pb.added_count,
                rows: pb.side_by_side_rows(),
            })
            .collect();

        let comment_count = threads.len();
        let unresolved_comment_count = threads.iter().filter(|t| !t.is_resolved).count();

        out_files.push(BlockDiffFile {
            path: file.path.clone(),
            previous_path: file.previous_path.clone(),
            status: file.status.clone(),
            added: file.added,
            removed: file.removed,
            viewed: file.viewed,
            generated: file.generated,
            documentation: file.documentation,
            is_test: file.is_test,
            truncated: file.truncated,
            comment_count,
            unresolved_comment_count,
            lockfile_summary: file.lock_file_summary.as_ref().map(format_lockfile_summary),
            is_markdown,
            markdown_source,
            markdown_lines,
            paired_blocks,
            file_threads,
            lines,
        });
    }

    Ok((
        out_files,
        total_added,
        total_removed,
        moved_count,
        substitutions_count,
    ))
}

fn format_lockfile_summary(summary: &LockFileSummary) -> Vec<String> {
    let mut rows = Vec::new();
    for upd in &summary.updates {
        let tag = upd.change_type.label();
        if tag.is_empty() {
            rows.push(format!("~ {} {} -> {}", upd.name, upd.from, upd.to));
        } else {
            rows.push(format!("~ {} {} -> {} [{tag}]", upd.name, upd.from, upd.to));
        }
    }
    for pkg in &summary.added {
        rows.push(format!("+ {} {}", pkg.name, pkg.version));
    }
    for pkg in &summary.removed {
        rows.push(format!("- {} {}", pkg.name, pkg.version));
    }
    rows
}

fn convert_thread(thread: &CommentThread) -> BlockCommentThread {
    BlockCommentThread {
        node_id: thread.node_id.clone(),
        line: thread.line.or(thread.original_line),
        side: thread.side.clone(),
        is_resolved: thread.is_resolved,
        is_outdated: thread.is_outdated,
        comments: thread
            .comments
            .iter()
            .map(|c| BlockReviewComment {
                id: c.id,
                author: c.author.clone(),
                body_lines: render_markdown_lines(&c.body),
                body: c.body.clone(),
                created_at: format_datetime(&c.created_at),
                is_minimized: c.is_minimized,
            })
            .collect(),
    }
}

fn convert_pr_comment(comment: &PrComment) -> BlockPrComment {
    let kind = match &comment.comment_type {
        PrCommentType::IssueComment => "issue".to_string(),
        PrCommentType::ReviewSummary(state) => format!("review:{state}"),
    };
    BlockPrComment {
        author: comment.author.clone(),
        body_lines: render_markdown_lines(&comment.body),
        body: comment.body.clone(),
        created_at: format_datetime(&comment.created_at),
        kind,
    }
}

fn summarize_pr(pr: &PullRequest) -> BlockPrSummary {
    let checks_state = match pr.checks_state {
        ChecksState::Success => "success",
        ChecksState::Failure => "failure",
        ChecksState::Pending => "pending",
        ChecksState::Unknown => "unknown",
    };
    let review_state = match pr.review_state {
        ReviewState::Requested => "requested",
        ReviewState::Reviewed => "reviewed",
        ReviewState::Mine => "mine",
        ReviewState::Other => "other",
    };
    BlockPrSummary {
        number: pr.number,
        title: pr.title.clone(),
        author: pr.author.clone(),
        state: pr.state.label().to_string(),
        draft: pr.draft,
        checks_state: checks_state.to_string(),
        review_state: review_state.to_string(),
        review_decision: pr.review_decision.clone(),
        additions: pr.additions,
        deletions: pr.deletions,
        changed_files: pr.changed_files,
        comment_count: pr.comment_count,
        unresolved_threads: pr.unresolved_review_thread_count,
        head_ref: pr.head_ref_name.clone(),
        base_ref: pr.base_ref_name.clone(),
        updated_at: format_datetime(pr.effective_updated_at()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rui_core::types::ReviewComment;

    fn git(root: &Path, args: &[&str]) {
        let out = std::process::Command::new("git")
            .args(args)
            .current_dir(root)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
    }

    #[test]
    fn load_local_diff_returns_annotated_lines_and_breadcrumbs() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();

        git(root, &["init", "-b", "main"]);
        git(root, &["config", "user.email", "test@example.com"]);
        git(root, &["config", "user.name", "test"]);
        git(root, &["config", "commit.gpgSign", "false"]);

        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(
            root.join("src/lib.rs"),
            "pub fn greet(name: &str) -> String {\n    format!(\"hi {name}\")\n}\n",
        )
        .unwrap();
        git(root, &["add", "."]);
        git(root, &["commit", "-m", "initial"]);

        std::fs::write(
            root.join("src/lib.rs"),
            "pub fn greet(name: &str) -> String {\n    format!(\"hello {name}!\")\n}\n",
        )
        .unwrap();

        let doc = load_local_diff(Some(root), LocalDiffMode::Uncommitted, false).unwrap();
        assert_eq!(doc.kind, "local");
        assert_eq!(doc.local_mode.as_deref(), Some("uncommitted"));
        assert_eq!(doc.files.len(), 1);
        assert_eq!(doc.files[0].path, "src/lib.rs");
        assert_eq!(doc.total_added, 1);
        assert_eq!(doc.total_removed, 1);

        let added = doc.files[0]
            .lines
            .iter()
            .find(|l| l.kind == "added")
            .expect("expected an added line");
        assert!(added.content.contains("hello"));
        assert_eq!(added.new_line, Some(2));
        assert!(
            added
                .breadcrumb
                .as_deref()
                .is_some_and(|b| b.contains("greet")),
            "expected tree-sitter breadcrumb containing greet, got {:?}",
            added.breadcrumb
        );
    }

    #[test]
    fn build_annotated_block_files_maps_file_and_line_comments() {
        let patch = "@@ -1,2 +1,3 @@\n fn a() {\n+    println!(\"hi\");\n }\n";
        let file = DiffFile::from_patch("src/main.rs", patch, "modified");
        let thread_line = CommentThread {
            node_id: "T_line".to_string(),
            path: "src/main.rs".to_string(),
            line: Some(2),
            original_line: Some(2),
            side: "RIGHT".to_string(),
            comments: vec![ReviewComment {
                is_minimized: false,
                id: 10,
                node_id: "C_10".to_string(),
                html_url: String::new(),
                review_id: None,
                author: "alice".to_string(),
                body: "Nice log".to_string(),
                created_at: "2026-12-01T10:00:00Z".to_string(),
                updated_at: String::new(),
                path: "src/main.rs".to_string(),
                line: Some(2),
                original_line: Some(2),
                side: "RIGHT".to_string(),
                reactions: HashMap::new(),
            }],
            is_resolved: false,
            is_outdated: false,
        };
        let thread_file = CommentThread {
            node_id: "T_file".to_string(),
            path: "src/main.rs".to_string(),
            line: None,
            original_line: None,
            side: "RIGHT".to_string(),
            comments: vec![ReviewComment {
                is_minimized: false,
                id: 11,
                node_id: "C_11".to_string(),
                html_url: String::new(),
                review_id: None,
                author: "bob".to_string(),
                body: "File level note".to_string(),
                created_at: "2026-12-01T10:05:00Z".to_string(),
                updated_at: String::new(),
                path: "src/main.rs".to_string(),
                line: None,
                original_line: None,
                side: "RIGHT".to_string(),
                reactions: HashMap::new(),
            }],
            is_resolved: true,
            is_outdated: false,
        };

        let mut comments = HashMap::new();
        comments.insert("src/main.rs".to_string(), vec![thread_line, thread_file]);

        let ctx = PipelineContext::default();
        let (files, added, removed, _, _) =
            build_annotated_block_files(&[file], &comments, false, None, None, None, &ctx).unwrap();
        assert_eq!(added, 1);
        assert_eq!(removed, 0);
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].comment_count, 2);
        assert_eq!(files[0].unresolved_comment_count, 1);
        assert_eq!(files[0].file_threads.len(), 1);
        assert_eq!(files[0].file_threads[0].node_id, "T_file");

        let line_with_thread = files[0]
            .lines
            .iter()
            .find(|l| !l.threads.is_empty())
            .expect("expected inline thread mapped to diff line");
        assert_eq!(line_with_thread.new_line, Some(2));
        assert_eq!(line_with_thread.threads[0].node_id, "T_line");
        assert_eq!(line_with_thread.threads[0].comments[0].author, "alice");
    }

    #[test]
    fn repo_info_reports_branch_and_remote_status() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();

        git(root, &["init", "-b", "main"]);
        git(root, &["config", "user.email", "test@example.com"]);
        git(root, &["config", "user.name", "test"]);
        git(root, &["config", "commit.gpgSign", "false"]);
        std::fs::write(root.join("README.md"), "hello\n").unwrap();
        git(root, &["add", "."]);
        git(root, &["commit", "-m", "init"]);

        let info = repo_info(Some(root)).unwrap();
        assert!(!info.has_github_remote);
        assert_eq!(info.branch, "main");
        assert_eq!(info.default_base, "main");
    }
}
