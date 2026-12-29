use super::*;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PreviewCodeLine {
    pub(crate) is_target: bool,
    pub(crate) sign: char,
    pub(crate) line_no: u64,
    pub(crate) content: String,
}

impl PreviewCodeLine {
    #[cfg(test)]
    pub(crate) fn format_plain(self) -> String {
        let marker = if self.is_target { '›' } else { ' ' };
        format!("{marker}{} {:>4} {}", self.sign, self.line_no, self.content)
    }

    pub(crate) fn prefix(&self) -> String {
        let marker = if self.is_target { '›' } else { ' ' };
        format!("{marker}{} {:>4} ", self.sign, self.line_no)
    }
}

impl App {
    pub(super) fn start_operation(&mut self, operation: ActiveOperation) {
        if operation.is_local_checkout() {
            self.operation_progress
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clear();
            self.local_checkout_operation = Some(operation);
        } else {
            if !self.local_checkout_loading() {
                self.operation_progress
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .clear();
            }
            self.active_operation = Some(operation);
        }
    }

    pub(super) fn finish_local_checkout_operation(&mut self) {
        self.local_checkout_operation = None;
    }

    pub(super) fn clear_orphaned_local_checkout_operation(&mut self, task_exists: bool) -> bool {
        if task_exists || !self.local_checkout_loading() {
            return false;
        }
        self.finish_local_checkout_operation();
        self.local_checkout_pr = None;
        true
    }

    pub(super) fn finish_local_reload_operation(&mut self) {
        if self.active_operation == Some(ActiveOperation::RefreshingLocalChanges) {
            self.active_operation = None;
        }
    }

    pub fn comment_editing(&self) -> bool {
        self.comment_editing
    }

    pub fn comment_text(&self) -> String {
        textarea_text(&self.comment)
    }

    pub fn comment_cursor(&self) -> (usize, usize) {
        self.comment.cursor()
    }

    pub fn comment_target(&self) -> &CommentTarget {
        &self.comment_target
    }

    pub fn reply_source_comment(&self) -> Option<(&str, &str, &str)> {
        let CommentTarget::Reply { comment_id } = &self.comment_target else {
            return None;
        };
        let thread = self.find_thread_by_comment_id(*comment_id)?;
        let comment = thread.comments.first()?;
        Some((&comment.author, &comment.created_at, &comment.body))
    }

    pub(crate) fn blocking_operation(&self) -> Option<ActiveOperation> {
        self.local_checkout_operation
            .filter(|operation| operation.blocks_input())
    }

    pub(crate) fn background_operation(&self) -> Option<ActiveOperation> {
        self.active_operation
            .or(self.local_checkout_operation)
            .filter(|operation| !operation.blocks_input())
    }

    pub fn local_checkout_loading(&self) -> bool {
        self.local_checkout_operation.is_some()
    }

    pub(super) fn local_checkout_for_current_pr_loading(&self) -> bool {
        matches!(
            self.local_checkout_operation,
            Some(ActiveOperation::PreparingWorktree | ActiveOperation::LoadingWorktreeDiff)
        ) && self
            .local_checkout_pr
            .as_ref()
            .is_some_and(|key| self.is_current_pr(key))
    }

