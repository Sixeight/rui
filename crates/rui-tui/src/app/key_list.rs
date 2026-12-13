use super::*;
use crossterm::event::{KeyCode, KeyEvent};

fn is_legacy_stacked_pr(pr: &PullRequest) -> bool {
    pr.stack_number.is_none() && !pr.stacked_base_ref_name.is_empty()
}

pub(super) fn merge_popup_block_reason(pr: &PullRequest) -> Option<&'static str> {
    if pr.state != crate::types::PrState::Open {
        Some("Cannot merge: PR is not open")
    } else if pr.auto_merge_enabled {
        None
    } else if pr.draft {
        Some("Cannot merge: PR is draft")
    } else if pr.conflicting {
        Some("Cannot merge: PR has conflicts")
    } else {
        None
    }
}

pub(super) fn merge_block_reason(pr: &PullRequest) -> Option<&'static str> {
    if pr.state != crate::types::PrState::Open {
        Some("Cannot merge: PR is not open")
    } else if pr.draft {
        Some("Cannot merge: PR is draft")
    } else if pr.conflicting {
        Some("Cannot merge: PR has conflicts")
    } else if pr.checks_state == crate::types::ChecksState::Failure {
        Some("Cannot merge: checks failed")
    } else if pr.checks_state == crate::types::ChecksState::Pending {
        Some("Cannot merge: checks still running")
    } else if matches!(pr.review_decision.as_deref(), Some("REVIEW_REQUIRED")) {
        Some("Cannot merge: review required")
    } else if matches!(pr.review_decision.as_deref(), Some("CHANGES_REQUESTED")) {
        Some("Cannot merge: changes requested")
    } else {
        None
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum MergeOperation {
    PostComment,
    Merge,
    EnableAutoMerge,
}

pub(super) fn merge_pending_action(pr: &PullRequest) -> Result<MergeOperation, &'static str> {
    if pr.state != crate::types::PrState::Open {
        Err("Cannot merge: PR is not open")
    } else if pr.auto_merge_enabled {
        Ok(MergeOperation::PostComment)
    } else if pr.draft {
        Err("Cannot merge: PR is draft")
    } else if pr.conflicting {
        Err("Cannot merge: PR has conflicts")
    } else if matches!(pr.review_decision.as_deref(), Some("REVIEW_REQUIRED")) {
        Ok(MergeOperation::EnableAutoMerge)
    } else if is_legacy_stacked_pr(pr) {
        merge_block_reason(pr).map_or(Ok(MergeOperation::Merge), Err)
    } else if pr.stack_number.is_none() && merge_block_reason(pr).is_none() {
        // A PR that can merge now merges directly, so repositories that turn
        // auto-merge off still merge ready PRs.
        Ok(MergeOperation::Merge)
    } else {
        Ok(MergeOperation::EnableAutoMerge)
    }
}

/// Highest contiguous mergeable PR above `target` in the same official GitHub
/// stack. Stops at missing positions, drafts, conflicts, or PRs that already
/// have auto-merge enabled.
pub(super) fn stack_merge_top_index(target: usize, prs: &[PullRequest]) -> Option<usize> {
    let current = prs.get(target)?;
    let mut expected_pos = current.stack_position?.checked_add(1)?;
    let mut best = None;
    for idx in crate::types::stack_open_members_above(target, prs) {
        let pr = &prs[idx];
        if pr.stack_position != Some(expected_pos) {
            break;
        }
        if merge_popup_block_reason(pr).is_some() || pr.auto_merge_enabled {
            break;
        }
        best = Some(idx);
        expected_pos = expected_pos.checked_add(1)?;
    }
    best
}

impl App {
    pub(super) fn open_review_pr(&mut self, index: usize) {
        let Some(pr) = self.pull_requests.get(index) else {
            return;
        };
        let cache_key = (pr.owner.clone(), pr.repo.clone(), pr.number);
        let head_oid = pr.head_oid.clone();
        let base = format!("https://github.com/{}/{}", pr.owner, pr.repo);
        crate::ui::review_view::set_repo_base_url(&base);

        self.selected_index = index;
        self.suspend_list_search();
        self.screen = Screen::Review(index);
        self.diff_loading = true;
        self.comments_loaded = false;
        if let Some(cached) = self
            .diff_cache
            .get(&cache_key)
            .filter(|cached| cached.matches_head(&head_oid))
        {
            self.diff_files = cached.files.clone();
            self.moved_code = cached.moved_code.clone();
            if cached.comments_loaded {
                self.diff_comments = cached.comments.clone();
                self.pr_comments = cached.pr_comments.clone();
                self.comments_loaded = true;
                self.comments_version += 1;
                self.rebuild_comment_index();
                self.build_timeline();
            }
        } else {
            self.diff_files.clear();
        }
        self.file_version += 1;
        self.clear_error_message();
        self.diff_focus = if self.review_sidebar_open {
            DiffFocus::FileList
        } else {
            DiffFocus::DiffContent
        };
        self.diff_filter = DiffFilter::All;
        self.language_filter = None;
        self.pr_panel_view = PrPanelView::Conversation;
        self.clear_conversation_row_maps();
        self.reset_diff_scroll();
        self.clear_pending_prefix();
        self.reset_comment_etag();
        self.worktree_path = None;
        self.pending_action = Some(if self.current_pr_has_local_worktree() {
            PendingAction::FetchDiffAndLocalCheckout(index)
        } else {
            PendingAction::FetchDiff(index)
        });
    }

    fn pr_urls_to_open(&self) -> Vec<String> {
        let indices: Vec<usize> = if self.marked_prs.is_empty() {
            vec![self.selected_index]
        } else {
            self.marked_prs.iter().copied().collect()
        };
        let mut indices = indices;
        indices.sort_unstable();

        indices
            .into_iter()
            .filter_map(|index| self.pull_requests.get(index))
            .map(|pr| {
                format!(
                    "https://github.com/{}/{}/pull/{}",
                    pr.owner, pr.repo, pr.number
                )
            })
            .collect()
    }

    pub(super) fn handle_key_list(&mut self, key: KeyEvent) {
        if self.section_popup.is_some() {
            self.handle_section_popup_key(key);
            return;
        }
        if self.handle_pr_group_key(key) {
            return;
        }
        if self.handle_list_pending_y_key(key) {
            return;
        }
        if self.handle_list_pending_f_key(key) {
            return;
        }
        if self.handle_list_pending_g_key(key) {
            return;
        }
        if self.handle_list_pending_b_key(key) {
            return;
        }
        if self.handle_list_pending_z_key(key) {
            return;
        }
        if self.handle_list_popup_key(key) {
            return;
        }

        if key.code != KeyCode::Char('g')
            && let Some(movement) = self.list_move_with_page(key, Self::list_page_step)
        {
            self.move_pr_list(movement);
            return;
        }
        match key.code {
            KeyCode::Char('Q') => self.running = false,
            KeyCode::Char('q') => self.request_quit(),
            KeyCode::Tab => self.open_agent_list(),
            KeyCode::Char('S') if !self.local_mode && !self.show_pr_history => {
                self.open_section_manager()
            }
            KeyCode::Char('a') => self.open_pr_action_popup(),
            KeyCode::Char('#') if !self.local_mode => self.open_label_editor_for_current_pr(),
            KeyCode::Char('/') => {
                self.search.start_editing();
                self.clamp_selection();
            }
            KeyCode::Esc => {
                self.clear_pending_prefix();
                if !self.marked_prs.is_empty() {
                    self.marked_prs.clear();
                } else if !self.search.query().is_empty() {
                    self.search.clear_query();
                    self.clamp_selection();
                }
            }
            KeyCode::Char('g') => {
                self.start_prefix(PendingPrefix::Jump);
            }
            KeyCode::Char('b') if key.modifiers == crossterm::event::KeyModifiers::NONE => {
                self.start_prefix(PendingPrefix::Agent);
            }
            KeyCode::Char('}') => self.jump_to_section_header(true),
            KeyCode::Char('{') => self.jump_to_section_header(false),
            KeyCode::Left => {
                self.list_h_scroll = self
                    .list_h_scroll
                    .min(self.list_h_scroll_max.get())
                    .saturating_sub(8);
            }
            KeyCode::Right => {
                self.list_h_scroll = self
                    .list_h_scroll
                    .saturating_add(8)
                    .min(self.list_h_scroll_max.get());
            }
            KeyCode::Char('o') => {
                let opening_marked_prs = !self.marked_prs.is_empty();
                let urls = self.pr_urls_to_open();
                for url in &urls {
                    open_in_browser(url);
                }
                if opening_marked_prs {
                    self.marked_prs.clear();
                    self.flash_message =
                        Some((format!("Opened {} PRs", urls.len()), self.tick_count + 25));
                }
            }
            KeyCode::Char(' ') => {
                if self.visible_prs().contains(&self.selected_index) {
                    if self.marked_prs.contains(&self.selected_index) {
                        self.marked_prs.remove(&self.selected_index);
                    } else {
                        self.marked_prs.insert(self.selected_index);
                    }
                }
            }
            KeyCode::Char('y') => {
                self.start_prefix(PendingPrefix::Yank);
            }
            KeyCode::Char('f') => {
                self.start_prefix(PendingPrefix::Filter);
            }
            KeyCode::Char('r') if key.modifiers == crossterm::event::KeyModifiers::CONTROL => {
                let _ = self.request_pr_list_refresh();
            }
            KeyCode::Enter | KeyCode::Char('l') => {
                if self.visible_prs().contains(&self.selected_index) {
                    self.open_review_pr(self.selected_index);
                }
            }
            KeyCode::Char('d') => {
                if !self.marked_prs.is_empty() {
                    self.open_draft_confirm_for_marked_prs();
                } else {
                    self.open_draft_confirm_for_index(self.selected_index, false);
                }
            }
            KeyCode::Char('e') => self.toggle_muted_prs(),
            KeyCode::Char('m') => self.toggle_section_of_selected_prs(),
            KeyCode::Char('z') => self.start_prefix(PendingPrefix::Fold),
            KeyCode::Char('x') => {
                self.open_close_confirm_for_current_pr();
            }
            KeyCode::Char('O') => {
                self.url_input_popup = true;
                self.url_input = TextArea::default();
            }
            KeyCode::Char('!') => {
                if !self.marked_prs.is_empty() {
                    self.open_merge_popup_for_marked_prs();
                } else {
                    self.open_merge_popup_for_index(self.selected_index, false, false);
                }
            }
            _ => {}
        }
    }

    pub(super) fn close_draft_confirm(&mut self) {
        self.draft_confirm = false;
        self.draft_confirm_target = None;
    }

