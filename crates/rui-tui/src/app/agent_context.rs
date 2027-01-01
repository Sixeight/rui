use crate::pipeline::types::{AnnotatedDiff, AnnotatedLine, AnnotatedLineKind};
use crate::types::{
    CommentTarget, CommentThread, CommitRange, DiffFocus, PrPanelView, PullRequest, Screen,
};

use super::App;

const MAX_CONTEXT_DIFF_LINES: usize = 200;
const MAX_CONTEXT_DIFF_BYTES: usize = 16 * 1024;
const MAX_DESCRIPTION_LINES: usize = 30;
const MAX_DESCRIPTION_BYTES: usize = 2048;
const MAX_THREAD_COMMENTS: usize = 10;
const MAX_PREVIEW_LINES: usize = 3;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ScreenContext {
    /// Compact one-line summary shown in the prompt popup header.
    pub(crate) summary: String,
    /// Short preview lines shown inside the popup so the user sees what is attached.
    pub(crate) preview_lines: Vec<String>,
    /// Full context block prepended to the user's prompt.
    pub(crate) formatted: String,
}

pub(crate) fn compose_prompt_with_context(context: &ScreenContext, prompt: &str) -> String {
    let prompt = prompt.trim();
    if context.formatted.trim().is_empty() {
        return prompt.to_string();
    }
    format!(
        "<rui_context>\n{}\n</rui_context>\n\n{}",
        context.formatted.trim_end(),
        prompt
    )
}

impl App {
    pub(crate) fn capture_screen_context(&self) -> ScreenContext {
        match self.screen {
            Screen::Review(index) => self.capture_review_screen_context(index),
            Screen::List => self.capture_list_screen_context(),
        }
    }

    fn capture_list_screen_context(&self) -> ScreenContext {
        let mut lines = Vec::new();
        let mut preview = Vec::new();

        if !self.marked_prs.is_empty() {
            let mut indices: Vec<usize> = self
                .marked_prs
                .iter()
                .copied()
                .filter(|&idx| idx < self.pull_requests.len())
                .collect();
            indices.sort_unstable();

            let pr_numbers: Vec<String> = indices
                .iter()
                .map(|&idx| format!("#{}", self.pull_requests[idx].number))
                .collect();
            let summary = format!(
                "PR List · {} marked ({})",
                indices.len(),
                pr_numbers.join(", ")
            );
            lines.push(format!(
                "Screen: PR List ({}/{})",
                self.local_repo.owner, self.local_repo.repo
            ));
            lines.push(format!("Marked PRs ({}):", indices.len()));
            for (pos, &idx) in indices.iter().enumerate() {
                let pr = &self.pull_requests[idx];
                let entry = format!(
                    "- #{} {} [{}] (@{}) https://github.com/{}/{}/pull/{}",
                    pr.number, pr.title, pr.head_ref_name, pr.author, pr.owner, pr.repo, pr.number
                );
                lines.push(entry);
                if pos < MAX_PREVIEW_LINES {
                    preview.push(format!(
                        "#{} {} [{}]",
                        pr.number, pr.title, pr.head_ref_name
                    ));
                }
            }
            if indices.len() > MAX_PREVIEW_LINES {
                preview.push(format!(
                    "... (+{} more PRs)",
                    indices.len() - MAX_PREVIEW_LINES
                ));
            }
            return ScreenContext {
                summary,
                preview_lines: preview,
                formatted: lines.join("\n"),
            };
        }

        if let Some(pr) = self.pull_requests.get(self.selected_index) {
            lines.push(format!(
                "Screen: PR List ({}/{})",
                self.local_repo.owner, self.local_repo.repo
            ));
            push_pr_metadata(&mut lines, pr);
            preview.push(format!("#{} {}", pr.number, pr.title));
            if !pr.head_ref_name.is_empty() {
                preview.push(format!("{} -> {}", pr.head_ref_name, pr.base_ref_name));
            }
            return ScreenContext {
                summary: format!("PR List · #{} {}", pr.number, pr.title),
                preview_lines: preview,
                formatted: lines.join("\n"),
            };
        }

        let summary = format!(
            "PR List ({}/{})",
            self.local_repo.owner, self.local_repo.repo
        );
        ScreenContext {
            summary: summary.clone(),
            preview_lines: Vec::new(),
            formatted: format!("Screen: {summary}"),
        }
    }

