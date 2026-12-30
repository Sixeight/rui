use super::*;
use crate::types::PendingReviewCommentPresentation as _;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

impl App {
    pub(super) fn handle_comment_editing_key(&mut self, key: KeyEvent) -> bool {
        if !self.comment_editing {
            return false;
        }

        if self.mention_active {
            if is_newline_key(key) {
                self.mention_active = false;
                self.mention_candidates.clear();
                self.mention_index = 0;
            } else {
                match key.code {
                    KeyCode::Esc => {
                        self.mention_active = false;
                        self.mention_candidates.clear();
                        self.mention_index = 0;
                        return true;
                    }
                    KeyCode::Tab | KeyCode::Down => {
                        if !self.mention_candidates.is_empty() {
                            self.mention_index =
                                (self.mention_index + 1) % self.mention_candidates.len();
                        }
                        return true;
                    }
                    KeyCode::BackTab | KeyCode::Up => {
                        if !self.mention_candidates.is_empty() {
                            let len = self.mention_candidates.len();
                            self.mention_index =
                                self.mention_index.checked_sub(1).unwrap_or(len - 1);
                        }
                        return true;
                    }
                    KeyCode::Enter => {
                        self.complete_mention();
                        return true;
                    }
                    KeyCode::Char(_) | KeyCode::Backspace => {
                        self.comment.input(key);
                        self.update_mention_candidates();
                        return true;
                    }
                    _ => {
                        self.mention_active = false;
                        self.mention_candidates.clear();
                        self.mention_index = 0;
                    }
                }
            }
        }

        let width = self.text_input_width();
        match key.code {
            KeyCode::Esc => {
                if self.editing_pending_comment.take().is_none() {
                    let comment_body = textarea_text(&self.comment);
                    if !comment_body.is_empty()
                        && let Some(key) = comment_draft_key(&self.comment_target)
                    {
                        self.review.save_draft(key, comment_body);
                    }
                }
                self.reset_comment_editing();
            }
            _ if !self.comment_preview && is_newline_key(key) => {
                self.comment.insert_newline();
            }
            _ if !self.comment_preview
                && super::keys_editing::apply_visual_move(&mut self.comment, width, key) => {}
            KeyCode::Enter if !self.comment_preview => {
                self.submit_comment_input();
            }
            KeyCode::Tab | KeyCode::BackTab if !self.comment_preview => {
                self.cycle_comment_snippet(key.code == KeyCode::BackTab);
            }
            KeyCode::Char('e') if key.modifiers.contains(KeyModifiers::ALT) => {
                self.launch_editor = true;
            }
            KeyCode::Char('p') if key.modifiers.contains(KeyModifiers::ALT) => {
                self.comment_preview = !self.comment_preview;
            }
            _ => {
                self.comment.input(key);
                if let KeyCode::Char('@') = key.code {
                    let candidates = self.collect_mention_candidates("");
                    if !candidates.is_empty() {
                        self.mention_active = true;
                        self.mention_candidates = candidates;
                        self.mention_index = 0;
                    }
                }
            }
        }

        true
    }

    pub(super) fn handle_review_summary_key(&mut self, key: KeyEvent) -> bool {
        if !self.review_summary_open {
            return false;
        }

        if let Some(index) = self.popup_list_target(
            key,
            self.review_summary_selected,
            self.review.pending_comments.len(),
        ) {
            self.review_summary_selected = index;
            return true;
        }
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => {
                self.review_summary_open = false;
            }
            KeyCode::Char('e') => {
                self.begin_edit_pending_comment(self.review_summary_selected);
            }
            KeyCode::Char('l') | KeyCode::Right => {
                self.jump_to_pending_comment(self.review_summary_selected);
            }
            KeyCode::Char('d') => {
                let count = self.review.pending_comments.len();
                if count > 0 {
                    self.review.remove_comment(self.review_summary_selected);
                    self.versions.bump_comments();
                    let new_count = self.review.pending_comments.len();
                    if new_count == 0 {
                        self.review_summary_open = false;
                    } else if self.review_summary_selected >= new_count {
                        self.review_summary_selected = new_count - 1;
                    }
                }
            }
            KeyCode::Enter => {
                if self.local_mode {
                    self.copy_pending_comments_for_agent();
                    return true;
                }
                let has_blocker = self.review.pending_comments.iter().any(|c| {
                    let body = c.body.trim_start().to_lowercase();
                    body.starts_with("[blocker]") || body.starts_with("[must]")
                });
                self.submit_state.event = if has_blocker {
                    ReviewEvent::RequestChanges
                } else {
                    ReviewEvent::Comment
                };
                self.review_summary_open = false;
                self.submit_state.open = true;
                self.submit_state.focus = SubmitFocus::Body;
            }
            _ => {}
        }

