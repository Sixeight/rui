use super::*;

impl App {
    /// Start a brand-new comment. Never opens a thread reply.
    pub(super) fn begin_new_comment(&mut self) {
        self.begin_new_comment_for_side(false);
    }

    pub(super) fn begin_new_left_comment(&mut self) {
        if self.renders_side_by_side(self.current_review_diff_panel_width())
            && self.diff_focus == DiffFocus::DiffContent
            && self.pr_panel_view == PrPanelView::None
        {
            self.begin_new_comment_for_side(true);
        }
    }

    fn begin_new_comment_for_side(&mut self, left: bool) {
        if self.diff_focus == DiffFocus::DiffContent && self.pr_panel_view == PrPanelView::None {
            let target = if let Some(anchor) = self.comment_selection_anchor.take() {
                if left {
                    self.resolve_left_range_comment_target(anchor, self.diff_cursor)
                } else {
                    self.resolve_range_comment_target(anchor, self.diff_cursor)
                }
            } else if left {
                self.resolve_left_comment_target()
            } else {
                self.resolve_comment_target()
            };
            if let Some(target @ (CommentTarget::Line { .. } | CommentTarget::File { .. })) = target
            {
                self.comment_target = target;
                self.comment_editing = true;
                self.start_comment_editing();
            }
            return;
        }

        if self.diff_focus == DiffFocus::FileList && self.pr_panel_view == PrPanelView::None {
            if let Some(file) = self.diff_files().get(self.diff_file_index) {
                self.comment_target = CommentTarget::File {
                    path: file.path.clone(),
                };
                self.comment_editing = true;
                self.start_comment_editing();
            }
            return;
        }

        // Conversation / activity panel: new PR-level comment (no quote, no thread reply).
        if self.pr_panel_view != PrPanelView::None {
            self.comment_target = CommentTarget::PrLevel;
            self.comment_editing = true;
            self.start_comment_editing();
        }
    }

    /// Start a reply (`r`). Returns true when a reply target was found.
    pub(super) fn begin_reply_comment(&mut self) -> bool {
        if self.diff_focus == DiffFocus::DiffContent && self.pr_panel_view == PrPanelView::None {
            if let Some(CommentTarget::Reply { comment_id }) = self.resolve_comment_target() {
                let comment_id = self.top_level_reply_comment_id(comment_id);
                self.comment_target = CommentTarget::Reply { comment_id };
                self.comment_editing = true;
                self.start_comment_editing();
                return true;
            }
            return false;
        }

        let reply_id = self
            .conv_reply_map
            .borrow()
            .get(self.diff_cursor)
            .and_then(|id| *id);
        if let Some(comment_id) = reply_id {
            let comment_id = self.top_level_reply_comment_id(comment_id);
            self.comment_target = CommentTarget::Reply { comment_id };
            self.comment_editing = true;
            self.start_comment_editing();
            return true;
        }

        let quote = self.conv_quote_map.borrow();
        let quoted = quote
            .get(self.diff_cursor)
            .and_then(|q| q.as_ref())
            .map(|(author, body)| {
                let quoted_body: String = body
                    .lines()
                    .map(|l| format!("> {l}"))
                    .collect::<Vec<_>>()
                    .join("\n");
                format!("> @{author}:\n{quoted_body}\n\n")
            });
        drop(quote);
        if let Some(text) = quoted {
            self.comment_target = CommentTarget::PrLevel;
            self.comment_editing = true;
            textarea_set(&mut self.comment, &text);
            return true;
        }
        false
    }

    fn top_level_reply_comment_id(&self, comment_id: u64) -> u64 {
        self.find_thread_by_comment_id(comment_id)
            .and_then(|thread| thread.comments.first())
            .map_or(comment_id, |comment| comment.id)
    }

