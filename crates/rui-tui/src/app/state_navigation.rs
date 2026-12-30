use super::*;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ConversationJumpTarget {
    ToggleChangeMap,
    File(usize),
    Symbol {
        file_index: usize,
        diff_idx: usize,
        name: String,
    },
    SymbolOutline,
}

impl App {
    /// Ensure `file_index` appears in the file list sidebar so it can be
    /// highlighted and scrolled into view after an explicit file/symbol jump.
    pub(super) fn reveal_file_in_file_list(&mut self, file_index: usize) {
        let Some(file) = self.diff_files().get(file_index) else {
            return;
        };
        let dir = file
            .path
            .rsplit_once('/')
            .map_or("", |(d, _)| d)
            .to_string();
        let is_test = file.is_test;
        let is_generated = file.generated;
        let is_viewed = file.viewed;
        let path_lower = file.path.to_lowercase();
        let language = find_syntax(&file.path, syntax_set()).name.as_str();

        if self.collapsed_dirs.remove(&dir) {
            self.versions.bump_collapsed();
        }
        if self.hide_generated && is_generated {
            self.hide_generated = false;
        }
        if self.hide_viewed && is_viewed && !is_generated {
            self.hide_viewed = false;
        }
        if (self.diff_filter == DiffFilter::Impl && is_test)
            || (self.diff_filter == DiffFilter::Tests && !is_test)
        {
            self.diff_filter = DiffFilter::All;
        }
        if self
            .language_filter
            .as_deref()
            .is_some_and(|filter_lang| filter_lang != language)
        {
            self.language_filter = None;
        }
        let query = self.search.query().to_lowercase();
        if !query.is_empty() && !path_lower.contains(&query) {
            self.search.clear_query();
        }
    }

    pub(super) fn jump_from_conversation_at_cursor(&mut self) -> bool {
        if self.pr_panel_view != PrPanelView::Conversation {
            return false;
        }
        let target = self
            .conv_jump_map
            .borrow()
            .get(self.diff_cursor)
            .cloned()
            .flatten();
        let Some(target) = target else {
            return false;
        };

        match target {
            ConversationJumpTarget::ToggleChangeMap => {
                self.change_map_expanded
                    .set(!self.change_map_expanded.get());
                true
            }
            ConversationJumpTarget::File(file_index) => {
                if file_index >= self.diff_files().len() {
                    return false;
                }
                self.reveal_file_in_file_list(file_index);
                self.diff_file_index = file_index;
                self.pr_panel_view = PrPanelView::None;
                self.focused_dir = None;
                self.diff_focus = DiffFocus::DiffContent;
                self.diff_h_scroll = 0;
                self.reset_diff_scroll();
                self.request_bg_annotation(file_index);
                true
            }
            ConversationJumpTarget::Symbol {
                file_index,
                diff_idx,
                name,
            } => {
                if file_index >= self.diff_files().len() {
                    return false;
                }
                let jump = MovedJumpTarget {
                    file_index,
                    diff_idx,
                };
                self.diff_focus = DiffFocus::DiffContent;
                self.jump_to_diff_target(jump);
                self.focus_symbol_in_diff_search(&name, jump);
                true
            }
            ConversationJumpTarget::SymbolOutline => {
                self.open_symbol_outline();
                true
            }
        }
    }

    pub(super) fn jump_to_file_counterpart(&mut self) -> bool {
        if self.pr_panel_view != PrPanelView::None || self.focused_dir.is_some() {
            return false;
        }
        let visible = self.visible_files().as_ref().clone();
        let Some(target) = crate::related::counterpart_file_index(
            self.diff_file_index,
            &visible,
            self.diff_files(),
        ) else {
            self.flash_message = Some((
                "No visible implementation/test counterpart".to_string(),
                self.tick_count + 25,
            ));
            return false;
        };

        self.diff_file_index = target;
        self.pr_panel_view = PrPanelView::None;
        self.focused_dir = None;
        self.reset_diff_scroll();
        self.request_bg_annotation(target);
        true
    }

    pub(super) fn current_nav_item(&self) -> FileListNavItem {
        match self.pr_panel_view {
            PrPanelView::Conversation => FileListNavItem::Conversation,
            PrPanelView::Activity => FileListNavItem::File(self.diff_file_index),
            PrPanelView::None => self
                .focused_dir
                .as_ref()
                .map_or(FileListNavItem::File(self.diff_file_index), |dir| {
                    FileListNavItem::Directory(dir.clone())
                }),
        }
    }

    pub(super) fn apply_nav_selection(&mut self, item: &FileListNavItem) {
        match item {
            FileListNavItem::Conversation => {
                self.pr_panel_view = PrPanelView::Conversation;
                self.focused_dir = None;
                self.reset_diff_scroll();
            }
            FileListNavItem::Directory(path) => {
                self.pr_panel_view = PrPanelView::None;
                self.focused_dir = Some(path.clone());
            }
            FileListNavItem::File(idx) => {
                self.pr_panel_view = PrPanelView::None;
                self.focused_dir = None;
                self.diff_file_index = *idx;
                self.reset_diff_scroll();
            }
        }
    }

    pub(super) fn push_jump_mark(&mut self) {
        let mark = (self.diff_file_index, self.diff_cursor);
        if self.jump_list_pos < self.jump_list.len() && self.jump_list[self.jump_list_pos] == mark {
            return;
        }
        self.jump_list.truncate(if self.jump_list.is_empty() {
            0
        } else {
            self.jump_list_pos.min(self.jump_list.len())
        });
        self.jump_list.push(mark);
        if self.jump_list.len() > 100 {
            self.jump_list.remove(0);
        }
        self.jump_list_pos = self.jump_list.len();
    }

