use super::*;
use crossterm::event::{KeyCode, KeyModifiers};

fn key_interaction_name(code: KeyCode, text_input: bool) -> &'static str {
    if text_input {
        return "text_input";
    }
    match code {
        KeyCode::Up
        | KeyCode::Down
        | KeyCode::Left
        | KeyCode::Right
        | KeyCode::Home
        | KeyCode::End
        | KeyCode::PageUp
        | KeyCode::PageDown => "navigate",
        KeyCode::Enter => "confirm",
        KeyCode::Esc => "dismiss",
        KeyCode::Char(_) => "shortcut",
        _ => "input",
    }
}

pub(super) const MERGE_FOCUS_ORDER: [MergeFocus; 3] = [
    MergeFocus::MethodSquash,
    MergeFocus::MethodMerge,
    MergeFocus::MethodRebase,
];

const MERGE_STACK_FOCUS_ORDER: [MergeFocus; 5] = [
    MergeFocus::ScopeSingle,
    MergeFocus::ScopeStack,
    MergeFocus::MethodSquash,
    MergeFocus::MethodMerge,
    MergeFocus::MethodRebase,
];

pub(super) fn cycle_merge_focus_with_stack(
    current: MergeFocus,
    reverse: bool,
    has_stack_scope: bool,
) -> MergeFocus {
    let order: &[MergeFocus] = if has_stack_scope {
        &MERGE_STACK_FOCUS_ORDER
    } else {
        &MERGE_FOCUS_ORDER
    };
    let Some(idx) = order.iter().position(|focus| *focus == current) else {
        return MergeFocus::Body;
    };
    if reverse {
        if idx == 0 {
            MergeFocus::Body
        } else {
            order[idx - 1]
        }
    } else if idx + 1 == order.len() {
        MergeFocus::Body
    } else {
        order[idx + 1]
    }
}

pub(super) fn apply_merge_focus_selection(focus: MergeFocus, method: MergeMethod) -> MergeMethod {
    match focus {
        MergeFocus::MethodSquash => MergeMethod::Squash,
        MergeFocus::MethodMerge => MergeMethod::Merge,
        MergeFocus::MethodRebase => MergeMethod::Rebase,
        MergeFocus::Body | MergeFocus::ScopeSingle | MergeFocus::ScopeStack => method,
    }
}

pub(super) fn should_cycle_merge_snippet(merge_body: &str, snippets: &[String]) -> bool {
    merge_body.is_empty() || snippets.iter().any(|snippet| merge_body == snippet)
}

impl App {
    pub(super) fn toggle_repo_agent(&mut self) {
        let identity = rui_core::background_agent::repo_agent_identity(
            &self.local_repo.owner,
            &self.local_repo.repo,
        );
        if !self.hide_agent_terminal_showing(&identity) {
            self.open_repo_agent();
        }
    }

    pub(crate) fn handle_key(&mut self, key: crossterm::event::KeyEvent) -> bool {
        self.handle_key_inner(key, true)
    }

    pub(super) fn handle_key_for_loop(&mut self, key: crossterm::event::KeyEvent) -> bool {
        self.handle_key_inner(key, false)
    }

    fn handle_key_inner(
        &mut self,
        key: crossterm::event::KeyEvent,
        count_forwarded_as_changed: bool,
    ) -> bool {
        if self.handle_agent_switcher_key(key) {
            return true;
        }
        if matches!(key.code, KeyCode::Char('r' | 'R'))
            && key.modifiers.contains(KeyModifiers::ALT)
            && !key.modifiers.contains(KeyModifiers::CONTROL)
            && self.blocking_operation().is_none()
            && (self.agent_terminal_focused() || !self.is_text_input_active())
        {
            self.toggle_repo_agent();
            return true;
        }
        match self.handle_agent_terminal_key_outcome(key) {
            super::agent_terminal::AgentInputOutcome::Ignored => {}
            super::agent_terminal::AgentInputOutcome::Forwarded => {
                return count_forwarded_as_changed;
            }
            super::agent_terminal::AgentInputOutcome::Redraw => return true,
        }
        crate::telemetry::record_interaction(key_interaction_name(
            key.code,
            self.is_text_input_active(),
        ));
        if !key.modifiers.is_empty() {
            tracing::debug!(code = ?key.code, modifiers = ?key.modifiers, kind = ?key.kind, "key_event");
        }

        // Normalize Kitty keyboard protocol: Shift+letter arrives as
        // Char(lowercase) + SHIFT.  Convert to Char(UPPERCASE) so existing
        // match patterns (e.g. Char('C')) keep working.
        let key = {
            let mut k = key;
            if let KeyCode::Char(c) = k.code
                && c.is_ascii_lowercase()
                && k.modifiers.contains(KeyModifiers::SHIFT)
            {
                k.code = KeyCode::Char(c.to_ascii_uppercase());
            }
            k
        };

        if !self.is_text_input_active() {
            if key.code == KeyCode::Char('Q') {
                self.running = false;
                return true;
            }
            if key.code == KeyCode::Char('c') && key.modifiers == KeyModifiers::CONTROL {
                self.request_quit();
                return true;
            }
        }
        if self.leave_review_confirm == Some(LeaveReview::App) {
            return self.handle_leave_review_confirm_key(key);
        }

        if self.task_log.open {
            return self.handle_task_log_key(key);
        }
        if self.agent_messages_open {
            return self.handle_agent_messages_key(key);
        }

        if self.blocking_operation().is_some() {
            if key.code == KeyCode::Char('L') {
                self.open_task_log();
                return true;
            }
            return false;
        }

        if self.error_message.is_some() {
            return match key.code {
                KeyCode::Esc | KeyCode::Enter | KeyCode::Char('q') => {
                    self.clear_error_message();
                    true
                }
                KeyCode::Char('j') | KeyCode::Down => {
                    let before = self.error_scroll;
                    self.error_scroll = self.error_scroll.saturating_add(1);
                    self.error_scroll != before
                }
                KeyCode::Char('k') | KeyCode::Up => {
                    let before = self.error_scroll;
                    self.error_scroll = self.error_scroll.saturating_sub(1);
                    self.error_scroll != before
                }
                KeyCode::PageDown => {
                    self.error_scroll = self.error_scroll.saturating_add(10);
                    true
                }
                KeyCode::PageUp => {
                    let before = self.error_scroll;
                    self.error_scroll = self.error_scroll.saturating_sub(10);
                    self.error_scroll != before
                }
                KeyCode::Char('g') => {
                    let changed = self.error_scroll != 0;
                    self.error_scroll = 0;
                    changed
                }
                KeyCode::Char('G') => {
                    let changed = self.error_scroll != usize::MAX;
                    self.error_scroll = usize::MAX;
                    changed
                }
                _ => false,
            };
        }

        if key.code == KeyCode::Char('?') && self.handle_help_key(key) {
            return true;
        }

        if let Some(overlay) = self.active_overlay() {
            let handled = match overlay {
                OverlayState::TaskLog => self.handle_task_log_key(key),
                OverlayState::AgentMessages => self.handle_agent_messages_key(key),
                OverlayState::Help => self.handle_help_key(key),
                OverlayState::ListActions => {
                    self.handle_list_action_popup_key(key);
                    true
                }
                OverlayState::LabelEditor => {
                    self.handle_label_editor_key(key);
                    true
                }
                OverlayState::Sections => {
                    self.handle_section_popup_key(key);
                    true
                }
                OverlayState::FetchRemote => self.handle_fetch_remote_key(key),
                OverlayState::CommentList => self.handle_comment_list_key(key),
                OverlayState::CiPopup => {
                    self.handle_ci_popup_key(key);
                    true
                }
                OverlayState::ReactionSelector => self.handle_reaction_selector_key(key),
                OverlayState::UrlSelector => self.handle_url_selector_key(key),
                OverlayState::MovedComparison => self.handle_moved_comparison_key(key),
                OverlayState::DefinitionSelector => self.handle_definition_selector_key(key),
                OverlayState::ReferenceSelector => self.handle_reference_selector_key(key),
                OverlayState::SymbolOutline => self.handle_symbol_outline_key(key),
                OverlayState::GlobalSearch => self.handle_global_search_key(key),
                OverlayState::CommentEditing => self.handle_comment_editing_key(key),
                OverlayState::ReviewSummary => self.handle_review_summary_key(key),
                OverlayState::DraftConfirm => self.handle_draft_confirm_key(key),
                OverlayState::CloseConfirm => self.handle_close_confirm_key(key),
                OverlayState::BackgroundAgentStopConfirm => {
                    self.handle_background_agent_stop_confirm_key(key)
                }
                OverlayState::LeaveReviewConfirm => self.handle_leave_review_confirm_key(key),
                OverlayState::RerequestConfirm => self.handle_rerequest_confirm_key(key),
                OverlayState::MergePopup => self.handle_merge_popup_key(key),
                OverlayState::SubmitPopup => self.handle_submit_popup_key(key),
                OverlayState::CommitSelector => self.handle_commit_selector_key(key),
                OverlayState::LineCommitPopup => self.handle_line_commit_popup_key(key),
                OverlayState::UrlInput => {
                    self.handle_url_input_popup_key(key);
                    true
                }
                OverlayState::AgentInstruction => self.handle_background_agent_instruction_key(key),
                OverlayState::AgentList => self.handle_agent_list_key(key),
                OverlayState::DiffFilter => {
                    self.handle_diff_filter_popup_key(key);
                    true
                }
                OverlayState::LanguageFilter => {
                    self.handle_language_filter_popup_key(key);
                    true
                }
                OverlayState::DraftFilter => {
                    self.handle_draft_filter_popup_key(key);
                    true
                }
                OverlayState::OwnerFilter => {
                    self.handle_owner_filter_popup_key(key);
                    true
                }
                OverlayState::CiFilter => {
                    self.handle_ci_filter_popup_key(key);
                    true
                }
                OverlayState::AttentionFilter => {
                    self.handle_attention_filter_popup_key(key);
                    true
                }
            };
            if self.active_overlay() != Some(overlay)
                && self.pending_prefix == Some(PendingPrefix::Jump)
            {
                self.clear_pending_prefix();
            }
            return handled;
        }
        if self.handle_search_editing_key(key) {
            return true;
        }
        if self.handle_diff_search_editing_key(key) {
            return true;
        }
        if key.code == KeyCode::Char('L') && !self.is_text_input_active() {
            self.open_task_log();
            return true;
        }
        if key.code == KeyCode::Char('E')
            && !self.is_text_input_active()
            && self.active_overlay().is_none()
        {
            self.open_error_log();
            return true;
        }
        if key.code == KeyCode::Char('H')
            && !self.local_mode
            && !self.is_text_input_active()
            && self.active_overlay().is_none()
        {
            self.open_agent_messages();
            return true;
        }
        if self.handle_pending_global_y_key(key) {
            return true;
        }

        // Intercept R key in diff+review_mode to open summary instead of submit popup directly
        if self.handle_review_summary_shortcut(key) {
            return true;
        }

        let may_change = matches!(
            key.code,
            KeyCode::Backspace
                | KeyCode::Enter
                | KeyCode::Left
                | KeyCode::Right
                | KeyCode::Up
                | KeyCode::Down
                | KeyCode::Home
                | KeyCode::End
                | KeyCode::PageUp
                | KeyCode::PageDown
                | KeyCode::Tab
                | KeyCode::BackTab
                | KeyCode::Delete
                | KeyCode::Insert
                | KeyCode::Esc
                | KeyCode::Char(_)
        );
        match self.screen {
            Screen::List => {
                self.handle_key_list(key);
            }
            Screen::Review(_) => {
                self.handle_key_review(key);
            }
        }
        may_change
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn telemetry_interaction_names_do_not_include_typed_characters() {
        assert_eq!(key_interaction_name(KeyCode::Char('s'), false), "shortcut");
        assert_eq!(key_interaction_name(KeyCode::Char('x'), true), "text_input");
    }

    #[test]
    fn github_operation_allows_non_mutating_key_actions() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        app.active_operation = Some(ActiveOperation::PostingComment);

        assert!(app.handle_key(KeyEvent::new(KeyCode::Char('?'), KeyModifiers::NONE)));
        assert!(app.help_open());
    }

