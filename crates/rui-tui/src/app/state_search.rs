use super::*;

impl App {
    pub(super) fn suspend_list_search(&mut self) {
        if matches!(self.screen, Screen::List) {
            self.suspended_list_search_query = Some(self.search.query().to_string());
            self.search.cancel();
        }
    }

    pub(super) fn restore_list_search(&mut self) {
        self.search.cancel();
        if let Some(query) = self.suspended_list_search_query.take() {
            textarea_set(&mut self.search.text, &query);
        }
    }

    pub(super) fn diff_search_completions(&self, base: &str) -> Vec<String> {
        if self.markdown_preview_open {
            return word_completions(&self.markdown_preview_row_texts(), base);
        }
        if self.pr_panel_view != PrPanelView::None {
            return word_completions(&self.conversation_row_texts.borrow(), base);
        }
        let files = self.diff_files();
        if files.is_empty() || self.diff_file_index >= files.len() {
            return Vec::new();
        }
        let file = &files[self.diff_file_index];
        let hunks = self.effective_hunks(&file.hunks);
        let texts: Vec<&str> = hunks
            .iter()
            .flat_map(|hunk| &hunk.lines)
            .filter_map(|dl| match dl {
                crate::types::DiffLine::Context(s)
                | crate::types::DiffLine::Added(s)
                | crate::types::DiffLine::Removed(s) => Some(s.as_str()),
                crate::types::DiffLine::Header(_) => None,
            })
            .collect();
        word_completions(&texts, base)
    }

    pub(super) fn diff_match_lines(&self) -> Vec<usize> {
        if self.diff_search.query().is_empty() {
            return Vec::new();
        }
        let query = self.diff_search.query().to_lowercase();
        if self.markdown_preview_open {
            return rows_containing(&self.markdown_preview_row_texts(), &query);
        }
        if self.pr_panel_view != PrPanelView::None {
            return rows_containing(&self.conversation_row_texts.borrow(), &query);
        }
        self.logical_matches_in_file(self.diff_file_index, &query)
    }

    fn logical_matches_in_file(&self, file_idx: usize, query_lower: &str) -> Vec<usize> {
        let files = self.diff_files();
        let Some(file) = files.get(file_idx) else {
            return Vec::new();
        };
        let hunks = self.effective_hunks(&file.hunks);
        logical_matches(&hunks, query_lower)
    }

