use super::*;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

impl App {
    fn close_image_viewer(&mut self) {
        let Some(url) = self.images.viewer_url.take() else {
            return;
        };
        let kitty_layout = self.image_picker_ref().and_then(|picker| {
            (picker.protocol_type() == ratatui_image::picker::ProtocolType::Kitty)
                .then_some(picker.font_size())
        });
        let in_tmux = std::env::var("TERM").is_ok_and(|term| term.starts_with("tmux"))
            || std::env::var("TERM_PROGRAM").is_ok_and(|program| program == "tmux");

        if let Some(ImageState::Loaded(image)) = self.images.cache.borrow_mut().get_mut(&url) {
            image.release_all();
            if let Some(font_size) = kitty_layout {
                // Prime Kitty's cache with normal font metrics before inline rendering resumes.
                let _ = image.kitty_placement(
                    (font_size.width, font_size.height),
                    ratatui::layout::Rect::new(0, 0, 1, 1),
                    in_tmux,
                );
            }
        }
    }

    pub(super) fn push_diff_count_digit(&mut self, digit: char) {
        let value = digit.to_digit(10).expect("digit key must be ASCII numeric") as usize;
        let next = self
            .diff_count_prefix
            .unwrap_or(0)
            .saturating_mul(10)
            .saturating_add(value);
        self.diff_count_prefix = Some(next);
    }

    pub(super) fn take_diff_count_prefix(&mut self) -> Option<usize> {
        self.diff_count_prefix.take()
    }