    fn capture_review_screen_context(&self, index: usize) -> ScreenContext {
        let pr = self.pull_requests.get(index);
        let pr_prefix = if self.local_mode {
            "Local".to_string()
        } else {
            pr.map(|pr| format!("PR #{}", pr.number))
                .unwrap_or_else(|| "Review".to_string())
        };
        let mut header = Vec::new();
        if self.local_mode {
            let mode_label = match self.local_diff_mode {
                crate::local::LocalDiffMode::MainBranch => "vs base branch",
                crate::local::LocalDiffMode::Uncommitted => "uncommitted changes",
            };
            header.push(format!("Mode: Local diff ({mode_label})"));
            if !self.local_repo.root.as_os_str().is_empty() {
                header.push(format!("Repository: {}", self.local_repo.root.display()));
            }
            if let Some(pr) = pr
                && !pr.head_ref_name.is_empty()
            {
                if pr.base_ref_name.is_empty() {
                    header.push(format!("Branch: {}", pr.head_ref_name));
                } else {
                    header.push(format!(
                        "Branch: {} -> {}",
                        pr.head_ref_name, pr.base_ref_name
                    ));
                }
            }
        } else if let Some(pr) = pr {
            push_pr_metadata(&mut header, pr);
        }
        if let Some(scope) = self.commit_range_description() {
            header.push(format!("Diff scope: {scope}"));
        }

        match (self.pr_panel_view, self.diff_focus) {
            (PrPanelView::Conversation, _) => {
                header.push("Panel: PR Overview / Conversation".to_string());
                let mut preview = Vec::new();
                if let Some(pr) = pr {
                    preview.push(format!("#{} {}", pr.number, pr.title));
                    let body = pr.body.trim();
                    if !body.is_empty() {
                        let (excerpt, truncated) =
                            truncate_text(body, MAX_DESCRIPTION_LINES, MAX_DESCRIPTION_BYTES);
                        header.push("PR Description:".to_string());
                        header.push(excerpt);
                        if truncated {
                            header.push("... (description truncated)".to_string());
                        }
                        if let Some(first) = body.lines().find(|l| !l.trim().is_empty()) {
                            preview.push(first.trim().to_string());
                        }
                    }
                }
                ScreenContext {
                    summary: format!("{pr_prefix} · Overview / Conversation"),
                    preview_lines: preview,
                    formatted: header.join("\n"),
                }
            }
            (PrPanelView::Activity, _) => {
                header.push("Panel: PR Activity".to_string());
                let preview = pr
                    .map(|pr| vec![format!("#{} {}", pr.number, pr.title)])
                    .unwrap_or_default();
                ScreenContext {
                    summary: format!("{pr_prefix} · Activity"),
                    preview_lines: preview,
                    formatted: header.join("\n"),
                }
            }
            (PrPanelView::None, DiffFocus::FileList) => {
                header.push("Panel: File List".to_string());
                if let Some(dir) = &self.focused_dir {
                    header.push(format!("Focused directory: {dir}/"));
                    ScreenContext {
                        summary: format!("{pr_prefix} · {dir}/"),
                        preview_lines: vec![format!("Directory: {dir}/")],
                        formatted: header.join("\n"),
                    }
                } else if let Some(file) = self.diff_files().get(self.diff_file_index) {
                    let stats = format!("{}, +{} -{}", file.status, file.added, file.removed);
                    header.push(format!("Selected file: {} ({stats})", file.path));
                    if let Some(prev) = &file.previous_path {
                        header.push(format!("Renamed from: {prev}"));
                    }
                    ScreenContext {
                        summary: format!(
                            "{pr_prefix} · {} (+{} -{})",
                            file.path, file.added, file.removed
                        ),
                        preview_lines: vec![format!("{} ({stats})", file.path)],
                        formatted: header.join("\n"),
                    }
                } else {
                    ScreenContext {
                        summary: format!("{pr_prefix} · File List"),
                        preview_lines: Vec::new(),
                        formatted: header.join("\n"),
                    }
                }
            }
            (PrPanelView::None, DiffFocus::DiffContent) => {
                self.capture_diff_content_context(header, &pr_prefix)
            }
        }
    }

