use super::*;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

impl App {
    pub(super) fn handle_file_list_review_key(&mut self, key: KeyEvent) {
        if key.code != KeyCode::Char('g')
            && let Some(movement) = self.list_move_with_page(key, Self::file_list_page_step)
        {
            self.move_file_list(movement);
            return;
        }
        match key.code {
            KeyCode::Char('K') => {
                let half = self.diff_viewport_height() / 2;
                self.diff_scroll = self.diff_scroll.saturating_sub(half);
                self.diff_cursor = self.diff_cursor.saturating_sub(half);
                self.clamp_diff_scroll();
            }
            KeyCode::Char('J') => {
                let half = self.diff_viewport_height() / 2;
                self.diff_scroll += half;
                self.diff_cursor += half;
                self.clamp_diff_scroll();
            }
            KeyCode::Char('g') => {
                self.start_prefix(PendingPrefix::Jump);
            }
            KeyCode::Enter | KeyCode::Right | KeyCode::Char('l') => {
                if let Some(dir) = self.focused_dir.take() {
                    self.collapsed_dirs.remove(&dir);
                    self.versions.bump_collapsed();
                    if let Some(first) = self
                        .diff_files()
                        .iter()
                        .position(|file| file.path.rsplit_once('/').map(|(d, _)| d) == Some(&dir))
                    {
                        self.diff_file_index = first;
                        self.reset_diff_scroll();
                    }
                } else {
                    self.request_bg_annotation(self.diff_file_index);
                    self.diff_focus = DiffFocus::DiffContent;
                }
            }
            KeyCode::Char('u') if key.modifiers.is_empty() => {
                self.jump_to_next_unviewed_file();
            }
            KeyCode::Char('y') => {
                self.start_prefix(PendingPrefix::Yank);
            }
            KeyCode::Char('f') => {
                self.start_prefix(PendingPrefix::Filter);
            }
            KeyCode::Char('h') | KeyCode::Left => {
                if self.review.reviewing {
                    self.leave_review_confirm = Some(LeaveReview::Screen);
                } else if self.local_mode || self.startup_pr_mode {
                } else {
                    self.leave_review_screen();
                }
            }
            _ => {}
        }
    }

