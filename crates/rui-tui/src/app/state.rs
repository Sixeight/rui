pub use super::state_helpers::parse_pr_url_input;
use super::state_helpers::{build_comment_id_index, cycle_messages, cycle_snippet};
use super::*;

pub(super) const FOLD_PREVIEW_DELAY_TICKS: usize = 6;

pub(super) fn advance_fold_preview_dwell(
    previous_candidate: Option<FoldPreviewTarget>,
    previous_elapsed_ticks: usize,
    candidate: Option<FoldPreviewTarget>,
    elapsed_ticks: usize,
) -> (Option<FoldPreviewTarget>, usize, Option<FoldPreviewTarget>) {
    // The first tick after a redraw can include time before the cursor landed on
    // this placeholder, so start a newly observed candidate at zero.
    let elapsed = match candidate {
        Some(_) if candidate == previous_candidate => {
            previous_elapsed_ticks.saturating_add(elapsed_ticks)
        }
        Some(_) | None => 0,
    };
    let preview = candidate.filter(|_| elapsed >= FOLD_PREVIEW_DELAY_TICKS);
    (candidate, elapsed, preview)
}

fn diff_viewport_height_for_rows(rows: u16, has_search_bar: bool, full_panel_inner: bool) -> usize {
    let content_height = rows.saturating_sub(2);
    let inner_height = content_height.saturating_sub(2);
    // Full-panel views fill the bordered panel, reserving a row only for active search.
    if full_panel_inner {
        return inner_height
            .saturating_sub(u16::from(has_search_bar))
            .max(1) as usize;
    }

    let search_height = if has_search_bar { 1 } else { 0 };
    // Unified/SBS: borders already subtracted; also reserve the file-header strip (+ search).
    inner_height.saturating_sub(1 + search_height).max(1) as usize
}

#[cfg(test)]
fn unified_column_layout(
    file: &DiffFile,
    panel_width: u16,
) -> crate::ui::review_view::UnifiedColumnLayout {
    crate::ui::review_view::unified_column_layout(file, panel_width)
}

fn list_viewport_height_for_rows(rows: u16, has_search_bar: bool) -> usize {
    // Keep in sync with ui/list.rs: footer(1) + borders(2) + separator(1) [+ search(1)].
    let overhead = 4 + u16::from(has_search_bar);
    rows.saturating_sub(overhead).max(1) as usize
}

impl App {
    pub(super) fn current_fold_preview_candidate(&self) -> Option<FoldPreviewTarget> {
        if self.diff_focus != DiffFocus::DiffContent
            || self.pr_panel_view != PrPanelView::None
            || self.markdown_preview_open
            || self.active_overlay().is_some()
            || self.is_annotation_computing(self.diff_file_index)
        {
            return None;
        }

        let current_file = self.diff_file_index;
        self.cursor_maps
            .borrow()
            .fold_preview
            .get(&self.diff_cursor)
            .copied()
            .filter(|target| match target {
                FoldPreviewTarget::Density { file_index, .. }
                | FoldPreviewTarget::Indent { file_index, .. }
                | FoldPreviewTarget::Adaptive { file_index, .. } => *file_index == current_file,
            })
    }

    pub(super) fn advance_fold_preview(&mut self, elapsed_ticks: usize) -> bool {
        let candidate = self.current_fold_preview_candidate();
        let previous_target = self.fold_preview_target;
        let (candidate, elapsed, target) = advance_fold_preview_dwell(
            self.fold_preview_candidate,
            self.fold_preview_elapsed_ticks,
            candidate,
            elapsed_ticks,
        );
        self.fold_preview_candidate = candidate;
        self.fold_preview_elapsed_ticks = elapsed;
        self.fold_preview_target = target;
        previous_target != target
    }

    pub(super) fn fold_preview_waiting(&self) -> bool {
        self.current_fold_preview_candidate()
            .is_some_and(|candidate| self.fold_preview_target != Some(candidate))
    }

    pub(super) fn clear_fold_preview(&mut self) {
        self.fold_preview_candidate = None;
        self.fold_preview_elapsed_ticks = 0;
        self.fold_preview_target = None;
    }

