use super::*;
use crossterm::event::{KeyCode, KeyEvent};

fn is_linear_issue_url(url: &str) -> bool {
    url.strip_prefix("https://linear.app/")
        .is_some_and(|path| path.split(['/', '?', '#']).any(|part| part == "issue"))
}

fn linear_issue_urls(text: &str, repo_base_url: &str) -> Vec<(String, String)> {
    crate::ui::review_view::extract_urls(text, Some(repo_base_url))
        .into_iter()
        .filter_map(|(_, url)| is_linear_issue_url(&url).then(|| ("Linear URL".to_string(), url)))
        .collect()
}

impl App {
    fn current_ci_detail_max_scroll(&self) -> usize {
        self.cached_ci_detail_max_scroll().unwrap_or(usize::MAX)
    }

    fn current_ci_detail_scroll(&self) -> usize {
        self.ci_popup
            .detail_pending_scroll
            .get()
            .unwrap_or(self.ci_popup.annotation_scroll)
    }

    fn set_ci_detail_scroll(&mut self, scroll: usize) {
        self.ci_popup.detail_end_offset.set(None);
        if let Some(max_scroll) = self.cached_ci_detail_max_scroll() {
            self.ci_popup.annotation_scroll = scroll.min(max_scroll);
            self.ci_popup.detail_pending_scroll.set(None);
        } else {
            self.ci_popup.detail_pending_scroll.set(Some(scroll));
        }
    }

    fn ci_detail_viewport_height(&self) -> usize {
        let (columns, rows) = crossterm::terminal::size().unwrap_or((80, 24));
        crate::ui::review_view::discussion_detail_viewport_height(ratatui::layout::Rect::new(
            0, 0, columns, rows,
        ))
        .max(1)
    }

    fn ci_detail_page_delta(&self, key: KeyEvent) -> Option<isize> {
        if !key
            .modifiers
            .contains(crossterm::event::KeyModifiers::CONTROL)
        {
            return None;
        }
        let page = self.ci_detail_viewport_height();
        let half = (page / 2).max(1) as isize;
        let full = page as isize;
        match key.code {
            KeyCode::Char('d') => Some(half),
            KeyCode::Char('u') => Some(-half),
            KeyCode::Char('f') => Some(full),
            KeyCode::Char('b') => Some(-full),
            _ => None,
        }
    }

    fn move_ci_detail_cursor(&mut self, delta: isize) {
        let meta_len = self.ci_log_line_meta().len();
        if meta_len == 0 {
            // No rendered detail yet — fall back to scroll-only navigation.
            let max_scroll = self.current_ci_detail_max_scroll();
            let current = self.current_ci_detail_scroll().min(max_scroll);
            if delta > 0 {
                self.set_ci_detail_scroll(current.saturating_add(delta as usize).min(max_scroll));
            } else {
                self.set_ci_detail_scroll(current.saturating_sub((-delta) as usize));
            }
            return;
        }
        let max_idx = meta_len - 1;
        let next = if delta < 0 {
            self.ci_detail_cursor().saturating_sub((-delta) as usize)
        } else {
            self.ci_detail_cursor()
                .saturating_add(delta as usize)
                .min(max_idx)
        };
        self.set_ci_detail_cursor(next);
        self.ensure_ci_detail_cursor_visible();
    }

    fn ensure_ci_detail_cursor_visible(&mut self) {
        let viewport = self.ci_detail_viewport_height();
        let scroll = self.current_ci_detail_scroll();
        let cursor = self.ci_detail_cursor();
        if cursor < scroll {
            self.set_ci_detail_scroll(cursor);
        } else if cursor >= scroll.saturating_add(viewport) {
            self.set_ci_detail_scroll(cursor.saturating_add(1).saturating_sub(viewport));
        }
    }

    fn clamp_ci_detail_cursor_into_viewport(&mut self) {
        let meta_len = self.ci_log_line_meta().len();
        if meta_len == 0 {
            return;
        }
        let max_idx = meta_len - 1;
        let viewport = self.ci_detail_viewport_height();
        let scroll = self.current_ci_detail_scroll();
        let mut cursor = self.ci_detail_cursor().min(max_idx);
        if cursor < scroll {
            cursor = scroll.min(max_idx);
        } else if cursor >= scroll.saturating_add(viewport) {
            cursor = scroll
                .saturating_add(viewport.saturating_sub(1))
                .min(max_idx);
        }
        self.set_ci_detail_cursor(cursor);
    }

    pub(super) fn open_review_target(&mut self) {
        if self.open_local_markdown_target() {
            return;
        }

        let Screen::Review(idx) = self.screen else {
            return;
        };
        let Some(pr) = self.pull_requests.get(idx) else {
            return;
        };
        let owner = pr.owner.clone();
        let repo = pr.repo.clone();
        let number = pr.number;
        let pr_body = pr.body.clone();

        let mapping = self.ci_line_to_run.borrow();
        let run_idx = mapping.get(self.diff_cursor).and_then(|r| *r);
        drop(mapping);

        if self.pr_panel_view != PrPanelView::None {
            if self.diff_cursor == self.ci_success_summary_line.get() {
                self.ci_success_collapsed = !self.ci_success_collapsed;
                return;
            }
            if let Some(run) = run_idx.and_then(|ri| pr.check_runs.get(ri)) {
                let url = &run.details_url;
                if !url.is_empty() {
                    open_in_browser(url);
                }
                return;
            }

            let media_url = self.conversation_media_url_at_cursor();
            if let Some(url) = media_url {
                open_in_browser(&url);
                return;
            }

            let quote = self.conv_quote_map.borrow();
            let quote_body = quote
                .get(self.diff_cursor)
                .and_then(|q| q.as_ref())
                .map(|(_, body)| body.clone());
            drop(quote);
            let repo_base_url = format!("https://github.com/{owner}/{repo}");
            let mut urls = if let Some(ref b) = quote_body {
                crate::ui::review_view::extract_urls(b, Some(&repo_base_url))
            } else if !pr_body.is_empty() {
                crate::ui::review_view::extract_urls(&pr_body, Some(&repo_base_url))
            } else {
                Vec::new()
            };
            let commit_body = quote_body.as_deref().unwrap_or(&pr_body);
            self.open_pr_url_or_selector(&owner, &repo, number, &mut urls, commit_body);
            return;
        }

        let mut urls: Vec<(String, String)> = Vec::new();
        let mut commit_body = String::new();
        let repo_base_url = format!("https://github.com/{owner}/{repo}");
        if let Some(target) = self.resolve_comment_target()
            && let CommentTarget::Reply { comment_id } = target
            && let Some(thread) = self.find_thread_by_comment_id(comment_id)
        {
            let mut seen = std::collections::HashSet::new();
            for comment in &thread.comments {
                commit_body.push_str(&comment.body);
                commit_body.push('\n');
                for entry in
                    crate::ui::review_view::extract_urls(&comment.body, Some(&repo_base_url))
                {
                    if seen.insert(entry.1.clone()) {
                        urls.push(entry);
                    }
                }
            }
        }
        self.open_pr_url_or_selector(&owner, &repo, number, &mut urls, &commit_body);
    }

    fn conversation_images_at_cursor(&self) -> Vec<String> {
        let positions = self.conv_image_positions.borrow();
        let mut images: Vec<_> = positions
            .iter()
            .filter(|image| {
                self.diff_cursor >= image.row
                    && self.diff_cursor < image.row.saturating_add(image.height)
            })
            .collect();
        images.sort_by_key(|image| image.column);
        images.into_iter().map(|image| image.url.clone()).collect()
    }

    pub(super) fn move_conversation_image(&mut self, right: bool) -> bool {
        if self.diff_focus != DiffFocus::DiffContent || self.pr_panel_view == PrPanelView::None {
            return false;
        }
        let count = self.conversation_images_at_cursor().len();
        if count < 2 {
            return false;
        }
        let current = self.conv_image_index.min(count - 1);
        self.conv_image_index = if right {
            (current + 1).min(count - 1)
        } else {
            current.saturating_sub(1)
        };
        true
    }

    pub(crate) fn conversation_media_url_at_cursor(&self) -> Option<String> {
        let images = self.conversation_images_at_cursor();
        if let Some(url) = images.get(self.conv_image_index.min(images.len().saturating_sub(1))) {
            return Some(url.clone());
        }
        self.conv_media_map
            .borrow()
            .get(self.diff_cursor)
            .and_then(|url| url.clone())
    }

    pub(super) fn selected_loaded_conversation_image_url(&self) -> Option<String> {
        if self.diff_focus != DiffFocus::DiffContent || self.pr_panel_view == PrPanelView::None {
            return None;
        }

        let url = self.conversation_media_url_at_cursor()?;
        self.images
            .cache
            .borrow_mut()
            .peek(&url)
            .is_some_and(|state| matches!(state, ImageState::Loaded(_)))
            .then_some(url)
    }

    pub(super) fn zoom_selected_conversation_image(&mut self) -> bool {
        if let Some(url) = self.selected_loaded_conversation_image_url() {
            self.images.viewer_url = Some(url);
            return true;
        }
        false
    }

    fn open_local_markdown_target(&mut self) -> bool {
        if !self.local_mode || self.pr_panel_view != PrPanelView::None {
            return false;
        }
        let Some(file) = self.diff_files().get(self.diff_file_index) else {
            return false;
        };

        let path = file.path.clone();
        if !is_markdown_url(&path) {
            return false;
        }

        let full_path = self.local_repo.root.join(path);
        let display = full_path.to_string_lossy().into_owned();
        self.open_url_selector(&[("Current file".to_string(), display)]);
        true
    }

    pub(super) fn toggle_commit_selector(&mut self) {
        if self.local_mode || !self.pr_commits.is_empty() {
            self.commit_selector_open = !self.commit_selector_open;
        }
    }

    pub(super) fn open_reaction_selector(&mut self) {
        if self.diff_focus != DiffFocus::DiffContent {
            return;
        }

        let target = if self.pr_panel_view != PrPanelView::None {
            self.conv_reaction_map
                .borrow()
                .get(self.diff_cursor)
                .and_then(|t| t.clone())
        } else {
            self.resolve_reaction_target_at_cursor()
        };

        if let Some(target) = target {
            self.reaction_selector_target = Some(target);
            self.reaction_selector_index = 0;
            self.reaction_selector_open = true;
        }
    }

    fn select_ci_check(&mut self, index: usize) {
        self.ci_popup.index = index;
        self.ci_popup.annotation_scroll = 0;
        self.ci_popup.detail_pending_scroll.set(None);
        self.ci_popup.detail_end_offset.set(None);
        self.set_ci_detail_cursor(0);
        self.ci_popup.detail_pending_focus_group.set(None);
        self.clear_ci_log_render_meta();
    }