    pub fn operation_progress(&self) -> String {
        self.operation_progress
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub fn merge_posts_comment(&self) -> bool {
        self.merge_popup_posts_comment
    }

    pub fn review_mode(&self) -> bool {
        self.review.reviewing
    }

    pub fn pending_review_comments(&self) -> &[PendingReviewComment] {
        &self.review.pending_comments
    }

    pub fn submit_popup(&self) -> bool {
        self.submit_popup
    }

    pub fn submit_body(&self) -> String {
        textarea_text(&self.submit)
    }

    pub fn submit_body_cursor(&self) -> (usize, usize) {
        self.submit.cursor()
    }

    pub fn submit_event(&self) -> ReviewEvent {
        self.submit_event
    }

    pub fn submit_focus(&self) -> SubmitFocus {
        self.submit_focus
    }

    pub fn help_open(&self) -> bool {
        self.help_open
    }

    pub(crate) fn task_log_open(&self) -> bool {
        self.task_log_open
    }

    pub(crate) fn task_log_follow(&self) -> bool {
        self.task_log_follow
    }

    pub(crate) fn task_log_scroll(&self) -> usize {
        self.task_log_scroll
    }

    pub(crate) fn set_task_log_viewport(&self, rows: usize) {
        self.task_log_viewport.set(rows);
    }

    pub(crate) fn set_task_log_max_scroll(&self, rows: usize) {
        self.task_log_max_scroll.set(rows);
    }

    pub fn help_query(&self) -> &str {
        &self.help_query
    }

    pub fn help_search_editing(&self) -> bool {
        self.help_search_editing
    }

    pub fn help_scroll(&self) -> usize {
        self.help_scroll.get()
    }

    pub(crate) fn set_help_scroll(&self, scroll: usize) {
        self.help_scroll.set(scroll);
    }

    pub fn help_selected(&self) -> usize {
        self.help_selected
    }

    pub(crate) fn help_follow_selection(&self) -> bool {
        self.help_follow_selection.get()
    }

    pub fn help_tab(&self) -> usize {
        self.help_tab
    }

    pub(crate) fn set_help_viewport(&self, rows: usize) {
        self.help_viewport.set(rows);
    }

    pub(crate) fn set_help_max_scroll(&self, rows: usize) {
        self.help_max_scroll.set(rows);
    }

    #[cfg(test)]
    pub(crate) fn set_review_screen_for_test(&mut self, focus: DiffFocus) {
        self.screen = Screen::Review(0);
        self.diff_focus = focus;
    }

    #[cfg(test)]
    pub(crate) fn set_pending_comments_for_test(&mut self, comments: Vec<PendingReviewComment>) {
        self.review.pending_comments = comments;
    }

    #[cfg(test)]
    pub(crate) fn click_target_at(&self, col: u16, row: u16) -> Option<screen_links::ClickTarget> {
        self.screen_links.borrow().click_target_at(col, row)
    }

    pub fn comment_preview(&self) -> bool {
        self.comment_preview
    }

    pub fn mention_active(&self) -> bool {
        self.mention_active
    }

    pub fn mention_candidates(&self) -> &[String] {
        &self.mention_candidates
    }

    pub fn mention_index(&self) -> usize {
        self.mention_index
    }

    pub fn comment_list_open(&self) -> bool {
        self.comment_list_open
    }

    pub fn comment_list_index(&self) -> usize {
        self.comment_list_index
    }

    pub fn comment_list_scroll(&self) -> usize {
        self.comment_list_scroll
    }

    pub fn comment_list_filter(&self) -> CommentListFilter {
        self.comment_list_filter
    }

    pub fn comment_list_sort_key(&self) -> CommentSortKey {
        self.comment_list_sort_key
    }

    pub fn comment_list_sort_dir(&self) -> SortDir {
        self.comment_list_sort_dir
    }

    pub fn is_comments_loading(&self) -> bool {
        !self.local_mode && !self.comments_loaded && (self.diff_loading || self.bg_refreshing)
    }

    pub(crate) fn set_comment_detail_max_scroll(&self, index: usize, max_scroll: usize) {
        self.comment_detail_max_scroll_index.set(index);
        self.comment_detail_max_scroll.set(max_scroll);
    }

    pub(crate) fn cached_comment_detail_max_scroll(&self) -> Option<usize> {
        (self.comment_detail_max_scroll_index.get() == self.comment_list_index)
            .then_some(self.comment_detail_max_scroll.get())
    }

    pub fn discussion_list_h_scroll(&self) -> usize {
        self.discussion_list_h_scroll
    }

    pub(crate) fn discussion_list_scroll(&self) -> usize {
        self.discussion_list_scroll.get()
    }

    pub(crate) fn set_discussion_list_scroll(&self, scroll: usize) {
        self.discussion_list_scroll.set(scroll);
    }

    pub fn discussion_detail_focused(&self) -> bool {
        self.discussion_pane_focus == DiscussionPaneFocus::Detail
    }

    pub fn ci_popup_open(&self) -> bool {
        self.ci_popup_open
    }

    pub fn is_ci_checks_loading(&self) -> bool {
        if !self.ci_popup_open {
            return false;
        }
        let crate::types::Screen::Review(index) = self.screen else {
            return false;
        };
        self.pull_requests
            .get(index)
            .is_some_and(|pr| pr.check_runs.is_empty())
    }

    pub fn ci_popup_index(&self) -> usize {
        self.ci_popup_index
    }

    pub fn ci_search_query(&self) -> &str {
        self.ci_search.query()
    }

    pub fn is_ci_search_editing(&self) -> bool {
        self.ci_search.editing
    }

    pub fn ci_search_cursor(&self) -> usize {
        self.ci_search.cursor_col()
    }

    pub fn visible_ci_check_indices(&self) -> Vec<usize> {
        let query = self.ci_search.query().to_lowercase();
        let crate::types::Screen::Review(index) = self.screen else {
            return Vec::new();
        };
        let Some(pr) = self.pull_requests.get(index) else {
            return Vec::new();
        };
        let mut indices: Vec<usize> = pr
            .check_runs
            .iter()
            .enumerate()
            .filter(|(_, run)| query.is_empty() || run.name.to_lowercase().contains(&query))
            .map(|(index, _)| index)
            .collect();
        indices.sort_by_key(|&index| pr.check_runs[index].sort_priority());
        indices
    }

    pub fn ci_annotation_scroll(&self) -> usize {
        self.ci_detail_end_offset
            .get()
            .map(|offset| self.ci_detail_max_scroll().saturating_sub(offset))
            .or_else(|| self.ci_detail_pending_scroll.get())
            .unwrap_or(self.ci_annotation_scroll)
    }

    pub fn ci_detail_max_scroll(&self) -> usize {
        self.ci_detail_max_scroll.get()
    }

    pub fn cached_ci_detail_max_scroll(&self) -> Option<usize> {
        (self.ci_detail_max_scroll_index.get() == self.ci_popup_index)
            .then(|| self.ci_detail_max_scroll())
    }

    pub fn set_ci_detail_max_scroll(&self, index: usize, max_scroll: usize) {
        self.ci_detail_max_scroll_index.set(index);
        self.ci_detail_max_scroll.set(max_scroll);
        if let Some(offset) = self.ci_detail_end_offset.get() {
            self.ci_detail_end_offset.set(Some(offset.min(max_scroll)));
        }
        if let Some(scroll) = self.ci_detail_pending_scroll.get() {
            self.ci_detail_pending_scroll
                .set(Some(scroll.min(max_scroll)));
        }
    }

    pub(crate) fn popup_list_scroll(&self) -> usize {
        self.popup_list_scroll.get()
    }

    pub(crate) fn set_popup_list_scroll(&self, scroll: usize) {
        self.popup_list_scroll.set(scroll);
    }

    pub(crate) fn set_popup_list_rows(&self, rows: usize) {
        self.popup_list_rows.set(rows);
    }

    pub fn markdown_preview_open(&self) -> bool {
        self.markdown_preview_open
    }

    pub fn markdown_preview_path(&self) -> &str {
        &self.markdown_preview_path
    }

    pub fn markdown_preview_content(&self) -> &str {
        &self.markdown_preview_content
    }

    pub fn markdown_preview_source_label(&self) -> &'static str {
        self.markdown_preview_source.label()
    }

