use super::*;
use crossterm::event::{KeyCode, KeyEvent};

impl App {
    fn navigate_stack_pr(&mut self, position_delta: i64) {
        if self.local_mode || self.startup_pr_mode {
            self.set_flash_message("Stack navigation is unavailable in this mode".to_string());
            return;
        }
        if self.review.reviewing {
            self.set_flash_message(
                "Submit or discard the pending review before switching PRs".to_string(),
            );
            return;
        }
        let Screen::Review(current) = self.screen else {
            return;
        };
        let Some(target) =
            crate::types::adjacent_stack_index(current, position_delta, &self.pull_requests)
        else {
            let direction = if position_delta < 0 {
                "previous"
            } else {
                "next"
            };
            self.set_flash_message(format!("No {direction} PR in this stack"));
            return;
        };

        self.leave_review_screen();
        self.open_review_pr(target);
    }

    pub(super) fn navigate_list_pr(&mut self, delta: isize) {
        if self.local_mode || self.startup_pr_mode {
            self.set_flash_message("PR navigation is unavailable in this mode".to_string());
            return;
        }
        if self.review.reviewing {
            self.set_flash_message(
                "Submit or discard the pending review before switching PRs".to_string(),
            );
            return;
        }
        let Screen::Review(current) = self.screen else {
            return;
        };
        let visible = self.visible_prs();
        let Some(position) = visible.iter().position(|&index| index == current) else {
            self.set_flash_message("This PR is not in the current list".to_string());
            return;
        };
        let target_position = position as isize + delta;
        if target_position < 0 || target_position as usize >= visible.len() {
            let direction = if delta < 0 { "previous" } else { "next" };
            self.set_flash_message(format!("No {direction} PR"));
            return;
        }
        let target = visible[target_position as usize];
        self.leave_review_screen();
        self.open_review_pr(target);
    }

    fn step_commit_range(&mut self, delta: isize) {
        if self.pr_commits.is_empty() {
            self.set_flash_message("No commits available".to_string());
            return;
        }
        let next_idx = match self.commit_range {
            CommitRange::Single(idx) => {
                let candidate = idx as isize + delta;
                if candidate < 0 {
                    self.set_flash_message("Already at first commit".to_string());
                    return;
                }
                if candidate as usize >= self.pr_commits.len() {
                    self.set_flash_message("Already at last commit".to_string());
                    return;
                }
                candidate as usize
            }
            _ => {
                if delta < 0 {
                    self.pr_commits.len() - 1
                } else {
                    0
                }
            }
        };
        self.commit_range = CommitRange::Single(next_idx);
        self.pending_action = Some(PendingAction::FetchCommitDiff);
    }

    fn toggle_current_directory_fold(&mut self) {
        let dir = if let Some(dir) = self.focused_dir.clone() {
            dir
        } else if self.pr_panel_view == PrPanelView::None
            && self.diff_file_index < self.diff_files().len()
        {
            self.diff_files()[self.diff_file_index]
                .path
                .rsplit_once('/')
                .map(|(d, _)| d.to_string())
                .unwrap_or_default()
        } else {
            String::new()
        };
        if dir.is_empty() {
            return;
        }

        if self.collapsed_dirs.remove(&dir) {
            self.focused_dir = None;
            if let Some(first) = self
                .diff_files()
                .iter()
                .position(|file| file.path.rsplit_once('/').map(|(d, _)| d) == Some(&dir))
            {
                self.diff_file_index = first;
                self.reset_diff_scroll();
            }
        } else {
            self.collapsed_dirs.insert(dir.clone());
            self.focused_dir = Some(dir);
            self.pr_panel_view = PrPanelView::None;
        }
        self.versions.bump_collapsed();
    }

    fn fold_all_directories(&mut self, collapse: bool) {
        if collapse {
            let dirs: Vec<String> = self
                .diff_files()
                .iter()
                .filter_map(|file| file.path.rsplit_once('/').map(|(d, _)| d.to_string()))
                .filter(|dir| !dir.is_empty())
                .collect();
            for dir in dirs {
                self.collapsed_dirs.insert(dir);
            }
            if self.focused_dir.is_none()
                && self.pr_panel_view == PrPanelView::None
                && let Some(dir) = self
                    .diff_files()
                    .get(self.diff_file_index)
                    .and_then(|file| file.path.rsplit_once('/').map(|(d, _)| d.to_string()))
                    .filter(|dir| !dir.is_empty())
            {
                self.focused_dir = Some(dir);
            }
        } else {
            self.collapsed_dirs.clear();
            self.focused_dir = None;
        }
        self.versions.bump_collapsed();
    }

    pub(super) fn handle_review_pending_f_key(&mut self, key: KeyEvent) -> bool {
        if self.pending_prefix != Some(PendingPrefix::Filter) {
            return false;
        }

        self.clear_pending_prefix();
        self.flash_message = None;
        match key.code {
            KeyCode::Char('f') => {
                crate::telemetry::record_action("toggle_file_list_view_mode");
                self.toggle_file_list_view_mode();
            }
            KeyCode::Char('v') => {
                crate::telemetry::record_action("toggle_hide_viewed");
                self.hide_viewed = !self.hide_viewed;
                let visible = self.visible_files();
                if !visible.is_empty() && !visible.contains(&self.diff_file_index) {
                    self.diff_file_index = visible[0];
                    self.reset_diff_scroll();
                }
            }
            KeyCode::Char('g') => {
                crate::telemetry::record_action("toggle_hide_generated");
                self.hide_generated = !self.hide_generated;
                let visible = self.visible_files();
                if !visible.is_empty() && !visible.contains(&self.diff_file_index) {
                    self.diff_file_index = visible[0];
                    self.reset_diff_scroll();
                }
            }
            KeyCode::Char('t') => {
                crate::telemetry::record_action("open_file_type_filter");
                self.diff_filter_popup = true;
                self.diff_filter_popup_index = 0;
            }
            KeyCode::Char('l') => {
                crate::telemetry::record_action("open_language_filter");
                self.language_filter_popup_options =
                    Self::language_filter_options(self.diff_files());
                self.language_filter_popup = true;
                self.language_filter_popup_index = 0;
            }
            KeyCode::Char('s') => {
                crate::telemetry::record_action("change_file_sort");
                let previous_items = self.file_list_nav_items();
                self.file_sort_key = self.file_sort_key.next();
                self.preserve_file_list_position_after_reorder(&previous_items);
            }
            KeyCode::Char('S') => {
                crate::telemetry::record_action("change_file_sort_direction");
                let previous_items = self.file_list_nav_items();
                self.file_sort_dir = self.file_sort_dir.toggle();
                self.preserve_file_list_position_after_reorder(&previous_items);
            }
            KeyCode::Char('c') => {
                crate::telemetry::record_action("toggle_line_comments");
                self.show_line_comments = !self.show_line_comments;
                self.versions.bump_comments();
            }
            KeyCode::Char('r') => {
                crate::telemetry::record_action("toggle_resolved_comments");
                self.hide_resolved_comments = !self.hide_resolved_comments;
                self.versions.bump_comments();
            }
            KeyCode::Char('w') => {
                crate::telemetry::record_action("toggle_ignore_whitespace");
                self.diff_ignore_whitespace = !self.diff_ignore_whitespace;
                self.versions.bump_comments();
            }
            KeyCode::Char('W') => {
                crate::telemetry::record_action("toggle_visible_whitespace");
                self.show_whitespace = !self.show_whitespace;
                self.versions.bump_comments();
            }
            KeyCode::Char('p') => {
                crate::telemetry::record_action("toggle_diff_view_mode");
                self.toggle_diff_view_mode();
            }
            KeyCode::Char('b') if self.local_mode => {
                crate::telemetry::record_action("toggle_local_diff_mode");
                self.toggle_local_diff_mode();
            }
            _ => return false,
        }

        true
    }

