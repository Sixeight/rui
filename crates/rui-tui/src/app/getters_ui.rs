use super::*;
use ratatui::style::Color;
use syntect::highlighting::Theme;
use syntect::parsing::SyntaxSet;

pub(crate) const SIDE_BY_SIDE_MIN_PANEL_WIDTH: u16 = 80;

impl App {
    pub(super) fn consume_comment_post_flash_message(&mut self) {
        if !self.comment_post_flash_pending {
            return;
        }

        self.flash_message = Some(("Comment posted".to_string(), self.tick_count + 25));
        self.comment_post_flash_pending = false;
    }

    pub fn has_conversation_entry(&self) -> bool {
        !self.local_mode && matches!(self.screen, Screen::Review(_))
    }

    fn pr_index_by_key(&self, key: &run_tasks::PullRequestKey) -> Option<usize> {
        self.pull_requests.iter().position(|candidate| {
            candidate.owner == key.0 && candidate.repo == key.1 && candidate.number == key.2
        })
    }

    pub fn merge_popup_has_stack_toggle(&self) -> bool {
        !self.merge_posts_comment()
            && matches!(
                self.merge_state.mode,
                Some(MergePopupMode::Single {
                    stack_top: Some(_),
                    ..
                })
            )
    }

    fn merge_target_other_author_prs(&self) -> Vec<&PullRequest> {
        if self.merge_posts_comment() {
            return Vec::new();
        }
        let mut indices = Vec::new();
        let mut seen = std::collections::HashSet::new();
        let mut push_with_below = |idx: usize| {
            for below_idx in crate::types::stack_open_members_below(idx, &self.pull_requests) {
                if seen.insert(below_idx) {
                    indices.push(below_idx);
                }
            }
            if seen.insert(idx) {
                indices.push(idx);
            }
        };

        match &self.merge_state.mode {
            Some(MergePopupMode::Single {
                pr,
                stack_top,
                merge_stack,
                ..
            }) => {
                let key = if *merge_stack {
                    stack_top.as_ref().unwrap_or(pr)
                } else {
                    pr
                };
                if let Some(idx) = self.pr_index_by_key(key) {
                    push_with_below(idx);
                }
            }
            Some(MergePopupMode::Multiple { targets, .. }) => {
                for key in targets {
                    if let Some(idx) = self.pr_index_by_key(key) {
                        push_with_below(idx);
                    }
                }
            }
            None => {
                if let Some(idx) = self.merge_target_pr_index() {
                    push_with_below(idx);
                }
            }
        }

        indices
            .into_iter()
            .filter_map(|idx| self.pull_requests.get(idx))
            .filter(|pr| !pr.is_author)
            .collect()
    }

    fn format_other_author_warnings(
        others: &[&PullRequest],
        single_action: &str,
        plural_action: &str,
    ) -> Vec<String> {
        if others.is_empty() {
            return Vec::new();
        }
        let format_author = |author: &str| {
            let trimmed = author.trim().trim_start_matches('@');
            if trimmed.is_empty() {
                "another user".to_string()
            } else {
                format!("@{trimmed}")
            }
        };
        if others.len() == 1 {
            let pr = others[0];
            let author = format_author(&pr.author);
            let mut lines = vec![format!(
                "⚠ Warning: PR #{} is authored by {author}, not you.",
                pr.number
            )];
            let title = pr.title.trim();
            if !title.is_empty() {
                lines.push(format!("  \"{title}\""));
            }
            lines.push(format!(
                "  Please verify you intend to {single_action} before confirming."
            ));
            return lines;
        }
        let listed: Vec<String> = others
            .iter()
            .take(3)
            .map(|pr| format!("#{} ({})", pr.number, format_author(&pr.author)))
            .collect();
        let summary = if others.len() > 3 {
            format!("{}, and {} more", listed.join(", "), others.len() - 3)
        } else {
            listed.join(", ")
        };
        vec![
            format!(
                "⚠ Warning: {} PRs are authored by others: {summary}.",
                others.len()
            ),
            format!("  Please verify you intend to {plural_action} before confirming."),
        ]
    }

    /// Prominent warning lines shown in the merge popup whenever the merge
    /// includes one or more PRs authored by someone else (e.g. a bot or teammate).
    pub fn merge_other_author_warnings(&self) -> Vec<String> {
        let others = self.merge_target_other_author_prs();
        Self::format_other_author_warnings(
            &others,
            "merge someone else's PR",
            "merge someone else's PRs",
        )
    }

    fn draft_target_other_author_prs(&self) -> (Vec<&PullRequest>, bool) {
        if let Some(target) = &self.draft_confirm_target {
            let mut seen = std::collections::HashSet::new();
            let others = target
                .targets
                .iter()
                .filter_map(|key| self.pr_index_by_key(key))
                .filter(|&idx| seen.insert(idx))
                .filter_map(|idx| self.pull_requests.get(idx))
                .filter(|pr| !pr.is_author)
                .collect();
            return (others, target.make_draft);
        }
        let Some(pr) = self.pull_requests.get(self.selected_index) else {
            return (Vec::new(), false);
        };
        let others = if pr.is_author { Vec::new() } else { vec![pr] };
        (others, !pr.draft)
    }

    /// Prominent warning lines shown in the draft confirmation popup whenever
    /// one or more target PRs are authored by someone else.
    pub fn draft_other_author_warnings(&self) -> Vec<String> {
        let (others, make_draft) = self.draft_target_other_author_prs();
        let (single, plural) = if make_draft {
            (
                "convert someone else's PR to draft",
                "convert someone else's PRs to draft",
            )
        } else {
            (
                "mark someone else's PR as ready",
                "mark someone else's PRs as ready",
            )
        };
        Self::format_other_author_warnings(&others, single, plural)
    }

    pub fn draft_confirm_title(&self) -> String {
        match self.draft_target_other_author_prs().0.len() {
            0 => " PR status ".to_string(),
            1 => " PR status · Not your PR ".to_string(),
            _ => " PR status · Others' PRs ".to_string(),
        }
    }

    pub fn merge_popup_title(&self) -> String {
        if self.merge_posts_comment() {
            return " Comment ".to_string();
        }
        let base = match &self.merge_state.mode {
            Some(MergePopupMode::Single {
                merge_stack: true, ..
            }) => "Merge Stack".to_string(),
            Some(MergePopupMode::Multiple {
                targets,
                marked_count,
            }) => {
                if targets.len() == 1 {
                    "Merge Stack".to_string()
                } else {
                    format!("Merge ({marked_count} PRs)")
                }
            }
            _ => "Merge".to_string(),
        };
        match self.merge_target_other_author_prs().len() {
            0 => format!(" {base} "),
            1 => format!(" {base} · Not your PR "),
            _ => format!(" {base} · Others' PRs "),
        }
    }