    pub fn markdown_preview_uses_diff_source(&self) -> bool {
        self.markdown_preview_source == super::markdown_preview::MarkdownPreviewSource::Diff
    }

    pub fn global_search_open(&self) -> bool {
        self.global_search_open
    }

    pub fn global_search_index(&self) -> usize {
        self.global_search_index
    }

    pub fn global_search_results(&self) -> &[(usize, usize, String)] {
        &self.global_search_results
    }

    pub fn draft_confirm(&self) -> bool {
        self.draft_confirm
    }

    pub(crate) fn draft_confirm_target(&self) -> Option<&DraftConfirmTarget> {
        self.draft_confirm_target.as_ref()
    }

    pub fn close_confirm(&self) -> bool {
        self.close_confirm
    }

    pub(crate) fn close_confirm_pr(&self) -> Option<&PullRequest> {
        if let Some(target) = &self.close_confirm_target {
            self.pull_requests
                .iter()
                .find(|pr| pr.owner == target.0 && pr.repo == target.1 && pr.number == target.2)
        } else {
            self.pull_requests.get(self.selected_index)
        }
    }

    pub fn background_agent_stop_confirm(&self) -> Option<u64> {
        self.background_agent_stop_target
            .as_ref()
            .map(|(_, number)| *number)
    }

    pub(crate) fn leave_review_confirm(&self) -> Option<LeaveReview> {
        self.leave_review_confirm
    }

    pub fn rerequest_confirm(&self) -> bool {
        self.rerequest_confirm
    }

    pub fn merge_popup(&self) -> bool {
        self.merge_popup
    }

    pub fn merge_body(&self) -> String {
        textarea_text(&self.merge)
    }

    pub fn merge_body_cursor(&self) -> (usize, usize) {
        self.merge.cursor()
    }

    pub fn merge_method(&self) -> MergeMethod {
        self.merge_method
    }

    pub fn merge_focus(&self) -> MergeFocus {
        self.merge_focus
    }

    pub fn url_selector_open(&self) -> bool {
        self.url_selector_open
    }

    pub(crate) fn url_selector_urls(&self) -> &[UrlSelectorItem] {
        &self.url_selector_urls
    }