    pub(super) fn begin_edit_pending_comment(&mut self, index: usize) -> bool {
        if !self.review.reviewing {
            return false;
        }
        let Some(pending) = self.review.pending_comments.get(index).cloned() else {
            return false;
        };
        self.comment_target = if let Some(comment_id) = pending.in_reply_to {
            CommentTarget::Reply { comment_id }
        } else if let Some(line) = pending.line {
            CommentTarget::Line {
                path: pending.path.clone(),
                line,
                side: pending.side.clone(),
                start_line: pending.start_line,
                start_side: pending.start_side.clone(),
            }
        } else {
            CommentTarget::File {
                path: pending.path.clone(),
            }
        };
        textarea_set(&mut self.comment, &pending.body);
        self.editing_pending_comment = Some((index, pending));
        self.comment_preview = false;
        self.comment_editing = true;
        true
    }

    pub(super) fn edit_pending_comment_at_cursor(&mut self) -> bool {
        if !self.review.reviewing {
            return false;
        }
        let Some(index) = self.resolve_pending_comment_index() else {
            return false;
        };
        self.begin_edit_pending_comment(index)
    }

    pub(super) fn jump_to_next_unviewed_file(&mut self) {
        let visible = self.visible_files();
        let current_pos = visible.iter().position(|&i| i == self.diff_file_index);
        let start = current_pos.map(|pos| pos + 1).unwrap_or(0);
        let found = visible
            .iter()
            .skip(start)
            .find(|&&i| !self.diff_files()[i].viewed)
            .or_else(|| {
                visible
                    .iter()
                    .take(start)
                    .find(|&&i| !self.diff_files()[i].viewed)
            });
        if let Some(&&idx) = found.as_ref() {
            self.diff_file_index = idx;
            self.reset_diff_scroll();
        }
    }

    pub(super) fn toggle_file_viewed_and_advance(&mut self) {
        let idx = self.diff_file_index;
        let Some(path) = self.diff_files().get(idx).map(|f| f.path.clone()) else {
            return;
        };

        let visible_before = self.visible_files();
        let pre_pos = visible_before.iter().position(|&i| i == idx);
        let was_viewed = if let Some(commit_files) = self.commit_diff_files.as_mut() {
            let Some(was) = rui_core::review::toggle_file_viewed(commit_files, idx) else {
                return;
            };
            if let Some(main_idx) = self.diff_files.iter().position(|f| f.path == path) {
                self.diff_files[main_idx].viewed = !was;
            }
            was
        } else {
            let Some(was) = rui_core::review::toggle_file_viewed(&mut self.diff_files, idx) else {
                return;
            };
            was
        };
        self.versions.bump_files();

        if let Some(ref node_id) = self.pr_node_id {
            let node_id = node_id.clone();
            let path = path.clone();
            crate::telemetry::record_action("toggle_file_viewed");
            if was_viewed {
                crate::telemetry::spawn_thread("unmark_file_viewed", move || {
                    github::client::unmark_file_viewed(&node_id, &path);
                });
            } else {
                crate::telemetry::spawn_thread("mark_file_viewed", move || {
                    github::client::mark_file_viewed(&node_id, &path);
                });
            }
        }
        if !was_viewed {
            let all_reviewed = self.diff_files().iter().all(|f| f.viewed || f.generated);
            if all_reviewed {
                self.flash_message =
                    Some(("All files reviewed!".to_string(), self.tick_count + 40));
            } else if self.hide_viewed {
                self.flash_message = Some((
                    "Marked viewed (hidden · fv to show)".to_string(),
                    self.tick_count + 25,
                ));
            }
        }

        let visible = self.visible_files();
        if let Some(pos) = visible.iter().position(|&i| i == idx) {
            if pos + 1 < visible.len() {
                self.diff_file_index = visible[pos + 1];
            }
        } else if !visible.is_empty() {
            let next = if let Some(pos) = pre_pos {
                visible.get(pos).or_else(|| visible.last())
            } else {
                visible.first()
            };
            if let Some(&ni) = next {
                self.diff_file_index = ni;
            }
        }
        self.reset_diff_scroll();
        if visible.is_empty() {
            if self.review_sidebar_open {
                self.diff_focus = DiffFocus::FileList;
            }
        } else if self.diff_focus == DiffFocus::DiffContent && self.diff_file_index != idx {
            self.request_bg_annotation(self.diff_file_index);
        }
    }