    pub(super) fn handle_ci_popup_key(&mut self, key: KeyEvent) {
        let total_check_count = if let Screen::Review(idx) = &self.screen {
            self.pull_requests
                .get(*idx)
                .map_or(0, |pr| pr.check_runs.len())
        } else {
            0
        };
        if total_check_count == 0 {
            self.ci_popup.open = false;
            return;
        }
        if self.ci_popup.search.editing {
            match key.code {
                KeyCode::Esc => self.ci_popup.search.cancel(),
                KeyCode::Enter => self.ci_popup.search.stop_editing(),
                _ => {
                    self.ci_popup.search.text.input(key);
                    self.ensure_ci_selection_is_visible();
                }
            }
            return;
        }
        match key.code {
            KeyCode::Char('/') => {
                self.ci_popup.search.start_editing();
                self.ensure_ci_selection_is_visible();
                return;
            }
            KeyCode::Esc if !self.ci_popup.search.query().is_empty() => {
                self.ci_popup.search.cancel();
                self.ensure_ci_selection_is_visible();
                return;
            }
            _ => {}
        }
        let visible_checks = self.visible_ci_check_indices();
        let check_count = visible_checks.len();
        if visible_checks.is_empty() {
            if matches!(key.code, KeyCode::Esc | KeyCode::Char('q')) {
                self.ci_popup.search.cancel();
                self.ci_popup.open = false;
            }
            return;
        }
        if self.comment_list.pane_focus == DiscussionPaneFocus::List {
            let position = visible_checks
                .iter()
                .position(|&index| index == self.ci_popup.index)
                .unwrap_or(0);
            if let Some(target) = self.popup_list_target(key, position, check_count) {
                if visible_checks[target] != self.ci_popup.index {
                    self.select_ci_check(visible_checks[target]);
                }
                return;
            }
        }
        if key
            .modifiers
            .contains(crossterm::event::KeyModifiers::CONTROL)
        {
            // Detail focus: move the cursor by page/half-page (vim-like).
            if self.comment_list.pane_focus == DiscussionPaneFocus::Detail
                && let Some(delta) = self.ci_detail_page_delta(key)
            {
                self.ci_popup.detail_end_offset.set(None);
                self.move_ci_detail_cursor(delta);
                return;
            }
            if let Some(offset) = self.ci_popup.detail_end_offset.get() {
                if let Some(max_scroll) = self.cached_ci_detail_max_scroll() {
                    self.ci_popup.annotation_scroll = max_scroll.saturating_sub(offset);
                    self.ci_popup.detail_pending_scroll.set(None);
                    self.ci_popup.detail_end_offset.set(None);
                } else {
                    let next_offset = match key.code {
                        KeyCode::Char('d') | KeyCode::Char('f') => self
                            .discussion_page_scroll_value(key, 0)
                            .map(|amount| offset.saturating_sub(amount)),
                        KeyCode::Char('u') | KeyCode::Char('b') => self
                            .discussion_page_scroll_value(key, usize::MAX)
                            .map(|scroll| offset.saturating_add(usize::MAX - scroll)),
                        _ => None,
                    };
                    if let Some(next_offset) = next_offset {
                        self.ci_popup.detail_end_offset.set(Some(next_offset));
                        return;
                    }
                }
            }
            let max_scroll = self.current_ci_detail_max_scroll();
            if let Some(scroll) = self
                .discussion_page_scroll_value(key, self.current_ci_detail_scroll().min(max_scroll))
            {
                self.set_ci_detail_scroll(scroll.min(max_scroll));
                self.clamp_ci_detail_cursor_into_viewport();
                return;
            }
        }
        if self.handle_discussion_pane_focus_key(key.code) {
            return;
        }
        if self.comment_list.pane_focus == DiscussionPaneFocus::Detail {
            if key.code == KeyCode::Char('G') {
                self.clear_pending_prefix();
                self.flash_message = None;
                self.ci_popup.detail_end_offset.set(None);
                let meta_len = self.ci_log_line_meta().len();
                if meta_len > 0 {
                    self.set_ci_detail_cursor(meta_len - 1);
                    self.ensure_ci_detail_cursor_visible();
                } else if let Some(max_scroll) = self.cached_ci_detail_max_scroll() {
                    self.ci_popup.annotation_scroll = max_scroll;
                    self.ci_popup.detail_pending_scroll.set(None);
                } else {
                    self.ci_popup.annotation_scroll = 0;
                    self.ci_popup.detail_pending_scroll.set(None);
                    self.ci_popup.detail_end_offset.set(Some(0));
                }
                return;
            }
            let max_scroll = self.current_ci_detail_max_scroll();
            let current_scroll = self.current_ci_detail_scroll().min(max_scroll);
            let jump_pending = self.pending_prefix == Some(PendingPrefix::Jump);
            if let Some(scroll) = self.discussion_jump_value(key.code, current_scroll, max_scroll) {
                if key.code != KeyCode::Char('g') || jump_pending {
                    self.ci_popup.detail_end_offset.set(None);
                    if jump_pending {
                        self.set_ci_detail_cursor(0);
                        self.set_ci_detail_scroll(0);
                    } else {
                        self.set_ci_detail_scroll(scroll);
                        self.clamp_ci_detail_cursor_into_viewport();
                    }
                }
                return;
            }
            match key.code {
                KeyCode::Char('j') | KeyCode::Down => {
                    if let Some(offset) = self.ci_popup.detail_end_offset.get() {
                        self.ci_popup
                            .detail_end_offset
                            .set(Some(offset.saturating_sub(1)));
                        self.clamp_ci_detail_cursor_into_viewport();
                    } else {
                        self.move_ci_detail_cursor(1);
                    }
                    return;
                }
                KeyCode::Char('k') | KeyCode::Up => {
                    if let Some(offset) = self.ci_popup.detail_end_offset.get() {
                        self.ci_popup
                            .detail_end_offset
                            .set(Some(offset.saturating_add(1)));
                        self.clamp_ci_detail_cursor_into_viewport();
                    } else {
                        self.move_ci_detail_cursor(-1);
                    }
                    return;
                }
                _ => {}
            }
        }
        match key.code {
            KeyCode::Char('J') => {
                if let Some(offset) = self.ci_popup.detail_end_offset.get() {
                    self.ci_popup
                        .detail_end_offset
                        .set(Some(offset.saturating_sub(1)));
                } else {
                    let max_scroll = self.current_ci_detail_max_scroll();
                    let scroll = self
                        .current_ci_detail_scroll()
                        .min(max_scroll)
                        .saturating_add(1)
                        .min(max_scroll);
                    self.set_ci_detail_scroll(scroll);
                }
                self.clamp_ci_detail_cursor_into_viewport();
            }
            KeyCode::Char('K') => {
                if let Some(offset) = self.ci_popup.detail_end_offset.get() {
                    self.ci_popup
                        .detail_end_offset
                        .set(Some(offset.saturating_add(1)));
                } else {
                    let max_scroll = self.current_ci_detail_max_scroll();
                    let scroll = self
                        .current_ci_detail_scroll()
                        .min(max_scroll)
                        .saturating_sub(1);
                    self.set_ci_detail_scroll(scroll);
                }
                self.clamp_ci_detail_cursor_into_viewport();
            }
            KeyCode::Left if self.comment_list.pane_focus == DiscussionPaneFocus::List => {
                self.comment_list.list_h_scroll = self.comment_list.list_h_scroll.saturating_sub(8);
            }
            KeyCode::Right if self.comment_list.pane_focus == DiscussionPaneFocus::List => {
                self.comment_list.list_h_scroll = self.comment_list.list_h_scroll.saturating_add(8);
            }
            KeyCode::Char('o') => {
                self.open_selected_ci_run();
            }
            KeyCode::Char('r') => {
                self.rerun_selected_ci();
            }
            KeyCode::Char('L') => {
                self.fetch_selected_ci_log();
            }
            KeyCode::Char('a') if self.comment_list.pane_focus == DiscussionPaneFocus::Detail => {
                self.toggle_ci_log_group_at_cursor();
            }
            KeyCode::Char('O') if self.comment_list.pane_focus == DiscussionPaneFocus::Detail => {
                self.expand_all_ci_log_groups();
            }
            KeyCode::Char('c') if self.comment_list.pane_focus == DiscussionPaneFocus::Detail => {
                self.reset_ci_log_fold_smart();
            }
            KeyCode::Char('{') if self.comment_list.pane_focus == DiscussionPaneFocus::Detail => {
                self.jump_ci_log_group_header(false);
            }
            KeyCode::Char('}') if self.comment_list.pane_focus == DiscussionPaneFocus::Detail => {
                self.jump_ci_log_group_header(true);
            }
            KeyCode::Char('[') if self.comment_list.pane_focus == DiscussionPaneFocus::Detail => {
                self.jump_ci_log_issue(false);
            }
            KeyCode::Char(']') if self.comment_list.pane_focus == DiscussionPaneFocus::Detail => {
                self.jump_ci_log_issue(true);
            }
            KeyCode::Esc | KeyCode::Char('q') => {
                self.ci_popup.search.cancel();
                self.ci_popup.open = false;
            }
            _ => {}
        }
    }

    pub(super) fn ensure_ci_selection_is_visible(&mut self) {
        let visible = self.visible_ci_check_indices();
        if !visible.contains(&self.ci_popup.index)
            && let Some(&index) = visible.first()
        {
            self.ci_popup.index = index;
            self.ci_popup.annotation_scroll = 0;
            self.set_ci_detail_cursor(0);
            self.clear_ci_log_render_meta();
        }
    }

    fn selected_ci_details_url(&self) -> Option<String> {
        let Screen::Review(idx) = &self.screen else {
            return None;
        };
        let pr = self.pull_requests.get(*idx)?;
        pr.check_runs
            .get(self.ci_popup.index)
            .map(|run| run.details_url.clone())
    }

    fn toggle_ci_log_group_at_cursor(&mut self) {
        let Some(url) = self.selected_ci_details_url() else {
            return;
        };
        let meta = self.ci_log_line_meta();
        let cursor = self.ci_detail_cursor();
        let Some(group_id) = crate::ui::review_view::ci_log::group_id_at_line(&meta, cursor) else {
            return;
        };
        let smart = self.ci_popup.log_smart_expanded.take();
        let fold = self.ci_log_fold_state(&url);
        let next = crate::ui::review_view::ci_log::toggle_group(&fold, &smart, group_id);
        self.ci_popup.log_smart_expanded.set(smart);
        self.request_ci_detail_focus_group(group_id);
        self.set_ci_log_fold_state(&url, next);
    }

    fn expand_all_ci_log_groups(&mut self) {
        let Some(url) = self.selected_ci_details_url() else {
            return;
        };
        let all = self.ci_popup.log_all_group_ids.take();
        self.set_ci_log_fold_state(
            &url,
            crate::ui::review_view::ci_log::CiLogFoldState::Manual(all.clone()),
        );
        self.ci_popup.log_all_group_ids.set(all);
    }

    fn reset_ci_log_fold_smart(&mut self) {
        let Some(url) = self.selected_ci_details_url() else {
            return;
        };
        self.set_ci_log_fold_state(&url, crate::ui::review_view::ci_log::CiLogFoldState::Smart);
    }

    fn jump_ci_log_group_header(&mut self, next: bool) {
        let meta = self.ci_log_line_meta();
        if meta.is_empty() {
            return;
        }
        let current = self.ci_detail_cursor().min(meta.len() - 1);
        let target = if next {
            meta.iter()
                .enumerate()
                .find(|(i, m)| *i > current && m.group_header.is_some())
                .map(|(i, _)| i)
        } else {
            meta.iter()
                .enumerate()
                .rev()
                .find(|(i, m)| *i < current && m.group_header.is_some())
                .map(|(i, _)| i)
        };
        if let Some(idx) = target {
            self.set_ci_detail_cursor(idx);
            self.ensure_ci_detail_cursor_visible();
        }
    }

    fn jump_ci_log_issue(&mut self, next: bool) {
        let meta = self.ci_log_line_meta();
        if meta.is_empty() {
            return;
        }
        let current = self.ci_detail_cursor().min(meta.len() - 1);
        let target = if next {
            meta.iter()
                .enumerate()
                .find(|(i, m)| *i > current && m.is_issue)
                .map(|(i, _)| i)
        } else {
            meta.iter()
                .enumerate()
                .rev()
                .find(|(i, m)| *i < current && m.is_issue)
                .map(|(i, _)| i)
        };
        if let Some(idx) = target {
            self.set_ci_detail_cursor(idx);
            self.ensure_ci_detail_cursor_visible();
        }
    }