    pub fn url_selector_index(&self) -> usize {
        self.url_selector_index
    }

    pub fn url_selector_search(&self) -> &str {
        &self.url_selector_search
    }

    pub fn url_selector_searching(&self) -> bool {
        self.url_selector_searching
    }

    pub fn url_selector_visible_indices(&self) -> Vec<usize> {
        let query = self.url_selector_search.to_lowercase();
        self.url_selector_urls
            .iter()
            .enumerate()
            .filter_map(|(index, item)| {
                (query.is_empty()
                    || item.label.to_lowercase().contains(&query)
                    || item.display_value.to_lowercase().contains(&query))
                .then_some(index)
            })
            .collect()
    }

    pub fn definition_selector_open(&self) -> bool {
        self.definition_selector_open
    }

    pub(crate) fn definition_selector_items(&self) -> &[DefinitionCandidate] {
        &self.definition_selector_items
    }

    pub fn definition_selector_index(&self) -> usize {
        self.definition_selector_index
    }

    pub fn reference_selector_open(&self) -> bool {
        self.reference_selector_open
    }

    pub(crate) fn reference_selector_items(&self) -> &[ReferenceCandidate] {
        &self.reference_selector_items
    }

    pub fn reference_selector_index(&self) -> usize {
        self.reference_selector_index
    }

    #[cfg(test)]
    pub(crate) fn related_preview_lines(
        &self,
        target: MovedJumpTarget,
        radius: usize,
    ) -> Vec<String> {
        self.diff_preview_code_lines(target, radius)
            .into_iter()
            .map(PreviewCodeLine::format_plain)
            .collect()
    }

    pub(crate) fn related_code_preview(
        &self,
        target: MovedJumpTarget,
        path: &str,
        new_line: u64,
        radius: usize,
    ) -> Vec<PreviewCodeLine> {
        if new_line > 0 {
            let ws = self.workspace_preview_lines(path, new_line, radius);
            if !ws.is_empty() {
                return ws;
            }
        }
        self.diff_preview_code_lines(target, radius)
    }

    pub(crate) fn definition_code_preview(
        &self,
        candidate: &DefinitionCandidate,
        radius: usize,
    ) -> Vec<PreviewCodeLine> {
        match &candidate.target {
            DefinitionTarget::Diff(target) => {
                self.related_code_preview(*target, &candidate.path, candidate.new_line, radius)
            }
            DefinitionTarget::Workspace { path, line } => {
                self.workspace_preview_lines(path, *line, radius)
            }
        }
    }

    fn workspace_preview_lines(
        &self,
        path: &str,
        target_line: u64,
        radius: usize,
    ) -> Vec<PreviewCodeLine> {
        if target_line == 0 {
            return Vec::new();
        }
        let Some(root) = self.related_source_root() else {
            return Vec::new();
        };
        let start = (target_line as usize).saturating_sub(radius).max(1);
        let count = radius * 2 + 1;
        let lines = crate::local::read_file_lines(&root, path, start, count);
        lines
            .into_iter()
            .enumerate()
            .map(|(offset, content)| {
                let line_no = (start + offset) as u64;
                PreviewCodeLine {
                    is_target: line_no == target_line,
                    sign: ' ',
                    line_no,
                    content: crate::types::replace_tabs(&content),
                }
            })
            .collect()
    }

    fn diff_preview_code_lines(
        &self,
        target: MovedJumpTarget,
        radius: usize,
    ) -> Vec<PreviewCodeLine> {
        let Some(file) = self.diff_files().get(target.file_index) else {
            return Vec::new();
        };
        let hunks =
            crate::pipeline::preprocess::preprocess_hunks(&file.hunks, self.diff_ignore_whitespace);
        let lines: Vec<_> = walk_diff(&hunks)
            .filter_map(|item| {
                let DiffWalkKind::Line(line) = item.kind else {
                    return None;
                };
                let (sign, number, content) = match line {
                    DiffLine::Added(content) => ('+', item.new_line, content),
                    DiffLine::Removed(content) => ('-', item.old_line, content),
                    DiffLine::Context(content) | DiffLine::Header(content) => {
                        (' ', item.new_line, content)
                    }
                };
                Some((item.diff_idx, sign, number, content))
            })
            .collect();
        let Some(center) = lines
            .iter()
            .position(|(idx, _, _, _)| *idx == target.diff_idx)
        else {
            return Vec::new();
        };
        let start = center.saturating_sub(radius);
        let end = (center + radius + 1).min(lines.len());
        lines[start..end]
            .iter()
            .map(|(idx, sign, number, content)| PreviewCodeLine {
                is_target: *idx == target.diff_idx,
                sign: *sign,
                line_no: *number,
                content: (*content).to_string(),
            })
            .collect()
    }