    pub(super) fn toggle_review_mode_or_submit(&mut self) {
        if !self.review.reviewing {
            self.review.start();
        } else if self.local_mode {
            self.review_summary_open = true;
            self.review_summary_selected = 0;
            self.review_summary_scroll.set(0);
        } else {
            self.submit_state.open = true;
            self.submit_state.focus = SubmitFocus::Body;
        }
    }

    pub(super) fn discard_review_mode(&mut self) {
        if self.review.reviewing {
            self.editing_pending_comment = None;
            self.review.cancel();
            self.versions.bump_comments();
        }
    }

    pub(super) fn open_approve_popup(&mut self) {
        if self.is_current_pr_mine() {
            self.flash_message = Some((
                "Cannot approve your own PR".to_string(),
                self.tick_count + 25,
            ));
            return;
        }
        self.submit_state.event = ReviewEvent::Approve;
        self.submit_state.focus = SubmitFocus::Body;
        self.submit_state.open = true;
    }

    pub(super) fn open_draft_confirm_for_current_pr(&mut self) {
        let Screen::Review(idx) = self.screen else {
            return;
        };
        let Some(pr) = self.pull_requests.get(idx) else {
            return;
        };

        if pr.state != crate::types::PrState::Open {
            self.set_flash_message("PR is not open".to_string());
            return;
        }

        self.draft_confirm = true;
        self.draft_confirm_target = Some(DraftConfirmTarget {
            targets: vec![(pr.owner.clone(), pr.repo.clone(), pr.number)],
            make_draft: !pr.draft,
            clear_marks: false,
        });
    }

    pub(super) fn open_merge_popup_for_current_pr(&mut self) {
        let Screen::Review(idx) = self.screen else {
            return;
        };
        self.open_merge_popup_for_index(idx, false, false);
    }

    /// Reads `selected_index` rather than the review index so the List screen
    /// can share it. The two stay in step on the Review screen, and the close
    /// itself (`PendingAction::ClosePr`) has always resolved the PR that way.
    pub(super) fn open_close_confirm_for_current_pr(&mut self) {
        if self.active_operation == Some(ActiveOperation::ClosingPullRequest) {
            return;
        }
        let Some(pr) = self.pull_requests.get(self.selected_index) else {
            return;
        };

        if pr.state != crate::types::PrState::Open {
            self.set_flash_message("PR is not open".to_string());
            return;
        }
        if !pr.is_author {
            self.flash_message = Some(("Only your own PRs".to_string(), self.tick_count + 25));
            return;
        }

        self.close_confirm = true;
        self.close_confirm_target = Some((pr.owner.clone(), pr.repo.clone(), pr.number));
    }

    pub(super) fn close_close_confirm(&mut self) {
        self.close_confirm = false;
        self.close_confirm_target = None;
    }

    pub(super) fn rerequest_reviewers_for_current_pr(&mut self) {
        match self.rerequest_action_for_current_pr() {
            Some(Ok(_)) => self.rerequest_confirm = true,
            Some(Err(reason)) => self.set_flash_message(reason.to_string()),
            None => {}
        }
    }

    pub(super) fn confirm_rerequest_reviewers(&mut self) {
        self.rerequest_confirm = false;
        if let Some(Ok(action)) = self.rerequest_action_for_current_pr() {
            self.pending_action = Some(action);
        }
    }

    fn rerequest_action_for_current_pr(&self) -> Option<Result<PendingAction, &'static str>> {
        let Screen::Review(idx) = self.screen else {
            return None;
        };
        let pr = self.pull_requests.get(idx)?;

        if pr.state != crate::types::PrState::Open {
            return Some(Err("PR is not open"));
        }
        if !pr.is_author {
            return Some(Err("Only your own PRs"));
        }

        let (reviewers, team_reviewers) = pr.rerequest_targets();
        if reviewers.is_empty() && team_reviewers.is_empty() {
            return Some(Err("No reviewers to re-request"));
        }

