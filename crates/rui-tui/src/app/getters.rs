use super::getters_support::{
    loading_dots as loading_dots_for_tick, prefixed_completions,
    spinner_frame as spinner_frame_for_tick,
};
use super::*;

const ERROR_LOG_CAPACITY: usize = 100;

impl App {
    pub(crate) fn is_current_pr_mine(&self) -> bool {
        match self.screen {
            Screen::Review(idx) => self.pull_requests.get(idx).is_some_and(|pr| pr.is_author),
            _ => false,
        }
    }

    /// Whether some text input owns the keyboard. Global single-key shortcuts
    /// (`?` for help, `Q` for quit) must stand down while it does — both are
    /// characters someone types into a review body.
    pub(super) fn is_text_input_active(&self) -> bool {
        self.comment_editing
            || self.submit_state.open
            || self.merge_state.open
            || self.url_input_popup
            || self.agent_instruction_popup
            || (self.agent_list.open && self.agent_list.worktree_form.is_some())
            || (self.list_action_popup && self.list_action_searching)
            || self
                .label_editor
                .as_ref()
                .is_some_and(|editor| editor.searching)
            || self
                .section_popup
                .as_ref()
                .is_some_and(|popup| popup.editing())
            || self.search.editing
            || self.diff_search.editing
            || self.ci_popup.search.editing
            || self.code_nav.symbol_outline_search.editing
            || (self.help.open && self.help.search_editing)
            || (self.code_nav.url_selector_open && self.code_nav.url_selector_searching)
            || (self.agent_list.open && self.agent_list.search.editing)
    }

    /// Identity of the PR the review screen is showing. Background fetches are
    /// tagged with this and must be matched against it before their result is
    /// applied — the user can leave a PR while its fetches are still running.
    pub(super) fn current_pr_key(&self) -> Option<super::run_tasks::PullRequestKey> {
        let Screen::Review(idx) = self.screen else {
            return None;
        };
        let pr = self.pull_requests.get(idx)?;
        Some((pr.owner.clone(), pr.repo.clone(), pr.number))
    }

    pub(super) fn is_current_pr(&self, key: &super::run_tasks::PullRequestKey) -> bool {
        self.current_pr_key().is_some_and(|current| current == *key)
    }

    /// PR that `g a` / `g t` / `g f` would act on: the reviewed PR, or the
    /// selected row on the list screen.
    pub(super) fn launch_target_pr_key(&self) -> Option<super::run_tasks::PullRequestKey> {
        if matches!(self.screen, Screen::List) && self.focused_pr_group.is_some() {
            return None;
        }
        let idx = match self.screen {
            Screen::Review(idx) => idx,
            Screen::List => self.selected_index,
        };
        let pr = self.pull_requests.get(idx)?;
        Some((pr.owner.clone(), pr.repo.clone(), pr.number))
    }

    pub fn is_loading(&self) -> bool {
        self.loading
    }

    /// The list screen has nothing to draw until the first fetch returns.
    /// A cached list, a local diff, and a PR opened by URL skip this.
    pub fn shows_startup_splash(&self) -> bool {
        matches!(self.screen, Screen::List) && self.loading && self.pull_requests.is_empty()
    }

    pub fn repository_label(&self) -> String {
        format!("{}/{}", self.local_repo.owner, self.local_repo.repo)
    }

    pub fn always_show_labels(&self) -> &[String] {
        &self.config.ui.list.always_show_labels
    }

    pub(crate) fn pr_version(&self) -> usize {
        self.versions.prs()
    }

    pub(crate) fn pr_status_generation(&self) -> usize {
        self.pr_status_generation
    }

    #[cfg(test)]
    pub(crate) fn set_diff_scroll_for_test(&mut self, scroll: usize) {
        self.diff_scroll = scroll;
    }

    #[cfg(test)]
    pub(crate) fn set_diff_cursor_for_test(&mut self, cursor: usize) {
        self.diff_cursor = cursor;
    }