    pub fn symbol_outline_open(&self) -> bool {
        self.symbol_outline_open
    }

    pub(crate) fn symbol_outline_items(&self) -> &[crate::definition::SymbolOutline] {
        &self.symbol_outline_items
    }

    pub fn symbol_outline_index(&self) -> usize {
        self.symbol_outline_index
    }

    pub(crate) fn symbol_outline_search_query(&self) -> &str {
        self.symbol_outline_search.query()
    }

    pub(crate) fn symbol_outline_search_editing(&self) -> bool {
        self.symbol_outline_search.editing
    }

    pub(crate) fn symbol_outline_search_cursor(&self) -> usize {
        self.symbol_outline_search.cursor_col()
    }

    pub fn owner_filter_popup(&self) -> bool {
        self.owner_filter_popup
    }

    pub fn diff_filter_popup(&self) -> bool {
        self.diff_filter_popup
    }

    pub fn diff_filter_popup_index(&self) -> usize {
        self.diff_filter_popup_index
    }

    pub fn language_filter_popup(&self) -> bool {
        self.language_filter_popup
    }

    pub fn language_filter_popup_index(&self) -> usize {
        self.language_filter_popup_index
    }

    pub fn owner_filter_popup_index(&self) -> usize {
        self.owner_filter_popup_index
    }

    pub fn config_owner_filter(&self) -> &crate::types::PrOwnerFilter {
        &self.config.ui.list.owner
    }

    pub fn owner_filter_popup_pending(&self) -> &crate::types::PrOwnerFilter {
        &self.owner_filter_popup_pending
    }

    pub fn ci_filter_popup(&self) -> bool {
        self.ci_filter_popup
    }

    pub fn ci_filter_popup_index(&self) -> usize {
        self.ci_filter_popup_index
    }

    pub fn ci_filter_popup_pending(&self) -> &CiFilter {
        &self.ci_filter_popup_pending
    }

    pub fn set_indent_fold_cursor_map(&self, map: HashMap<usize, (usize, usize)>) {
        *self.indent_fold_cursor_map.borrow_mut() = Arc::new(map);
    }

    pub fn indent_fold_at_cursor(&self) -> Option<(usize, usize)> {
        self.indent_fold_cursor_map
            .borrow()
            .get(&self.diff_cursor)
            .copied()
    }

    #[cfg(test)]
    pub(crate) fn set_fold_preview_cursor_map(&self, map: HashMap<usize, FoldPreviewTarget>) {
        *self.fold_preview_cursor_map.borrow_mut() = Arc::new(map);
    }

    pub fn set_fold_anchor_cursor_map(&self, map: HashMap<usize, (usize, usize)>) {
        *self.fold_anchor_cursor_map.borrow_mut() = Arc::new(map);
    }

    pub fn set_fold_preview_anchor(&self, diff_idx: usize, viewport_row: usize) {
        let mut map = self.fold_anchor_cursor_map.borrow().as_ref().clone();
        map.insert(self.diff_cursor, (diff_idx, viewport_row));
        *self.fold_anchor_cursor_map.borrow_mut() = Arc::new(map);
    }

    pub fn fold_anchor_at_cursor(&self) -> Option<(usize, usize)> {
        self.fold_anchor_cursor_map
            .borrow()
            .get(&self.diff_cursor)
            .copied()
            .or_else(|| {
                self.diff_line_cursor_map
                    .borrow()
                    .iter()
                    .find_map(|(&diff_idx, &cursor_row)| {
                        (cursor_row == self.diff_cursor)
                            .then_some((diff_idx, cursor_row.saturating_sub(self.diff_scroll)))
                    })
            })
    }

    pub fn set_density_fold_cursor_map(&self, map: HashMap<usize, (usize, usize)>) {
        *self.density_fold_cursor_map.borrow_mut() = Arc::new(map);
    }

    pub fn density_fold_at_cursor(&self) -> Option<(usize, usize)> {
        self.density_fold_cursor_map
            .borrow()
            .get(&self.diff_cursor)
            .copied()
    }

    pub fn set_adaptive_fold_cursor_map(&self, map: HashMap<usize, (usize, usize)>) {
        *self.adaptive_fold_cursor_map.borrow_mut() = Arc::new(map);
    }