    pub(crate) fn diff_filter_popup_options(&self) -> Vec<(String, DiffFilter)> {
        let default = self.config.ui.review.files;
        let mut options = vec![(format!("Default ({})", default.label()), default)];
        options.extend(
            [
                ("All", DiffFilter::All),
                ("Impl", DiffFilter::Impl),
                ("Tests", DiffFilter::Tests),
            ]
            .into_iter()
            .filter(|(_, filter)| *filter != default)
            .map(|(label, filter)| (label.to_string(), filter)),
        );
        options
    }

    fn language_filter_options(files: &[DiffFile]) -> Vec<Option<String>> {
        let mut languages = files
            .iter()
            .map(|file| find_syntax(&file.path, syntax_set()).name.clone())
            .collect::<Vec<_>>();
        languages.sort();
        languages.dedup();

        std::iter::once(None)
            .chain(languages.into_iter().map(Some))
            .collect()
    }

    pub(crate) fn language_filter_popup_options(&self) -> &[Option<String>] {
        &self.language_filter_popup_options
    }

    pub(super) fn handle_language_filter_popup_key(&mut self, key: KeyEvent) {
        let options_len = self.language_filter_popup_options.len();
        if let Some(index) =
            self.popup_list_target(key, self.language_filter_popup_index, options_len)
        {
            self.language_filter_popup_index = index;
            return;
        }
        match key.code {
            KeyCode::Enter => {
                crate::telemetry::record_action("apply_language_filter");
                self.language_filter =
                    self.language_filter_popup_options[self.language_filter_popup_index].clone();
                let visible = self.visible_files();
                if !visible.is_empty() && !visible.contains(&self.diff_file_index) {
                    self.diff_file_index = visible[0];
                }
                self.reset_diff_scroll();
                self.language_filter_popup = false;
            }
            KeyCode::Char('q') | KeyCode::Esc => {
                self.language_filter_popup = false;
            }
            _ => {}
        }
    }

    pub(super) fn handle_diff_filter_popup_key(&mut self, key: KeyEvent) {
        let options = self.diff_filter_popup_options();
        if let Some(index) =
            self.popup_list_target(key, self.diff_filter_popup_index, options.len())
        {
            self.diff_filter_popup_index = index;
            return;
        }
        match key.code {
            KeyCode::Enter => {
                crate::telemetry::record_action("apply_file_type_filter");
                self.diff_filter = options[self.diff_filter_popup_index].1;
                let visible = self.visible_files();
                if !visible.is_empty() && !visible.contains(&self.diff_file_index) {
                    self.diff_file_index = visible[0];
                }
                self.reset_diff_scroll();
                self.diff_filter_popup = false;
            }
            KeyCode::Char('q') | KeyCode::Esc => {
                self.diff_filter_popup = false;
            }
            _ => {}
        }
    }

    pub(super) fn handle_review_pending_g_key(&mut self, key: KeyEvent) -> bool {
        if self.pending_prefix != Some(PendingPrefix::Jump) {
            return false;
        }

        self.clear_pending_prefix();
        if key.code == KeyCode::Char('<') {
            self.step_commit_range(-1);
            return true;
        }
        if key.code == KeyCode::Char('>') {
            self.step_commit_range(1);
            return true;
        }
        if key.code == KeyCode::Char('u') {
            self.jump_to_next_unviewed_file();
            return true;
        }
        if key.code == KeyCode::Char('[') {
            self.navigate_stack_pr(-1);
            return true;
        }
        if key.code == KeyCode::Char(']') {
            self.navigate_stack_pr(1);
            return true;
        }
        match self.diff_focus {
            DiffFocus::FileList => match key.code {
                KeyCode::Char('g') => self.move_file_list(super::list_nav::ListMove::First),
                KeyCode::Char('G') => self.move_file_list(super::list_nav::ListMove::Last),
                KeyCode::Char('s') => {
                    self.open_symbol_outline();
                }
                KeyCode::Char('f') => {
                    if self.local_mode || self.activate_current_pr_worktree_if_available() {
                        self.open_file_in_editor(false);
                    } else {
                        self.post_checkout_action =
                            Some(PostCheckoutAction::EditorAtCursor { base_side: false });
                        self.pending_action = Some(PendingAction::LaunchCheckout);
                    }
                }
                KeyCode::Char('t') => {
                    if self.local_mode || self.activate_current_pr_worktree_if_available() {
                        self.launch_shell_in_worktree = true;
                    } else {
                        self.post_checkout_action = Some(PostCheckoutAction::Shell);
                        self.pending_action = Some(PendingAction::LaunchCheckout);
                    }
                }
                _ => return false,
            },
            DiffFocus::DiffContent => match key.code {
                KeyCode::Char('g') => {
                    self.reset_diff_scroll();
                }
                KeyCode::Char('M') => {
                    self.open_moved_comparison();
                }
                KeyCode::Char('d') => {
                    self.goto_definition_at_cursor();
                }
                KeyCode::Char('D') => {
                    self.peek_definition_at_cursor();
                }
                KeyCode::Char('r') => {
                    self.goto_references_at_cursor();
                }
                KeyCode::Char('R') => {
                    self.peek_references_at_cursor();
                }
                KeyCode::Char('s') => {
                    self.open_symbol_outline();
                }
                KeyCode::Char('G') => {
                    if let Some(count) = self.take_diff_count_prefix() {
                        self.diff_cursor = count.saturating_sub(1);
                    } else {
                        self.diff_cursor = usize::MAX;
                    }
                }
                KeyCode::Char('h') => {
                    self.diff_focus = DiffFocus::FileList;
                }
                KeyCode::Char('n') => {
                    self.jump_to_next_cluster();
                }
                KeyCode::Char('p') => {
                    self.jump_to_prev_cluster();
                }
                KeyCode::Char('o') => {
                    self.jump_back();
                }
                KeyCode::Char('O') => {
                    self.jump_forward();
                }
                KeyCode::Char('f') => {
                    if self.local_mode || self.activate_current_pr_worktree_if_available() {
                        self.open_file_in_editor(false);
                    } else {
                        self.post_checkout_action =
                            Some(PostCheckoutAction::EditorAtCursor { base_side: false });
                        self.pending_action = Some(PendingAction::LaunchCheckout);
                    }
                }
                KeyCode::Char('F') => {
                    if self.diff_focus == DiffFocus::DiffContent {
                        self.open_file_in_editor(true);
                    } else {
                        return false;
                    }
                }
                KeyCode::Char('t') => {
                    if self.local_mode || self.activate_current_pr_worktree_if_available() {
                        self.launch_shell_in_worktree = true;
                    } else {
                        self.post_checkout_action = Some(PostCheckoutAction::Shell);
                        self.pending_action = Some(PendingAction::LaunchCheckout);
                    }
                }
                KeyCode::Char('b') => {
                    self.request_line_commit_popup();
                }
                _ => return false,
            },
        }

        true
    }