    #[test]
    fn github_operation_allows_list_navigation() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        app.pull_requests = vec![
            PullRequest::for_test("owner", "repo", 1),
            PullRequest::for_test("owner", "repo", 2),
        ];
        app.active_operation = Some(ActiveOperation::PostingComment);

        app.handle_key(KeyEvent::new(KeyCode::Char('j'), KeyModifiers::NONE));

        assert_eq!(app.selected_index, 1);
    }

    #[test]
    fn local_refresh_allows_new_key_actions() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        app.active_operation = Some(ActiveOperation::RefreshingLocalChanges);

        assert!(app.handle_key(KeyEvent::new(KeyCode::Char('?'), KeyModifiers::NONE)));
        assert!(app.help_open());
    }

    #[test]
    fn handle_key_routes_navigation_and_enter_to_attention_filter_overlay() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        app.attention_filter_popup = true;
        app.attention_filter_popup_index = 0;

        assert!(app.handle_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE)));
        assert_eq!(app.attention_filter_popup_index, 1);
        assert_eq!(app.attention_filter, crate::types::AttentionFilter::All);

        assert!(app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)));
        assert_eq!(
            app.attention_filter,
            crate::types::AttentionFilter::Actionable
        );
        assert!(!app.attention_filter_popup);
    }

    #[test]
    fn handle_key_routes_navigation_and_escape_to_diff_filter_overlay() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        app.diff_filter_popup = true;
        app.screen = Screen::Review(0);

        assert!(app.handle_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE)));
        assert_eq!(app.diff_filter_popup_index, 1);
        assert_eq!(app.diff_filter, crate::types::DiffFilter::All);

        assert!(app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)));
        assert!(!app.diff_filter_popup);
        assert_eq!(app.diff_filter, crate::types::DiffFilter::All);
    }

    #[test]
    fn diff_filter_popup_does_not_capture_keys_after_returning_to_list() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        app.diff_filter_popup = true;
        app.screen = Screen::List;

        assert_ne!(app.active_overlay(), Some(OverlayState::DiffFilter));
    }
    use crate::pipeline::types::{AnnotatedDiff, AnnotatedLine, AnnotatedLineKind, LineImportance};
    use crate::types::{ReactionTarget, ReviewComment};
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use ratatui::{Terminal, backend::TestBackend};
    use std::{collections::HashMap, sync::Arc};

    fn review_test_app() -> App {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        app.screen = Screen::Review(0);
        app.pull_requests = vec![PullRequest {
            owner: "owner".to_string(),
            repo: "repo".to_string(),
            number: 42,
            title: "Test PR".to_string(),
            body: String::new(),
            author: "author".to_string(),
            is_author: true,
            is_assignee: false,
            state: crate::types::PrState::Open,
            created_at: String::new(),
            updated_at: String::new(),
            closed_at: None,
            checks_state: crate::types::ChecksState::Unknown,
            status_hydrated: false,
            details_hydrated: false,
            labels: Vec::new(),
            review_state: crate::types::ReviewState::Mine,
            draft: false,
            reviewers: Vec::new(),
            check_runs: Vec::new(),
            head_ref_name: "feature".to_string(),
            head_oid: String::new(),
            base_ref_name: "main".to_string(),
            stacked_base_ref_name: String::new(),
            stack_number: None,
            stack_size: None,
            stack_position: None,
            additions: 0,
            deletions: 0,
            changed_files: 1,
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
        }];
        app
    }

    fn seed_cached_annotated_diff(app: &App, file_index: usize) {
        let annotated = Arc::new(AnnotatedDiff {
            lines: vec![AnnotatedLine {
                diff_idx: 0,
                old_line: None,
                new_line: Some(1),
                kind: AnnotatedLineKind::Added,
                content: "fn selected() {}".to_string(),
                paired_content: None,
                is_moved: false,
                ci_annotations: vec![],
                importance: LineImportance::Medium,
                is_indent_only: false,
                is_adaptive_hidden: false,
                is_reformat_significant: false,
                is_substitution: false,
            }],
            paired_blocks: Vec::new(),
            comment_map: HashMap::new(),
            pending_map: HashMap::new(),
            substitutions: Vec::new(),
        });
        app.set_cached_annotated_diff(file_index, false, true, true, false, true, annotated);
    }

    #[test]
    fn apply_merge_focus_selection_changes_only_the_merge_method() {
        assert_eq!(
            apply_merge_focus_selection(MergeFocus::MethodRebase, MergeMethod::Squash),
            MergeMethod::Rebase
        );
    }

    #[test]
    fn should_cycle_merge_snippet_accepts_empty_and_known_snippets() {
        let snippets = vec!["thanks".to_string(), "ship it".to_string()];

        assert!(should_cycle_merge_snippet("", &snippets));
        assert!(should_cycle_merge_snippet("thanks", &snippets));
        assert!(!should_cycle_merge_snippet("custom body", &snippets));
    }

    #[test]
    fn reaction_selector_targets_reply_comment_in_activity_panel() {
        let mut app = review_test_app();
        app.loading = false;
        app.diff_loading = false;
        app.pr_panel_view = PrPanelView::Activity;
        app.diff_focus = DiffFocus::DiffContent;
        app.diff_files = vec![DiffFile::from_patch(
            "src/lib.rs",
            "@@ -10,1 +10,1 @@\n-old\n+new",
            "modified",
        )];
        app.diff_comments = Arc::new(HashMap::from([(
            "src/lib.rs".to_string(),
            vec![CommentThread {
                node_id: "thread-1".to_string(),
                path: "src/lib.rs".to_string(),
                line: Some(10),
                original_line: None,
                side: "RIGHT".to_string(),
                comments: vec![
                    ReviewComment {
                        is_minimized: false,
                        id: 1,
                        node_id: "comment-1".to_string(),
                        html_url: String::new(),
                        review_id: None,
                        author: "alice".to_string(),
                        body: "parent body".to_string(),
                        created_at: "2026-03-11T10:00:00Z".to_string(),
                        updated_at: String::new(),
                        path: "src/lib.rs".to_string(),
                        line: Some(10),
                        original_line: None,
                        side: "RIGHT".to_string(),
                        reactions: HashMap::new(),
                    },
                    ReviewComment {
                        is_minimized: false,
                        id: 2,
                        node_id: "comment-2".to_string(),
                        html_url: String::new(),
                        review_id: None,
                        author: "bob".to_string(),
                        body: "reply body".to_string(),
                        created_at: "2026-03-11T10:05:00Z".to_string(),
                        updated_at: String::new(),
                        path: "src/lib.rs".to_string(),
                        line: Some(10),
                        original_line: None,
                        side: "RIGHT".to_string(),
                        reactions: HashMap::new(),
                    },
                ],
                is_resolved: false,
                is_outdated: false,
            }],
        )]));
        app.build_timeline();

        let backend = TestBackend::new(120, 40);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|frame| app.draw(frame)).unwrap();

        let reply_row = {
            let quote_map = app.conv_quote_map.borrow();
            quote_map
                .iter()
                .enumerate()
                .find(|(_, quote)| {
                    quote.as_ref() == Some(&("bob".to_string(), "reply body".to_string()))
                })
                .map(|(idx, _)| idx)
                .expect("reply row should exist")
        };

        app.diff_cursor = reply_row;
        app.handle_key(KeyEvent::new(KeyCode::Char('+'), KeyModifiers::NONE));

        assert_eq!(
            app.conv_reaction_map.borrow().get(reply_row),
            Some(&Some(ReactionTarget::ReviewComment(2)))
        );
        assert_eq!(
            app.reaction_selector_target,
            Some(ReactionTarget::ReviewComment(2))
        );
    }

    #[test]
    fn begin_reply_comment_targets_root_comment_from_reply_in_activity_panel() {
        let mut app = review_test_app();
        app.loading = false;
        app.diff_loading = false;
        app.pr_panel_view = PrPanelView::Activity;
        app.diff_focus = DiffFocus::DiffContent;
        app.diff_files = vec![DiffFile::from_patch(
            "src/lib.rs",
            "@@ -10,1 +10,1 @@\n-old\n+new",
            "modified",
        )];
        app.diff_comments = Arc::new(HashMap::from([(
            "src/lib.rs".to_string(),
            vec![CommentThread {
                node_id: "thread-1".to_string(),
                path: "src/lib.rs".to_string(),
                line: Some(10),
                original_line: None,
                side: "RIGHT".to_string(),
                comments: vec![
                    ReviewComment {
                        is_minimized: false,
                        id: 1,
                        node_id: "comment-1".to_string(),
                        html_url: String::new(),
                        review_id: None,
                        author: "alice".to_string(),
                        body: "parent body".to_string(),
                        created_at: "2026-03-11T10:00:00Z".to_string(),
                        updated_at: String::new(),
                        path: "src/lib.rs".to_string(),
                        line: Some(10),
                        original_line: None,
                        side: "RIGHT".to_string(),
                        reactions: HashMap::new(),
                    },
                    ReviewComment {
                        is_minimized: false,
                        id: 2,
                        node_id: "comment-2".to_string(),
                        html_url: String::new(),
                        review_id: None,
                        author: "bob".to_string(),
                        body: "reply body".to_string(),
                        created_at: "2026-03-11T10:05:00Z".to_string(),
                        updated_at: String::new(),
                        path: "src/lib.rs".to_string(),
                        line: Some(10),
                        original_line: None,
                        side: "RIGHT".to_string(),
                        reactions: HashMap::new(),
                    },
                ],
                is_resolved: false,
                is_outdated: false,
            }],
        )]));
        app.rebuild_comment_index();
        app.build_timeline();

        let backend = TestBackend::new(120, 40);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|frame| app.draw(frame)).unwrap();

        let reply_row = {
            let quote_map = app.conv_quote_map.borrow();
            quote_map
                .iter()
                .enumerate()
                .find(|(_, quote)| {
                    quote.as_ref() == Some(&("bob".to_string(), "reply body".to_string()))
                })
                .map(|(idx, _)| idx)
                .expect("reply row should exist")
        };

        app.diff_cursor = reply_row;
        assert!(app.begin_reply_comment());

        assert_eq!(app.comment_target, CommentTarget::Reply { comment_id: 1 });
    }

    #[test]
    fn handle_key_allows_review_yy_to_copy_file_path() {
        let mut app = review_test_app();
        app.pending_prefix = Some(PendingPrefix::Yank);
        app.diff_focus = DiffFocus::FileList;
        app.diff_files = vec![DiffFile::from_patch(
            "src/lib.rs",
            "@@ -1 +1 @@\n-old\n+new",
            "modified",
        )];

        app.handle_key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE));

        assert_eq!(
            app.flash_message.as_ref().map(|(msg, _)| msg.as_str()),
            Some("Copied: src/lib.rs")
        );
        assert_eq!(app.pending_prefix, None);
    }

    #[test]
    fn draw_review_does_not_cache_file_highlights_while_file_list_is_focused() {
        let mut app = review_test_app();
        app.diff_focus = DiffFocus::FileList;
        app.diff_files = vec![DiffFile::from_patch(
            "src/lib.rs",
            "@@ -0,0 +1 @@\n+fn selected() {}",
            "modified",
        )];
        seed_cached_annotated_diff(&app, 0);

        let backend = TestBackend::new(120, 40);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|frame| app.draw(frame)).unwrap();

        assert!(app.get_cached_file_highlights(0).is_none());
    }

    #[test]
    fn draw_review_caches_file_highlights_in_diff_content_focus() {
        let mut app = review_test_app();
        app.diff_focus = DiffFocus::DiffContent;
        app.diff_files = vec![DiffFile::from_patch(
            "src/lib.rs",
            "@@ -0,0 +1 @@\n+fn selected() {}",
            "modified",
        )];
        seed_cached_annotated_diff(&app, 0);

        let backend = TestBackend::new(120, 40);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|frame| app.draw(frame)).unwrap();

        assert!(app.get_cached_file_highlights(0).is_some());
    }

    fn definition_candidate(path: &str, file_index: usize) -> DefinitionCandidate {
        DefinitionCandidate {
            symbol: "helper".to_string(),
            kind: "fn",
            path: path.to_string(),
            new_line: 1,
            target: DefinitionTarget::Diff(MovedJumpTarget {
                file_index,
                diff_idx: 1,
            }),
        }
    }

    #[test]
    fn definition_selector_renders_and_owns_the_keyboard() {
        let mut app = review_test_app();
        app.loading = false;
        app.diff_loading = false;
        app.diff_files = vec![DiffFile::from_patch(
            "src/lib.rs",
            "@@ -1,1 +1,2 @@\n fn helper() {}\n+    helper();",
            "modified",
        )];
        app.code_nav.definition_selector_items = vec![
            definition_candidate("src/lib.rs", 0),
            definition_candidate("src/other.rs", 0),
        ];
        app.code_nav.definition_selector_open = true;

        let backend = TestBackend::new(120, 40);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|frame| app.draw(frame)).unwrap();
        let mut rendered = String::new();
        for y in 0..40 {
            for x in 0..120 {
                rendered.push_str(terminal.backend().buffer().cell((x, y)).unwrap().symbol());
            }
        }

        assert!(rendered.contains("Go to Definition"));
        assert!(rendered.contains("fn helper  src/lib.rs:1"));
        assert!(rendered.contains("Context"));
        assert!(rendered.contains("fn helper() {}"));
        assert_eq!(
            app.active_overlay(),
            Some(OverlayState::DefinitionSelector),
            "the popup must claim keys, or j/k would scroll the diff underneath"
        );
    }

    /// Popup sizing does arithmetic on the terminal width; a pane too small for
    /// the border must not panic.
    #[test]
    fn definition_selector_survives_a_tiny_terminal() {
        let mut app = review_test_app();
        app.loading = false;
        app.diff_loading = false;
        app.diff_files = vec![DiffFile::from_patch(
            "src/lib.rs",
            "@@ -1,1 +1,2 @@\n fn helper() {}\n+    helper();",
            "modified",
        )];
        app.code_nav.definition_selector_items = vec![definition_candidate("src/lib.rs", 0)];
        app.code_nav.definition_selector_open = true;

        let mut terminal = Terminal::new(TestBackend::new(8, 6)).unwrap();
        terminal.draw(|frame| app.draw(frame)).unwrap();
    }

    fn reference_candidate(path: &str, file_index: usize) -> ReferenceCandidate {
        ReferenceCandidate {
            symbol: "helper".to_string(),
            path: path.to_string(),
            new_line: 1,
            target: MovedJumpTarget {
                file_index,
                diff_idx: 1,
            },
        }
    }

    #[test]
    fn reference_selector_renders_and_owns_the_keyboard() {
        let mut app = review_test_app();
        app.loading = false;
        app.diff_loading = false;
        app.diff_files = vec![DiffFile::from_patch(
            "src/lib.rs",
            "@@ -1,1 +1,2 @@\n fn helper() {}\n+    helper();",
            "modified",
        )];
        app.code_nav.reference_selector_items = vec![
            reference_candidate("src/lib.rs", 0),
            reference_candidate("src/other.rs", 0),
        ];
        app.code_nav.reference_selector_open = true;

        let backend = TestBackend::new(120, 40);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|frame| app.draw(frame)).unwrap();
        let mut rendered = String::new();
        for y in 0..40 {
            for x in 0..120 {
                rendered.push_str(terminal.backend().buffer().cell((x, y)).unwrap().symbol());
            }
        }

        assert!(rendered.contains("Go to References"));
        assert!(rendered.contains("helper  src/lib.rs:1"));
        assert!(rendered.contains("Context"));
        assert!(rendered.contains("fn helper() {}"));
        assert_eq!(
            app.active_overlay(),
            Some(OverlayState::ReferenceSelector),
            "the popup must claim keys, or j/k would scroll the diff underneath"
        );
    }

    /// Popup sizing does arithmetic on the terminal width; a pane too small for
    /// the border must not panic.
    #[test]
    fn reference_selector_survives_a_tiny_terminal() {
        let mut app = review_test_app();
        app.loading = false;
        app.diff_loading = false;
        app.diff_files = vec![DiffFile::from_patch(
            "src/lib.rs",
            "@@ -1,1 +1,2 @@\n fn helper() {}\n+    helper();",
            "modified",
        )];
        app.code_nav.reference_selector_items = vec![reference_candidate("src/lib.rs", 0)];
        app.code_nav.reference_selector_open = true;

        let mut terminal = Terminal::new(TestBackend::new(8, 6)).unwrap();
        terminal.draw(|frame| app.draw(frame)).unwrap();
    }

    #[test]
    fn symbol_outline_renders_signatures_and_reference_count_badges() {
        let mut app = review_test_app();
        app.loading = false;
        app.diff_loading = false;
        app.diff_files = vec![DiffFile::from_status("src/lib.rs", "modified")];
        app.code_nav.symbol_outline_items = vec![crate::definition::SymbolOutline {
            file_index: 0,
            diff_idx: 1,
            new_line: 8,
            kind: "fn",
            name: "helper".to_string(),
            signature: "fn helper(value: u8) -> u8".to_string(),
            fan_in: 3,
        }];
        app.code_nav.symbol_outline_open = true;

        let backend = TestBackend::new(120, 40);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|frame| app.draw(frame)).unwrap();
        let rendered_rows = (0..40)
            .map(|y| {
                (0..120)
                    .map(|x| terminal.backend().buffer().cell((x, y)).unwrap().symbol())
                    .collect::<String>()
            })
            .collect::<Vec<_>>();
        let rendered = rendered_rows.concat();
        assert!(rendered.contains("Symbol Outline"));
        let list_frame_row = rendered_rows
            .iter()
            .find(|row| row.contains("Symbols"))
            .expect("symbol list should have its own titled frame");
        assert!(list_frame_row.contains("╭"));
        let selected_row = rendered_rows
            .iter()
            .position(|row| row.contains("fn helper(value: u8) -> u8"))
            .expect("selected symbol row should be visible") as u16;
        let selected_col = (0..120)
            .find(|&x| {
                terminal
                    .backend()
                    .buffer()
                    .cell((x, selected_row))
                    .is_some_and(|cell| cell.symbol() == "f")
            })
            .expect("selected symbol text should be visible");
        let selected_cell = terminal
            .backend()
            .buffer()
            .cell((selected_col, selected_row))
            .unwrap();
        assert_eq!(selected_cell.fg, crate::ui::theme::text_body());
        assert_eq!(selected_cell.bg, crate::ui::theme::cursor_bg());
        assert!(rendered.contains("1 symbol"));
        assert!(rendered.contains("helper"));
        assert!(rendered.contains("fn helper(value: u8) -> u8"));
        assert!(rendered.contains("refs 3"));
        assert!(rendered.contains("L8"));
        assert!(rendered.contains("/ search │ j/k move │ Enter jump │ Esc close"));
        assert!(!rendered.contains("/: search"));
        assert!(!rendered.contains("Ctrl-d/u"));
        assert!(!rendered.contains("Ctrl-f/b"));
        assert!(!rendered.contains("gg/G"));
        assert_eq!(
            app.active_overlay(),
            Some(OverlayState::SymbolOutline),
            "the outline must claim keys while open"
        );
    }

    #[test]
    fn symbol_outline_shows_search_row_only_while_searching() {
        let mut app = review_test_app();
        app.loading = false;
        app.diff_loading = false;
        app.diff_files = vec![DiffFile::from_status("src/lib.rs", "modified")];
        app.code_nav.symbol_outline_items = vec![crate::definition::SymbolOutline {
            file_index: 0,
            diff_idx: 1,
            new_line: 8,
            kind: "fn",
            name: "helper".to_string(),
            signature: "fn helper()".to_string(),
            fan_in: 0,
        }];
        app.code_nav.symbol_outline_open = true;

        let mut terminal = Terminal::new(TestBackend::new(120, 40)).unwrap();
        let search_row_visible = |terminal: &Terminal<TestBackend>| {
            (0..40).any(|y| {
                let row = (0..120)
                    .map(|x| terminal.backend().buffer().cell((x, y)).unwrap().symbol())
                    .collect::<String>();
                row.contains("│/ ") && !row.contains("search")
            })
        };

        terminal.draw(|frame| app.draw(frame)).unwrap();
        assert!(
            !search_row_visible(&terminal),
            "search input row should be hidden outside search mode"
        );

        app.code_nav.symbol_outline_search.start_editing();
        terminal.draw(|frame| app.draw(frame)).unwrap();

        assert!(
            search_row_visible(&terminal),
            "search input row should be visible while editing"
        );
    }

    #[test]
    fn conversation_search_row_is_visible_while_searching() {
        let mut app = review_test_app();
        app.loading = false;
        app.diff_loading = false;
        app.pull_requests[0].body = "Description text".to_string();
        app.diff_files = vec![DiffFile::from_status("src/lib.rs", "modified")];
        app.pr_panel_view = PrPanelView::Conversation;
        app.diff_focus = DiffFocus::DiffContent;

        app.handle_key(KeyEvent::new(KeyCode::Char('/'), KeyModifiers::NONE));

        let mut terminal = Terminal::new(TestBackend::new(120, 40)).unwrap();
        terminal.draw(|frame| app.draw(frame)).unwrap();
        let buffer = terminal.backend().buffer();
        let caret_follows_prompt = (0..40).any(|y| {
            (0..118).any(|x| {
                buffer.cell((x, y)).unwrap().symbol() == "/"
                    && buffer.cell((x + 2, y)).unwrap().bg == crate::ui::theme::white()
            })
        });
        assert!(
            caret_follows_prompt,
            "conversation should show the active search input"
        );
    }

    /// Back-to-back symbol rows with no breathing room read as a wall of
    /// text. A blank line between file groups, and indenting symbol rows a
    /// step past their header, gives the eye something to land on.
    #[test]
    fn symbol_outline_separates_file_groups_with_a_blank_line_and_indents_symbols() {
        let mut app = review_test_app();
        app.loading = false;
        app.diff_loading = false;
        app.diff_files = vec![
            DiffFile::from_status("src/a.rs", "modified"),
            DiffFile::from_status("src/b.rs", "modified"),
        ];
        app.code_nav.symbol_outline_items = vec![
            crate::definition::SymbolOutline {
                file_index: 0,
                diff_idx: 1,
                new_line: 1,
                kind: "fn",
                name: "foo".to_string(),
                signature: "fn foo() {}".to_string(),
                fan_in: 0,
            },
            crate::definition::SymbolOutline {
                file_index: 1,
                diff_idx: 1,
                new_line: 2,
                kind: "fn",
                name: "bar".to_string(),
                signature: "fn bar() {}".to_string(),
                fan_in: 0,
            },
        ];
        app.code_nav.symbol_outline_open = true;

        let backend = TestBackend::new(120, 40);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|frame| app.draw(frame)).unwrap();
        let buf = terminal.backend().buffer();
        let rows: Vec<String> = (0..40)
            .map(|y| {
                (0..120)
                    .map(|x| buf.cell((x, y)).unwrap().symbol().to_string())
                    .collect::<String>()
            })
            .collect();

        let a_header = rows
            .iter()
            .position(|row| row.contains('▾') && row.contains("src/a.rs"))
            .expect("a.rs header must be on screen");
        let b_header = rows
            .iter()
            .position(|row| row.contains('▾') && row.contains("src/b.rs"))
            .expect("b.rs header must be on screen");
        // Exactly: a.rs header, its one symbol row, one blank separator, then
        // b.rs header - not just "some" gap, which a stray extra content row
        // would also satisfy.
        assert_eq!(
            b_header,
            a_header + 3,
            "expected header, symbol, blank, header with nothing else between"
        );
        assert!(
            rows[a_header + 2].trim_matches(['│', ' ']).is_empty(),
            "expected a blank row between file groups: {:?}",
            rows[a_header + 2]
        );

        let symbol_row = rows
            .iter()
            .find(|row| row.contains("fn foo"))
            .expect("symbol row must be on screen");
        let header_col = rows[a_header].find('▾').unwrap();
        let symbol_col = symbol_row
            .char_indices()
            .find(|(_, c)| !c.is_whitespace() && *c != '│')
            .map(|(i, _)| i)
            .unwrap();
        assert!(
            symbol_col > header_col,
            "symbol row (col {symbol_col}) should be indented past the file header (col {header_col})"
        );
    }

    /// A blank line per file group costs one row each; over a realistic
    /// 8-file / 40-symbol diff that must stay a small fraction of the
    /// viewport, and jumping to the last symbol must still scroll it into
    /// view (the blank rows sit inside the same `rows` vec the scroll math
    /// indexes into).
    #[test]
    fn symbol_outline_stays_dense_and_scrollable_at_realistic_scale() {
        let mut app = review_test_app();
        app.loading = false;
        app.diff_loading = false;
        app.diff_files = (0..8)
            .map(|i| DiffFile::from_status(&format!("src/module_{i}/handler.rs"), "modified"))
            .collect();
        app.code_nav.symbol_outline_items = (0..8)
            .flat_map(|i| {
                (0..5).map(move |j| crate::definition::SymbolOutline {
                    file_index: i,
                    diff_idx: 1,
                    new_line: (j * 3 + 2) as u64,
                    kind: "fn",
                    name: format!("symbol_{i}_{j}"),
                    signature: format!("fn symbol_{i}_{j}(value: u32) -> u32 {{"),
                    fan_in: 0,
                })
            })
            .collect();
        app.code_nav.symbol_outline_open = true;

        let backend = TestBackend::new(120, 28);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|frame| app.draw(frame)).unwrap();
        let buf = terminal.backend().buffer();
        let rows: Vec<String> = (0..28)
            .map(|y| {
                (0..120)
                    .map(|x| buf.cell((x, y)).unwrap().symbol().to_string())
                    .collect::<String>()
            })
            .collect();
        let inside_popup: Vec<&String> = rows.iter().filter(|row| row.contains('│')).collect();
        let blank = inside_popup
            .iter()
            .filter(|row| row.trim_matches(['│', ' ']).is_empty())
            .count();
        assert!(
            blank * 4 < inside_popup.len(),
            "blank separator rows ({blank}) should stay a small fraction of the {} visible rows",
            inside_popup.len()
        );

        app.code_nav.symbol_outline_index = app.code_nav.symbol_outline_items.len() - 1;
        terminal.draw(|frame| app.draw(frame)).unwrap();
        let mut rendered = String::new();
        for y in 0..28 {
            for x in 0..120 {
                rendered.push_str(terminal.backend().buffer().cell((x, y)).unwrap().symbol());
            }
        }
        assert!(
            rendered.contains("symbol_7_4"),
            "the last symbol must scroll into view when it's selected"
        );
    }

    #[test]
    fn symbol_outline_metadata_hugs_the_popup_right_edge_on_a_wide_terminal() {
        let mut app = review_test_app();
        app.loading = false;
        app.diff_loading = false;
        app.diff_files = vec![DiffFile::from_status(
            "web/app/portal-web/src/app/(private)/(catalog)/catalog/items/detail/_components/ItemStatusSection.tsx",
            "modified",
        )];
        app.code_nav.symbol_outline_items = vec![crate::definition::SymbolOutline {
            file_index: 0,
            diff_idx: 1,
            new_line: 2,
            kind: "const",
            name: "itemTitleStyle".to_string(),
            signature: "const itemTitleStyle = css({".to_string(),
            fan_in: 0,
        }];
        app.code_nav.symbol_outline_open = true;

        let backend = TestBackend::new(220, 40);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|frame| app.draw(frame)).unwrap();

        let buf = terminal.backend().buffer();
        // One `char` per screen column (not a joined `String`): several glyphs
        // here ("│", "▾", "▸", "·") are multi-byte in UTF-8, so a `String` and
        // `str::find`'s byte offsets silently drift out of sync with columns.
        let rows: Vec<Vec<char>> = (0..40)
            .map(|y| {
                (0..220)
                    .map(|x| {
                        buf.cell((x, y))
                            .unwrap()
                            .symbol()
                            .chars()
                            .next()
                            .unwrap_or(' ')
                    })
                    .collect()
            })
            .collect();
        let find_col = |row: &[char], needle: &str| -> Option<usize> {
            let chars: Vec<char> = needle.chars().collect();
            (0..row.len().saturating_sub(chars.len()))
                .find(|&x| row[x..x + chars.len()] == chars[..])
        };
        // "▾" only prefixes the popup's own file-group header, so this can't
        // match an unrelated occurrence of the same path in the background
        // review screen (e.g. a file-list sidebar entry).
        let header_row = rows
            .iter()
            .find(|row| row.contains(&'▾') && find_col(row, "ItemStatusSection.tsx").is_some())
            .expect("the file header row must be on screen");
        let symbol_row = rows
            .iter()
            .find(|row| find_col(row, "css({").is_some())
            .expect("the signature row must be on screen");

        // The header path is long enough to widen the popup well past what
        // this short signature needs - the dim refs/line badges should
        // follow the popup out to its right edge rather than trail the
        // signature, so they land far from it and flush with the header.
        let sig_end = find_col(symbol_row, "css({").unwrap() + "css({".len();
        let line_start = find_col(symbol_row, "L2").expect("the line marker must be on screen");
        assert!(
            line_start - sig_end > 20,
            "a wide popup should push metadata away from a short signature: {:?}",
            symbol_row.iter().collect::<String>()
        );

        let header_end = find_col(header_row, "1 symbol").unwrap() + "1 symbol".len();
        assert_eq!(
            line_start + "L2".len(),
            header_end,
            "refs/line metadata should hug the same right edge as the file header: {:?}",
            symbol_row.iter().collect::<String>()
        );
    }

    #[test]
    fn symbol_outline_survives_a_tiny_terminal() {
        let mut app = review_test_app();
        app.loading = false;
        app.diff_loading = false;
        app.code_nav.symbol_outline_items = vec![crate::definition::SymbolOutline {
            file_index: 0,
            diff_idx: 1,
            new_line: 1,
            kind: "fn",
            name: "helper".to_string(),
            signature: "fn helper()".to_string(),
            fan_in: 0,
        }];
        app.code_nav.symbol_outline_open = true;

        let mut terminal = Terminal::new(TestBackend::new(8, 6)).unwrap();
        terminal.draw(|frame| app.draw(frame)).unwrap();
    }

    #[test]
    fn review_file_list_uses_compact_rows_and_completion_title() {
        let mut app = review_test_app();
        app.loading = false;
        app.diff_loading = false;
        app.diff_focus = DiffFocus::FileList;
        let mut file =
            DiffFile::from_patch("src/lib.rs", "@@ -1,1 +1,1 @@\n-old\n+new", "modified");
        file.viewed = true;
        app.diff_files = vec![file];

        let backend = TestBackend::new(120, 40);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|frame| app.draw(frame)).unwrap();
        let mut rendered = String::new();
        for y in 0..40 {
            for x in 0..120 {
                rendered.push_str(terminal.backend().buffer().cell((x, y)).unwrap().symbol());
            }
        }

        assert!(rendered.contains("1/1 ✓"), "{rendered}");
        assert!(!rendered.contains("Complete"));
        assert!(!rendered.contains("◈"));
    }

    #[test]
    fn handle_key_allows_review_yy_to_copy_file_path_at_cursor_line() {
        let mut app = review_test_app();
        app.pending_prefix = Some(PendingPrefix::Yank);
        app.diff_focus = DiffFocus::DiffContent;
        app.diff_files = vec![DiffFile::from_patch(
            "src/lib.rs",
            "@@ -1 +1 @@\n-old\n+new",
            "modified",
        )];
        app.set_cursor_comment_targets(vec![CommentTarget::Line {
            path: "src/lib.rs".to_string(),
            line: 1,
            side: "RIGHT".to_string(),
            start_line: None,
            start_side: None,
        }]);

        app.handle_key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE));

        assert_eq!(
            app.flash_message.as_ref().map(|(msg, _)| msg.as_str()),
            Some("Copied: src/lib.rs")
        );
        assert_eq!(app.pending_prefix, None);
    }

    #[test]
    fn handle_key_allows_review_yy_to_copy_selected_line_range_reference() {
        let mut app = review_test_app();
        app.diff_focus = DiffFocus::DiffContent;
        app.diff_files = vec![DiffFile::from_patch(
            "src/lib.rs",
            "@@ -1,2 +1,2 @@\n-old1\n-old2\n+new1\n+new2",
            "modified",
        )];
        app.set_cursor_comment_targets(vec![
            CommentTarget::Line {
                path: "src/lib.rs".to_string(),
                line: 1,
                side: "RIGHT".to_string(),
                start_line: None,
                start_side: None,
            },
            CommentTarget::Line {
                path: "src/lib.rs".to_string(),
                line: 2,
                side: "RIGHT".to_string(),
                start_line: None,
                start_side: None,
            },
        ]);

        app.handle_key(KeyEvent::new(KeyCode::Char(' '), KeyModifiers::NONE));
        app.diff_cursor = 1;
        app.pending_prefix = Some(PendingPrefix::Yank);
        app.handle_key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE));

        assert_eq!(
            app.flash_message.as_ref().map(|(msg, _)| msg.as_str()),
            Some("Copied: src/lib.rs:1-2")
        );
        assert_eq!(app.pending_prefix, None);
    }

    #[test]
    fn handle_key_allows_review_yy_to_copy_single_selected_line_reference() {
        let mut app = review_test_app();
        app.diff_focus = DiffFocus::DiffContent;
        app.diff_files = vec![DiffFile::from_patch(
            "src/lib.rs",
            "@@ -1 +1 @@\n-old\n+new",
            "modified",
        )];
        app.set_cursor_comment_targets(vec![CommentTarget::Line {
            path: "src/lib.rs".to_string(),
            line: 1,
            side: "RIGHT".to_string(),
            start_line: None,
            start_side: None,
        }]);

        app.handle_key(KeyEvent::new(KeyCode::Char(' '), KeyModifiers::NONE));
        app.pending_prefix = Some(PendingPrefix::Yank);
        app.handle_key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE));

        assert_eq!(
            app.flash_message.as_ref().map(|(msg, _)| msg.as_str()),
            Some("Copied: src/lib.rs:1")
        );
        assert_eq!(app.pending_prefix, None);
        assert_eq!(app.comment_selection_anchor(), None);
    }

    #[test]
    fn handle_key_allows_review_yg_to_copy_line_permalink() {
        let mut app = review_test_app();
        app.pending_prefix = Some(PendingPrefix::Yank);
        app.diff_focus = DiffFocus::DiffContent;
        app.diff_files = vec![DiffFile::from_patch(
            "src/lib.rs",
            "@@ -1 +1 @@\n-old\n+new",
            "modified",
        )];
        app.review.head_sha = Some("headsha".to_string());
        app.base_sha = Some("basesha".to_string());
        app.set_cursor_comment_targets(vec![CommentTarget::Line {
            path: "src/lib.rs".to_string(),
            line: 1,
            side: "RIGHT".to_string(),
            start_line: None,
            start_side: None,
        }]);

        app.handle_key(KeyEvent::new(KeyCode::Char('g'), KeyModifiers::NONE));

        assert_eq!(
            app.flash_message.as_ref().map(|(msg, _)| msg.as_str()),
            Some("Copied line permalink")
        );
        assert_eq!(app.pending_prefix, None);
    }

    #[test]
    fn handle_key_clears_selected_range_after_review_yy_copy() {
        let mut app = review_test_app();
        app.diff_focus = DiffFocus::DiffContent;
        app.diff_files = vec![DiffFile::from_patch(
            "src/lib.rs",
            "@@ -1,2 +1,2 @@\n-old1\n-old2\n+new1\n+new2",
            "modified",
        )];
        app.set_cursor_comment_targets(vec![
            CommentTarget::Line {
                path: "src/lib.rs".to_string(),
                line: 1,
                side: "RIGHT".to_string(),
                start_line: None,
                start_side: None,
            },
            CommentTarget::Line {
                path: "src/lib.rs".to_string(),
                line: 2,
                side: "RIGHT".to_string(),
                start_line: None,
                start_side: None,
            },
        ]);

        app.handle_key(KeyEvent::new(KeyCode::Char(' '), KeyModifiers::NONE));
        app.diff_cursor = 1;
        app.pending_prefix = Some(PendingPrefix::Yank);
        app.handle_key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE));

        assert_eq!(app.comment_selection_anchor(), None);
    }

    #[test]
    fn handle_key_clears_selected_range_after_review_yg_copy() {
        let mut app = review_test_app();
        app.diff_focus = DiffFocus::DiffContent;
        app.diff_files = vec![DiffFile::from_patch(
            "src/lib.rs",
            "@@ -1,2 +1,2 @@\n-old1\n-old2\n+new1\n+new2",
            "modified",
        )];
        app.review.head_sha = Some("headsha".to_string());
        app.base_sha = Some("basesha".to_string());
        app.set_cursor_comment_targets(vec![
            CommentTarget::Line {
                path: "src/lib.rs".to_string(),
                line: 1,
                side: "RIGHT".to_string(),
                start_line: None,
                start_side: None,
            },
            CommentTarget::Line {
                path: "src/lib.rs".to_string(),
                line: 2,
                side: "RIGHT".to_string(),
                start_line: None,
                start_side: None,
            },
        ]);

        app.handle_key(KeyEvent::new(KeyCode::Char(' '), KeyModifiers::NONE));
        app.diff_cursor = 1;
        app.pending_prefix = Some(PendingPrefix::Yank);
        app.handle_key(KeyEvent::new(KeyCode::Char('g'), KeyModifiers::NONE));

        assert_eq!(app.comment_selection_anchor(), None);
    }

    #[test]
    fn handle_key_moves_to_requested_diff_line_with_count_g() {
        let mut app = review_test_app();
        app.diff_focus = DiffFocus::DiffContent;
        let patch = format!(
            "@@ -1,220 +1,220 @@\n{}",
            (1..=220)
                .map(|i| format!(" line {i}"))
                .collect::<Vec<_>>()
                .join("\n")
        );
        app.diff_files = vec![DiffFile::from_patch("src/lib.rs", &patch, "modified")];

        app.handle_key(KeyEvent::new(KeyCode::Char('2'), KeyModifiers::NONE));
        app.handle_key(KeyEvent::new(KeyCode::Char('0'), KeyModifiers::NONE));
        app.handle_key(KeyEvent::new(KeyCode::Char('0'), KeyModifiers::NONE));
        app.handle_key(KeyEvent::new(KeyCode::Char('G'), KeyModifiers::NONE));

        assert_eq!(app.diff_cursor, 199);
    }

    #[test]
    fn handle_key_m_jumps_to_moved_target_at_cursor() {
        let mut app = review_test_app();
        app.diff_focus = DiffFocus::DiffContent;
        let patch = format!(
            "@@ -1,20 +1,20 @@\n{}",
            (1..=20)
                .map(|i| format!(" line {i}"))
                .collect::<Vec<_>>()
                .join("\n")
        );
        app.diff_files = vec![DiffFile::from_patch("src/lib.rs", &patch, "modified")];
        app.set_cursor_moved_targets(vec![Some(MovedJumpTarget {
            file_index: 0,
            diff_idx: 7,
        })]);
        app.set_diff_line_cursor_map(HashMap::from([(7, 12)]));

        app.handle_key(KeyEvent::new(KeyCode::Char('m'), KeyModifiers::NONE));

        assert_eq!(app.diff_cursor, 12);
        assert_eq!(app.jump_list, vec![(0, 0)]);
    }

    #[test]
    fn handle_key_scrolls_error_popup() {
        let mut app = review_test_app();
        app.error_message = Some("line1\nline2\nline3".to_string());

        app.handle_key(KeyEvent::new(KeyCode::Char('j'), KeyModifiers::NONE));
        assert_eq!(app.error_scroll, 1);

        app.handle_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        assert_eq!(app.error_scroll, 2);

        app.handle_key(KeyEvent::new(KeyCode::Char('k'), KeyModifiers::NONE));
        assert_eq!(app.error_scroll, 1);

        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert!(app.error_message.is_none());
        assert_eq!(app.error_scroll, 0);
    }

    #[test]
    fn set_error_message_resets_error_scroll() {
        let mut app = review_test_app();
        app.error_scroll = 9;

        app.set_error_message("boom".to_string());

        assert_eq!(app.error_message.as_deref(), Some("boom"));
        assert_eq!(app.error_scroll, 0);
    }

    #[test]
    fn help_opens_recorded_errors_after_the_popup_was_dismissed() {
        let mut app = review_test_app();
        app.set_error_message("first error".to_string());
        app.clear_error_message();
        app.set_error_message("second error".to_string());
        app.clear_error_message();
        app.help.open = true;

        app.handle_key(KeyEvent::new(KeyCode::Char('E'), KeyModifiers::SHIFT));

        assert!(!app.help.open);
        assert_eq!(
            app.error_message(),
            Some("[1] second error\n\n[2] first error")
        );
    }

    #[test]
    fn transient_error_flash_is_kept_in_error_history() {
        let mut app = review_test_app();

        app.set_error_flash_message("checkout failed".to_string());
        app.flash_message = None;
        app.help.open = true;
        app.handle_key(KeyEvent::new(KeyCode::Char('E'), KeyModifiers::SHIFT));

        assert_eq!(app.error_message(), Some("[1] checkout failed"));
    }

    #[test]
    fn consecutive_duplicate_errors_are_recorded_once() {
        let mut app = review_test_app();
        app.set_error_message("same error".to_string());
        app.set_error_message("same error".to_string());
        app.clear_error_message();
        app.help.open = true;

        app.handle_key(KeyEvent::new(KeyCode::Char('E'), KeyModifiers::SHIFT));

        assert_eq!(app.error_message(), Some("[1] same error"));
    }

    #[test]
    fn uppercase_e_opens_error_log_on_list_and_review_without_toggling_hide_viewed() {
        for (screen, focus) in [
            (Screen::List, DiffFocus::FileList),
            (Screen::Review(0), DiffFocus::FileList),
            (Screen::Review(0), DiffFocus::DiffContent),
        ] {
            let mut app = review_test_app();
            app.screen = screen;
            app.diff_focus = focus;
            app.hide_viewed = false;
            app.set_error_message("boom".to_string());
            app.clear_error_message();

            app.handle_key(KeyEvent::new(KeyCode::Char('E'), KeyModifiers::SHIFT));

            assert_eq!(app.error_message(), Some("[1] boom"));
            assert!(!app.hide_viewed);
        }
    }

    #[test]
    fn non_consecutive_duplicate_errors_remain_in_history() {
        let mut app = review_test_app();
        app.set_error_message("repeated error".to_string());
        app.set_error_message("different error".to_string());
        app.set_error_message("repeated error".to_string());
        app.clear_error_message();
        app.help.open = true;

        app.handle_key(KeyEvent::new(KeyCode::Char('E'), KeyModifiers::SHIFT));

        assert_eq!(
            app.error_message(),
            Some("[1] repeated error\n\n[2] different error\n\n[3] repeated error")
        );
    }

    #[test]
    fn lowercase_e_still_starts_help_search() {
        let mut app = review_test_app();
        app.help.open = true;

        app.handle_key(KeyEvent::new(KeyCode::Char('e'), KeyModifiers::NONE));

        assert!(app.help.open);
        assert!(app.help.search_editing);
        assert_eq!(app.help.query, "e");
    }

    #[test]
    fn uppercase_e_is_search_text_while_help_search_is_editing() {
        let mut app = review_test_app();
        app.help.open = true;
        app.help.search_editing = true;

        app.handle_key(KeyEvent::new(KeyCode::Char('E'), KeyModifiers::SHIFT));

        assert!(app.help.open);
        assert_eq!(app.help.query, "E");
        assert!(app.error_message().is_none());
    }

    #[test]
    fn error_history_keeps_the_latest_one_hundred_entries() {
        let mut app = review_test_app();
        for index in 0..=100 {
            app.set_error_message(format!("error {index}"));
        }

        assert_eq!(app.error_log.len(), 100);
        assert_eq!(app.error_log.front().map(String::as_str), Some("error 100"));
        assert_eq!(app.error_log.back().map(String::as_str), Some("error 1"));
    }

    #[test]
    fn help_opens_an_empty_error_log() {
        let mut app = review_test_app();
        app.flash_message = Some(("Reloaded".to_string(), app.tick_count + 25));
        app.help.open = true;

        app.handle_key(KeyEvent::new(KeyCode::Char('E'), KeyModifiers::SHIFT));

        assert_eq!(app.error_message(), Some("No errors recorded"));
        assert!(app.error_log_open());
    }

    #[test]
    fn handle_key_opens_help_when_no_overlay_is_active() {
        let mut app = review_test_app();

        app.handle_key(KeyEvent::new(KeyCode::Char('?'), KeyModifiers::NONE));

        assert!(app.help.open);
    }

    #[test]
    fn handle_key_reports_unbound_keys_as_unchanged() {
        let mut app = review_test_app();

        let changed = app.handle_key(KeyEvent::new(KeyCode::F(12), KeyModifiers::NONE));

        assert!(!changed);
    }

    /// A capital Q is a character someone may type into a body, so it must not
    /// tear the app down from under an open text input.
    #[test]
    fn uppercase_q_does_not_quit_while_a_text_input_is_open() {
        for open in [
            |app: &mut App| app.submit_state.open = true,
            |app: &mut App| app.merge_state.open = true,
            |app: &mut App| app.url_input_popup = true,
        ] {
            let mut app = review_test_app();
            open(&mut app);

            app.handle_key(KeyEvent::new(KeyCode::Char('Q'), KeyModifiers::NONE));

            assert!(app.running, "a text input let Q quit the app");
        }
    }

    #[test]
    fn ctrl_c_does_not_quit_while_a_text_input_is_open() {
        for open in [
            |app: &mut App| app.submit_state.open = true,
            |app: &mut App| app.merge_state.open = true,
            |app: &mut App| app.url_input_popup = true,
        ] {
            let mut app = review_test_app();
            open(&mut app);

            app.handle_key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL));

            assert!(app.running, "a text input let Ctrl-c quit the app");
        }
    }

    /// `?` is ordinary prose in a review comment; the help overlay must not
    /// swallow it while a text input has the keyboard.
    #[test]
    fn question_mark_does_not_open_help_while_a_text_input_is_open() {
        for open in [
            |app: &mut App| app.submit_state.open = true,
            |app: &mut App| app.merge_state.open = true,
            |app: &mut App| app.url_input_popup = true,
        ] {
            let mut app = review_test_app();
            open(&mut app);

            app.handle_key(KeyEvent::new(KeyCode::Char('?'), KeyModifiers::NONE));

            assert!(!app.help.open, "a text input let ? open the help overlay");
        }
    }

    #[test]
    fn task_log_opens_from_the_list_and_closes_with_q() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });

        app.handle_key(KeyEvent::new(KeyCode::Char('L'), KeyModifiers::NONE));

        assert!(app.task_log_open());
        assert_eq!(app.active_overlay(), Some(OverlayState::TaskLog));
        assert!(app.task_log_follow());

        app.handle_key(KeyEvent::new(KeyCode::Char('q'), KeyModifiers::NONE));

        assert!(!app.task_log_open());
        assert!(app.running);
    }

    #[test]
    fn task_log_opens_during_a_blocking_operation() {
        let mut app = review_test_app();
        app.start_operation(ActiveOperation::LoadingWorktreeDiff);

        app.handle_key(KeyEvent::new(KeyCode::Char('l'), KeyModifiers::SHIFT));

        assert!(app.task_log_open());
        assert_eq!(
            app.blocking_operation(),
            Some(ActiveOperation::LoadingWorktreeDiff)
        );
    }

    #[test]
    fn task_log_scroll_leaves_follow_and_g_returns_to_the_tail() {
        let mut app = review_test_app();
        app.task_log.open = true;
        app.task_log.follow = true;
        app.task_log.max_scroll.set(7);
        app.task_log.viewport.set(4);

        app.handle_key(KeyEvent::new(KeyCode::Char('k'), KeyModifiers::NONE));

        assert!(!app.task_log_follow());
        assert_eq!(app.task_log.scroll, 6);

        app.handle_key(KeyEvent::new(KeyCode::Char('g'), KeyModifiers::NONE));
        app.handle_key(KeyEvent::new(KeyCode::Char('g'), KeyModifiers::NONE));

        assert!(!app.task_log_follow());
        assert_eq!(app.task_log.scroll, 0);

        app.handle_key(KeyEvent::new(KeyCode::Char('G'), KeyModifiers::SHIFT));

        assert!(app.task_log_follow());
    }

    #[test]
    fn task_log_keys_do_not_move_the_list() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        app.pull_requests = vec![
            PullRequest::for_test("owner", "repo", 1),
            PullRequest::for_test("owner", "repo", 2),
        ];
        app.loading = false;
        app.task_log.open = true;
        app.task_log.follow = false;
        app.task_log.max_scroll.set(4);

        app.handle_key(KeyEvent::new(KeyCode::Char('j'), KeyModifiers::NONE));

        assert_eq!(app.selected_index, 0);
        assert!(!app.task_log_follow());
        assert_eq!(app.task_log.scroll, 1);
    }

    #[test]
    fn task_log_stays_closed_while_the_ci_popup_owns_l() {
        let mut app = review_test_app();
        app.ci_popup.open = true;
        app.pull_requests[0]
            .check_runs
            .push(crate::types::CheckRun {
                name: "build".to_string(),
                state: crate::types::ChecksState::Failure,
                status: String::new(),
                details_url: "https://example.com/job/1".to_string(),
                conclusion: "failure".to_string(),
                started_at: None,
                completed_at: None,
                output_summary: String::new(),
            });

        app.handle_key(KeyEvent::new(KeyCode::Char('L'), KeyModifiers::SHIFT));

        assert!(!app.task_log_open());
        assert!(app.ci_popup.open);
    }

    #[test]
    fn task_log_stays_closed_while_a_comment_is_being_typed() {
        let mut app = review_test_app();
        app.comment_editing = true;

        app.handle_key(KeyEvent::new(KeyCode::Char('L'), KeyModifiers::SHIFT));

        assert!(!app.task_log_open());
        assert!(app.comment_editing);
    }

    #[test]
    fn error_flash_is_copied_into_the_background_log() {
        crate::task_log::with_test_log(|| {
            let mut app = review_test_app();
            app.set_error_flash_message("checkout failed".to_string());
            app.set_error_flash_message("checkout failed".to_string());

            let lines = crate::task_log::global().snapshot().lines;
            assert_eq!(lines.len(), 1);
            assert_eq!(lines[0].kind, crate::task_log::TaskLogKind::Error);
            assert_eq!(lines[0].text, "checkout failed");
        });
    }
}