    pub(super) fn terminal_size(&self) -> (u16, u16) {
        self.cached_terminal_size
            .get()
            .unwrap_or_else(|| crossterm::terminal::size().unwrap_or((80, 24)))
    }

    pub(super) fn clear_cached_terminal_size(&self) {
        self.cached_terminal_size.set(None);
    }

    pub(super) fn diff_viewport_height(&self) -> usize {
        let (_, rows) = self.terminal_size();
        let full_panel_inner =
            self.markdown_preview_open || self.pr_panel_view != PrPanelView::None;
        let has_context_bar = !full_panel_inner && self.has_diff_context_bar();
        diff_viewport_height_for_rows(
            rows,
            self.is_diff_search_editing() || !self.diff_search_query().is_empty(),
            full_panel_inner,
        )
        .saturating_sub(usize::from(has_context_bar))
        .max(1)
    }

    /// Width the multi-line text inputs wrap at. All three of them sit inside a
    /// large popup, so the renderer and the key handlers derive it from the same
    /// place rather than each subtracting a border of their own.
    pub(super) fn text_input_width(&self) -> usize {
        let (cols, rows) = self.terminal_size();
        crate::ui::popup::large_popup_inner_width(ratatui::layout::Rect::new(0, 0, cols, rows))
    }

    pub(super) fn list_viewport_height(&self) -> usize {
        let (_, rows) = self.terminal_size();
        list_viewport_height_for_rows(
            rows,
            self.is_search_editing() || !self.search.query().is_empty(),
        )
    }

    pub(super) fn list_page_step(&self) -> usize {
        self.list_viewport_height().max(1)
    }

    /// File-list panel height. Same chrome as the PR list: title/footer + borders
    /// (+ optional search bar). Keep in sync with `ui/review_view/file_list.rs`.
    pub(super) fn file_list_viewport_height(&self) -> usize {
        self.list_viewport_height()
    }

    pub(super) fn file_list_page_step(&self) -> usize {
        self.file_list_viewport_height().max(1)
    }

    pub(super) fn move_list_selection_by(&mut self, delta: isize) {
        self.move_pr_list(super::list_nav::ListMove::By(delta));
    }

    pub(super) fn move_pr_list(&mut self, movement: super::list_nav::ListMove) {
        let rows = self.pr_list_rows();
        let position = rows.iter().position(|row| self.pr_list_row_selected(row));
        if position.is_none() && matches!(movement, super::list_nav::ListMove::By(_)) {
            self.clamp_selection();
            return;
        }
        if let Some(target) = movement.target(position.unwrap_or(0), rows.len())
            && Some(target) != position
        {
            self.select_pr_list_row(&rows[target]);
        }
    }

    pub(super) fn cycle_comment_snippet(&mut self, reverse: bool) {
        let snippets: Vec<&str> = self
            .config
            .snippets
            .comment
            .iter()
            .map(|s| s.as_str())
            .collect();
        cycle_snippet(&mut self.comment, &snippets, reverse);
    }

    pub(super) fn cycle_merge_snippet(&mut self, reverse: bool) {
        let snippets: Vec<&str> = self
            .config
            .snippets
            .merge
            .iter()
            .map(|s| s.as_str())
            .collect();
        cycle_messages(&mut self.merge_state.body, &snippets, reverse);
    }

    pub(super) fn copy_pr_url(&mut self) {
        if matches!(self.screen, Screen::List) && !self.marked_prs.is_empty() {
            let urls: Vec<String> = self
                .marked_prs
                .iter()
                .copied()
                .collect::<std::collections::BTreeSet<_>>()
                .into_iter()
                .filter_map(|i| self.pull_requests.get(i))
                .map(|pr| {
                    format!(
                        "https://github.com/{}/{}/pull/{}",
                        pr.owner, pr.repo, pr.number
                    )
                })
                .collect();
            let text = urls.join("\n");
            let count = urls.len();
            super::copy_to_clipboard(&text);
            self.marked_prs.clear();
            self.flash_message = Some((format!("Copied {count} PR URLs"), self.tick_count + 25));
            return;
        }

        let pr_idx = match self.screen {
            Screen::List => Some(self.selected_index),
            Screen::Review(idx) => Some(idx),
        };
        if let Some(pr) = pr_idx.and_then(|i| self.pull_requests.get(i)) {
            let url = format!(
                "https://github.com/{}/{}/pull/{}",
                pr.owner, pr.repo, pr.number
            );
            super::copy_to_clipboard(&url);
            self.flash_message = Some(("Copied PR URL".to_string(), self.tick_count + 25));
        }
    }