    pub(super) fn handle_review_pending_b_key(&mut self, key: KeyEvent) -> bool {
        if self.pending_prefix != Some(PendingPrefix::Agent) {
            return false;
        }

        self.clear_pending_prefix();
        match key.code {
            KeyCode::Char('a') => {
                if self.attach_background_agent_if_running() {
                    return true;
                }
                if !self.local_mode {
                    self.request_background_agent();
                    return true;
                }
                self.open_file_in_editor(false);
                if self.editor_file_path.is_some() {
                    self.launch_agent = true;
                }
            }
            KeyCode::Char('w') if !self.local_mode => {
                if self.attach_background_agent_if_running() {
                    self.background_agent_window_requested = true;
                } else {
                    self.set_flash_message("No background Agent available".into());
                }
            }
            KeyCode::Char('l') if !self.local_mode => {
                self.open_agent_list();
            }
            KeyCode::Char('r') if !self.local_mode => {
                self.toggle_repo_agent();
            }
            KeyCode::Char('p') if !self.local_mode => {
                self.request_one_shot_repo_agent();
            }
            KeyCode::Char('m') => {
                self.request_send_prompt_to_agent();
            }
            KeyCode::Char('h') if !self.local_mode => {
                self.open_agent_messages();
            }
            KeyCode::Char('s') if !self.local_mode => {
                self.request_description_summary();
            }
            _ => return false,
        }

        true
    }

    pub(super) fn handle_review_pending_v_key(&mut self, key: KeyEvent) -> bool {
        if self.pending_prefix != Some(PendingPrefix::View) {
            return false;
        }

        self.clear_pending_prefix();
        self.flash_message = None;
        match key.code {
            KeyCode::Char('i') => {
                crate::telemetry::record_action("toggle_conversation_panel");
                self.toggle_conversation_panel();
            }
            KeyCode::Char('c') => {
                self.toggle_checks_panel();
            }
            KeyCode::Char('t') => {
                self.toggle_comment_list_popup();
            }
            KeyCode::Char('l') => {
                self.toggle_commit_selector();
            }
            KeyCode::Char('m') => {
                self.toggle_markdown_preview();
            }
            KeyCode::Char('w') => {
                crate::telemetry::record_action("toggle_diff_wrap_lines");
                self.diff_wrap_lines = !self.diff_wrap_lines;
                self.diff_h_scroll = 0;
                let msg = if self.diff_wrap_lines {
                    "Line wrap enabled"
                } else {
                    "Line wrap disabled"
                };
                self.set_flash_message(msg.to_string());
            }
            KeyCode::Char('r') => {
                crate::telemetry::record_action("cycle_side_ribbon_mode");
                self.cycle_side_ribbon_mode();
            }
            KeyCode::Char('x') => {
                crate::telemetry::record_action("toggle_lockfile_raw_mode");
                self.toggle_lockfile_raw_mode();
            }
            _ => return false,
        }

        true
    }

    pub(super) fn handle_review_pending_y_key(&mut self, key: KeyEvent) -> bool {
        if self.pending_prefix != Some(PendingPrefix::Yank) {
            return false;
        }

        let had_line_selection =
            self.diff_focus == DiffFocus::DiffContent && self.comment_selection_anchor.is_some();
        self.clear_pending_prefix();
        self.flash_message = None;
        let mut copied = false;
        match key.code {
            KeyCode::Char('y') => {
                if self.diff_focus == DiffFocus::FileList {
                    if let Some(dir) = &self.focused_dir {
                        let path = format!("{dir}/");
                        copy_to_clipboard(&path);
                        self.flash_message =
                            Some((format!("Copied: {path}"), self.tick_count + 25));
                        copied = true;
                    } else if self.pr_panel_view == PrPanelView::None
                        && let Some(file) = self.diff_files().get(self.diff_file_index)
                    {
                        let path = file.path.clone();
                        copy_to_clipboard(&path);
                        self.flash_message =
                            Some((format!("Copied: {path}"), self.tick_count + 25));
                        copied = true;
                    }
                } else if self.local_mode {
                    if let Some(reference) = self.cursor_copy_reference() {
                        copy_to_clipboard(&reference);
                        self.flash_message =
                            Some((format!("Copied: {reference}"), self.tick_count + 25));
                        copied = true;
                    } else if let Some(file) = self.diff_files().get(self.diff_file_index) {
                        let path = file.path.clone();
                        copy_to_clipboard(&path);
                        self.flash_message =
                            Some((format!("Copied: {path}"), self.tick_count + 25));
                        copied = true;
                    }
                } else if let Some(file) = self.diff_files().get(self.diff_file_index) {
                    if self.diff_focus == DiffFocus::DiffContent
                        && let Some(reference) = self.cursor_copy_reference()
                    {
                        copy_to_clipboard(&reference);
                        self.flash_message =
                            Some((format!("Copied: {reference}"), self.tick_count + 25));
                        copied = true;
                    } else {
                        let path = file.path.clone();
                        copy_to_clipboard(&path);
                        self.flash_message =
                            Some((format!("Copied: {path}"), self.tick_count + 25));
                        copied = true;
                    }
                }
            }
            KeyCode::Char('g') if self.diff_focus == DiffFocus::DiffContent => {
                if self.local_mode {
                    if let Some(reference) = self.cursor_prompt_reference() {
                        copy_to_clipboard(&reference);
                        self.flash_message =
                            Some((format!("Copied: {reference}"), self.tick_count + 25));
                        copied = true;
                    }
                } else if let Some(url) = self.cursor_line_permalink() {
                    copy_to_clipboard(&url);
                    self.flash_message =
                        Some(("Copied line permalink".to_string(), self.tick_count + 25));
                    copied = true;
                }
            }
            _ => return false,
        }

        if had_line_selection && copied {
            self.comment_selection_anchor = None;
        }

        true
    }