        true
    }

    pub(super) fn handle_draft_confirm_key(&mut self, key: KeyEvent) -> bool {
        if !self.draft_confirm {
            return false;
        }

        match key.code {
            KeyCode::Enter | KeyCode::Char('y') => {
                let target = self.draft_confirm_target.take();
                self.draft_confirm = false;
                if let Some(target) = target {
                    for key in target.targets {
                        self.queued_github_mutations
                            .push_back(PendingAction::ToggleDraft {
                                key,
                                make_draft: target.make_draft,
                            });
                    }
                    self.release_queued_github_mutation();
                    if target.clear_marks {
                        self.marked_prs.clear();
                    }
                } else if let Some(pr) = self.pull_requests.get(self.selected_index) {
                    self.pending_action = Some(PendingAction::ToggleDraft {
                        key: (pr.owner.clone(), pr.repo.clone(), pr.number),
                        make_draft: !pr.draft,
                    });
                }
            }
            KeyCode::Esc | KeyCode::Char('n') | KeyCode::Char('q') => {
                self.close_draft_confirm();
            }
            _ => {}
        }

        true
    }

    pub(super) fn handle_close_confirm_key(&mut self, key: KeyEvent) -> bool {
        if !self.close_confirm {
            return false;
        }

        match key.code {
            KeyCode::Enter | KeyCode::Char('y') => {
                let target = self.close_confirm_target.take();
                self.close_confirm = false;
                self.pending_action = Some(PendingAction::ClosePr(target));
            }
            KeyCode::Esc | KeyCode::Char('n') | KeyCode::Char('q') => {
                self.close_close_confirm();
            }
            _ => {}
        }

        true
    }

    pub(super) fn handle_leave_review_confirm_key(&mut self, key: KeyEvent) -> bool {
        let Some(target) = self.leave_review_confirm else {
            return false;
        };

        match key.code {
            KeyCode::Enter | KeyCode::Char('y') => {
                self.leave_review_confirm = None;
                match target {
                    LeaveReview::Screen => self.leave_review_screen(),
                    LeaveReview::ReviewMode => self.discard_review_mode(),
                    LeaveReview::App => self.running = false,
                }
            }
            KeyCode::Esc | KeyCode::Char('n') => {
                self.leave_review_confirm = None;
            }
            _ => {}
        }

        true
    }

    pub(super) fn handle_rerequest_confirm_key(&mut self, key: KeyEvent) -> bool {
        if !self.rerequest_confirm {
            return false;
        }

        match key.code {
            KeyCode::Enter | KeyCode::Char('y') => self.confirm_rerequest_reviewers(),
            KeyCode::Esc | KeyCode::Char('n') | KeyCode::Char('q') => {
                self.rerequest_confirm = false;
            }
            _ => {}
        }

        true
    }

    pub(super) fn request_quit(&mut self) {
        if self.review.pending_comments.is_empty() {
            self.running = false;
        } else {
            self.leave_review_confirm = Some(LeaveReview::App);
        }
    }

    pub(super) fn handle_review_summary_shortcut(&mut self, key: KeyEvent) -> bool {
        if matches!(self.screen, Screen::Review(_))
            && self.review.reviewing
            && key.code == KeyCode::Char('R')
        {
            self.review_summary_open = true;
            self.review_summary_selected = 0;
            return true;
        }
        false
    }

    fn copy_pending_comments_for_agent(&mut self) {
        let count = self.review.pending_comments.len();
        if let Some(prompt) = format_pending_comment_prompts(&self.review.pending_comments) {
            copy_to_clipboard(&prompt);
            let label = if count == 1 { "comment" } else { "comments" };
            self.flash_message = Some((
                format!("Copied {count} {label} for agent"),
                self.tick_count + 25,
            ));
        }
        if count > 0 {
            self.versions.bump_comments();
        }
        self.review.cancel();
        self.clamp_diff_scroll();
        self.review_summary_open = false;
        self.review_summary_selected = 0;
        self.review_summary_scroll.set(0);
    }

    fn jump_to_pending_comment(&mut self, index: usize) {
        let Some(pending) = self.review.pending_comments.get(index).cloned() else {
            return;
        };
        let Some(file_index) = self
            .diff_files()
            .iter()
            .position(|file| file.path == pending.path)
        else {
            self.set_flash_message("File is not in current diff".to_string());
            return;
        };

        self.review_summary_open = false;
        self.close_markdown_preview();
        self.diff_focus = DiffFocus::DiffContent;
        if let Some(diff_idx) =
            self.diff_idx_for_line(file_index, pending.line, None, &pending.side)
        {
            self.jump_to_diff_target(MovedJumpTarget {
                file_index,
                diff_idx,
            });
        } else {
            self.push_jump_mark();
            self.reveal_file_in_file_list(file_index);
            self.pr_panel_view = PrPanelView::None;
            self.diff_file_index = file_index;
            self.focused_dir = None;
            self.reset_diff_scroll();
            self.request_bg_annotation(file_index);
        }
    }

    fn reset_comment_editing(&mut self) {
        self.comment = TextArea::default();
        self.comment_editing = false;
        self.comment_target = CommentTarget::None;
        self.editing_pending_comment = None;
        self.comment_preview = false;
    }

    fn pending_comment_from_target(&self, body: String) -> Option<PendingReviewComment> {
        if let CommentTarget::Reply { comment_id } = &self.comment_target {
            let (path, line, side) = self
                .find_thread_by_comment_id(*comment_id)
                .map(|t| (t.path.clone(), t.line, t.side.clone()))
                .unwrap_or_default();
            Some(PendingReviewComment {
                id: 0,
                path,
                line,
                side,
                body,
                start_line: None,
                start_side: None,
                in_reply_to: Some(*comment_id),
            })
        } else {
            pending_review_comment_from_target(&self.comment_target, body)
        }
    }

    fn queue_pending_comment(&mut self, body: String) -> bool {
        let Some(pending) = self.pending_comment_from_target(body) else {
            return false;
        };
        let display_lines = pending.display_lines();
        self.review.add_pending_comment(pending);
        self.versions.bump_comments();
        self.reset_comment_editing();
        self.diff_cursor += display_lines;
        self.clamp_diff_scroll();
        true
    }

    #[cfg(test)]
    pub(super) fn handle_paste(&mut self, text: &str) {
        let _ = self.handle_paste_for_loop(text);
    }

    pub(super) fn handle_paste_for_loop(&mut self, text: &str) -> bool {
        if self.paste_agent_switcher(text) {
            return true;
        }
        match self.paste_agent_terminal_outcome(text) {
            super::agent_terminal::AgentInputOutcome::Ignored => {}
            super::agent_terminal::AgentInputOutcome::Forwarded => return false,
            super::agent_terminal::AgentInputOutcome::Redraw => return true,
        }
        if self.blocking_operation().is_some() || self.error_message.is_some() {
            return false;
        }
        let normalized = normalize_newlines(text);
        let single_line = normalized.replace('\n', "");
        match self.active_overlay() {
            Some(OverlayState::CommentEditing) => {
                self.comment.insert_str(&normalized);
            }
            Some(OverlayState::SubmitPopup) if self.submit_state.focus == SubmitFocus::Body => {
                self.submit_state.body.insert_str(&normalized);
            }
            Some(OverlayState::MergePopup) if self.merge_state.focus == MergeFocus::Body => {
                self.merge_state.body.insert_str(&normalized);
            }
            Some(OverlayState::UrlInput) => {
                self.url_input.insert_str(&single_line);
            }
            Some(OverlayState::AgentInstruction) => {
                self.agent_instruction.insert_str(&normalized);
            }
            Some(OverlayState::AgentList) => {
                if self.agent_list.worktree_form.is_some() {
                    self.paste_agent_worktree_branch(&single_line);
                } else if self.agent_list.search.editing && self.agent_list.stop_target.is_none() {
                    self.agent_list.search.text.insert_str(&single_line);
                    self.clamp_agent_selection();
                }
            }
            Some(OverlayState::ListActions) if self.list_action_searching => {
                self.list_action_search.push_str(&single_line);
                self.list_action_popup_index = 0;
            }
            Some(OverlayState::LabelEditor) => self.paste_label_editor_search(&single_line),
            Some(OverlayState::Sections) => self.paste_section_input(&single_line),
            Some(OverlayState::UrlSelector) if self.code_nav.url_selector_searching => {
                self.code_nav.url_selector_search.push_str(&single_line);
                self.code_nav.url_selector_index = 0;
                self.set_popup_list_scroll(0);
            }
            Some(OverlayState::Help) if self.help.search_editing => {
                self.help.query.push_str(&single_line);
                self.help.scroll.set(0);
                self.help.selected = 0;
                self.help.follow_selection.set(true);
            }
            Some(OverlayState::CiPopup) if self.ci_popup.search.editing => {
                self.ci_popup.search.text.insert_str(&single_line);
                self.ensure_ci_selection_is_visible();
            }
            Some(OverlayState::SymbolOutline) if self.code_nav.symbol_outline_search.editing => {
                self.code_nav
                    .symbol_outline_search
                    .text
                    .insert_str(&single_line);
                self.code_nav.symbol_outline_index = 0;
            }
            None if self.search.editing => {
                self.search.completion = None;
                self.search.text.insert_str(&single_line);
                self.clamp_selection();
            }
            None if self.diff_search.editing => {
                self.diff_search.completion_base = None;
                self.diff_search.text.insert_str(&single_line);
            }
            _ => {}
        }
        true
    }

    pub(super) fn submit_comment_input(&mut self) {
        let comment_body = textarea_text(&self.comment);
        if comment_body.is_empty() {
            return;
        }

        if let Some((index, mut original)) = self.editing_pending_comment.take() {
            if let Some(existing) = self
                .review
                .pending_comments
                .get_mut(index)
                .filter(|item| item.id == original.id && item.path == original.path)
            {
                existing.body = comment_body;
            } else {
                original.body = comment_body;
                self.review.pending_comments.push(original);
            }
            self.versions.bump_comments();
            self.reset_comment_editing();
            return;
        }

        if self.local_mode && !self.review.reviewing {
            if let Some(prompt) = format_comment_prompt(&self.comment_target, &comment_body) {
                copy_to_clipboard(&prompt);
                self.flash_message = Some(("Copied prompt".to_string(), self.tick_count + 25));
            }
            self.reset_comment_editing();
            return;
        }

        if self.review.reviewing {
            if self.queue_pending_comment(comment_body) {
                return;
            }
            if self.local_mode {
                self.reset_comment_editing();
            } else {
                self.pending_action = Some(PendingAction::PostComment);
            }
            return;
        }

        self.pending_action = Some(PendingAction::PostComment);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    fn test_local_repo() -> crate::local::LocalRepo {
        crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        }
    }

    #[test]
    fn paste_reaches_each_text_input() {
        for target in 0..12 {
            let mut app = App::new_test(test_local_repo());
            match target {
                0 => app.comment_editing = true,
                1 => {
                    app.submit_state.open = true;
                    app.submit_state.focus = SubmitFocus::Body;
                }
                2 => {
                    app.merge_state.open = true;
                    app.merge_state.focus = MergeFocus::Body;
                }
                3 => app.url_input_popup = true,
                4 => app.search.editing = true,
                5 => app.diff_search.editing = true,
                6 => {
                    app.ci_popup.open = true;
                    app.ci_popup.search.editing = true;
                }
                7 => {
                    app.code_nav.symbol_outline_open = true;
                    app.code_nav.symbol_outline_search.editing = true;
                }
                8 => app.agent_instruction_popup = true,
                9 => {
                    app.list_action_popup = true;
                    app.list_action_searching = true;
                }
                10 => {
                    app.code_nav.url_selector_open = true;
                    app.code_nav.url_selector_searching = true;
                }
                11 => {
                    app.help.open = true;
                    app.help.search_editing = true;
                }
                _ => unreachable!(),
            }
            app.handle_paste("日本語?Q\r\n続き\r末尾");
            let actual = match target {
                0 => textarea_text(&app.comment),
                1 => textarea_text(&app.submit_state.body),
                2 => textarea_text(&app.merge_state.body),
                3 => textarea_text(&app.url_input),
                4 => textarea_text(&app.search.text),
                5 => textarea_text(&app.diff_search.text),
                6 => textarea_text(&app.ci_popup.search.text),
                7 => textarea_text(&app.code_nav.symbol_outline_search.text),
                8 => textarea_text(&app.agent_instruction),
                9 => app.list_action_search.clone(),
                10 => app.code_nav.url_selector_search.clone(),
                11 => app.help.query.clone(),
                _ => unreachable!(),
            };
            let expected = if matches!(target, 0 | 1 | 2 | 8) {
                "日本語?Q\n続き\n末尾"
            } else {
                "日本語?Q続き末尾"
            };
            assert_eq!(actual, expected, "input target {target}");
            assert!(app.pending_action.is_none());
            assert!(app.running);
        }
    }

    #[test]
    fn paste_does_not_modify_input_behind_an_overlay() {
        let mut app = App::new_test(test_local_repo());
        app.comment_editing = true;
        app.help.open = true;
        app.handle_paste("hidden");
        assert!(textarea_is_empty(&app.comment));
        assert!(app.help.query.is_empty());
        app.help.search_editing = true;
        app.handle_paste("visible");
        assert_eq!(app.help.query, "visible");
        assert!(textarea_is_empty(&app.comment));
    }

    #[test]
    fn paste_does_not_modify_input_during_blocking_operation_or_error() {
        let mut app = App::new_test(test_local_repo());
        app.comment_editing = true;
        app.error_message = Some("error".into());
        app.handle_paste("hidden");
        assert!(textarea_is_empty(&app.comment));
        app.error_message = None;
        app.local_checkout_operation = Some(ActiveOperation::LoadingWorktreeDiff);
        app.handle_paste("hidden");
        assert!(textarea_is_empty(&app.comment));
    }

    #[test]
    fn shift_enter_ctrl_j_fallback_inserts_newline_while_comment_editing() {
        let mut app = App::new_test(test_local_repo());
        app.comment_editing = true;
        app.comment_target = CommentTarget::PrLevel;

        app.handle_key(KeyEvent::new(
            KeyCode::Char('j'),
            KeyModifiers::CONTROL | KeyModifiers::SHIFT,
        ));

        assert_eq!(textarea_text(&app.comment), "\n");
        assert!(app.comment_editing);
        assert!(app.pending_action.is_none());
    }

    #[test]
    fn modified_enter_inserts_newline_while_comment_editing() {
        let mut app = App::new_test(test_local_repo());
        app.comment_editing = true;
        app.comment_target = CommentTarget::PrLevel;

        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::CONTROL));

        assert_eq!(textarea_text(&app.comment), "\n");
        assert!(app.comment_editing);
        assert!(app.pending_action.is_none());
    }

    #[test]
    fn draft_confirmation_captures_the_pr_under_the_cursor() {
        let mut app = App::new_test(test_local_repo());
        let mut first = PullRequest::for_test("owner", "repo", 1);
        first.draft = true;
        let mut second = PullRequest::for_test("owner", "repo", 2);
        second.draft = true;
        app.pull_requests = vec![first, second];
        app.selected_index = 1;
        app.draft_confirm = true;

        app.handle_draft_confirm_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        app.selected_index = 0;

        assert!(matches!(
            app.pending_action,
            Some(PendingAction::ToggleDraft {
                key: (_, _, 2),
                make_draft: false,
            })
        ));
    }

    /// The key people actually reach for. Whether its Shift survives the trip
    /// is up to the terminal — under tmux it takes `extended-keys always` —
    /// but once it arrives, it has to insert a newline rather than submit.
    #[test]
    fn shift_enter_inserts_newline_while_comment_editing() {
        let mut app = App::new_test(test_local_repo());
        app.comment_editing = true;
        app.comment_target = CommentTarget::PrLevel;

        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::SHIFT));

        assert_eq!(textarea_text(&app.comment), "\n");
        assert!(app.comment_editing);
        assert!(app.pending_action.is_none());
    }

    #[test]
    fn ctrl_m_inserts_newline_while_comment_editing() {
        let mut app = App::new_test(test_local_repo());
        app.comment_editing = true;
        app.comment_target = CommentTarget::PrLevel;

        app.handle_key(KeyEvent::new(KeyCode::Char('m'), KeyModifiers::CONTROL));

        assert_eq!(textarea_text(&app.comment), "\n");
        assert!(app.comment_editing);
        assert!(app.pending_action.is_none());
    }

    #[test]
    fn local_review_mode_collects_multiple_comments_for_agent_copy() {
        let mut app = App::new_test(test_local_repo());
        app.screen = Screen::Review(0);
        app.local_mode = true;

        app.handle_key(KeyEvent::new(KeyCode::Char('R'), KeyModifiers::NONE));
        assert!(app.review.reviewing);

        for (target, body) in [
            (
                CommentTarget::Line {
                    path: "src/app.rs".to_string(),
                    line: 12,
                    side: "RIGHT".to_string(),
                    start_line: None,
                    start_side: None,
                },
                "Fix this branch",
            ),
            (
                CommentTarget::File {
                    path: "src/lib.rs".to_string(),
                },
                "Please keep this file small",
            ),
        ] {
            app.comment_target = target;
            app.comment_editing = true;
            textarea_set(&mut app.comment, body);
            app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        }

        assert_eq!(app.review.pending_comments.len(), 2);
        assert!(!app.comment_editing);

        app.handle_key(KeyEvent::new(KeyCode::Char('R'), KeyModifiers::NONE));
        assert!(app.review_summary_open);

        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(!app.review_summary_open);
        assert!(!app.review.reviewing);
        assert!(app.review.pending_comments.is_empty());
    }

    #[test]
    fn review_summary_e_edits_selected_pending_comment_in_place_and_returns_to_summary() {
        let mut app = App::new_test(test_local_repo());
        app.screen = Screen::Review(0);
        app.review.start();
        let first_id = app.review.add_pending_comment(PendingReviewComment {
            id: 0,
            path: "src/app.rs".to_string(),
            line: Some(15),
            side: "RIGHT".to_string(),
            body: "Original comment".to_string(),
            start_line: Some(12),
            start_side: Some("RIGHT".to_string()),
            in_reply_to: None,
        });
        let second_id = app.review.add_pending_comment(PendingReviewComment {
            id: 0,
            path: "src/lib.rs".to_string(),
            line: None,
            side: String::new(),
            body: "Second comment".to_string(),
            start_line: None,
            start_side: None,
            in_reply_to: None,
        });
        app.review_summary_open = true;
        app.review_summary_selected = 0;

        app.handle_key(KeyEvent::new(KeyCode::Char('e'), KeyModifiers::NONE));

        assert!(app.comment_editing);
        assert!(app.review_summary_open);
        assert_eq!(textarea_text(&app.comment), "Original comment");
        assert_eq!(
            app.comment_target,
            CommentTarget::Line {
                path: "src/app.rs".to_string(),
                line: 15,
                side: "RIGHT".to_string(),
                start_line: Some(12),
                start_side: Some("RIGHT".to_string()),
            }
        );

        textarea_set(&mut app.comment, "Updated comment");
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));

        assert!(!app.comment_editing);
        assert!(app.review_summary_open);
        assert_eq!(app.review.pending_comments.len(), 2);
        assert_eq!(app.review.pending_comments[0].id, first_id);
        assert_eq!(app.review.pending_comments[0].body, "Updated comment");
        assert_eq!(app.review.pending_comments[0].start_line, Some(12));
        assert_eq!(
            app.review.pending_comments[0].start_side.as_deref(),
            Some("RIGHT")
        );
        assert_eq!(app.review.pending_comments[1].id, second_id);
        assert_eq!(app.review_summary_selected, 0);
    }

    #[test]
    fn review_summary_e_cancel_with_esc_preserves_original_pending_comment() {
        let mut app = App::new_test(test_local_repo());
        app.screen = Screen::Review(0);
        app.review.start();
        app.review.add_pending_comment(PendingReviewComment {
            id: 0,
            path: "src/app.rs".to_string(),
            line: Some(15),
            side: "RIGHT".to_string(),
            body: "Keep me".to_string(),
            start_line: None,
            start_side: None,
            in_reply_to: None,
        });
        app.review_summary_open = true;
        app.review_summary_selected = 0;

        app.handle_key(KeyEvent::new(KeyCode::Char('e'), KeyModifiers::NONE));
        assert!(app.comment_editing);

        textarea_set(&mut app.comment, "Discarded edit");
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));

        assert!(!app.comment_editing);
        assert!(app.review_summary_open);
        assert_eq!(app.review.pending_comments.len(), 1);
        assert_eq!(app.review.pending_comments[0].body, "Keep me");
    }

    #[test]
    fn review_summary_l_jumps_to_selected_line_comment_in_diff() {
        let mut app = App::new_test(test_local_repo());
        app.screen = Screen::Review(0);
        app.hide_viewed = true;
        let mut second = DiffFile::from_patch(
            "src/second.rs",
            "@@ -1,2 +1,3 @@\n line1\n+added_line\n line2",
            "modified",
        );
        second.viewed = true;
        app.set_diff_files_for_test(vec![
            DiffFile::from_patch("src/first.rs", "@@ -1,1 +1,1 @@\n-a\n+b", "modified"),
            second,
        ]);
        app.diff_file_index = 0;
        app.diff_focus = DiffFocus::FileList;
        app.review.start();
        app.review.add_pending_comment(PendingReviewComment {
            id: 0,
            path: "src/second.rs".to_string(),
            line: Some(2),
            side: "RIGHT".to_string(),
            body: "Check this added line".to_string(),
            start_line: None,
            start_side: None,
            in_reply_to: None,
        });
        app.review_summary_open = true;
        app.review_summary_selected = 0;

        app.handle_key(KeyEvent::new(KeyCode::Char('l'), KeyModifiers::NONE));

        assert!(!app.review_summary_open);
        assert_eq!(app.diff_file_index, 1);
        assert_eq!(app.diff_focus, DiffFocus::DiffContent);
        assert!(!app.hide_viewed);
        assert_eq!(
            app.pending_diff_jump.map(|(target, _)| target),
            Some(MovedJumpTarget {
                file_index: 1,
                diff_idx: 2,
            })
        );
    }

    #[test]
    fn review_summary_l_jumps_to_file_level_comment_and_reveals_file() {
        let mut app = App::new_test(test_local_repo());
        app.screen = Screen::Review(0);
        app.hide_viewed = true;
        let mut second = DiffFile::from_patch("src/second.rs", "@@ -1 +1 @@\n-c\n+d", "modified");
        second.viewed = true;
        app.set_diff_files_for_test(vec![
            DiffFile::from_patch("src/first.rs", "@@ -1 +1 @@\n-a\n+b", "modified"),
            second,
        ]);
        app.diff_file_index = 0;
        app.diff_focus = DiffFocus::FileList;
        app.pr_panel_view = PrPanelView::Conversation;
        app.review.start();
        app.review.add_pending_comment(PendingReviewComment {
            id: 0,
            path: "src/second.rs".to_string(),
            line: None,
            side: String::new(),
            body: "File level note".to_string(),
            start_line: None,
            start_side: None,
            in_reply_to: None,
        });
        app.review_summary_open = true;
        app.review_summary_selected = 0;

        app.handle_key(KeyEvent::new(KeyCode::Char('l'), KeyModifiers::NONE));

        assert!(!app.review_summary_open);
        assert_eq!(app.diff_file_index, 1);
        assert_eq!(app.diff_focus, DiffFocus::DiffContent);
        assert_eq!(app.pr_panel_view, PrPanelView::None);
        assert!(!app.hide_viewed);
    }

    #[test]
    fn review_summary_l_flashes_when_file_is_not_in_current_diff() {
        let mut app = App::new_test(test_local_repo());
        app.screen = Screen::Review(0);
        app.set_diff_files_for_test(vec![DiffFile::from_patch(
            "src/first.rs",
            "@@ -1 +1 @@\n-a\n+b",
            "modified",
        )]);
        app.review.start();
        app.review.add_pending_comment(PendingReviewComment {
            id: 0,
            path: "src/missing.rs".to_string(),
            line: Some(1),
            side: "RIGHT".to_string(),
            body: "Not in current commit diff".to_string(),
            start_line: None,
            start_side: None,
            in_reply_to: None,
        });
        app.review_summary_open = true;
        app.review_summary_selected = 0;

        app.handle_key(KeyEvent::new(KeyCode::Char('l'), KeyModifiers::NONE));

        assert!(app.review_summary_open);
        assert_eq!(app.flash_message(), Some("File is not in current diff"));
    }

    #[test]
    fn paste_clears_search_completion_and_tab_does_not_panic_on_multibyte_text() {
        let mut app = App::new_test(test_local_repo());
        app.screen = Screen::List;
        app.pull_requests = vec![PullRequest::for_test("owner", "repo", 1)];
        app.search.start_editing();
        app.search.completion = Some(crate::app::search_state::CompletionState {
            word_base: "is:o".to_string(),
            word_start: 0,
            word_end: 4,
        });

        app.handle_paste("日本語");
        assert!(app.search.completion.is_none());

        app.handle_search_editing_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE));
    }
}