    pub(super) fn reset_diff_scroll(&mut self) {
        self.diff_scroll = 0;
        self.diff_cursor = 0;
        self.diff_h_scroll = 0;
        self.diff_search.match_idx = None;
    }

    pub(super) fn clamp_diff_scroll(&mut self) {
        if self.markdown_preview_open || self.pr_panel_view != PrPanelView::None {
            let total = self.pr_panel_total_lines.get();
            if total == 0 {
                return;
            }
            let visible = self.diff_viewport_height();
            self.diff_cursor = self.diff_cursor.min(total - 1);
            if self.diff_cursor >= self.diff_scroll + visible {
                self.diff_scroll = self.diff_cursor + 1 - visible;
            }
            if self.diff_cursor < self.diff_scroll {
                self.diff_scroll = self.diff_cursor;
            }
            self.diff_scroll = self.diff_scroll.min(total.saturating_sub(visible));
            return;
        }
        let files = self.diff_files();
        if files.is_empty() || self.diff_file_index >= files.len() {
            self.reset_diff_scroll();
            return;
        }
        // Use the rendering-side cached total to stay in sync with actual rendered lines.
        let fi = self.diff_file_index;
        let panel_width = self.current_review_diff_panel_width();
        let total: usize = if self.renders_side_by_side(panel_width) {
            let Some(sbs) = self.cached_sbs_total() else {
                return;
            };
            sbs
        } else {
            let layout = crate::ui::review_view::unified_column_layout_with_wrap(
                &self.diff_files()[fi],
                panel_width,
                self.diff_wrap_lines,
            );
            let base_total = self
                .get_cached_unified_total(
                    fi,
                    self.hide_resolved_comments,
                    self.show_line_comments,
                    self.diff_ignore_whitespace,
                    layout.comment_wrap_width,
                    layout.code_wrap_width,
                )
                .unwrap_or_else(|| self.diff_item_walk().len());
            let expanded_extra: usize = self
                .expanded_ranges
                .iter()
                .filter(|((file_idx, _), _)| *file_idx == fi)
                .map(|(_, lines)| {
                    crate::ui::review_view::expanded_context_row_count(
                        lines,
                        layout.code_wrap_width,
                    )
                })
                .sum();
            base_total + expanded_extra
        };
        let visible = self.diff_viewport_height();
        if total > 0 {
            self.diff_cursor = self.diff_cursor.min(total - 1);
        }
        if self.diff_cursor >= self.diff_scroll + visible {
            self.diff_scroll = self.diff_cursor + 1 - visible;
        }
        if self.diff_cursor < self.diff_scroll {
            self.diff_scroll = self.diff_cursor;
        }
        self.diff_scroll = self.diff_scroll.min(total.saturating_sub(visible));
    }

    pub(crate) fn reconcile_diff_scroll_after_draw(&mut self) -> bool {
        let before = (self.diff_cursor, self.diff_scroll);
        self.clamp_diff_scroll();
        before != (self.diff_cursor, self.diff_scroll)
    }