    pub(super) fn jump_back(&mut self) {
        if self.jump_list.is_empty() {
            return;
        }
        if self.jump_list_pos == self.jump_list.len() {
            let mark = (self.diff_file_index, self.diff_cursor);
            if self.jump_list.last() != Some(&mark) {
                self.jump_list.push(mark);
                if self.jump_list.len() > 100 {
                    self.jump_list.remove(0);
                }
                self.jump_list_pos = self.jump_list.len();
            }
        }
        if self.jump_list_pos == 0 {
            return;
        }
        self.jump_list_pos -= 1;
        let (file_idx, cursor) = self.jump_list[self.jump_list_pos];
        self.reveal_file_in_file_list(file_idx);
        if file_idx != self.diff_file_index {
            self.diff_file_index = file_idx;
            self.diff_h_scroll = 0;
        }
        self.diff_cursor = cursor;
        self.clamp_diff_scroll();
    }

    pub(super) fn jump_forward(&mut self) {
        if self.jump_list_pos + 1 >= self.jump_list.len() {
            return;
        }
        self.jump_list_pos += 1;
        let (file_idx, cursor) = self.jump_list[self.jump_list_pos];
        self.reveal_file_in_file_list(file_idx);
        if file_idx != self.diff_file_index {
            self.diff_file_index = file_idx;
            self.diff_h_scroll = 0;
        }
        self.diff_cursor = cursor;
        self.clamp_diff_scroll();
    }

    pub(super) fn jump_to_moved_target_at_cursor(&mut self) -> bool {
        let Some(target) = self.moved_target_at_cursor(self.diff_cursor) else {
            return false;
        };

        self.push_jump_mark();
        self.reveal_file_in_file_list(target.file_index);
        if target.file_index != self.diff_file_index {
            self.diff_file_index = target.file_index;
            self.pr_panel_view = PrPanelView::None;
            self.focused_dir = None;
            self.diff_h_scroll = 0;
            self.pending_moved_jump = Some(target);
            self.set_diff_line_cursor_map(HashMap::new());
            self.reset_diff_scroll();
            self.request_bg_annotation(target.file_index);
            return true;
        }

        if let Some(cursor) = self.diff_cursor_for_diff_idx(target.diff_idx) {
            self.diff_cursor = cursor;
            let visible = self.diff_viewport_height();
            if self.diff_cursor >= self.diff_scroll + visible {
                self.diff_scroll = self.diff_cursor + 1 - visible;
            }
            if self.diff_cursor < self.diff_scroll {
                self.diff_scroll = self.diff_cursor;
            }
            return true;
        }

        false
    }

    pub(super) fn resolve_pending_moved_jump(&mut self) -> bool {
        let Some(target) = self.pending_moved_jump else {
            return false;
        };
        if target.file_index != self.diff_file_index {
            return false;
        }
        let Some(cursor) = self.diff_cursor_for_diff_idx(target.diff_idx) else {
            return false;
        };

        self.diff_cursor = cursor;
        self.pending_moved_jump = None;
        let visible = self.diff_viewport_height();
        if self.diff_cursor >= self.diff_scroll + visible {
            self.diff_scroll = self.diff_cursor + 1 - visible;
        }
        if self.diff_cursor < self.diff_scroll {
            self.diff_scroll = self.diff_cursor;
        }
        true
    }

    pub(super) fn resolve_pending_fold_anchor(&mut self) -> bool {
        let Some(anchor) = self.pending_fold_anchor else {
            return false;
        };
        if self.cluster_rows_generation.get() <= anchor.queued_generation {
            return false;
        }
        self.pending_fold_anchor = None;
        if anchor.file_index != self.diff_file_index {
            return false;
        }
        let Some(cursor) = self.diff_cursor_for_diff_idx(anchor.diff_idx) else {
            return false;
        };

        self.diff_cursor = cursor;
        self.diff_scroll = cursor.saturating_sub(anchor.viewport_row);
        self.clamp_diff_scroll();
        true
    }

    pub(super) fn jump_to_next_cluster(&mut self) -> bool {
        let target = {
            let maps = self.cursor_maps.borrow();
            maps.cluster_rows
                .iter()
                .copied()
                .find(|&row| row > self.diff_cursor)
        };
        if let Some(target) = target {
            self.push_jump_mark();
            self.diff_cursor = target;
            self.clamp_diff_scroll();
            return true;
        }

        // No more clusters in this file — move to the next visible file.
        self.jump_to_adjacent_file_cluster(1)
    }

    pub(super) fn jump_to_prev_cluster(&mut self) -> bool {
        let target = {
            let maps = self.cursor_maps.borrow();
            maps.cluster_rows
                .iter()
                .rev()
                .copied()
                .find(|&row| row < self.diff_cursor)
        };
        if let Some(target) = target {
            self.push_jump_mark();
            self.diff_cursor = target;
            self.clamp_diff_scroll();
            return true;
        }

        // No earlier clusters in this file — move to the previous visible file.
        self.jump_to_adjacent_file_cluster(-1)
    }

    fn jump_to_adjacent_file_cluster(&mut self, direction: i32) -> bool {
        let visible = self.visible_files();
        let Some(pos) = visible.iter().position(|&i| i == self.diff_file_index) else {
            return false;
        };
        let next_pos = pos as i32 + direction;
        if next_pos < 0 || next_pos as usize >= visible.len() {
            return false;
        }
        let next_file = visible[next_pos as usize];

        self.push_jump_mark();
        self.diff_file_index = next_file;
        self.pr_panel_view = PrPanelView::None;
        self.focused_dir = None;
        self.diff_h_scroll = 0;
        self.set_diff_line_cursor_map(HashMap::new());
        self.reset_diff_scroll();
        let rows_gen = self.cluster_rows_generation.get();
        self.pending_cluster_jump = Some((
            if direction > 0 {
                PendingClusterJump::First
            } else {
                PendingClusterJump::Last
            },
            rows_gen,
        ));
        self.request_bg_annotation(next_file);
        true
    }