    fn open_pr_url_or_selector(
        &mut self,
        owner: &str,
        repo: &str,
        number: u64,
        urls: &mut Vec<(String, String)>,
        commit_body: &str,
    ) {
        let linear_urls = match self.screen {
            Screen::Review(index) => self.pull_requests.get(index).map(|pr| {
                let repo_base_url = format!("https://github.com/{}/{}", pr.owner, pr.repo);
                linear_issue_urls(&pr.title, &repo_base_url)
                    .into_iter()
                    .chain(linear_issue_urls(&pr.body, &repo_base_url))
                    .collect::<Vec<_>>()
            }),
            _ => None,
        }
        .unwrap_or_default();
        let mut seen_urls = urls
            .iter_mut()
            .map(|(label, url)| {
                if is_linear_issue_url(url) {
                    *label = "Linear URL".to_string();
                }
                url.clone()
            })
            .collect::<std::collections::HashSet<_>>();
        for (label, url) in linear_urls {
            if seen_urls.insert(url.clone()) {
                urls.push((label, url));
            }
        }

        let pr_url = format!("https://github.com/{owner}/{repo}/pull/{number}");
        let commit_items = self.build_commit_selector_items(commit_body);
        urls.retain(|(_, url)| url != &pr_url);
        urls.insert(0, ("PR page".to_string(), pr_url));
        let mut items = self.build_url_selector_items(urls);
        items.extend(commit_items);
        self.set_url_selector_items(items);
    }

    pub(super) fn open_url_selector(&mut self, urls: &[(String, String)]) {
        let items = self.build_url_selector_items(urls);
        self.open_target_selector(items);
    }

    pub(super) fn open_target_selector(&mut self, items: Vec<UrlSelectorItem>) {
        if items.len() == 1 {
            self.open_url_selector_item(&items[0]);
            return;
        }
        self.set_url_selector_items(items);
    }

    fn set_url_selector_items(&mut self, items: Vec<UrlSelectorItem>) {
        self.code_nav.url_selector_urls = items;
        self.code_nav.url_selector_index = 0;
        self.code_nav.url_selector_search.clear();
        self.code_nav.url_selector_searching = false;
        self.set_popup_list_scroll(0);
        self.code_nav.url_selector_open = true;
    }

    pub(super) fn build_commit_selector_items(&self, body: &str) -> Vec<UrlSelectorItem> {
        let mut seen_indices = std::collections::HashSet::new();
        crate::ui::review_view::extract_commit_hashes(body)
            .into_iter()
            .filter_map(|hash| {
                let mut matches = self
                    .pr_commits
                    .iter()
                    .enumerate()
                    .filter(|(_, commit)| commit.sha.to_ascii_lowercase().starts_with(&hash));
                let (index, commit) = matches.next()?;
                if matches.next().is_some() {
                    return None;
                }
                if !seen_indices.insert(index) {
                    return None;
                }
                Some(UrlSelectorItem {
                    label: format!("Commit {} — {}", commit.short_sha, commit.message_headline),
                    display_value: commit.sha.clone(),
                    action: UrlSelectorAction::SelectCommit(index),
                })
            })
            .collect()
    }

    pub(super) fn build_url_selector_items(
        &self,
        urls: &[(String, String)],
    ) -> Vec<UrlSelectorItem> {
        let opener_label = markdown_opener_label(&self.config.tools.markdown_opener);
        let mut items = Vec::with_capacity(urls.len() * 2);
        for (label, url) in urls {
            items.push(UrlSelectorItem {
                label: label.clone(),
                display_value: url.clone(),
                action: UrlSelectorAction::OpenUrl(url.clone()),
            });
            if let Some(viewer) = opener_label.as_deref()
                && is_markdown_url(url)
            {
                items.push(UrlSelectorItem {
                    label: format!("{label} ({viewer})"),
                    display_value: url.clone(),
                    action: UrlSelectorAction::OpenInMarkdownViewer(url.clone()),
                });
            }
        }
        items
    }

    pub(super) fn open_url_selector_item(&mut self, item: &UrlSelectorItem) {
        match &item.action {
            UrlSelectorAction::OpenUrl(url) => {
                open_in_browser(url);
                #[cfg(test)]
                {
                    *self.last_opened_url.borrow_mut() = Some(url.clone());
                }
            }
            UrlSelectorAction::OpenInMarkdownViewer(url) => {
                open_with_markdown_opener(&self.config.tools.markdown_opener, url);
                #[cfg(test)]
                {
                    *self.last_opened_url.borrow_mut() = Some(url.clone());
                }
            }
            UrlSelectorAction::SelectCommit(index) => {
                self.comment_list.open = false;
                self.pr_panel_view = PrPanelView::None;
                self.commit_range = CommitRange::Single(*index);
                self.pending_action = Some(PendingAction::FetchCommitDiff);
            }
        }
    }

    fn open_selected_ci_run(&self) {
        if let Screen::Review(idx) = &self.screen
            && let Some(pr) = self.pull_requests.get(*idx)
            && let Some(run) = pr.check_runs.get(self.ci_popup.index)
            && !run.details_url.is_empty()
        {
            open_in_browser(&run.details_url);
        }
    }

    fn rerun_selected_ci(&mut self) {
        if let Screen::Review(idx) = &self.screen
            && let Some(pr) = self.pull_requests.get(*idx)
            && let Some(run) = pr.check_runs.get(self.ci_popup.index)
        {
            if run.details_url.is_empty() {
                self.flash_message = Some(("No CI details URL".to_string(), self.tick_count + 30));
                return;
            }
            if !run.details_url.contains("/actions/runs/") {
                self.flash_message = Some((
                    "Rerun unsupported for this CI".to_string(),
                    self.tick_count + 30,
                ));
                return;
            }
            let owner = pr.owner.clone();
            let repo = pr.repo.clone();
            let details_url = run.details_url.clone();
            self.pending_action = Some(PendingAction::RerunCi {
                owner,
                repo,
                details_urls: vec![details_url],
                failed_only: false,
            });
        }
    }

    fn fetch_selected_ci_log(&mut self) {
        let Some((owner, repo, name, details_url)) = (|| {
            let Screen::Review(idx) = self.screen else {
                return None;
            };
            let pr = self.pull_requests.get(idx)?;
            let run = pr.check_runs.get(self.ci_popup.index)?;
            Some((
                pr.owner.clone(),
                pr.repo.clone(),
                run.name.clone(),
                run.details_url.clone(),
            ))
        })() else {
            return;
        };
        if !details_url.contains("/actions/runs/") {
            self.flash_message = Some((
                "Logs unsupported for this CI".to_string(),
                self.tick_count + 30,
            ));
            return;
        }
        self.request_ci_log_fetch(CiLogRequest {
            key: details_url.clone(),
            owner,
            repo,
            details_url,
            check_name: name,
        });
    }
}