    pub(super) fn handle_review_pending_z_key(&mut self, key: KeyEvent) -> bool {
        if self.pending_prefix != Some(PendingPrefix::Fold) {
            return false;
        }

        self.clear_fold_preview();
        self.clear_pending_prefix();
        self.flash_message = None;
        if matches!(key.code, KeyCode::Char('x') | KeyCode::Char('X'))
            && self.set_description_body_expanded(key.code == KeyCode::Char('x'))
        {
            return true;
        }
        match self.diff_focus {
            DiffFocus::FileList => match key.code {
                KeyCode::Char('f') => {
                    self.toggle_current_directory_fold();
                }
                KeyCode::Char('M') => {
                    self.fold_all_directories(true);
                }
                KeyCode::Char('R') => {
                    self.fold_all_directories(false);
                }
                _ => return false,
            },
            DiffFocus::DiffContent => match key.code {
                KeyCode::Char('z') => {
                    let visible = self.diff_viewport_height();
                    self.diff_scroll = self.diff_cursor.saturating_sub(visible / 2);
                    self.clamp_diff_scroll();
                }
                KeyCode::Char('t') => {
                    self.diff_scroll = self.diff_cursor;
                    self.clamp_diff_scroll();
                }
                KeyCode::Char('b') => {
                    let visible = self.diff_viewport_height();
                    self.diff_scroll = self.diff_cursor.saturating_sub(visible.saturating_sub(1));
                    self.clamp_diff_scroll();
                }
                KeyCode::Char('x') => {
                    if let Some((file_index, run_start)) = self.density_fold_at_cursor() {
                        if let Some((diff_idx, viewport_row)) = self.fold_anchor_at_cursor() {
                            self.pending_fold_anchor = Some(PendingFoldAnchor {
                                file_index,
                                diff_idx,
                                viewport_row,
                                queued_generation: self.cluster_rows_generation.get(),
                            });
                        }
                        self.density_fold_expanded.insert((file_index, run_start));
                        self.versions.bump_comments();
                    } else if let Some((file_index, block_start)) = self.indent_fold_at_cursor() {
                        if let Some((diff_idx, viewport_row)) = self.fold_anchor_at_cursor() {
                            self.pending_fold_anchor = Some(PendingFoldAnchor {
                                file_index,
                                diff_idx,
                                viewport_row,
                                queued_generation: self.cluster_rows_generation.get(),
                            });
                        }
                        self.indent_fold_expanded.insert((file_index, block_start));
                        self.versions.bump_comments();
                    } else if let Some((file_index, run_start)) = self
                        .adaptive_fold_at_cursor()
                        .filter(|key| !self.adaptive_fold_expanded.contains(key))
                    {
                        if let Some((diff_idx, viewport_row)) = self.fold_anchor_at_cursor() {
                            self.pending_fold_anchor = Some(PendingFoldAnchor {
                                file_index,
                                diff_idx,
                                viewport_row,
                                queued_generation: self.cluster_rows_generation.get(),
                            });
                        }
                        self.adaptive_fold_expanded.insert((file_index, run_start));
                        self.versions.bump_comments();
                    } else {
                        let pending_anchor =
                            self.fold_anchor_at_cursor()
                                .map(|(diff_idx, viewport_row)| PendingFoldAnchor {
                                    file_index: self.diff_file_index,
                                    diff_idx,
                                    viewport_row,
                                    queued_generation: self.cluster_rows_generation.get(),
                                });
                        let comments_version = self.versions.comments();
                        self.toggle_expand_context();
                        if self.versions.comments() != comments_version {
                            self.pending_fold_anchor = pending_anchor;
                        }
                    }
                }
                KeyCode::Char('X') => {
                    if let Some((file_index, run_start)) = self.density_fold_at_cursor() {
                        self.density_fold_expanded.remove(&(file_index, run_start));
                        self.versions.bump_comments();
                    } else if let Some((file_index, block_start)) = self.indent_fold_at_cursor() {
                        self.indent_fold_expanded.remove(&(file_index, block_start));
                        self.versions.bump_comments();
                    } else if let Some((file_index, run_start)) = self
                        .adaptive_fold_at_cursor()
                        .filter(|key| self.adaptive_fold_expanded.contains(key))
                    {
                        self.adaptive_fold_expanded.remove(&(file_index, run_start));
                        self.versions.bump_comments();
                    } else {
                        self.collapse_context();
                    }
                }
                KeyCode::Char('a') => {
                    self.adaptive_context = !self.adaptive_context;
                    self.adaptive_fold_expanded.clear();
                    self.versions.bump_comments();
                }
                KeyCode::Char('s') => {
                    self.density_mode = self.density_mode.toggle_signal();
                    self.density_fold_expanded.clear();
                    self.versions.bump_comments();
                    let state = if self.density_mode == DensityMode::Signal {
                        "on"
                    } else {
                        "off"
                    };
                    self.flash_message =
                        Some((format!("Signal fold: {state}"), self.tick_count + 30));
                }
                KeyCode::Char('i') => {
                    self.zoom_selected_conversation_image();
                }
                _ => return false,
            },
        }

        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    fn test_app() -> App {
        App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp"),
            owner: "o".into(),
            repo: "r".into(),
        })
    }

    #[test]
    fn review_type_filter_opens_on_default_without_changing_value() {
        let mut app = test_app();
        app.diff_filter = DiffFilter::Tests;
        app.pending_prefix = Some(PendingPrefix::Filter);

        assert!(
            app.handle_review_pending_f_key(KeyEvent::new(KeyCode::Char('t'), KeyModifiers::NONE,))
        );

        assert!(app.diff_filter_popup);
        assert_eq!(app.diff_filter_popup_index, 0);
        assert_eq!(app.diff_filter, DiffFilter::Tests);
    }

    #[test]
    fn review_language_filter_opens_with_fl() {
        let mut app = test_app();
        app.diff_files = vec![
            DiffFile::from_status("src/lib.rs", "modified"),
            DiffFile::from_status("src/main.rs", "modified"),
            DiffFile::from_status("src/index.ts", "modified"),
        ];
        app.pending_prefix = Some(PendingPrefix::Filter);

        assert!(
            app.handle_review_pending_f_key(KeyEvent::new(KeyCode::Char('l'), KeyModifiers::NONE,))
        );

        assert!(app.language_filter_popup);
        assert_eq!(app.language_filter_popup_index, 0);
        assert_eq!(
            app.language_filter_popup_options(),
            vec![
                None,
                Some("Rust".to_string()),
                Some("TypeScript".to_string())
            ]
        );
    }

    #[test]
    fn review_language_filter_enter_applies_selection() {
        let mut app = test_app();
        app.diff_files = vec![
            DiffFile::from_status("src/lib.rs", "modified"),
            DiffFile::from_status("src/index.ts", "modified"),
        ];
        app.language_filter_popup = true;
        app.language_filter_popup_index = 1;
        app.language_filter_popup_options = App::language_filter_options(&app.diff_files);
        app.diff_file_index = 1;

        app.handle_language_filter_popup_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));

        assert_eq!(app.language_filter, Some("Rust".to_string()));
        assert!(!app.language_filter_popup);
        assert_eq!(app.diff_file_index, 0);
        assert_eq!(app.visible_files().as_ref(), &vec![0]);
    }

    #[test]
    fn review_language_filter_keeps_options_stable_during_diff_refresh() {
        let mut app = test_app();
        app.diff_files = vec![
            DiffFile::from_status("src/lib.rs", "modified"),
            DiffFile::from_status("src/index.ts", "modified"),
        ];
        app.pending_prefix = Some(PendingPrefix::Filter);
        app.handle_review_pending_f_key(KeyEvent::new(KeyCode::Char('l'), KeyModifiers::NONE));
        app.language_filter_popup_index = 2;
        app.diff_files.clear();
        app.diff_file_index = 99;
        app.diff_scroll = 9;
        app.diff_cursor = 4;
        app.diff_h_scroll = 7;

        app.handle_language_filter_popup_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));

        assert_eq!(app.language_filter, Some("TypeScript".to_string()));
        assert_eq!(app.diff_file_index, 99);
        assert_eq!(
            (app.diff_scroll, app.diff_cursor, app.diff_h_scroll),
            (0, 0, 0)
        );
        assert!(!app.language_filter_popup);
    }

    #[test]
    fn review_language_filter_escape_keeps_current_value() {
        let mut app = test_app();
        app.diff_files = vec![DiffFile::from_status("src/lib.rs", "modified")];
        app.language_filter = Some("Rust".to_string());
        app.language_filter_popup = true;
        app.language_filter_popup_options = vec![None];

        app.handle_language_filter_popup_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        app.handle_language_filter_popup_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));

        assert_eq!(app.language_filter, Some("Rust".to_string()));
        assert!(!app.language_filter_popup);
    }

    #[test]
    fn review_language_filter_all_languages_clears_filter() {
        let mut app = test_app();
        app.language_filter = Some("Rust".to_string());
        app.language_filter_popup = true;

        app.handle_language_filter_popup_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));

        assert_eq!(app.language_filter, None);
        assert!(!app.language_filter_popup);
    }

    #[test]
    fn fb_toggles_local_diff_mode_and_requests_reload() {
        let mut app = test_app();
        app.local_mode = true;
        app.pending_prefix = Some(PendingPrefix::Filter);

        assert!(
            app.handle_review_pending_f_key(KeyEvent::new(KeyCode::Char('b'), KeyModifiers::NONE))
        );
        assert_eq!(
            app.local_diff_mode,
            crate::local::LocalDiffMode::Uncommitted
        );
        assert!(matches!(
            app.pending_action,
            Some(PendingAction::LocalReload)
        ));

        app.pending_prefix = Some(PendingPrefix::Filter);
        app.handle_review_pending_f_key(KeyEvent::new(KeyCode::Char('b'), KeyModifiers::NONE));
        assert_eq!(app.local_diff_mode, crate::local::LocalDiffMode::MainBranch);
    }

    #[test]
    fn review_type_filter_options_do_not_repeat_the_default_value() {
        for default in [DiffFilter::All, DiffFilter::Impl, DiffFilter::Tests] {
            let mut app = test_app();
            app.config.ui.review.files = default;

            let options = app.diff_filter_popup_options();
            let filters = options
                .iter()
                .map(|(_, filter)| *filter)
                .collect::<Vec<_>>();

            assert_eq!(options.len(), 3, "default: {default:?}");
            assert_eq!(filters[0], default, "default: {default:?}");
            assert_eq!(
                filters.iter().filter(|filter| **filter == default).count(),
                1,
                "default: {default:?}"
            );
            assert!(filters.contains(&DiffFilter::All));
            assert!(filters.contains(&DiffFilter::Impl));
            assert!(filters.contains(&DiffFilter::Tests));
        }
    }

    #[test]
    fn review_type_filter_navigation_stops_at_the_ends_without_mutating_the_filter() {
        let mut app = test_app();
        app.diff_filter = DiffFilter::Tests;
        app.diff_filter_popup = true;

        app.handle_diff_filter_popup_key(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE));
        assert_eq!(app.diff_filter_popup_index, 0);
        assert_eq!(app.diff_filter, DiffFilter::Tests);

        for _ in 0..10_000 {
            app.handle_diff_filter_popup_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        }
        assert_eq!(app.diff_filter_popup_index, 2);
        assert_eq!(app.diff_filter, DiffFilter::Tests);
    }

    #[test]
    fn filter_popup_navigation_keeps_a_single_option_selected() {
        let mut app = test_app();
        for code in [KeyCode::Down, KeyCode::Up] {
            assert_eq!(
                app.popup_list_target(KeyEvent::new(code, KeyModifiers::NONE), 0, 1),
                Some(0)
            );
        }
    }

    #[test]
    fn review_type_filter_unknown_key_has_no_side_effects() {
        let mut app = test_app();
        app.diff_filter = DiffFilter::Tests;
        app.diff_filter_popup = true;
        app.diff_filter_popup_index = 1;
        app.diff_scroll = 9;
        app.diff_cursor = 4;
        app.diff_h_scroll = 7;

        app.handle_diff_filter_popup_key(KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE));

        assert!(app.diff_filter_popup);
        assert_eq!(app.diff_filter_popup_index, 1);
        assert_eq!(app.diff_filter, DiffFilter::Tests);
        assert_eq!(
            (app.diff_scroll, app.diff_cursor, app.diff_h_scroll),
            (9, 4, 7)
        );
    }

    #[test]
    fn review_type_filter_enter_handles_empty_visible_files() {
        let mut app = test_app();
        app.diff_filter_popup = true;
        app.diff_filter_popup_index = 2;
        app.diff_file_index = 99;
        app.diff_scroll = 9;
        app.diff_cursor = 4;
        app.diff_h_scroll = 7;

        app.handle_diff_filter_popup_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));

        assert_eq!(app.diff_filter, DiffFilter::Tests);
        assert_eq!(app.diff_file_index, 99);
        assert_eq!(
            (app.diff_scroll, app.diff_cursor, app.diff_h_scroll),
            (0, 0, 0)
        );
        assert!(!app.diff_filter_popup);
    }

    #[test]
    fn review_type_filter_enter_clamps_an_invisible_selection() {
        let mut app = test_app();
        app.diff_files = vec![
            DiffFile::from_status("src/lib.rs", "modified"),
            DiffFile::from_status("tests/lib_test.rs", "modified"),
        ];
        app.diff_filter_popup = true;
        app.diff_filter_popup_index = 2;
        app.diff_file_index = 0;

        app.handle_diff_filter_popup_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));

        assert_eq!(app.diff_filter, DiffFilter::Tests);
        assert_eq!(app.diff_file_index, 1);
        assert!(!app.diff_filter_popup);
    }

    #[test]
    fn review_type_filter_enter_on_default_applies_config_value() {
        for default in [DiffFilter::All, DiffFilter::Impl, DiffFilter::Tests] {
            let mut app = test_app();
            app.config.ui.review.files = default;
            app.diff_filter = match default {
                DiffFilter::All => DiffFilter::Tests,
                DiffFilter::Impl | DiffFilter::Tests => DiffFilter::All,
            };
            app.diff_filter_popup = true;
            app.diff_filter_popup_index = 0;

            app.handle_diff_filter_popup_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));

            assert_eq!(app.diff_filter, default);
            assert!(!app.diff_filter_popup);
        }
    }

    #[test]
    fn review_type_filter_selection_applies_only_after_enter() {
        let mut app = test_app();
        app.diff_filter = DiffFilter::All;
        app.diff_filter_popup = true;

        app.handle_diff_filter_popup_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        assert_eq!(app.diff_filter, DiffFilter::All);

        app.handle_diff_filter_popup_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(app.diff_filter, DiffFilter::Impl);
        assert!(!app.diff_filter_popup);
    }

    #[test]
    fn review_type_filter_escape_keeps_current_value() {
        let mut app = test_app();
        app.diff_filter = DiffFilter::Tests;
        app.diff_filter_popup = true;

        app.handle_diff_filter_popup_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        app.handle_diff_filter_popup_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));

        assert_eq!(app.diff_filter, DiffFilter::Tests);
        assert!(!app.diff_filter_popup);
    }

    #[test]
    fn review_type_filter_q_keeps_current_value() {
        let mut app = test_app();
        app.diff_filter = DiffFilter::Tests;
        app.diff_filter_popup = true;
        app.diff_filter_popup_index = 1;

        app.handle_diff_filter_popup_key(KeyEvent::new(KeyCode::Char('q'), KeyModifiers::NONE));

        assert_eq!(app.diff_filter, DiffFilter::Tests);
        assert_eq!(app.diff_filter_popup_index, 1);
        assert!(!app.diff_filter_popup);
    }

    #[test]
    fn fold_s_toggles_signal_fold() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp"),
            owner: "o".into(),
            repo: "r".into(),
        });
        app.diff_focus = DiffFocus::DiffContent;
        app.density_mode = DensityMode::Signal;
        app.pending_prefix = Some(PendingPrefix::Fold);

        assert!(
            app.handle_review_pending_z_key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::NONE))
        );
        assert_eq!(app.density_mode, DensityMode::Normal);
        assert!(
            app.flash_message
                .as_ref()
                .is_some_and(|(msg, _)| msg.contains("Signal fold: off"))
        );

        app.pending_prefix = Some(PendingPrefix::Fold);
        app.handle_review_pending_z_key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::NONE));
        assert_eq!(app.density_mode, DensityMode::Signal);
        assert!(
            app.flash_message
                .as_ref()
                .is_some_and(|(msg, _)| msg.contains("Signal fold: on"))
        );
    }

    #[test]
    fn fold_x_queues_the_displayed_density_line_as_the_expansion_anchor() {
        let mut app = test_app();
        app.diff_focus = DiffFocus::DiffContent;
        app.diff_cursor = 12;
        app.diff_scroll = 7;
        app.pending_prefix = Some(PendingPrefix::Fold);
        app.set_density_fold_cursor_map(HashMap::from([(12, (0, 20))]));
        app.set_diff_line_cursor_map(HashMap::from([(24, 12)]));

        assert!(
            app.handle_review_pending_z_key(KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE))
        );

        assert!(app.density_fold_expanded.contains(&(0, 20)));
        assert_eq!(
            app.pending_fold_anchor,
            Some(PendingFoldAnchor {
                file_index: 0,
                diff_idx: 24,
                viewport_row: 5,
                queued_generation: 0,
            })
        );
    }

    #[test]
    fn fold_x_queues_the_preview_position_for_an_indent_fold() {
        let mut app = test_app();
        app.diff_focus = DiffFocus::DiffContent;
        app.diff_cursor = 12;
        app.pending_prefix = Some(PendingPrefix::Fold);
        app.set_indent_fold_cursor_map(HashMap::from([(12, (0, 20))]));
        app.set_fold_anchor_cursor_map(HashMap::from([(12, (24, 2))]));

        assert!(
            app.handle_review_pending_z_key(KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE))
        );

        assert!(app.indent_fold_expanded.contains(&(0, 20)));
        assert_eq!(
            app.pending_fold_anchor,
            Some(PendingFoldAnchor {
                file_index: 0,
                diff_idx: 24,
                viewport_row: 2,
                queued_generation: 0,
            })
        );
    }

    #[test]
    fn fold_x_expands_and_collapses_adaptive_fold_at_cursor() {
        let mut app = test_app();
        app.diff_focus = DiffFocus::DiffContent;
        app.diff_cursor = 7;
        app.set_adaptive_fold_cursor_map(HashMap::from([(7, (0, 14))]));
        app.set_fold_anchor_cursor_map(HashMap::from([(7, (18, 3))]));

        app.pending_prefix = Some(PendingPrefix::Fold);
        assert!(
            app.handle_review_pending_z_key(KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE))
        );
        assert!(app.adaptive_fold_expanded.contains(&(0, 14)));
        assert_eq!(
            app.pending_fold_anchor,
            Some(PendingFoldAnchor {
                file_index: 0,
                diff_idx: 18,
                viewport_row: 3,
                queued_generation: 0,
            })
        );

        app.pending_prefix = Some(PendingPrefix::Fold);
        assert!(
            app.handle_review_pending_z_key(KeyEvent::new(KeyCode::Char('X'), KeyModifiers::NONE))
        );
        assert!(!app.adaptive_fold_expanded.contains(&(0, 14)));
    }

    #[test]
    fn vm_opens_markdown_preview_from_diff_hunks() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp"),
            owner: "o".into(),
            repo: "r".into(),
        });
        app.screen = Screen::Review(0);
        app.diff_files = vec![DiffFile::from_patch(
            "README.md",
            "@@ -0,0 +1,2 @@\n+# Hello\n+world",
            "added",
        )];
        app.diff_file_index = 0;
        app.pending_prefix = Some(PendingPrefix::View);

        assert!(
            app.handle_review_pending_v_key(KeyEvent::new(KeyCode::Char('m'), KeyModifiers::NONE))
        );

        assert!(app.markdown_preview_open());
        assert_eq!(app.markdown_preview_path(), "README.md");
        assert_eq!(app.markdown_preview_content(), "# Hello\nworld");
        assert_eq!(app.markdown_preview_source_label(), "diff");
        assert_eq!(app.diff_focus, DiffFocus::DiffContent);
    }

    #[test]
    fn vi_toggles_conversation_panel_and_fi_does_not() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp"),
            owner: "o".into(),
            repo: "r".into(),
        });
        app.pull_requests = vec![crate::types::PullRequest::for_test("o", "r", 1)];
        app.screen = Screen::Review(0);
        app.pr_panel_view = PrPanelView::None;

        app.pending_prefix = Some(PendingPrefix::Filter);
        assert!(
            !app.handle_review_pending_f_key(KeyEvent::new(KeyCode::Char('i'), KeyModifiers::NONE))
        );
        assert_eq!(app.pr_panel_view, PrPanelView::None);

        app.pending_prefix = Some(PendingPrefix::View);
        assert!(
            app.handle_review_pending_v_key(KeyEvent::new(KeyCode::Char('i'), KeyModifiers::NONE))
        );
        assert_eq!(app.pr_panel_view, PrPanelView::Conversation);

        app.pending_prefix = Some(PendingPrefix::View);
        assert!(
            app.handle_review_pending_v_key(KeyEvent::new(KeyCode::Char('i'), KeyModifiers::NONE))
        );
        assert_eq!(app.pr_panel_view, PrPanelView::None);
    }

    /// `d` alone deletes a pending comment and local mode kills it outright;
    /// neither may swallow the `gd` sequence.
    #[test]
    fn gd_reaches_the_definition_lookup_even_in_local_mode() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp"),
            owner: "o".into(),
            repo: "r".into(),
        });
        app.screen = Screen::Review(0);
        app.local_mode = true;
        app.diff_files = vec![DiffFile::from_patch(
            "src/main.rs",
            "@@ -1,2 +1,2 @@\n fn helper() {}\n+    helper();",
            "modified",
        )];
        app.diff_file_index = 0;
        app.diff_focus = DiffFocus::DiffContent;
        app.diff_cursor = 2;
        app.set_cursor_comment_targets(vec![
            CommentTarget::None,
            CommentTarget::None,
            CommentTarget::Line {
                path: "src/main.rs".to_string(),
                line: 2,
                side: "RIGHT".to_string(),
                start_line: None,
                start_side: None,
            },
        ]);
        app.set_diff_line_cursor_map(HashMap::from([(1, 1), (2, 2)]));
        app.pending_prefix = Some(PendingPrefix::Jump);

        assert!(
            app.handle_review_pending_g_key(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::NONE))
        );
        assert_eq!(app.diff_cursor, 1);
    }

    /// Before this arm existed, `g` then `r` cleared the pending prefix (see
    /// line ~164) and fell through unmatched to the global bare `r` (reply),
    /// since `handle_review_pending_g_key` already returns `false` for an
    /// unrecognized key. This locks in that `gr` is now intercepted here.
    #[test]
    fn gr_reaches_the_reference_lookup_even_in_local_mode() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp"),
            owner: "o".into(),
            repo: "r".into(),
        });
        app.screen = Screen::Review(0);
        app.local_mode = true;
        app.diff_files = vec![DiffFile::from_patch(
            "src/main.rs",
            "@@ -1,2 +1,2 @@\n fn helper() {}\n+    helper();",
            "modified",
        )];
        app.diff_file_index = 0;
        app.diff_focus = DiffFocus::DiffContent;
        app.diff_cursor = 1;
        app.set_cursor_comment_targets(vec![
            CommentTarget::None,
            CommentTarget::Line {
                path: "src/main.rs".to_string(),
                line: 1,
                side: "RIGHT".to_string(),
                start_line: None,
                start_side: None,
            },
            CommentTarget::None,
        ]);
        app.set_diff_line_cursor_map(HashMap::from([(1, 1), (2, 2)]));
        app.pending_prefix = Some(PendingPrefix::Jump);

        assert!(
            app.handle_review_pending_g_key(KeyEvent::new(KeyCode::Char('r'), KeyModifiers::NONE))
        );
        assert_eq!(app.diff_cursor, 2);
    }

    #[test]
    fn gs_opens_the_symbol_outline_even_in_local_mode() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp"),
            owner: "o".into(),
            repo: "r".into(),
        });
        app.screen = Screen::Review(0);
        app.local_mode = true;
        app.diff_files = vec![DiffFile::from_patch(
            "src/main.rs",
            "@@ -1,1 +1,2 @@\n context\n+fn helper() {}",
            "modified",
        )];
        app.diff_focus = DiffFocus::DiffContent;
        app.pending_prefix = Some(PendingPrefix::Jump);

        assert!(
            app.handle_review_pending_g_key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::NONE))
        );
        assert!(app.symbol_outline_open());
    }

    #[test]
    fn gs_opens_the_symbol_outline_from_the_file_list() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp"),
            owner: "o".into(),
            repo: "r".into(),
        });
        app.screen = Screen::Review(0);
        app.diff_files = vec![DiffFile::from_patch(
            "src/main.rs",
            "@@ -1,1 +1,2 @@\n context\n+fn helper() {}",
            "modified",
        )];
        app.diff_focus = DiffFocus::FileList;
        app.pending_prefix = Some(PendingPrefix::Jump);

        assert!(
            app.handle_review_pending_g_key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::NONE))
        );
        assert!(app.symbol_outline_open());
    }

    #[test]
    fn vm_rejects_non_markdown_files() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp"),
            owner: "o".into(),
            repo: "r".into(),
        });
        app.screen = Screen::Review(0);
        app.diff_files = vec![DiffFile::from_patch(
            "src/main.rs",
            "@@ -1,1 +1,1 @@\n-fn main() {}\n+fn main() { }",
            "modified",
        )];
        app.diff_file_index = 0;
        app.pending_prefix = Some(PendingPrefix::View);

        assert!(
            app.handle_review_pending_v_key(KeyEvent::new(KeyCode::Char('m'), KeyModifiers::NONE))
        );
        assert!(!app.markdown_preview_open());
        assert!(
            app.flash_message
                .as_ref()
                .is_some_and(|(msg, _)| msg.contains("not .md"))
        );
    }

    #[test]
    fn esc_closes_inline_markdown_preview() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp"),
            owner: "o".into(),
            repo: "r".into(),
        });
        app.screen = Screen::Review(0);
        app.diff_files = vec![DiffFile::from_patch(
            "README.md",
            "@@ -0,0 +1,1 @@\n+# Hi",
            "added",
        )];
        app.diff_file_index = 0;
        app.toggle_markdown_preview();
        assert!(app.markdown_preview_open());

        app.handle_key_review(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert!(!app.markdown_preview_open());
        assert!(matches!(app.screen, Screen::Review(0)));
    }

    #[test]
    fn g_angle_brackets_step_through_pr_commits() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp"),
            owner: "o".into(),
            repo: "r".into(),
        });
        app.screen = Screen::Review(0);
        app.pr_commits = vec![
            crate::types::PrCommit {
                sha: "1111111".into(),
                short_sha: "1111111".into(),
                message_headline: "first commit".into(),
                author: "alice".into(),
                committed_at: "2026-01-01".into(),
            },
            crate::types::PrCommit {
                sha: "2222222".into(),
                short_sha: "2222222".into(),
                message_headline: "second commit".into(),
                author: "alice".into(),
                committed_at: "2026-01-02".into(),
            },
        ];

        // From All, `g>` enters first commit
        app.pending_prefix = Some(PendingPrefix::Jump);
        assert!(
            app.handle_review_pending_g_key(KeyEvent::new(KeyCode::Char('>'), KeyModifiers::NONE))
        );
        assert_eq!(app.commit_range, CommitRange::Single(0));
        assert!(matches!(
            app.pending_action,
            Some(PendingAction::FetchCommitDiff)
        ));

        // Next `g>` advances to second commit
        app.pending_action = None;
        app.pending_prefix = Some(PendingPrefix::Jump);
        assert!(
            app.handle_review_pending_g_key(KeyEvent::new(KeyCode::Char('>'), KeyModifiers::NONE))
        );
        assert_eq!(app.commit_range, CommitRange::Single(1));

        // Another `g>` at last commit flashes and does not change range
        app.pending_action = None;
        app.pending_prefix = Some(PendingPrefix::Jump);
        assert!(
            app.handle_review_pending_g_key(KeyEvent::new(KeyCode::Char('>'), KeyModifiers::NONE))
        );
        assert_eq!(app.commit_range, CommitRange::Single(1));
        assert!(app.pending_action.is_none());

        // `g<` steps back to first commit
        app.pending_prefix = Some(PendingPrefix::Jump);
        assert!(
            app.handle_review_pending_g_key(KeyEvent::new(KeyCode::Char('<'), KeyModifiers::NONE))
        );
        assert_eq!(app.commit_range, CommitRange::Single(0));
    }

    #[test]
    fn navigation_trail_files_deduplicates_and_tracks_cross_file_jumps() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp"),
            owner: "o".into(),
            repo: "r".into(),
        });
        app.diff_files = vec![
            DiffFile::from_status("src/a.rs", "modified"),
            DiffFile::from_status("src/b.rs", "modified"),
            DiffFile::from_status("src/c.rs", "modified"),
        ];
        app.diff_file_index = 0;
        assert!(app.navigation_trail_files().is_empty());

        app.push_jump_mark();
        app.diff_cursor = 5;
        app.push_jump_mark(); // same file — should deduplicate
        app.diff_file_index = 1;
        app.push_jump_mark();
        app.diff_file_index = 2;

        assert_eq!(app.navigation_trail_files(), vec![0, 1, 2]);
    }

    #[test]
    fn file_list_zm_and_zr_fold_and_unfold_all_directories() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp"),
            owner: "o".into(),
            repo: "r".into(),
        });
        app.screen = Screen::Review(0);
        app.diff_focus = DiffFocus::FileList;
        app.pr_panel_view = PrPanelView::None;
        app.diff_files = vec![
            DiffFile::from_status("src/a.rs", "modified"),
            DiffFile::from_status("tests/b.rs", "modified"),
            DiffFile::from_status("Cargo.toml", "modified"),
        ];
        app.diff_file_index = 0;

        app.pending_prefix = Some(PendingPrefix::Fold);
        assert!(
            app.handle_review_pending_z_key(KeyEvent::new(KeyCode::Char('M'), KeyModifiers::SHIFT))
        );
        assert!(app.collapsed_dirs.contains("src"));
        assert!(app.collapsed_dirs.contains("tests"));
        assert!(!app.collapsed_dirs.contains(""));
        assert_eq!(app.focused_dir.as_deref(), Some("src"));

        app.pending_prefix = Some(PendingPrefix::Fold);
        assert!(
            app.handle_review_pending_z_key(KeyEvent::new(KeyCode::Char('R'), KeyModifiers::SHIFT))
        );
        assert!(app.collapsed_dirs.is_empty());
        assert_eq!(app.focused_dir, None);
    }

    #[test]
    fn vw_toggles_diff_line_wrap_and_resets_horizontal_scroll() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp"),
            owner: "o".into(),
            repo: "r".into(),
        });
        app.screen = Screen::Review(0);
        app.diff_h_scroll = 12;
        assert!(!app.diff_wrap_lines());

        app.pending_prefix = Some(PendingPrefix::View);
        assert!(
            app.handle_review_pending_v_key(KeyEvent::new(KeyCode::Char('w'), KeyModifiers::NONE))
        );
        assert!(app.diff_wrap_lines());
        assert_eq!(app.diff_h_scroll(), 0);
        assert_eq!(app.flash_message(), Some("Line wrap enabled"));

        app.pending_prefix = Some(PendingPrefix::View);
        assert!(
            app.handle_review_pending_v_key(KeyEvent::new(KeyCode::Char('w'), KeyModifiers::NONE))
        );
        assert!(!app.diff_wrap_lines());
        assert_eq!(app.flash_message(), Some("Line wrap disabled"));
    }

    #[test]
    fn vr_cycles_side_ribbon_mode_and_vx_toggles_lockfile_raw_mode() {
        use crate::ui::review_view::SideRibbonMode;

        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp"),
            owner: "o".into(),
            repo: "r".into(),
        });
        app.screen = Screen::Review(0);
        assert_eq!(app.side_ribbon_mode(), SideRibbonMode::Cells);
        assert!(!app.lockfile_raw_mode());

        app.pending_prefix = Some(PendingPrefix::View);
        assert!(
            app.handle_review_pending_v_key(KeyEvent::new(KeyCode::Char('r'), KeyModifiers::NONE))
        );
        assert_eq!(app.side_ribbon_mode(), SideRibbonMode::Classic);

        app.pending_prefix = Some(PendingPrefix::View);
        assert!(
            app.handle_review_pending_v_key(KeyEvent::new(KeyCode::Char('r'), KeyModifiers::NONE))
        );
        assert_eq!(app.side_ribbon_mode(), SideRibbonMode::Cells);

        app.pending_prefix = Some(PendingPrefix::View);
        assert!(
            app.handle_review_pending_v_key(KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE))
        );
        assert!(app.lockfile_raw_mode());

        app.pending_prefix = Some(PendingPrefix::View);
        assert!(
            app.handle_review_pending_v_key(KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE))
        );
        assert!(!app.lockfile_raw_mode());
    }
}