    pub fn adaptive_fold_at_cursor(&self) -> Option<(usize, usize)> {
        self.adaptive_fold_cursor_map
            .borrow()
            .get(&self.diff_cursor)
            .copied()
    }

    pub(crate) fn fold_preview_target(&self) -> Option<FoldPreviewTarget> {
        self.fold_preview_target
            .filter(|target| self.current_fold_preview_candidate() == Some(*target))
    }

    pub fn set_hunk_header_cursor_map(&self, map: HashMap<usize, usize>) {
        *self.hunk_header_cursor_map.borrow_mut() = Arc::new(map);
    }

    pub fn set_context_expand_cursor_map(&self, map: HashMap<usize, ContextExpandTarget>) {
        *self.context_expand_cursor_map.borrow_mut() = Arc::new(map);
    }

    pub fn context_expand_target_at_cursor(&self) -> Option<ContextExpandTarget> {
        self.context_expand_cursor_map
            .borrow()
            .get(&self.diff_cursor)
            .copied()
    }

    pub fn set_expanded_context_cursor_map(&self, map: HashMap<usize, ContextExpandTarget>) {
        *self.expanded_context_cursor_map.borrow_mut() = Arc::new(map);
    }

    pub fn expanded_context_target_at_cursor(&self) -> Option<ContextExpandTarget> {
        self.expanded_context_cursor_map
            .borrow()
            .get(&self.diff_cursor)
            .copied()
    }

    pub fn set_cursor_comment_targets(&self, targets: Vec<CommentTarget>) {
        *self.cursor_comment_targets.borrow_mut() = Arc::new(targets);
    }

    pub fn cursor_comment_target_at(&self, cursor: usize) -> CommentTarget {
        let targets = self.cursor_comment_targets.borrow();
        targets.get(cursor).cloned().unwrap_or(CommentTarget::None)
    }

    pub fn set_cursor_left_comment_targets(&self, targets: Vec<CommentTarget>) {
        *self.cursor_left_comment_targets.borrow_mut() = Arc::new(targets);
    }

    pub fn cursor_left_comment_target_at(&self, cursor: usize) -> CommentTarget {
        let targets = self.cursor_left_comment_targets.borrow();
        targets.get(cursor).cloned().unwrap_or(CommentTarget::None)
    }

    #[cfg(test)]
    pub(crate) fn set_cursor_moved_targets(&self, targets: Vec<Option<MovedJumpTarget>>) {
        *self.cursor_moved_targets.borrow_mut() = Arc::new(targets);
    }

    pub(crate) fn moved_target_at_cursor(&self, cursor: usize) -> Option<MovedJumpTarget> {
        self.cursor_moved_targets
            .borrow()
            .get(cursor)
            .copied()
            .flatten()
    }

    pub fn set_diff_line_cursor_map(&self, map: HashMap<usize, usize>) {
        *self.diff_line_cursor_map.borrow_mut() = Arc::new(map);
    }

    pub fn diff_cursor_for_diff_idx(&self, diff_idx: usize) -> Option<usize> {
        self.diff_line_cursor_map.borrow().get(&diff_idx).copied()
    }

    pub fn set_cluster_cursor_rows(&self, rows: Vec<usize>) {
        *self.cluster_cursor_rows.borrow_mut() = Arc::new(rows);
        self.cluster_rows_generation
            .set(self.cluster_rows_generation.get().wrapping_add(1));
    }

    pub fn set_cursor_reaction_targets(&self, targets: Vec<Option<crate::types::ReactionTarget>>) {
        *self.cursor_reaction_targets.borrow_mut() = Arc::new(targets);
    }

    pub(crate) fn diff_cursor_maps(&self) -> DiffCursorMaps {
        DiffCursorMaps {
            indent_fold: Arc::clone(&self.indent_fold_cursor_map.borrow()),
            density_fold: Arc::clone(&self.density_fold_cursor_map.borrow()),
            adaptive_fold: Arc::clone(&self.adaptive_fold_cursor_map.borrow()),
            fold_preview: Arc::clone(&self.fold_preview_cursor_map.borrow()),
            fold_anchor: Arc::clone(&self.fold_anchor_cursor_map.borrow()),
            hunk_header: Arc::clone(&self.hunk_header_cursor_map.borrow()),
            context_expand: Arc::clone(&self.context_expand_cursor_map.borrow()),
            expanded_context: Arc::clone(&self.expanded_context_cursor_map.borrow()),
            comments: Arc::clone(&self.cursor_comment_targets.borrow()),
            left_comments: Arc::clone(&self.cursor_left_comment_targets.borrow()),
            reactions: Arc::clone(&self.cursor_reaction_targets.borrow()),
            moved: Arc::clone(&self.cursor_moved_targets.borrow()),
            diff_lines: Arc::clone(&self.diff_line_cursor_map.borrow()),
            cluster_rows: Arc::clone(&self.cluster_cursor_rows.borrow()),
        }
    }