    fn capture_diff_content_context(
        &self,
        mut header: Vec<String>,
        pr_prefix: &str,
    ) -> ScreenContext {
        let Some(file) = self.diff_files().get(self.diff_file_index) else {
            return ScreenContext {
                summary: format!("{pr_prefix} · Diff"),
                preview_lines: Vec::new(),
                formatted: header.join("\n"),
            };
        };

        let mut file_line = format!("File: {}", file.path);
        if file.status != "modified" && !file.status.is_empty() {
            file_line.push_str(&format!(" ({})", file.status));
        }
        if let Some(prev) = &file.previous_path {
            file_line.push_str(&format!(" [renamed from {prev}]"));
        }
        header.push(file_line);

        let is_selection = self.comment_selection_anchor.is_some();
        let (start_row, end_row) = match self.comment_selection_anchor {
            Some(anchor) => (anchor.min(self.diff_cursor), anchor.max(self.diff_cursor)),
            None => (self.diff_cursor, self.diff_cursor),
        };

        let bundle = self.get_or_compute_cached_annotation_bundle(self.diff_file_index);
        if let Some((annotated, breadcrumbs)) = &bundle {
            let mut matched = self.collect_diff_lines_for_rows(annotated, start_row, end_row);
            if matched.is_empty()
                && let Some(CommentTarget::Line {
                    path,
                    line,
                    side,
                    start_line,
                    ..
                }) = self.resolve_selection_or_cursor_target()
                && path == file.path
            {
                matched = collect_diff_lines_by_line_range(annotated, line, start_line, &side);
            }

            if !matched.is_empty() {
                if let Some(scope) = matched
                    .first()
                    .and_then(|(idx, _)| breadcrumbs.get(*idx))
                    .and_then(|b| b.as_deref())
                {
                    header.push(format!("Scope: {scope}"));
                }

                let range_label = format_line_range_label(&file.path, &matched);
                let kind_label = if is_selection {
                    "Selected lines"
                } else {
                    "Cursor line"
                };
                header.push(format!("{kind_label}: {range_label}"));

                let (diff_block, preview_lines, total_count) = format_annotated_lines(&matched);
                header.push("```diff".to_string());
                header.push(diff_block);
                header.push("```".to_string());

                let summary = if is_selection {
                    format!(
                        "{pr_prefix} · {range_label} (selected, {} {})",
                        total_count,
                        if total_count == 1 { "line" } else { "lines" }
                    )
                } else {
                    format!("{pr_prefix} · {range_label} (cursor)")
                };
                return ScreenContext {
                    summary,
                    preview_lines,
                    formatted: header.join("\n"),
                };
            }
        }

        // Not on a diff line: check if cursor is on an inline review comment thread.
        if let Some(CommentTarget::Reply { comment_id }) = self.resolve_selection_or_cursor_target()
            && let Some(thread) = self.find_review_thread(&file.path, comment_id)
        {
            let loc = match thread.line.or(thread.original_line) {
                Some(l) => format!("{}:{l}", thread.path),
                None => thread.path.clone(),
            };
            let mut status_flags = Vec::new();
            if thread.is_resolved {
                status_flags.push("resolved");
            }
            if thread.is_outdated {
                status_flags.push("outdated");
            }
            let status_suffix = if status_flags.is_empty() {
                String::new()
            } else {
                format!(" [{}]", status_flags.join(", "))
            };
            header.push(format!("Review thread: {loc}{status_suffix}"));

            let visible_comments: Vec<_> =
                thread.comments.iter().filter(|c| !c.is_minimized).collect();
            let mut preview = Vec::new();
            for (idx, comment) in visible_comments
                .iter()
                .take(MAX_THREAD_COMMENTS)
                .enumerate()
            {
                let body = comment.body.trim();
                header.push(format!("@{}: {}", comment.author, body));
                if idx < MAX_PREVIEW_LINES {
                    let first_line = body.lines().next().unwrap_or("");
                    preview.push(format!("@{}: {first_line}", comment.author));
                }
            }
            if visible_comments.len() > MAX_THREAD_COMMENTS {
                header.push(format!(
                    "... ({} more comments)",
                    visible_comments.len() - MAX_THREAD_COMMENTS
                ));
            }
            return ScreenContext {
                summary: format!("{pr_prefix} · thread at {loc}"),
                preview_lines: preview,
                formatted: header.join("\n"),
            };
        }

        // Fallback: include file reference and cursor line reference if any.
        if let Some(reference) = self.cursor_prompt_reference() {
            header.push(format!("Location: {reference}"));
            return ScreenContext {
                summary: format!("{pr_prefix} · {reference}"),
                preview_lines: Vec::new(),
                formatted: header.join("\n"),
            };
        }

        ScreenContext {
            summary: format!("{pr_prefix} · {}", file.path),
            preview_lines: Vec::new(),
            formatted: header.join("\n"),
        }
    }