    #[cfg(test)]
    pub(crate) fn set_pr_panel_view_for_test(&mut self, view: PrPanelView) {
        self.pr_panel_view = view;
    }

    #[cfg(test)]
    pub(crate) fn set_pull_requests_for_test(&mut self, pull_requests: Vec<PullRequest>) {
        self.pull_requests = pull_requests;
        self.versions.bump_prs();
    }

    #[cfg(test)]
    pub(crate) fn set_repo_labels_cache_for_test(
        &mut self,
        repo_key: (String, String),
        labels: Vec<crate::types::PrLabel>,
    ) {
        self.repo_labels_cache.insert(repo_key, labels);
    }

    #[cfg(test)]
    pub(crate) fn handle_key_for_test(&mut self, key: crossterm::event::KeyEvent) -> bool {
        self.handle_key(key)
    }

    pub fn spinner_frame(&self) -> &'static str {
        spinner_frame_for_tick(self.tick_count)
    }

    pub fn loading_dots(&self) -> &'static str {
        loading_dots_for_tick(self.tick_count)
    }

    pub fn tick_count(&self) -> usize {
        self.tick_count
    }

    pub fn pull_requests(&self) -> &[PullRequest] {
        &self.pull_requests
    }

    pub fn selected_index(&self) -> usize {
        self.selected_index
    }

    pub fn screen(&self) -> &Screen {
        &self.screen
    }

    pub fn diff_files(&self) -> &[DiffFile] {
        self.commit_diff_files
            .as_deref()
            .unwrap_or(&self.diff_files)
    }

    pub(crate) fn file_changed_since_refresh(&self, path: &str) -> bool {
        self.local_mode && self.commit_diff_files.is_none() && self.changed_files.contains(path)
    }

    pub fn moved_code(&self) -> &MovedCodeMap {
        if self.commit_diff_files.is_some()
            && let Some(ref m) = self.commit_moved_code
        {
            return m;
        }
        &self.moved_code
    }

    pub fn diff_file_index(&self) -> usize {
        self.diff_file_index
    }

    pub(super) fn effective_hunks<'a>(
        &self,
        hunks: &'a [DiffHunk],
    ) -> std::borrow::Cow<'a, [DiffHunk]> {
        if self.diff_ignore_whitespace {
            std::borrow::Cow::Owned(filter_whitespace_hunks(hunks))
        } else {
            std::borrow::Cow::Borrowed(hunks)
        }
    }

    pub fn diff_scroll(&self) -> usize {
        self.diff_scroll
    }

    pub fn diff_cursor(&self) -> usize {
        self.diff_cursor
    }

    pub fn diff_h_scroll(&self) -> usize {
        self.diff_h_scroll
    }

    pub fn is_diff_loading(&self) -> bool {
        self.diff_loading
    }

    #[cfg(test)]
    pub(crate) fn set_diff_loading_for_test(&mut self, loading: bool) {
        self.diff_loading = loading;
    }

    pub(crate) fn file_list_preparing(&self) -> bool {
        self.file_list_preparing.get()
    }

    pub fn is_line_commit_loading(&self) -> bool {
        self.line_commit_loading
    }

    pub fn is_raw_diff_loading(&self) -> bool {
        self.raw_diff_loading
    }

    pub fn error_message(&self) -> Option<&str> {
        self.error_message.as_deref()
    }

    pub fn error_scroll(&self) -> usize {
        self.error_scroll
    }

    pub fn error_log_open(&self) -> bool {
        self.error_log_open
    }

    fn record_error(&mut self, message: String) {
        if self.error_log.front() == Some(&message) {
            return;
        }
        if self.error_log.len() >= ERROR_LOG_CAPACITY {
            self.error_log.pop_back();
        }
        crate::task_log::global().push_note(crate::task_log::TaskLogKind::Error, message.clone());
        self.error_log.push_front(message);
    }

    pub(super) fn set_error_message(&mut self, message: String) {
        self.record_error(message.clone());
        self.error_message = Some(message);
        self.error_scroll = 0;
        self.error_log_open = false;
    }

    /// Transient note that is not a failure, so it stays out of the error log.
    pub(super) fn set_flash_message(&mut self, message: String) {
        self.flash_message = Some((message, self.tick_count + 25));
    }

    pub(super) fn set_error_flash_message(&mut self, message: String) {
        self.record_error(message.clone());
        self.flash_message = Some((message, self.tick_count + 40));
    }

    #[cfg(test)]
    pub fn set_error_message_for_test(&mut self, message: String) {
        self.set_error_message(message);
    }

    #[cfg(test)]
    pub fn set_flash_message_for_test(&mut self, message: String) {
        self.set_error_flash_message(message);
    }

    #[cfg(test)]
    pub(crate) fn set_review_pr_for_test(&mut self, pull_request: PullRequest) {
        self.pull_requests = vec![pull_request];
        self.screen = Screen::Review(0);
        self.pr_panel_view = PrPanelView::Conversation;
    }

    pub(super) fn open_error_log(&mut self) {
        let message = if self.error_log.is_empty() {
            "No errors recorded".to_string()
        } else {
            self.error_log
                .iter()
                .enumerate()
                .map(|(index, message)| format!("[{}] {message}", index + 1))
                .collect::<Vec<_>>()
                .join("\n\n")
        };
        self.error_message = Some(message);
        self.error_scroll = 0;
        self.error_log_open = true;
    }

    pub(super) fn clear_error_message(&mut self) {
        self.error_message = None;
        self.error_scroll = 0;
        self.error_log_open = false;
    }

    pub fn diff_focus(&self) -> DiffFocus {
        self.diff_focus
    }

    pub fn review_sidebar_open(&self) -> bool {
        self.review_sidebar_open
    }

    pub fn diff_ignore_whitespace(&self) -> bool {
        self.diff_ignore_whitespace
    }

    pub fn diff_filter(&self) -> DiffFilter {
        self.diff_filter
    }

    pub fn language_filter(&self) -> Option<&str> {
        self.language_filter.as_deref()
    }

    pub fn hide_viewed(&self) -> bool {
        self.hide_viewed
    }

    pub fn hide_generated(&self) -> bool {
        self.hide_generated
    }

    pub fn file_sort_key(&self) -> FileSortKey {
        self.file_sort_key
    }

    pub fn file_sort_dir(&self) -> SortDir {
        self.file_sort_dir
    }

    pub fn file_list_view_mode(&self) -> FileListViewMode {
        self.file_list_view_mode
    }

    pub(crate) fn toggle_file_list_view_mode(&mut self) {
        self.file_list_view_mode = self.file_list_view_mode.toggle();
        self.set_file_list_scroll(0);
    }

    #[cfg(test)]
    pub(crate) fn set_diff_files_for_test(&mut self, files: Vec<DiffFile>) {
        self.diff_files = files;
        self.versions.bump_files();
    }

    #[cfg(test)]
    pub(crate) fn set_expanded_range_for_test(
        &mut self,
        file_index: usize,
        hunk_index: usize,
        lines: Vec<String>,
    ) {
        self.expanded_ranges
            .insert((file_index, ContextExpandTarget::above(hunk_index)), lines);
        self.versions.bump_comments();
    }

    #[cfg(test)]
    pub(crate) fn set_expanded_target_for_test(
        &mut self,
        file_index: usize,
        target: ContextExpandTarget,
        lines: Vec<String>,
    ) {
        self.expanded_ranges.insert((file_index, target), lines);
        self.versions.bump_comments();
    }

    #[cfg(test)]
    pub(crate) fn set_worktree_path_for_test(&mut self, path: std::path::PathBuf) {
        self.worktree_path = Some(path);
    }

    pub(super) fn search_completions(&self, base: &str) -> Vec<String> {
        let base_lower = base.to_lowercase();
        let mut candidates: Vec<String> = self
            .pull_requests
            .iter()
            .flat_map(|pr| {
                let mut v: Vec<String> = pr.labels.iter().map(|l| l.name.clone()).collect();
                v.push(pr.author.clone());
                v
            })
            .filter(|name| name.to_lowercase().contains(&base_lower))
            .collect();
        candidates.sort_by_cached_key(|a| a.to_lowercase());
        candidates.dedup();
        candidates
    }

    /// Word-aware completion for prefix search.
    /// Given the current word at cursor (e.g. "label:bu"), returns full replacement words.
    pub(super) fn search_completions_for_word(&self, word: &str) -> Vec<String> {
        if let Some(rest) = word.strip_prefix("label:") {
            let candidates = self
                .pull_requests
                .iter()
                .flat_map(|pr| pr.labels.iter().map(|l| l.name.clone()));
            prefixed_completions("label", rest, candidates)
        } else if let Some(rest) = word.strip_prefix("author:") {
            let candidates = self.pull_requests.iter().map(|pr| pr.author.clone());
            prefixed_completions("author", rest, candidates)
        } else {
            self.search_completions(word)
        }
    }

    pub fn search_query(&self) -> &str {
        self.search.query()
    }

    pub fn is_search_editing(&self) -> bool {
        self.search.editing
    }

    pub fn search_cursor(&self) -> usize {
        self.search.cursor_col()
    }

    pub fn diff_search_query(&self) -> &str {
        self.diff_search.query()
    }

    pub fn is_diff_search_editing(&self) -> bool {
        self.diff_search.editing
    }

    pub fn diff_search_cursor(&self) -> usize {
        self.diff_search.cursor_col()
    }

    pub fn diff_search_match_idx(&self) -> Option<usize> {
        self.diff_search.match_idx
    }

    pub fn ci_filter(&self) -> &CiFilter {
        &self.ci_filter
    }

    pub fn draft_filter(&self) -> DraftFilter {
        self.draft_filter
    }

    pub fn attention_filter(&self) -> AttentionFilter {
        self.attention_filter
    }

    pub fn attention_filter_popup(&self) -> bool {
        self.attention_filter_popup
    }

    pub fn attention_filter_popup_index(&self) -> usize {
        self.attention_filter_popup_index
    }

    pub fn draft_filter_popup(&self) -> bool {
        self.draft_filter_popup
    }

    pub fn draft_filter_popup_index(&self) -> usize {
        self.draft_filter_popup_index
    }

    pub fn is_muted(&self, number: u64) -> bool {
        self.muted_prs.contains(&number)
    }

    /// Group whose section lists `number`; history mode lists without sections.
    pub fn pr_group_of(&self, number: u64) -> Option<&str> {
        if self.show_pr_history {
            return None;
        }
        self.pr_groups.group_of(number)
    }

    pub(crate) fn review_file_category(
        &self,
        file_index: usize,
    ) -> crate::types::ReviewFileCategory {
        self.review_file_categories()[file_index]
    }

    pub(crate) fn review_file_categories(&self) -> Rc<Vec<crate::types::ReviewFileCategory>> {
        if let Some((version, categories)) = self.cached_review_file_categories.borrow().as_ref()
            && *version == self.versions.files()
        {
            return Rc::clone(categories);
        }

        let categories = Rc::new(
            self.diff_files()
                .iter()
                .map(crate::types::ReviewFileCategory::from_file)
                .collect(),
        );
        *self.cached_review_file_categories.borrow_mut() =
            Some((self.versions.files(), Rc::clone(&categories)));
        categories
    }

    pub fn hide_muted(&self) -> bool {
        self.hide_muted
    }

    pub fn pr_owner_filter(&self) -> &PrOwnerFilter {
        &self.pr_owner_filter
    }

    pub fn show_pr_history(&self) -> bool {
        self.show_pr_history
    }

    pub(super) fn requested_pr_list_scope(&self) -> PrListScope {
        if self.show_pr_history {
            PrListScope::Mine
        } else {
            self.pr_owner_filter.list_scope()
        }
    }

    pub fn sort_key(&self) -> SortKey {
        self.sort_key
    }

    pub fn sort_dir(&self) -> SortDir {
        self.sort_dir
    }

    pub fn diff_comments(&self) -> &HashMap<String, Vec<CommentThread>> {
        &self.diff_comments
    }

    pub fn pr_panel_view(&self) -> PrPanelView {
        self.pr_panel_view
    }

    pub fn set_pr_panel_total_lines(&self, n: usize) {
        self.pr_panel_total_lines.set(n);
    }

    #[cfg(test)]
    pub(crate) fn pr_panel_total_lines(&self) -> usize {
        self.pr_panel_total_lines.get()
    }

    pub(crate) fn set_conversation_row_texts(&self, texts: Vec<String>) {
        *self.conversation_row_texts.borrow_mut() = texts;
    }

    pub fn set_ci_line_to_run(&self, mapping: Vec<Option<usize>>) {
        *self.ci_line_to_run.borrow_mut() = mapping;
    }

    pub fn set_conv_quote_map(&self, mapping: Vec<Option<(String, String)>>) {
        *self.conv_quote_map.borrow_mut() = mapping;
    }

    pub fn set_conv_reply_map(&self, mapping: Vec<Option<u64>>) {
        *self.conv_reply_map.borrow_mut() = mapping;
    }

    pub(crate) fn set_conv_image_positions(&self, positions: Vec<mat::ImagePlacement>) {
        *self.conv_image_positions.borrow_mut() = positions;
    }

    #[cfg(test)]
    pub(crate) fn conv_image_positions(&self) -> Vec<mat::ImagePlacement> {
        self.conv_image_positions.borrow().clone()
    }

    pub fn set_conv_media_map(&self, mapping: Vec<Option<String>>) {
        *self.conv_media_map.borrow_mut() = mapping;
    }

    pub fn set_conv_reaction_map(&self, mapping: Vec<Option<crate::types::ReactionTarget>>) {
        *self.conv_reaction_map.borrow_mut() = mapping;
    }

    pub(crate) fn set_conv_jump_map(&self, mapping: Vec<Option<ConversationJumpTarget>>) {
        *self.conv_jump_map.borrow_mut() = mapping;
    }

    pub(crate) fn change_map_expanded(&self) -> bool {
        self.change_map_expanded.get()
    }

    pub fn reaction_selector_open(&self) -> bool {
        self.reaction_selector_open
    }

    pub fn reaction_selector_index(&self) -> usize {
        self.reaction_selector_index
    }

    pub fn ci_success_collapsed(&self) -> bool {
        self.ci_success_collapsed
    }

    pub fn set_ci_success_summary_line(&self, n: usize) {
        self.ci_success_summary_line.set(n);
    }

    /// The conversation panel rebuilds these row maps only when it is drawn,
    /// and several keys can be handled before the next draw, so a map left from
    /// the previous PR would point into the next PR's data.
    pub(super) fn clear_conversation_row_maps(&self) {
        self.ci_line_to_run.borrow_mut().clear();
        self.ci_success_summary_line.set(usize::MAX);
        self.conv_quote_map.borrow_mut().clear();
        self.conv_reply_map.borrow_mut().clear();
        self.conv_media_map.borrow_mut().clear();
        self.conv_image_positions.borrow_mut().clear();
        self.conv_reaction_map.borrow_mut().clear();
        self.conv_jump_map.borrow_mut().clear();
        self.change_map_expanded.set(false);
        self.conversation_row_texts.borrow_mut().clear();
    }
}