    pub(super) fn handle_key_review(&mut self, key: KeyEvent) {
        if self.images.viewer_url.is_some() {
            if key.code == KeyCode::Esc {
                self.close_image_viewer();
            }
            return;
        }

        self.sync_markdown_preview_with_current_file();

        if key.code == KeyCode::Enter && key.modifiers.is_empty() {
            if self.toggle_markdown_details_at_cursor() {
                return;
            }
            if self.diff_focus == DiffFocus::DiffContent
                && (self.edit_pending_comment_at_cursor()
                    || self.jump_from_conversation_at_cursor()
                    || self.zoom_selected_conversation_image())
            {
                return;
            }
        }

        if self.handle_review_pending_f_key(key) {
            return;
        }
        if self.handle_review_pending_g_key(key) {
            return;
        }
        if self.handle_review_pending_v_key(key) {
            return;
        }
        if self.handle_review_pending_b_key(key) {
            return;
        }
        if self.handle_review_pending_y_key(key) {
            return;
        }
        if self.handle_review_pending_z_key(key) {
            return;
        }

        if self.diff_focus == DiffFocus::DiffContent
            && key.modifiers == KeyModifiers::NONE
            && let KeyCode::Char(c) = key.code
            && c.is_ascii_digit()
        {
            self.push_diff_count_digit(c);
            return;
        }

        if self.diff_focus == DiffFocus::DiffContent && key.code != KeyCode::Char('G') {
            self.diff_count_prefix = None;
        }

        if self.local_mode {
            match (key.code, key.modifiers) {
                (KeyCode::Char('M'), _)
                | (KeyCode::Char('a'), _)
                | (KeyCode::Char('A'), _)
                | (KeyCode::Char('!'), _)
                | (KeyCode::Char('x'), _)
                | (KeyCode::Char('@'), _)
                | (KeyCode::Char('#'), _)
                | (KeyCode::Char('d'), KeyModifiers::NONE) => return,
                _ => {}
            }
        }

        if key.modifiers == KeyModifiers::CONTROL {
            match key.code {
                KeyCode::Char('n') => {
                    self.navigate_list_pr(1);
                    return;
                }
                KeyCode::Char('p') => {
                    self.navigate_list_pr(-1);
                    return;
                }
                KeyCode::Char('r') => {
                    self.refresh_review();
                    return;
                }
                _ => {}
            }
        }

        if key.modifiers.is_empty() {
            let right = match key.code {
                KeyCode::Right | KeyCode::Char('l') => Some(true),
                KeyCode::Left | KeyCode::Char('h') => Some(false),
                _ => None,
            };
            if right.is_some_and(|right| self.move_conversation_image(right)) {
                return;
            }
        }

        // Global keys
        match key.code {
            KeyCode::Char('/') => {
                if self.diff_focus == DiffFocus::DiffContent {
                    self.diff_search.start_editing();
                } else {
                    self.search.start_editing();
                }
                return;
            }
            KeyCode::Char('q') => {
                if self.diff_focus == DiffFocus::DiffContent {
                    if !self.review_sidebar_open {
                        self.review_sidebar_open = true;
                    }
                    self.diff_focus = DiffFocus::FileList;
                } else if self.review.reviewing {
                    self.leave_review_confirm = Some(LeaveReview::Screen);
                } else {
                    self.leave_review_screen();
                }
                return;
            }
            KeyCode::Esc => {
                self.clear_pending_prefix();
                if self.markdown_preview_open {
                    self.close_markdown_preview();
                    return;
                }
                if !self.diff_search.query().is_empty() {
                    self.diff_search.clear_query();
                    self.diff_search.match_idx = None;
                    return;
                }
                if !self.search.query().is_empty() {
                    self.search.clear_query();
                    return;
                }
                if self.diff_focus == DiffFocus::DiffContent {
                    if !self.review_sidebar_open {
                        self.review_sidebar_open = true;
                    }
                    self.diff_focus = DiffFocus::FileList;
                } else if self.review.reviewing {
                    self.leave_review_confirm = Some(LeaveReview::Screen);
                } else if self.local_mode || self.startup_pr_mode {
                    // Single-screen modes have nowhere to go back to; Esc must not quit.
                } else {
                    self.leave_review_screen();
                }
                return;
            }
            KeyCode::Char('o') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                self.jump_back();
                return;
            }
            KeyCode::Char('i') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                self.jump_forward();
                return;
            }
            KeyCode::Char('o') => {
                self.open_review_target();
                return;
            }
            KeyCode::Char('+') => {
                self.open_reaction_selector();
                return;
            }
            KeyCode::Char('n') => {
                if !self.diff_search.query().is_empty() {
                    self.push_jump_mark();
                    self.jump_to_diff_match(true);
                }
                return;
            }
            KeyCode::Char('N') => {
                if !self.diff_search.query().is_empty() {
                    self.push_jump_mark();
                    self.jump_to_diff_match(false);
                }
                return;
            }
            KeyCode::Char('T') => {
                crate::telemetry::record_action("jump_to_file_counterpart");
                self.jump_to_file_counterpart();
                return;
            }
            KeyCode::Char('f') if key.modifiers == KeyModifiers::NONE => {
                self.start_prefix(PendingPrefix::Filter);
                return;
            }
            KeyCode::Char('v') if key.modifiers == KeyModifiers::NONE => {
                self.start_prefix(PendingPrefix::View);
                return;
            }
            KeyCode::Char('b') if key.modifiers == KeyModifiers::NONE => {
                self.start_prefix(PendingPrefix::Agent);
                return;
            }
            KeyCode::Char('w') => {
                self.diff_ignore_whitespace = !self.diff_ignore_whitespace;
                self.versions.bump_comments();
                return;
            }
            KeyCode::Char('W') => {
                self.show_whitespace = !self.show_whitespace;
                self.versions.bump_comments();
                let msg = if self.show_whitespace {
                    "Trailing whitespace visible"
                } else {
                    "Trailing whitespace hidden"
                };
                self.flash_message = Some((msg.to_string(), self.tick_count + 25));
                return;
            }
            KeyCode::Char('C') => {
                self.begin_new_left_comment();
                return;
            }
            KeyCode::Char('p') => {
                self.toggle_diff_view_mode();
                return;
            }
            KeyCode::Char('s') => {
                self.review_sidebar_open = !self.review_sidebar_open;
                if self.review_sidebar_open {
                    self.diff_focus = DiffFocus::FileList;
                } else if self.diff_focus == DiffFocus::FileList {
                    self.diff_focus = DiffFocus::DiffContent;
                }
                return;
            }
            KeyCode::Char('z') => {
                self.clear_fold_preview();
                self.start_prefix(PendingPrefix::Fold);
                return;
            }
            KeyCode::Char(' ') => {
                if self.diff_focus == DiffFocus::DiffContent
                    && self.pr_panel_view == PrPanelView::None
                {
                    if self.comment_selection_anchor.is_some() {
                        self.comment_selection_anchor = None;
                    } else {
                        self.comment_selection_anchor = Some(self.diff_cursor);
                    }
                }
                return;
            }
            KeyCode::Char('c') => {
                self.begin_new_comment();
                return;
            }
            KeyCode::Char('e') if !self.search.editing && !self.diff_search.editing => {
                // `e` = dismiss/done family:
                // - FileList: mark viewed (same muscle memory as List mute)
                // - DiffContent: resolve thread under cursor, else mark viewed
                if self.diff_focus == DiffFocus::FileList {
                    self.toggle_file_viewed_and_advance();
                    return;
                }
                // DiffContent: fall through so focus handler can resolve the thread or mark viewed.
            }
            KeyCode::Char('R') => {
                self.toggle_review_mode_or_submit();
                return;
            }
            KeyCode::Char('D') => {
                if self.review.reviewing {
                    self.leave_review_confirm = Some(LeaveReview::ReviewMode);
                }
                return;
            }
            KeyCode::Char('a') if !self.search.editing && !self.diff_search.editing => {
                self.open_pr_action_popup();
                return;
            }
            KeyCode::Char('A') if !self.search.editing && !self.diff_search.editing => {
                self.open_approve_popup();
                return;
            }
            KeyCode::Char('d')
                if key.modifiers == KeyModifiers::NONE
                    && !self.search.editing
                    && !self.diff_search.editing =>
            {
                self.open_draft_confirm_for_current_pr();
                return;
            }
            KeyCode::Char('!') if !self.search.editing && !self.diff_search.editing => {
                self.open_merge_popup_for_current_pr();
                return;
            }
            KeyCode::Char('x')
                if key.modifiers == KeyModifiers::NONE
                    && !self.search.editing
                    && !self.diff_search.editing =>
            {
                self.open_close_confirm_for_current_pr();
                return;
            }
            KeyCode::Char('@') if !self.search.editing && !self.diff_search.editing => {
                self.rerequest_reviewers_for_current_pr();
                return;
            }
            KeyCode::Char('#') if !self.search.editing && !self.diff_search.editing => {
                self.open_label_editor_for_current_pr();
                return;
            }
            KeyCode::Char('i') if !self.search.editing && !self.diff_search.editing => {
                self.toggle_conversation_panel();
                return;
            }
            KeyCode::Char('t') if !self.search.editing && !self.diff_search.editing => {
                self.toggle_comment_list_popup();
                return;
            }
            KeyCode::Char('r') => {
                let _ = self.begin_reply_comment();
                return;
            }
            _ => {}
        }

        match self.diff_focus {
            DiffFocus::FileList => {
                self.handle_file_list_review_key(key);
            }
            DiffFocus::DiffContent => {
                self.handle_diff_content_review_key(key);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{CheckRun, ChecksState, DiffFile, PullRequest, ReviewState};
    use std::fs;

    fn review_test_app(review_state: ReviewState) -> App {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        app.screen = Screen::Review(0);
        app.pull_requests = vec![PullRequest {
            owner: "owner".to_string(),
            repo: "repo".to_string(),
            number: 1,
            title: "PR 1".to_string(),
            body: String::new(),
            author: "author".to_string(),
            is_author: review_state == ReviewState::Mine,
            is_assignee: false,
            state: crate::types::PrState::Open,
            created_at: "2024-01-01T00:00:00Z".to_string(),
            updated_at: "2024-01-01T00:00:00Z".to_string(),
            closed_at: None,
            checks_state: ChecksState::Unknown,
            status_hydrated: false,
            details_hydrated: false,
            labels: Vec::new(),
            review_state,
            draft: false,
            reviewers: Vec::new(),
            check_runs: Vec::new(),
            head_ref_name: "branch-1".to_string(),
            head_oid: String::new(),
            base_ref_name: "main".to_string(),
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
        }];
        app
    }

    fn load_test_diff(app: &mut App) {
        app.diff_files = vec![DiffFile::from_patch(
            "src/main.rs",
            "@@ -1,2 +1,20 @@\n line1\n-line2\n+line2\n+line3\n+line4\n+line5\n+line6\n+line7\n+line8\n+line9\n+line10\n+line11\n+line12\n+line13\n+line14\n+line15\n+line16\n+line17\n+line18\n+line19",
            "modified",
        )];
        app.diff_file_index = 0;
    }

    fn set_editor_target_fixture(app: &mut App) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("src");
        fs::create_dir_all(&path).unwrap();
        fs::write(path.join("main.rs"), "fn main() {}\n").unwrap();
        app.worktree_path = Some(dir.path().to_path_buf());
        dir
    }

    #[test]
    fn review_screen_d_opens_draft_confirm_for_own_pr() {
        let mut app = review_test_app(ReviewState::Mine);

        app.handle_key_review(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::NONE));

        assert!(app.draft_confirm);
    }

    #[test]
    fn review_screen_d_opens_draft_confirm_for_other_authors_pr() {
        let mut app = review_test_app(ReviewState::Requested);
        app.pull_requests[0].is_author = false;
        app.pull_requests[0].author = "alice".to_string();

        app.handle_key_review(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::NONE));

        assert!(app.draft_confirm);
        assert!(app.flash_message.is_none());
    }

    #[test]
    fn review_screen_x_opens_close_confirm_for_own_pr() {
        let mut app = review_test_app(ReviewState::Mine);

        app.handle_key_review(KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE));

        assert!(app.close_confirm);
    }

    #[test]
    fn review_screen_ctrl_d_keeps_half_page_scroll_behavior() {
        let mut app = review_test_app(ReviewState::Mine);
        app.diff_focus = DiffFocus::DiffContent;
        load_test_diff(&mut app);
        let expected = app.diff_viewport_height() / 2;

        app.handle_key_review(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::CONTROL));

        assert!(!app.draft_confirm);
        assert!(!app.close_confirm);
        assert_eq!(app.diff_cursor, expected);
    }

    #[test]
    fn review_screen_d_in_diff_content_opens_draft_confirm_for_own_pr() {
        let mut app = review_test_app(ReviewState::Mine);
        app.diff_focus = DiffFocus::DiffContent;
        load_test_diff(&mut app);

        app.handle_key_review(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::NONE));

        assert!(app.draft_confirm);
    }

    #[test]
    fn review_screen_r_never_refreshes_and_ctrl_r_refreshes() {
        let mut app = review_test_app(ReviewState::Mine);
        app.diff_focus = DiffFocus::DiffContent;
        load_test_diff(&mut app);

        app.handle_key_review(KeyEvent::new(KeyCode::Char('r'), KeyModifiers::NONE));
        assert!(app.pending_action.is_none());
        assert!(!app.comment_editing);

        app.handle_key_review(KeyEvent::new(KeyCode::Char('r'), KeyModifiers::CONTROL));
        assert!(matches!(
            app.pending_action,
            Some(PendingAction::RefreshDiff(0))
        ));
    }

    #[test]
    fn review_screen_a_opens_pr_actions_menu_and_upper_a_opens_approve() {
        let mut app = review_test_app(ReviewState::Other);

        app.handle_key_review(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE));
        assert!(app.list_action_popup);
        assert!(!app.submit_state.open);
        assert!(app.available_list_actions().contains(&"Approve PR"));
        app.list_action_popup = false;

        app.handle_key_review(KeyEvent::new(KeyCode::Char('A'), KeyModifiers::SHIFT));
        assert!(app.submit_state.open);
        assert_eq!(app.submit_state.event, ReviewEvent::Approve);
    }

    #[test]
    fn review_screen_vl_opens_commit_selector_and_legacy_keys_do_not() {
        let mut app = review_test_app(ReviewState::Mine);
        app.local_mode = true;

        app.handle_key_review(KeyEvent::new(KeyCode::Char('O'), KeyModifiers::SHIFT));
        assert!(!app.commit_selector_open);

        app.handle_key_review(KeyEvent::new(KeyCode::Char('g'), KeyModifiers::NONE));
        app.handle_key_review(KeyEvent::new(KeyCode::Char('C'), KeyModifiers::SHIFT));
        assert!(!app.commit_selector_open);

        app.handle_key_review(KeyEvent::new(KeyCode::Char('v'), KeyModifiers::NONE));
        app.handle_key_review(KeyEvent::new(KeyCode::Char('l'), KeyModifiers::NONE));
        assert!(app.commit_selector_open);
    }

    #[test]
    fn review_diff_gu_jumps_to_next_unviewed_file() {
        let mut app = review_test_app(ReviewState::Mine);
        app.diff_files = vec![
            DiffFile::from_status("src/a.rs", "modified"),
            DiffFile::from_status("src/b.rs", "modified"),
        ];
        app.diff_files[0].viewed = true;
        app.diff_file_index = 0;
        app.diff_focus = DiffFocus::DiffContent;

        app.handle_key_review(KeyEvent::new(KeyCode::Char('g'), KeyModifiers::NONE));
        app.handle_key_review(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::NONE));

        assert_eq!(app.diff_file_index, 1);
    }

    #[test]
    fn review_diff_zi_and_enter_zoom_conversation_image_and_upper_z_does_not() {
        let mut app = review_test_app(ReviewState::Mine);
        app.diff_focus = DiffFocus::DiffContent;
        app.pr_panel_view = PrPanelView::Conversation;
        app.set_conv_media_map(vec![Some("https://example.com/pic.png".to_string())]);
        app.images.cache.borrow_mut().insert(
            "https://example.com/pic.png".into(),
            ImageState::Loaded(Box::new(LoadedImage::new(image::DynamicImage::new_rgba8(
                4, 4,
            )))),
        );

        app.handle_key_review(KeyEvent::new(KeyCode::Char('Z'), KeyModifiers::SHIFT));
        assert!(app.images.viewer_url.is_none());

        app.handle_key_review(KeyEvent::new(KeyCode::Char('z'), KeyModifiers::NONE));
        app.handle_key_review(KeyEvent::new(KeyCode::Char('i'), KeyModifiers::NONE));
        assert_eq!(
            app.images.viewer_url.as_deref(),
            Some("https://example.com/pic.png")
        );
        app.images.viewer_url = None;

        app.handle_key_review(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(
            app.images.viewer_url.as_deref(),
            Some("https://example.com/pic.png")
        );
    }

    #[test]
    fn conversation_enter_jumps_to_change_map_file_symbol_and_outline() {
        let mut app = review_test_app(ReviewState::Mine);
        app.diff_files = vec![
            DiffFile::from_patch(
                "domain/item/update_item.go",
                "@@ -1,1 +1,3 @@\n+func UpdateItem() {}\n+type ItemUpdater interface{}\n",
                "modified",
            ),
            DiffFile::from_patch(
                "handler/grpc/item.go",
                "@@ -1,1 +1,2 @@\n+func HandleItem() {}\n",
                "modified",
            ),
        ];
        app.diff_focus = DiffFocus::DiffContent;
        app.pr_panel_view = PrPanelView::Conversation;
        app.diff_file_index = 0;
        app.set_conv_jump_map(vec![
            Some(ConversationJumpTarget::File(1)),
            Some(ConversationJumpTarget::Symbol {
                file_index: 0,
                diff_idx: 1,
                name: "UpdateItem".into(),
            }),
            Some(ConversationJumpTarget::SymbolOutline),
        ]);

        // Row 0: jump to file 1
        app.diff_cursor = 0;
        app.handle_key_review(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(app.pr_panel_view, PrPanelView::None);
        assert_eq!(app.diff_file_index, 1);

        // Row 1: jump to symbol in file 0 even when diff_file_index is already 0
        app.pr_panel_view = PrPanelView::Conversation;
        app.diff_file_index = 0;
        app.diff_cursor = 1;
        app.handle_key_review(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(app.pr_panel_view, PrPanelView::None);
        assert_eq!(app.diff_file_index, 0);
        assert_eq!(
            app.pending_diff_jump.map(|(target, _)| target),
            Some(MovedJumpTarget {
                file_index: 0,
                diff_idx: 1,
            })
        );
        assert_eq!(app.diff_search.query(), "UpdateItem");

        // Row 2: open symbol outline
        app.pr_panel_view = PrPanelView::Conversation;
        app.diff_cursor = 2;
        app.handle_key_review(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(app.code_nav.symbol_outline_open);
    }

    #[test]
    fn conversation_enter_toggles_change_map_expanded_and_resets_on_pr_switch() {
        let mut app = review_test_app(ReviewState::Mine);
        app.diff_focus = DiffFocus::DiffContent;
        app.pr_panel_view = PrPanelView::Conversation;
        app.set_conv_jump_map(vec![Some(ConversationJumpTarget::ToggleChangeMap)]);

        assert!(!app.change_map_expanded());

        app.diff_cursor = 0;
        app.handle_key_review(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(app.change_map_expanded());
        assert_eq!(app.pr_panel_view, PrPanelView::Conversation);

        app.handle_key_review(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(!app.change_map_expanded());

        app.handle_key_review(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(app.change_map_expanded());

        app.clear_conversation_row_maps();
        assert!(!app.change_map_expanded());
    }

    #[test]
    fn symbol_jump_reveals_viewed_collapsed_or_filtered_file_in_sidebar() {
        let mut app = review_test_app(ReviewState::Mine);
        app.diff_files = vec![
            DiffFile::from_patch(
                "domain/item/update_item.go",
                "@@ -1,1 +1,2 @@\n+func UpdateItem() {}\n",
                "modified",
            ),
            DiffFile::from_patch(
                "handler/grpc/item_test.go",
                "@@ -1,1 +1,2 @@\n+func TestHandleItem() {}\n",
                "modified",
            ),
        ];
        app.diff_files[0].viewed = true;
        app.diff_files[1].is_test = true;
        app.hide_viewed = true;
        app.collapsed_dirs.insert("domain/item".to_string());
        app.versions.bump_collapsed();
        app.diff_filter = DiffFilter::Impl;
        app.diff_focus = DiffFocus::DiffContent;
        app.pr_panel_view = PrPanelView::Conversation;
        app.diff_file_index = 1;
        app.set_conv_jump_map(vec![
            Some(ConversationJumpTarget::Symbol {
                file_index: 0,
                diff_idx: 1,
                name: "UpdateItem".into(),
            }),
            Some(ConversationJumpTarget::Symbol {
                file_index: 1,
                diff_idx: 1,
                name: "TestHandleItem".into(),
            }),
        ]);

        // Before jumping, file 0 is hidden (viewed + collapsed dir) and file 1 is hidden (Impl filter).
        assert!(!app.visible_files().contains(&0));
        assert!(!app.visible_files().contains(&1));

        // Jump to symbol in file 0: expands its directory and shows viewed files so sidebar focuses it.
        app.diff_cursor = 0;
        app.handle_key_review(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(app.pr_panel_view, PrPanelView::None);
        assert_eq!(app.diff_file_index, 0);
        assert!(
            app.visible_files().contains(&0),
            "jumped-to file 0 must be visible in sidebar"
        );
        assert!(!app.collapsed_dirs.contains("domain/item"));

        // Jump to symbol in test file 1 while Impl filter is active: relaxes filter so sidebar focuses it.
        app.pr_panel_view = PrPanelView::Conversation;
        app.diff_cursor = 1;
        app.handle_key_review(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(app.pr_panel_view, PrPanelView::None);
        assert_eq!(app.diff_file_index, 1);
        assert!(
            app.visible_files().contains(&1),
            "jumped-to test file 1 must be visible in sidebar"
        );
    }

    #[test]
    fn review_screen_upper_x_does_not_toggle_hide_generated() {
        let mut app = review_test_app(ReviewState::Mine);
        app.hide_generated = false;

        app.handle_key_review(KeyEvent::new(KeyCode::Char('X'), KeyModifiers::SHIFT));

        assert!(!app.hide_generated);
    }

    #[test]
    fn review_screen_r_does_not_start_prefix() {
        let mut app = review_test_app(ReviewState::Mine);

        app.handle_key_review(KeyEvent::new(KeyCode::Char('r'), KeyModifiers::NONE));

        assert_eq!(app.pending_prefix(), None);
    }

    #[test]
    fn review_screen_s_toggles_sidebar() {
        let mut app = review_test_app(ReviewState::Mine);
        app.diff_focus = DiffFocus::FileList;

        app.handle_key_review(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::NONE));

        assert!(!app.review_sidebar_open);
        assert_eq!(app.diff_focus, DiffFocus::DiffContent);

        app.handle_key_review(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::NONE));

        assert!(app.review_sidebar_open);
        assert_eq!(app.diff_focus, DiffFocus::FileList);
    }

    #[test]
    fn review_screen_h_opens_closed_sidebar() {
        let mut app = review_test_app(ReviewState::Mine);
        app.diff_focus = DiffFocus::DiffContent;
        app.review_sidebar_open = false;

        app.handle_key_review(KeyEvent::new(KeyCode::Char('h'), KeyModifiers::NONE));

        assert!(app.review_sidebar_open);
        assert_eq!(app.diff_focus, DiffFocus::FileList);
    }

    #[test]
    fn review_screen_sort_moves_to_filter_prefix() {
        let mut app = review_test_app(ReviewState::Mine);
        let initial_key = app.file_sort_key;
        let initial_dir = app.file_sort_dir;

        app.handle_key_review(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::NONE));

        assert_eq!(app.file_sort_key, initial_key);
        assert_eq!(app.file_sort_dir, initial_dir);

        app.handle_key_review(KeyEvent::new(KeyCode::Char('f'), KeyModifiers::NONE));
        app.handle_key_review(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::NONE));

        assert_ne!(app.file_sort_key, initial_key);

        app.handle_key_review(KeyEvent::new(KeyCode::Char('f'), KeyModifiers::NONE));
        app.handle_key_review(KeyEvent::new(KeyCode::Char('S'), KeyModifiers::NONE));

        assert_ne!(app.file_sort_dir, initial_dir);
    }

    #[test]
    fn review_screen_upper_t_toggles_implementation_and_test() {
        let mut app = review_test_app(ReviewState::Mine);
        app.diff_files = vec![
            DiffFile::from_status("src/user.ts", "modified"),
            DiffFile::from_status("src/user.test.ts", "modified"),
        ];
        app.diff_scroll = 8;
        app.diff_cursor = 4;
        app.diff_h_scroll = 3;

        app.handle_key_review(KeyEvent::new(KeyCode::Char('T'), KeyModifiers::NONE));

        assert_eq!(app.diff_file_index, 1);
        assert_eq!(
            (app.diff_scroll, app.diff_cursor, app.diff_h_scroll),
            (0, 0, 0)
        );

        app.handle_key_review(KeyEvent::new(KeyCode::Char('T'), KeyModifiers::NONE));

        assert_eq!(app.diff_file_index, 0);
    }

    #[test]
    fn review_screen_upper_t_keeps_hidden_counterpart_selected_out() {
        let mut app = review_test_app(ReviewState::Mine);
        app.diff_files = vec![
            DiffFile::from_status("src/user.ts", "modified"),
            DiffFile::from_status("src/user.test.ts", "modified"),
        ];
        app.diff_filter = DiffFilter::Impl;

        app.handle_key_review(KeyEvent::new(KeyCode::Char('T'), KeyModifiers::NONE));

        assert_eq!(app.diff_file_index, 0);
        assert_eq!(app.diff_filter, DiffFilter::Impl);
        assert_eq!(
            app.flash_message
                .as_ref()
                .map(|(message, _)| message.as_str()),
            Some("No visible implementation/test counterpart")
        );
    }

    #[test]
    fn review_screen_upper_w_names_trailing_whitespace_in_the_toast() {
        let mut app = review_test_app(ReviewState::Mine);

        app.handle_key_review(KeyEvent::new(KeyCode::Char('W'), KeyModifiers::NONE));
        assert_eq!(
            app.flash_message
                .as_ref()
                .map(|(message, _)| message.as_str()),
            Some("Trailing whitespace visible")
        );

        app.handle_key_review(KeyEvent::new(KeyCode::Char('W'), KeyModifiers::NONE));
        assert_eq!(
            app.flash_message
                .as_ref()
                .map(|(message, _)| message.as_str()),
            Some("Trailing whitespace hidden")
        );
    }

    #[test]
    fn review_screen_o_does_not_start_prefix() {
        let mut app = review_test_app(ReviewState::Mine);

        app.handle_key_review(KeyEvent::new(KeyCode::Char('o'), KeyModifiers::NONE));

        assert_eq!(app.pending_prefix(), None);
    }

    #[test]
    fn review_screen_ba_opens_initial_prompt_without_a_diff_file() {
        let mut app = review_test_app(ReviewState::Mine);
        app.pr_panel_view = PrPanelView::Conversation;

        app.handle_key_review(KeyEvent::new(KeyCode::Char('b'), KeyModifiers::NONE));
        app.handle_key_review(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE));

        assert!(app.agent_instruction_popup);
        assert!(app.agent_instruction_is_initial_prompt());
        assert!(app.pending_action.is_none());
        assert!(!app.launch_agent);
        assert!(app.editor_file_path.is_none());
    }

    #[test]
    fn local_review_screen_ba_targets_current_file_for_agent() {
        let mut app = review_test_app(ReviewState::Mine);
        let _dir = set_editor_target_fixture(&mut app);
        app.local_mode = true;
        app.local_repo.root = _dir.path().to_path_buf();
        app.diff_focus = DiffFocus::DiffContent;
        load_test_diff(&mut app);

        app.handle_key_review(KeyEvent::new(KeyCode::Char('b'), KeyModifiers::NONE));
        app.handle_key_review(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE));

        assert!(app.launch_agent);
        assert_eq!(
            app.editor_file_path.as_ref().map(|(path, line)| (
                path.file_name().unwrap().to_string_lossy().to_string(),
                *line
            )),
            Some(("main.rs".to_string(), 1))
        );
    }

    #[test]
    fn review_screen_ba_opens_initial_prompt_before_checkout() {
        let mut app = review_test_app(ReviewState::Mine);
        app.diff_focus = DiffFocus::DiffContent;
        load_test_diff(&mut app);

        app.handle_key_review(KeyEvent::new(KeyCode::Char('b'), KeyModifiers::NONE));
        app.handle_key_review(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE));

        assert!(app.agent_instruction_popup);
        assert!(app.pending_action.is_none());
        assert!(!app.launch_agent);
    }

    #[test]
    fn review_screen_gf_opens_selected_file_from_file_list() {
        let mut app = review_test_app(ReviewState::Mine);
        let _dir = set_editor_target_fixture(&mut app);
        load_test_diff(&mut app);

        app.handle_key_review(KeyEvent::new(KeyCode::Char('g'), KeyModifiers::NONE));
        app.handle_key_review(KeyEvent::new(KeyCode::Char('f'), KeyModifiers::NONE));

        assert!(!app.launch_editor_in_worktree);
        assert_eq!(
            app.editor_file_path.as_ref().map(|(path, line)| (
                path.file_name().unwrap().to_string_lossy().to_string(),
                *line
            )),
            Some(("main.rs".to_string(), 1))
        );
    }

    #[test]
    fn review_screen_gf_requests_local_checkout_before_opening_editor() {
        let mut app = review_test_app(ReviewState::Mine);
        app.diff_focus = DiffFocus::DiffContent;
        load_test_diff(&mut app);

        app.handle_key_review(KeyEvent::new(KeyCode::Char('g'), KeyModifiers::NONE));
        app.handle_key_review(KeyEvent::new(KeyCode::Char('f'), KeyModifiers::NONE));

        assert!(matches!(
            app.pending_action,
            Some(PendingAction::LaunchCheckout)
        ));
        assert!(app.editor_file_path.is_none());
    }

    #[test]
    fn review_screen_gt_launches_terminal_when_worktree_exists() {
        let mut app = review_test_app(ReviewState::Mine);
        let _dir = set_editor_target_fixture(&mut app);

        app.handle_key_review(KeyEvent::new(KeyCode::Char('g'), KeyModifiers::NONE));
        app.handle_key_review(KeyEvent::new(KeyCode::Char('t'), KeyModifiers::NONE));

        assert!(app.launch_shell_in_worktree);
        assert_eq!(app.pending_prefix(), None);
    }

    #[test]
    fn review_screen_gt_requests_local_checkout_before_opening_terminal() {
        let mut app = review_test_app(ReviewState::Mine);

        app.handle_key_review(KeyEvent::new(KeyCode::Char('g'), KeyModifiers::NONE));
        app.handle_key_review(KeyEvent::new(KeyCode::Char('t'), KeyModifiers::NONE));

        assert!(!app.launch_shell_in_worktree);
        assert!(matches!(
            app.pending_action,
            Some(PendingAction::LaunchCheckout)
        ));
    }

    #[test]
    fn local_mode_approve_is_ignored() {
        let mut app = review_test_app(ReviewState::Other);
        app.local_mode = true;

        app.handle_key_review(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE));
        app.handle_key_review(KeyEvent::new(KeyCode::Char('A'), KeyModifiers::SHIFT));

        assert!(!app.list_action_popup);
        assert!(!app.submit_state.open);
    }

    #[test]
    fn local_mode_file_list_e_marks_the_file_viewed() {
        let mut app = review_test_app(ReviewState::Mine);
        load_test_diff(&mut app);
        app.local_mode = true;
        app.diff_focus = DiffFocus::FileList;
        assert!(!app.diff_files[0].viewed);

        app.handle_key_review(KeyEvent::new(KeyCode::Char('e'), KeyModifiers::NONE));

        assert!(app.diff_files[0].viewed);
        assert!(app.pending_action.is_none());
    }

    #[test]
    fn local_mode_diff_e_marks_viewed_and_does_not_resolve_a_thread() {
        let mut app = review_test_app(ReviewState::Mine);
        load_test_diff(&mut app);
        app.local_mode = true;
        app.diff_focus = DiffFocus::DiffContent;
        app.diff_cursor = 0;
        app.set_cursor_comment_targets(vec![CommentTarget::Reply { comment_id: 7 }]);
        app.diff_comments = std::sync::Arc::new(std::collections::HashMap::from([(
            "src/main.rs".into(),
            vec![crate::types::CommentThread {
                node_id: "thread-node".into(),
                path: "src/main.rs".into(),
                line: Some(1),
                original_line: None,
                side: "RIGHT".into(),
                comments: vec![crate::types::ReviewComment {
                    is_minimized: false,
                    id: 7,
                    node_id: "comment-node".into(),
                    html_url: String::new(),
                    review_id: None,
                    author: "alice".into(),
                    body: "nits".into(),
                    created_at: String::new(),
                    updated_at: String::new(),
                    path: "src/main.rs".into(),
                    line: Some(1),
                    original_line: None,
                    side: "RIGHT".into(),
                    reactions: std::collections::HashMap::new(),
                }],
                is_resolved: false,
                is_outdated: false,
            }],
        )]));
        app.rebuild_comment_index();

        app.handle_key_review(KeyEvent::new(KeyCode::Char('e'), KeyModifiers::NONE));

        assert!(app.diff_files[0].viewed);
        assert!(app.pending_action.is_none());
    }

    #[test]
    fn local_mode_file_list_d_does_not_toggle_draft() {
        let mut app = review_test_app(ReviewState::Mine);
        app.local_mode = true;
        app.diff_focus = DiffFocus::FileList;

        app.handle_key_review(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::NONE));

        assert!(!app.draft_confirm);
        assert!(app.pending_action.is_none());
    }

    #[test]
    fn local_mode_diff_backspace_deletes_and_enter_edits_pending_comment() {
        let mut app = review_test_app(ReviewState::Mine);
        load_test_diff(&mut app);
        app.local_mode = true;
        app.diff_focus = DiffFocus::DiffContent;
        app.diff_cursor = 0;
        app.review.reviewing = true;
        app.review
            .pending_comments
            .push(crate::types::PendingReviewComment {
                id: 0,
                path: "src/main.rs".into(),
                line: None,
                side: String::new(),
                body: "drop this".into(),
                start_line: None,
                start_side: None,
                in_reply_to: None,
            });

        // `d` no longer deletes pending comments.
        app.handle_key_review(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::NONE));
        assert_eq!(app.review.pending_comments.len(), 1);

        // `e` marks viewed instead of editing pending comments.
        app.handle_key_review(KeyEvent::new(KeyCode::Char('e'), KeyModifiers::NONE));
        assert!(!app.comment_editing);
        assert!(app.diff_files[0].viewed);
        app.diff_files[0].viewed = false;
        app.diff_focus = DiffFocus::DiffContent;

        // `Enter` opens the pending comment for editing, and `Esc` keeps it intact.
        app.handle_key_review(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(app.comment_editing);
        assert_eq!(textarea_text(&app.comment), "drop this");
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert!(!app.comment_editing);
        assert_eq!(app.review.pending_comments.len(), 1);

        // `Backspace` deletes it.
        app.handle_key_review(KeyEvent::new(KeyCode::Backspace, KeyModifiers::NONE));
        assert!(app.review.pending_comments.is_empty());
        assert!(app.pending_action.is_none());
    }

    #[test]
    fn local_mode_d_discards_the_pending_review() {
        let mut app = review_test_app(ReviewState::Mine);
        app.local_mode = true;
        app.review.reviewing = true;
        app.review
            .pending_comments
            .push(crate::types::PendingReviewComment {
                id: 0,
                path: "src/main.rs".into(),
                line: Some(1),
                side: "RIGHT".into(),
                body: "looks wrong".into(),
                start_line: None,
                start_side: None,
                in_reply_to: None,
            });

        app.handle_key(KeyEvent::new(KeyCode::Char('D'), KeyModifiers::NONE));
        app.handle_key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE));

        assert!(!app.review.reviewing);
        assert!(app.review.pending_comments.is_empty());
    }

    #[test]
    fn local_mode_at_does_not_request_reviewers() {
        let mut app = review_test_app(ReviewState::Mine);
        app.local_mode = true;
        app.pull_requests[0].reviewers = vec![crate::types::ReviewerInfo {
            login: "alice".into(),
            state: crate::types::ReviewerState::Approved,
            is_bot: false,
            is_team: false,
        }];

        app.handle_key_review(KeyEvent::new(KeyCode::Char('@'), KeyModifiers::NONE));

        assert!(app.pending_action.is_none());
    }

    #[test]
    fn local_mode_diff_help_offers_mark_viewed_instead_of_resolve() {
        let mut app = review_test_app(ReviewState::Mine);
        app.local_mode = true;
        app.screen = Screen::Review(0);
        app.diff_focus = DiffFocus::DiffContent;

        let entries = app.available_help_entries();
        assert!(
            entries.iter().any(|entry| entry.keys == "e"
                && entry.desc.to_lowercase().contains("mark file as viewed"))
        );
        assert!(
            !entries
                .iter()
                .any(|entry| entry.keys == "e" && entry.desc.to_lowercase().contains("resolve"))
        );
    }

    #[test]
    fn local_mode_jump_prefix_ci_is_ignored() {
        let mut app = review_test_app(ReviewState::Other);
        app.local_mode = true;

        app.handle_key_review(KeyEvent::new(KeyCode::Char('g'), KeyModifiers::NONE));
        app.handle_key_review(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::NONE));

        assert!(!app.ci_popup.open);
    }

    #[test]
    fn local_mode_q_quits_from_the_file_list() {
        let mut app = review_test_app(ReviewState::Other);
        app.local_mode = true;
        app.diff_focus = DiffFocus::FileList;
        app.diff_files.clear();

        app.handle_key(KeyEvent::new(KeyCode::Char('q'), KeyModifiers::NONE));

        assert!(!app.running);
    }

    #[test]
    fn single_pr_mode_q_quits_from_the_file_list() {
        let mut app = review_test_app(ReviewState::Other);
        app.startup_pr_mode = true;
        app.diff_focus = DiffFocus::FileList;

        app.handle_key(KeyEvent::new(KeyCode::Char('q'), KeyModifiers::NONE));

        assert!(!app.running);
    }

    fn start_review_with_a_pending_comment(app: &mut App) {
        app.review.start();
        app.review
            .pending_comments
            .push(crate::types::PendingReviewComment {
                id: 0,
                path: "src/main.rs".to_string(),
                line: Some(1),
                side: "RIGHT".to_string(),
                body: "nit".to_string(),
                start_line: None,
                start_side: None,
                in_reply_to: None,
            });
    }

    fn ctrl_c() -> KeyEvent {
        KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL)
    }

    fn press(app: &mut App, c: char) {
        app.handle_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
    }

    #[test]
    fn ctrl_c_quits_from_review_without_a_pending_review() {
        let mut app = review_test_app(ReviewState::Other);

        app.handle_key(ctrl_c());

        assert!(!app.running);
    }

    #[test]
    fn ctrl_c_asks_before_dropping_pending_review_comments() {
        let mut app = review_test_app(ReviewState::Other);
        start_review_with_a_pending_comment(&mut app);

        app.handle_key(ctrl_c());
        assert!(app.running);
        assert_eq!(app.review.pending_comments.len(), 1);

        press(&mut app, 'y');
        assert!(!app.running);
    }

    fn draw_review_text(app: &App) -> String {
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 40)).unwrap();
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
    fn the_quit_prompt_is_drawn_above_the_help_overlay() {
        let mut app = review_test_app(ReviewState::Other);
        start_review_with_a_pending_comment(&mut app);
        app.help.open = true;

        app.handle_key(ctrl_c());
        let screen = draw_review_text(&app);

        assert!(screen.contains("Quit"), "quit prompt title missing");
        assert!(screen.contains("Discard 1 pending comments?"));
    }

    #[test]
    fn the_rerequest_prompt_names_the_reviewers() {
        let mut app = review_test_app(ReviewState::Mine);
        app.pull_requests[0]
            .reviewers
            .push(crate::types::ReviewerInfo {
                login: "alice".to_string(),
                state: crate::types::ReviewerState::Pending,
                is_bot: false,
                is_team: false,
            });

        press(&mut app, '@');
        let screen = draw_review_text(&app);

        assert!(screen.contains("Re-request review"));
        assert!(screen.contains("alice"));
    }

    #[test]
    fn the_quit_prompt_answers_even_over_an_open_overlay() {
        for open in [
            |app: &mut App| app.comment_list.open = true,
            |app: &mut App| app.help.open = true,
            |app: &mut App| app.task_log.open = true,
        ] {
            let mut app = review_test_app(ReviewState::Other);
            start_review_with_a_pending_comment(&mut app);
            open(&mut app);

            app.handle_key(ctrl_c());
            assert!(app.running);
            press(&mut app, 'y');

            assert!(!app.running);
        }
    }

    #[test]
    fn esc_on_the_quit_prompt_keeps_the_pending_review() {
        let mut app = review_test_app(ReviewState::Other);
        start_review_with_a_pending_comment(&mut app);

        app.handle_key(ctrl_c());
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));

        assert!(app.running);
        assert!(app.review.reviewing);
        assert_eq!(app.review.pending_comments.len(), 1);
    }

    #[test]
    fn capital_d_asks_before_discarding_the_pending_review() {
        let mut app = review_test_app(ReviewState::Other);
        start_review_with_a_pending_comment(&mut app);

        press(&mut app, 'D');
        assert!(app.review.reviewing);
        assert_eq!(app.review.pending_comments.len(), 1);

        press(&mut app, 'y');
        assert!(!app.review.reviewing);
        assert!(app.review.pending_comments.is_empty());
        assert!(app.running);
        assert!(matches!(app.screen, Screen::Review(0)));
    }

    #[test]
    fn esc_on_the_discard_prompt_keeps_the_pending_review() {
        let mut app = review_test_app(ReviewState::Other);
        start_review_with_a_pending_comment(&mut app);

        press(&mut app, 'D');
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));

        assert!(app.review.reviewing);
        assert_eq!(app.review.pending_comments.len(), 1);
    }

    #[test]
    fn page_and_home_end_keys_move_the_diff_like_their_vim_counterparts() {
        let ctrl = |c| KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL);
        let plain = |code| KeyEvent::new(code, KeyModifiers::NONE);
        let cases = [
            (vec![], plain(KeyCode::PageDown), vec![ctrl('f')]),
            (
                vec![plain(KeyCode::End)],
                plain(KeyCode::PageUp),
                vec![ctrl('b')],
            ),
            (vec![], plain(KeyCode::End), vec![plain(KeyCode::Char('G'))]),
            (
                vec![plain(KeyCode::End)],
                plain(KeyCode::Home),
                vec![plain(KeyCode::Char('g')), plain(KeyCode::Char('g'))],
            ),
        ];

        for (setup, alias, vim_keys) in cases {
            let mut by_alias = review_test_app(ReviewState::Other);
            let mut by_vim = review_test_app(ReviewState::Other);
            for app in [&mut by_alias, &mut by_vim] {
                load_test_diff(app);
                app.diff_focus = DiffFocus::DiffContent;
                for key in &setup {
                    app.handle_key(*key);
                }
            }
            let before = by_alias.diff_cursor;

            by_alias.handle_key(alias);
            for key in vim_keys {
                by_vim.handle_key(key);
            }

            assert_ne!(by_alias.diff_cursor, before, "{alias:?} did not move");
            assert_eq!(by_alias.diff_cursor, by_vim.diff_cursor, "{alias:?}");
        }
    }

    #[test]
    fn page_and_home_end_keys_move_the_file_list_like_their_vim_counterparts() {
        let ctrl = |c| KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL);
        let plain = |code| KeyEvent::new(code, KeyModifiers::NONE);
        let cases = [
            (vec![], plain(KeyCode::PageDown), vec![ctrl('f')]),
            (
                vec![plain(KeyCode::End)],
                plain(KeyCode::PageUp),
                vec![ctrl('b')],
            ),
            (vec![], plain(KeyCode::End), vec![plain(KeyCode::Char('G'))]),
            (
                vec![plain(KeyCode::End)],
                plain(KeyCode::Home),
                vec![plain(KeyCode::Char('g')), plain(KeyCode::Char('g'))],
            ),
        ];
        let files = || {
            (0..60)
                .map(|i| {
                    DiffFile::from_patch(
                        &format!("src/f{i:02}.rs"),
                        "@@ -1 +1 @@\n-a\n+b",
                        "modified",
                    )
                })
                .collect::<Vec<_>>()
        };

        for (setup, alias, vim_keys) in cases {
            let mut by_alias = review_test_app(ReviewState::Other);
            let mut by_vim = review_test_app(ReviewState::Other);
            for app in [&mut by_alias, &mut by_vim] {
                app.diff_files = files();
                app.diff_focus = DiffFocus::FileList;
                for key in &setup {
                    app.handle_key(*key);
                }
            }
            let selection = |app: &App| {
                (
                    app.diff_file_index,
                    app.focused_dir.clone(),
                    app.pr_panel_view == PrPanelView::Conversation,
                )
            };
            let before = selection(&by_alias);

            by_alias.handle_key(alias);
            for key in vim_keys {
                by_vim.handle_key(key);
            }

            assert_ne!(selection(&by_alias), before, "{alias:?} did not move");
            assert_eq!(selection(&by_alias), selection(&by_vim), "{alias:?}");
        }
    }

    #[test]
    fn local_mode_esc_does_not_exit_when_diff_is_empty() {
        let mut app = review_test_app(ReviewState::Other);
        app.local_mode = true;
        app.diff_focus = DiffFocus::FileList;
        app.diff_files.clear();

        app.handle_key_review(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));

        assert!(app.running);
        assert!(matches!(app.screen, Screen::Review(0)));
    }

    #[test]
    fn review_screen_vc_opens_ci_popup_and_gc_does_not() {
        let mut app = review_test_app(ReviewState::Other);
        app.pull_requests[0].check_runs = vec![CheckRun {
            name: "CI".to_string(),
            state: ChecksState::Success,
            status: String::new(),
            details_url: "https://example.com/ci".to_string(),
            output_summary: String::new(),
            started_at: None,
            completed_at: None,
            conclusion: String::new(),
        }];
        app.ci_popup.annotation_scroll = 7;
        app.comment_list.list_h_scroll = 16;

        app.handle_key_review(KeyEvent::new(KeyCode::Char('g'), KeyModifiers::NONE));
        app.handle_key_review(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::NONE));
        assert!(!app.ci_popup.open);

        app.handle_key_review(KeyEvent::new(KeyCode::Char('v'), KeyModifiers::NONE));
        app.handle_key_review(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::NONE));

        assert_eq!(app.pr_panel_view, PrPanelView::None);
        assert!(app.ci_popup.open);
        assert_eq!(app.ci_popup.annotation_scroll, 0);
        assert_eq!(app.comment_list.list_h_scroll, 0);
        assert!(!app.discussion_detail_focused());
    }

    #[test]
    fn review_screen_vc_opens_ci_popup_while_checks_are_loading() {
        let mut app = review_test_app(ReviewState::Other);

        app.handle_key_review(KeyEvent::new(KeyCode::Char('v'), KeyModifiers::NONE));
        app.handle_key_review(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::NONE));

        assert!(app.ci_popup.open);
    }

    #[test]
    fn review_screen_t_and_vt_toggle_comment_list_popup() {
        let mut app = review_test_app(ReviewState::Other);
        app.comment_list.scroll = 7;

        app.handle_key_review(KeyEvent::new(KeyCode::Char('t'), KeyModifiers::NONE));
        assert!(app.comment_list.open);
        assert_eq!(app.comment_list.scroll, 0);
        assert!(!app.discussion_detail_focused());

        app.handle_key_review(KeyEvent::new(KeyCode::Char('t'), KeyModifiers::NONE));
        assert!(!app.comment_list.open);

        app.comment_list.scroll = 5;
        app.handle_key_review(KeyEvent::new(KeyCode::Char('v'), KeyModifiers::NONE));
        app.handle_key_review(KeyEvent::new(KeyCode::Char('t'), KeyModifiers::NONE));
        assert!(app.comment_list.open);
        assert_eq!(app.comment_list.scroll, 0);
        assert!(!app.discussion_detail_focused());

        app.handle_key_review(KeyEvent::new(KeyCode::Char('v'), KeyModifiers::NONE));
        app.handle_key_review(KeyEvent::new(KeyCode::Char('t'), KeyModifiers::NONE));
        assert!(!app.comment_list.open);
    }

    #[test]
    fn comment_list_shift_jk_scrolls_the_detail_pane() {
        let mut app = review_test_app(ReviewState::Other);
        app.comment_list.open = true;

        app.handle_comment_list_key(KeyEvent::new(KeyCode::Char('J'), KeyModifiers::NONE));
        app.handle_comment_list_key(KeyEvent::new(KeyCode::Char('J'), KeyModifiers::NONE));
        app.handle_comment_list_key(KeyEvent::new(KeyCode::Char('K'), KeyModifiers::NONE));

        assert_eq!(app.comment_list.scroll, 1);
    }

    #[test]
    fn comment_list_ctrl_keys_page_the_selection_when_the_list_is_focused() {
        let mut app = review_test_app(ReviewState::Other);
        app.diff_comments = std::sync::Arc::new(
            (0..60)
                .map(|i| {
                    let path = format!("src/file{i:02}.rs");
                    let thread = comment_thread(&path, Some(1));
                    (path, vec![thread])
                })
                .collect(),
        );
        app.comment_list.open = true;
        let last = app.all_comment_threads().len() - 1;
        app.comment_list.scroll = 3;

        app.handle_comment_list_key(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::CONTROL));
        let half_page = app.comment_list.index;
        assert!(half_page > 0);
        assert_eq!(app.comment_list.scroll, 0);

        app.handle_comment_list_key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
        assert_eq!(app.comment_list.index, 0);

        app.handle_comment_list_key(KeyEvent::new(KeyCode::Char('f'), KeyModifiers::CONTROL));
        assert!(app.comment_list.index >= half_page);

        app.handle_comment_list_key(KeyEvent::new(KeyCode::Char('b'), KeyModifiers::CONTROL));
        assert_eq!(app.comment_list.index, 0);

        for _ in 0..=last {
            app.handle_comment_list_key(KeyEvent::new(KeyCode::Char('f'), KeyModifiers::CONTROL));
        }
        assert_eq!(app.comment_list.index, last);
    }

    #[test]
    fn comment_list_ctrl_keys_scroll_the_detail_by_pages() {
        let mut app = review_test_app(ReviewState::Other);
        app.comment_list.open = true;
        app.comment_list.pane_focus = DiscussionPaneFocus::Detail;

        app.handle_comment_list_key(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::CONTROL));
        let half_page = app.comment_list.scroll;
        assert!(half_page > 0);

        app.handle_comment_list_key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
        assert_eq!(app.comment_list.scroll, 0);

        app.handle_comment_list_key(KeyEvent::new(KeyCode::Char('f'), KeyModifiers::CONTROL));
        assert!(app.comment_list.scroll >= half_page);

        app.handle_comment_list_key(KeyEvent::new(KeyCode::Char('b'), KeyModifiers::CONTROL));
        assert_eq!(app.comment_list.scroll, 0);
    }

    #[test]
    fn comment_list_detail_focus_routes_jk_to_scroll() {
        let mut app = review_test_app(ReviewState::Other);
        app.comment_list.open = true;

        app.handle_comment_list_key(KeyEvent::new(KeyCode::Char('l'), KeyModifiers::NONE));
        app.handle_comment_list_key(KeyEvent::new(KeyCode::Char('j'), KeyModifiers::NONE));

        assert!(app.discussion_detail_focused());
        assert_eq!(app.comment_list.scroll, 1);
        assert_eq!(app.comment_list.index, 0);
    }

    #[test]
    fn comment_list_detail_scroll_clamps_to_cached_max_scroll() {
        let mut app = review_test_app(ReviewState::Other);
        app.comment_list.open = true;
        app.comment_list.pane_focus = DiscussionPaneFocus::Detail;
        app.set_comment_detail_max_scroll(0, 3);
        app.comment_list.scroll = 2;

        app.handle_comment_list_key(KeyEvent::new(KeyCode::Char('j'), KeyModifiers::NONE));
        assert_eq!(app.comment_list.scroll, 3);

        app.handle_comment_list_key(KeyEvent::new(KeyCode::Char('j'), KeyModifiers::NONE));
        assert_eq!(app.comment_list.scroll, 3);

        app.handle_comment_list_key(KeyEvent::new(KeyCode::Char('J'), KeyModifiers::NONE));
        assert_eq!(app.comment_list.scroll, 3);

        app.handle_comment_list_key(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::CONTROL));
        assert_eq!(app.comment_list.scroll, 3);

        app.handle_comment_list_key(KeyEvent::new(KeyCode::Char('f'), KeyModifiers::CONTROL));
        assert_eq!(app.comment_list.scroll, 3);

        // Moving up from the bottom immediately scrolls up by one.
        app.handle_comment_list_key(KeyEvent::new(KeyCode::Char('k'), KeyModifiers::NONE));
        assert_eq!(app.comment_list.scroll, 2);

        // If scroll was already beyond max_scroll (e.g. after resize), moving up clamps first.
        app.comment_list.scroll = 10;
        app.handle_comment_list_key(KeyEvent::new(KeyCode::Char('k'), KeyModifiers::NONE));
        assert_eq!(app.comment_list.scroll, 2);

        app.comment_list.scroll = 10;
        app.handle_comment_list_key(KeyEvent::new(KeyCode::Char('K'), KeyModifiers::NONE));
        assert_eq!(app.comment_list.scroll, 2);
    }

    #[test]
    fn comment_list_shift_j_clamps_to_cached_max_scroll_when_list_focused() {
        let mut app = review_test_app(ReviewState::Other);
        app.comment_list.open = true;
        app.comment_list.pane_focus = DiscussionPaneFocus::List;
        app.set_comment_detail_max_scroll(0, 1);

        app.handle_comment_list_key(KeyEvent::new(KeyCode::Char('J'), KeyModifiers::NONE));
        app.handle_comment_list_key(KeyEvent::new(KeyCode::Char('J'), KeyModifiers::NONE));
        assert_eq!(app.comment_list.scroll, 1);

        app.handle_comment_list_key(KeyEvent::new(KeyCode::Char('K'), KeyModifiers::NONE));
        assert_eq!(app.comment_list.scroll, 0);
    }

    #[test]
    fn comment_list_arrow_keys_scroll_the_thread_list_horizontally() {
        let mut app = review_test_app(ReviewState::Other);
        app.comment_list.open = true;

        app.handle_comment_list_key(KeyEvent::new(KeyCode::Right, KeyModifiers::NONE));
        assert_eq!(app.comment_list.list_h_scroll, 8);

        app.handle_comment_list_key(KeyEvent::new(KeyCode::Left, KeyModifiers::NONE));
        app.handle_comment_list_key(KeyEvent::new(KeyCode::Left, KeyModifiers::NONE));
        assert_eq!(app.comment_list.list_h_scroll, 0);
    }

    #[test]
    fn diff_content_v_does_not_mark_viewed() {
        let mut app = review_test_app(ReviewState::Other);
        load_test_diff(&mut app);
        app.diff_focus = DiffFocus::DiffContent;
        assert!(!app.diff_files[0].viewed);

        app.handle_key_review(KeyEvent::new(KeyCode::Char('v'), KeyModifiers::NONE));

        assert!(!app.diff_files[0].viewed);
    }

    #[test]
    fn file_list_v_does_not_mark_viewed() {
        let mut app = review_test_app(ReviewState::Other);
        load_test_diff(&mut app);
        app.diff_focus = DiffFocus::FileList;
        assert!(!app.diff_files[0].viewed);

        app.handle_key_review(KeyEvent::new(KeyCode::Char('v'), KeyModifiers::NONE));

        assert!(!app.diff_files[0].viewed);
    }

    #[test]
    fn review_diff_r_replies_on_thread_and_c_does_not() {
        let mut app = review_test_app(ReviewState::Other);
        app.diff_focus = DiffFocus::DiffContent;
        app.pr_panel_view = PrPanelView::None;
        app.diff_cursor = 0;
        app.set_cursor_comment_targets(vec![CommentTarget::Reply { comment_id: 5 }]);

        app.handle_key_review(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::NONE));
        assert!(!app.comment_editing);

        app.handle_key_review(KeyEvent::new(KeyCode::Char('r'), KeyModifiers::NONE));
        assert!(app.comment_editing);
        assert_eq!(app.comment_target, CommentTarget::Reply { comment_id: 5 });
    }

    #[test]
    fn comment_list_r_starts_reply() {
        let mut app = review_test_app(ReviewState::Other);
        app.comment_list.open = true;
        app.diff_comments = std::sync::Arc::new(std::collections::HashMap::from([(
            "src/main.rs".into(),
            vec![crate::types::CommentThread {
                node_id: "thread-node".into(),
                path: "src/main.rs".into(),
                line: Some(1),
                original_line: None,
                side: "RIGHT".into(),
                comments: vec![crate::types::ReviewComment {
                    is_minimized: false,
                    id: 21,
                    node_id: "comment-node".into(),
                    html_url: String::new(),
                    review_id: None,
                    author: "alice".into(),
                    body: "nits".into(),
                    created_at: String::new(),
                    updated_at: String::new(),
                    path: "src/main.rs".into(),
                    line: Some(1),
                    original_line: None,
                    side: "RIGHT".into(),
                    reactions: std::collections::HashMap::new(),
                }],
                is_resolved: false,
                is_outdated: false,
            }],
        )]));
        app.rebuild_comment_index();

        app.handle_comment_list_key(KeyEvent::new(KeyCode::Char('r'), KeyModifiers::NONE));

        assert!(app.comment_editing);
        assert!(!app.comment_list.open);
        assert_eq!(app.comment_target, CommentTarget::Reply { comment_id: 21 });
    }

    #[test]
    fn review_file_list_e_still_marks_file_viewed() {
        let mut app = review_test_app(ReviewState::Other);
        load_test_diff(&mut app);
        app.diff_focus = DiffFocus::FileList;
        assert!(!app.diff_files[0].viewed);

        app.handle_key_review(KeyEvent::new(KeyCode::Char('e'), KeyModifiers::NONE));

        assert!(app.diff_files[0].viewed);
    }

    #[test]
    fn comment_list_e_resolves_selected_thread() {
        let mut app = review_test_app(ReviewState::Other);
        app.comment_list.open = true;
        app.diff_comments = std::sync::Arc::new(std::collections::HashMap::from([(
            "src/main.rs".into(),
            vec![crate::types::CommentThread {
                node_id: "thread-node".into(),
                path: "src/main.rs".into(),
                line: Some(1),
                original_line: None,
                side: "RIGHT".into(),
                comments: vec![crate::types::ReviewComment {
                    is_minimized: false,
                    id: 11,
                    node_id: "comment-node".into(),
                    html_url: String::new(),
                    review_id: None,
                    author: "alice".into(),
                    body: "nits".into(),
                    created_at: String::new(),
                    updated_at: String::new(),
                    path: "src/main.rs".into(),
                    line: Some(1),
                    original_line: None,
                    side: "RIGHT".into(),
                    reactions: std::collections::HashMap::new(),
                }],
                is_resolved: false,
                is_outdated: false,
            }],
        )]));
        app.rebuild_comment_index();

        app.handle_comment_list_key(KeyEvent::new(KeyCode::Char('e'), KeyModifiers::NONE));

        assert!(matches!(
            app.pending_action,
            Some(PendingAction::ToggleThreadResolved {
                comment_id: 11,
                resolved: true,
                ..
            })
        ));
    }

    #[test]
    fn comment_list_gg_and_upper_g_jump_to_ends() {
        let mut app = review_test_app(ReviewState::Other);
        app.comment_list.open = true;
        let thread = |path: &str| crate::types::CommentThread {
            node_id: path.into(),
            path: path.into(),
            line: None,
            original_line: None,
            side: "RIGHT".into(),
            comments: Vec::new(),
            is_resolved: false,
            is_outdated: false,
        };
        app.diff_comments = std::sync::Arc::new(std::collections::HashMap::from([(
            "src".into(),
            vec![thread("a.rs"), thread("b.rs"), thread("c.rs")],
        )]));
        app.comment_list.index = 1;
        app.comment_list.scroll = 4;

        app.handle_comment_list_key(KeyEvent::new(KeyCode::Char('g'), KeyModifiers::NONE));
        app.handle_comment_list_key(KeyEvent::new(KeyCode::Char('g'), KeyModifiers::NONE));
        assert_eq!(app.comment_list.index, 0);
        assert_eq!(app.comment_list.scroll, 0);

        app.handle_comment_list_key(KeyEvent::new(KeyCode::Char('G'), KeyModifiers::NONE));
        assert_eq!(app.comment_list.index, 2);
    }

    #[test]
    fn review_screen_gn_jumps_to_next_cluster() {
        let mut app = review_test_app(ReviewState::Mine);
        app.diff_focus = DiffFocus::DiffContent;
        load_test_diff(&mut app);
        app.diff_view_mode = DiffViewMode::SideBySide;
        app.set_cached_sbs_total(20);
        app.diff_cursor = 2;
        app.set_cluster_cursor_rows(vec![1, 5, 9]);

        app.handle_key_review(KeyEvent::new(KeyCode::Char('g'), KeyModifiers::NONE));
        app.handle_key_review(KeyEvent::new(KeyCode::Char('n'), KeyModifiers::NONE));

        assert_eq!(app.diff_cursor, 5);
    }

    #[test]
    fn review_screen_gp_jumps_to_previous_cluster() {
        let mut app = review_test_app(ReviewState::Mine);
        app.diff_focus = DiffFocus::DiffContent;
        load_test_diff(&mut app);
        app.diff_view_mode = DiffViewMode::SideBySide;
        app.set_cached_sbs_total(20);
        app.diff_cursor = 7;
        app.set_cluster_cursor_rows(vec![1, 5, 9]);

        app.handle_key_review(KeyEvent::new(KeyCode::Char('g'), KeyModifiers::NONE));
        app.handle_key_review(KeyEvent::new(KeyCode::Char('p'), KeyModifiers::NONE));

        assert_eq!(app.diff_cursor, 5);
    }

    #[test]
    fn review_screen_upper_c_comments_on_left_side() {
        let mut app = review_test_app(ReviewState::Other);
        app.diff_focus = DiffFocus::DiffContent;
        app.diff_view_mode = DiffViewMode::SideBySide;
        app.set_cursor_left_comment_targets(vec![CommentTarget::Line {
            path: "src/main.rs".into(),
            line: 7,
            side: "LEFT".into(),
            start_line: None,
            start_side: None,
        }]);

        app.handle_key_review(KeyEvent::new(KeyCode::Char('C'), KeyModifiers::SHIFT));

        assert!(app.comment_editing);
        assert_eq!(
            app.comment_target,
            CommentTarget::Line {
                path: "src/main.rs".into(),
                line: 7,
                side: "LEFT".into(),
                start_line: None,
                start_side: None,
            }
        );
    }

    #[test]
    fn review_file_list_upper_c_does_not_start_a_comment() {
        let mut app = review_test_app(ReviewState::Other);
        app.diff_focus = DiffFocus::FileList;
        app.diff_view_mode = DiffViewMode::SideBySide;

        app.handle_key_review(KeyEvent::new(KeyCode::Char('C'), KeyModifiers::SHIFT));

        assert!(!app.comment_editing);
        assert_eq!(app.comment_target, CommentTarget::None);
    }

    #[test]
    fn review_screen_g_brackets_move_between_adjacent_stack_prs() {
        let mut app = review_test_app(ReviewState::Other);
        app.pull_requests[0].stack_number = Some(7);
        app.pull_requests[0].stack_position = Some(2);
        let mut parent = app.pull_requests[0].clone();
        parent.number = 2;
        parent.stack_position = Some(1);
        app.pull_requests.push(parent);
        load_test_diff(&mut app);
        app.diff_comments = std::sync::Arc::new(std::collections::HashMap::from([(
            "src/main.rs".to_string(),
            Vec::new(),
        )]));

        app.handle_key_review(KeyEvent::new(KeyCode::Char('g'), KeyModifiers::NONE));
        app.handle_key_review(KeyEvent::new(KeyCode::Char('['), KeyModifiers::NONE));

        assert!(matches!(app.screen, Screen::Review(1)));
        assert_eq!(app.selected_index, 1);
        assert!(matches!(
            app.pending_action,
            Some(PendingAction::FetchDiff(1))
        ));
        assert!(app.diff_files.is_empty());
        assert!(app.diff_comments.is_empty());
    }

    #[test]
    fn stack_navigation_keeps_a_pending_review_on_the_current_pr() {
        let mut app = review_test_app(ReviewState::Other);
        app.pull_requests[0].stack_number = Some(7);
        app.pull_requests[0].stack_position = Some(1);
        let mut child = app.pull_requests[0].clone();
        child.number = 2;
        child.stack_position = Some(2);
        app.pull_requests.push(child);
        app.review.reviewing = true;

        app.handle_key_review(KeyEvent::new(KeyCode::Char('g'), KeyModifiers::NONE));
        app.handle_key_review(KeyEvent::new(KeyCode::Char(']'), KeyModifiers::NONE));

        assert!(matches!(app.screen, Screen::Review(0)));
        assert!(app.review.reviewing);
        assert!(
            app.flash_message
                .as_ref()
                .is_some_and(|(message, _)| message.contains("pending review"))
        );
    }

    #[test]
    fn review_screen_ctrl_n_opens_the_next_visible_pr() {
        let mut app = review_test_app(ReviewState::Other);
        let mut next = app.pull_requests[0].clone();
        next.number = 2;
        next.title = "PR 2".to_string();
        app.pull_requests.push(next);
        app.diff_focus = DiffFocus::DiffContent;
        load_test_diff(&mut app);

        app.handle_key_review(KeyEvent::new(KeyCode::Char('n'), KeyModifiers::CONTROL));

        assert!(matches!(app.screen, Screen::Review(1)));
        assert_eq!(app.selected_index, 1);
        assert!(matches!(
            app.pending_action,
            Some(PendingAction::FetchDiff(1))
        ));
    }

    #[test]
    fn review_screen_ctrl_p_stops_at_the_first_visible_pr() {
        let mut app = review_test_app(ReviewState::Other);
        let mut next = app.pull_requests[0].clone();
        next.number = 2;
        app.pull_requests.push(next);

        app.handle_key_review(KeyEvent::new(KeyCode::Char('p'), KeyModifiers::CONTROL));

        assert!(matches!(app.screen, Screen::Review(0)));
        assert!(
            app.flash_message
                .as_ref()
                .is_some_and(|(message, _)| message.contains("No previous PR"))
        );
    }

    #[test]
    fn list_navigation_keeps_a_pending_review_on_the_current_pr() {
        let mut app = review_test_app(ReviewState::Other);
        let mut next = app.pull_requests[0].clone();
        next.number = 2;
        app.pull_requests.push(next);
        app.review.reviewing = true;

        app.handle_key_review(KeyEvent::new(KeyCode::Char('n'), KeyModifiers::CONTROL));

        assert!(matches!(app.screen, Screen::Review(0)));
        assert!(app.review.reviewing);
    }

    fn comment_thread(path: &str, line: Option<u64>) -> crate::types::CommentThread {
        crate::types::CommentThread {
            node_id: path.into(),
            path: path.into(),
            line,
            original_line: None,
            side: "RIGHT".into(),
            comments: vec![crate::types::ReviewComment {
                is_minimized: false,
                id: 11,
                node_id: "comment".into(),
                html_url: String::new(),
                review_id: None,
                author: "alice".into(),
                body: "nits".into(),
                created_at: "2026-07-12T00:00:00Z".into(),
                updated_at: String::new(),
                path: path.into(),
                line,
                original_line: None,
                side: "RIGHT".into(),
                reactions: std::collections::HashMap::new(),
            }],
            is_resolved: false,
            is_outdated: false,
        }
    }

    fn open_comment_list(app: &mut App, path: &str, line: Option<u64>) {
        app.diff_comments = std::sync::Arc::new(std::collections::HashMap::from([(
            path.into(),
            vec![comment_thread(path, line)],
        )]));
        app.comment_list.open = true;
        app.comment_list.index = 0;
    }

    #[test]
    fn comment_list_enter_lands_on_the_thread_line_in_the_commit_slice() {
        let mut app = review_test_app(ReviewState::Other);
        let target = DiffFile::from_patch(
            "src/lib.rs",
            "@@ -1,3 +1,4 @@\n alpha\n-beta\n+beta\n+gamma\n",
            "modified",
        );
        app.diff_files = vec![
            DiffFile::from_status("src/other.rs", "modified"),
            target.clone(),
        ];
        app.commit_diff_files = Some(vec![target.clone()]);
        app.diff_file_index = 0;
        app.diff_focus = DiffFocus::DiffContent;
        app.pr_panel_view = PrPanelView::None;
        open_comment_list(&mut app, "src/lib.rs", Some(3));

        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 40)).unwrap();
        terminal.draw(|frame| app.draw(frame)).unwrap();

        let diff_idx = walk_diff(&target.hunks)
            .find(|item| {
                matches!(
                    item.kind,
                    DiffWalkKind::Line(DiffLine::Added(_) | DiffLine::Context(_))
                ) && item.new_line == 3
            })
            .map(|item| item.diff_idx)
            .expect("gamma is a RIGHT-side line");
        let expected = app
            .diff_cursor_for_diff_idx(diff_idx)
            .expect("rendered row for the thread line");
        assert_ne!(expected, 0, "fixture line must not be the first row");
        assert_eq!(app.diff_cursor, 0);

        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));

        assert!(!app.comment_list.open);
        assert_eq!(
            app.diff_file_index, 0,
            "commit slice index, not the full PR list"
        );
        assert_eq!(app.diff_cursor, expected);
        assert_eq!(app.diff_focus, DiffFocus::DiffContent);
    }

    #[test]
    fn comment_list_enter_does_not_select_a_file_outside_the_commit_slice() {
        let mut app = review_test_app(ReviewState::Other);
        let inside = DiffFile::from_status("src/inside.rs", "modified");
        app.diff_files = vec![
            inside.clone(),
            DiffFile::from_status("src/outside.rs", "modified"),
        ];
        app.commit_diff_files = Some(vec![inside]);
        app.diff_file_index = 0;
        app.diff_cursor = 4;
        app.diff_scroll = 2;
        open_comment_list(&mut app, "src/outside.rs", Some(8));

        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));

        assert!(!app.comment_list.open);
        assert_eq!(app.diff_file_index, 0);
        assert_eq!(app.diff_cursor, 4);
        assert_eq!(app.diff_scroll, 2);
    }

    #[test]
    fn comment_list_enter_opens_a_file_level_thread_at_the_top() {
        let mut app = review_test_app(ReviewState::Other);
        app.diff_files = vec![
            DiffFile::from_status("src/a.rs", "modified"),
            DiffFile::from_patch("src/b.rs", "@@ -1 +1 @@\n-old\n+new\n", "modified"),
        ];
        app.diff_file_index = 0;
        app.diff_cursor = 5;
        app.diff_scroll = 3;
        open_comment_list(&mut app, "src/b.rs", None);

        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));

        assert!(!app.comment_list.open);
        assert_eq!(app.diff_file_index, 1);
        assert_eq!(app.diff_cursor, 0);
        assert_eq!(app.diff_scroll, 0);
        assert_eq!(app.diff_focus, DiffFocus::DiffContent);
    }

    fn diff_with_two_needles() -> DiffFile {
        let mut patch = String::from("@@ -1,20 +1,20 @@\n");
        for i in 0..20 {
            if i == 5 || i == 15 {
                patch.push_str(&format!(" needle {i}\n"));
            } else {
                patch.push_str(&format!(" plain {i}\n"));
            }
        }
        DiffFile::from_patch("src/main.rs", &patch, "modified")
    }

    fn arm_diff_search_between_matches(app: &mut App) -> (usize, usize) {
        app.diff_focus = DiffFocus::DiffContent;
        app.diff_files = vec![diff_with_two_needles()];
        app.diff_file_index = 0;
        textarea_set(&mut app.diff_search.text, "needle");
        app.diff_search.match_idx = None;
        let matches = app.diff_match_lines();
        assert_eq!(matches.len(), 2, "{matches:?}");
        let (above, below) = (matches[0], matches[1]);
        app.diff_cursor = above + 1;
        app.diff_scroll = above.saturating_sub(4);
        assert!(app.diff_scroll <= above);
        assert!(app.diff_cursor > above && app.diff_cursor < below);
        (above, below)
    }

    #[test]
    fn diff_search_n_moves_to_the_match_at_or_below_the_cursor() {
        let mut app = review_test_app(ReviewState::Other);
        let (above, below) = arm_diff_search_between_matches(&mut app);

        app.handle_key(KeyEvent::new(KeyCode::Char('n'), KeyModifiers::NONE));

        assert_eq!(
            app.diff_cursor, below,
            "n landed on {above}, which is above the cursor"
        );
    }

    fn diff_file_with_needle(path: &str, at: usize) -> DiffFile {
        let mut patch = String::from("@@ -1,8 +1,8 @@\n");
        for i in 0..8 {
            if i == at {
                patch.push_str(" needle here\n");
            } else {
                patch.push_str(&format!(" plain {i}\n"));
            }
        }
        DiffFile::from_patch(path, &patch, "modified")
    }

    #[test]
    fn diff_search_n_moves_to_a_match_in_a_later_file() {
        let mut app = review_test_app(ReviewState::Other);
        app.diff_focus = DiffFocus::DiffContent;
        app.diff_files = vec![
            diff_file_with_needle("src/a.rs", 1),
            diff_file_with_needle("src/b.rs", 4),
        ];
        app.diff_file_index = 0;
        textarea_set(&mut app.diff_search.text, "needle");
        app.diff_search.match_idx = None;
        app.diff_cursor = 0;

        app.handle_key(KeyEvent::new(KeyCode::Char('n'), KeyModifiers::NONE));
        app.handle_key(KeyEvent::new(KeyCode::Char('n'), KeyModifiers::NONE));

        assert_eq!(app.diff_file_index, 1);
        let file = &app.diff_files()[app.diff_file_index];
        assert_eq!(file.path, "src/b.rs");
    }

    #[test]
    fn diff_search_n_wraps_to_the_first_file() {
        let mut app = review_test_app(ReviewState::Other);
        app.diff_focus = DiffFocus::DiffContent;
        app.diff_files = vec![
            diff_file_with_needle("src/a.rs", 1),
            diff_file_with_needle("src/b.rs", 4),
        ];
        app.diff_file_index = 1;
        textarea_set(&mut app.diff_search.text, "needle");
        let matches = app.diff_match_lines();
        app.diff_search.match_idx = Some(matches.len() - 1);
        app.diff_cursor = matches[matches.len() - 1];

        app.handle_key(KeyEvent::new(KeyCode::Char('n'), KeyModifiers::NONE));

        assert_eq!(app.diff_file_index, 0);
        assert_eq!(app.diff_files()[0].path, "src/a.rs");
    }

    #[test]
    fn diff_search_upper_n_moves_to_a_match_in_an_earlier_file() {
        let mut app = review_test_app(ReviewState::Other);
        app.diff_focus = DiffFocus::DiffContent;
        app.diff_files = vec![
            diff_file_with_needle("src/a.rs", 1),
            diff_file_with_needle("src/b.rs", 4),
        ];
        app.diff_file_index = 1;
        textarea_set(&mut app.diff_search.text, "needle");
        app.diff_search.match_idx = Some(0);
        let matches = app.diff_match_lines();
        app.diff_cursor = matches[0];

        app.handle_key(KeyEvent::new(KeyCode::Char('N'), KeyModifiers::NONE));

        assert_eq!(app.diff_file_index, 0);
    }

    #[test]
    fn diff_search_upper_n_moves_to_the_match_at_or_above_the_cursor() {
        let mut app = review_test_app(ReviewState::Other);
        let (above, below) = arm_diff_search_between_matches(&mut app);

        app.handle_key(KeyEvent::new(KeyCode::Char('N'), KeyModifiers::NONE));

        assert_eq!(
            app.diff_cursor, above,
            "N landed on {below}, which is below the cursor"
        );
    }

    fn type_diff_search(app: &mut App, query: &str) {
        let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(100, 20))
            .expect("test terminal");
        terminal.draw(|frame| app.draw(frame)).unwrap();
        let keys = std::iter::once(KeyCode::Char('/'))
            .chain(query.chars().map(KeyCode::Char))
            .chain(std::iter::once(KeyCode::Enter));
        for code in keys {
            app.handle_key(KeyEvent::new(code, KeyModifiers::NONE));
            terminal.draw(|frame| app.draw(frame)).unwrap();
        }
    }

    fn conversation_row_at_cursor(app: &App) -> String {
        app.conversation_row_texts
            .borrow()
            .get(app.diff_cursor)
            .cloned()
            .unwrap_or_default()
    }

    fn body_with_needle_at(row: usize) -> String {
        (0..30)
            .map(|i| {
                if i == row {
                    "needle in prose".to_string()
                } else {
                    format!("plain {i}")
                }
            })
            .collect::<Vec<_>>()
            .join("\n\n")
    }

    #[test]
    fn diff_search_in_conversation_lands_on_the_matching_description_row() {
        let mut app = review_test_app(ReviewState::Other);
        app.loading = false;
        app.diff_loading = false;
        app.pull_requests[0].body = body_with_needle_at(12);
        app.diff_files = vec![diff_with_two_needles()];
        app.diff_file_index = 0;
        app.pr_panel_view = PrPanelView::Conversation;
        app.diff_focus = DiffFocus::DiffContent;

        type_diff_search(&mut app, "needle");
        let row = conversation_row_at_cursor(&app);

        assert!(row.contains("needle in prose"), "cursor row: {row:?}");
    }

    #[test]
    fn diff_search_in_conversation_finds_a_section_below_the_lazily_rendered_viewport() {
        let mut app = review_test_app(ReviewState::Other);
        app.loading = false;
        app.diff_loading = false;
        let mut body = (0..80)
            .map(|i| format!("plain {i}"))
            .collect::<Vec<_>>()
            .join("\n\n");
        body.push_str(
            "\n\n<details><summary>more</summary>\n\nhidden\n\n</details>\n\nneedle in prose",
        );
        app.pull_requests[0].body = body;
        app.diff_files = vec![diff_with_two_needles()];
        app.diff_file_index = 0;
        app.pr_panel_view = PrPanelView::Conversation;
        app.diff_focus = DiffFocus::DiffContent;

        type_diff_search(&mut app, "needle");
        let row = conversation_row_at_cursor(&app);

        assert!(row.contains("needle in prose"), "cursor row: {row:?}");
    }

    #[test]
    fn diff_search_in_markdown_preview_lands_on_the_matching_preview_row() {
        let mut app = review_test_app(ReviewState::Other);
        app.loading = false;
        app.diff_loading = false;
        let mut readme = diff_with_two_needles();
        readme.path = "README.md".into();
        app.diff_files = vec![readme];
        app.diff_file_index = 0;
        app.markdown_preview_open = true;
        app.markdown_preview_path = "README.md".into();
        app.markdown_preview_content = body_with_needle_at(12);
        app.pr_panel_view = PrPanelView::None;
        app.diff_focus = DiffFocus::DiffContent;

        type_diff_search(&mut app, "needle");
        let row = app
            .markdown_preview_row_texts()
            .get(app.diff_cursor)
            .cloned()
            .unwrap_or_default();

        assert!(row.contains("needle in prose"), "cursor row: {row:?}");
    }

    #[test]
    fn diff_search_completion_in_conversation_offers_words_from_the_conversation() {
        let mut app = review_test_app(ReviewState::Other);
        app.loading = false;
        app.diff_loading = false;
        app.pull_requests[0].body = "nectarine in prose".into();
        app.diff_files = vec![diff_with_two_needles()];
        app.diff_file_index = 0;
        app.pr_panel_view = PrPanelView::Conversation;
        app.diff_focus = DiffFocus::DiffContent;
        let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(100, 20))
            .expect("test terminal");
        terminal.draw(|frame| app.draw(frame)).unwrap();

        assert_eq!(app.diff_search_completions("nec"), ["nectarine"]);
        assert!(app.diff_search_completions("nee").is_empty());
    }

    #[test]
    fn diff_search_lands_on_the_rendered_row_of_a_match_below_a_fold() {
        for mode in [DiffViewMode::Unified, DiffViewMode::SideBySide] {
            assert_diff_search_lands_below_a_fold(mode);
        }
    }

    fn assert_diff_search_lands_below_a_fold(mode: DiffViewMode) {
        let mut app = review_test_app(ReviewState::Other);
        app.diff_view_mode = mode;
        app.loading = false;
        app.diff_loading = false;
        let mut patch = String::from("@@ -1,40 +1,41 @@\n");
        for i in 0..40 {
            patch.push_str(&format!(" plain {i}\n"));
            if i == 34 {
                patch.push_str("+needle added\n");
            }
        }
        app.diff_files = vec![DiffFile::from_patch("src/main.rs", &patch, "modified")];
        app.diff_file_index = 0;
        app.pr_panel_view = PrPanelView::None;
        app.diff_focus = DiffFocus::DiffContent;
        let needle_idx = 36;

        type_diff_search(&mut app, "needle");

        let needle_row = app
            .diff_cursor_for_diff_idx(needle_idx)
            .expect("needle row is rendered");
        assert_ne!(
            needle_row, needle_idx,
            "{mode:?}: the fold above must shift rows"
        );
        assert_eq!(app.diff_cursor, needle_row, "{mode:?}");
    }
}