    pub fn merge_popup_scope_options(&self) -> Option<(String, String, bool)> {
        if self.merge_posts_comment() {
            return None;
        }
        let Some(MergePopupMode::Single {
            pr,
            stack_top: Some(top),
            merge_stack,
            ..
        }) = &self.merge_state.mode
        else {
            return None;
        };
        let pr_idx = self.pr_index_by_key(pr)?;
        let top_idx = self.pr_index_by_key(top)?;
        let current = &self.pull_requests[pr_idx];
        let top_pr = &self.pull_requests[top_idx];

        let current_below =
            crate::types::stack_open_members_below(pr_idx, &self.pull_requests).len();
        let current_pos = current.stack_position.unwrap_or(1) as usize;
        let single_label = if current_pos <= 1 {
            format!("This PR (#{})", current.number)
        } else if current_below + 1 == current_pos {
            format!("Up to #{} ({current_pos} PRs)", current.number)
        } else {
            format!("Up to #{}", current.number)
        };

        let top_below = crate::types::stack_open_members_below(top_idx, &self.pull_requests).len();
        let top_pos = top_pr.stack_position.unwrap_or(1) as usize;
        let stack_label = if top_pos > 1 && top_below + 1 == top_pos {
            format!("Stack up to #{} ({top_pos} PRs)", top_pr.number)
        } else {
            format!("Stack up to #{}", top_pr.number)
        };

        Some((single_label, stack_label, *merge_stack))
    }

    fn merge_stack_warnings_for_index(&self, target: usize) -> Vec<String> {
        let Some(pr) = self.pull_requests.get(target) else {
            return Vec::new();
        };
        let mut warnings = Vec::new();

        let below = crate::types::stack_open_members_below(target, &self.pull_requests).len();
        let position = pr.stack_position.unwrap_or(1) as usize;
        // `position` keeps counting merged members, and the Involved-scoped
        // list can be missing members of somebody else's stack — so an in-list
        // count short of `position - 1` cannot tell "already merged" from
        // "not visible". Claim a number only when the list accounts for the
        // whole prefix; otherwise say what merges without pretending to count.
        if position > 1 && below + 1 == position {
            warnings.push(format!("Merges {position} PRs down to the stack base"));
        } else if position > 1 {
            warnings.push("Merges every open PR below this one in the stack".to_string());
        }

        // A true merge commit keeps this PR's commits reachable from the base
        // branch, so only the history-rewriting methods strand the PRs above.
        if matches!(
            self.merge_state.method,
            MergeMethod::Squash | MergeMethod::Rebase
        ) {
            let above = crate::types::stack_dependents_above_count(target, &self.pull_requests);
            if above > 0 {
                warnings.push(if pr.stack_number.is_some() {
                    format!(
                        "{above} PR(s) stacked on this one will need `gh stack sync` after merge"
                    )
                } else {
                    // The count follows the whole dependency chain, not just
                    // direct children of this branch.
                    format!("{above} dependent PR(s) will need a rebase after merge")
                });
            }
        }
        warnings
    }

    /// Warning lines for the merge popup when the target PR sits in a stack:
    /// what merges along with it (below) and what gets stranded (above).
    pub fn merge_stack_warnings(&self) -> Vec<String> {
        match &self.merge_state.mode {
            Some(MergePopupMode::Single {
                pr,
                stack_top,
                merge_stack,
                ..
            }) => {
                let key = if *merge_stack {
                    stack_top.as_ref().unwrap_or(pr)
                } else {
                    pr
                };
                self.pr_index_by_key(key)
                    .map(|idx| self.merge_stack_warnings_for_index(idx))
                    .unwrap_or_default()
            }
            Some(MergePopupMode::Multiple { targets, .. }) => {
                if targets.len() == 1 {
                    return self
                        .pr_index_by_key(&targets[0])
                        .map(|idx| self.merge_stack_warnings_for_index(idx))
                        .unwrap_or_default();
                }
                let mut warnings = Vec::new();
                let mut summary_items = Vec::new();
                let mut above_warnings = Vec::new();
                for key in targets {
                    let Some(idx) = self.pr_index_by_key(key) else {
                        continue;
                    };
                    let pr = &self.pull_requests[idx];
                    let below =
                        crate::types::stack_open_members_below(idx, &self.pull_requests).len();
                    let position = pr.stack_position.unwrap_or(1) as usize;
                    let item = if pr.stack_number.is_some() && position > 1 {
                        if below + 1 == position {
                            format!("#{} (stack, {position} PRs)", pr.number)
                        } else {
                            format!("#{} (stack)", pr.number)
                        }
                    } else {
                        format!("#{}", pr.number)
                    };
                    summary_items.push(item);

                    if matches!(
                        self.merge_state.method,
                        MergeMethod::Squash | MergeMethod::Rebase
                    ) {
                        let above =
                            crate::types::stack_dependents_above_count(idx, &self.pull_requests);
                        if above > 0 {
                            above_warnings.push(if pr.stack_number.is_some() {
                                format!(
                                    "#{}: {above} PR(s) stacked on this one will need `gh stack sync` after merge",
                                    pr.number
                                )
                            } else {
                                format!(
                                    "#{}: {above} dependent PR(s) will need a rebase after merge",
                                    pr.number
                                )
                            });
                        }
                    }
                }
                if !summary_items.is_empty() {
                    warnings.push(format!("Targets: {}", summary_items.join(", ")));
                }
                warnings.extend(above_warnings);
                warnings
            }
            None => self
                .merge_target_pr_index()
                .map(|idx| self.merge_stack_warnings_for_index(idx))
                .unwrap_or_default(),
        }
    }

    pub fn bg_refreshing(&self) -> bool {
        self.bg_refreshing
    }

    /// Age of the PR list on screen, once it is old enough to mean refreshes
    /// are failing or backing off rather than merely between polls.
    pub fn pr_list_stale_label(&self) -> Option<String> {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        pr_list_stale_label(
            self.pr_list_fetched_at,
            now,
            self.config.refresh.effective_pr_list_secs(),
        )
    }

    pub fn show_line_comments(&self) -> bool {
        self.show_line_comments
    }

    pub fn hide_resolved_comments(&self) -> bool {
        self.hide_resolved_comments
    }