    fn collect_diff_lines_for_rows<'a>(
        &self,
        annotated: &'a AnnotatedDiff,
        start_row: usize,
        end_row: usize,
    ) -> Vec<(usize, &'a AnnotatedLine)> {
        let maps = self.cursor_maps.borrow();
        if maps.diff_lines.is_empty() {
            return Vec::new();
        }
        annotated
            .lines
            .iter()
            .enumerate()
            .filter(|(_, aline)| {
                maps.diff_lines
                    .get(&aline.diff_idx)
                    .is_some_and(|&row| (start_row..=end_row).contains(&row))
            })
            .collect()
    }

    fn find_review_thread(&self, path: &str, comment_id: u64) -> Option<&CommentThread> {
        let threads = self.diff_comments.get(path)?;
        threads
            .iter()
            .find(|thread| thread.comments.iter().any(|c| c.id == comment_id))
    }

    fn commit_range_description(&self) -> Option<String> {
        match &self.commit_range {
            CommitRange::All => None,
            CommitRange::Uncommitted => Some("uncommitted changes".to_string()),
            CommitRange::SinceLastReview(sha) => {
                let short: String = sha.chars().take(7).collect();
                Some(format!("since last review ({short})"))
            }
            CommitRange::Single(idx) => self
                .pr_commits
                .get(*idx)
                .map(|commit| format!("commit {} {}", commit.short_sha, commit.message_headline)),
        }
    }
}

fn push_pr_metadata(lines: &mut Vec<String>, pr: &PullRequest) {
    lines.push(format!(
        "PR: #{} {} ({}/{})",
        pr.number, pr.title, pr.owner, pr.repo
    ));
    lines.push(format!(
        "URL: https://github.com/{}/{}/pull/{}",
        pr.owner, pr.repo, pr.number
    ));
    if !pr.head_ref_name.is_empty() {
        if pr.base_ref_name.is_empty() {
            lines.push(format!("Branch: {}", pr.head_ref_name));
        } else {
            lines.push(format!(
                "Branch: {} -> {}",
                pr.head_ref_name, pr.base_ref_name
            ));
        }
    }
}

fn collect_diff_lines_by_line_range<'a>(
    annotated: &'a AnnotatedDiff,
    line: u64,
    start_line: Option<u64>,
    side: &str,
) -> Vec<(usize, &'a AnnotatedLine)> {
    let lo = start_line.unwrap_or(line).min(line);
    let hi = start_line.unwrap_or(line).max(line);
    let want_right = side != "LEFT";
    annotated
        .lines
        .iter()
        .enumerate()
        .filter(|(_, aline)| {
            if want_right {
                aline.new_line.is_some_and(|n| (lo..=hi).contains(&n))
                    && matches!(
                        aline.kind,
                        AnnotatedLineKind::Added | AnnotatedLineKind::Context
                    )
            } else {
                aline.old_line.is_some_and(|n| (lo..=hi).contains(&n))
                    && matches!(
                        aline.kind,
                        AnnotatedLineKind::Removed | AnnotatedLineKind::Context
                    )
            }
        })
        .collect()
}

fn format_line_range_label(path: &str, lines: &[(usize, &AnnotatedLine)]) -> String {
    let new_nums: Vec<u64> = lines
        .iter()
        .filter(|(_, l)| {
            matches!(
                l.kind,
                AnnotatedLineKind::Added | AnnotatedLineKind::Context
            )
        })
        .filter_map(|(_, l)| l.new_line)
        .collect();
    if let (Some(&first), Some(&last)) = (new_nums.first(), new_nums.last()) {
        return if first == last {
            format!("{path}:{first}")
        } else {
            format!("{path}:{first}-{last}")
        };
    }
    let old_nums: Vec<u64> = lines.iter().filter_map(|(_, l)| l.old_line).collect();
    if let (Some(&first), Some(&last)) = (old_nums.first(), old_nums.last()) {
        return if first == last {
            format!("{path}:{first} (old)")
        } else {
            format!("{path}:{first}-{last} (old)")
        };
    }
    path.to_string()
}