    pub(super) fn resolve_pending_cluster_jump(&mut self) -> bool {
        let Some((kind, queued_gen)) = self.pending_cluster_jump else {
            return false;
        };
        // Wait until a render pass has published rows after we queued the jump.
        if self.cluster_rows_generation.get() <= queued_gen {
            return false;
        }

        let target = {
            let maps = self.cursor_maps.borrow();
            match kind {
                PendingClusterJump::First => maps.cluster_rows.first().copied(),
                PendingClusterJump::Last => maps.cluster_rows.last().copied(),
            }
        };

        self.pending_cluster_jump = None;
        if let Some(target) = target {
            self.diff_cursor = target;
        } else {
            // File has no significant clusters — stay at the top.
            self.diff_cursor = 0;
        }
        self.clamp_diff_scroll();
        true
    }

    pub(super) fn move_file_list(&mut self, movement: super::list_nav::ListMove) {
        use super::list_nav::ListMove;
        match movement {
            ListMove::By(delta) => self.file_list_move(delta as i32),
            ListMove::First | ListMove::Last => {
                let nav = self.file_list_nav_items();
                let item = if movement == ListMove::First {
                    nav.first()
                } else {
                    nav.last()
                };
                if let Some(item) = item {
                    self.apply_nav_selection(item);
                }
            }
        }
    }

    pub(super) fn file_list_move(&mut self, delta: i32) {
        let nav = self.file_list_nav_items();
        if nav.is_empty() {
            return;
        }
        let current = self.current_nav_item();
        let pos = nav.iter().position(|item| *item == current);
        let new_pos = match pos {
            Some(p) => {
                let target = p as i32 + delta;
                target.clamp(0, nav.len() as i32 - 1) as usize
            }
            None => {
                if delta > 0 {
                    0
                } else {
                    nav.len() - 1
                }
            }
        };
        self.apply_nav_selection(&nav[new_pos]);
        if let FileListNavItem::File(idx) = &nav[new_pos] {
            self.request_bg_annotation(*idx);
        }
    }

    fn read_expanded_context_lines(
        &self,
        file_path: &str,
        range: &rui_core::pipeline::context::ExpandedContextRange,
    ) -> Option<Vec<String>> {
        if let Some(ref wt) = self.worktree_path {
            Some(local::read_file_lines(
                wt,
                file_path,
                range.new_start,
                range.count,
            ))
        } else {
            self.base_sha.as_ref().map(|sha| {
                local::git_show_lines(
                    &self.local_repo.root,
                    sha,
                    file_path,
                    range.old_start,
                    range.count,
                )
            })
        }
    }

    fn try_expand_context_target(
        &self,
        file_path: &str,
        hunks: &[DiffHunk],
        target: ContextExpandTarget,
    ) -> ExpandTargetResult {
        if target.hunk_idx >= hunks.len() {
            return ExpandTargetResult::NoGap;
        }
        let key = (self.diff_file_index, target);
        let current_len = self.expanded_ranges.get(&key).map_or(0, Vec::len);

        let range = match target.direction {
            ContextExpandDirection::Above => {
                let Some(full_range) = expanded_context_range(hunks, target.hunk_idx) else {
                    return ExpandTargetResult::NoGap;
                };
                let opposite_len = if target.hunk_idx > 0 {
                    self.expanded_ranges
                        .get(&(
                            self.diff_file_index,
                            ContextExpandTarget::below(target.hunk_idx - 1),
                        ))
                        .map_or(0, Vec::len)
                } else {
                    0
                };
                let max_count = full_range.count.saturating_sub(opposite_len);
                if current_len >= max_count {
                    return ExpandTargetResult::AlreadyFullyExpanded;
                }
                let next_count = (current_len + EXPANDED_CONTEXT_STEP).min(max_count);
                let Some(range) = expanded_context_window(hunks, target.hunk_idx, next_count)
                else {
                    return ExpandTargetResult::NoGap;
                };
                range
            }
            ContextExpandDirection::Below => {
                if target.hunk_idx + 1 < hunks.len() {
                    let Some(full_range) = expanded_context_range(hunks, target.hunk_idx + 1)
                    else {
                        return ExpandTargetResult::NoGap;
                    };
                    let opposite_len = self
                        .expanded_ranges
                        .get(&(
                            self.diff_file_index,
                            ContextExpandTarget::above(target.hunk_idx + 1),
                        ))
                        .map_or(0, Vec::len);
                    let max_count = full_range.count.saturating_sub(opposite_len);
                    if current_len >= max_count {
                        return ExpandTargetResult::AlreadyFullyExpanded;
                    }
                    let next_count = (current_len + EXPANDED_CONTEXT_STEP).min(max_count);
                    let Some(range) = below_context_window(hunks, target.hunk_idx, next_count)
                    else {
                        return ExpandTargetResult::NoGap;
                    };
                    range
                } else {
                    let next_count = current_len + EXPANDED_CONTEXT_STEP;
                    let Some(range) = below_context_window(hunks, target.hunk_idx, next_count)
                    else {
                        return ExpandTargetResult::NoGap;
                    };
                    range
                }
            }
        };

        let Some(lines) = self.read_expanded_context_lines(file_path, &range) else {
            return ExpandTargetResult::NoSource;
        };
        if lines.is_empty() {
            return ExpandTargetResult::NoGap;
        }
        if lines.len() <= current_len {
            return ExpandTargetResult::AlreadyFullyExpanded;
        }
        let lines = lines
            .into_iter()
            .map(|line| crate::types::replace_tabs(&line))
            .collect();
        ExpandTargetResult::Expanded(target, lines)
    }

    fn resolve_context_target_from_hunk_map(&self) -> Option<ContextExpandTarget> {
        let maps = self.cursor_maps.borrow();
        let map = &maps.hunk_header;
        map.get(&self.diff_cursor)
            .copied()
            .or_else(|| {
                map.iter()
                    .filter(|&(&cursor_idx, _)| cursor_idx <= self.diff_cursor)
                    .max_by_key(|&(&cursor_idx, _)| cursor_idx)
                    .map(|(_, &hunk_idx)| hunk_idx)
            })
            .map(ContextExpandTarget::above)
    }