    pub fn syntax_set(&self) -> &'static SyntaxSet {
        syntax_set()
    }

    pub fn theme(&self) -> &Theme {
        &self.theme
    }

    pub fn collapsed_dirs(&self) -> &HashSet<String> {
        &self.collapsed_dirs
    }

    pub fn focused_dir(&self) -> Option<&str> {
        self.focused_dir.as_deref()
    }

    pub fn pr_commits(&self) -> &[PrCommit] {
        &self.pr_commits
    }

    pub fn timeline(&self) -> &[TimelineEntry] {
        &self.timeline
    }

    #[cfg(test)]
    pub(crate) fn set_timeline_for_test(&mut self, timeline: Vec<TimelineEntry>) {
        self.timeline = timeline;
    }

    pub fn commit_range(&self) -> &CommitRange {
        &self.commit_range
    }

    /// Recent cross-file jump trail ending at the current file (deduplicated).
    /// Empty unless the user has jumped across at least two distinct files.
    pub(crate) fn navigation_trail_files(&self) -> Vec<usize> {
        let len = self.diff_files.len();
        if len == 0 || self.diff_file_index >= len {
            return Vec::new();
        }
        let mut trail: Vec<usize> = Vec::new();
        for &(file_idx, _) in self.jump_list.iter().take(self.jump_list_pos) {
            if file_idx < len && trail.last() != Some(&file_idx) {
                trail.push(file_idx);
            }
        }
        if trail.last() != Some(&self.diff_file_index) {
            trail.push(self.diff_file_index);
        }
        if trail.len() < 2 {
            return Vec::new();
        }
        if trail.len() > 4 {
            trail.drain(0..(trail.len() - 4));
        }
        trail
    }

    pub(crate) fn current_file_relations(&self) -> crate::review_overview::FileRelations {
        let files = self.diff_files();
        if self.diff_file_index >= files.len() {
            return crate::review_overview::FileRelations::default();
        }
        let edges = self.cached_import_edges();
        let visible = self.visible_files();
        crate::review_overview::build_file_relations(
            self.diff_file_index,
            files,
            self.moved_code(),
            &edges,
            &visible,
            self.diff_ignore_whitespace,
        )
    }

    pub(crate) fn has_diff_context_bar(&self) -> bool {
        if self.pr_panel_view != PrPanelView::None
            || self.markdown_preview_open
            || self.diff_file_index >= self.diff_files.len()
        {
            return false;
        }
        if matches!(self.commit_range, CommitRange::Single(idx) if idx < self.pr_commits.len()) {
            return true;
        }
        if !self.navigation_trail_files().is_empty() {
            return true;
        }
        if self.cursor_control_context().is_some() {
            return true;
        }
        !self.current_file_relations().is_empty()
    }

    pub fn commit_selector_open(&self) -> bool {
        self.commit_selector_open
    }

    pub fn line_commit_popup_open(&self) -> bool {
        self.line_commit_popup_open
    }

    pub fn line_commit(&self) -> Option<&PrCommit> {
        self.line_commit.as_ref()
    }

    pub fn commit_selector_index(&self) -> usize {
        self.commit_selector_index
    }

    pub fn comment_selection_anchor(&self) -> Option<usize> {
        self.comment_selection_anchor
    }

    pub fn flash_message(&self) -> Option<&str> {
        self.flash_message.as_ref().map(|(msg, _)| msg.as_str())
    }

    pub fn last_review_sha(&self) -> Option<&str> {
        self.last_review_sha.as_deref()
    }

    pub(crate) fn image_picker_ref(&self) -> Option<&ratatui_image::picker::Picker> {
        self.images
            .picker
            .as_ref()
            .and_then(|picker| picker.as_ref())
    }

    pub(crate) fn image_viewer_url(&self) -> Option<&str> {
        self.images.viewer_url.as_deref()
    }

    pub(crate) fn image_cache(&self) -> &RefCell<ImageCache> {
        &self.images.cache
    }

    pub(crate) fn snippet_cache(&self) -> &RefCell<LruCache<String, SnippetState>> {
        &self.snippet_cache
    }

    #[cfg(test)]
    pub(crate) fn insert_test_snippet(&self, url: String, state: SnippetState) {
        self.snippet_cache.borrow_mut().insert(url, state);
    }

    pub(crate) fn is_content_loading(&self) -> bool {
        let image_loading = self
            .images
            .cache
            .borrow_mut()
            .iter_mut()
            .any(|(_, state)| matches!(state, ImageState::Loading { .. }))
            || !self.images.in_flight.borrow().is_empty();
        let snippet_loading = self
            .snippet_cache
            .borrow_mut()
            .iter_mut()
            .any(|(_, state)| matches!(state, SnippetState::Loading))
            || !self.snippet_fetch_queue.borrow().is_empty();
        let ci_log_loading = self
            .ci_popup
            .log_cache
            .borrow_mut()
            .iter_mut()
            .any(|(_, state)| matches!(state, CiLogState::Loading))
            || !self.ci_popup.log_fetch_queue.borrow().is_empty();

        image_loading || snippet_loading || ci_log_loading
    }

    pub fn comments_version(&self) -> usize {
        self.versions.comments()
    }

    pub fn render_cache(&self) -> &RefCell<RenderCache> {
        self.render_cache.borrow_mut().set_current(
            self.diff_file_index,
            self.versions.files(),
            self.versions.comments(),
        );
        &self.render_cache
    }

    pub fn has_local_worktree(&self, branch: &str) -> bool {
        self.local_worktrees.iter().any(|(_, name)| name == branch)
    }

    pub(super) fn current_pr_has_local_worktree(&self) -> bool {
        let pr = match self.screen {
            Screen::Review(idx) => self.pull_requests.get(idx),
            Screen::List => self.pull_requests.get(self.selected_index),
        };
        let Some(pr) = pr else { return false };
        self.has_local_worktree(&pr.head_ref_name)
    }

    pub(super) fn activate_current_pr_worktree_if_available(&mut self) -> bool {
        if self.worktree_path.is_some() {
            return true;
        }
        if !self.current_pr_has_local_worktree() {
            return false;
        }

        let pr = match self.screen {
            Screen::Review(idx) => self.pull_requests.get(idx),
            Screen::List => self.pull_requests.get(self.selected_index),
        };
        let Some(pr) = pr else { return false };
        let Some(path) =
            crate::local::worktree_path_for_branch(&self.local_repo, &pr.head_ref_name)
        else {
            return false;
        };
        self.worktree_path = Some(path);
        true
    }

    pub fn show_whitespace(&self) -> bool {
        self.show_whitespace
    }

    pub fn diff_wrap_lines(&self) -> bool {
        self.diff_wrap_lines
    }

    pub(crate) fn side_ribbon_mode(&self) -> crate::ui::review_view::SideRibbonMode {
        self.side_ribbon_mode
    }

    pub fn lockfile_raw_mode(&self) -> bool {
        self.lockfile_raw_mode
    }

    pub fn file_source_for_highlight(&self, file_path: &str) -> Option<String> {
        let root = self
            .worktree_path
            .as_deref()
            .or_else(|| self.local_mode.then_some(self.local_repo.root.as_path()))?;
        crate::local::read_file_content(root, file_path)
    }

    pub fn line_length_indicator(&self) -> Option<usize> {
        self.config.ui.review.line_length_indicator
    }

    pub fn markdown_lazy_render(&self) -> bool {
        self.config.ui.review.markdown_lazy_render
    }

    pub fn density_mode(&self) -> DensityMode {
        self.density_mode
    }

    pub fn adaptive_fold_expanded(&self) -> &HashSet<(usize, usize)> {
        &self.adaptive_fold_expanded
    }

    pub fn density_fold_expanded(&self) -> &HashSet<(usize, usize)> {
        &self.density_fold_expanded
    }

    pub fn is_indent_fold_expanded(&self, file_index: usize, block_start: usize) -> bool {
        self.indent_fold_expanded
            .contains(&(file_index, block_start))
    }

    pub fn indent_fold_expanded(&self) -> &HashSet<(usize, usize)> {
        &self.indent_fold_expanded
    }

    pub fn current_file_forces_unified(&self) -> bool {
        self.diff_files()
            .get(self.diff_file_index)
            .is_some_and(|file| file.is_one_sided())
    }

    pub(crate) fn renders_side_by_side(&self, panel_width: u16) -> bool {
        self.diff_view_mode == DiffViewMode::SideBySide
            && !self.current_file_forces_unified()
            && panel_width >= SIDE_BY_SIDE_MIN_PANEL_WIDTH
    }

    pub(crate) fn current_review_diff_panel_width(&self) -> u16 {
        let (cols, rows) = self.terminal_size();
        let content_width = self
            .content_area(ratatui::layout::Rect::new(0, 0, cols, rows))
            .width;
        crate::ui::review_view::review_diff_panel_width(content_width, self.review_sidebar_open)
    }

    pub fn diff_view_mode(&self) -> DiffViewMode {
        self.diff_view_mode
    }

    pub fn adaptive_context(&self) -> bool {
        self.adaptive_context
    }

    pub(crate) fn agent_summary_counts(&self) -> (usize, usize, usize) {
        let total = self.available_background_agents.len();
        let mut working = 0usize;
        let mut blocked = 0usize;
        for identity in &self.available_background_agents {
            match self
                .background_agent_states
                .get(identity)
                .map(String::as_str)
            {
                Some("blocked") => blocked += 1,
                Some("done") => {}
                _ => working += 1,
            }
        }
        (total, working, blocked)
    }

    pub fn local_mode(&self) -> bool {
        self.local_mode
    }

    pub(crate) fn local_diff_mode(&self) -> local::LocalDiffMode {
        self.local_diff_mode
    }

    pub fn marked_prs(&self) -> &HashSet<usize> {
        &self.marked_prs
    }

    pub(crate) fn ensure_visible_user_colors_cached(&self, visible: &Rc<Vec<usize>>) {
        {
            let key = self.session_user_colors_key.borrow();
            if let Some((cached_visible, cached_version)) = key.as_ref()
                && Rc::ptr_eq(cached_visible, visible)
                && *cached_version == self.versions.prs()
            {
                return;
            }
        }
        let mut session_colors = self.session_user_colors.borrow_mut();
        for &index in visible.iter() {
            let Some(pr) = self.pull_requests.get(index) else {
                continue;
            };
            for login in std::iter::once(&pr.author).chain(pr.assignees.iter()) {
                if !session_colors.contains_key(login) {
                    let color = session_user_color(session_colors.len());
                    session_colors.insert(login.clone(), color);
                }
            }
        }
        *self.session_user_colors_key.borrow_mut() =
            Some((Rc::clone(visible), self.versions.prs()));
    }

    pub(crate) fn session_user_colors(&self) -> std::cell::Ref<'_, HashMap<String, Color>> {
        self.session_user_colors.borrow()
    }

    pub fn visible_user_colors(&self, visible: &[usize]) -> HashMap<String, Color> {
        let mut session_colors = self.session_user_colors.borrow_mut();
        let mut visible_colors = HashMap::new();

        for &index in visible {
            let Some(pr) = self.pull_requests.get(index) else {
                continue;
            };

            for login in std::iter::once(&pr.author).chain(pr.assignees.iter()) {
                let color = if let Some(color) = session_colors.get(login).copied() {
                    color
                } else {
                    let color = session_user_color(session_colors.len());
                    session_colors.insert(login.clone(), color);
                    color
                };

                visible_colors.entry(login.clone()).or_insert(color);
            }
        }

        visible_colors
    }
}