    pub(crate) fn restore_diff_cursor_maps(&self, maps: &DiffCursorMaps) {
        *self.indent_fold_cursor_map.borrow_mut() = Arc::clone(&maps.indent_fold);
        *self.density_fold_cursor_map.borrow_mut() = Arc::clone(&maps.density_fold);
        *self.adaptive_fold_cursor_map.borrow_mut() = Arc::clone(&maps.adaptive_fold);
        *self.fold_preview_cursor_map.borrow_mut() = Arc::clone(&maps.fold_preview);
        *self.fold_anchor_cursor_map.borrow_mut() = Arc::clone(&maps.fold_anchor);
        *self.hunk_header_cursor_map.borrow_mut() = Arc::clone(&maps.hunk_header);
        *self.context_expand_cursor_map.borrow_mut() = Arc::clone(&maps.context_expand);
        *self.expanded_context_cursor_map.borrow_mut() = Arc::clone(&maps.expanded_context);
        *self.cursor_comment_targets.borrow_mut() = Arc::clone(&maps.comments);
        *self.cursor_left_comment_targets.borrow_mut() = Arc::clone(&maps.left_comments);
        *self.cursor_reaction_targets.borrow_mut() = Arc::clone(&maps.reactions);
        *self.cursor_moved_targets.borrow_mut() = Arc::clone(&maps.moved);
        *self.diff_line_cursor_map.borrow_mut() = Arc::clone(&maps.diff_lines);
        *self.cluster_cursor_rows.borrow_mut() = Arc::clone(&maps.cluster_rows);
        self.cluster_rows_generation
            .set(self.cluster_rows_generation.get().wrapping_add(1));
    }

    pub fn cursor_reaction_target_at(&self, cursor: usize) -> Option<crate::types::ReactionTarget> {
        let targets = self.cursor_reaction_targets.borrow();
        targets.get(cursor).cloned().flatten()
    }

    pub fn url_input_popup(&self) -> bool {
        self.url_input_popup
    }

    pub fn url_input_text(&self) -> &str {
        &self.url_input.lines()[0]
    }

    pub fn url_input_cursor(&self) -> usize {
        self.url_input.cursor().1
    }

    pub(crate) fn agent_instruction_popup(&self) -> bool {
        self.agent_instruction_popup
    }

    pub(crate) fn is_one_shot_repo_agent_prompt(&self) -> bool {
        self.repo_agent_one_shot_prompt
    }

    pub(crate) fn one_shot_repo_agent_running(&self) -> bool {
        self.one_shot_repo_agent_running
    }

    #[cfg(test)]
    pub(crate) fn agent_instruction_is_initial_prompt(&self) -> bool {
        self.agent_instruction_launch_target.is_some()
    }

    pub(crate) fn agent_instruction_text(&self) -> String {
        textarea_text(&self.agent_instruction)
    }

    pub(crate) fn agent_instruction_cursor(&self) -> (usize, usize) {
        self.agent_instruction.cursor()
    }

    pub(crate) fn file_list_scroll(&self) -> usize {
        self.file_list_scroll.get()
    }

    pub(crate) fn set_file_list_scroll(&self, scroll: usize) {
        self.file_list_scroll.set(scroll);
    }

    pub(crate) fn review_summary_scroll(&self) -> usize {
        self.review_summary_scroll.get()
    }

    pub(crate) fn set_review_summary_scroll(&self, scroll: usize) {
        self.review_summary_scroll.set(scroll);
    }

    pub(crate) fn pr_list_state(&self) -> std::cell::RefMut<'_, ratatui::widgets::ListState> {
        self.pr_list_state.borrow_mut()
    }

    pub fn list_h_scroll(&self) -> usize {
        self.list_h_scroll
    }

    pub(crate) fn set_list_h_scroll_max(&self, max: usize) {
        self.list_h_scroll_max.set(max);
    }

    #[cfg(test)]
    pub(crate) fn list_h_scroll_max(&self) -> usize {
        self.list_h_scroll_max.get()
    }
}

#[cfg(test)]
mod active_operation_tests {
    use super::*;