    pub(super) fn apply_raw_diff(&mut self, raw_files: HashMap<String, DiffFile>) -> bool {
        self.raw_diff_cache = Some(raw_files);
        let cache = self.raw_diff_cache.as_ref().unwrap();
        let mut replaced = 0usize;
        for file in &mut self.diff_files {
            if file.truncated
                && let Some(full) = cache.get(&file.path)
            {
                let viewed = file.viewed;
                let generated = file.generated;
                let documentation = file.documentation;
                let is_test = file.is_test;
                *file = full.clone();
                file.viewed = viewed;
                file.generated = generated;
                file.documentation = documentation;
                file.is_test = is_test;
                replaced += 1;
            }
        }
        if replaced > 0 {
            // Defer moved detection so large raw diffs don't block the UI thread.
            self.moved_code = MovedCodeMap::empty();
            self.versions.bump_files();
            self.versions.bump_comments();
            self.flash_message = Some((
                format!("Loaded full diff for {replaced} file(s)"),
                self.tick_count + 30,
            ));
            true
        } else {
            self.flash_message = Some((
                "No truncated files found in raw diff".to_string(),
                self.tick_count + 30,
            ));
            false
        }
    }

    pub(super) fn rebuild_comment_index(&mut self) {
        self.comment_id_index = build_comment_id_index(&self.diff_comments);
    }

    pub(super) fn find_thread_by_comment_id(&self, comment_id: u64) -> Option<&CommentThread> {
        let (path, thread_idx) = self.comment_id_index.get(&comment_id)?;
        self.diff_comments.get(path)?.get(*thread_idx)
    }

    pub(super) fn toggle_thread_resolved(&mut self, comment_id: u64, resolved: bool) {
        let comments = Arc::make_mut(&mut self.diff_comments);
        for threads in comments.values_mut() {
            for thread in threads.iter_mut() {
                if thread.comments.first().is_some_and(|c| c.id == comment_id) {
                    thread.is_resolved = resolved;
                    return;
                }
            }
        }
    }

    pub(super) fn apply_local_reaction(
        &mut self,
        target: &crate::types::ReactionTarget,
        content: &str,
    ) {
        use crate::types::ReactionTarget;
        match target {
            ReactionTarget::ReviewComment(id) => {
                let comments = Arc::make_mut(&mut self.diff_comments);
                for threads in comments.values_mut() {
                    for thread in threads.iter_mut() {
                        for comment in &mut thread.comments {
                            if comment.id == *id {
                                *comment.reactions.entry(content.to_string()).or_insert(0) += 1;
                                self.versions.bump_comments();
                                self.build_timeline();
                                return;
                            }
                        }
                    }
                }
            }
            ReactionTarget::IssueComment(id) => {
                let pr_comments = Arc::make_mut(&mut self.pr_comments);
                for c in pr_comments.iter_mut() {
                    if c.id == Some(*id) {
                        *c.reactions.entry(content.to_string()).or_insert(0) += 1;
                        self.versions.bump_comments();
                        self.build_timeline();
                        return;
                    }
                }
            }
            ReactionTarget::PullRequest(number) => {
                if let Screen::Review(idx) = self.screen
                    && let Some(pr) = self.pull_requests.get_mut(idx)
                    && pr.number == *number
                {
                    *pr.reactions.entry(content.to_string()).or_insert(0) += 1;
                }
            }
        }
    }

    pub(super) fn resolve_thread_by_comment_id(&mut self, comment_id: u64) {
        let Some(thread) = self.find_thread_by_comment_id(comment_id) else {
            return;
        };
        let thread_node_id = thread.node_id.clone();
        if thread_node_id.is_empty() {
            self.flash_message = Some((
                "Thread node_id not available".to_string(),
                self.tick_count + 25,
            ));
            return;
        }
        let new_resolved = !thread.is_resolved;
        self.pending_action = Some(PendingAction::ToggleThreadResolved {
            comment_id,
            thread_node_id,
            resolved: new_resolved,
        });
    }

    pub(super) fn minimize_comment_node(&mut self, node_id: String) {
        if node_id.is_empty() {
            self.flash_message = Some((
                "Comment node_id not available".to_string(),
                self.tick_count + 25,
            ));
            return;
        }
        self.pending_action = Some(PendingAction::MinimizeComment { node_id });
    }

    pub(super) fn minimize_first_comment_in_thread(&mut self, comment_id: u64) {
        let Some(thread) = self.find_thread_by_comment_id(comment_id) else {
            return;
        };
        let Some(first) = thread.comments.first() else {
            return;
        };
        let node_id = first.node_id.clone();
        self.minimize_comment_node(node_id);
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        app::App,
        local::LocalRepo,
        types::{DiffFile, DiffFocus, DiffViewMode},
    };