fn session_user_color(index: usize) -> Color {
    // Farthest-first Oklab spacing keeps short prefixes distinct; varying
    // lightness also separates authors whose hues are close.
    const DARK_PALETTE: [Color; 32] = [
        Color::Rgb(240, 117, 117),
        Color::Rgb(119, 248, 119),
        Color::Rgb(119, 141, 248),
        Color::Rgb(190, 214, 239),
        Color::Rgb(248, 119, 248),
        Color::Rgb(251, 251, 177),
        Color::Rgb(248, 184, 119),
        Color::Rgb(129, 207, 155),
        Color::Rgb(233, 165, 199),
        Color::Rgb(116, 186, 220),
        Color::Rgb(119, 248, 226),
        Color::Rgb(194, 129, 207),
        Color::Rgb(203, 220, 116),
        Color::Rgb(207, 155, 129),
        Color::Rgb(248, 119, 184),
        Color::Rgb(177, 177, 251),
        Color::Rgb(239, 214, 190),
        Color::Rgb(129, 155, 207),
        Color::Rgb(198, 239, 190),
        Color::Rgb(251, 177, 251),
        Color::Rgb(116, 220, 220),
        Color::Rgb(216, 148, 249),
        Color::Rgb(226, 248, 119),
        Color::Rgb(184, 119, 248),
        Color::Rgb(207, 129, 155),
        Color::Rgb(130, 237, 166),
        Color::Rgb(249, 148, 148),
        Color::Rgb(184, 245, 245),
        Color::Rgb(116, 220, 116),
        Color::Rgb(165, 148, 249),
        Color::Rgb(214, 190, 239),
        Color::Rgb(224, 190, 174),
    ];
    const LIGHT_PALETTE: [Color; 32] = [
        Color::Rgb(184, 38, 44),
        Color::Rgb(28, 126, 56),
        Color::Rgb(34, 72, 184),
        Color::Rgb(42, 102, 146),
        Color::Rgb(152, 42, 156),
        Color::Rgb(142, 102, 12),
        Color::Rgb(176, 84, 18),
        Color::Rgb(24, 118, 92),
        Color::Rgb(164, 52, 110),
        Color::Rgb(22, 104, 148),
        Color::Rgb(18, 122, 118),
        Color::Rgb(122, 56, 150),
        Color::Rgb(102, 118, 22),
        Color::Rgb(148, 76, 46),
        Color::Rgb(178, 38, 102),
        Color::Rgb(68, 66, 176),
        Color::Rgb(138, 92, 46),
        Color::Rgb(54, 88, 156),
        Color::Rgb(54, 122, 50),
        Color::Rgb(142, 52, 146),
        Color::Rgb(20, 116, 128),
        Color::Rgb(118, 52, 176),
        Color::Rgb(92, 122, 18),
        Color::Rgb(100, 48, 180),
        Color::Rgb(156, 56, 86),
        Color::Rgb(26, 124, 72),
        Color::Rgb(174, 52, 54),
        Color::Rgb(28, 114, 122),
        Color::Rgb(38, 124, 42),
        Color::Rgb(84, 60, 176),
        Color::Rgb(110, 72, 152),
        Color::Rgb(136, 78, 56),
    ];
    let palette = if crate::ui::theme::is_light() {
        &LIGHT_PALETTE
    } else {
        &DARK_PALETTE
    };
    if let Some(&color) = palette.get(index) {
        return color;
    }
    let hue = ((index as u32).reverse_bits() as f32 / u32::MAX as f32) * 360.0;
    if crate::ui::theme::is_light() {
        crate::ui::hsl_to_rgb(hue, 0.72, 0.38)
    } else {
        crate::ui::hsl_to_rgb(hue, 0.80, 0.74)
    }
}