    pub(super) fn toggle_expand_context(&mut self) {
        let Some(file) = self.diff_files().get(self.diff_file_index) else {
            return;
        };
        let file_path = file.path.clone();
        let hunks = self.effective_hunks(&file.hunks);

        let (target, allow_opposite_fallback) =
            if let Some(target) = self.expanded_context_target_at_cursor() {
                (target, false)
            } else if let Some(target) = self
                .context_expand_target_at_cursor()
                .or_else(|| self.resolve_context_target_from_hunk_map())
            {
                (target, true)
            } else {
                self.flash_message = Some((
                    "Cursor is not on a hunk header".to_string(),
                    self.tick_count + 25,
                ));
                return;
            };

        let result = match self.try_expand_context_target(&file_path, &hunks, target) {
            ExpandTargetResult::NoGap if allow_opposite_fallback => {
                self.try_expand_context_target(&file_path, &hunks, target.opposite())
            }
            other => other,
        };

        match result {
            ExpandTargetResult::Expanded(target, lines) => {
                self.expanded_ranges
                    .insert((self.diff_file_index, target), lines);
                self.versions.bump_comments();
            }
            ExpandTargetResult::NoSource => {
                self.flash_message = Some((
                    "No local checkout or base SHA available".to_string(),
                    self.tick_count + 25,
                ));
            }
            ExpandTargetResult::NoGap | ExpandTargetResult::AlreadyFullyExpanded => {
                self.flash_message = Some((
                    "No hidden lines to expand".to_string(),
                    self.tick_count + 25,
                ));
            }
        }
    }

    pub(super) fn collapse_context(&mut self) {
        if self.diff_files.is_empty() || self.diff_file_index >= self.diff_files.len() {
            return;
        }

        if let Some(target) = self.expanded_context_target_at_cursor() {
            let key = (self.diff_file_index, target);
            if self.expanded_ranges.remove(&key).is_some() {
                self.versions.bump_comments();
                return;
            }
        }

        if let Some(target) = self
            .context_expand_target_at_cursor()
            .or_else(|| self.resolve_context_target_from_hunk_map())
        {
            for candidate in [target, target.opposite()] {
                let key = (self.diff_file_index, candidate);
                if self.expanded_ranges.remove(&key).is_some() {
                    self.versions.bump_comments();
                    return;
                }
            }
        }

        let file_idx = self.diff_file_index;
        let keys_to_try: Vec<(usize, ContextExpandTarget)> = self
            .expanded_ranges
            .keys()
            .filter(|(fi, _)| *fi == file_idx)
            .copied()
            .collect();

        if let Some(key) = keys_to_try.first() {
            self.expanded_ranges.remove(key);
            self.versions.bump_comments();
        }
    }
}

enum ExpandTargetResult {
    Expanded(ContextExpandTarget, Vec<String>),
    AlreadyFullyExpanded,
    NoGap,
    NoSource,
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn file_list_nav_items_uses_active_commit_diff_files() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        app.diff_files = vec![
            DiffFile::from_status("src/a.rs", "modified"),
            DiffFile::from_status("src/b.rs", "modified"),
            DiffFile::from_status("src/c.rs", "modified"),
            DiffFile::from_status("src/d.rs", "modified"),
        ];
        app.commit_diff_files = Some(vec![
            DiffFile::from_status("src/a.rs", "modified"),
            DiffFile::from_status("src/b.rs", "modified"),
            DiffFile::from_status("src/c.rs", "modified"),
            DiffFile::from_status("src/d.rs", "modified"),
            DiffFile::from_status("src/e.rs", "modified"),
        ]);
        app.versions.bump_files();

        let nav = app.file_list_nav_items();