    pub(super) fn open_draft_confirm_for_index(&mut self, index: usize, clear_marks: bool) {
        let Some(pr) = self.pull_requests.get(index) else {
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
            clear_marks,
        });
    }

    pub(super) fn open_draft_confirm_for_marked_prs(&mut self) {
        let mut targets: Vec<usize> = self
            .marked_prs
            .iter()
            .copied()
            .filter(|&index| index < self.pull_requests.len())
            .collect();
        targets.sort_unstable();
        if targets.is_empty() {
            return;
        }
        if targets.len() == 1 {
            self.open_draft_confirm_for_index(targets[0], true);
            return;
        }
        for &index in &targets {
            let pr = &self.pull_requests[index];
            if pr.state != crate::types::PrState::Open {
                self.set_flash_message(format!("#{}: PR is not open", pr.number));
                return;
            }
        }
        let all_draft = targets.iter().all(|&index| self.pull_requests[index].draft);
        let all_ready = targets
            .iter()
            .all(|&index| !self.pull_requests[index].draft);
        if !all_draft && !all_ready {
            self.set_flash_message("Selected PRs mix draft and ready".to_string());
            return;
        }
        let target_keys = targets
            .iter()
            .map(|&index| {
                let pr = &self.pull_requests[index];
                (pr.owner.clone(), pr.repo.clone(), pr.number)
            })
            .collect();
        self.draft_confirm = true;
        self.draft_confirm_target = Some(DraftConfirmTarget {
            targets: target_keys,
            make_draft: !all_draft,
            clear_marks: true,
        });
    }

    pub(super) fn close_merge_popup(&mut self) {
        self.merge_popup = false;
        self.merge_popup_posts_comment = false;
        self.merge_popup_target = None;
        self.merge_popup_mode = None;
    }

    pub(super) fn open_merge_popup_for_index(
        &mut self,
        index: usize,
        default_stack: bool,
        clear_marks: bool,
    ) {
        let Some(pr) = self.pull_requests.get(index) else {
            return;
        };
        let key = (pr.owner.clone(), pr.repo.clone(), pr.number);
        let top_index = stack_merge_top_index(index, &self.pull_requests);

        if default_stack
            && pr.auto_merge_enabled
            && pr.state == crate::types::PrState::Open
            && !pr.draft
            && !pr.conflicting
            && let Some(top_idx) = top_index
        {
            let top = &self.pull_requests[top_idx];
            let top_key = (top.owner.clone(), top.repo.clone(), top.number);
            self.merge_popup = true;
            self.merge_popup_posts_comment = false;
            self.merge_popup_target = Some(top_key.clone());
            self.merge_popup_mode = Some(MergePopupMode::Single {
                pr: top_key,
                stack_top: None,
                merge_stack: true,
                clear_marks,
            });
            self.merge_focus = MergeFocus::Body;
            self.merge = TextArea::default();
            return;
        }

        if let Some(reason) = merge_popup_block_reason(pr) {
            self.flash_message = Some((reason.to_string(), self.tick_count + 25));
            return;
        }

        self.merge_popup = true;
        self.merge_focus = MergeFocus::Body;
        self.merge = TextArea::default();
        if pr.auto_merge_enabled {
            self.merge_popup_posts_comment = true;
            self.merge_popup_target = Some(key);
            self.merge_popup_mode = None;
        } else {
            let stack_top = top_index.map(|i| {
                let top = &self.pull_requests[i];
                (top.owner.clone(), top.repo.clone(), top.number)
            });
            self.merge_popup_posts_comment = false;
            self.merge_popup_target = Some(key.clone());
            self.merge_popup_mode = Some(MergePopupMode::Single {
                pr: key,
                merge_stack: default_stack && stack_top.is_some(),
                stack_top,
                clear_marks,
            });
        }
    }

    pub(super) fn open_merge_popup_for_marked_prs(&mut self) {
        let mut targets: Vec<usize> = self
            .marked_prs
            .iter()
            .copied()
            .filter(|&index| index < self.pull_requests.len())
            .collect();
        targets.sort_unstable();
        if targets.is_empty() {
            return;
        }
        if targets.len() == 1 {
            self.open_merge_popup_for_index(targets[0], false, true);
            return;
        }
        for &index in &targets {
            let pr = &self.pull_requests[index];
            if let Some(reason) = merge_popup_block_reason(pr) {
                self.flash_message =
                    Some((format!("#{}: {reason}", pr.number), self.tick_count + 25));
                return;
            }
        }
        let collapsed =
            crate::types::collapse_official_stack_targets(&targets, &self.pull_requests);
        for &index in &collapsed {
            let pr = &self.pull_requests[index];
            if pr.auto_merge_enabled {
                self.flash_message = Some((
                    format!("#{}: auto-merge is already enabled", pr.number),
                    self.tick_count + 25,
                ));
                return;
            }
            if let Err(reason) = merge_pending_action(pr) {
                self.flash_message =
                    Some((format!("#{}: {reason}", pr.number), self.tick_count + 25));
                return;
            }
        }
        let target_keys: Vec<run_tasks::PullRequestKey> = collapsed
            .iter()
            .map(|&index| {
                let pr = &self.pull_requests[index];
                (pr.owner.clone(), pr.repo.clone(), pr.number)
            })
            .collect();
        self.merge_popup = true;
        self.merge_popup_posts_comment = false;
        self.merge_popup_target = target_keys.first().cloned();
        self.merge_popup_mode = Some(MergePopupMode::Multiple {
            targets: target_keys,
            marked_count: targets.len(),
        });
        self.merge_focus = MergeFocus::Body;
        self.merge = TextArea::default();
    }

    pub(super) fn request_pr_list_refresh(&mut self) -> Result<(), &'static str> {
        self.prepare_pr_list_refresh()?;
        self.pending_action = Some(PendingAction::RefreshPrList);
        Ok(())
    }

    pub(super) fn prepare_pr_list_refresh(&mut self) -> Result<(), &'static str> {
        if self.tick_count < self.pr_list_refresh_after {
            let reason = "API budget cooldown";
            self.flash_message = Some((reason.to_string(), self.tick_count + 25));
            return Err(reason);
        }
        if self.pull_requests.is_empty() {
            self.loading = true;
        } else {
            self.bg_refreshing = true;
        }
        self.flash_message = None;
        self.clear_error_message();
        self.last_pr_list_refresh = self.tick_count;
        self.pr_list_full_refresh_requested = true;
        Ok(())
    }

    fn toggle_muted_prs(&mut self) {
        let visible_before = self.visible_prs();
        let pos = visible_before
            .iter()
            .position(|&i| i == self.selected_index);
        let targets: Vec<usize> = if self.marked_prs.is_empty() {
            if pos.is_none() {
                return;
            }
            vec![self.selected_index]
        } else {
            let mut targets: Vec<usize> = self
                .marked_prs
                .iter()
                .copied()
                .filter(|&index| index < self.pull_requests.len())
                .collect();
            targets.sort_unstable();
            self.marked_prs.clear();
            if targets.is_empty() {
                return;
            }
            targets
        };
        let muted = targets.iter().any(|&index| {
            !self
                .muted_prs
                .contains(&self.pr_store_key(&self.pull_requests[index]))
        });
        self.set_muted_indices(&targets, muted);
        let visible_after = self.visible_prs();
        if !visible_after.contains(&self.selected_index) {
            let next_visible = pos.and_then(|pos| {
                visible_before[pos..]
                    .iter()
                    .copied()
                    .find(|index| visible_after.contains(index))
            });
            self.selected_index = next_visible
                .or_else(|| visible_after.last().copied())
                .unwrap_or(0);
            self.clamp_selection();
        }
    }

    pub(super) fn set_muted(&mut self, index: usize, muted: bool) -> bool {
        self.set_muted_indices(&[index], muted) > 0
    }

    fn set_muted_indices(&mut self, indices: &[usize], muted: bool) -> usize {
        let mut changed = 0;
        for &index in indices {
            let Some(pr) = self.pull_requests.get(index) else {
                continue;
            };
            let key = self.pr_store_key(pr);
            let updated = if muted {
                self.muted_prs.insert(key)
            } else {
                self.muted_prs.remove(&key)
            };
            if updated {
                changed += 1;
            }
        }
        if changed == 0 {
            return 0;
        }
        let message = match (muted, indices.len()) {
            (true, 1) => "Muted".to_string(),
            (false, 1) => "Unmuted".to_string(),
            (true, count) => format!("Muted {count} PRs"),
            (false, count) => format!("Unmuted {count} PRs"),
        };
        self.set_flash_message(message);
        github::client::save_muted_prs(
            &self.local_repo.owner,
            &self.local_repo.repo,
            &self.muted_prs,
        );
        self.pr_version += 1;
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{ChecksState, PullRequest, ReviewState};
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    fn make_pr() -> PullRequest {
        PullRequest {
            owner: "owner".to_string(),
            repo: "repo".to_string(),
            number: 1,
            title: "title".to_string(),
            body: String::new(),
            author: "author".to_string(),
            is_author: true,
            is_assignee: false,
            state: crate::types::PrState::Open,
            created_at: "2024-01-01T00:00:00Z".to_string(),
            updated_at: "2024-01-01T00:00:00Z".to_string(),
            checks_state: ChecksState::Success,
            status_hydrated: false,
            details_hydrated: false,
            labels: Vec::new(),
            review_state: ReviewState::Mine,
            draft: false,
            reviewers: Vec::new(),
            check_runs: Vec::new(),
            head_ref_name: String::new(),
            head_oid: String::new(),
            base_ref_name: String::new(),
            stacked_base_ref_name: String::new(),
            stack_number: None,
            stack_size: None,
            stack_position: None,
            additions: 0,
            deletions: 0,
            changed_files: 0,
            directly_requested: false,
            assignees: Vec::new(),
            conflicting: false,
            review_decision: None,
            merge_state_status: None,
            comment_count: 0,
            commit_count: 0,
            review_thread_count: 0,
            unresolved_review_thread_count: 0,
            unresolved_threads_hydrated: false,
            merge_queue_position: None,
            merge_queue_state: None,
            auto_merge_enabled: false,
            required_approving_review_count: 0,
            requires_code_owner_reviews: false,
            reactions: Default::default(),
        }
    }

    fn list_test_app() -> App {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        app.pull_requests = vec![make_pr()];
        app
    }

    fn draw_review_text(app: &App) -> String {
        use ratatui::{Terminal, backend::TestBackend};

        let mut terminal = Terminal::new(TestBackend::new(160, 30)).unwrap();
        terminal
            .draw(|frame| crate::ui::review_view::draw(frame, app))
            .unwrap();
        terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect()
    }

    #[test]
    fn pr_history_closed_and_merged_prs_open_for_reading_without_lifecycle_actions() {
        for state in [crate::types::PrState::Closed, crate::types::PrState::Merged] {
            let mut app = list_test_app();
            app.pull_requests[0].state = state;
            app.pull_requests[0].auto_merge_enabled = true;
            app.pull_requests[0].status_hydrated = true;
            app.pull_requests[0].merge_state_status = Some("CLEAN".to_string());
            app.local_mode = false;
            app.show_pr_history = true;
            app.pr_owner_filter = PrOwnerFilter::single(crate::types::PrOwnerKind::Mine);

            let pr = &app.pull_requests[0];
            assert_eq!(
                merge_popup_block_reason(pr),
                Some("Cannot merge: PR is not open")
            );
            assert_eq!(
                merge_pending_action(pr),
                Err("Cannot merge: PR is not open")
            );
            assert!(!pr.is_ready_to_merge());
            assert!(pr.attention_flags().is_empty());
            let actions = app.available_list_actions();
            assert!(!actions.contains(&"Merge / enable auto-merge"));
            assert!(!actions.contains(&"Convert to draft"));
            assert!(!actions.contains(&"Close PR (delete branch)"));

            app.handle_key_list(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::NONE));
            app.open_close_confirm_for_current_pr();
            assert!(!app.draft_confirm);
            assert!(!app.close_confirm);

            app.handle_key_list(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
            assert!(matches!(app.screen, Screen::Review(0)));
            assert!(matches!(
                app.pending_action,
                Some(PendingAction::FetchDiff(0))
            ));
            app.open_merge_popup_for_current_pr();
            app.open_draft_confirm_for_current_pr();
            assert!(!app.merge_popup);
            assert!(!app.draft_confirm);
        }
    }

    #[test]
    fn opened_pr_description_is_visible_before_diff_fetch_finishes() {
        let mut app = list_test_app();
        app.local_mode = false;
        app.pull_requests[0].body = "Description body ready".to_string();

        app.open_review_pr(0);

        assert!(app.diff_loading);
        assert!(app.diff_files.is_empty());
        assert!(draw_review_text(&app).contains("Description body ready"));
    }

    #[test]
    fn opened_pr_description_does_not_inherit_previous_review_scroll() {
        let mut app = list_test_app();
        app.local_mode = false;
        app.pull_requests[0].body = "Description body ready".to_string();
        app.diff_scroll = 1000;
        app.diff_cursor = 1000;

        app.open_review_pr(0);

        assert!(draw_review_text(&app).contains("Description body ready"));
        assert_eq!(app.diff_scroll, 0);
        assert_eq!(app.diff_cursor, 0);
    }

    #[test]
    fn opened_pr_description_remains_visible_with_an_empty_diff() {
        let mut app = list_test_app();
        app.local_mode = false;
        app.pull_requests[0].body = "Description body ready".to_string();
        app.open_review_pr(0);
        app.diff_loading = false;

        assert!(draw_review_text(&app).contains("Description body ready"));
        app.pr_panel_view = PrPanelView::None;
        assert!(draw_review_text(&app).contains("No diff data."));
    }

    #[test]
    fn pr_urls_to_open_uses_marked_prs_in_list_order() {
        let mut app = list_test_app();
        let mut second = make_pr();
        second.repo = "second".to_string();
        second.number = 2;
        let mut third = make_pr();
        third.repo = "third".to_string();
        third.number = 3;
        app.pull_requests.extend([second, third]);
        app.selected_index = 1;
        app.marked_prs = [2, 0].into_iter().collect();

        assert_eq!(
            app.pr_urls_to_open(),
            vec![
                "https://github.com/owner/repo/pull/1".to_string(),
                "https://github.com/owner/third/pull/3".to_string(),
            ]
        );
    }

    #[test]
    fn pr_urls_to_open_uses_cursor_when_nothing_is_marked() {
        let mut app = list_test_app();
        let mut second = make_pr();
        second.repo = "second".to_string();
        second.number = 2;
        app.pull_requests.push(second);
        app.selected_index = 1;

        assert_eq!(
            app.pr_urls_to_open(),
            vec!["https://github.com/owner/second/pull/2".to_string()]
        );
    }

    #[test]
    fn pressing_o_clears_marks_after_opening_multiple_prs() {
        let mut app = list_test_app();
        app.pull_requests.push(make_pr());
        app.marked_prs = [0, 1].into_iter().collect();

        app.handle_key_list(KeyEvent::new(KeyCode::Char('o'), KeyModifiers::NONE));

        assert!(app.marked_prs.is_empty());
        assert_eq!(
            app.flash_message
                .as_ref()
                .map(|(message, _)| message.as_str()),
            Some("Opened 2 PRs")
        );
    }

    #[test]
    fn merge_block_reason_rejects_draft_pr() {
        let mut pr = make_pr();
        pr.draft = true;
        assert_eq!(merge_block_reason(&pr), Some("Cannot merge: PR is draft"),);
    }

    #[test]
    fn merge_checks_allow_non_authored_open_pr() {
        let mut pr = make_pr();
        pr.is_author = false;
        pr.is_assignee = true;
        pr.author = "dependabot[bot]".to_string();

        assert_eq!(merge_block_reason(&pr), None);
        assert_eq!(merge_popup_block_reason(&pr), None);
        assert!(matches!(
            merge_pending_action(&pr),
            Ok(MergeOperation::Merge)
        ));
    }

    #[test]
    fn bang_opens_merge_popup_for_other_authors_pr() {
        let mut app = list_test_app();
        app.pull_requests[0].is_author = false;
        app.pull_requests[0].author = "dependabot[bot]".to_string();

        app.handle_key_list(KeyEvent::new(KeyCode::Char('!'), KeyModifiers::NONE));

        assert!(app.merge_popup);
        assert!(app.flash_message.is_none());
    }

    #[test]
    fn merge_block_reason_accepts_mergeable_pr() {
        let pr = make_pr();
        assert_eq!(merge_block_reason(&pr), None);
    }

    #[test]
    fn merge_popup_block_reason_allows_pending_checks_for_auto_merge() {
        let mut pr = make_pr();
        pr.checks_state = ChecksState::Pending;

        assert_eq!(merge_popup_block_reason(&pr), None);
    }

    #[test]
    fn merge_pending_action_posts_comment_for_an_auto_merge_stacked_pr() {
        let mut pr = make_pr();
        pr.stack_number = Some(42);
        pr.auto_merge_enabled = true;

        assert_eq!(merge_popup_block_reason(&pr), None);
        assert!(matches!(
            merge_pending_action(&pr),
            Ok(MergeOperation::PostComment)
        ));
    }

    #[test]
    fn merge_pending_action_posts_comment_for_an_auto_merge_normal_pr() {
        let mut pr = make_pr();
        pr.auto_merge_enabled = true;

        assert_eq!(merge_popup_block_reason(&pr), None);
        assert!(matches!(
            merge_pending_action(&pr),
            Ok(MergeOperation::PostComment)
        ));
    }

    #[test]
    fn merge_pending_action_posts_comment_despite_merge_blockers() {
        for configure in [
            |pr: &mut PullRequest| pr.draft = true,
            |pr: &mut PullRequest| pr.conflicting = true,
        ] {
            let mut pr = make_pr();
            pr.auto_merge_enabled = true;
            configure(&mut pr);

            assert_eq!(merge_popup_block_reason(&pr), None);
            assert!(matches!(
                merge_pending_action(&pr),
                Ok(MergeOperation::PostComment)
            ));
        }
    }

    #[test]
    fn merge_pending_action_uses_auto_merge_for_a_ready_official_stacked_pr() {
        let mut pr = make_pr();
        pr.stack_number = Some(42);

        assert!(matches!(
            merge_pending_action(&pr),
            Ok(MergeOperation::EnableAutoMerge)
        ));
    }

    #[test]
    fn merge_pending_action_uses_auto_merge_for_a_pending_official_stacked_pr() {
        let mut pr = make_pr();
        pr.stack_number = Some(42);
        pr.checks_state = ChecksState::Pending;

        assert!(matches!(
            merge_pending_action(&pr),
            Ok(MergeOperation::EnableAutoMerge)
        ));
    }

    #[test]
    fn merge_pending_action_uses_immediate_merge_for_a_ready_legacy_stack() {
        let mut pr = make_pr();
        pr.stacked_base_ref_name = "parent-branch".to_string();

        assert!(matches!(
            merge_pending_action(&pr),
            Ok(MergeOperation::Merge)
        ));
    }

    #[test]
    fn merge_pending_action_rejects_a_legacy_stacked_pr_that_is_not_ready() {
        let mut pr = make_pr();
        pr.stacked_base_ref_name = "parent-branch".to_string();
        pr.checks_state = ChecksState::Pending;

        assert!(matches!(
            merge_pending_action(&pr),
            Err("Cannot merge: checks still running")
        ));
    }

    #[test]
    fn merge_pending_action_uses_auto_merge_for_an_unreviewed_stacked_pr() {
        let mut pr = make_pr();
        pr.stack_number = Some(42);
        pr.review_decision = Some("REVIEW_REQUIRED".to_string());

        assert!(matches!(
            merge_pending_action(&pr),
            Ok(MergeOperation::EnableAutoMerge)
        ));
    }

    #[test]
    fn merge_pending_action_uses_auto_merge_for_a_normal_pr() {
        let mut pr = make_pr();
        pr.checks_state = ChecksState::Pending;

        assert!(matches!(
            merge_pending_action(&pr),
            Ok(MergeOperation::EnableAutoMerge)
        ));
    }

    #[test]
    fn pressing_ctrl_r_in_list_enqueues_pr_list_refresh_and_plain_r_does_not() {
        let mut app = list_test_app();
        app.tick_count = 123;
        app.error_message = Some("old error".to_string());

        app.handle_key_list(KeyEvent::new(KeyCode::Char('r'), KeyModifiers::NONE));
        assert!(app.pending_action.is_none());

        app.handle_key_list(KeyEvent::new(KeyCode::Char('r'), KeyModifiers::CONTROL));

        assert!(matches!(
            app.pending_action,
            Some(PendingAction::RefreshPrList)
        ));
        assert!(app.bg_refreshing);
        assert!(app.pr_list_full_refresh_requested);
        assert_eq!(app.last_pr_list_refresh, 123);
        assert!(app.error_message.is_none());
        assert_eq!(app.pending_prefix(), None);
    }

    #[test]
    fn pressing_ctrl_r_during_api_cooldown_does_not_enqueue_refresh() {
        let mut app = list_test_app();
        app.tick_count = 100;
        app.pr_list_refresh_after = 200;

        app.handle_key_list(KeyEvent::new(KeyCode::Char('r'), KeyModifiers::CONTROL));

        assert!(app.pending_action.is_none());
        assert_eq!(app.flash_message(), Some("API budget cooldown"));
    }

    #[test]
    fn lowercase_q_quits_from_list() {
        let mut app = list_test_app();

        app.handle_key(KeyEvent::new(KeyCode::Char('q'), KeyModifiers::NONE));

        assert!(!app.running);
    }

    #[test]
    fn ctrl_c_quits_from_list() {
        let mut app = list_test_app();

        app.handle_key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL));

        assert!(!app.running);
    }

    fn many_prs_app() -> App {
        let mut app = list_test_app();
        app.pull_requests = (1..=80)
            .map(|number| PullRequest {
                number,
                ..make_pr()
            })
            .collect();
        app
    }

    #[test]
    fn page_and_home_end_keys_move_the_list_like_their_vim_counterparts() {
        let ctrl = |c| KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL);
        let plain = |code| KeyEvent::new(code, KeyModifiers::NONE);
        let cases: [(&[KeyEvent], KeyEvent); 4] = [
            (&[], plain(KeyCode::PageDown)),
            (
                &[plain(KeyCode::PageDown), plain(KeyCode::PageDown)],
                plain(KeyCode::PageUp),
            ),
            (&[], plain(KeyCode::End)),
            (&[plain(KeyCode::End)], plain(KeyCode::Home)),
        ];
        let vim = [
            vec![ctrl('f')],
            vec![ctrl('b')],
            vec![plain(KeyCode::Char('G'))],
            vec![plain(KeyCode::Char('g')), plain(KeyCode::Char('g'))],
        ];

        for ((setup, alias), vim_keys) in cases.into_iter().zip(vim) {
            let mut by_alias = many_prs_app();
            let mut by_vim = many_prs_app();
            for key in setup {
                by_alias.handle_key(*key);
                by_vim.handle_key(*key);
            }
            let before = by_alias.selected_index;

            by_alias.handle_key(alias);
            for key in vim_keys {
                by_vim.handle_key(key);
            }

            assert_ne!(by_alias.selected_index, before, "{alias:?} did not move");
            assert_eq!(by_alias.selected_index, by_vim.selected_index, "{alias:?}");
        }
    }

    #[test]
    fn uppercase_q_quits_from_list() {
        let mut app = list_test_app();

        app.handle_key(KeyEvent::new(KeyCode::Char('Q'), KeyModifiers::NONE));

        assert!(!app.running);
    }

    #[test]
    fn opening_prefetched_pr_keeps_diff_visible_while_refreshing() {
        let mut app = list_test_app();
        app.pull_requests[0].head_oid = "current-head".to_string();
        let cache_key = ("owner".to_string(), "repo".to_string(), 1);
        app.diff_cache.insert(
            cache_key,
            DiffCacheEntry {
                files: vec![crate::types::DiffFile::from_patch(
                    "src/lib.rs",
                    "@@ -1 +1 @@\n-old\n+new",
                    "modified",
                )],
                moved_code: MovedCodeMap::empty(),
                comments: Arc::new(HashMap::new()),
                pr_comments: Arc::new(Vec::new()),
                comments_loaded: true,
                head_sha: "current-head".to_string(),
                pr_node_id: None,
                ci_annotation_map: HashMap::new(),
            },
        );

        app.handle_key_list(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));

        assert!(matches!(app.screen, Screen::Review(0)));
        assert!(app.diff_loading);
        assert_eq!(app.diff_files.len(), 1);
        assert_eq!(app.diff_files[0].path, "src/lib.rs");
        assert_eq!(app.pr_panel_view, PrPanelView::Conversation);
        assert!(app.has_conversation_entry());
        assert!(matches!(
            app.pending_action,
            Some(PendingAction::FetchDiff(0))
        ));
    }

    #[test]
    fn opening_pr_does_not_show_diff_cached_for_an_older_head() {
        let mut app = list_test_app();
        app.pull_requests[0].head_oid = "current-head".to_string();
        let cache_key = ("owner".to_string(), "repo".to_string(), 1);
        app.diff_cache.insert(
            cache_key,
            DiffCacheEntry {
                files: vec![crate::types::DiffFile::from_status("stale.rs", "modified")],
                moved_code: MovedCodeMap::empty(),
                comments: Arc::new(HashMap::new()),
                pr_comments: Arc::new(Vec::new()),
                comments_loaded: true,
                head_sha: "previous-head".to_string(),
                pr_node_id: None,
                ci_annotation_map: HashMap::new(),
            },
        );

        app.handle_key_list(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));

        assert!(app.diff_loading);
        assert!(app.diff_files.is_empty());
    }

    #[test]
    fn returning_from_review_restores_pr_list_search() {
        let mut app = list_test_app();
        app.pull_requests[0].title = "unrelated".to_string();
        let mut matching_pr = make_pr();
        matching_pr.number = 2;
        matching_pr.title = "needle".to_string();
        app.pull_requests.push(matching_pr);
        textarea_set(&mut app.search.text, "needle");
        app.clamp_selection();

        app.handle_key_list(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));

        assert!(matches!(app.screen, Screen::Review(1)));
        assert!(app.search.query().is_empty());

        textarea_set(&mut app.search.text, "src/lib.rs");
        app.leave_review_screen();

        assert!(matches!(app.screen, Screen::List));
        assert_eq!(app.search.query(), "needle");
        assert_eq!(app.visible_prs().as_ref(), &vec![1]);
    }

    #[test]
    fn switching_prs_drops_the_previous_conversation_row_maps() {
        let mut app = list_test_app();
        let mut other = make_pr();
        other.number = 2;
        app.pull_requests.push(other);

        app.open_review_pr(0);
        app.set_ci_line_to_run(vec![Some(2)]);
        app.set_ci_success_summary_line(3);
        app.leave_review_screen();
        assert!(app.ci_line_to_run.borrow().is_empty());
        assert_eq!(app.ci_success_summary_line.get(), usize::MAX);

        app.set_ci_line_to_run(vec![Some(2)]);
        app.open_review_pr(1);
        assert!(app.ci_line_to_run.borrow().is_empty());
    }

    #[test]
    fn returning_from_review_does_not_keep_file_search_without_list_search() {
        let mut app = list_test_app();

        app.handle_key_list(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        textarea_set(&mut app.search.text, "src/lib.rs");
        app.leave_review_screen();

        assert!(app.search.query().is_empty());
    }

    #[test]
    fn opening_pr_with_local_worktree_requests_checkout_after_github_fetch() {
        let mut app = list_test_app();
        app.pull_requests[0].head_ref_name = "feature".to_string();
        app.local_worktrees.push((
            std::path::PathBuf::from("/tmp/repo/feature"),
            "feature".to_string(),
        ));

        app.handle_key_list(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));

        assert!(matches!(
            app.pending_action,
            Some(PendingAction::FetchDiffAndLocalCheckout(0))
        ));
    }

    #[test]
    fn arrow_keys_scroll_pr_list_horizontally() {
        let mut app = list_test_app();

        app.handle_key_list(KeyEvent::new(KeyCode::Right, KeyModifiers::NONE));
        assert_eq!(app.list_h_scroll, 8);

        app.handle_key_list(KeyEvent::new(KeyCode::Left, KeyModifiers::NONE));
        assert_eq!(app.list_h_scroll, 0);

        app.handle_key_list(KeyEvent::new(KeyCode::Left, KeyModifiers::NONE));
        assert_eq!(app.list_h_scroll, 0);
    }

    #[test]
    fn pressing_ba_in_list_opens_initial_prompt_for_background_agent() {
        let mut app = list_test_app();

        app.handle_key_list(KeyEvent::new(KeyCode::Char('g'), KeyModifiers::NONE));
        app.handle_key_list(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE));
        assert!(!app.agent_instruction_popup);
        app.list_action_popup = false;

        app.handle_key_list(KeyEvent::new(KeyCode::Char('b'), KeyModifiers::NONE));
        app.handle_key_list(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE));

        assert!(app.agent_instruction_popup);
        assert!(app.agent_instruction_is_initial_prompt());
        assert!(app.pending_action.is_none());
        assert!(!app.launch_agent);
        assert_eq!(app.pending_prefix(), None);
    }

    #[test]
    fn pressing_ba_in_list_opens_initial_prompt_before_checkout() {
        let mut app = list_test_app();

        app.handle_key_list(KeyEvent::new(KeyCode::Char('b'), KeyModifiers::NONE));
        app.handle_key_list(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE));

        assert!(app.agent_instruction_popup);
        assert!(app.pending_action.is_none());
        assert!(!app.launch_agent);
    }

    #[test]
    fn pressing_ba_in_list_opens_initial_prompt_when_branch_has_local_worktree() {
        let mut app = list_test_app();
        app.pull_requests[0].head_ref_name = "feature".to_string();
        app.local_worktrees.push((
            std::path::PathBuf::from("/tmp/repo/feature"),
            "feature".to_string(),
        ));

        app.handle_key_list(KeyEvent::new(KeyCode::Char('b'), KeyModifiers::NONE));
        app.handle_key_list(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE));

        assert!(app.agent_instruction_popup);
        assert!(!app.launch_agent);
        assert!(app.pending_action.is_none());
        assert_eq!(app.pending_prefix(), None);
    }

    #[test]
    fn pressing_gf_in_list_requests_local_checkout_before_opening_editor() {
        let mut app = list_test_app();

        app.handle_key_list(KeyEvent::new(KeyCode::Char('g'), KeyModifiers::NONE));
        app.handle_key_list(KeyEvent::new(KeyCode::Char('f'), KeyModifiers::NONE));

        assert!(matches!(
            app.pending_action,
            Some(PendingAction::LaunchCheckout)
        ));
        assert!(!app.launch_editor_in_worktree);
    }

    #[test]
    fn pressing_gf_in_list_opens_editor_when_branch_has_local_worktree() {
        let mut app = list_test_app();
        app.pull_requests[0].head_ref_name = "feature".to_string();
        app.local_worktrees.push((
            std::path::PathBuf::from("/tmp/repo/feature"),
            "feature".to_string(),
        ));

        app.handle_key_list(KeyEvent::new(KeyCode::Char('g'), KeyModifiers::NONE));
        app.handle_key_list(KeyEvent::new(KeyCode::Char('f'), KeyModifiers::NONE));

        assert!(app.launch_editor_in_worktree);
        assert!(app.pending_action.is_none());
        assert_eq!(app.pending_prefix(), None);
    }

    #[test]
    fn pressing_gt_in_list_launches_terminal() {
        let mut app = list_test_app();
        app.worktree_path = Some(std::path::PathBuf::from("/tmp/worktree"));

        app.handle_key_list(KeyEvent::new(KeyCode::Char('g'), KeyModifiers::NONE));
        app.handle_key_list(KeyEvent::new(KeyCode::Char('t'), KeyModifiers::NONE));

        assert!(app.launch_shell_in_worktree);
        assert_eq!(app.pending_prefix(), None);
    }

    #[test]
    fn pressing_gt_in_list_launches_terminal_when_branch_has_local_worktree() {
        let mut app = list_test_app();
        app.pull_requests[0].head_ref_name = "feature".to_string();
        app.local_worktrees.push((
            std::path::PathBuf::from("/tmp/repo/feature"),
            "feature".to_string(),
        ));

        app.handle_key_list(KeyEvent::new(KeyCode::Char('g'), KeyModifiers::NONE));
        app.handle_key_list(KeyEvent::new(KeyCode::Char('t'), KeyModifiers::NONE));

        assert!(app.launch_shell_in_worktree);
        assert!(app.pending_action.is_none());
        assert_eq!(app.pending_prefix(), None);
    }

    #[test]
    fn pressing_gt_in_list_requests_local_checkout_before_opening_terminal() {
        let mut app = list_test_app();

        app.handle_key_list(KeyEvent::new(KeyCode::Char('g'), KeyModifiers::NONE));
        app.handle_key_list(KeyEvent::new(KeyCode::Char('t'), KeyModifiers::NONE));

        assert!(!app.launch_shell_in_worktree);
        assert!(matches!(
            app.pending_action,
            Some(PendingAction::LaunchCheckout)
        ));
    }

    #[test]
    fn pressing_gs_in_list_does_not_launch_terminal() {
        let mut app = list_test_app();

        app.handle_key_list(KeyEvent::new(KeyCode::Char('g'), KeyModifiers::NONE));
        app.handle_key_list(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::NONE));

        assert!(!app.launch_shell_in_worktree);
    }

    #[test]
    fn pressing_s_in_list_does_not_sort() {
        let mut app = list_test_app();
        let initial = app.sort_key;

        app.handle_key_list(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::NONE));

        assert_eq!(app.sort_key, initial);
    }

    #[test]
    fn pressing_a_in_list_opens_actions_for_selected_pr() {
        let mut app = list_test_app();

        app.handle_key_list(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE));

        assert!(app.list_action_popup);
        assert!(!app.available_list_actions().is_empty());
    }

    #[test]
    fn e_toggles_mute_and_moves_the_cursor_off_a_hidden_pr() {
        let mut app = list_test_app();
        app.pull_requests.push(PullRequest {
            number: 2,
            ..make_pr()
        });
        app.hide_muted = true;
        app.selected_index = 1;
        let version = app.pr_version;

        app.handle_key_list(KeyEvent::new(KeyCode::Char('e'), KeyModifiers::NONE));

        assert!(app.muted_prs.contains(&2));
        assert_eq!(app.flash_message.as_ref().unwrap().0, "Muted");
        assert_ne!(app.pr_version, version);
        assert_eq!(app.selected_index, 0);

        app.hide_muted = false;
        app.selected_index = 1;
        app.handle_key_list(KeyEvent::new(KeyCode::Char('e'), KeyModifiers::NONE));

        assert!(!app.muted_prs.contains(&2));
        assert_eq!(app.flash_message.as_ref().unwrap().0, "Unmuted");
    }

    #[test]
    fn e_mutes_marked_prs_clears_marks_and_advances_cursor_past_hidden_rows() {
        let mut app = list_test_app();
        for number in [2, 3, 4] {
            app.pull_requests.push(PullRequest {
                number,
                ..make_pr()
            });
        }
        app.sort_dir = SortDir::Asc;
        app.hide_muted = true;
        app.marked_prs = [0, 1].into_iter().collect();
        app.selected_index = 1;
        let version = app.pr_version;

        app.handle_key_list(KeyEvent::new(KeyCode::Char('e'), KeyModifiers::NONE));

        assert!(app.muted_prs.contains(&1));
        assert!(app.muted_prs.contains(&2));
        assert!(!app.muted_prs.contains(&3));
        assert!(!app.muted_prs.contains(&4));
        assert!(app.marked_prs.is_empty());
        assert_eq!(app.flash_message.as_ref().unwrap().0, "Muted 2 PRs");
        assert_ne!(app.pr_version, version);
        assert_eq!(app.selected_index, 2);
    }

    #[test]
    fn e_with_mixed_marked_prs_mutes_all_and_unmutes_when_all_marked_are_muted() {
        let mut app = list_test_app();
        for number in [2, 3] {
            app.pull_requests.push(PullRequest {
                number,
                ..make_pr()
            });
        }
        app.hide_muted = false;
        app.muted_prs.insert(1);
        app.marked_prs = [0, 1].into_iter().collect();

        app.handle_key_list(KeyEvent::new(KeyCode::Char('e'), KeyModifiers::NONE));

        assert!(app.muted_prs.contains(&1));
        assert!(app.muted_prs.contains(&2));
        assert!(!app.muted_prs.contains(&3));
        assert!(app.marked_prs.is_empty());
        assert_eq!(app.flash_message.as_ref().unwrap().0, "Muted 2 PRs");

        app.marked_prs = [0, 1].into_iter().collect();
        app.handle_key_list(KeyEvent::new(KeyCode::Char('e'), KeyModifiers::NONE));

        assert!(!app.muted_prs.contains(&1));
        assert!(!app.muted_prs.contains(&2));
        assert!(app.marked_prs.is_empty());
        assert_eq!(app.flash_message.as_ref().unwrap().0, "Unmuted 2 PRs");
    }

    #[test]
    fn e_with_single_marked_pr_mutes_marked_target_and_clears_mark() {
        let mut app = list_test_app();
        for number in [2, 3] {
            app.pull_requests.push(PullRequest {
                number,
                ..make_pr()
            });
        }
        app.sort_dir = SortDir::Asc;
        app.hide_muted = true;
        app.marked_prs = [0].into_iter().collect();
        app.selected_index = 1;

        app.handle_key_list(KeyEvent::new(KeyCode::Char('e'), KeyModifiers::NONE));

        assert!(app.muted_prs.contains(&1));
        assert!(!app.muted_prs.contains(&2));
        assert!(app.marked_prs.is_empty());
        assert_eq!(app.flash_message.as_ref().unwrap().0, "Muted");
        assert_eq!(app.selected_index, 1);
    }

    #[test]
    fn section_move_is_available_for_other_authors() {
        let mut app = list_test_app();
        app.pull_requests[0].is_author = false;
        assert!(app.available_list_actions().contains(&"Move to section"));
    }

    #[test]
    fn section_header_can_be_selected_when_every_pr_is_folded() {
        let mut app = list_test_app();
        app.pr_groups.assign(1, Some("Devices")).unwrap();
        app.pr_groups.toggle_collapsed("Devices");
        app.clamp_selection();
        app.handle_key_list(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(!app.pr_groups.is_collapsed("Devices"));
        assert!(matches!(app.screen, Screen::List));
    }

    #[test]
    fn list_screen_x_opens_close_confirm_for_own_pr() {
        let mut app = list_test_app();

        app.handle_key_list(KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE));

        assert!(app.close_confirm);
    }

    #[test]
    fn list_screen_x_leaves_someone_elses_pr_alone() {
        let mut app = list_test_app();
        app.pull_requests[0].is_author = false;

        app.handle_key_list(KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE));

        assert!(!app.close_confirm);
        assert!(app.flash_message.is_some());
    }

    #[test]
    fn closing_is_offered_in_the_action_menu_for_own_prs_only() {
        let mut app = list_test_app();

        assert!(
            app.available_list_actions()
                .contains(&"Close PR (delete branch)")
        );

        app.pull_requests[0].is_author = false;
        assert!(
            !app.available_list_actions()
                .contains(&"Close PR (delete branch)")
        );
    }

    const CLOSE_ACTION_LABEL: &str = "Close PR (delete branch)";

    #[test]
    fn list_screen_x_does_nothing_without_a_pr_under_the_cursor() {
        let mut app = list_test_app();
        app.pull_requests.clear();

        app.handle_key_list(KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE));

        assert!(!app.close_confirm);
        assert!(app.pending_action.is_none());

        // A cursor left past the end of the list must not confirm anything
        // either — the popup would name no branch and the close would resolve
        // the same missing index.
        app.pull_requests = vec![make_pr()];
        app.selected_index = 7;

        app.handle_key_list(KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE));

        assert!(!app.close_confirm);
        assert!(app.pending_action.is_none());
    }

    #[test]
    fn z_moves_the_pr_to_later_and_keeps_the_cursor_position() {
        let mut app = list_test_app();
        for number in [2, 3] {
            let mut pr = make_pr();
            pr.number = number;
            app.pull_requests.push(pr);
        }
        app.sort_dir = SortDir::Asc;
        app.selected_index = 0;

        let _ = app.handle_key(KeyEvent::new(KeyCode::Char('m'), KeyModifiers::NONE));

        assert_eq!(app.pr_groups.group_of(1), Some(crate::types::LATER_GROUP));
        assert_eq!(app.visible_prs().as_ref(), &vec![1, 2, 0]);
        assert_eq!(app.selected_index, 1);

        app.selected_index = 0;
        app.handle_key_list(KeyEvent::new(KeyCode::Char('m'), KeyModifiers::NONE));

        assert_eq!(app.pr_groups.group_of(1), None);
        assert_eq!(app.visible_prs().as_ref(), &vec![0, 1, 2]);
    }

    #[test]
    fn m_moves_every_marked_pr_and_takes_them_back_together() {
        let mut app = list_test_app();
        for number in [2, 3] {
            let mut pr = make_pr();
            pr.number = number;
            app.pull_requests.push(pr);
        }
        app.marked_prs = [0, 2].into_iter().collect();

        let _ = app.handle_key(KeyEvent::new(KeyCode::Char('m'), KeyModifiers::NONE));

        assert_eq!(app.pr_groups.group_of(1), Some(crate::types::LATER_GROUP));
        assert_eq!(app.pr_groups.group_of(2), None);
        assert_eq!(app.pr_groups.group_of(3), Some(crate::types::LATER_GROUP));
        assert!(app.marked_prs.is_empty());

        app.marked_prs = [0, 1].into_iter().collect();
        let _ = app.handle_key(KeyEvent::new(KeyCode::Char('m'), KeyModifiers::NONE));

        assert_eq!(app.pr_groups.group_of(1), None);
        assert_eq!(app.pr_groups.group_of(2), None);
        assert_eq!(app.pr_groups.group_of(3), Some(crate::types::LATER_GROUP));
    }

    #[test]
    fn m_on_an_ungrouped_pr_asks_for_the_section_when_several_exist() {
        let mut app = list_test_app();
        let mut second = make_pr();
        second.number = 2;
        app.pull_requests.push(second);
        app.sort_dir = SortDir::Asc;
        app.pr_groups.create("Devices").unwrap();
        app.selected_index = 0;

        let _ = app.handle_key(KeyEvent::new(KeyCode::Char('m'), KeyModifiers::NONE));

        assert_eq!(app.pr_groups.group_of(1), None);
        assert_eq!(
            app.section_popup_labels(),
            vec!["Devices", crate::types::LATER_GROUP, "+ Create section"]
        );

        let _ = app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));

        assert!(app.section_popup().is_none());
        assert_eq!(app.pr_groups.group_of(1), Some("Devices"));
        assert_eq!(app.focused_pr_group(), None);
        assert_eq!(app.pull_requests[app.selected_index].number, 2);
    }

    #[test]
    fn m_section_created_from_the_choice_keeps_the_cursor_row() {
        let mut app = list_test_app();
        let mut second = make_pr();
        second.number = 2;
        app.pull_requests.push(second);
        app.sort_dir = SortDir::Asc;
        app.pr_groups.create("Devices").unwrap();
        app.selected_index = 0;

        let _ = app.handle_key(KeyEvent::new(KeyCode::Char('m'), KeyModifiers::NONE));
        app.section_popup.as_mut().unwrap().index = 2;
        let _ = app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        app.handle_paste("Waiting CI");
        let _ = app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));

        assert!(app.section_popup().is_none());
        assert_eq!(app.pr_groups.group_of(1), Some("Waiting CI"));
        assert_eq!(app.pull_requests[app.selected_index].number, 2);
    }

    #[test]
    fn m_section_choice_cancelled_keeps_marks_and_sections() {
        let mut app = list_test_app();
        let mut second = make_pr();
        second.number = 2;
        app.pull_requests.push(second);
        app.pr_groups.create("Devices").unwrap();
        app.marked_prs = [0, 1].into_iter().collect();
        let before = app.pr_groups.clone();

        let _ = app.handle_key(KeyEvent::new(KeyCode::Char('m'), KeyModifiers::NONE));
        assert!(app.section_popup().is_some());
        let _ = app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));

        assert_eq!(app.pr_groups, before);
        assert_eq!(app.marked_prs.len(), 2);
    }

    #[test]
    fn m_on_the_last_row_into_a_folded_later_selects_the_new_last_row() {
        let mut app = list_test_app();
        let mut second = make_pr();
        second.number = 2;
        app.pull_requests.push(second);
        app.sort_dir = SortDir::Asc;
        app.pr_groups.toggle_collapsed(crate::types::LATER_GROUP);
        app.selected_index = 1;

        let _ = app.handle_key(KeyEvent::new(KeyCode::Char('m'), KeyModifiers::NONE));

        assert_eq!(app.visible_prs().as_ref(), &vec![0]);
        assert_eq!(app.selected_index, 0);
    }

    fn press_zf(app: &mut App) {
        let _ = app.handle_key(KeyEvent::new(KeyCode::Char('z'), KeyModifiers::NONE));
        let _ = app.handle_key(KeyEvent::new(KeyCode::Char('f'), KeyModifiers::NONE));
    }

    #[test]
    fn zf_folds_later_and_moves_the_cursor_out_of_it() {
        let mut app = list_test_app();
        for number in [2, 3] {
            let mut pr = make_pr();
            pr.number = number;
            app.pull_requests.push(pr);
        }
        app.sort_dir = SortDir::Asc;
        app.pr_groups
            .assign(1, Some(crate::types::LATER_GROUP))
            .unwrap();
        app.selected_index = 0;

        press_zf(&mut app);

        assert!(app.pr_groups.is_collapsed(crate::types::LATER_GROUP));
        assert_eq!(app.visible_prs().as_ref(), &vec![1, 2]);
        assert_eq!(app.focused_pr_group(), Some(crate::types::LATER_GROUP));

        press_zf(&mut app);

        assert!(!app.pr_groups.is_collapsed(crate::types::LATER_GROUP));
        assert_eq!(app.visible_prs().as_ref(), &vec![1, 2, 0]);
        assert_eq!(app.focused_pr_group(), Some(crate::types::LATER_GROUP));
    }

    #[test]
    fn zf_folds_the_section_of_the_selected_pr_and_can_reopen_it() {
        let mut app = list_test_app();
        let mut second = make_pr();
        second.number = 2;
        app.pull_requests.push(second);
        app.pr_groups.assign(1, Some("Devices")).unwrap();
        app.pr_groups
            .assign(2, Some(crate::types::LATER_GROUP))
            .unwrap();
        app.pr_version += 1;
        app.selected_index = 0;

        press_zf(&mut app);

        assert!(app.pr_groups.is_collapsed("Devices"));
        assert!(!app.pr_groups.is_collapsed(crate::types::LATER_GROUP));
        assert_eq!(app.focused_pr_group(), Some("Devices"));

        press_zf(&mut app);

        assert!(!app.pr_groups.is_collapsed("Devices"));
        assert!(!app.pr_groups.is_collapsed(crate::types::LATER_GROUP));
    }

    #[test]
    fn zf_on_a_header_folds_that_section_not_later() {
        let mut app = list_test_app();
        app.pr_groups.assign(1, Some("Devices")).unwrap();
        app.pr_groups.create(crate::types::LATER_GROUP).unwrap();
        app.pr_version += 1;
        let _ = app.handle_key(KeyEvent::new(KeyCode::Char('g'), KeyModifiers::NONE));
        let _ = app.handle_key(KeyEvent::new(KeyCode::Char('g'), KeyModifiers::NONE));
        assert_eq!(app.focused_pr_group(), Some("Devices"));

        press_zf(&mut app);

        assert!(app.pr_groups.is_collapsed("Devices"));
        assert!(!app.pr_groups.is_collapsed(crate::types::LATER_GROUP));
    }

    #[test]
    fn zf_on_an_ungrouped_pr_folds_every_section_and_keeps_the_cursor() {
        let mut app = list_test_app();
        for number in [2, 3] {
            let mut pr = make_pr();
            pr.number = number;
            app.pull_requests.push(pr);
        }
        app.pr_groups.assign(2, Some("Devices")).unwrap();
        app.pr_groups
            .assign(3, Some(crate::types::LATER_GROUP))
            .unwrap();
        app.pr_groups.create("Empty").unwrap();
        app.pr_groups.toggle_collapsed("Empty");
        app.pr_version += 1;
        app.selected_index = 0;

        press_zf(&mut app);

        for name in ["Devices", crate::types::LATER_GROUP, "Empty"] {
            assert!(app.pr_groups.is_collapsed(name), "{name}");
        }
        assert_eq!(app.focused_pr_group(), None);
        assert_eq!(app.selected_index, 0);
    }

    #[test]
    fn zf_does_not_fold_while_searching() {
        let mut app = list_test_app();
        app.pr_groups.assign(1, Some("Devices")).unwrap();
        app.pr_version += 1;
        let _ = app.handle_key(KeyEvent::new(KeyCode::Char('/'), KeyModifiers::NONE));
        app.handle_paste("Devices");
        let _ = app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));

        press_zf(&mut app);

        assert!(!app.pr_groups.is_collapsed("Devices"));
        assert!(!app.pr_groups.is_collapsed(crate::types::LATER_GROUP));
    }

    #[test]
    fn m_in_any_section_returns_the_pr_to_ungrouped() {
        let mut app = list_test_app();
        app.pr_groups.assign(1, Some("Devices")).unwrap();
        app.pr_version += 1;

        let _ = app.handle_key(KeyEvent::new(KeyCode::Char('m'), KeyModifiers::NONE));
        assert_eq!(app.pr_groups.group_of(1), None);
        assert!(app.section_popup().is_none());
        assert_eq!(
            app.flash_message.as_ref().map(|(text, _)| text.as_str()),
            Some("Moved to Ungrouped")
        );

        app.pr_groups.assign(1, Some("Devices")).unwrap();
        app.pr_groups
            .assign(1, Some(crate::types::LATER_GROUP))
            .unwrap();
        let _ = app.handle_key(KeyEvent::new(KeyCode::Char('m'), KeyModifiers::NONE));
        assert_eq!(app.pr_groups.group_of(1), None);
    }

    #[test]
    fn moving_off_a_header_folded_with_zf_selects_a_visible_pr() {
        let mut app = list_test_app();
        let mut second = make_pr();
        second.number = 2;
        app.pull_requests.push(second);
        app.pr_groups.assign(1, Some("Devices")).unwrap();
        app.pr_groups.assign(2, Some("Waiting CI")).unwrap();
        app.pr_version += 1;
        app.selected_index = 0;

        press_zf(&mut app);
        assert_eq!(app.focused_pr_group(), Some("Devices"));

        let _ = app.handle_key(KeyEvent::new(KeyCode::Char('j'), KeyModifiers::NONE));
        let _ = app.handle_key(KeyEvent::new(KeyCode::Char('j'), KeyModifiers::NONE));

        assert_eq!(app.focused_pr_group(), None);
        assert_eq!(app.pull_requests[app.selected_index].number, 2);
    }

    #[test]
    fn later_group_is_drawn_under_a_header_below_ungrouped_prs() {
        use ratatui::{Terminal, backend::TestBackend};

        let mut app = list_test_app();
        let mut second = make_pr();
        second.number = 2;
        second.title = "second".to_string();
        app.pull_requests[0].title = "first".to_string();
        app.pull_requests.push(second);
        app.loading = false;
        app.pr_groups
            .assign(1, Some(crate::types::LATER_GROUP))
            .unwrap();
        app.pr_version += 1;

        let mut terminal = Terminal::new(TestBackend::new(100, 12)).unwrap();
        terminal
            .draw(|frame| crate::ui::list::draw(frame, &app))
            .unwrap();
        let buffer = terminal.backend().buffer();
        let rows: Vec<String> = (0..buffer.area.height)
            .map(|y| {
                (0..buffer.area.width)
                    .map(|x| buffer[(x, y)].symbol())
                    .collect()
            })
            .collect();
        let row_of = |needle: &str| rows.iter().position(|row| row.contains(needle));

        let second_row = row_of("second").expect("ungrouped PR drawn");
        let header_row = row_of("  ▾ Later  1 ─").expect("group header drawn");
        let first_row = row_of("first").expect("grouped PR drawn");
        assert!(
            second_row < header_row && header_row < first_row,
            "{rows:#?}"
        );
        assert_eq!(header_row, second_row + 2, "{rows:#?}");
        assert_eq!(first_row, header_row + 1, "{rows:#?}");
        let selected_bg = Some(crate::ui::theme::selected_row_bg());
        assert_eq!(Some(buffer[(5, first_row as u16)].bg), selected_bg);
        for row in [header_row - 1, header_row] {
            assert_ne!(
                Some(buffer[(5, row as u16)].bg),
                selected_bg,
                "row {row} took the selection highlight"
            );
        }
        assert!(
            rows[header_row - 1]
                .trim_matches(|c: char| c == '│' || c.is_whitespace())
                .is_empty(),
            "{rows:#?}"
        );
    }

    #[test]
    fn folded_later_is_drawn_as_a_header_below_the_last_row() {
        use ratatui::{Terminal, backend::TestBackend};

        let mut app = list_test_app();
        let mut second = make_pr();
        second.number = 2;
        second.title = "second".to_string();
        app.pull_requests[0].title = "first".to_string();
        app.pull_requests.push(second);
        app.loading = false;
        app.pr_groups
            .assign(1, Some(crate::types::LATER_GROUP))
            .unwrap();
        app.pr_groups.toggle_collapsed(crate::types::LATER_GROUP);
        app.selected_index = 1;
        app.pr_version += 1;

        let mut terminal = Terminal::new(TestBackend::new(100, 12)).unwrap();
        terminal
            .draw(|frame| crate::ui::list::draw(frame, &app))
            .unwrap();
        let buffer = terminal.backend().buffer();
        let rows: Vec<String> = (0..buffer.area.height)
            .map(|y| {
                (0..buffer.area.width)
                    .map(|x| buffer[(x, y)].symbol())
                    .collect()
            })
            .collect();
        let row_of = |needle: &str| rows.iter().position(|row| row.contains(needle));

        let second_row = row_of("second").expect("ungrouped PR drawn");
        let header_row = row_of("  ▸ Later  1 ─").expect("folded header drawn");
        assert_eq!(header_row, second_row + 2, "{rows:#?}");
        assert!(row_of("first").is_none(), "{rows:#?}");
        let selected_bg = Some(crate::ui::theme::selected_row_bg());
        assert_eq!(Some(buffer[(5, second_row as u16)].bg), selected_bg);
        for row in [header_row - 1, header_row] {
            assert_ne!(
                Some(buffer[(5, row as u16)].bg),
                selected_bg,
                "row {row} took the selection highlight"
            );
        }
    }

    #[test]
    fn folded_later_header_stays_when_every_pr_is_in_it() {
        use ratatui::{Terminal, backend::TestBackend};

        let mut app = list_test_app();
        app.loading = false;
        app.pr_groups
            .assign(1, Some(crate::types::LATER_GROUP))
            .unwrap();
        app.pr_groups.toggle_collapsed(crate::types::LATER_GROUP);
        app.pr_version += 1;

        let mut terminal = Terminal::new(TestBackend::new(100, 12)).unwrap();
        terminal
            .draw(|frame| crate::ui::list::draw(frame, &app))
            .unwrap();
        let rendered = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect::<String>();

        assert!(rendered.contains("▸ Later  1"), "{rendered}");
    }

    #[test]
    fn list_screen_x_confirms_the_pr_under_the_cursor_not_the_first_one() {
        let mut app = list_test_app();
        app.pull_requests[0].is_author = false;
        let mut mine = make_pr();
        mine.number = 2;
        app.pull_requests.push(mine);
        app.selected_index = 1;

        app.handle_key_list(KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE));

        assert!(app.close_confirm);
        assert!(
            app.flash_message.is_none(),
            "someone else's PR was consulted"
        );

        // Confirming has to resolve the same PR the popup was opened for.
        let _ = app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(!app.close_confirm);
        assert!(matches!(
            app.pending_action,
            Some(PendingAction::ClosePr(_))
        ));
        assert_eq!(app.pull_requests[app.selected_index].number, 2);
    }

    #[test]
    fn typing_x_into_the_list_search_does_not_confirm_a_close() {
        let mut app = list_test_app();
        app.search.start_editing();

        let _ = app.handle_key(KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE));

        assert!(!app.close_confirm);
        assert_eq!(app.search.query(), "x");
    }

    #[test]
    fn x_under_another_popup_never_reaches_the_close_confirm() {
        for open in ["merge", "draft", "actions", "url"] {
            let mut app = list_test_app();
            match open {
                "merge" => app.merge_popup = true,
                "draft" => app.draft_confirm = true,
                "actions" => app.list_action_popup = true,
                _ => app.url_input_popup = true,
            }

            let _ = app.handle_key(KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE));

            assert!(
                !app.close_confirm,
                "{open}: x fell through to the close confirm"
            );
        }
    }

    #[test]
    fn x_during_a_close_already_in_flight_does_not_stack_a_second_confirm() {
        let mut app = list_test_app();
        app.active_operation = Some(ActiveOperation::ClosingPullRequest);

        let _ = app.handle_key(KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE));

        assert!(!app.close_confirm);
        assert!(app.pending_action.is_none());
    }

    #[test]
    fn the_close_entry_in_the_action_menu_opens_the_close_confirm() {
        let mut app = list_test_app();
        app.pull_requests[0].is_author = false;
        let mut mine = make_pr();
        mine.number = 2;
        app.pull_requests.push(mine);
        app.selected_index = 1;

        let actions = app.available_list_actions();
        let position = actions
            .iter()
            .position(|label| *label == CLOSE_ACTION_LABEL)
            .expect("close entry missing from the action menu");
        app.list_action_popup = true;
        app.list_action_popup_index = position;

        app.handle_list_action_popup_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));

        assert!(app.close_confirm, "the close entry ran something else");
        assert!(!app.draft_confirm);
        assert!(!app.merge_popup);
        assert!(!app.list_action_popup);
        assert!(app.pending_action.is_none());
        assert_eq!(app.pull_requests[app.selected_index].number, 2);
    }

    #[test]
    fn walking_to_the_bottom_of_the_action_menu_lands_on_close() {
        // The entry is deliberately last, and the index the popup keeps is what
        // dispatch reads: an ordering slip runs the neighbouring action.
        let mut app = list_test_app();
        app.list_action_popup = true;

        let actions = app.available_list_actions();
        assert_eq!(actions.last().copied(), Some(CLOSE_ACTION_LABEL));

        for _ in 0..actions.len() + 3 {
            app.handle_list_action_popup_key(KeyEvent::new(KeyCode::Char('j'), KeyModifiers::NONE));
        }
        assert_eq!(app.list_action_popup_index, actions.len() - 1);

        app.handle_list_action_popup_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));

        assert!(app.close_confirm);
        assert!(!app.draft_confirm);
    }

    #[test]
    fn the_action_menu_offers_closing_even_when_merging_is_not_possible() {
        // Closing is the escape hatch for a PR that cannot be merged, so the
        // entry must not be tied to the merge entry's conditions.
        let mut app = list_test_app();
        app.pull_requests[0].draft = true;
        app.pull_requests[0].conflicting = true;

        let actions = app.available_list_actions();

        assert!(actions.contains(&CLOSE_ACTION_LABEL));
        assert!(!actions.contains(&"Merge / enable auto-merge"));
    }

    #[test]
    fn own_behind_pr_exposes_recovery_actions() {
        let mut app = list_test_app();
        let pr = &mut app.pull_requests[0];
        pr.is_author = true;
        pr.head_oid = "abc123".to_string();
        pr.merge_state_status = Some("BEHIND".to_string());
        pr.check_runs.push(crate::types::CheckRun {
            name: "test".to_string(),
            state: crate::types::ChecksState::Failure,
            status: String::new(),
            details_url: "https://github.com/acme/repo/actions/runs/42/job/9".to_string(),
            conclusion: "failure".to_string(),
            started_at: None,
            completed_at: None,
            output_summary: String::new(),
        });
        pr.reviewers.push(crate::types::ReviewerInfo {
            login: "reviewer".to_string(),
            state: crate::types::ReviewerState::ChangesRequested,
            is_bot: false,
            is_team: false,
        });

        let actions = app.available_list_actions();

        assert!(actions.contains(&"Rerun failed CI"));
        assert!(actions.contains(&"Re-request reviewers"));
        assert!(actions.contains(&"Update branch from base"));
        assert!(actions.contains(&"Convert to draft"));
        assert!(actions.contains(&"Merge / enable auto-merge"));
    }

    #[test]
    fn assigned_pr_does_not_expose_author_mutations() {
        let mut app = list_test_app();
        let pr = &mut app.pull_requests[0];
        pr.is_author = false;
        pr.is_assignee = true;
        pr.head_oid = "abc123".to_string();
        pr.merge_state_status = Some("BEHIND".to_string());

        let actions = app.available_list_actions();

        assert!(!actions.contains(&"Update branch from base"));
        assert!(!actions.contains(&"Close PR (delete branch)"));
        assert!(actions.contains(&"Convert to draft"));
        assert!(actions.contains(&"Merge / enable auto-merge"));
    }

    #[test]
    fn leaving_review_acknowledges_comments_loaded_in_the_review() {
        let mut app = list_test_app();
        app.inbox_store.observe(&app.pull_requests[0]);
        app.screen = Screen::Review(0);
        app.pr_comments = std::sync::Arc::new(vec![crate::types::PrComment {
            is_minimized: false,
            id: Some(1),
            node_id: String::new(),
            html_url: String::new(),
            author: "reviewer".to_string(),
            body: "looked at this".to_string(),
            created_at: "2026-07-23T00:00:00Z".to_string(),
            comment_type: crate::types::PrCommentType::IssueComment,
            review_id: None,
            commit_id: None,
            reactions: std::collections::HashMap::new(),
        }]);

        app.leave_review_screen();
        app.pull_requests[0].comment_count = 1;

        assert!(app.inbox_store.changes(&app.pull_requests[0]).is_empty());
    }

    #[test]
    fn list_sort_moves_to_filter_prefix() {
        let mut app = list_test_app();
        let initial_key = app.sort_key;
        let initial_dir = app.sort_dir;

        app.handle_key_list(KeyEvent::new(KeyCode::Char('f'), KeyModifiers::NONE));
        app.handle_key_list(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::NONE));

        assert_ne!(app.sort_key, initial_key);

        app.handle_key_list(KeyEvent::new(KeyCode::Char('f'), KeyModifiers::NONE));
        app.handle_key_list(KeyEvent::new(KeyCode::Char('S'), KeyModifiers::NONE));

        assert_ne!(app.sort_dir, initial_dir);
    }

    #[test]
    fn list_ctrl_du_moves_selection_by_half_page() {
        let mut app = list_test_app();
        app.pull_requests = (1..=40)
            .map(|n| {
                let mut pr = make_pr();
                pr.number = n;
                pr
            })
            .collect();
        app.selected_index = 0;
        app.pr_version += 1;

        let half = (app.list_page_step() / 2).max(1);
        assert!(half > 0);

        app.handle_key_list(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::CONTROL));
        assert_eq!(app.selected_index, half);

        app.handle_key_list(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
        assert_eq!(app.selected_index, 0);
    }

    #[test]
    fn list_ctrl_d_does_not_open_draft_confirm() {
        let mut app = list_test_app();
        app.pull_requests[0].is_author = true;

        app.handle_key_list(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::CONTROL));

        assert!(!app.draft_confirm);
        assert_eq!(app.selected_index, 0);
    }

    fn official_stack_pr(number: u64, stack_number: u64, stack_position: u64) -> PullRequest {
        let mut pr = PullRequest::for_test("owner", "repo", number);
        pr.is_author = true;
        pr.stack_number = Some(stack_number);
        pr.stack_position = Some(stack_position);
        pr
    }

    #[test]
    fn stack_merge_top_index_walks_contiguous_mergeable_official_members() {
        let prs = vec![
            official_stack_pr(11, 100, 1),
            official_stack_pr(12, 100, 2),
            official_stack_pr(13, 100, 3),
        ];

        assert_eq!(stack_merge_top_index(0, &prs), Some(2));
        assert_eq!(stack_merge_top_index(1, &prs), Some(2));
        assert_eq!(stack_merge_top_index(2, &prs), None);
    }

    #[test]
    fn stack_merge_top_index_stops_at_blocked_or_gap_and_ignores_legacy_chains() {
        let mut draft_top = official_stack_pr(13, 100, 3);
        draft_top.draft = true;
        let prs = vec![
            official_stack_pr(11, 100, 1),
            official_stack_pr(12, 100, 2),
            draft_top,
        ];
        assert_eq!(stack_merge_top_index(0, &prs), Some(1));

        let mut auto_merge_mid = official_stack_pr(12, 100, 2);
        auto_merge_mid.auto_merge_enabled = true;
        let prs_auto = vec![
            official_stack_pr(11, 100, 1),
            auto_merge_mid,
            official_stack_pr(13, 100, 3),
        ];
        assert_eq!(stack_merge_top_index(0, &prs_auto), None);

        let prs_gap = vec![official_stack_pr(11, 100, 1), official_stack_pr(13, 100, 3)];
        assert_eq!(stack_merge_top_index(0, &prs_gap), None);

        let mut parent = PullRequest::for_test("owner", "repo", 1);
        parent.is_author = true;
        parent.head_ref_name = "parent".to_string();
        let mut child = PullRequest::for_test("owner", "repo", 2);
        child.is_author = true;
        child.base_ref_name = "parent".to_string();
        child.stacked_base_ref_name = "parent".to_string();
        assert_eq!(stack_merge_top_index(0, &[parent, child]), None);
    }

    #[test]
    fn bang_with_marked_same_stack_prs_collapses_to_highest_member() {
        let mut app = list_test_app();
        app.pull_requests = vec![official_stack_pr(11, 100, 1), official_stack_pr(12, 100, 2)];
        app.marked_prs = [0, 1].into_iter().collect();

        app.handle_key_list(KeyEvent::new(KeyCode::Char('!'), KeyModifiers::NONE));

        assert!(app.merge_popup);
        assert_eq!(
            app.merge_popup_mode,
            Some(MergePopupMode::Multiple {
                targets: vec![("owner".into(), "repo".into(), 12)],
                marked_count: 2,
            })
        );
    }

    #[test]
    fn bang_with_marked_prs_rejects_draft_or_auto_merge_target() {
        let mut app = list_test_app();
        let mut pr1 = official_stack_pr(11, 100, 1);
        pr1.draft = true;
        app.pull_requests = vec![pr1, official_stack_pr(12, 100, 2)];
        app.marked_prs = [0, 1].into_iter().collect();

        app.handle_key_list(KeyEvent::new(KeyCode::Char('!'), KeyModifiers::NONE));

        assert!(!app.merge_popup);
        assert_eq!(app.flash_message(), Some("#11: Cannot merge: PR is draft"));

        app.pull_requests[0].draft = false;
        app.pull_requests[1].auto_merge_enabled = true;
        app.handle_key_list(KeyEvent::new(KeyCode::Char('!'), KeyModifiers::NONE));

        assert!(!app.merge_popup);
        assert_eq!(
            app.flash_message(),
            Some("#12: auto-merge is already enabled")
        );
    }

    #[test]
    fn open_review_pr_focuses_diff_content_when_sidebar_is_hidden() {
        let mut app = list_test_app();
        app.pull_requests = vec![PullRequest::for_test("owner", "repo", 1)];
        app.review_sidebar_open = false;

        app.open_review_pr(0);

        assert!(matches!(app.screen, Screen::Review(0)));
        assert_eq!(app.diff_focus, DiffFocus::DiffContent);
    }

    #[test]
    fn d_with_marked_draft_prs_opens_confirm_and_queues_mark_ready() {
        let mut app = list_test_app();
        let mut pr1 = make_pr();
        pr1.number = 11;
        pr1.draft = true;
        let mut pr2 = make_pr();
        pr2.number = 12;
        pr2.draft = true;
        let mut cursor_pr = make_pr();
        cursor_pr.number = 99;
        cursor_pr.draft = false;
        app.pull_requests = vec![pr1, pr2, cursor_pr];
        app.marked_prs = [1, 0].into_iter().collect();
        app.selected_index = 2;

        app.handle_key_list(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::NONE));
        assert!(app.draft_confirm);
        assert!(app.pending_action.is_none());

        app.handle_draft_confirm_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));

        assert!(!app.draft_confirm);
        assert!(app.marked_prs.is_empty());
        assert_eq!(app.selected_index, 2);
        assert!(matches!(
            app.pending_action,
            Some(PendingAction::ToggleDraft {
                key: (_, _, 11),
                make_draft: false,
            })
        ));
        assert_eq!(app.queued_github_mutations.len(), 1);
        assert!(matches!(
            app.queued_github_mutations.front(),
            Some(PendingAction::ToggleDraft {
                key: (_, _, 12),
                make_draft: false,
            })
        ));
    }

    #[test]
    fn d_with_marked_ready_prs_opens_confirm_and_queues_convert_to_draft() {
        let mut app = list_test_app();
        let mut pr1 = make_pr();
        pr1.number = 21;
        pr1.draft = false;
        let mut pr2 = make_pr();
        pr2.number = 22;
        pr2.draft = false;
        app.pull_requests = vec![pr1, pr2];
        app.marked_prs = [0, 1].into_iter().collect();

        app.handle_key_list(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::NONE));
        assert!(app.draft_confirm);

        app.handle_draft_confirm_key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE));

        assert!(!app.draft_confirm);
        assert!(app.marked_prs.is_empty());
        assert!(matches!(
            app.pending_action,
            Some(PendingAction::ToggleDraft {
                key: (_, _, 21),
                make_draft: true,
            })
        ));
        assert!(matches!(
            app.queued_github_mutations.front(),
            Some(PendingAction::ToggleDraft {
                key: (_, _, 22),
                make_draft: true,
            })
        ));
    }

    #[test]
    fn d_with_marked_prs_esc_preserves_marked_prs() {
        let mut app = list_test_app();
        let mut pr1 = make_pr();
        pr1.number = 11;
        pr1.draft = true;
        let mut pr2 = make_pr();
        pr2.number = 12;
        pr2.draft = true;
        app.pull_requests = vec![pr1, pr2];
        app.marked_prs = [0, 1].into_iter().collect();

        app.handle_key_list(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::NONE));
        assert!(app.draft_confirm);

        app.handle_draft_confirm_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));

        assert!(!app.draft_confirm);
        assert_eq!(app.marked_prs.len(), 2);
        assert!(app.pending_action.is_none());
        assert!(app.queued_github_mutations.is_empty());
    }

    #[test]
    fn d_with_single_marked_pr_targets_marked_pr_not_cursor_and_clears_mark() {
        let mut app = list_test_app();
        let mut marked = make_pr();
        marked.number = 11;
        marked.draft = true;
        let mut cursor = make_pr();
        cursor.number = 22;
        cursor.draft = false;
        app.pull_requests = vec![marked, cursor];
        app.marked_prs = [0].into_iter().collect();
        app.selected_index = 1;

        app.handle_key_list(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::NONE));
        assert!(app.draft_confirm);

        app.handle_draft_confirm_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));

        assert!(!app.draft_confirm);
        assert!(app.marked_prs.is_empty());
        assert!(matches!(
            app.pending_action,
            Some(PendingAction::ToggleDraft {
                key: (_, _, 11),
                make_draft: false,
            })
        ));
    }

    #[test]
    fn d_opens_draft_confirm_for_other_authors_pr() {
        let mut app = list_test_app();
        app.pull_requests[0].is_author = false;
        app.pull_requests[0].author = "alice".to_string();

        app.handle_key_list(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::NONE));

        assert!(app.draft_confirm);
        assert!(app.flash_message.is_none());

        app.handle_draft_confirm_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(!app.draft_confirm);
        assert!(matches!(
            app.pending_action,
            Some(PendingAction::ToggleDraft {
                key: (_, _, 1),
                make_draft: true,
            })
        ));
    }

    #[test]
    fn d_with_marked_prs_allows_other_authors_and_rejects_mixed_draft_and_closed() {
        let mut app = list_test_app();
        let mut pr1 = make_pr();
        pr1.number = 11;
        pr1.draft = true;
        let mut pr2 = make_pr();
        pr2.number = 12;
        pr2.draft = false;
        app.pull_requests = vec![pr1, pr2];
        app.marked_prs = [0, 1].into_iter().collect();

        app.handle_key_list(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::NONE));
        assert!(!app.draft_confirm);
        assert_eq!(
            app.flash_message(),
            Some("Selected PRs mix draft and ready")
        );

        app.pull_requests[1].draft = true;
        app.pull_requests[1].is_author = false;
        app.pull_requests[1].author = "alice".to_string();
        app.handle_key_list(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::NONE));
        assert!(app.draft_confirm);
        app.close_draft_confirm();

        app.pull_requests[1].state = crate::types::PrState::Closed;
        app.handle_key_list(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::NONE));
        assert!(!app.draft_confirm);
        assert_eq!(app.flash_message(), Some("#12: PR is not open"));
    }

    #[test]
    fn esc_clears_marked_prs_before_clearing_search_query() {
        let mut app = list_test_app();
        let mut pr1 = make_pr();
        pr1.number = 11;
        pr1.title = "fix(payment): retry timeout".to_string();
        let mut pr2 = make_pr();
        pr2.number = 12;
        pr2.title = "feat(payment): add webhook".to_string();
        app.pull_requests = vec![pr1, pr2];
        textarea_set(&mut app.search.text, "payment");
        app.marked_prs = [0, 1].into_iter().collect();

        // First Esc clears marked PRs while keeping the active search query.
        app.handle_key_list(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert!(app.marked_prs.is_empty());
        assert_eq!(app.search.query(), "payment");

        // Second Esc clears the search query.
        app.handle_key_list(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert!(app.search.query().is_empty());
    }
}