fn pr_list_stale_label(fetched_at: u64, now: u64, interval_secs: u64) -> Option<String> {
    if fetched_at == 0 {
        return None;
    }
    let age = now.checked_sub(fetched_at)?;
    if age < interval_secs.max(1).saturating_mul(2) {
        return None;
    }
    Some(if age >= 3_600 {
        format!("{}h", age / 3_600)
    } else {
        format!("{}m", (age / 60).max(1))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pr_list_age_is_reported_only_once_refreshes_have_clearly_stopped_landing() {
        assert_eq!(
            pr_list_stale_label(1_000, 1_059, 30),
            None,
            "within two intervals"
        );
        assert_eq!(pr_list_stale_label(1_000, 1_060, 30).as_deref(), Some("1m"));
        assert_eq!(
            pr_list_stale_label(1_000, 1_000 + 3 * 3_600 + 120, 30).as_deref(),
            Some("3h")
        );
        assert_eq!(
            pr_list_stale_label(0, 5_000, 30),
            None,
            "nothing fetched yet"
        );
        assert_eq!(pr_list_stale_label(2_000, 1_000, 30), None, "clock skew");
    }
    use crate::types::ReviewState;

    fn make_pr(author: &str) -> PullRequest {
        PullRequest {
            owner: "owner".to_string(),
            repo: "repo".to_string(),
            number: 1,
            title: "title".to_string(),
            body: String::new(),
            author: author.to_string(),
            is_author: false,
            is_assignee: false,
            state: crate::types::PrState::Open,
            created_at: "2026-03-07T09:00:00Z".to_string(),
            updated_at: "2026-03-07T10:14:00Z".to_string(),
            closed_at: None,
            checks_state: crate::types::ChecksState::Pending,
            status_hydrated: false,
            details_hydrated: false,
            labels: Vec::new(),
            review_state: ReviewState::Other,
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

    fn warnings_test_app(prs: Vec<PullRequest>, selected: usize) -> App {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        app.pull_requests = prs;
        app.selected_index = selected;
        app
    }

    fn stacked_pr(number: u64, stack_number: u64, stack_position: u64) -> PullRequest {
        let mut pr = PullRequest::for_test("owner", "repo", number);
        pr.stack_number = Some(stack_number);
        pr.stack_position = Some(stack_position);
        pr
    }

    #[test]
    fn merge_stack_warnings_is_empty_for_a_plain_pr() {
        let app = warnings_test_app(vec![PullRequest::for_test("owner", "repo", 1)], 0);
        assert_eq!(app.merge_stack_warnings(), Vec::<String>::new());
    }

    #[test]
    fn merge_stack_warnings_counts_the_members_merged_below() {
        let app = warnings_test_app(
            vec![
                stacked_pr(11, 100, 1),
                stacked_pr(12, 100, 2),
                stacked_pr(13, 100, 3),
            ],
            2,
        );
        assert_eq!(
            app.merge_stack_warnings(),
            vec!["Merges 3 PRs down to the stack base".to_string()]
        );
    }

    /// A member below can be missing from the list because it merged already
    /// or because the Involved scope never fetched it — either way a
    /// confident-but-short count would lie, so no number is claimed.
    #[test]
    fn merge_stack_warnings_refuses_to_undercount_missing_members() {
        let app = warnings_test_app(vec![stacked_pr(13, 100, 3), stacked_pr(12, 100, 2)], 0);
        assert_eq!(
            app.merge_stack_warnings(),
            vec!["Merges every open PR below this one in the stack".to_string()]
        );
    }

    #[test]
    fn merge_stack_warnings_points_prs_above_at_stack_sync_for_squash() {
        let mut app = warnings_test_app(
            vec![
                stacked_pr(11, 100, 1),
                stacked_pr(12, 100, 2),
                stacked_pr(13, 100, 3),
            ],
            0,
        );
        app.merge_state.method = MergeMethod::Squash;
        assert_eq!(
            app.merge_stack_warnings(),
            vec!["2 PR(s) stacked on this one will need `gh stack sync` after merge".to_string()]
        );
    }

    /// Members above that the Involved-scoped list never fetched still count:
    /// the stack metadata (`size - position`) is the source of truth.
    #[test]
    fn merge_stack_warnings_counts_prs_above_missing_from_the_list() {
        let mut bottom = stacked_pr(11, 100, 1);
        bottom.stack_size = Some(3);
        let mut app = warnings_test_app(vec![bottom], 0);
        app.merge_state.method = MergeMethod::Squash;
        assert_eq!(
            app.merge_stack_warnings(),
            vec!["2 PR(s) stacked on this one will need `gh stack sync` after merge".to_string()]
        );
    }

    #[test]
    fn merge_stack_warnings_shows_both_directions_for_a_mid_stack_pr() {
        let mut app = warnings_test_app(
            vec![
                stacked_pr(11, 100, 1),
                stacked_pr(12, 100, 2),
                stacked_pr(13, 100, 3),
            ],
            1,
        );
        app.merge_state.method = MergeMethod::Squash;
        assert_eq!(
            app.merge_stack_warnings(),
            vec![
                "Merges 2 PRs down to the stack base".to_string(),
                "1 PR(s) stacked on this one will need `gh stack sync` after merge".to_string(),
            ]
        );
    }

    #[test]
    fn merge_stack_warnings_warns_above_for_rebase_method_too() {
        let mut app = warnings_test_app(vec![stacked_pr(11, 100, 1), stacked_pr(12, 100, 2)], 0);
        app.merge_state.method = MergeMethod::Rebase;
        assert_eq!(
            app.merge_stack_warnings(),
            vec!["1 PR(s) stacked on this one will need `gh stack sync` after merge".to_string()]
        );
    }

    /// The below warning is about what the async merge API merges, which does
    /// not depend on the merge method — only the above warning does.
    #[test]
    fn merge_stack_warnings_keeps_the_below_warning_for_merge_commits() {
        let mut app = warnings_test_app(vec![stacked_pr(12, 100, 2), stacked_pr(11, 100, 1)], 0);
        app.merge_state.method = MergeMethod::Merge;
        assert_eq!(
            app.merge_stack_warnings(),
            vec!["Merges 2 PRs down to the stack base".to_string()]
        );
    }

    /// A true merge commit keeps the parent's commits reachable from the base
    /// branch, so the PRs above survive without a rebase — no warning.
    #[test]
    fn merge_stack_warnings_drops_the_above_warning_for_merge_commits() {
        let mut app = warnings_test_app(
            vec![
                stacked_pr(11, 100, 1),
                stacked_pr(12, 100, 2),
                stacked_pr(13, 100, 3),
            ],
            0,
        );
        app.merge_state.method = MergeMethod::Merge;
        assert_eq!(app.merge_stack_warnings(), Vec::<String>::new());
    }

    /// Legacy base-chained PRs are outside any official stack, so
    /// `gh stack sync` cannot help them — suggest a plain rebase instead.
    #[test]
    fn merge_stack_warnings_uses_rebase_wording_for_legacy_chains() {
        let mut parent = PullRequest::for_test("owner", "repo", 1);
        parent.head_ref_name = "parent-branch".to_string();
        let mut child = PullRequest::for_test("owner", "repo", 2);
        child.base_ref_name = "parent-branch".to_string();
        let app = warnings_test_app(vec![parent, child], 0);
        assert_eq!(
            app.merge_stack_warnings(),
            vec!["1 dependent PR(s) will need a rebase after merge".to_string()]
        );
    }

    #[test]
    fn merge_popup_title_and_scope_options_reflect_stack_and_batch_modes() {
        let mut pr1 = stacked_pr(11, 100, 1);
        pr1.is_author = true;
        let mut pr2 = stacked_pr(12, 100, 2);
        pr2.is_author = true;
        let mut pr3 = PullRequest::for_test("owner", "repo", 20);
        pr3.is_author = true;
        let mut app = warnings_test_app(vec![pr1, pr2, pr3], 0);

        app.open_merge_popup_for_index(0, false, false);
        assert!(app.merge_popup_has_stack_toggle());
        assert_eq!(app.merge_popup_title(), " Merge ");
        assert_eq!(
            app.merge_popup_scope_options(),
            Some((
                "This PR (#11)".to_string(),
                "Stack up to #12 (2 PRs)".to_string(),
                false,
            ))
        );
        assert_eq!(
            app.merge_stack_warnings(),
            vec!["1 PR(s) stacked on this one will need `gh stack sync` after merge".to_string()]
        );

        app.open_merge_popup_for_index(0, true, false);
        assert_eq!(app.merge_popup_title(), " Merge Stack ");
        assert_eq!(
            app.merge_popup_scope_options(),
            Some((
                "This PR (#11)".to_string(),
                "Stack up to #12 (2 PRs)".to_string(),
                true,
            ))
        );
        assert_eq!(
            app.merge_stack_warnings(),
            vec!["Merges 2 PRs down to the stack base".to_string()]
        );

        app.marked_prs = [0, 1].into_iter().collect();
        app.open_merge_popup_for_marked_prs();
        assert!(!app.merge_popup_has_stack_toggle());
        assert_eq!(app.merge_popup_title(), " Merge Stack ");
        assert_eq!(
            app.merge_stack_warnings(),
            vec!["Merges 2 PRs down to the stack base".to_string()]
        );

        app.marked_prs = [0, 1, 2].into_iter().collect();
        app.open_merge_popup_for_marked_prs();
        assert_eq!(app.merge_popup_title(), " Merge (3 PRs) ");
        assert_eq!(
            app.merge_stack_warnings(),
            vec!["Targets: #12 (stack, 2 PRs), #20".to_string()]
        );

        app.pull_requests[2].auto_merge_enabled = true;
        app.open_merge_popup_for_index(2, false, false);
        assert_eq!(app.merge_popup_title(), " Comment ");
        assert!(!app.merge_popup_has_stack_toggle());
        assert_eq!(app.merge_popup_scope_options(), None);
    }

    #[test]
    fn consume_comment_post_flash_message_prefers_posted_over_updated() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        app.tick_count = 10;
        app.comment_post_flash_pending = true;

        app.consume_comment_post_flash_message();

        assert_eq!(app.flash_message(), Some("Comment posted"));
        assert!(!app.comment_post_flash_pending);
    }

    #[test]
    fn current_file_forces_unified_ignores_expanded_context_for_modified_file() {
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
        app.expanded_ranges
            .insert((0, ContextExpandTarget::above(0)), vec!["line".to_string()]);

        assert!(!app.current_file_forces_unified());
    }

    #[test]
    fn current_file_forces_unified_for_one_sided_file() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        app.diff_files = vec![DiffFile::from_status("src/lib.rs", "added")];

        assert!(app.current_file_forces_unified());
    }

    #[test]
    fn renders_side_by_side_needs_a_wide_panel_and_a_two_sided_file() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        app.diff_view_mode = DiffViewMode::SideBySide;
        app.diff_files = vec![DiffFile::from_patch(
            "src/lib.rs",
            "@@ -1,1 +1,1 @@\n-old\n+new",
            "modified",
        )];

        assert!(!app.renders_side_by_side(46));
        assert!(!app.renders_side_by_side(SIDE_BY_SIDE_MIN_PANEL_WIDTH - 1));
        assert!(app.renders_side_by_side(SIDE_BY_SIDE_MIN_PANEL_WIDTH));
        assert!(app.renders_side_by_side(160));

        app.diff_view_mode = DiffViewMode::Unified;
        assert!(!app.renders_side_by_side(160));

        app.diff_view_mode = DiffViewMode::SideBySide;
        app.diff_files = vec![DiffFile::from_status("src/lib.rs", "added")];
        assert!(!app.renders_side_by_side(160));
    }

    #[test]
    fn visible_user_colors_keeps_same_color_within_session() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        app.pull_requests = vec![make_pr("alice"), make_pr("bob"), make_pr("carol")];

        let first = app.visible_user_colors(&[0, 1]);
        let second = app.visible_user_colors(&[2, 0]);

        assert_eq!(first.get("alice"), second.get("alice"));
    }

    #[test]
    fn visible_user_colors_assigns_the_same_color_to_an_assignee_and_author() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        let mut alice = make_pr("alice");
        alice.assignees = vec!["bob".to_string()];
        app.pull_requests = vec![alice, make_pr("bob")];

        let as_assignee = app.visible_user_colors(&[0]);
        let as_author = app.visible_user_colors(&[1]);

        assert_eq!(as_assignee.get("bob"), as_author.get("bob"));
        assert!(as_assignee.contains_key("bob"));
    }

    #[test]
    fn visible_user_colors_remains_unique_for_many_authors() {
        use std::collections::HashSet;

        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        app.pull_requests = (0..128).map(|i| make_pr(&format!("author-{i}"))).collect();

        let colors = app.visible_user_colors(&(0..128).collect::<Vec<_>>());
        let unique: HashSet<_> = colors.values().copied().collect();

        assert_eq!(colors.len(), 128);
        assert_eq!(unique.len(), 128);
    }

    fn linear_rgb(color: Color) -> [f64; 3] {
        let Color::Rgb(r, g, b) = color else {
            panic!("author color should be rgb");
        };
        [r, g, b].map(|channel| {
            let value = f64::from(channel) / 255.0;
            if value <= 0.04045 {
                value / 12.92
            } else {
                ((value + 0.055) / 1.055).powf(2.4)
            }
        })
    }

    // https://bottosson.github.io/posts/oklab/#converting-from-linear-srgb-to-oklab
    fn oklab(color: Color) -> [f64; 3] {
        let [r, g, b] = linear_rgb(color);
        let l = (0.4122214708 * r + 0.5363325363 * g + 0.0514459929 * b).cbrt();
        let m = (0.2119034982 * r + 0.6806995451 * g + 0.1073969566 * b).cbrt();
        let s = (0.0883024619 * r + 0.2817188376 * g + 0.6299787005 * b).cbrt();
        [
            0.2104542553 * l + 0.7936177850 * m - 0.0040720468 * s,
            1.9779984951 * l - 2.4285922050 * m + 0.4505937099 * s,
            0.0259040371 * l + 0.7827717662 * m - 0.8086757660 * s,
        ]
    }

    #[test]
    fn session_user_colors_stay_distinct_as_more_authors_appear() {
        for (count, minimum_distance) in [(8, 0.12), (16, 0.09), (32, 0.06)] {
            for index in 0..count {
                for previous in 0..index {
                    let distance = oklab(session_user_color(index))
                        .into_iter()
                        .zip(oklab(session_user_color(previous)))
                        .map(|(a, b)| (a - b).powi(2))
                        .sum::<f64>()
                        .sqrt();
                    assert!(
                        distance >= minimum_distance,
                        "authors {previous} and {index} are too similar: {distance:.4}"
                    );
                }
            }
        }
    }

    #[test]
    fn session_user_colors_are_readable_on_selected_rows() {
        let luminance = |color| {
            let [r, g, b] = linear_rgb(color);
            0.2126 * r + 0.7152 * g + 0.0722 * b
        };
        let background = luminance(crate::ui::theme::selected_row_bg());
        for index in 0..128 {
            let contrast = (luminance(session_user_color(index)) + 0.05) / (background + 0.05);
            assert!(
                contrast >= 4.5,
                "author {index} has low contrast: {contrast}"
            );
        }
    }

    #[test]
    fn session_user_color_avoids_dark_rgb_values() {
        for index in 0..32 {
            let Color::Rgb(r, g, b) = session_user_color(index) else {
                panic!("author color should be rgb");
            };

            assert!(r >= 112, "red too dark at {index}: {r}");
            assert!(g >= 112, "green too dark at {index}: {g}");
            assert!(b >= 112, "blue too dark at {index}: {b}");
        }
    }

    #[test]
    fn session_user_color_is_not_gray() {
        for index in 0..32 {
            let Color::Rgb(r, g, b) = session_user_color(index) else {
                panic!("author color should be rgb");
            };
            let min = r.min(g).min(b);
            let max = r.max(g).max(b);

            assert!(
                max - min >= 48,
                "color too gray at {index}: ({r}, {g}, {b})"
            );
        }
    }

    #[test]
    fn session_user_colors_are_readable_in_light_mode() {
        crate::ui::theme::with_mode(crate::ui::theme::ThemeMode::Light, || {
            for index in 0..40 {
                let Color::Rgb(r, g, b) = session_user_color(index) else {
                    panic!("author color should be rgb");
                };
                let luma = r as f32 * 0.299 + g as f32 * 0.587 + b as f32 * 0.114;
                assert!(
                    luma <= 140.0,
                    "light-mode author color too bright at {index}: ({r}, {g}, {b}) luma={luma}"
                );
            }
        });
    }

    #[test]
    fn content_loading_is_reported_for_each_cache() {
        fn make_app() -> App {
            App::new_test(crate::local::LocalRepo {
                root: std::path::PathBuf::from("/tmp/repo"),
                owner: "owner".to_string(),
                repo: "repo".to_string(),
            })
        }

        let app = make_app();
        assert!(!app.is_content_loading());

        app.images
            .cache
            .borrow_mut()
            .insert("image".to_string(), ImageState::Loading { attempts: 0 });
        assert!(app.is_content_loading());

        let app = make_app();
        app.snippet_cache
            .borrow_mut()
            .insert("snippet".to_string(), SnippetState::Loading);
        assert!(app.is_content_loading());

        let app = make_app();
        app.ci_popup
            .log_cache
            .borrow_mut()
            .insert("log".to_string(), CiLogState::Loading);
        assert!(app.is_content_loading());
    }

    #[test]
    fn merge_other_author_warnings_are_empty_for_own_pr_and_comment_mode() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        let mut own = PullRequest::for_test("owner", "repo", 10);
        own.is_author = true;
        own.author = "me".to_string();
        app.pull_requests = vec![own];
        app.open_merge_popup_for_index(0, false, false);

        assert!(app.merge_other_author_warnings().is_empty());
        assert_eq!(app.merge_popup_title(), " Merge ");

        app.pull_requests[0].is_author = false;
        app.pull_requests[0].author = "dependabot[bot]".to_string();
        app.pull_requests[0].auto_merge_enabled = true;
        app.open_merge_popup_for_index(0, false, false);

        assert!(app.merge_posts_comment());
        assert!(app.merge_other_author_warnings().is_empty());
        assert_eq!(app.merge_popup_title(), " Comment ");
    }

    #[test]
    fn merge_other_author_warnings_name_author_title_and_confirmation_for_single_pr() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        let mut pr = PullRequest::for_test("owner", "repo", 42);
        pr.is_author = false;
        pr.author = "dependabot[bot]".to_string();
        pr.title = "Bump serde from 1.0 to 1.1".to_string();
        app.pull_requests = vec![pr];
        app.open_merge_popup_for_index(0, false, false);

        let warnings = app.merge_other_author_warnings();
        assert_eq!(warnings.len(), 3);
        assert!(warnings[0].contains("#42"));
        assert!(warnings[0].contains("@dependabot[bot]"));
        assert!(warnings[1].contains("Bump serde from 1.0 to 1.1"));
        assert!(warnings[2].contains("someone else's PR"));
        assert_eq!(app.merge_popup_title(), " Merge · Not your PR ");
    }

    #[test]
    fn merge_other_author_warnings_cover_stack_and_batch_targets() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        let mut bottom = PullRequest::for_test("owner", "repo", 11);
        bottom.is_author = false;
        bottom.author = "alice".to_string();
        bottom.stack_number = Some(100);
        bottom.stack_position = Some(1);

        let mut top = PullRequest::for_test("owner", "repo", 12);
        top.is_author = true;
        top.author = "me".to_string();
        top.stack_number = Some(100);
        top.stack_position = Some(2);

        let mut bot = PullRequest::for_test("owner", "repo", 20);
        bot.is_author = false;
        bot.author = "renovate[bot]".to_string();

        app.pull_requests = vec![bottom, top, bot];

        // Single target on #12 still pulls in #11 below it in the stack.
        app.open_merge_popup_for_index(1, false, false);
        let stack_warnings = app.merge_other_author_warnings();
        assert!(
            stack_warnings
                .iter()
                .any(|line| line.contains("#11") && line.contains("@alice")),
            "{stack_warnings:?}"
        );
        assert_eq!(app.merge_popup_title(), " Merge · Not your PR ");

        // Batch merge of #11, #12, and #20 mentions both non-authored PRs.
        app.marked_prs = [0, 1, 2].into_iter().collect();
        app.open_merge_popup_for_marked_prs();
        let batch_warnings = app.merge_other_author_warnings();
        assert!(
            batch_warnings
                .iter()
                .any(|line| line.contains("#11 (@alice)") && line.contains("#20 (@renovate[bot])")),
            "{batch_warnings:?}"
        );
        assert_eq!(app.merge_popup_title(), " Merge (3 PRs) · Others' PRs ");
    }

    #[test]
    fn draft_other_author_warnings_are_empty_for_own_pr() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        let mut own = PullRequest::for_test("owner", "repo", 10);
        own.is_author = true;
        own.author = "me".to_string();
        app.pull_requests = vec![own];
        app.open_draft_confirm_for_index(0, false);

        assert!(app.draft_other_author_warnings().is_empty());
        assert_eq!(app.draft_confirm_title(), " PR status ");
    }

    #[test]
    fn draft_other_author_warnings_name_author_title_and_action_for_single_pr() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        let mut pr = PullRequest::for_test("owner", "repo", 42);
        pr.is_author = false;
        pr.author = "alice".to_string();
        pr.title = "Refactor auth flow".to_string();
        pr.draft = false;
        app.pull_requests = vec![pr];
        app.open_draft_confirm_for_index(0, false);

        let warnings = app.draft_other_author_warnings();
        assert_eq!(warnings.len(), 3);
        assert!(warnings[0].contains("#42"));
        assert!(warnings[0].contains("@alice"));
        assert!(warnings[1].contains("Refactor auth flow"));
        assert!(warnings[2].contains("convert someone else's PR to draft"));
        assert_eq!(app.draft_confirm_title(), " PR status · Not your PR ");

        app.pull_requests[0].draft = true;
        app.open_draft_confirm_for_index(0, false);
        let ready_warnings = app.draft_other_author_warnings();
        assert!(ready_warnings[2].contains("mark someone else's PR as ready"));
        assert_eq!(app.draft_confirm_title(), " PR status · Not your PR ");
    }

    #[test]
    fn draft_other_author_warnings_cover_batch_targets() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        let mut own = PullRequest::for_test("owner", "repo", 10);
        own.is_author = true;
        own.author = "me".to_string();
        own.draft = true;

        let mut alice = PullRequest::for_test("owner", "repo", 11);
        alice.is_author = false;
        alice.author = "alice".to_string();
        alice.title = "Add metrics".to_string();
        alice.draft = true;

        let mut bob = PullRequest::for_test("owner", "repo", 12);
        bob.is_author = false;
        bob.author = "bob".to_string();
        bob.draft = true;

        app.pull_requests = vec![own, alice, bob];

        // Mix of own + 1 other author PR.
        app.marked_prs = [0, 1].into_iter().collect();
        app.open_draft_confirm_for_marked_prs();
        let single_other = app.draft_other_author_warnings();
        assert!(
            single_other
                .iter()
                .any(|line| line.contains("#11") && line.contains("@alice")),
            "{single_other:?}"
        );
        assert_eq!(app.draft_confirm_title(), " PR status · Not your PR ");

        // Multiple other authors' PRs.
        app.marked_prs = [0, 1, 2].into_iter().collect();
        app.open_draft_confirm_for_marked_prs();
        let multi_other = app.draft_other_author_warnings();
        assert!(
            multi_other
                .iter()
                .any(|line| line.contains("#11 (@alice)") && line.contains("#12 (@bob)")),
            "{multi_other:?}"
        );
        assert!(
            multi_other
                .iter()
                .any(|line| line.contains("mark someone else's PRs as ready")),
            "{multi_other:?}"
        );
        assert_eq!(app.draft_confirm_title(), " PR status · Others' PRs ");
    }
}