    pub(super) fn perform_global_search(&mut self) {
        const MAX_RESULTS: usize = 1000;
        const MAX_PREVIEW_BYTES: usize = 200;

        let query = self.diff_search.query().to_lowercase();
        if query.is_empty() {
            return;
        }
        self.code_nav.global_search_results.clear();
        let files = self
            .commit_diff_files
            .as_deref()
            .unwrap_or(&self.diff_files);
        let ignore_ws = self.diff_ignore_whitespace;
        'outer: for (file_idx, file) in files.iter().enumerate() {
            let hunks: std::borrow::Cow<[DiffHunk]> = if ignore_ws {
                std::borrow::Cow::Owned(filter_whitespace_hunks(&file.hunks))
            } else {
                std::borrow::Cow::Borrowed(&file.hunks)
            };
            let mut line_offset = 0;
            for hunk in hunks.iter() {
                if !hunk.header.is_empty() {
                    line_offset += 1;
                }
                for dl in &hunk.lines {
                    let text = match dl {
                        DiffLine::Added(s)
                        | DiffLine::Removed(s)
                        | DiffLine::Context(s)
                        | DiffLine::Header(s) => s,
                    };
                    if text.to_lowercase().contains(&query) {
                        let basename = file.path.rsplit('/').next().unwrap_or(&file.path);
                        let trimmed = text.trim();
                        let preview_text = if trimmed.len() > MAX_PREVIEW_BYTES {
                            let mut end = MAX_PREVIEW_BYTES;
                            while !trimmed.is_char_boundary(end) {
                                end -= 1;
                            }
                            &trimmed[..end]
                        } else {
                            trimmed
                        };
                        let preview = format!("{}:{} {}", basename, line_offset, preview_text);
                        self.code_nav
                            .global_search_results
                            .push((file_idx, line_offset, preview));
                        if self.code_nav.global_search_results.len() >= MAX_RESULTS {
                            break 'outer;
                        }
                    }
                    line_offset += 1;
                }
            }
        }
        self.code_nav.global_search_open = !self.code_nav.global_search_results.is_empty();
        self.code_nav.global_search_index = 0;
    }

    pub(super) fn jump_to_diff_match(&mut self, forward: bool) {
        if self.markdown_preview_open || self.pr_panel_view != PrPanelView::None {
            self.jump_to_surface_match(forward);
            return;
        }
        let query = self.diff_search.query().to_lowercase();
        if query.is_empty() || self.diff_files().is_empty() {
            self.diff_search.match_idx = None;
            return;
        }
        let file_count = self.diff_files().len();
        let current = self.diff_file_index.min(file_count - 1);
        let current_logical = self.logical_matches_in_file(current, &query);
        let current_rows: Vec<usize> = current_logical
            .iter()
            .map(|&line| self.cursor_row_for_match(line))
            .collect();

        let target = match self.diff_search.match_idx {
            Some(cur) if forward && cur + 1 < current_rows.len() => {
                Some((current, cur + 1, current_logical[cur + 1]))
            }
            Some(cur) if !forward && cur > 0 && cur < current_rows.len() => {
                Some((current, cur - 1, current_logical[cur - 1]))
            }
            Some(_) => self.adjacent_file_match(current, &query, forward),
            None => {
                let cursor = self.diff_cursor;
                let in_file = if forward {
                    current_rows
                        .iter()
                        .position(|&line| line >= cursor)
                        .map(|idx| (current, idx, current_logical[idx]))
                } else {
                    current_rows
                        .iter()
                        .rposition(|&line| line <= cursor)
                        .map(|idx| (current, idx, current_logical[idx]))
                };
                in_file.or_else(|| self.adjacent_file_match(current, &query, forward))
            }
        };

        let Some((file_idx, match_idx, logical)) = target else {
            self.diff_search.match_idx = None;
            self.flash_message = Some(("No matches".to_string(), self.tick_count + 25));
            return;
        };
        if file_idx != self.diff_file_index {
            let path = self
                .diff_files()
                .get(file_idx)
                .map(|file| file.path.clone())
                .unwrap_or_default();
            self.apply_nav_selection(&FileListNavItem::File(file_idx));
            self.diff_focus = DiffFocus::DiffContent;
            self.request_bg_annotation(file_idx);
            self.flash_message = Some((path, self.tick_count + 25));
        }
        let line = self.cursor_row_for_match(logical);
        self.diff_search.match_idx = Some(match_idx);
        self.diff_cursor = line;
        let half = self.diff_viewport_height() / 2;
        self.diff_scroll = line.saturating_sub(half);
        self.clamp_diff_scroll();
    }

    /// The next file that contains `query`, wrapping through the diff.
    /// When every other file is empty, wraps to the far end of the current file.
    fn adjacent_file_match(
        &self,
        current: usize,
        query_lower: &str,
        forward: bool,
    ) -> Option<(usize, usize, usize)> {
        let file_count = self.diff_files().len();
        if file_count == 0 {
            return None;
        }
        for step in 1..file_count {
            let file_idx = if forward {
                (current + step) % file_count
            } else {
                (current + file_count - step) % file_count
            };
            let lines = self.logical_matches_in_file(file_idx, query_lower);
            if let Some(&logical) = if forward { lines.first() } else { lines.last() } {
                let match_idx = if forward { 0 } else { lines.len() - 1 };
                return Some((file_idx, match_idx, logical));
            }
        }
        let lines = self.logical_matches_in_file(current, query_lower);
        let logical = if forward {
            lines.first().copied()?
        } else {
            lines.last().copied()?
        };
        let match_idx = if forward { 0 } else { lines.len() - 1 };
        Some((current, match_idx, logical))
    }

    fn jump_to_surface_match(&mut self, forward: bool) {
        let matches: Vec<usize> = self
            .diff_match_lines()
            .into_iter()
            .map(|line| self.cursor_row_for_match(line))
            .collect();
        if matches.is_empty() {
            self.diff_search.match_idx = None;
            self.flash_message = Some(("No matches".to_string(), self.tick_count + 25));
            return;
        }
        let next_idx = match self.diff_search.match_idx {
            Some(cur) => {
                if forward {
                    (cur + 1) % matches.len()
                } else {
                    cur.checked_sub(1).unwrap_or(matches.len() - 1)
                }
            }
            None => {
                let cursor = self.diff_cursor;
                if forward {
                    matches.iter().position(|&l| l >= cursor).unwrap_or(0)
                } else {
                    matches
                        .iter()
                        .rposition(|&l| l <= cursor)
                        .unwrap_or(matches.len() - 1)
                }
            }
        };
        self.diff_search.match_idx = Some(next_idx);
        let line = matches[next_idx];
        self.diff_cursor = line;
        let half = self.diff_viewport_height() / 2;
        self.diff_scroll = line.saturating_sub(half);
        self.clamp_diff_scroll();
    }

    fn cursor_row_for_match(&self, line: usize) -> usize {
        if self.markdown_preview_open || self.pr_panel_view != PrPanelView::None {
            return line;
        }
        self.diff_cursor_for_diff_idx(line)
            .or_else(|| self.nearest_rendered_cursor(line))
            .unwrap_or(line)
    }
}

fn logical_matches(hunks: &[DiffHunk], query_lower: &str) -> Vec<usize> {
    let mut matches = Vec::new();
    let mut line_idx = 0;
    for hunk in hunks {
        if !hunk.header.is_empty() {
            line_idx += 1;
        }
        for dl in &hunk.lines {
            let text = match dl {
                DiffLine::Context(s)
                | DiffLine::Added(s)
                | DiffLine::Removed(s)
                | DiffLine::Header(s) => s,
            };
            if text.to_lowercase().contains(query_lower) {
                matches.push(line_idx);
            }
            line_idx += 1;
        }
    }
    matches
}

fn rows_containing(rows: &[String], query_lower: &str) -> Vec<usize> {
    rows.iter()
        .enumerate()
        .filter(|(_, text)| text.to_lowercase().contains(query_lower))
        .map(|(row, _)| row)
        .collect()
}

fn word_completions(texts: &[impl AsRef<str>], base: &str) -> Vec<String> {
    let base_lower = base.to_lowercase();
    let mut seen = std::collections::HashSet::new();
    let mut results = Vec::new();
    for text in texts {
        for word in text
            .as_ref()
            .split(|c: char| !c.is_alphanumeric() && c != '_')
        {
            if word.len() >= 3
                && word.to_lowercase().starts_with(&base_lower)
                && word != base
                && seen.insert(word.to_lowercase())
            {
                results.push(word.to_string());
            }
        }
    }
    results.sort_by_cached_key(|a| a.to_lowercase());
    results
}