    pub(super) fn handle_diff_content_review_key(&mut self, key: KeyEvent) {
        self.clear_fold_preview();
        match key.code {
            KeyCode::Up | KeyCode::Char('k') => {
                if self.diff_cursor > 0 {
                    self.diff_cursor -= 1;
                }
            }
            KeyCode::Down | KeyCode::Char('j') => {
                self.diff_cursor += 1;
            }
            KeyCode::Char('d') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                self.diff_cursor += self.diff_viewport_height() / 2;
            }
            KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                let half = self.diff_viewport_height() / 2;
                self.diff_cursor = self.diff_cursor.saturating_sub(half);
            }
            KeyCode::Char('f') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                self.diff_cursor += self.diff_viewport_height();
            }
            KeyCode::Char('b') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                let page = self.diff_viewport_height();
                self.diff_cursor = self.diff_cursor.saturating_sub(page);
            }
            KeyCode::PageDown => {
                self.diff_cursor += self.diff_viewport_height();
            }
            KeyCode::PageUp => {
                let page = self.diff_viewport_height();
                self.diff_cursor = self.diff_cursor.saturating_sub(page);
            }
            KeyCode::Home => self.reset_diff_scroll(),
            KeyCode::End => self.diff_cursor = usize::MAX,
            KeyCode::Char('g') => {
                self.start_prefix(PendingPrefix::Jump);
            }
            KeyCode::Char('G') => {
                if let Some(count) = self.take_diff_count_prefix() {
                    self.diff_cursor = count.saturating_sub(1);
                } else {
                    self.diff_cursor = usize::MAX;
                }
            }
            KeyCode::Char('o') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                self.jump_back();
            }
            KeyCode::Char('i') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                self.jump_forward();
            }
            KeyCode::Char('h') => {
                if !self.review_sidebar_open {
                    self.review_sidebar_open = true;
                }
                self.diff_focus = DiffFocus::FileList;
            }
            KeyCode::Left => {
                self.diff_h_scroll = self.diff_h_scroll.saturating_sub(8);
            }
            KeyCode::Right => {
                self.diff_h_scroll += 8;
            }
            KeyCode::Tab => {
                let visible = self.visible_files();
                if !visible.is_empty() {
                    self.push_jump_mark();
                    self.pr_panel_view = PrPanelView::None;
                    self.focused_dir = None;
                    if let Some(pos) = visible.iter().position(|&i| i == self.diff_file_index) {
                        self.diff_file_index = visible[(pos + 1) % visible.len()];
                    } else {
                        self.diff_file_index = visible[0];
                    }
                    self.reset_diff_scroll();
                }
            }
            KeyCode::BackTab => {
                let visible = self.visible_files();
                if !visible.is_empty() {
                    self.push_jump_mark();
                    self.pr_panel_view = PrPanelView::None;
                    self.focused_dir = None;
                    if let Some(pos) = visible.iter().position(|&i| i == self.diff_file_index) {
                        self.diff_file_index = if pos == 0 {
                            visible[visible.len() - 1]
                        } else {
                            visible[pos - 1]
                        };
                    } else {
                        self.diff_file_index = visible[visible.len() - 1];
                    }
                    self.reset_diff_scroll();
                }
            }
            KeyCode::Char(']') => {
                let positions = self.comment_positions();
                if let Some(&pos) = positions.iter().find(|&&p| p > self.diff_cursor) {
                    self.push_jump_mark();
                    self.diff_cursor = pos;
                } else if let Some(&pos) = positions.first() {
                    self.push_jump_mark();
                    self.diff_cursor = pos;
                }
            }
            KeyCode::Char('[') => {
                let positions = self.comment_positions();
                if let Some(&pos) = positions.iter().rev().find(|&&p| p < self.diff_cursor) {
                    self.push_jump_mark();
                    self.diff_cursor = pos;
                } else if let Some(&pos) = positions.last() {
                    self.push_jump_mark();
                    self.diff_cursor = pos;
                }
            }
            KeyCode::Char('}') => {
                let positions = self.hunk_header_positions();
                if let Some(&pos) = positions.iter().find(|&&p| p > self.diff_cursor) {
                    self.push_jump_mark();
                    self.diff_cursor = pos;
                } else if let Some(&pos) = positions.first() {
                    self.push_jump_mark();
                    self.diff_cursor = pos;
                }
            }
            KeyCode::Char('{') => {
                let positions = self.hunk_header_positions();
                if let Some(&pos) = positions.iter().rev().find(|&&p| p < self.diff_cursor) {
                    self.push_jump_mark();
                    self.diff_cursor = pos;
                } else if let Some(&pos) = positions.last() {
                    self.push_jump_mark();
                    self.diff_cursor = pos;
                }
            }
            KeyCode::Char(')') => {
                let positions = self.important_change_positions();
                if let Some(&pos) = positions.iter().find(|&&p| p > self.diff_cursor) {
                    self.push_jump_mark();
                    self.diff_cursor = pos;
                } else if let Some(&pos) = positions.first() {
                    self.push_jump_mark();
                    self.diff_cursor = pos;
                }
            }
            KeyCode::Char('(') => {
                let positions = self.important_change_positions();
                if let Some(&pos) = positions.iter().rev().find(|&&p| p < self.diff_cursor) {
                    self.push_jump_mark();
                    self.diff_cursor = pos;
                } else if let Some(&pos) = positions.last() {
                    self.push_jump_mark();
                    self.diff_cursor = pos;
                }
            }
            KeyCode::Backspace | KeyCode::Delete => {
                if self.review.reviewing
                    && let Some(index) = self.resolve_pending_comment_index()
                {
                    self.review.remove_comment(index);
                    self.versions.bump_comments();
                }
            }
            KeyCode::Char('y') => {
                self.start_prefix(PendingPrefix::Yank);
            }
            KeyCode::Char('l') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                if self
                    .diff_files()
                    .get(self.diff_file_index)
                    .is_some_and(|file| file.truncated)
                    && !self.raw_diff_loading
                {
                    self.raw_diff_loading = true;
                    self.flash_message = None;
                    self.pending_action = Some(PendingAction::FetchRawDiff);
                }
            }
            KeyCode::Char('e') => {
                if !self.local_mode
                    && let Some(CommentTarget::Reply { comment_id }) = self.resolve_comment_target()
                {
                    self.resolve_thread_by_comment_id(comment_id);
                } else {
                    self.toggle_file_viewed_and_advance();
                }
            }
            KeyCode::Char('m') => {
                // Moved jump only — minimize is `M` (single meaning per key).
                let _ = self.jump_to_moved_target_at_cursor();
            }
            KeyCode::Char('M') => {
                if let Some(CommentTarget::Reply { comment_id }) = self.resolve_comment_target() {
                    self.minimize_first_comment_in_thread(comment_id);
                }
            }
            _ => {}
        }

        self.clamp_diff_scroll();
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

    #[test]
    fn file_list_h_does_not_exit_in_local_mode() {
        let mut app = review_test_app();
        app.local_mode = true;

        app.handle_file_list_review_key(KeyEvent::new(KeyCode::Char('h'), KeyModifiers::NONE));

        assert!(app.running);
        assert!(matches!(app.screen, Screen::Review(0)));
    }

    #[test]
    fn file_list_ff_toggles_file_list_view_mode_and_vv_does_not() {
        let mut app = review_test_app();
        app.diff_focus = DiffFocus::FileList;

        assert_eq!(app.file_list_view_mode, FileListViewMode::Categories);

        app.handle_key_review(KeyEvent::new(KeyCode::Char('v'), KeyModifiers::NONE));
        assert_eq!(app.pending_prefix(), Some(PendingPrefix::View));
        app.handle_key_review(KeyEvent::new(KeyCode::Char('v'), KeyModifiers::NONE));
        assert_eq!(app.file_list_view_mode, FileListViewMode::Categories);

        app.clear_pending_prefix();
        app.handle_key_review(KeyEvent::new(KeyCode::Char('f'), KeyModifiers::NONE));
        assert_eq!(app.file_list_view_mode, FileListViewMode::Categories);
        assert_eq!(app.pending_prefix(), Some(PendingPrefix::Filter));

        app.handle_key_review(KeyEvent::new(KeyCode::Char('f'), KeyModifiers::NONE));
        assert_eq!(app.file_list_view_mode, FileListViewMode::Flat);
        assert_eq!(app.pending_prefix(), None);

        app.handle_key_review(KeyEvent::new(KeyCode::Char('f'), KeyModifiers::NONE));
        app.handle_key_review(KeyEvent::new(KeyCode::Char('f'), KeyModifiers::NONE));
        assert_eq!(app.file_list_view_mode, FileListViewMode::Categories);
    }

    #[test]
    fn file_list_ctrl_du_moves_selection_by_half_page() {
        let mut app = review_test_app();
        app.diff_focus = DiffFocus::FileList;
        app.file_sort_key = FileSortKey::Path;
        app.diff_files = (0..40)
            .map(|i| {
                DiffFile::from_patch(
                    &format!("src/file_{i:02}.rs"),
                    "@@ -1 +1 @@\n-old\n+new",
                    "modified",
                )
            })
            .collect();
        app.diff_file_index = 0;
        app.pr_panel_view = PrPanelView::None;
        app.versions.bump_files();

        let nav_before = app.file_list_nav_items();
        let before_pos = nav_before
            .iter()
            .position(|item| item == &app.current_nav_item())
            .expect("current file is in nav");
        let half = (app.file_list_page_step() / 2).max(1);
        assert!(half > 0);

        app.handle_file_list_review_key(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::CONTROL));

        let nav_after = app.file_list_nav_items();
        let after_pos = nav_after
            .iter()
            .position(|item| item == &app.current_nav_item())
            .expect("selection stays in nav");
        assert_eq!(after_pos, before_pos + half);

        app.handle_file_list_review_key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
        assert_eq!(app.current_nav_item(), nav_before[before_pos]);
    }

    #[test]
    fn file_list_ctrl_u_does_not_jump_to_unviewed() {
        let mut app = review_test_app();
        app.diff_focus = DiffFocus::FileList;
        app.file_sort_key = FileSortKey::Path;
        app.hide_viewed = false;
        app.diff_files = vec![
            DiffFile::from_patch("a.rs", "@@ -1 +1 @@\n-old\n+new", "modified"),
            DiffFile::from_patch("b.rs", "@@ -1 +1 @@\n-old\n+new", "modified"),
        ];
        app.diff_files[0].viewed = true;
        app.diff_file_index = 0;
        app.pr_panel_view = PrPanelView::None;
        app.versions.bump_files();

        let before = app.current_nav_item();
        app.handle_file_list_review_key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));

        // Plain `u` would jump to unviewed b.rs; ctrl-u must page up instead.
        assert_ne!(app.diff_file_index, 1);
        assert!(
            app.current_nav_item() == before
                || app.current_nav_item() == FileListNavItem::Conversation
        );
    }

    #[test]
    fn file_list_h_does_not_exit_in_startup_pr_mode() {
        let mut app = review_test_app();
        app.startup_pr_mode = true;

        app.handle_file_list_review_key(KeyEvent::new(KeyCode::Char('h'), KeyModifiers::NONE));

        assert!(app.running);
        assert!(matches!(app.screen, Screen::Review(0)));
    }

    #[test]
    fn diff_m_only_attempts_moved_jump() {
        let mut app = review_test_app();
        app.diff_focus = DiffFocus::DiffContent;
        // No moved target and no reply thread — `m` must be a no-op (not minimize).
        app.handle_diff_content_review_key(KeyEvent::new(KeyCode::Char('m'), KeyModifiers::NONE));
        assert!(app.pending_action.is_none());
    }

    #[test]
    fn diff_e_resolves_thread_under_cursor() {
        let mut app = review_test_app();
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

        app.handle_diff_content_review_key(KeyEvent::new(KeyCode::Char('e'), KeyModifiers::NONE));

        assert!(matches!(
            app.pending_action,
            Some(PendingAction::ToggleThreadResolved {
                comment_id: 7,
                resolved: true,
                ..
            })
        ));
    }

    #[test]
    fn diff_e_marks_viewed_when_not_on_a_thread() {
        let mut app = review_test_app();
        app.diff_focus = DiffFocus::DiffContent;
        app.diff_files = vec![DiffFile::from_patch(
            "src/main.rs",
            "@@ -1 +1 @@\n-old\n+new",
            "modified",
        )];
        app.diff_file_index = 0;
        app.versions.bump_files();
        assert!(!app.diff_files[0].viewed);

        app.handle_diff_content_review_key(KeyEvent::new(KeyCode::Char('e'), KeyModifiers::NONE));

        assert!(app.diff_files[0].viewed);
        assert!(app.pending_action.is_none());
    }

    #[test]
    fn diff_v_no_longer_resolves_thread() {
        let mut app = review_test_app();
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

        app.handle_diff_content_review_key(KeyEvent::new(KeyCode::Char('v'), KeyModifiers::NONE));

        assert!(app.pending_action.is_none());
    }
}