        Some(Ok(PendingAction::RequestReviewers {
            owner: pr.owner.clone(),
            repo: pr.repo.clone(),
            number: pr.number,
            reviewers,
            team_reviewers,
        }))
    }

    pub(super) fn toggle_conversation_panel(&mut self) {
        if self.pr_panel_view == PrPanelView::Conversation {
            self.pr_panel_view = PrPanelView::None;
        } else if self.has_conversation_entry() {
            self.close_markdown_preview();
            self.pr_panel_view = PrPanelView::Conversation;
            self.diff_focus = DiffFocus::DiffContent;
            self.focused_dir = None;
            self.reset_diff_scroll();
        }
    }

    pub(super) fn toggle_comment_list_popup(&mut self) {
        self.comment_list.open = !self.comment_list.open;
        self.comment_list.index = 0;
        self.comment_list.scroll = 0;
        self.comment_list.filter = CommentListFilter::All;
        self.comment_list.detail_max_scroll_index.set(usize::MAX);
        self.comment_list.list_h_scroll = 0;
        self.comment_list.pane_focus = DiscussionPaneFocus::List;
    }

    pub(super) fn toggle_checks_panel(&mut self) {
        if self.local_mode {
            return;
        }
        if self.ci_popup.open {
            self.ci_popup.open = false;
            return;
        }
        let Screen::Review(idx) = self.screen else {
            return;
        };
        if self.pull_requests.get(idx).is_none() {
            return;
        }
        self.close_markdown_preview();
        self.ci_popup.open = true;
        self.ci_summary_refresh = true;
        self.ci_popup.search.cancel();
        self.ci_popup.index = self
            .visible_ci_check_indices()
            .first()
            .copied()
            .unwrap_or(0);
        self.ci_popup.annotation_scroll = 0;
        self.ci_popup.detail_pending_scroll.set(None);
        self.ci_popup.detail_end_offset.set(None);
        self.set_ci_detail_cursor(0);
        self.ci_popup.detail_pending_focus_group.set(None);
        self.ci_popup.detail_max_scroll_index.set(usize::MAX);
        self.comment_list.list_h_scroll = 0;
        self.comment_list.pane_focus = DiscussionPaneFocus::List;
    }

    pub(super) fn set_local_diff_mode(&mut self, mode: local::LocalDiffMode) {
        if !self.local_mode {
            return;
        }

        self.local_diff_mode = mode;
        self.commit_diff_files = None;
        self.commit_moved_code = None;
        self.commit_range = match mode {
            local::LocalDiffMode::Uncommitted => CommitRange::Uncommitted,
            local::LocalDiffMode::MainBranch => {
                let on_default_branch = self.pull_requests.first().is_some_and(|pr| {
                    local::branch_matches_default_base(&pr.head_ref_name, &pr.base_ref_name)
                });
                if on_default_branch {
                    CommitRange::Uncommitted
                } else {
                    CommitRange::All
                }
            }
        };
        self.bg_refreshing = true;
        self.flash_message = Some((
            match mode {
                local::LocalDiffMode::MainBranch => "Diff: base branch".to_string(),
                local::LocalDiffMode::Uncommitted => "Diff: uncommitted changes".to_string(),
            },
            self.tick_count + 30,
        ));
        self.clear_error_message();
        self.pending_action = Some(PendingAction::LocalReload);
    }

    pub(super) fn toggle_local_diff_mode(&mut self) {
        let mode = match self.local_diff_mode {
            local::LocalDiffMode::MainBranch => local::LocalDiffMode::Uncommitted,
            local::LocalDiffMode::Uncommitted => local::LocalDiffMode::MainBranch,
        };
        self.set_local_diff_mode(mode);
    }

    pub(super) fn refresh_review(&mut self) {
        if self.local_mode {
            self.bg_refreshing = true;
            self.flash_message = None;
            self.pending_action = Some(PendingAction::LocalReload);
            return;
        }

        let Screen::Review(idx) = self.screen else {
            return;
        };
        if let Some(pr) = self.pull_requests.get(idx) {
            let key = (pr.owner.clone(), pr.repo.clone(), pr.number);
            self.diff_position_cache.insert(
                key,
                DiffPosition {
                    file_index: self.diff_file_index,
                    scroll: self.diff_scroll,
                    cursor: self.diff_cursor,
                    h_scroll: self.diff_h_scroll,
                },
            );
        }
        self.bg_refreshing = true;
        self.flash_message = None;
        self.clear_error_message();
        self.reset_comment_etag();
        self.worktree_path = None;
        self.pending_action = Some(PendingAction::RefreshDiff(idx));
    }

    pub(super) fn leave_review_screen(&mut self) {
        if self.local_mode || self.startup_pr_mode {
            self.running = false;
            return;
        }
        if let Screen::Review(idx) = self.screen
            && let Some(pr) = self.pull_requests.get(idx)
        {
            let key = (pr.owner.clone(), pr.repo.clone(), pr.number);
            self.diff_position_cache.insert(
                key,
                DiffPosition {
                    file_index: self.diff_file_index,
                    scroll: self.diff_scroll,
                    cursor: self.diff_cursor,
                    h_scroll: self.diff_h_scroll,
                },
            );
        }
        if let Screen::Review(idx) = self.screen
            && let Some(pr) = self.pull_requests.get(idx)
        {
            let mut seen = pr.clone();
            let loaded_issue_comments = self
                .pr_comments
                .iter()
                .filter(|comment| matches!(comment.comment_type, PrCommentType::IssueComment))
                .count() as u64;
            seen.comment_count = seen.comment_count.max(loaded_issue_comments);
            if !self.diff_loading {
                seen.unresolved_review_thread_count = self
                    .diff_comments
                    .values()
                    .flatten()
                    .filter(|thread| !thread.is_resolved)
                    .count() as u64;
                seen.unresolved_threads_hydrated = true;
            }
            self.inbox_store.acknowledge(&seen);
            self.inbox_store.save();
        }
        self.save_session();
        self.base_sha = None;
        self.review.head_sha = None;
        self.screen = Screen::List;
        self.restore_list_search();
        self.clamp_selection();
        self.diff_search.clear_query();
        self.diff_search.match_idx = None;
        self.diff_files.clear();
        self.commit_diff_files = None;
        self.commit_moved_code = None;
        self.versions.bump_files();
        self.commit_range = CommitRange::All;
        self.commit_selector_open = false;
        self.commit_selector_index = 0;
        self.list_action_popup = false;
        self.label_editor = None;
        self.diff_filter_popup = false;
        self.diff_filter_popup_index = 0;
        self.language_filter_popup = false;
        self.language_filter_popup_index = 0;
        // Keyed by file index and hunk/line offsets, which mean something different in
        // the next PR.
        self.expanded_ranges.clear();
        self.adaptive_fold_expanded.clear();
        self.diff_comments = Arc::new(HashMap::new());
        self.pr_comments = Arc::new(Vec::new());
        self.comments_loaded = false;
        self.rebuild_comment_index();
        // The etag belongs to this PR's comments endpoint. Keeping it would
        // both compare it against the next PR's endpoint and, since it advances
        // before the refetch it triggers, let a discarded refetch leave this
        // PR's comments permanently stale.
        self.comment_etag = None;
        self.line_commit_popup_open = false;
        self.line_commit = None;
        self.line_commit_loading = false;
        self.line_commit_query = None;
        self.pr_commits.clear();
        self.hide_viewed = true;
        self.hide_generated = true;
        self.file_sort_key = FileSortKey::Deps;
        self.file_sort_dir = SortDir::Asc;
        self.file_list_view_mode = FileListViewMode::default();
        self.review.cancel();
        self.clear_pending_prefix();
        self.versions.bump_comments();
        self.raw_diff_cache = None;
        self.raw_diff_loading = false;
        self.clear_pending_prefix();
        self.worktree_path = None;
        self.close_markdown_preview();
        self.clear_conversation_row_maps();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    fn review_test_app() -> App {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        app.screen = Screen::Review(0);
        app
    }

    /// A PR whose only pending reviewer is a team must still offer re-request;
    /// a users-only emptiness check would flash "No reviewers" and regress the
    /// team half of the 422 fix.
    #[test]
    fn rerequest_offers_team_only_reviewers() {
        let mut app = review_test_app();
        let mut pr = PullRequest::for_test("owner", "repo", 1);
        pr.is_author = true;
        pr.reviewers.push(crate::types::ReviewerInfo {
            login: "frontend".to_string(),
            state: crate::types::ReviewerState::Pending,
            is_bot: false,
            is_team: true,
        });
        app.pull_requests = vec![pr];

        app.rerequest_reviewers_for_current_pr();
        app.handle_key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE));

        match app.pending_action {
            Some(PendingAction::RequestReviewers {
                ref team_reviewers, ..
            }) => assert_eq!(team_reviewers, &["frontend".to_string()]),
            _ => panic!("expected RequestReviewers pending action"),
        }
    }

    fn own_pr_with_pending_reviewer() -> PullRequest {
        let mut pr = PullRequest::for_test("owner", "repo", 1);
        pr.is_author = true;
        pr.reviewers.push(crate::types::ReviewerInfo {
            login: "alice".to_string(),
            state: crate::types::ReviewerState::Pending,
            is_bot: false,
            is_team: false,
        });
        pr
    }

    #[test]
    fn at_sign_asks_before_rerequesting_reviewers() {
        let mut app = review_test_app();
        app.pull_requests = vec![own_pr_with_pending_reviewer()];

        app.handle_key(KeyEvent::new(KeyCode::Char('@'), KeyModifiers::NONE));
        assert!(app.pending_action.is_none());

        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(matches!(
            app.pending_action,
            Some(PendingAction::RequestReviewers { .. })
        ));
    }

    #[test]
    fn esc_on_the_rerequest_prompt_sends_nothing() {
        let mut app = review_test_app();
        app.pull_requests = vec![own_pr_with_pending_reviewer()];

        app.handle_key(KeyEvent::new(KeyCode::Char('@'), KeyModifiers::NONE));
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        app.handle_key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE));

        assert!(app.pending_action.is_none());
    }

    /// Everything scoped to one PR has to go when that PR is left, or it is
    /// silently reinterpreted against the next PR's diff.
    #[test]
    fn leaving_review_drops_pr_scoped_state() {
        let mut app = review_test_app();
        app.pull_requests = vec![PullRequest::for_test("owner", "repo", 1)];
        app.commit_selector_index = 10;
        app.expanded_ranges.insert(
            (0, ContextExpandTarget::above(0)),
            vec!["context from PR #1".to_string()],
        );
        app.adaptive_fold_expanded.insert((0, 3));
        app.diff_comments = Arc::new(HashMap::from([("src/lib.rs".to_string(), Vec::new())]));
        app.comment_etag = Some("W/\"etag-for-pr-1\"".to_string());
        app.diff_filter_popup = true;
        app.diff_filter_popup_index = 2;

        app.leave_review_screen();

        assert_eq!(app.commit_selector_index, 0);
        assert!(app.expanded_ranges.is_empty());
        assert!(app.adaptive_fold_expanded.is_empty());
        assert!(app.diff_comments.is_empty());
        assert!(app.comment_etag.is_none());
        assert!(!app.diff_filter_popup);
        assert_eq!(app.diff_filter_popup_index, 0);
    }

    #[test]
    fn begin_reply_comment_on_thread_reply_targets_root_without_quote() {
        let mut app = review_test_app();
        app.pr_panel_view = PrPanelView::Conversation;
        app.diff_focus = DiffFocus::DiffContent;
        let comment = |id, author: &str| crate::types::ReviewComment {
            is_minimized: false,
            id,
            node_id: format!("comment-{id}"),
            html_url: String::new(),
            review_id: None,
            author: author.to_string(),
            body: format!("{author} body"),
            created_at: "2026-09-24T13:00:00Z".to_string(),
            updated_at: String::new(),
            path: "src/main.rs".to_string(),
            line: Some(10),
            original_line: None,
            side: "RIGHT".to_string(),
            reactions: HashMap::new(),
        };
        app.diff_comments = Arc::new(HashMap::from([(
            "src/main.rs".to_string(),
            vec![crate::types::CommentThread {
                node_id: "thread-1".to_string(),
                path: "src/main.rs".to_string(),
                line: Some(10),
                original_line: None,
                side: "RIGHT".to_string(),
                comments: vec![comment(41, "root"), comment(42, "reply")],
                is_resolved: false,
                is_outdated: false,
            }],
        )]));
        app.rebuild_comment_index();

        *app.conv_reply_map.borrow_mut() = vec![Some(42)];
        *app.conv_quote_map.borrow_mut() =
            vec![Some(("alice".to_string(), "some reply body".to_string()))];
        app.diff_cursor = 0;

        assert!(app.begin_reply_comment());

        assert!(app.comment_editing);
        assert_eq!(app.comment_target, CommentTarget::Reply { comment_id: 41 });
        // Should NOT contain quote prefix
        let text = textarea_text(&app.comment);
        assert!(
            !text.contains("> @alice"),
            "thread reply should not quote: got {text:?}"
        );
    }

    #[test]
    fn begin_reply_comment_on_issue_comment_quotes() {
        let mut app = review_test_app();
        app.pr_panel_view = PrPanelView::Conversation;
        app.diff_focus = DiffFocus::DiffContent;

        // Issue comments have no reply_id but have quote
        *app.conv_reply_map.borrow_mut() = vec![None];
        *app.conv_quote_map.borrow_mut() =
            vec![Some(("bob".to_string(), "issue comment body".to_string()))];
        app.diff_cursor = 0;

        assert!(app.begin_reply_comment());

        assert!(app.comment_editing);
        assert_eq!(app.comment_target, CommentTarget::PrLevel);
        let text = textarea_text(&app.comment);
        assert!(
            text.contains("> @bob"),
            "issue comment reply should quote: got {text:?}"
        );
    }

    #[test]
    fn begin_new_comment_ignores_thread_reply_target() {
        let mut app = review_test_app();
        app.diff_focus = DiffFocus::DiffContent;
        app.pr_panel_view = PrPanelView::None;
        app.diff_cursor = 0;
        app.set_cursor_comment_targets(vec![CommentTarget::Reply { comment_id: 9 }]);

        app.begin_new_comment();

        assert!(!app.comment_editing);
        assert_eq!(app.comment_target, CommentTarget::None);
    }

    #[test]
    fn begin_new_comment_starts_line_comment() {
        let mut app = review_test_app();
        app.diff_focus = DiffFocus::DiffContent;
        app.pr_panel_view = PrPanelView::None;
        app.diff_cursor = 0;
        app.set_cursor_comment_targets(vec![CommentTarget::Line {
            path: "src/main.rs".into(),
            line: 3,
            side: "RIGHT".into(),
            start_line: None,
            start_side: None,
        }]);

        app.begin_new_comment();

        assert!(app.comment_editing);
        assert_eq!(
            app.comment_target,
            CommentTarget::Line {
                path: "src/main.rs".into(),
                line: 3,
                side: "RIGHT".into(),
                start_line: None,
                start_side: None,
            }
        );
    }

    #[test]
    fn leave_review_screen_exits_in_startup_pr_mode() {
        let mut app = review_test_app();
        app.startup_pr_mode = true;

        app.leave_review_screen();

        assert!(!app.running);
        assert!(matches!(app.screen, Screen::Review(0)));
    }

    #[test]
    fn refresh_review_forces_a_full_remote_diff_fetch() {
        let mut app = review_test_app();
        app.worktree_path = Some(std::path::PathBuf::from("/tmp/repo-worktree"));

        app.refresh_review();

        assert!(app.worktree_path.is_none());
        assert!(matches!(
            app.pending_action,
            Some(PendingAction::RefreshDiff(0))
        ));
    }

    #[test]
    fn toggle_file_viewed_explains_hidden_file_when_hide_viewed_is_active() {
        let mut app = review_test_app();
        app.hide_viewed = true;
        app.set_diff_files_for_test(vec![
            crate::types::DiffFile::from_patch(
                "src/first.rs",
                "@@ -1,1 +1,1 @@\n-a\n+b",
                "modified",
            ),
            crate::types::DiffFile::from_patch(
                "src/second.rs",
                "@@ -1,1 +1,1 @@\n-c\n+d",
                "modified",
            ),
        ]);
        app.diff_file_index = 0;

        app.toggle_file_viewed_and_advance();

        let flash = app.flash_message().expect("viewed flash message");
        assert!(flash.contains("fv"), "expected fv hint in {flash:?}");
        assert_eq!(app.diff_file_index, 1);

        // Marking the final file viewed still celebrates completion.
        app.toggle_file_viewed_and_advance();
        assert_eq!(app.flash_message(), Some("All files reviewed!"));
    }

    #[test]
    fn toggle_file_viewed_from_diff_keeps_diff_focus_when_advancing() {
        let mut app = review_test_app();
        app.review_sidebar_open = true;
        app.diff_focus = DiffFocus::DiffContent;
        app.set_diff_files_for_test(vec![
            crate::types::DiffFile::from_patch(
                "src/first.rs",
                "@@ -1,1 +1,1 @@\n-a\n+b",
                "modified",
            ),
            crate::types::DiffFile::from_patch(
                "src/second.rs",
                "@@ -1,1 +1,1 @@\n-c\n+d",
                "modified",
            ),
        ]);
        app.diff_file_index = 0;

        app.toggle_file_viewed_and_advance();

        assert!(app.diff_files[0].viewed);
        assert_eq!(app.diff_file_index, 1);
        assert_eq!(app.diff_focus, DiffFocus::DiffContent);
    }

    #[test]
    fn toggle_file_viewed_from_diff_with_closed_sidebar_never_focuses_hidden_file_list() {
        let mut app = review_test_app();
        app.review_sidebar_open = false;
        app.hide_viewed = true;
        app.diff_focus = DiffFocus::DiffContent;
        app.set_diff_files_for_test(vec![crate::types::DiffFile::from_patch(
            "src/only.rs",
            "@@ -1,1 +1,1 @@\n-a\n+b",
            "modified",
        )]);
        app.diff_file_index = 0;

        app.toggle_file_viewed_and_advance();

        assert!(app.diff_files[0].viewed);
        assert_eq!(app.diff_focus, DiffFocus::DiffContent);
    }

    #[test]
    fn toggle_file_viewed_from_diff_returns_to_open_file_list_when_all_files_become_hidden() {
        let mut app = review_test_app();
        app.review_sidebar_open = true;
        app.hide_viewed = true;
        app.diff_focus = DiffFocus::DiffContent;
        app.set_diff_files_for_test(vec![crate::types::DiffFile::from_patch(
            "src/only.rs",
            "@@ -1,1 +1,1 @@\n-a\n+b",
            "modified",
        )]);
        app.diff_file_index = 0;

        app.toggle_file_viewed_and_advance();

        assert!(app.diff_files[0].viewed);
        assert_eq!(app.diff_focus, DiffFocus::FileList);
    }

    #[test]
    fn toggle_file_viewed_from_file_list_stays_in_file_list() {
        let mut app = review_test_app();
        app.review_sidebar_open = true;
        app.diff_focus = DiffFocus::FileList;
        app.set_diff_files_for_test(vec![
            crate::types::DiffFile::from_patch(
                "src/first.rs",
                "@@ -1,1 +1,1 @@\n-a\n+b",
                "modified",
            ),
            crate::types::DiffFile::from_patch(
                "src/second.rs",
                "@@ -1,1 +1,1 @@\n-c\n+d",
                "modified",
            ),
        ]);
        app.diff_file_index = 0;

        app.toggle_file_viewed_and_advance();

        assert!(app.diff_files[0].viewed);
        assert_eq!(app.diff_file_index, 1);
        assert_eq!(app.diff_focus, DiffFocus::FileList);
    }
}