    use super::{
        FOLD_PREVIEW_DELAY_TICKS, advance_fold_preview_dwell, diff_viewport_height_for_rows,
        list_viewport_height_for_rows, unified_column_layout,
    };
    use crate::app::FoldPreviewTarget;
    use crate::ui::review_view::review_diff_panel_width;

    #[test]
    fn list_viewport_height_matches_rendered_list_panel() {
        assert_eq!(list_viewport_height_for_rows(24, false), 20);
        assert_eq!(list_viewport_height_for_rows(24, true), 19);
    }

    #[test]
    fn diff_viewport_height_matches_rendered_unified_panel() {
        assert_eq!(diff_viewport_height_for_rows(24, false, false), 19);
    }

    #[test]
    fn diff_viewport_height_accounts_for_search_bar() {
        assert_eq!(diff_viewport_height_for_rows(24, true, false), 18);
    }

    #[test]
    fn diff_viewport_height_keeps_conversation_panel_inner_height_without_search_bar() {
        assert_eq!(diff_viewport_height_for_rows(24, false, true), 20);
    }

    #[test]
    fn diff_viewport_height_accounts_for_search_bar_in_full_panel() {
        assert_eq!(diff_viewport_height_for_rows(24, true, true), 19);
    }

    #[test]
    fn markdown_preview_uses_full_panel_viewport_height() {
        let mut app = App::new_test(LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        app.markdown_preview_open = true;
        // Same formula as conversation: terminal rows - title - footer - borders.
        let (_, rows) = crossterm::terminal::size().unwrap_or((80, 24));
        let expected = rows.saturating_sub(4).max(1) as usize;
        assert_eq!(app.diff_viewport_height(), expected);
        assert_eq!(
            app.diff_viewport_height(),
            diff_viewport_height_for_rows(rows, false, true)
        );
    }

    #[test]
    fn narrow_review_diff_uses_full_terminal_width() {
        assert_eq!(review_diff_panel_width(99, true), 99);
        assert_eq!(review_diff_panel_width(100, true), 79);
    }

    #[test]
    fn clamp_diff_scroll_uses_cached_unified_total_for_current_wrap_width() {
        let mut app = App::new_test(LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        app.diff_files = vec![DiffFile::from_patch(
            "src/lib.rs",
            "@@ -1,1 +1,1 @@\n-old\n+new",
            "modified",
        )];

        let (cols, _) = crossterm::terminal::size().unwrap_or((80, 24));
        let file = &app.diff_files[0];
        let layout =
            unified_column_layout(file, review_diff_panel_width(cols, app.review_sidebar_open));

        app.set_cached_unified_total(
            0,
            app.hide_resolved_comments,
            app.show_line_comments,
            app.diff_ignore_whitespace,
            layout.comment_wrap_width,
            layout.code_wrap_width,
            30,
        );
        app.diff_cursor = 29;

        app.clamp_diff_scroll();

        assert_eq!(app.diff_cursor, 29);
    }

    #[test]
    fn rendered_side_by_side_total_clamps_cursor_after_file_switch() {
        let mut app = App::new_test(LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        app.diff_files = vec![
            DiffFile::from_patch("src/large.rs", "@@ -1,1 +1,1 @@\n-old\n+new", "modified"),
            DiffFile::from_patch("src/small.rs", "@@ -1,1 +1,1 @@\n-old\n+new", "modified"),
        ];
        app.diff_view_mode = DiffViewMode::SideBySide;
        app.diff_file_index = 0;
        app.set_cached_sbs_total(100);

        app.diff_file_index = 1;
        app.diff_cursor = 10;
        app.clamp_diff_scroll();
        assert_eq!(app.diff_cursor, 10);

        app.set_cached_sbs_total(2);

        assert!(app.reconcile_diff_scroll_after_draw());
        assert_eq!(app.diff_cursor, 1);
    }

    #[test]
    fn fold_preview_appears_only_after_cursor_dwell() {
        let target = FoldPreviewTarget::Density {
            file_index: 2,
            start: 7,
        };

        let (candidate, elapsed, preview) = advance_fold_preview_dwell(None, 0, Some(target), 1);
        assert_eq!(candidate, Some(target));
        assert_eq!(preview, None);

        let (_, _, preview) =
            advance_fold_preview_dwell(candidate, elapsed, Some(target), FOLD_PREVIEW_DELAY_TICKS);
        assert_eq!(preview, Some(target));
    }

    #[test]
    fn fold_preview_dwell_does_not_inherit_idle_tick_gap() {
        let target = FoldPreviewTarget::Density {
            file_index: 0,
            start: 2,
        };

        let (_, elapsed, preview) = advance_fold_preview_dwell(None, 0, Some(target), 100);
        assert_eq!(elapsed, 0);
        assert_eq!(preview, None);
    }

    #[test]
    fn fold_preview_dwell_resets_when_cursor_leaves_fold() {
        let target = FoldPreviewTarget::Indent {
            file_index: 1,
            start: 4,
        };

        let (candidate, elapsed, preview) = advance_fold_preview_dwell(None, 0, Some(target), 1);
        assert_eq!(preview, None);
        let (_, _, preview) =
            advance_fold_preview_dwell(candidate, elapsed, Some(target), FOLD_PREVIEW_DELAY_TICKS);
        assert_eq!(preview, Some(target));

        let (candidate, elapsed, preview) =
            advance_fold_preview_dwell(Some(target), FOLD_PREVIEW_DELAY_TICKS + 1, None, 1);
        assert_eq!(candidate, None);
        assert_eq!(elapsed, 0);
        assert_eq!(preview, None);
    }

    #[test]
    fn fold_preview_ignores_recollapse_mapping_for_expanded_lines() {
        let mut app = App::new_test(LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        app.diff_focus = DiffFocus::DiffContent;
        app.set_density_fold_cursor_map(std::collections::HashMap::from([(0, (0, 7))]));

        assert_eq!(app.current_fold_preview_candidate(), None);

        app.set_fold_preview_cursor_map(std::collections::HashMap::from([(
            0,
            FoldPreviewTarget::Density {
                file_index: 0,
                start: 7,
            },
        )]));
        assert_eq!(
            app.current_fold_preview_candidate(),
            Some(FoldPreviewTarget::Density {
                file_index: 0,
                start: 7,
            })
        );
    }

    #[test]
    fn terminal_size_uses_cached_draw_area_until_resized() {
        let mut app = App::new_test(LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(132, 42)).unwrap();
        terminal.draw(|frame| app.draw(frame)).unwrap();

        assert_eq!(
            app.list_viewport_height(),
            list_viewport_height_for_rows(42, false)
        );
        assert_eq!(
            app.current_review_diff_panel_width(),
            review_diff_panel_width(132, app.review_sidebar_open)
        );
        app.markdown_preview_open = true;
        assert_eq!(
            app.diff_viewport_height(),
            diff_viewport_height_for_rows(42, false, true)
        );

        app.clear_cached_terminal_size();
        assert_eq!(app.cached_terminal_size.get(), None);
    }

    #[test]
    fn side_by_side_scroll_follows_cursor_with_sidebar_open() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

        let mut app = App::new_test(LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        let patch = format!(
            "@@ -1,40 +1,40 @@\n{}",
            (1..=40)
                .map(|i| format!("-old line {i}\n+new line {i}"))
                .collect::<Vec<_>>()
                .join("\n")
        );
        app.pull_requests
            .push(rui_core::types::PullRequest::for_test("owner", "repo", 1));
        app.set_diff_files_for_test(vec![DiffFile::from_patch("src/lib.rs", &patch, "modified")]);
        app.screen = crate::types::Screen::Review(0);
        app.diff_focus = DiffFocus::DiffContent;
        app.diff_view_mode = DiffViewMode::SideBySide;
        app.review_sidebar_open = true;

        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(140, 20)).unwrap();
        terminal.draw(|frame| app.draw(frame)).unwrap();

        let visible = app.diff_viewport_height();
        for _ in 0..visible + 5 {
            app.handle_diff_content_review_key(KeyEvent::new(
                KeyCode::Char('j'),
                KeyModifiers::NONE,
            ));
        }

        assert!(
            app.cached_sbs_total().is_some(),
            "side-by-side total cache should match the rendered diff panel width"
        );
        assert!(
            app.diff_scroll > 0,
            "diff viewport should scroll down to follow the cursor"
        );
        assert!(
            app.diff_cursor < app.diff_scroll + visible,
            "cursor {} must remain within viewport {}..{}",
            app.diff_cursor,
            app.diff_scroll,
            app.diff_scroll + visible
        );
    }

    #[test]
    fn side_by_side_expanded_context_does_not_overshoot_last_row() {
        let mut app = App::new_test(LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        app.pull_requests
            .push(rui_core::types::PullRequest::for_test("owner", "repo", 1));
        app.set_diff_files_for_test(vec![DiffFile::from_patch(
            "src/lib.rs",
            "@@ -1,1 +1,1 @@\n-old1\n+new1\n@@ -20,1 +20,1 @@\n-old20\n+new20",
            "modified",
        )]);
        app.expanded_ranges.insert(
            (0, crate::types::ContextExpandTarget::above(1)),
            (10..20).map(|i| format!("expanded line {i}")).collect(),
        );
        app.screen = crate::types::Screen::Review(0);
        app.diff_focus = DiffFocus::DiffContent;
        app.diff_view_mode = DiffViewMode::SideBySide;
        app.review_sidebar_open = true;

        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(140, 20)).unwrap();
        terminal.draw(|frame| app.draw(frame)).unwrap();

        let total = app
            .cached_sbs_total()
            .expect("rendered side-by-side total should be cached");
        app.diff_cursor = usize::MAX;
        app.clamp_diff_scroll();

        assert_eq!(app.diff_cursor, total - 1);
    }

    #[test]
    fn unified_scroll_cache_matches_rendered_panel_width_with_sidebar_open() {
        let mut app = App::new_test(LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        app.pull_requests
            .push(rui_core::types::PullRequest::for_test("owner", "repo", 1));
        app.set_diff_files_for_test(vec![DiffFile::from_patch(
            "src/lib.rs",
            "@@ -1,2 +1,2 @@\n-old\n+new\n context",
            "modified",
        )]);
        app.screen = crate::types::Screen::Review(0);
        app.diff_focus = DiffFocus::DiffContent;
        app.diff_view_mode = DiffViewMode::Unified;
        app.review_sidebar_open = true;

        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(140, 20)).unwrap();
        terminal.draw(|frame| app.draw(frame)).unwrap();

        let panel_width = app.current_review_diff_panel_width();
        let layout = unified_column_layout(&app.diff_files[0], panel_width);
        assert!(
            app.get_cached_unified_total(
                0,
                app.hide_resolved_comments,
                app.show_line_comments,
                app.diff_ignore_whitespace,
                layout.comment_wrap_width,
                layout.code_wrap_width,
            )
            .is_some(),
            "unified total cache should match the rendered diff panel width"
        );
    }
}

#[cfg(test)]
mod local_reaction_tests {
    use crate::{app::App, local::LocalRepo, types::ReactionTarget};

    #[test]
    fn reacting_to_a_pull_request_counts_on_that_pull_request() {
        let mut app = App::new_test(LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        app.pull_requests
            .push(rui_core::types::PullRequest::for_test("owner", "repo", 1));
        app.pull_requests
            .push(rui_core::types::PullRequest::for_test("owner", "repo", 2));
        app.screen = crate::types::Screen::Review(1);

        app.apply_local_reaction(&ReactionTarget::PullRequest(2), "rocket");
        app.apply_local_reaction(&ReactionTarget::PullRequest(2), "rocket");

        assert!(app.pull_requests[0].reactions.is_empty());
        assert_eq!(app.pull_requests[1].reactions.get("rocket"), Some(&2));
    }
}