    fn test_app() -> App {
        App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        })
    }

    #[test]
    fn starting_operation_clears_stale_progress() {
        let mut app = test_app();
        *app.operation_progress.lock().unwrap() = "old progress".to_string();

        app.start_operation(ActiveOperation::PreparingWorktree);

        assert_eq!(app.operation_progress(), "");
    }

    #[test]
    fn worktree_preparation_survives_a_completed_github_operation() {
        let mut app = test_app();
        app.start_operation(ActiveOperation::PreparingWorktree);
        *app.operation_progress.lock().unwrap() = "Fetching branch...".to_string();
        app.start_operation(ActiveOperation::AddingReaction);

        assert!(app.local_checkout_loading());
        assert_eq!(app.operation_progress(), "Fetching branch...");
        assert_eq!(
            app.background_operation(),
            Some(ActiveOperation::AddingReaction)
        );
        app.active_operation = None;
        assert_eq!(
            app.background_operation(),
            Some(ActiveOperation::PreparingWorktree)
        );
    }

    #[test]
    fn worktree_preparation_completion_preserves_a_github_operation() {
        let mut app = test_app();
        app.start_operation(ActiveOperation::PreparingWorktree);
        app.start_operation(ActiveOperation::PostingComment);

        app.finish_local_checkout_operation();

        assert!(!app.local_checkout_loading());
        assert_eq!(
            app.background_operation(),
            Some(ActiveOperation::PostingComment)
        );
    }

    #[test]
    fn orphaned_worktree_preparation_preserves_a_github_operation() {
        let mut app = test_app();
        app.start_operation(ActiveOperation::PreparingWorktree);
        app.local_checkout_pr = Some(("owner".into(), "repo".into(), 1));
        app.start_operation(ActiveOperation::UpdatingThread { resolved: true });

        assert!(app.clear_orphaned_local_checkout_operation(false));

        assert_eq!(app.local_checkout_pr, None);
        assert!(!app.local_checkout_loading());
        assert_eq!(
            app.background_operation(),
            Some(ActiveOperation::UpdatingThread { resolved: true })
        );
    }

    #[test]
    fn local_completion_does_not_clear_unrelated_operation() {
        let mut app = test_app();
        app.active_operation = Some(ActiveOperation::PostingComment);

        app.finish_local_checkout_operation();
        app.finish_local_reload_operation();

        assert_eq!(app.active_operation, Some(ActiveOperation::PostingComment));
    }

    #[test]
    fn orphaned_local_checkout_operation_is_cleared() {
        let mut app = test_app();
        app.start_operation(ActiveOperation::PreparingWorktree);

        assert!(app.clear_orphaned_local_checkout_operation(false));
        assert!(!app.local_checkout_loading());
        assert!(!app.clear_orphaned_local_checkout_operation(false));
    }

    #[test]
    fn comments_loading_is_true_until_comments_are_loaded() {
        let mut app = test_app();
        app.diff_loading = true;
        assert!(app.is_comments_loading());

        app.comments_loaded = true;
        assert!(!app.is_comments_loading());

        app.comments_loaded = false;
        app.diff_loading = false;
        app.bg_refreshing = true;
        assert!(app.is_comments_loading());

        app.local_mode = true;
        assert!(!app.is_comments_loading());
    }

    #[test]
    fn ci_checks_loading_only_applies_to_an_open_review_popup_without_checks() {
        let mut app = test_app();
        app.pull_requests
            .push(crate::types::PullRequest::for_test("owner", "repo", 1));
        app.screen = crate::types::Screen::Review(0);
        app.ci_popup_open = true;

        assert!(app.is_ci_checks_loading());

        app.ci_popup_open = false;
        assert!(!app.is_ci_checks_loading());
    }

    #[test]
    fn related_preview_marks_the_target_and_keeps_neighboring_diff_lines() {
        let mut app = test_app();
        app.diff_files = vec![DiffFile::from_patch(
            "src/lib.rs",
            "@@ -1,3 +1,3 @@\n context\n-old();\n+new();\n tail",
            "modified",
        )];

        let preview = app.related_preview_lines(
            MovedJumpTarget {
                file_index: 0,
                diff_idx: 3,
            },
            1,
        );

        assert_eq!(
            preview,
            vec![" -    2 old();", "›+    2 new();", "      3 tail"]
        );
    }

    #[test]
    fn workspace_preview_lines_replaces_tabs_with_spaces() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("driver.go"),
            "package main\n\t\treturn nil\n",
        )
        .unwrap();

        let mut app = test_app();
        app.worktree_path = Some(dir.path().to_path_buf());

        let preview = app.workspace_preview_lines("driver.go", 2, 1);

        assert_eq!(preview.len(), 2);
        assert_eq!(preview[1].content, "        return nil");
    }
}