        assert_eq!(nav.len(), 5);
        assert!(matches!(nav.last(), Some(FileListNavItem::File(4))));
    }

    #[test]
    fn category_file_list_nav_items_does_not_select_directory_headers() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        app.diff_files = vec![
            DiffFile::from_status("app/main.rs", "modified"),
            DiffFile::from_status("app/main_test.rs", "modified"),
            DiffFile::from_status("docs/review.md", "modified"),
        ];
        app.file_list_view_mode = FileListViewMode::Categories;
        app.versions.bump_files();

        let nav = app.file_list_nav_items();
        assert!(
            nav.iter()
                .all(|item| !matches!(item, FileListNavItem::Directory(_))),
            "category directory headers must remain display-only: {nav:?}"
        );
        assert_eq!(
            nav.iter()
                .filter_map(|item| match item {
                    FileListNavItem::File(index) => Some(*index),
                    _ => None,
                })
                .collect::<Vec<_>>(),
            vec![0, 1, 2]
        );
    }

    #[test]
    fn category_file_list_navigation_projects_the_shared_layout() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        app.set_diff_files_for_test(vec![
            DiffFile::from_status("app/main.rs", "modified"),
            DiffFile::from_status("app/main_test.rs", "modified"),
            DiffFile::from_status("docs/review.md", "modified"),
        ]);
        app.file_list_view_mode = FileListViewMode::Categories;
        app.collapsed_dirs.insert("app".to_string());
        app.versions.bump_collapsed();

        let layout = app.file_list_layout();
        let layout_files = layout
            .iter()
            .filter_map(|item| match item {
                crate::types::FileListLayoutItem::File(index) => Some(*index),
                crate::types::FileListLayoutItem::Category(_)
                | crate::types::FileListLayoutItem::Language(_)
                | crate::types::FileListLayoutItem::Directory { .. } => None,
            })
            .collect::<Vec<_>>();
        let nav = app.file_list_nav_items();
        let nav_files = nav
            .iter()
            .filter_map(|item| match item {
                FileListNavItem::File(index) => Some(*index),
                _ => None,
            })
            .collect::<Vec<_>>();

        assert_eq!(layout_files, nav_files);
        assert_eq!(
            nav.iter()
                .filter_map(|item| match item {
                    FileListNavItem::Directory(path) => Some(path.as_str()),
                    _ => None,
                })
                .collect::<Vec<_>>(),
            vec!["app"]
        );
    }

    #[test]
    fn category_file_list_groups_files_with_display_only_language_headers() {
        use crate::types::FileListLayoutItem;

        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        app.set_diff_files_for_test(vec![
            DiffFile::from_status("src/main.rs", "modified"),
            DiffFile::from_status("web/index.ts", "modified"),
        ]);
        app.file_sort_key = FileSortKey::Path;
        app.file_list_view_mode = FileListViewMode::Categories;

        assert_eq!(
            app.file_list_layout(),
            vec![
                FileListLayoutItem::Category(ReviewFileCategory::Implementation),
                FileListLayoutItem::Language("Rust"),
                FileListLayoutItem::Directory {
                    path: "src".to_string(),
                    collapsed: false,
                    category: Some(ReviewFileCategory::Implementation),
                },
                FileListLayoutItem::File(0),
                FileListLayoutItem::Language("TypeScript"),
                FileListLayoutItem::Directory {
                    path: "web".to_string(),
                    collapsed: false,
                    category: Some(ReviewFileCategory::Implementation),
                },
                FileListLayoutItem::File(1),
            ]
        );
        assert_eq!(
            app.file_list_nav_items(),
            vec![FileListNavItem::File(0), FileListNavItem::File(1)]
        );
    }

    #[test]
    fn flat_file_list_keeps_collapsed_directories_in_layout_order() {
        use crate::types::FileListLayoutItem;

        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        app.set_diff_files_for_test(vec![
            DiffFile::from_status("src/a.rs", "modified"),
            DiffFile::from_status("tests/b.rs", "modified"),
            DiffFile::from_status("docs/c.md", "modified"),
        ]);
        app.file_sort_key = FileSortKey::Path;
        app.file_list_view_mode = FileListViewMode::Flat;
        app.collapsed_dirs
            .extend(["src".to_string(), "docs".to_string()]);
        app.versions.bump_collapsed();

        assert_eq!(
            app.file_list_layout(),
            vec![
                FileListLayoutItem::Directory {
                    path: "docs".to_string(),
                    collapsed: true,
                    category: None,
                },
                FileListLayoutItem::Directory {
                    path: "src".to_string(),
                    collapsed: true,
                    category: None,
                },
                FileListLayoutItem::Directory {
                    path: "tests".to_string(),
                    collapsed: false,
                    category: None,
                },
                FileListLayoutItem::File(1),
            ]
        );
        assert_eq!(
            app.file_list_nav_items(),
            vec![
                FileListNavItem::Directory("docs".to_string()),
                FileListNavItem::Directory("src".to_string()),
                FileListNavItem::Directory("tests".to_string()),
                FileListNavItem::File(1),
            ]
        );
    }

    #[test]
    fn toggle_expand_context_uses_nearest_previous_hunk_header() {
        let dir = tempfile::tempdir().unwrap();
        let src_dir = dir.path().join("src");
        fs::create_dir_all(&src_dir).unwrap();
        fs::write(
            src_dir.join("sample.rs"),
            [
                "line1", "line2", "line3", "line4", "line5", "line6", "line7", "line8", "line9",
                "line10",
            ]
            .join("\n"),
        )
        .unwrap();

        let mut app = App::new_test(crate::local::LocalRepo {
            root: dir.path().to_path_buf(),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        app.worktree_path = Some(dir.path().to_path_buf());
        app.diff_files = vec![DiffFile::from_patch(
            "src/sample.rs",
            "@@ -1,1 +1,1 @@\n line1\n@@ -10,1 +10,1 @@\n line10",
            "modified",
        )];
        app.diff_cursor = 4;
        app.set_hunk_header_cursor_map(HashMap::from([(0, 0), (3, 1)]));

        app.toggle_expand_context();

        assert_eq!(
            app.expanded_ranges.get(&(0, ContextExpandTarget::above(1))),
            Some(&vec![
                "line2".to_string(),
                "line3".to_string(),
                "line4".to_string(),
                "line5".to_string(),
                "line6".to_string(),
                "line7".to_string(),
                "line8".to_string(),
                "line9".to_string(),
            ])
        );
        assert!(app.flash_message.is_none());
    }

    #[test]
    fn toggle_expand_context_uses_the_upcoming_hunk_from_a_cluster_header() {
        let dir = tempfile::tempdir().unwrap();
        let src_dir = dir.path().join("src");
        fs::create_dir_all(&src_dir).unwrap();
        fs::write(
            src_dir.join("sample.rs"),
            (1..=20)
                .map(|line| format!("line{line}"))
                .collect::<Vec<_>>()
                .join("\n"),
        )
        .unwrap();

        let mut app = App::new_test(crate::local::LocalRepo {
            root: dir.path().to_path_buf(),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        app.worktree_path = Some(dir.path().to_path_buf());
        app.diff_files = vec![DiffFile::from_patch(
            "src/sample.rs",
            "@@ -1,1 +1,1 @@\n line1\n@@ -20,1 +20,1 @@\n line20",
            "modified",
        )];
        app.diff_cursor = 2;
        // The cluster header preceding the second hunk maps to that upcoming hunk.
        app.set_hunk_header_cursor_map(HashMap::from([(0, 0), (2, 1), (3, 1)]));

        app.toggle_expand_context();

        assert_eq!(
            app.expanded_ranges
                .get(&(0, ContextExpandTarget::above(1)))
                .unwrap()
                .len(),
            10
        );
        assert!(app.flash_message.is_none());
    }

    #[test]
    fn toggle_expand_context_grows_in_steps_until_full_range() {
        let dir = tempfile::tempdir().unwrap();
        let src_dir = dir.path().join("src");
        fs::create_dir_all(&src_dir).unwrap();
        fs::write(
            src_dir.join("sample.rs"),
            (1..=30)
                .map(|line| format!("line{line}"))
                .collect::<Vec<_>>()
                .join("\n"),
        )
        .unwrap();

        let mut app = App::new_test(crate::local::LocalRepo {
            root: dir.path().to_path_buf(),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        app.worktree_path = Some(dir.path().to_path_buf());
        app.diff_files = vec![DiffFile::from_patch(
            "src/sample.rs",
            "@@ -1,1 +1,1 @@\n line1\n@@ -25,1 +25,1 @@\n line25",
            "modified",
        )];
        app.set_hunk_header_cursor_map(HashMap::from([(0, 0), (3, 1)]));
        app.diff_cursor = 3;

        let above_1 = (0, ContextExpandTarget::above(1));
        app.toggle_expand_context();
        assert_eq!(app.expanded_ranges.get(&above_1).unwrap().len(), 10);
        assert_eq!(
            app.expanded_ranges.get(&above_1).unwrap().first().unwrap(),
            "line15"
        );

        app.toggle_expand_context();
        assert_eq!(app.expanded_ranges.get(&above_1).unwrap().len(), 20);
        assert_eq!(
            app.expanded_ranges.get(&above_1).unwrap().first().unwrap(),
            "line5"
        );

        app.toggle_expand_context();
        assert_eq!(app.expanded_ranges.get(&above_1).unwrap().len(), 23);
        assert_eq!(
            app.expanded_ranges.get(&above_1).unwrap().first().unwrap(),
            "line2"
        );
    }

    #[test]
    fn toggle_expand_context_uses_expanded_row_cursor_mapping() {
        let dir = tempfile::tempdir().unwrap();
        let src_dir = dir.path().join("src");
        fs::create_dir_all(&src_dir).unwrap();
        fs::write(
            src_dir.join("sample.rs"),
            (1..=30)
                .map(|line| format!("line{line}"))
                .collect::<Vec<_>>()
                .join("\n"),
        )
        .unwrap();

        let mut app = App::new_test(crate::local::LocalRepo {
            root: dir.path().to_path_buf(),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        app.worktree_path = Some(dir.path().to_path_buf());
        app.diff_files = vec![DiffFile::from_patch(
            "src/sample.rs",
            "@@ -1,1 +1,1 @@\n line1\n@@ -25,1 +25,1 @@\n line25",
            "modified",
        )];
        let above_1 = (0, ContextExpandTarget::above(1));
        app.expanded_ranges.insert(
            above_1,
            (15..=24).map(|line| format!("line{line}")).collect(),
        );
        app.set_expanded_context_cursor_map(HashMap::from([(4, ContextExpandTarget::above(1))]));
        app.diff_cursor = 4;

        app.toggle_expand_context();

        assert_eq!(app.expanded_ranges.get(&above_1).unwrap().len(), 20);
        assert_eq!(
            app.expanded_ranges.get(&above_1).unwrap().first().unwrap(),
            "line5"
        );
    }

    #[test]
    fn toggle_expand_context_expands_tail_after_last_hunk() {
        let dir = tempfile::tempdir().unwrap();
        let src_dir = dir.path().join("src");
        fs::create_dir_all(&src_dir).unwrap();
        fs::write(
            src_dir.join("sample.rs"),
            (1..=15)
                .map(|line| format!("line{line}"))
                .collect::<Vec<_>>()
                .join("\n"),
        )
        .unwrap();

        let mut app = App::new_test(crate::local::LocalRepo {
            root: dir.path().to_path_buf(),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        app.worktree_path = Some(dir.path().to_path_buf());
        app.diff_files = vec![DiffFile::from_patch(
            "src/sample.rs",
            "@@ -1,2 +1,2 @@\n line1\n-old2\n+line2",
            "modified",
        )];
        app.set_hunk_header_cursor_map(HashMap::from([(0, 0), (1, 0)]));
        app.diff_cursor = 1;

        let tail_key = (0, ContextExpandTarget::below(0));
        app.toggle_expand_context();
        assert_eq!(app.expanded_ranges.get(&tail_key).unwrap().len(), 10);
        assert_eq!(
            app.expanded_ranges.get(&tail_key).unwrap().first().unwrap(),
            "line3"
        );

        app.set_expanded_context_cursor_map(HashMap::from([(5, ContextExpandTarget::below(0))]));
        app.diff_cursor = 5;
        app.toggle_expand_context();
        assert_eq!(app.expanded_ranges.get(&tail_key).unwrap().len(), 13);
        assert_eq!(
            app.expanded_ranges.get(&tail_key).unwrap().last().unwrap(),
            "line15"
        );
    }

    #[test]
    fn toggle_expand_context_expands_below_hunk_and_tail_when_cursor_targets_bottom() {
        let dir = tempfile::tempdir().unwrap();
        let src_dir = dir.path().join("src");
        fs::create_dir_all(&src_dir).unwrap();
        fs::write(
            src_dir.join("sample.rs"),
            (1..=80)
                .map(|line| format!("line{line}"))
                .collect::<Vec<_>>()
                .join("\n"),
        )
        .unwrap();

        let mut app = App::new_test(crate::local::LocalRepo {
            root: dir.path().to_path_buf(),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        app.worktree_path = Some(dir.path().to_path_buf());
        app.diff_files = vec![DiffFile::from_patch(
            "src/sample.rs",
            "@@ -20,3 +20,3 @@\n line20\n-old21\n+line21\n line22\n@@ -60,3 +60,3 @@\n line60\n-old61\n+line61\n line62",
            "modified",
        )];
        app.set_context_expand_cursor_map(HashMap::from([
            (1, ContextExpandTarget::above(0)),
            (4, ContextExpandTarget::below(0)),
            (10, ContextExpandTarget::below(1)),
        ]));

        // Cursor at bottom of hunk 0 expands lines 23..=32 below hunk 0 (not above hunk 0).
        app.diff_cursor = 4;
        app.toggle_expand_context();
        assert!(
            !app.expanded_ranges
                .contains_key(&(0, ContextExpandTarget::above(0)))
        );
        let below_0 = app
            .expanded_ranges
            .get(&(0, ContextExpandTarget::below(0)))
            .unwrap();
        assert_eq!(below_0.len(), 10);
        assert_eq!(below_0.first().unwrap(), "line23");
        assert_eq!(below_0.last().unwrap(), "line32");

        // Cursor at bottom of last hunk expands tail 63..=72 even while gap above hunk 1 is unexpanded.
        app.diff_cursor = 10;
        app.toggle_expand_context();
        assert!(
            !app.expanded_ranges
                .contains_key(&(0, ContextExpandTarget::above(1)))
        );
        let below_1 = app
            .expanded_ranges
            .get(&(0, ContextExpandTarget::below(1)))
            .unwrap();
        assert_eq!(below_1.len(), 10);
        assert_eq!(below_1.first().unwrap(), "line63");
        assert_eq!(below_1.last().unwrap(), "line72");

        // Cursor at top of hunk 0 expands lines 10..=19 above hunk 0 independently.
        app.diff_cursor = 1;
        app.toggle_expand_context();
        let above_0 = app
            .expanded_ranges
            .get(&(0, ContextExpandTarget::above(0)))
            .unwrap();
        assert_eq!(above_0.len(), 10);
        assert_eq!(above_0.first().unwrap(), "line10");
        assert_eq!(above_0.last().unwrap(), "line19");
    }

    #[test]
    fn toggle_expand_context_stops_before_overlapping_opposite_side_of_gap() {
        let dir = tempfile::tempdir().unwrap();
        let src_dir = dir.path().join("src");
        fs::create_dir_all(&src_dir).unwrap();
        fs::write(
            src_dir.join("sample.rs"),
            (1..=30)
                .map(|line| format!("line{line}"))
                .collect::<Vec<_>>()
                .join("\n"),
        )
        .unwrap();

        let mut app = App::new_test(crate::local::LocalRepo {
            root: dir.path().to_path_buf(),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        app.worktree_path = Some(dir.path().to_path_buf());
        app.diff_files = vec![DiffFile::from_patch(
            "src/sample.rs",
            "@@ -1,1 +1,1 @@\n line1\n@@ -27,1 +27,1 @@\n line27",
            "modified",
        )];
        app.set_context_expand_cursor_map(HashMap::from([
            (2, ContextExpandTarget::below(0)),
            (3, ContextExpandTarget::above(1)),
        ]));

        // Gap is lines 2..=26 (25 lines). Expand 10 from below hunk 0 -> 2..=11.
        app.diff_cursor = 2;
        app.toggle_expand_context();
        assert_eq!(
            app.expanded_ranges
                .get(&(0, ContextExpandTarget::below(0)))
                .unwrap()
                .len(),
            10
        );

        // Expand 10 from above hunk 1 -> 17..=26.
        app.diff_cursor = 3;
        app.toggle_expand_context();
        let above_1 = app
            .expanded_ranges
            .get(&(0, ContextExpandTarget::above(1)))
            .unwrap();
        assert_eq!(above_1.len(), 10);
        assert_eq!(above_1.first().unwrap(), "line17");

        // Expanding below hunk 0 again only takes the remaining 5 lines (12..=16), no overlap.
        app.diff_cursor = 2;
        app.toggle_expand_context();
        let below_0 = app
            .expanded_ranges
            .get(&(0, ContextExpandTarget::below(0)))
            .unwrap();
        assert_eq!(below_0.len(), 15);
        assert_eq!(below_0.first().unwrap(), "line2");
        assert_eq!(below_0.last().unwrap(), "line16");

        // Gap is now completely covered; expanding above hunk 1 flashes no hidden lines.
        app.diff_cursor = 3;
        app.toggle_expand_context();
        assert_eq!(
            app.flash_message.as_ref().map(|(msg, _)| msg.as_str()),
            Some("No hidden lines to expand")
        );
    }

    #[test]
    fn collapse_context_targets_direction_at_cursor() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        app.diff_files = vec![DiffFile::from_patch(
            "src/sample.rs",
            "@@ -20,2 +20,2 @@\n line20\n line21",
            "modified",
        )];
        app.expanded_ranges.insert(
            (0, ContextExpandTarget::above(0)),
            vec!["line19".to_string()],
        );
        app.expanded_ranges.insert(
            (0, ContextExpandTarget::below(0)),
            vec!["line22".to_string()],
        );
        app.set_context_expand_cursor_map(HashMap::from([
            (1, ContextExpandTarget::above(0)),
            (2, ContextExpandTarget::below(0)),
        ]));

        app.diff_cursor = 2;
        app.collapse_context();
        assert!(
            !app.expanded_ranges
                .contains_key(&(0, ContextExpandTarget::below(0)))
        );
        assert!(
            app.expanded_ranges
                .contains_key(&(0, ContextExpandTarget::above(0)))
        );

        app.diff_cursor = 1;
        app.collapse_context();
        assert!(app.expanded_ranges.is_empty());
    }

    #[test]
    fn toggle_expand_context_replaces_tabs_with_spaces() {
        let dir = tempfile::tempdir().unwrap();
        let src_dir = dir.path().join("src");
        fs::create_dir_all(&src_dir).unwrap();
        fs::write(
            src_dir.join("driver.go"),
            [
                "package driver",
                "\t\tdriver, err := repo.GetDriver(ctx)",
                "\t\tif err != nil {",
                "\t\t\treturn nil, err",
                "\t\t}",
                "func tail() {}",
            ]
            .join("\n"),
        )
        .unwrap();

        let mut app = App::new_test(crate::local::LocalRepo {
            root: dir.path().to_path_buf(),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        app.worktree_path = Some(dir.path().to_path_buf());
        app.diff_files = vec![DiffFile::from_patch(
            "src/driver.go",
            "@@ -1,1 +1,1 @@\n package driver\n@@ -6,1 +6,1 @@\n func tail() {}",
            "modified",
        )];
        app.set_hunk_header_cursor_map(HashMap::from([(0, 0), (3, 1)]));
        app.diff_cursor = 3;

        app.toggle_expand_context();

        assert_eq!(
            app.expanded_ranges.get(&(0, ContextExpandTarget::above(1))),
            Some(&vec![
                "        driver, err := repo.GetDriver(ctx)".to_string(),
                "        if err != nil {".to_string(),
                "            return nil, err".to_string(),
                "        }".to_string(),
            ])
        );
    }

    #[test]
    fn resolve_pending_moved_jump_uses_target_file_cursor_map() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        app.diff_files = vec![
            DiffFile::from_status("src/a.rs", "modified"),
            DiffFile::from_status("src/b.rs", "modified"),
        ];
        app.diff_file_index = 1;
        app.pending_moved_jump = Some(MovedJumpTarget {
            file_index: 1,
            diff_idx: 42,
        });
        app.set_diff_line_cursor_map(HashMap::from([(42, 9)]));

        assert!(app.resolve_pending_moved_jump());
        assert_eq!(app.diff_cursor, 9);
        assert_eq!(app.pending_moved_jump, None);
    }

    #[test]
    fn resolve_pending_fold_anchor_keeps_its_viewport_row() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        app.diff_files = vec![DiffFile::from_patch(
            "src/lib.rs",
            "@@ -1,1 +1,1 @@\n-old\n+new",
            "modified",
        )];
        app.diff_view_mode = DiffViewMode::SideBySide;
        app.set_cached_sbs_total(100);
        app.diff_cursor = 12;
        app.diff_scroll = 7;
        app.pending_fold_anchor = Some(PendingFoldAnchor {
            file_index: 0,
            diff_idx: 24,
            viewport_row: 5,
            queued_generation: app.cluster_rows_generation.get(),
        });
        app.set_diff_line_cursor_map(HashMap::from([(24, 31)]));
        app.set_cluster_cursor_rows(Vec::new());

        assert!(app.resolve_pending_fold_anchor());
        assert_eq!(app.diff_cursor, 31);
        assert_eq!(app.diff_scroll, 26);
        assert_eq!(app.pending_fold_anchor, None);
    }

    #[test]
    fn unresolved_fold_anchor_expires_after_the_expansion_render() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        app.pending_fold_anchor = Some(PendingFoldAnchor {
            file_index: 0,
            diff_idx: 24,
            viewport_row: 5,
            queued_generation: app.cluster_rows_generation.get(),
        });
        app.set_cluster_cursor_rows(Vec::new());

        assert!(!app.resolve_pending_fold_anchor());
        assert_eq!(app.pending_fold_anchor, None);
    }

    #[test]
    fn jump_to_next_cluster_moves_to_next_cluster_start() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        app.diff_files = vec![DiffFile::from_patch(
            "src/lib.rs",
            "@@ -1,1 +1,1 @@\n-old_value\n+new_value",
            "modified",
        )];
        app.diff_view_mode = DiffViewMode::SideBySide;
        app.set_cached_sbs_total(12);
        app.diff_cursor = 2;
        app.set_cluster_cursor_rows(vec![1, 5, 9]);

        assert!(app.jump_to_next_cluster());
        assert_eq!(app.diff_cursor, 5);
    }

    #[test]
    fn jump_to_prev_cluster_moves_to_previous_cluster_start() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        app.diff_files = vec![DiffFile::from_patch(
            "src/lib.rs",
            "@@ -1,1 +1,1 @@\n-old_value\n+new_value",
            "modified",
        )];
        app.diff_view_mode = DiffViewMode::SideBySide;
        app.set_cached_sbs_total(12);
        app.diff_cursor = 7;
        app.set_cluster_cursor_rows(vec![1, 5, 9]);

        assert!(app.jump_to_prev_cluster());
        assert_eq!(app.diff_cursor, 5);
    }

    #[test]
    fn jump_to_next_cluster_crosses_to_next_file() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        app.diff_files = vec![
            DiffFile::from_status("src/a.rs", "modified"),
            DiffFile::from_status("src/b.rs", "modified"),
        ];
        app.diff_file_index = 0;
        app.diff_view_mode = DiffViewMode::SideBySide;
        app.set_cached_sbs_total(12);
        app.diff_cursor = 9;
        app.set_cluster_cursor_rows(vec![1, 5, 9]);

        let gen_before = app.cluster_rows_generation.get();
        assert!(app.jump_to_next_cluster());
        assert_eq!(app.diff_file_index, 1);
        assert_eq!(
            app.pending_cluster_jump,
            Some((PendingClusterJump::First, gen_before))
        );
    }

    #[test]
    fn jump_to_prev_cluster_crosses_to_previous_file() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        app.diff_files = vec![
            DiffFile::from_status("src/a.rs", "modified"),
            DiffFile::from_status("src/b.rs", "modified"),
        ];
        app.diff_file_index = 1;
        app.diff_view_mode = DiffViewMode::SideBySide;
        app.set_cached_sbs_total(12);
        app.diff_cursor = 1;
        app.set_cluster_cursor_rows(vec![1, 5, 9]);

        let gen_before = app.cluster_rows_generation.get();
        assert!(app.jump_to_prev_cluster());
        assert_eq!(app.diff_file_index, 0);
        assert_eq!(
            app.pending_cluster_jump,
            Some((PendingClusterJump::Last, gen_before))
        );
    }

    #[test]
    fn resolve_pending_cluster_jump_lands_on_first_cluster() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        app.diff_files = vec![DiffFile::from_patch(
            "src/b.rs",
            "@@ -1,1 +1,1 @@\n-old_value\n+new_value",
            "modified",
        )];
        app.diff_file_index = 0;
        app.diff_view_mode = DiffViewMode::SideBySide;
        app.set_cached_sbs_total(12);
        let queued_gen = app.cluster_rows_generation.get();
        app.pending_cluster_jump = Some((PendingClusterJump::First, queued_gen));
        // Simulate a render publishing rows after the jump was queued.
        app.set_cluster_cursor_rows(vec![2, 8]);

        assert!(app.resolve_pending_cluster_jump());
        assert_eq!(app.diff_cursor, 2);
        assert_eq!(app.pending_cluster_jump, None);
    }

    #[test]
    fn resolve_pending_cluster_jump_waits_for_render() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        let queued_gen = app.cluster_rows_generation.get();
        app.pending_cluster_jump = Some((PendingClusterJump::First, queued_gen));

        assert!(!app.resolve_pending_cluster_jump());
        assert!(app.pending_cluster_jump.is_some());
    }
}