fn format_annotated_lines(lines: &[(usize, &AnnotatedLine)]) -> (String, Vec<String>, usize) {
    let total = lines.len();
    let max_num = lines
        .iter()
        .filter_map(|(_, l)| match l.kind {
            AnnotatedLineKind::Removed => l.old_line,
            AnnotatedLineKind::Added | AnnotatedLineKind::Context => l.new_line.or(l.old_line),
            AnnotatedLineKind::HunkHeader | AnnotatedLineKind::Header => None,
        })
        .max()
        .unwrap_or(0);
    let num_width = max_num.to_string().len().max(1);

    let mut out = String::new();
    let mut preview = Vec::new();
    let mut included = 0usize;

    for (_, aline) in lines {
        let formatted_line = match aline.kind {
            AnnotatedLineKind::Added => {
                let num = aline
                    .new_line
                    .map(|n| format!("{n:>num_width$}"))
                    .unwrap_or_else(|| " ".repeat(num_width));
                format!("+ {num} | {}", aline.content)
            }
            AnnotatedLineKind::Removed => {
                let num = aline
                    .old_line
                    .map(|n| format!("{n:>num_width$}"))
                    .unwrap_or_else(|| " ".repeat(num_width));
                format!("- {num} | {}", aline.content)
            }
            AnnotatedLineKind::Context => {
                let num = aline
                    .new_line
                    .or(aline.old_line)
                    .map(|n| format!("{n:>num_width$}"))
                    .unwrap_or_else(|| " ".repeat(num_width));
                format!("  {num} | {}", aline.content)
            }
            AnnotatedLineKind::HunkHeader | AnnotatedLineKind::Header => aline.content.clone(),
        };

        if included < MAX_PREVIEW_LINES {
            preview.push(formatted_line.clone());
        }

        if included >= MAX_CONTEXT_DIFF_LINES
            || (!out.is_empty() && out.len() + formatted_line.len() + 1 > MAX_CONTEXT_DIFF_BYTES)
        {
            break;
        }
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str(&formatted_line);
        included += 1;
    }

    if included < total {
        out.push_str(&format!(
            "\n... (truncated, {} more lines)",
            total - included
        ));
    }
    if total > MAX_PREVIEW_LINES {
        preview.push(format!("... (+{} more lines)", total - MAX_PREVIEW_LINES));
    }

    (out, preview, total)
}