fn is_markdown_url(url: &str) -> bool {
    super::markdown_preview::is_markdown_path(url)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::ReviewState;
    use crossterm::event::KeyModifiers;
    use ratatui::{Terminal, backend::TestBackend};
    use std::path::PathBuf;

    fn render_ci_popup(app: &App) {
        let backend = TestBackend::new(80, 24);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| crate::ui::review_view::draw(frame, app))
            .unwrap();
    }

    /// Distinct payloads so spam compression does not collapse scroll tests.
    fn long_ci_log_body(lines: usize) -> String {
        (0..lines)
            .map(|i| format!("unique log payload {}", "x".repeat(i + 1)))
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn test_local_repo() -> LocalRepo {
        LocalRepo {
            root: PathBuf::from("/tmp/rui-test"),
            owner: "Sixeight".to_string(),
            repo: "rui".to_string(),
        }
    }

    fn test_pr(body: &str) -> PullRequest {
        PullRequest {
            owner: "Sixeight".to_string(),
            repo: "rui".to_string(),
            number: 123,
            title: "local".to_string(),
            body: body.to_string(),
            author: "me".to_string(),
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
            review_state: ReviewState::Mine,
            draft: false,
            reviewers: Vec::new(),
            check_runs: Vec::new(),
            head_ref_name: "main".to_string(),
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
        }
    }

    #[test]
    fn reaction_selector_opens_on_pr_description() {
        let mut app = App::new_test(test_local_repo());
        let mut pull_request = PullRequest::for_test("Sixeight", "rui", 123);
        pull_request.body = "Description".to_string();
        app.set_review_pr_for_test(pull_request);
        app.diff_focus = crate::types::DiffFocus::DiffContent;

        let backend = TestBackend::new(100, 30);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| crate::ui::review_view::draw(frame, &app))
            .unwrap();

        assert_eq!(
            app.conv_reaction_map.borrow().first().cloned().flatten(),
            Some(crate::types::ReactionTarget::PullRequest(123))
        );

        app.open_reaction_selector();

        assert!(app.reaction_selector_open);
        assert_eq!(
            app.reaction_selector_target,
            Some(crate::types::ReactionTarget::PullRequest(123))
        );

        app.handle_reaction_selector_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));

        assert!(matches!(
            app.pending_action,
            Some(crate::app::PendingAction::AddReaction {
                target: crate::types::ReactionTarget::PullRequest(123),
                ..
            })
        ));
    }

    #[test]
    fn build_url_selector_items_adds_markdown_opener_entry_when_configured() {
        let mut app = App::new_test(test_local_repo());
        app.config.tools.markdown_opener = vec![
            "mo".to_string(),
            "--target".to_string(),
            "rui".to_string(),
            "--open".to_string(),
        ];

        let items = app.build_url_selector_items(&[(
            "Guide".to_string(),
            "https://github.com/Sixeight/rui/blob/main/README.md".to_string(),
        )]);

        assert_eq!(items.len(), 2);
        assert_eq!(items[0].label, "Guide");
        assert_eq!(items[1].label, "Guide (mo)");
        assert_eq!(
            items[1].action,
            UrlSelectorAction::OpenInMarkdownViewer(
                "https://github.com/Sixeight/rui/blob/main/README.md".to_string()
            )
        );
    }

    #[test]
    fn open_review_target_ignores_ci_row_past_the_current_check_runs() {
        let mut app = App::new_test(test_local_repo());
        app.screen = Screen::Review(0);
        app.pr_panel_view = PrPanelView::Conversation;
        app.pull_requests.push(test_pr(""));
        app.diff_cursor = 0;
        app.set_ci_line_to_run(vec![Some(2)]);

        app.open_review_target();
    }

    #[test]
    fn open_review_target_adds_matching_pr_commit_from_comment() {
        let mut app = App::new_test(test_local_repo());
        app.screen = Screen::Review(0);
        app.pr_panel_view = PrPanelView::Conversation;
        app.pull_requests.push(test_pr(""));
        app.pr_commits = vec![PrCommit {
            sha: "abcdef1234567890abcdef1234567890abcdef12".into(),
            short_sha: "abcdef1".into(),
            message_headline: "Fix the parser".into(),
            author: "alice".into(),
            committed_at: "2026-08-25T00:00:00Z".into(),
        }];
        app.diff_cursor = 0;
        app.set_conv_quote_map(vec![Some((
            "bob".into(),
            "This was fixed by `abcdef1`.".into(),
        ))]);

        app.open_review_target();

        assert!(app.code_nav.url_selector_open);
        assert!(app.code_nav.url_selector_urls.iter().any(|item| {
            item.label == "Commit abcdef1 — Fix the parser"
                && item.action == UrlSelectorAction::SelectCommit(0)
        }));
    }

    #[test]
    fn selecting_commit_target_fetches_its_diff() {
        let mut app = App::new_test(test_local_repo());
        app.pr_panel_view = PrPanelView::Conversation;
        app.open_url_selector_item(&UrlSelectorItem {
            label: "Commit abcdef1".into(),
            display_value: "abcdef1234567890".into(),
            action: UrlSelectorAction::SelectCommit(2),
        });

        assert_eq!(app.commit_range, CommitRange::Single(2));
        assert_eq!(app.pr_panel_view, PrPanelView::None);
        assert!(matches!(
            app.pending_action,
            Some(PendingAction::FetchCommitDiff)
        ));
    }

    #[test]
    fn url_selector_search_opens_the_matching_target() {
        let mut app = App::new_test(test_local_repo());
        app.code_nav.url_selector_open = true;
        app.code_nav.url_selector_urls = vec![
            UrlSelectorItem {
                label: "Commit first change".into(),
                display_value: "aaaaaaaa".into(),
                action: UrlSelectorAction::SelectCommit(0),
            },
            UrlSelectorItem {
                label: "Deployment".into(),
                display_value: "https://example.test/build-42".into(),
                action: UrlSelectorAction::SelectCommit(2),
            },
        ];

        app.handle_url_selector_key(KeyEvent::new(KeyCode::Char('/'), KeyModifiers::NONE));
        for character in "BUILD-42".chars() {
            app.handle_url_selector_key(KeyEvent::new(
                KeyCode::Char(character),
                KeyModifiers::NONE,
            ));
        }
        app.handle_url_selector_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));

        assert_eq!(app.commit_range, CommitRange::Single(2));
        assert!(!app.code_nav.url_selector_open);
    }

    #[test]
    fn url_selector_search_can_be_cleared_before_selecting() {
        let mut app = App::new_test(test_local_repo());
        app.code_nav.url_selector_open = true;
        app.code_nav.url_selector_urls = vec![
            UrlSelectorItem {
                label: "First change".into(),
                display_value: "aaaaaaaa".into(),
                action: UrlSelectorAction::SelectCommit(0),
            },
            UrlSelectorItem {
                label: "Second change".into(),
                display_value: "bbbbbbbb".into(),
                action: UrlSelectorAction::SelectCommit(2),
            },
        ];

        app.handle_url_selector_key(KeyEvent::new(KeyCode::Char('/'), KeyModifiers::NONE));
        app.handle_url_selector_key(KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE));
        app.handle_url_selector_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(
            app.code_nav.url_selector_open,
            "no-match Enter should keep the selector open"
        );

        app.handle_url_selector_key(KeyEvent::new(KeyCode::Backspace, KeyModifiers::NONE));
        assert_eq!(app.url_selector_search(), "");
        assert_eq!(app.url_selector_visible_indices(), [0, 1]);
        app.handle_url_selector_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE));
        app.handle_url_selector_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        app.handle_url_selector_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));

        assert_eq!(app.commit_range, CommitRange::Single(2));
        assert!(!app.code_nav.url_selector_open);
    }

    #[test]
    fn commit_targets_are_unique_and_require_an_unambiguous_pr_commit() {
        let mut app = App::new_test(test_local_repo());
        app.pr_commits = vec![
            PrCommit {
                sha: "abcdef1234567890abcdef1234567890abcdef12".into(),
                short_sha: "abcdef1".into(),
                message_headline: "First".into(),
                author: "alice".into(),
                committed_at: "2026-08-25T00:00:00Z".into(),
            },
            PrCommit {
                sha: "abcdef1987654320abcdef1987654320abcdef19".into(),
                short_sha: "abcdef19".into(),
                message_headline: "Second".into(),
                author: "bob".into(),
                committed_at: "2026-08-25T01:00:00Z".into(),
            },
        ];

        let items = app.build_commit_selector_items(
            "ambiguous abcdef1; first abcdef12 and abcdef1234567890abcdef1234567890abcdef12; missing deadbee",
        );

        assert_eq!(items.len(), 1);
        assert_eq!(items[0].action, UrlSelectorAction::SelectCommit(0));
    }

    #[test]
    fn build_url_selector_items_skips_markdown_opener_when_unconfigured() {
        let app = App::new_test(test_local_repo());

        let items = app.build_url_selector_items(&[(
            "Guide".to_string(),
            "https://github.com/Sixeight/rui/blob/main/README.md".to_string(),
        )]);

        assert_eq!(items.len(), 1);
        assert_eq!(items[0].label, "Guide");
    }

    #[test]
    fn open_review_target_opens_local_markdown_selector_in_local_mode() {
        let mut app = App::new_test(test_local_repo());
        app.config.tools.markdown_opener = vec!["mo".to_string(), "--open".to_string()];
        app.local_mode = true;
        app.screen = Screen::Review(0);
        app.pull_requests.push(test_pr(""));
        app.diff_files = vec![DiffFile::from_status("README.md", "modified")];

        app.open_review_target();

        assert!(app.code_nav.url_selector_open);
        assert_eq!(app.code_nav.url_selector_urls.len(), 2);
        assert_eq!(app.code_nav.url_selector_urls[0].label, "Current file");
        assert_eq!(app.code_nav.url_selector_urls[1].label, "Current file (mo)");
    }

    #[test]
    fn table_image_cells_select_and_zoom_independently() {
        let mut app = App::new_test(test_local_repo());
        app.screen = Screen::Review(0);
        app.diff_focus = DiffFocus::DiffContent;
        app.pr_panel_view = PrPanelView::Conversation;
        app.diff_cursor = 5;
        app.set_conv_image_positions(vec![
            mat::ImagePlacement {
                row: 3,
                column: 1,
                width: 20,
                height: 6,
                url: "left".into(),
            },
            mat::ImagePlacement {
                row: 3,
                column: 22,
                width: 20,
                height: 3,
                url: "right".into(),
            },
        ]);
        for url in ["left", "right"] {
            app.images.cache.borrow_mut().insert(
                url.into(),
                ImageState::Loaded(Box::new(LoadedImage::new(image::DynamicImage::new_rgba8(
                    10, 10,
                )))),
            );
        }
        assert_eq!(
            app.conversation_media_url_at_cursor().as_deref(),
            Some("left")
        );
        app.handle_key_review(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Right,
            crossterm::event::KeyModifiers::NONE,
        ));
        app.zoom_selected_conversation_image();
        assert_eq!(app.images.viewer_url.as_deref(), Some("right"));
        app.images.viewer_url = None;
        app.handle_key_review(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Char('h'),
            crossterm::event::KeyModifiers::NONE,
        ));
        app.zoom_selected_conversation_image();
        assert_eq!(app.images.viewer_url.as_deref(), Some("left"));
        app.images.viewer_url = None;
        assert!(app.move_conversation_image(true));
        app.diff_cursor = 7;
        assert_eq!(
            app.conversation_media_url_at_cursor().as_deref(),
            Some("left")
        );
        assert!(!app.move_conversation_image(true));
        app.diff_cursor = 9;
        assert_eq!(app.conversation_media_url_at_cursor(), None);
    }

    #[test]
    fn conversation_media_url_at_cursor_returns_selected_media() {
        let mut app = App::new_test(test_local_repo());
        app.pr_panel_view = PrPanelView::Conversation;
        app.set_conv_media_map(vec![Some("https://example.com/demo.mp4".to_string())]);

        assert_eq!(
            app.conversation_media_url_at_cursor().as_deref(),
            Some("https://example.com/demo.mp4")
        );
    }

    fn test_pr_comment(
        id: Option<u64>,
        author: &str,
        body: &str,
        comment_type: PrCommentType,
        created_at: &str,
    ) -> PrComment {
        let is_review = matches!(comment_type, PrCommentType::ReviewSummary(_));
        PrComment {
            is_minimized: false,
            id,
            node_id: id.map(|n| format!("IC_{n}")).unwrap_or_default(),
            html_url: id
                .map(|n| format!("https://github.com/o/r/pull/1#issuecomment-{n}"))
                .unwrap_or_default(),
            author: author.into(),
            body: body.into(),
            created_at: created_at.into(),
            updated_at: String::new(),
            comment_type,
            review_id: is_review.then_some(10),
            commit_id: None,
            reactions: Default::default(),
        }
    }

    #[test]
    fn comment_list_unifies_inline_threads_pr_comments_and_reviews_with_filter() {
        let mut app = App::new_test(test_local_repo());
        app.comment_list.open = true;
        app.diff_comments = std::sync::Arc::new(std::collections::HashMap::from([(
            "src/lib.rs".into(),
            vec![crate::types::CommentThread {
                node_id: "t1".into(),
                path: "src/lib.rs".into(),
                line: Some(12),
                original_line: None,
                side: "RIGHT".into(),
                comments: vec![crate::types::ReviewComment {
                    is_minimized: false,
                    id: 100,
                    node_id: "RC_100".into(),
                    html_url: String::new(),
                    review_id: Some(10),
                    author: "alice".into(),
                    body: "inline nit".into(),
                    created_at: "2026-07-12T02:00:00Z".into(),
                    updated_at: String::new(),
                    path: "src/lib.rs".into(),
                    line: Some(12),
                    original_line: None,
                    side: "RIGHT".into(),
                    reactions: Default::default(),
                }],
                is_resolved: false,
                is_outdated: false,
            }],
        )]));
        app.pr_comments = std::sync::Arc::new(vec![
            test_pr_comment(
                Some(1),
                "bob",
                "PR level comment",
                PrCommentType::IssueComment,
                "2026-07-12T01:00:00Z",
            ),
            // Empty COMMENTED review wrapper should be skipped (its inline thread is listed directly)
            test_pr_comment(
                None,
                "alice",
                "",
                PrCommentType::ReviewSummary("COMMENTED".into()),
                "2026-07-12T02:00:00Z",
            ),
            // Bare APPROVED verdict should be included
            test_pr_comment(
                None,
                "carol",
                "",
                PrCommentType::ReviewSummary("APPROVED".into()),
                "2026-07-12T03:00:00Z",
            ),
        ]);

        // All: IssueComment (01:00), Thread (02:00), Approved Review (03:00)
        assert_eq!(app.comment_list_items().len(), 3);
        assert!(matches!(
            app.comment_list_items()[0],
            CommentListItem::PrComment(_)
        ));
        assert!(matches!(
            app.comment_list_items()[1],
            CommentListItem::Thread(_)
        ));
        assert!(matches!(
            app.comment_list_items()[2],
            CommentListItem::PrComment(_)
        ));

        // Press `f` -> Inline only
        app.handle_key(KeyEvent::new(KeyCode::Char('f'), KeyModifiers::NONE));
        assert_eq!(app.comment_list_filter(), CommentListFilter::Inline);
        assert_eq!(app.comment_list_items().len(), 1);
        assert!(matches!(
            app.comment_list_items()[0],
            CommentListItem::Thread(_)
        ));

        // Press `f` -> PR only
        app.handle_key(KeyEvent::new(KeyCode::Char('f'), KeyModifiers::NONE));
        assert_eq!(app.comment_list_filter(), CommentListFilter::Pr);
        assert_eq!(app.comment_list_items().len(), 2);

        // Press `f` -> Reviews only (verdicts / review summaries only)
        app.handle_key(KeyEvent::new(KeyCode::Char('f'), KeyModifiers::NONE));
        assert_eq!(app.comment_list_filter(), CommentListFilter::Reviews);
        assert_eq!(app.comment_list_items().len(), 1);
        assert!(matches!(
            app.comment_list_items()[0],
            CommentListItem::PrComment(comment)
                if matches!(comment.comment_type, PrCommentType::ReviewSummary(_))
        ));

        // Press `f` -> back to All
        app.handle_key(KeyEvent::new(KeyCode::Char('f'), KeyModifiers::NONE));
        assert_eq!(app.comment_list_filter(), CommentListFilter::All);
        assert_eq!(app.comment_list_items().len(), 3);
    }

    #[test]
    fn comment_list_s_and_shift_s_cycle_sort_key_and_direction_and_reorder_items() {
        let mut app = App::new_test(test_local_repo());
        app.comment_list.open = true;
        app.hide_resolved_comments = false;

        let make_comment = |id: u64, created_at: &str, path: &str, line: Option<u64>| {
            crate::types::ReviewComment {
                is_minimized: false,
                id,
                node_id: format!("RC_{id}"),
                html_url: String::new(),
                review_id: Some(10),
                author: "alice".into(),
                body: format!("comment {id}"),
                created_at: created_at.into(),
                updated_at: String::new(),
                path: path.into(),
                line,
                original_line: line,
                side: "RIGHT".into(),
                reactions: Default::default(),
            }
        };

        // t_old_replied: created 01:00, updated 05:00 (reply), path src/z.rs:20, unresolved
        let t_old_replied = crate::types::CommentThread {
            node_id: "t_old_replied".into(),
            path: "src/z.rs".into(),
            line: Some(20),
            original_line: Some(20),
            side: "RIGHT".into(),
            comments: vec![
                make_comment(1, "2026-07-12T01:00:00Z", "src/z.rs", Some(20)),
                make_comment(2, "2026-07-12T05:00:00Z", "src/z.rs", Some(20)),
            ],
            is_resolved: false,
            is_outdated: false,
        };
        // t_outdated: created 02:00, updated 02:00, path src/a.rs:30, outdated unresolved
        let t_outdated = crate::types::CommentThread {
            node_id: "t_outdated".into(),
            path: "src/a.rs".into(),
            line: Some(30),
            original_line: Some(30),
            side: "RIGHT".into(),
            comments: vec![make_comment(
                3,
                "2026-07-12T02:00:00Z",
                "src/a.rs",
                Some(30),
            )],
            is_resolved: false,
            is_outdated: true,
        };
        // t_resolved: created 04:00, updated 04:00, path src/a.rs:5, resolved
        let t_resolved = crate::types::CommentThread {
            node_id: "t_resolved".into(),
            path: "src/a.rs".into(),
            line: Some(5),
            original_line: Some(5),
            side: "RIGHT".into(),
            comments: vec![make_comment(4, "2026-07-12T04:00:00Z", "src/a.rs", Some(5))],
            is_resolved: true,
            is_outdated: false,
        };
        app.diff_comments = std::sync::Arc::new(std::collections::HashMap::from([
            ("src/z.rs".into(), vec![t_old_replied]),
            ("src/a.rs".into(), vec![t_outdated, t_resolved]),
        ]));
        // pr_mid: created 03:00, updated 03:00, active PR comment
        app.pr_comments = std::sync::Arc::new(vec![test_pr_comment(
            Some(99),
            "bob",
            "PR level note",
            PrCommentType::IssueComment,
            "2026-07-12T03:00:00Z",
        )]);

        let ids = |app: &App| -> Vec<String> {
            app.comment_list_items()
                .into_iter()
                .map(|item| match item {
                    CommentListItem::Thread(t) => t.node_id.clone(),
                    CommentListItem::PrComment(c) => format!("pr_{}", c.id.unwrap_or(0)),
                })
                .collect()
        };

        // Default: Created Asc
        assert_eq!(app.comment_list_sort_key(), CommentSortKey::Created);
        assert_eq!(app.comment_list_sort_dir(), SortDir::Asc);
        assert_eq!(
            ids(&app),
            vec!["t_old_replied", "t_outdated", "pr_99", "t_resolved"]
        );

        // Shift+S -> Created Desc (resets index & scroll)
        app.comment_list.index = 2;
        app.comment_list.scroll = 5;
        app.handle_key(KeyEvent::new(KeyCode::Char('S'), KeyModifiers::SHIFT));
        assert_eq!(app.comment_list_sort_key(), CommentSortKey::Created);
        assert_eq!(app.comment_list_sort_dir(), SortDir::Desc);
        assert_eq!(app.comment_list.index, 0);
        assert_eq!(app.comment_list.scroll, 0);
        assert_eq!(
            app.flash_message.as_ref().map(|m| m.0.as_str()),
            Some("Comments sort: created↓")
        );
        assert_eq!(
            ids(&app),
            vec!["t_resolved", "pr_99", "t_outdated", "t_old_replied"]
        );

        // s -> Updated Desc (t_old_replied has reply at 05:00 so it comes first)
        app.handle_key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::NONE));
        assert_eq!(app.comment_list_sort_key(), CommentSortKey::Updated);
        assert_eq!(app.comment_list_sort_dir(), SortDir::Desc);
        assert_eq!(
            ids(&app),
            vec!["t_old_replied", "t_resolved", "pr_99", "t_outdated"]
        );

        // Shift+S -> Updated Asc
        app.handle_key(KeyEvent::new(KeyCode::Char('S'), KeyModifiers::SHIFT));
        assert_eq!(app.comment_list_sort_dir(), SortDir::Asc);
        assert_eq!(
            ids(&app),
            vec!["t_outdated", "pr_99", "t_resolved", "t_old_replied"]
        );

        // s -> Path Asc (threads ordered by path+line, PR comment after threads)
        app.handle_key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::NONE));
        assert_eq!(app.comment_list_sort_key(), CommentSortKey::Path);
        assert_eq!(
            ids(&app),
            vec!["t_resolved", "t_outdated", "t_old_replied", "pr_99"]
        );

        // Shift+S -> Path Desc (threads reversed, PR comment still after threads)
        app.handle_key(KeyEvent::new(KeyCode::Char('S'), KeyModifiers::SHIFT));
        assert_eq!(app.comment_list_sort_dir(), SortDir::Desc);
        assert_eq!(
            ids(&app),
            vec!["t_old_replied", "t_outdated", "t_resolved", "pr_99"]
        );

        // Shift+S back to Asc, then s -> Unresolved Asc (unresolved -> outdated -> PR -> resolved)
        app.handle_key(KeyEvent::new(KeyCode::Char('S'), KeyModifiers::SHIFT));
        app.handle_key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::NONE));
        assert_eq!(app.comment_list_sort_key(), CommentSortKey::Unresolved);
        assert_eq!(app.comment_list_sort_dir(), SortDir::Asc);
        assert_eq!(
            ids(&app),
            vec!["t_old_replied", "t_outdated", "pr_99", "t_resolved"]
        );

        // Shift+S -> Unresolved Desc (resolved -> PR -> outdated -> unresolved)
        app.handle_key(KeyEvent::new(KeyCode::Char('S'), KeyModifiers::SHIFT));
        assert_eq!(
            ids(&app),
            vec!["t_resolved", "pr_99", "t_outdated", "t_old_replied"]
        );

        // Reopening the popup preserves the chosen sort order.
        app.toggle_comment_list_popup();
        assert!(!app.comment_list.open);
        app.toggle_comment_list_popup();
        assert!(app.comment_list.open);
        assert_eq!(app.comment_list_sort_key(), CommentSortKey::Unresolved);
        assert_eq!(app.comment_list_sort_dir(), SortDir::Desc);

        // s -> wraps back to Created
        app.handle_key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::NONE));
        assert_eq!(app.comment_list_sort_key(), CommentSortKey::Created);
    }

    #[test]
    fn comment_list_sort_reverses_same_timestamp_review_comments_and_distinguishes_created_from_path()
     {
        let mut app = App::new_test(test_local_repo());
        app.comment_list.open = true;

        // Multi-comment GitHub reviews share the exact same created_at second.
        let make_thread =
            |id: u64, node_id: &str, path: &str, line: u64| crate::types::CommentThread {
                node_id: node_id.into(),
                path: path.into(),
                line: Some(line),
                original_line: Some(line),
                side: "RIGHT".into(),
                comments: vec![crate::types::ReviewComment {
                    is_minimized: false,
                    id,
                    node_id: format!("RC_{id}"),
                    html_url: String::new(),
                    review_id: Some(50),
                    author: "reviewer".into(),
                    body: format!("comment {id}"),
                    created_at: "2026-07-12T10:00:00Z".into(),
                    updated_at: "2026-07-12T10:00:00Z".into(),
                    path: path.into(),
                    line: Some(line),
                    original_line: Some(line),
                    side: "RIGHT".into(),
                    reactions: Default::default(),
                }],
                is_resolved: false,
                is_outdated: false,
            };

        // Created order (by id): t1 (z.rs:20), t2 (a.rs:10), t3 (m.rs:5)
        app.diff_comments = std::sync::Arc::new(std::collections::HashMap::from([
            (
                "src/z.rs".into(),
                vec![make_thread(101, "t1", "src/z.rs", 20)],
            ),
            (
                "src/a.rs".into(),
                vec![make_thread(102, "t2", "src/a.rs", 10)],
            ),
            (
                "src/m.rs".into(),
                vec![make_thread(103, "t3", "src/m.rs", 5)],
            ),
        ]));

        let ids = |app: &App| -> Vec<String> {
            app.comment_list_items()
                .into_iter()
                .map(|item| match item {
                    CommentListItem::Thread(t) => t.node_id.clone(),
                    CommentListItem::PrComment(c) => format!("pr_{}", c.id.unwrap_or(0)),
                })
                .collect()
        };

        // Created Asc uses creation id when timestamps match (distinct from path order).
        assert_eq!(ids(&app), vec!["t1", "t2", "t3"]);

        // Shift+S -> Created Desc must strictly reverse same-second review comments.
        app.handle_key(KeyEvent::new(KeyCode::Char('S'), KeyModifiers::SHIFT));
        assert_eq!(ids(&app), vec!["t3", "t2", "t1"]);

        // s -> Updated Desc also reverses same-second review comments.
        app.handle_key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::NONE));
        assert_eq!(ids(&app), vec!["t3", "t2", "t1"]);

        // s -> Path Desc orders by path descending (z, m, a).
        app.handle_key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::NONE));
        assert_eq!(ids(&app), vec!["t1", "t3", "t2"]);

        // Shift+S -> Path Asc orders by path ascending (a, m, z).
        app.handle_key(KeyEvent::new(KeyCode::Char('S'), KeyModifiers::SHIFT));
        assert_eq!(ids(&app), vec!["t2", "t3", "t1"]);

        // s -> Unresolved Asc (t1, t2, t3), Shift+S -> Unresolved Desc (t3, t2, t1).
        app.handle_key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::NONE));
        assert_eq!(ids(&app), vec!["t1", "t2", "t3"]);
        app.handle_key(KeyEvent::new(KeyCode::Char('S'), KeyModifiers::SHIFT));
        assert_eq!(ids(&app), vec!["t3", "t2", "t1"]);
    }

    #[test]
    fn comment_list_updated_sort_uses_edited_comment_updated_at() {
        let mut app = App::new_test(test_local_repo());
        app.comment_list.open = true;

        let mut old_edited = test_pr_comment(
            Some(1),
            "bot",
            "summary updated recently",
            PrCommentType::IssueComment,
            "2026-07-12T01:00:00Z",
        );
        old_edited.updated_at = "2026-07-12T09:00:00Z".into();

        let mut newer_unedited = test_pr_comment(
            Some(2),
            "alice",
            "newer comment",
            PrCommentType::IssueComment,
            "2026-07-12T05:00:00Z",
        );
        newer_unedited.updated_at = "2026-07-12T05:00:00Z".into();

        app.pr_comments = std::sync::Arc::new(vec![old_edited, newer_unedited]);

        let ids = |app: &App| -> Vec<u64> {
            app.comment_list_items()
                .into_iter()
                .filter_map(|item| match item {
                    CommentListItem::PrComment(c) => c.id,
                    CommentListItem::Thread(_) => None,
                })
                .collect()
        };

        // Created Asc: id 1 (01:00) before id 2 (05:00)
        assert_eq!(ids(&app), vec![1, 2]);

        // s -> Updated Asc: id 2 (updated 05:00) before id 1 (updated 09:00)
        app.handle_key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::NONE));
        assert_eq!(ids(&app), vec![2, 1]);

        // Shift+S -> Updated Desc: id 1 (updated 09:00) before id 2 (updated 05:00)
        app.handle_key(KeyEvent::new(KeyCode::Char('S'), KeyModifiers::SHIFT));
        assert_eq!(ids(&app), vec![1, 2]);
    }

    #[test]
    fn reviews_for_commit_groups_verdicts_and_keeps_latest_per_author() {
        let mut app = App::new_test(test_local_repo());
        let mut dismissed = test_pr_comment(
            None,
            "alice",
            "",
            PrCommentType::ReviewSummary("DISMISSED".into()),
            "2026-07-12T01:00:00Z",
        );
        dismissed.commit_id = Some("sha1111111".into());
        let mut changes = test_pr_comment(
            None,
            "bob",
            "please fix",
            PrCommentType::ReviewSummary("CHANGES_REQUESTED".into()),
            "2026-07-12T02:00:00Z",
        );
        changes.commit_id = Some("sha1111111".into());
        let mut bob_reapproved = test_pr_comment(
            None,
            "Bob",
            "",
            PrCommentType::ReviewSummary("APPROVED".into()),
            "2026-07-12T03:00:00Z",
        );
        bob_reapproved.commit_id = Some("sha1111111".into());
        let mut commented = test_pr_comment(
            None,
            "carol",
            "just a note",
            PrCommentType::ReviewSummary("COMMENTED".into()),
            "2026-07-12T04:00:00Z",
        );
        commented.commit_id = Some("sha1111111".into());
        let mut other_commit = test_pr_comment(
            None,
            "dave",
            "",
            PrCommentType::ReviewSummary("APPROVED".into()),
            "2026-07-12T05:00:00Z",
        );
        other_commit.commit_id = Some("sha2222222".into());

        app.pr_comments = std::sync::Arc::new(vec![
            dismissed,
            changes,
            bob_reapproved,
            commented,
            other_commit,
        ]);

        let badges = app.reviews_for_commit("sha1111111");
        assert_eq!(badges.len(), 2);
        assert_eq!(badges[0].author, "alice");
        assert_eq!(badges[0].state, crate::types::ReviewerState::Dismissed);
        assert_eq!(badges[1].author, "Bob");
        assert_eq!(badges[1].state, crate::types::ReviewerState::Approved);

        let second = app.reviews_for_commit("sha2222222");
        assert_eq!(second.len(), 1);
        assert_eq!(second[0].author, "dave");
        assert_eq!(second[0].state, crate::types::ReviewerState::Approved);
    }

    #[test]
    fn comment_list_pr_comment_supports_quote_reply_minimize_reaction_and_enter_focus() {
        let mut app = App::new_test(test_local_repo());
        app.comment_list.open = true;
        app.pr_comments = std::sync::Arc::new(vec![test_pr_comment(
            Some(7),
            "bob",
            "Please split this helper",
            PrCommentType::IssueComment,
            "2026-07-12T01:00:00Z",
        )]);

        // Enter on PR comment focuses Discussion detail pane without closing
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(app.comment_list.open);
        assert!(app.discussion_detail_focused());

        // + opens reaction selector on top of Comments
        app.handle_key(KeyEvent::new(KeyCode::Char('+'), KeyModifiers::NONE));
        assert!(app.reaction_selector_open);
        assert_eq!(
            app.reaction_selector_target,
            Some(crate::types::ReactionTarget::IssueComment(7))
        );
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert!(!app.reaction_selector_open);
        assert!(app.comment_list.open);

        // m minimizes PR comment via node_id
        app.handle_key(KeyEvent::new(KeyCode::Char('m'), KeyModifiers::NONE));
        assert!(matches!(
            app.pending_action,
            Some(PendingAction::MinimizeComment { ref node_id }) if node_id == "IC_7"
        ));

        // r starts a quoted PR-level reply
        app.handle_key(KeyEvent::new(KeyCode::Char('r'), KeyModifiers::NONE));
        assert!(!app.comment_list.open);
        assert!(app.comment_editing);
        assert_eq!(app.comment_target, CommentTarget::PrLevel);
        let body = app.comment.lines().join("\n");
        assert!(body.contains("> @bob:"), "{body}");
        assert!(body.contains("> Please split this helper"), "{body}");
    }

    #[test]
    fn comment_list_o_selects_urls_from_pr_comment_and_preserves_position() {
        let mut app = App::new_test(test_local_repo());
        app.screen = Screen::Review(0);
        app.pull_requests
            .push(PullRequest::for_test("review-owner", "review-repo", 123));
        app.comment_list.open = true;
        app.pr_comments = std::sync::Arc::new(vec![test_pr_comment(
            Some(2),
            "bob",
            "#420 を先にマージしてください。#420\n\n[Claude Code](https://example.com/claude)",
            PrCommentType::IssueComment,
            "2026-07-12T01:00:00Z",
        )]);
        app.comment_list.scroll = 4;
        app.comment_list.pane_focus = DiscussionPaneFocus::Detail;

        app.handle_key(KeyEvent::new(KeyCode::Char('o'), KeyModifiers::NONE));

        assert!(app.code_nav.url_selector_open);
        assert!(app.comment_list.open);
        assert_eq!(
            app.code_nav
                .url_selector_urls
                .iter()
                .map(|item| (item.label.as_str(), item.display_value.as_str()))
                .collect::<Vec<_>>(),
            [
                (
                    "#420",
                    "https://github.com/review-owner/review-repo/issues/420"
                ),
                ("Claude Code", "https://example.com/claude"),
            ]
        );

        let mut terminal = Terminal::new(TestBackend::new(120, 36)).unwrap();
        terminal
            .draw(|frame| crate::ui::review_view::draw(frame, &app))
            .unwrap();
        let text = terminal
            .backend()
            .buffer()
            .content
            .iter()
            .map(|cell| cell.symbol())
            .collect::<String>();
        assert!(text.contains("Open URL"));
        assert!(text.contains("example.com/claude"));

        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert!(!app.code_nav.url_selector_open);
        assert!(app.comment_list.open);
        assert_eq!(app.comment_list.scroll, 4);
        assert_eq!(app.comment_list.pane_focus, DiscussionPaneFocus::Detail);
    }

    #[test]
    fn ci_popup_arrow_keys_scroll_the_check_list_horizontally() {
        let mut app = App::new_test(test_local_repo());
        app.screen = Screen::Review(0);
        let mut pr = test_pr("");
        pr.check_runs.push(crate::types::CheckRun {
            name: "a-very-long-check-name".into(),
            state: crate::types::ChecksState::Success,
            status: String::new(),
            details_url: String::new(),
            conclusion: "SUCCESS".into(),
            started_at: None,
            completed_at: None,
            output_summary: String::new(),
        });
        app.pull_requests.push(pr);

        app.handle_ci_popup_key(KeyEvent::new(KeyCode::Right, KeyModifiers::NONE));
        assert_eq!(app.comment_list.list_h_scroll, 8);

        app.handle_ci_popup_key(KeyEvent::new(KeyCode::Left, KeyModifiers::NONE));
        assert_eq!(app.comment_list.list_h_scroll, 0);
    }

    #[test]
    fn ci_popup_ctrl_keys_page_the_selection_when_the_list_is_focused() {
        let mut app = App::new_test(test_local_repo());
        app.screen = Screen::Review(0);
        let mut pr = test_pr("");
        for i in 0..60 {
            pr.check_runs.push(crate::types::CheckRun {
                name: format!("check-{i:02}"),
                state: crate::types::ChecksState::Success,
                status: String::new(),
                details_url: String::new(),
                conclusion: "SUCCESS".into(),
                started_at: None,
                completed_at: None,
                output_summary: String::new(),
            });
        }
        app.pull_requests.push(pr);
        app.ci_popup.open = true;
        let order = app.visible_ci_check_indices();
        let position = |app: &App| order.iter().position(|&i| i == app.ci_popup.index).unwrap();
        app.ci_popup.index = order[0];
        app.ci_popup.annotation_scroll = 3;

        app.handle_ci_popup_key(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::CONTROL));
        let half_page = position(&app);
        assert!(half_page > 0);
        assert_eq!(app.ci_popup.annotation_scroll, 0);

        app.handle_ci_popup_key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
        assert_eq!(position(&app), 0);

        app.handle_ci_popup_key(KeyEvent::new(KeyCode::Char('f'), KeyModifiers::CONTROL));
        assert!(position(&app) >= half_page);

        app.handle_ci_popup_key(KeyEvent::new(KeyCode::Char('b'), KeyModifiers::CONTROL));
        assert_eq!(position(&app), 0);

        for _ in 0..order.len() {
            app.handle_ci_popup_key(KeyEvent::new(KeyCode::Char('f'), KeyModifiers::CONTROL));
        }
        assert_eq!(position(&app), order.len() - 1);
    }

    #[test]
    fn ci_detail_ctrl_du_moves_cursor_by_half_page() {
        let mut app = App::new_test(test_local_repo());
        app.screen = Screen::Review(0);
        let mut pr = test_pr("");
        let details_url = "https://github.com/acme/rocket/actions/runs/123/job/456";
        pr.check_runs.push(crate::types::CheckRun {
            name: "test".into(),
            state: crate::types::ChecksState::Success,
            status: String::new(),
            details_url: details_url.into(),
            conclusion: "SUCCESS".into(),
            started_at: None,
            completed_at: None,
            output_summary: String::new(),
        });
        app.pull_requests.push(pr);
        app.ci_popup.open = true;
        app.cache_ci_log(
            details_url.into(),
            CiLogState::Loaded(std::sync::Arc::new(long_ci_log_body(100))),
        );
        render_ci_popup(&app);
        app.handle_ci_popup_key(KeyEvent::new(KeyCode::Char('l'), KeyModifiers::NONE));
        app.set_ci_detail_cursor(0);
        app.set_ci_detail_scroll(0);

        let before = app.ci_detail_cursor();
        app.handle_ci_popup_key(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::CONTROL));
        let after_d = app.ci_detail_cursor();
        assert!(after_d > before, "ctrl-d should advance the detail cursor");

        app.handle_ci_popup_key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
        assert_eq!(app.ci_detail_cursor(), before);

        app.handle_ci_popup_key(KeyEvent::new(KeyCode::Char('f'), KeyModifiers::CONTROL));
        let after_f = app.ci_detail_cursor();
        assert!(after_f > after_d, "ctrl-f should move farther than ctrl-d");

        app.handle_ci_popup_key(KeyEvent::new(KeyCode::Char('b'), KeyModifiers::CONTROL));
        assert_eq!(app.ci_detail_cursor(), before);
    }

    #[test]
    fn ci_log_scroll_stops_at_the_last_visible_page() {
        let mut app = App::new_test(test_local_repo());
        app.screen = Screen::Review(0);
        let mut pr = test_pr("");
        let details_url = "https://github.com/acme/rocket/actions/runs/123/job/456";
        pr.check_runs.push(crate::types::CheckRun {
            name: "test".into(),
            state: crate::types::ChecksState::Failure,
            status: String::new(),
            details_url: details_url.into(),
            conclusion: "FAILURE".into(),
            started_at: None,
            completed_at: None,
            output_summary: String::new(),
        });
        app.pull_requests.push(pr);
        app.cache_ci_log(
            details_url.into(),
            CiLogState::Loaded(std::sync::Arc::new(long_ci_log_body(100))),
        );
        app.ci_popup.open = true;
        render_ci_popup(&app);
        app.handle_ci_popup_key(KeyEvent::new(KeyCode::Char('l'), KeyModifiers::NONE));

        let max_scroll = app.ci_detail_max_scroll();
        assert!(max_scroll > 1);

        app.handle_ci_popup_key(KeyEvent::new(KeyCode::Char('G'), KeyModifiers::NONE));
        assert_eq!(app.ci_popup.annotation_scroll, max_scroll);
        app.handle_ci_popup_key(KeyEvent::new(KeyCode::Char('J'), KeyModifiers::SHIFT));
        assert_eq!(app.ci_popup.annotation_scroll, max_scroll);
        app.handle_ci_popup_key(KeyEvent::new(KeyCode::Char('K'), KeyModifiers::SHIFT));
        assert_eq!(app.ci_popup.annotation_scroll, max_scroll - 1);
    }

    #[test]
    fn ci_log_end_jump_refreshes_bounds_after_selection_changes_without_redraw() {
        let mut app = App::new_test(test_local_repo());
        app.screen = Screen::Review(0);
        let mut pr = test_pr("");
        let first_url = "https://github.com/acme/rocket/actions/runs/123/job/1";
        let second_url = "https://github.com/acme/rocket/actions/runs/123/job/2";
        for (name, details_url) in [("short", first_url), ("long", second_url)] {
            pr.check_runs.push(crate::types::CheckRun {
                name: name.into(),
                state: crate::types::ChecksState::Failure,
                status: String::new(),
                details_url: details_url.into(),
                conclusion: "FAILURE".into(),
                started_at: None,
                completed_at: None,
                output_summary: String::new(),
            });
        }
        app.pull_requests.push(pr);
        app.cache_ci_log(
            second_url.into(),
            CiLogState::Loaded(std::sync::Arc::new(long_ci_log_body(100))),
        );
        app.ci_popup.open = true;
        render_ci_popup(&app);
        assert_eq!(app.ci_detail_max_scroll(), 0);

        app.handle_ci_popup_key(KeyEvent::new(KeyCode::Char('j'), KeyModifiers::NONE));
        app.handle_ci_popup_key(KeyEvent::new(KeyCode::Char('l'), KeyModifiers::NONE));
        app.handle_ci_popup_key(KeyEvent::new(KeyCode::Char('G'), KeyModifiers::NONE));
        app.handle_ci_popup_key(KeyEvent::new(KeyCode::Char('j'), KeyModifiers::NONE));
        app.handle_ci_popup_key(KeyEvent::new(KeyCode::Char('k'), KeyModifiers::NONE));

        render_ci_popup(&app);
        let max_scroll = app.ci_detail_max_scroll();
        assert!(max_scroll > 1);
        assert_eq!(app.ci_annotation_scroll(), max_scroll - 1);

        app.handle_ci_popup_key(KeyEvent::new(KeyCode::Char('h'), KeyModifiers::NONE));
        app.handle_ci_popup_key(KeyEvent::new(KeyCode::Char('J'), KeyModifiers::SHIFT));
        assert_eq!(app.ci_annotation_scroll(), max_scroll);
        app.handle_ci_popup_key(KeyEvent::new(KeyCode::Char('K'), KeyModifiers::SHIFT));
        assert_eq!(app.ci_annotation_scroll(), max_scroll - 1);

        for _ in 0..max_scroll + 5 {
            app.handle_ci_popup_key(KeyEvent::new(KeyCode::Char('K'), KeyModifiers::SHIFT));
        }
        render_ci_popup(&app);
        app.handle_ci_popup_key(KeyEvent::new(KeyCode::Char('J'), KeyModifiers::SHIFT));
        assert_eq!(app.ci_annotation_scroll(), 1);
    }

    #[test]
    fn ci_log_keeps_relative_scroll_after_selection_changes_without_redraw() {
        let mut app = App::new_test(test_local_repo());
        app.screen = Screen::Review(0);
        let mut pr = test_pr("");
        let first_url = "https://github.com/acme/rocket/actions/runs/123/job/1";
        let second_url = "https://github.com/acme/rocket/actions/runs/123/job/2";
        for details_url in [first_url, second_url] {
            pr.check_runs.push(crate::types::CheckRun {
                name: details_url.into(),
                state: crate::types::ChecksState::Failure,
                status: String::new(),
                details_url: details_url.into(),
                conclusion: "FAILURE".into(),
                started_at: None,
                completed_at: None,
                output_summary: String::new(),
            });
        }
        app.pull_requests.push(pr);
        app.cache_ci_log(
            second_url.into(),
            CiLogState::Loaded(std::sync::Arc::new(long_ci_log_body(100))),
        );
        app.ci_popup.open = true;
        render_ci_popup(&app);

        app.handle_ci_popup_key(KeyEvent::new(KeyCode::Char('j'), KeyModifiers::NONE));
        app.handle_ci_popup_key(KeyEvent::new(KeyCode::Char('l'), KeyModifiers::NONE));
        app.handle_ci_popup_key(KeyEvent::new(KeyCode::Char('J'), KeyModifiers::SHIFT));
        render_ci_popup(&app);
        assert_eq!(app.ci_annotation_scroll(), 1);

        app.handle_ci_popup_key(KeyEvent::new(KeyCode::Char('h'), KeyModifiers::NONE));
        app.handle_ci_popup_key(KeyEvent::new(KeyCode::Char('k'), KeyModifiers::NONE));
        render_ci_popup(&app);
        app.handle_ci_popup_key(KeyEvent::new(KeyCode::Char('j'), KeyModifiers::NONE));
        app.handle_ci_popup_key(KeyEvent::new(KeyCode::Char('l'), KeyModifiers::NONE));
        app.handle_ci_popup_key(KeyEvent::new(KeyCode::Char('f'), KeyModifiers::CONTROL));
        render_ci_popup(&app);
        assert!(app.ci_annotation_scroll() > 1);
    }

    #[test]
    fn ci_popup_gg_and_upper_g_jump_to_ends() {
        let mut app = App::new_test(test_local_repo());
        app.screen = Screen::Review(0);
        let mut pr = test_pr("");
        pr.check_runs = (0..3)
            .map(|index| crate::types::CheckRun {
                name: format!("check-{index}"),
                state: crate::types::ChecksState::Success,
                status: String::new(),
                details_url: String::new(),
                conclusion: "SUCCESS".into(),
                started_at: None,
                completed_at: None,
                output_summary: String::new(),
            })
            .collect();
        app.pull_requests.push(pr);
        app.ci_popup.index = 1;
        app.ci_popup.annotation_scroll = 4;

        app.handle_ci_popup_key(KeyEvent::new(KeyCode::Char('g'), KeyModifiers::NONE));
        app.handle_ci_popup_key(KeyEvent::new(KeyCode::Char('g'), KeyModifiers::NONE));
        assert_eq!(app.ci_popup.index, 0);
        assert_eq!(app.ci_popup.annotation_scroll, 0);

        app.handle_ci_popup_key(KeyEvent::new(KeyCode::Char('G'), KeyModifiers::NONE));
        assert_eq!(app.ci_popup.index, 2);

        app.handle_ci_popup_key(KeyEvent::new(KeyCode::Char('l'), KeyModifiers::NONE));
        app.handle_ci_popup_key(KeyEvent::new(KeyCode::Char('j'), KeyModifiers::NONE));
        assert_eq!(app.ci_popup.index, 2);
        assert_eq!(app.ci_popup.annotation_scroll, 0);
    }

    #[test]
    fn ci_popup_slash_filters_checks_and_keeps_selection_on_a_visible_run() {
        let mut app = App::new_test(test_local_repo());
        app.screen = Screen::Review(0);
        let mut pr = test_pr("");
        pr.check_runs = ["build", "test-linux", "test-macos"]
            .into_iter()
            .map(|name| crate::types::CheckRun {
                name: name.into(),
                state: crate::types::ChecksState::Success,
                status: String::new(),
                details_url: format!("https://example.com/{name}"),
                conclusion: "SUCCESS".into(),
                started_at: None,
                completed_at: None,
                output_summary: String::new(),
            })
            .collect();
        app.pull_requests.push(pr);
        app.ci_popup.open = true;

        app.handle_ci_popup_key(KeyEvent::new(KeyCode::Char('/'), KeyModifiers::NONE));
        for character in "test".chars() {
            app.handle_ci_popup_key(KeyEvent::new(KeyCode::Char(character), KeyModifiers::NONE));
        }

        assert!(app.ci_popup.search.editing);
        assert_eq!(app.ci_popup.search.query(), "test");
        assert_eq!(app.visible_ci_check_indices(), vec![1, 2]);
        assert_eq!(app.ci_popup.index, 1);

        app.handle_ci_popup_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        app.handle_ci_popup_key(KeyEvent::new(KeyCode::Char('j'), KeyModifiers::NONE));
        assert_eq!(app.ci_popup.index, 2);

        assert!(!app.ci_popup.search.editing);
        assert_eq!(app.ci_popup.search.query(), "test");

        app.handle_ci_popup_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert!(app.ci_popup.open);
        assert!(app.ci_popup.search.query().is_empty());
        assert_eq!(app.visible_ci_check_indices(), vec![0, 1, 2]);
    }

    #[test]
    fn ci_popup_with_no_filter_matches_does_not_act_on_the_hidden_selection() {
        let mut app = App::new_test(test_local_repo());
        app.screen = Screen::Review(0);
        let mut pr = test_pr("");
        pr.check_runs.push(crate::types::CheckRun {
            name: "build".into(),
            state: crate::types::ChecksState::Failure,
            status: String::new(),
            details_url: "https://github.com/acme/rocket/actions/runs/123/job/456".into(),
            conclusion: "FAILURE".into(),
            started_at: None,
            completed_at: None,
            output_summary: String::new(),
        });
        app.pull_requests.push(pr);
        app.ci_popup.open = true;

        app.handle_ci_popup_key(KeyEvent::new(KeyCode::Char('/'), KeyModifiers::NONE));
        app.handle_ci_popup_key(KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE));
        app.handle_ci_popup_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        app.handle_ci_popup_key(KeyEvent::new(KeyCode::Char('r'), KeyModifiers::NONE));

        assert!(app.pending_action.is_none());
        assert!(app.ci_popup.open);
    }

    #[test]
    fn ci_popup_orders_actionable_checks_first_and_selects_top_on_open() {
        let mut app = App::new_test(test_local_repo());
        app.screen = Screen::Review(0);
        let mut pr = test_pr("");
        let make = |name: &str, state, status: &str, conclusion: &str| crate::types::CheckRun {
            name: name.into(),
            state,
            status: status.into(),
            details_url: format!("https://example.com/{name}"),
            conclusion: conclusion.into(),
            started_at: None,
            completed_at: None,
            output_summary: String::new(),
        };
        pr.check_runs = vec![
            make(
                "pass",
                crate::types::ChecksState::Success,
                "COMPLETED",
                "SUCCESS",
            ),
            make(
                "skipped",
                crate::types::ChecksState::Success,
                "COMPLETED",
                "SKIPPED",
            ),
            make("queued", crate::types::ChecksState::Pending, "QUEUED", ""),
            make(
                "running",
                crate::types::ChecksState::Pending,
                "IN_PROGRESS",
                "",
            ),
            make("waiting", crate::types::ChecksState::Pending, "WAITING", ""),
            make(
                "cancelled",
                crate::types::ChecksState::Failure,
                "COMPLETED",
                "CANCELLED",
            ),
            make(
                "action",
                crate::types::ChecksState::Failure,
                "COMPLETED",
                "ACTION_REQUIRED",
            ),
            make(
                "failed",
                crate::types::ChecksState::Failure,
                "COMPLETED",
                "FAILURE",
            ),
        ];
        app.pull_requests.push(pr);

        app.toggle_checks_panel();

        let visible_names: Vec<&str> = app
            .visible_ci_check_indices()
            .into_iter()
            .map(|i| app.pull_requests[0].check_runs[i].name.as_str())
            .collect();
        assert_eq!(
            visible_names,
            vec![
                "action",
                "failed",
                "cancelled",
                "waiting",
                "running",
                "queued",
                "pass",
                "skipped",
            ]
        );
        assert_eq!(
            app.pull_requests[0].check_runs[app.ci_popup.index].name,
            "action"
        );

        app.handle_ci_popup_key(KeyEvent::new(KeyCode::Char('j'), KeyModifiers::NONE));
        assert_eq!(
            app.pull_requests[0].check_runs[app.ci_popup.index].name,
            "failed"
        );
    }

    #[test]
    fn ci_detail_cursor_moves_with_jk_and_toggles_group_under_cursor() {
        let mut app = App::new_test(test_local_repo());
        app.screen = Screen::Review(0);
        let mut pr = test_pr("");
        let details_url = "https://github.com/acme/rocket/actions/runs/123/job/456";
        pr.check_runs.push(crate::types::CheckRun {
            name: "test".into(),
            state: crate::types::ChecksState::Failure,
            status: String::new(),
            details_url: details_url.into(),
            conclusion: "FAILURE".into(),
            started_at: None,
            completed_at: None,
            output_summary: String::new(),
        });
        app.pull_requests.push(pr);
        let body = "\
2026-07-21T20:21:47Z ##[group]Quiet Setup
2026-07-21T20:21:48Z ok
2026-07-21T20:21:49Z ##[endgroup]
2026-07-21T20:21:50Z ##[group]Failing Step
2026-07-21T20:21:51Z ##[error]boom
2026-07-21T20:21:52Z ##[endgroup]
";
        app.cache_ci_log(
            details_url.into(),
            CiLogState::Loaded(std::sync::Arc::new(body.into())),
        );
        app.ci_popup.open = true;
        // Skip first-issue autoscroll so cursor/scroll stay at the top for this test.
        let _ = app.take_ci_log_autoscroll_pending(details_url);
        render_ci_popup(&app);
        app.handle_ci_popup_key(KeyEvent::new(KeyCode::Char('l'), KeyModifiers::NONE));

        let meta = app.ci_log_line_meta();
        let quiet_header = meta
            .iter()
            .position(|m| m.group_header == Some(0))
            .expect("quiet group header");
        app.set_ci_detail_cursor(quiet_header);
        app.set_ci_detail_scroll(0);
        assert_eq!(app.ci_detail_cursor(), quiet_header);

        app.handle_ci_popup_key(KeyEvent::new(KeyCode::Char('j'), KeyModifiers::NONE));
        assert_eq!(app.ci_detail_cursor(), quiet_header + 1);

        app.handle_ci_popup_key(KeyEvent::new(KeyCode::Char('k'), KeyModifiers::NONE));
        assert_eq!(app.ci_detail_cursor(), quiet_header);

        app.handle_ci_popup_key(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE));
        let fold = app.ci_log_fold_state(details_url);
        assert!(matches!(
            fold,
            crate::ui::review_view::ci_log::CiLogFoldState::Manual(ref set) if set.contains(&0)
        ));
        render_ci_popup(&app);
        assert_eq!(app.ci_detail_cursor(), quiet_header);
    }

    #[test]
    fn ci_popup_o_opens_selected_run_while_upper_o_expands_all_log_groups() {
        let mut app = App::new_test(test_local_repo());
        app.screen = Screen::Review(0);
        let mut pr = test_pr("");
        let details_url = "https://github.com/acme/rocket/actions/runs/123/job/456";
        pr.check_runs.push(crate::types::CheckRun {
            name: "test".into(),
            state: crate::types::ChecksState::Failure,
            status: String::new(),
            details_url: details_url.into(),
            conclusion: "FAILURE".into(),
            started_at: None,
            completed_at: None,
            output_summary: String::new(),
        });
        app.pull_requests.push(pr);
        let body = "\
2026-07-21T20:21:47Z ##[group]Quiet Setup
2026-07-21T20:21:48Z ok
2026-07-21T20:21:49Z ##[endgroup]
2026-07-21T20:21:50Z ##[group]Failing Step
2026-07-21T20:21:51Z ##[error]boom
2026-07-21T20:21:52Z ##[endgroup]
";
        app.cache_ci_log(
            details_url.into(),
            CiLogState::Loaded(std::sync::Arc::new(body.into())),
        );
        app.ci_popup.open = true;
        let _ = app.take_ci_log_autoscroll_pending(details_url);
        render_ci_popup(&app);
        app.handle_ci_popup_key(KeyEvent::new(KeyCode::Char('l'), KeyModifiers::NONE));
        assert_eq!(app.comment_list.pane_focus, DiscussionPaneFocus::Detail);

        // lowercase o opens the external CI URL (same convention as review `o`),
        // so it must not steal the expand-all fold shortcut.
        app.handle_ci_popup_key(KeyEvent::new(KeyCode::Char('o'), KeyModifiers::NONE));
        assert!(matches!(
            app.ci_log_fold_state(details_url),
            crate::ui::review_view::ci_log::CiLogFoldState::Smart
        ));

        app.handle_ci_popup_key(KeyEvent::new(KeyCode::Char('O'), KeyModifiers::SHIFT));
        let fold = app.ci_log_fold_state(details_url);
        assert!(matches!(
            fold,
            crate::ui::review_view::ci_log::CiLogFoldState::Manual(ref set)
                if set.contains(&0) && set.contains(&1)
        ));

        // Enter no longer opens external CI pages from this popup.
        app.set_ci_log_fold_state(
            details_url,
            crate::ui::review_view::ci_log::CiLogFoldState::Smart,
        );
        app.handle_ci_popup_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(matches!(
            app.ci_log_fold_state(details_url),
            crate::ui::review_view::ci_log::CiLogFoldState::Smart
        ));
    }

    #[test]
    fn ci_popup_upper_l_queues_the_selected_actions_log_once() {
        let mut app = App::new_test(test_local_repo());
        app.screen = Screen::Review(0);
        let mut pr = test_pr("");
        pr.check_runs.push(crate::types::CheckRun {
            name: "test".into(),
            state: crate::types::ChecksState::Failure,
            status: String::new(),
            details_url: "https://github.com/acme/rocket/actions/runs/123/job/456".into(),
            conclusion: "FAILURE".into(),
            started_at: None,
            completed_at: None,
            output_summary: String::new(),
        });
        app.pull_requests.push(pr);

        app.handle_ci_popup_key(KeyEvent::new(KeyCode::Char('L'), KeyModifiers::SHIFT));
        app.handle_ci_popup_key(KeyEvent::new(KeyCode::Char('L'), KeyModifiers::SHIFT));

        assert_eq!(app.ci_popup.log_fetch_queue.borrow().len(), 1);
        assert!(matches!(
            app.ci_log_state("https://github.com/acme/rocket/actions/runs/123/job/456"),
            Some(CiLogState::Loading)
        ));

        app.ci_popup.log_fetch_queue.borrow_mut().clear();
        app.cache_ci_log(
            "https://github.com/acme/rocket/actions/runs/123/job/456".into(),
            CiLogState::Failed("temporary failure".into()),
        );
        app.handle_ci_popup_key(KeyEvent::new(KeyCode::Char('L'), KeyModifiers::SHIFT));
        assert_eq!(app.ci_popup.log_fetch_queue.borrow().len(), 1);
    }

    #[test]
    fn ci_popup_upper_l_rejects_non_actions_checks() {
        let mut app = App::new_test(test_local_repo());
        app.screen = Screen::Review(0);
        let mut pr = test_pr("");
        pr.check_runs.push(crate::types::CheckRun {
            name: "external".into(),
            state: crate::types::ChecksState::Failure,
            status: String::new(),
            details_url: "https://ci.example.com/build/123".into(),
            conclusion: "FAILURE".into(),
            started_at: None,
            completed_at: None,
            output_summary: String::new(),
        });
        app.pull_requests.push(pr);

        app.handle_ci_popup_key(KeyEvent::new(KeyCode::Char('L'), KeyModifiers::SHIFT));

        assert!(app.ci_popup.log_fetch_queue.borrow().is_empty());
        assert_eq!(
            app.flash_message.as_ref().map(|message| message.0.as_str()),
            Some("Logs unsupported for this CI")
        );
    }

    #[test]
    fn comment_list_skips_minimized_pr_comments_and_keeps_toggle_when_all_hidden() {
        let mut app = App::new_test(test_local_repo());
        app.comment_list.open = true;
        app.pr_comments = std::sync::Arc::new(vec![
            PrComment {
                is_minimized: true,
                ..test_pr_comment(
                    Some(1),
                    "bot",
                    "https://example.com/hidden",
                    PrCommentType::IssueComment,
                    "2026-07-12T01:00:00Z",
                )
            },
            test_pr_comment(
                Some(2),
                "alice",
                "https://example.com/visible",
                PrCommentType::IssueComment,
                "2026-07-12T02:00:00Z",
            ),
            PrComment {
                is_minimized: true,
                ..test_pr_comment(
                    None,
                    "reviewer",
                    "minimized review",
                    PrCommentType::ReviewSummary("COMMENTED".into()),
                    "2026-07-12T03:00:00Z",
                )
            },
        ]);
        assert_eq!(app.comment_list_items().len(), 1);

        // Keep only the single minimized comment so 0/1 are visible.
        app.pr_comments = std::sync::Arc::new(vec![app.pr_comments[0].clone()]);
        app.screen = Screen::Review(0);
        app.pull_requests.push(PullRequest::for_test("o", "r", 1));
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 40)).unwrap();
        terminal.draw(|frame| app.draw(frame)).unwrap();
        let text = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect::<String>();
        assert!(text.contains("No comments"), "{text}");
        assert!(text.contains("Comments (0/1)"), "{text}");
        assert!(text.contains("show resolved"), "{text}");

        app.handle_key(KeyEvent::new(KeyCode::Char('z'), KeyModifiers::NONE));
        assert!(!app.hide_resolved_comments);
        assert!(app.comment_list.open);
        assert_eq!(app.comment_list_items().len(), 1);
    }

    fn rendered_review(app: &App) -> String {
        let mut terminal = Terminal::new(TestBackend::new(120, 40)).unwrap();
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

    fn long_marked_body() -> String {
        (0..80)
            .map(|i| format!("MARK{i:02}"))
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn paint_after_g_then_k(app: &mut App) -> (String, String) {
        let _ = rendered_review(app);
        app.handle_key(KeyEvent::new(KeyCode::Char('G'), KeyModifiers::NONE));
        let at_end = rendered_review(app);
        app.handle_key(KeyEvent::new(KeyCode::Char('k'), KeyModifiers::NONE));
        let after_k = rendered_review(app);
        (at_end, after_k)
    }

    #[test]
    fn pr_comment_detail_k_after_g_scrolls_the_painted_body() {
        let mut app = App::new_test(test_local_repo());
        app.screen = Screen::Review(0);
        app.pull_requests = vec![test_pr("")];
        app.comment_list.open = true;
        app.pr_comments = std::sync::Arc::new(vec![test_pr_comment(
            Some(1),
            "alice",
            &long_marked_body(),
            PrCommentType::IssueComment,
            "2026-07-12T00:00:00Z",
        )]);

        app.handle_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE));
        assert!(app.discussion_detail_focused());
        let (at_end, after_k) = paint_after_g_then_k(&mut app);

        assert!(
            at_end.contains("MARK79"),
            "G should paint the end of the PR comment body"
        );
        assert_ne!(
            after_k, at_end,
            "k after G left the PR comment detail on the same page"
        );
    }

    #[test]
    fn comment_detail_k_after_g_scrolls_the_painted_body() {
        let mut app = App::new_test(test_local_repo());
        app.screen = Screen::Review(0);
        app.pull_requests = vec![test_pr("")];
        app.comment_list.open = true;
        app.diff_comments = std::sync::Arc::new(std::collections::HashMap::from([(
            "src/lib.rs".into(),
            vec![crate::types::CommentThread {
                node_id: "thread".into(),
                path: "src/lib.rs".into(),
                line: Some(4),
                original_line: None,
                side: "RIGHT".into(),
                comments: vec![crate::types::ReviewComment {
                    is_minimized: false,
                    id: 9,
                    node_id: "comment".into(),
                    html_url: String::new(),
                    review_id: None,
                    author: "alice".into(),
                    body: long_marked_body(),
                    created_at: "2026-07-12T00:00:00Z".into(),
                    updated_at: String::new(),
                    path: "src/lib.rs".into(),
                    line: Some(4),
                    original_line: None,
                    side: "RIGHT".into(),
                    reactions: std::collections::HashMap::new(),
                }],
                is_resolved: false,
                is_outdated: false,
            }],
        )]));

        app.handle_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE));
        assert!(app.discussion_detail_focused());
        let (at_end, after_k) = paint_after_g_then_k(&mut app);

        assert!(
            at_end.contains("MARK79"),
            "G should paint the end of the comment body"
        );
        assert_ne!(
            after_k, at_end,
            "k after G left the comment detail on the same page"
        );
    }
}