fn truncate_text(text: &str, max_lines: usize, max_bytes: usize) -> (String, bool) {
    let mut out = String::new();
    let mut truncated = false;
    for (line_count, line) in text.lines().enumerate() {
        if line_count >= max_lines || (!out.is_empty() && out.len() + line.len() + 1 > max_bytes) {
            truncated = true;
            break;
        }
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str(line);
    }
    (out, truncated)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::local::LocalRepo;
    use crate::types::{DiffFile, ReviewComment};
    use std::collections::HashMap;
    use std::sync::Arc;

    fn review_app_with_patch(path: &str, patch: &str) -> App {
        let mut app = App::new_test(LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".into(),
            repo: "repo".into(),
        });
        let mut pr = PullRequest::for_test("owner", "repo", 42);
        pr.title = "Fix auth validation".into();
        pr.head_ref_name = "fix-auth".into();
        pr.base_ref_name = "main".into();
        pr.body = "Tighten token checks.\n\nDetails follow.".into();
        app.pull_requests = vec![pr];
        app.screen = Screen::Review(0);
        app.pr_panel_view = PrPanelView::None;
        app.diff_focus = DiffFocus::DiffContent;
        app.diff_files = vec![DiffFile::from_patch(path, patch, "modified")];
        app.diff_file_index = 0;
        app
    }

    #[test]
    fn capture_diff_selection_includes_exact_selected_lines_and_diff_signs() {
        let mut app = review_app_with_patch(
            "src/auth.rs",
            "@@ -10,4 +10,5 @@\n fn verify(token: &str) -> bool {\n-    token == \"secret\"\n+    let expected = load_secret();\n+    constant_time_eq(token, expected)\n }",
        );

        // Render once so DiffCursorMaps::diff_lines is populated identically to live UI.
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 30)).unwrap();
        terminal
            .draw(|frame| crate::ui::review_view::draw(frame, &app))
            .unwrap();

        let maps = app.diff_cursor_maps();
        let mut rows: Vec<usize> = maps.diff_lines.values().copied().collect();
        rows.sort_unstable();
        rows.dedup();
        // Select rows covering the removed line and both added lines (rows[1]..=rows[3]).
        app.comment_selection_anchor = Some(rows[1]);
        app.diff_cursor = rows[3];

        let ctx = app.capture_screen_context();
        assert!(
            ctx.summary.contains("PR #42") && ctx.summary.contains("src/auth.rs:11-12"),
            "{}",
            ctx.summary
        );
        assert!(ctx.summary.contains("selected"), "{}", ctx.summary);
        assert!(
            ctx.formatted
                .contains("PR: #42 Fix auth validation (owner/repo)")
        );
        assert!(ctx.formatted.contains("Branch: fix-auth -> main"));
        assert!(ctx.formatted.contains("Selected lines: src/auth.rs:11-12"));
        assert!(
            ctx.formatted.contains("- 11 |     token == \"secret\""),
            "{}",
            ctx.formatted
        );
        assert!(
            ctx.formatted
                .contains("+ 11 |     let expected = load_secret();"),
            "{}",
            ctx.formatted
        );
        assert!(
            ctx.formatted
                .contains("+ 12 |     constant_time_eq(token, expected)"),
            "{}",
            ctx.formatted
        );

        let composed = compose_prompt_with_context(&ctx, "この実装にエッジケースはある？");
        assert!(composed.starts_with("<rui_context>\n"));
        assert!(composed.ends_with("\n</rui_context>\n\nこの実装にエッジケースはある？"));
    }

    #[test]
    fn capture_diff_cursor_without_selection_includes_single_cursor_line() {
        let mut app = review_app_with_patch(
            "src/lib.rs",
            "@@ -1,2 +1,3 @@\n fn a() {}\n+fn b() {}\n fn c() {}",
        );
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 30)).unwrap();
        terminal
            .draw(|frame| crate::ui::review_view::draw(frame, &app))
            .unwrap();

        let maps = app.diff_cursor_maps();
        let mut rows: Vec<usize> = maps.diff_lines.values().copied().collect();
        rows.sort_unstable();
        rows.dedup();
        app.diff_cursor = rows[1];

        let ctx = app.capture_screen_context();
        assert!(
            ctx.summary.contains("src/lib.rs:2 (cursor)"),
            "{}",
            ctx.summary
        );
        assert!(ctx.formatted.contains("Cursor line: src/lib.rs:2"));
        assert!(ctx.formatted.contains("+ 2 | fn b() {}"));
    }

    #[test]
    fn capture_diff_review_thread_includes_thread_comments() {
        let mut app =
            review_app_with_patch("src/lib.rs", "@@ -1,1 +1,2 @@\n fn a() {}\n+fn b() {}");
        let thread = CommentThread {
            node_id: "thread-1".into(),
            path: "src/lib.rs".into(),
            line: Some(2),
            original_line: Some(2),
            side: "RIGHT".into(),
            comments: vec![ReviewComment {
                is_minimized: false,
                id: 99,
                node_id: "c-99".into(),
                html_url: String::new(),
                review_id: None,
                author: "reviewer".into(),
                body: "Please handle empty input here.".into(),
                created_at: String::new(),
                updated_at: String::new(),
                path: "src/lib.rs".into(),
                line: Some(2),
                original_line: Some(2),
                side: "RIGHT".into(),
                reactions: HashMap::new(),
            }],
            is_resolved: false,
            is_outdated: false,
        };
        app.diff_comments = Arc::new(HashMap::from([("src/lib.rs".into(), vec![thread])]));
        app.set_cursor_comment_targets(vec![CommentTarget::Reply { comment_id: 99 }]);
        app.diff_cursor = 0;

        let ctx = app.capture_screen_context();
        assert!(
            ctx.summary.contains("thread at src/lib.rs:2"),
            "{}",
            ctx.summary
        );
        assert!(ctx.formatted.contains("Review thread: src/lib.rs:2"));
        assert!(
            ctx.formatted
                .contains("@reviewer: Please handle empty input here.")
        );
    }

    #[test]
    fn capture_list_and_file_list_and_conversation_contexts() {
        let mut app =
            review_app_with_patch("src/lib.rs", "@@ -1,1 +1,2 @@\n fn a() {}\n+fn b() {}");

        app.diff_focus = DiffFocus::FileList;
        let file_ctx = app.capture_screen_context();
        assert!(
            file_ctx.summary.contains("src/lib.rs"),
            "{}",
            file_ctx.summary
        );
        assert!(file_ctx.formatted.contains("Selected file: src/lib.rs"));

        app.pr_panel_view = PrPanelView::Conversation;
        let conv_ctx = app.capture_screen_context();
        assert!(conv_ctx.summary.contains("Overview / Conversation"));
        assert!(conv_ctx.formatted.contains("Tighten token checks."));

        app.screen = Screen::List;
        app.selected_index = 0;
        let list_ctx = app.capture_screen_context();
        assert!(
            list_ctx
                .summary
                .contains("PR List · #42 Fix auth validation")
        );
        assert!(
            list_ctx
                .formatted
                .contains("URL: https://github.com/owner/repo/pull/42")
        );

        let mut pr2 = PullRequest::for_test("owner", "repo", 99);
        pr2.title = "Second PR".into();
        pr2.head_ref_name = "feat/two".into();
        app.pull_requests.push(pr2);
        app.marked_prs = [0, 1].into_iter().collect();
        let marked_ctx = app.capture_screen_context();
        assert!(marked_ctx.summary.contains("2 marked (#42, #99)"));
        assert!(marked_ctx.formatted.contains("- #42 Fix auth validation"));
        assert!(marked_ctx.formatted.contains("- #99 Second PR"));
    }

    #[test]
    fn capture_side_by_side_row_includes_both_removed_and_added_lines() {
        let mut app = review_app_with_patch(
            "src/auth.rs",
            "@@ -1,3 +1,3 @@\n fn f() {\n-    old_call();\n+    new_call();\n }",
        );
        app.diff_view_mode = crate::types::DiffViewMode::SideBySide;

        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(140, 30)).unwrap();
        terminal
            .draw(|frame| crate::ui::review_view::draw(frame, &app))
            .unwrap();

        let maps = app.diff_cursor_maps();
        let mut rows: Vec<usize> = maps.diff_lines.values().copied().collect();
        rows.sort_unstable();
        rows.dedup();
        // In side-by-side mode, row 1 pairs the removed and added lines.
        app.diff_cursor = rows[1];

        let ctx = app.capture_screen_context();
        assert!(
            ctx.formatted.contains("- 2 |     old_call();"),
            "{}",
            ctx.formatted
        );
        assert!(
            ctx.formatted.contains("+ 2 |     new_call();"),
            "{}",
            ctx.formatted
        );
    }

    #[test]
    fn capture_local_mode_context_uses_local_metadata_instead_of_dummy_pr_zero() {
        let mut app = review_app_with_patch(
            "src/auth.rs",
            "@@ -1,2 +1,3 @@\n fn a() {}\n+fn b() {}\n fn c() {}",
        );
        app.local_mode = true;
        app.local_diff_mode = crate::local::LocalDiffMode::Uncommitted;
        app.pull_requests[0].number = 0;

        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 30)).unwrap();
        terminal
            .draw(|frame| crate::ui::review_view::draw(frame, &app))
            .unwrap();
        let mut rows: Vec<usize> = app
            .diff_cursor_maps()
            .diff_lines
            .values()
            .copied()
            .collect();
        rows.sort_unstable();
        rows.dedup();
        app.comment_selection_anchor = Some(rows[1]);
        app.diff_cursor = rows[1];

        let ctx = app.capture_screen_context();
        assert!(
            ctx.summary.starts_with("Local · src/auth.rs:2"),
            "{}",
            ctx.summary
        );
        assert!(!ctx.summary.contains("PR #0"), "{}", ctx.summary);
        assert!(
            ctx.formatted
                .contains("Mode: Local diff (uncommitted changes)")
        );
        assert!(ctx.formatted.contains("Repository: /tmp/repo"));
        assert!(ctx.formatted.contains("Branch: fix-auth -> main"));
        assert!(!ctx.formatted.contains("PR: #0"), "{}", ctx.formatted);
        assert!(ctx.formatted.contains("+ 2 | fn b() {}"));
    }
}
