use super::*;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

const REACTION_NAMES: &[&str] = &[
    "+1", "-1", "laugh", "hooray", "confused", "heart", "rocket", "eyes",
];

impl App {
    pub(super) fn discussion_page_scroll_value(
        &self,
        key: KeyEvent,
        current: usize,
    ) -> Option<usize> {
        if !key.modifiers.contains(KeyModifiers::CONTROL) {
            return None;
        }
        let (columns, rows) = crossterm::terminal::size().unwrap_or((80, 24));
        let page = crate::ui::review_view::discussion_detail_viewport_height(
            ratatui::layout::Rect::new(0, 0, columns, rows),
        )
        .max(1);
        match key.code {
            KeyCode::Char('d') => Some(current.saturating_add((page / 2).max(1))),
            KeyCode::Char('u') => Some(current.saturating_sub((page / 2).max(1))),
            KeyCode::Char('f') => Some(current.saturating_add(page)),
            KeyCode::Char('b') => Some(current.saturating_sub(page)),
            _ => None,
        }
    }

    pub(super) fn discussion_jump_value(
        &mut self,
        key: KeyCode,
        current: usize,
        last: usize,
    ) -> Option<usize> {
        match key {
            KeyCode::Char('g') if self.pending_prefix == Some(PendingPrefix::Jump) => {
                self.clear_pending_prefix();
                self.flash_message = None;
                Some(0)
            }
            KeyCode::Char('g') => {
                self.start_prefix(PendingPrefix::Jump);
                Some(current)
            }
            KeyCode::Char('G') => {
                self.clear_pending_prefix();
                self.flash_message = None;
                Some(last)
            }
            _ => {
                if self.pending_prefix == Some(PendingPrefix::Jump) {
                    self.clear_pending_prefix();
                }
                None
            }
        }
    }

    pub(super) fn handle_discussion_pane_focus_key(&mut self, key: KeyCode) -> bool {
        let focus = match key {
            KeyCode::Tab | KeyCode::BackTab => match self.comment_list.pane_focus {
                DiscussionPaneFocus::List => DiscussionPaneFocus::Detail,
                DiscussionPaneFocus::Detail => DiscussionPaneFocus::List,
            },
            KeyCode::Char('h') => DiscussionPaneFocus::List,
            KeyCode::Char('l') => DiscussionPaneFocus::Detail,
            _ => return false,
        };
        self.clear_pending_prefix();
        self.flash_message = None;
        self.comment_list.pane_focus = focus;
        true
    }

    pub(super) fn open_task_log(&mut self) {
        self.task_log.open = true;
        self.task_log.follow = true;
        self.task_log.scroll = 0;
        self.task_log.arm_top = false;
        self.clear_pending_prefix();
    }

    pub(super) fn handle_task_log_key(&mut self, key: KeyEvent) -> bool {
        if key.modifiers.contains(KeyModifiers::CONTROL) {
            let page = self.task_log.viewport.get().max(1);
            let delta = match key.code {
                KeyCode::Char('d') => (page / 2).max(1) as i32,
                KeyCode::Char('u') => -((page / 2).max(1) as i32),
                KeyCode::Char('f') => page as i32,
                KeyCode::Char('b') => -(page as i32),
                _ => 0,
            };
            if delta != 0 {
                self.scroll_task_log(delta);
                return true;
            }
        }

        match key.code {
            KeyCode::Esc | KeyCode::Char('q') | KeyCode::Char('L') => {
                self.task_log.open = false;
                self.task_log.arm_top = false;
            }
            KeyCode::Char('j') | KeyCode::Down => self.scroll_task_log(1),
            KeyCode::Char('k') | KeyCode::Up => self.scroll_task_log(-1),
            KeyCode::Char('g') if self.task_log.arm_top => {
                self.task_log.arm_top = false;
                self.task_log.follow = false;
                self.task_log.scroll = 0;
            }
            KeyCode::Char('g') => {
                self.task_log.arm_top = true;
            }
            KeyCode::Char('G') | KeyCode::Char('f') | KeyCode::End => {
                self.task_log.arm_top = false;
                self.task_log.follow = true;
            }
            KeyCode::Home => {
                self.task_log.arm_top = false;
                self.task_log.follow = false;
                self.task_log.scroll = 0;
            }
            _ => {
                self.task_log.arm_top = false;
            }
        }
        true
    }

    pub(super) fn scroll_task_log(&mut self, delta: i32) {
        self.task_log.arm_top = false;
        if self.task_log.follow {
            self.task_log.scroll = self.task_log.max_scroll.get();
            self.task_log.follow = false;
        }
        let max = self.task_log.max_scroll.get();
        if delta < 0 {
            self.task_log.scroll = self
                .task_log
                .scroll
                .saturating_sub(delta.unsigned_abs() as usize);
        } else {
            self.task_log.scroll = self.task_log.scroll.saturating_add(delta as usize).min(max);
        }
    }

    pub(super) fn scroll_help(&mut self, delta: i32) {
        self.help.follow_selection.set(false);
        let current = self.help.scroll.get();
        let next = if delta < 0 {
            current.saturating_sub(delta.unsigned_abs() as usize)
        } else {
            let next = current.saturating_add(delta as usize);
            if self.help.viewport.get() > 0 {
                next.min(self.help.max_scroll.get())
            } else {
                next
            }
        };
        self.help.scroll.set(next);
    }

    fn move_help_selection(&mut self, delta: i32) {
        let count = self.visible_help_command_entries().len();
        if count == 0 {
            self.scroll_help(delta);
            return;
        }
        let current = self.help.selected.min(count.saturating_sub(1));
        self.help.selected = if delta < 0 {
            current.saturating_sub(delta.unsigned_abs() as usize)
        } else {
            current
                .saturating_add(delta as usize)
                .min(count.saturating_sub(1))
        };
        self.help.follow_selection.set(true);
    }

    fn execute_selected_help_command(&mut self) -> bool {
        let commands = self.visible_help_command_entries();
        let Some(entry) = commands
            .get(self.help.selected.min(commands.len().saturating_sub(1)))
            .copied()
        else {
            return false;
        };
        let Some(keys) = entry.command else {
            return false;
        };
        self.reset_help_state();
        self.help.open = false;
        self.clear_pending_prefix();
        for key in keys {
            self.handle_key(key.into_key_event());
        }
        true
    }

    fn help_page_size(&self) -> usize {
        let viewport = self.help.viewport.get();
        if viewport > 0 { viewport } else { 10 }
    }

    fn help_tab_count(&self) -> usize {
        1 + self.available_help_categories().len()
    }

    fn reset_help_state(&mut self) {
        self.help.reset();
    }

    pub(super) fn handle_help_key(&mut self, key: KeyEvent) -> bool {
        if self.help.open {
            if self.help.search_editing {
                if key.modifiers.contains(KeyModifiers::CONTROL) {
                    match key.code {
                        KeyCode::Char('w') => {
                            let trimmed = self.help.query.trim_end();
                            let cut = trimmed
                                .rfind(char::is_whitespace)
                                .map(|idx| idx + 1)
                                .unwrap_or(0);
                            self.help.query.truncate(cut);
                            self.help.scroll.set(0);
                            self.help.selected = 0;
                            self.help.follow_selection.set(true);
                        }
                        KeyCode::Char('n') => {
                            self.move_help_selection(1);
                        }
                        KeyCode::Char('p') => {
                            self.move_help_selection(-1);
                        }
                        KeyCode::Char('d') => {
                            let half = (self.help_page_size() / 2).max(1) as i32;
                            self.scroll_help(half);
                        }
                        KeyCode::Char('u') => {
                            let half = (self.help_page_size() / 2).max(1) as i32;
                            self.scroll_help(-half);
                        }
                        _ => {}
                    }
                    return true;
                }
                match key.code {
                    KeyCode::Esc => {
                        self.help.search_editing = false;
                    }
                    KeyCode::Enter => {
                        if !self.execute_selected_help_command() {
                            self.help.search_editing = false;
                        }
                    }
                    KeyCode::Backspace => {
                        self.help.query.pop();
                        self.help.scroll.set(0);
                        self.help.selected = 0;
                        self.help.follow_selection.set(true);
                    }
                    KeyCode::Down => {
                        self.move_help_selection(1);
                    }
                    KeyCode::Up => {
                        self.move_help_selection(-1);
                    }
                    KeyCode::PageDown => {
                        let page = self.help_page_size() as i32;
                        self.scroll_help(page);
                    }
                    KeyCode::PageUp => {
                        let page = self.help_page_size() as i32;
                        self.scroll_help(-page);
                    }
                    KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::ALT) => {
                        self.help.query.push(c);
                        self.help.scroll.set(0);
                        self.help.selected = 0;
                        self.help.follow_selection.set(true);
                    }
                    _ => {}
                }
            } else {
                if key.modifiers.contains(KeyModifiers::CONTROL) {
                    let page = self.help_page_size();
                    let delta = match key.code {
                        KeyCode::Char('d') => (page / 2).max(1) as i32,
                        KeyCode::Char('u') => -((page / 2).max(1) as i32),
                        KeyCode::Char('f') => page as i32,
                        KeyCode::Char('b') => -(page as i32),
                        _ => 0,
                    };
                    if delta != 0 {
                        self.scroll_help(delta);
                    }
                    return true;
                }
                match key.code {
                    KeyCode::Esc => {
                        if self.help.query.is_empty() {
                            self.reset_help_state();
                            self.help.open = false;
                        } else {
                            self.help.query.clear();
                            self.help.scroll.set(0);
                            self.help.selected = 0;
                            self.help.follow_selection.set(true);
                        }
                    }
                    KeyCode::Enter => {
                        self.execute_selected_help_command();
                    }
                    KeyCode::Char('?') | KeyCode::Char('q') => {
                        self.reset_help_state();
                        self.help.open = false;
                    }
                    KeyCode::Char('E') => {
                        self.reset_help_state();
                        self.help.open = false;
                        self.open_error_log();
                    }
                    KeyCode::Char('/') => {
                        self.help.search_editing = true;
                    }
                    KeyCode::Tab | KeyCode::Right if self.help.query.is_empty() => {
                        let count = self.help_tab_count();
                        self.help.tab = (self.help.tab + 1) % count;
                        self.help.scroll.set(0);
                        self.help.selected = 0;
                        self.help.follow_selection.set(true);
                    }
                    KeyCode::BackTab | KeyCode::Left if self.help.query.is_empty() => {
                        let count = self.help_tab_count();
                        self.help.tab = (self.help.tab + count - 1) % count;
                        self.help.scroll.set(0);
                        self.help.selected = 0;
                        self.help.follow_selection.set(true);
                    }
                    KeyCode::Down | KeyCode::Char('j') => {
                        self.move_help_selection(1);
                    }
                    KeyCode::Up | KeyCode::Char('k') => {
                        self.move_help_selection(-1);
                    }
                    KeyCode::PageDown => {
                        let page = self.help_page_size() as i32;
                        self.scroll_help(page);
                    }
                    KeyCode::PageUp => {
                        let page = self.help_page_size() as i32;
                        self.scroll_help(-page);
                    }
                    KeyCode::Home => {
                        self.help.follow_selection.set(false);
                        self.help.scroll.set(0);
                    }
                    KeyCode::End => {
                        self.help.follow_selection.set(false);
                        self.help.scroll.set(if self.help.viewport.get() > 0 {
                            self.help.max_scroll.get()
                        } else {
                            usize::MAX
                        });
                    }
                    KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::ALT) => {
                        self.help.search_editing = true;
                        self.help.query.push(c);
                        self.help.scroll.set(0);
                        self.help.selected = 0;
                        self.help.follow_selection.set(true);
                    }
                    _ => {}
                }
            }
            return true;
        }

        if key.code == KeyCode::Char('?') && !self.is_text_input_active() {
            self.reset_help_state();
            self.help.open = true;
            return true;
        }

        false
    }

    pub(super) fn diff_idx_for_line(
        &self,
        file_index: usize,
        line: Option<u64>,
        original_line: Option<u64>,
        side: &str,
    ) -> Option<usize> {
        let (new_line, old_line) = if let Some(line) = line {
            if side == "LEFT" {
                (None, Some(line))
            } else {
                (Some(line), None)
            }
        } else if side == "LEFT" {
            (None, original_line)
        } else {
            (None, None)
        };
        if new_line.is_none() && old_line.is_none() {
            return None;
        }
        let file = self.diff_files().get(file_index)?;
        let hunks = self.effective_hunks(&file.hunks);
        for item in walk_diff(&hunks) {
            let DiffWalkKind::Line(line) = item.kind else {
                continue;
            };
            let hit = match line {
                DiffLine::Context(_) => {
                    old_line.is_some_and(|n| n == item.old_line)
                        || new_line.is_some_and(|n| n == item.new_line)
                }
                DiffLine::Removed(_) => old_line.is_some_and(|n| n == item.old_line),
                DiffLine::Added(_) => new_line.is_some_and(|n| n == item.new_line),
                DiffLine::Header(_) => false,
            };
            if hit {
                return Some(item.diff_idx);
            }
        }
        None
    }

    fn comment_thread_diff_idx(&self, file_index: usize, thread: &CommentThread) -> Option<usize> {
        self.diff_idx_for_line(file_index, thread.line, thread.original_line, &thread.side)
    }

    pub(super) fn selected_comment_copy_text(&self) -> Option<String> {
        let items = self.comment_list_items();
        let item = items.get(self.comment_list.index)?;
        let text = match item {
            CommentListItem::Thread(thread) => thread
                .comments
                .iter()
                .map(|c| c.body.trim())
                .filter(|b| !b.is_empty())
                .collect::<Vec<_>>()
                .join("\n\n"),
            CommentListItem::PrComment(comment) => comment.body.trim().to_string(),
        };
        (!text.is_empty()).then_some(text)
    }

    pub(super) fn handle_comment_list_key(&mut self, key: KeyEvent) -> bool {
        if !self.comment_list.open {
            return false;
        }

        if self.handle_markdown_details_popup_key(key) {
            return true;
        }

        if self.pending_prefix == Some(PendingPrefix::Yank) {
            self.clear_pending_prefix();
            self.flash_message = None;
            match key.code {
                KeyCode::Char('y') => {
                    if let Some(body) = self.selected_comment_copy_text() {
                        copy_to_clipboard(&body);
                        self.flash_message =
                            Some(("Copied comment".to_string(), self.tick_count + 25));
                    }
                    return true;
                }
                KeyCode::Char('g') => {
                    let permalink = self
                        .comment_list_items()
                        .get(self.comment_list.index)
                        .and_then(|item| match item {
                            CommentListItem::Thread(thread) => {
                                thread.comments.first().map(|c| c.html_url.clone())
                            }
                            CommentListItem::PrComment(comment) => Some(comment.html_url.clone()),
                        })
                        .filter(|url| !url.is_empty());
                    if let Some(url) = permalink {
                        copy_to_clipboard(&url);
                        self.flash_message =
                            Some(("Copied comment permalink".to_string(), self.tick_count + 25));
                    }
                    return true;
                }
                _ => {}
            }
        }

        let item_count = self.comment_list_items().len();
        self.comment_list.index = self.comment_list.index.min(item_count.saturating_sub(1));
        if self.comment_list.pane_focus == DiscussionPaneFocus::List
            && let Some(index) = self.popup_list_target(key, self.comment_list.index, item_count)
        {
            if index != self.comment_list.index {
                self.comment_list.index = index;
                self.comment_list.scroll = 0;
            }
            return true;
        }
        let max_scroll = self
            .cached_comment_detail_max_scroll()
            .unwrap_or(usize::MAX);
        let current_scroll = self.comment_list.scroll.min(max_scroll);
        if let Some(scroll) = self.discussion_page_scroll_value(key, current_scroll) {
            self.comment_list.scroll = scroll.min(max_scroll);
            return true;
        }

        if self.handle_discussion_pane_focus_key(key.code) {
            return true;
        }
        if self.comment_list.pane_focus == DiscussionPaneFocus::Detail {
            if let Some(scroll) = self.discussion_jump_value(key.code, current_scroll, max_scroll) {
                self.comment_list.scroll = scroll;
                return true;
            }
            match key.code {
                KeyCode::Down | KeyCode::Char('j') => {
                    self.comment_list.scroll = current_scroll.saturating_add(1).min(max_scroll);
                    return true;
                }
                KeyCode::Up | KeyCode::Char('k') => {
                    self.comment_list.scroll = current_scroll.saturating_sub(1);
                    return true;
                }
                _ => {}
            }
        }

        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => {
                self.comment_list.open = false;
            }
            KeyCode::Char('J') => {
                self.comment_list.scroll = current_scroll.saturating_add(1).min(max_scroll);
            }
            KeyCode::Char('K') => {
                self.comment_list.scroll = current_scroll.saturating_sub(1);
            }
            KeyCode::Left if self.comment_list.pane_focus == DiscussionPaneFocus::List => {
                self.comment_list.list_h_scroll = self.comment_list.list_h_scroll.saturating_sub(8);
            }
            KeyCode::Right if self.comment_list.pane_focus == DiscussionPaneFocus::List => {
                self.comment_list.list_h_scroll = self.comment_list.list_h_scroll.saturating_add(8);
            }
            KeyCode::Char('f') => {
                self.comment_list.filter = self.comment_list.filter.next();
                self.comment_list.index = 0;
                self.comment_list.scroll = 0;
                self.comment_list.detail_max_scroll_index.set(usize::MAX);
                self.flash_message = Some((
                    format!("Comments filter: {}", self.comment_list.filter.label()),
                    self.tick_count + 20,
                ));
            }
            KeyCode::Char('s') => {
                crate::telemetry::record_action("change_comment_sort");
                self.comment_list.sort_key = self.comment_list.sort_key.next();
                self.comment_list.index = 0;
                self.comment_list.scroll = 0;
                self.comment_list.detail_max_scroll_index.set(usize::MAX);
                self.flash_message = Some((
                    format!(
                        "Comments sort: {}{}",
                        self.comment_list.sort_key.label(),
                        self.comment_list.sort_dir.icon()
                    ),
                    self.tick_count + 20,
                ));
            }
            KeyCode::Char('S') => {
                crate::telemetry::record_action("change_comment_sort_direction");
                self.comment_list.sort_dir = self.comment_list.sort_dir.toggle();
                self.comment_list.index = 0;
                self.comment_list.scroll = 0;
                self.comment_list.detail_max_scroll_index.set(usize::MAX);
                self.flash_message = Some((
                    format!(
                        "Comments sort: {}{}",
                        self.comment_list.sort_key.label(),
                        self.comment_list.sort_dir.icon()
                    ),
                    self.tick_count + 20,
                ));
            }
            KeyCode::Enter => {
                enum EnterTarget {
                    Thread(crate::types::CommentThread),
                    PrComment,
                }
                let target = self
                    .comment_list_items()
                    .get(self.comment_list.index)
                    .map(|item| match item {
                        CommentListItem::Thread(thread) => EnterTarget::Thread((*thread).clone()),
                        CommentListItem::PrComment(_) => EnterTarget::PrComment,
                    });
                match target {
                    Some(EnterTarget::Thread(thread)) => {
                        let path = thread.path.clone();
                        if let Some(file_index) =
                            self.diff_files().iter().position(|f| f.path == path)
                        {
                            self.pr_panel_view = PrPanelView::None;
                            self.diff_focus = DiffFocus::DiffContent;
                            if let Some(diff_idx) =
                                self.comment_thread_diff_idx(file_index, &thread)
                            {
                                self.jump_to_diff_target(MovedJumpTarget {
                                    file_index,
                                    diff_idx,
                                });
                            } else {
                                self.push_jump_mark();
                                self.reveal_file_in_file_list(file_index);
                                self.diff_file_index = file_index;
                                self.focused_dir = None;
                                self.reset_diff_scroll();
                            }
                        }
                        self.comment_list.open = false;
                    }
                    Some(EnterTarget::PrComment) => {
                        self.comment_list.pane_focus = DiscussionPaneFocus::Detail;
                    }
                    None => {}
                }
            }
            KeyCode::Char('y') => {
                self.start_prefix(PendingPrefix::Yank);
            }
            KeyCode::Char('c') => {
                self.comment_target = CommentTarget::PrLevel;
                self.comment_editing = true;
                self.start_comment_editing();
                self.comment_list.open = false;
            }
            KeyCode::Char('r') => {
                enum ReplyAction {
                    Thread(u64),
                    PrQuote(String),
                    PrBlank,
                }
                let action = self
                    .comment_list_items()
                    .get(self.comment_list.index)
                    .and_then(|item| match item {
                        CommentListItem::Thread(thread) => {
                            thread.comments.first().map(|c| ReplyAction::Thread(c.id))
                        }
                        CommentListItem::PrComment(comment) => {
                            if comment.body.trim().is_empty() {
                                Some(ReplyAction::PrBlank)
                            } else {
                                let quoted_body: String = comment
                                    .body
                                    .lines()
                                    .map(|l| format!("> {l}"))
                                    .collect::<Vec<_>>()
                                    .join("\n");
                                let author = comment.author.trim_start_matches('@');
                                Some(ReplyAction::PrQuote(format!(
                                    "> @{author}:\n{quoted_body}\n\n"
                                )))
                            }
                        }
                    });
                match action {
                    Some(ReplyAction::Thread(comment_id)) => {
                        self.comment_target = CommentTarget::Reply { comment_id };
                        self.comment_editing = true;
                        self.start_comment_editing();
                        self.comment_list.open = false;
                    }
                    Some(ReplyAction::PrQuote(text)) => {
                        self.comment_target = CommentTarget::PrLevel;
                        self.comment_editing = true;
                        textarea_set(&mut self.comment, &text);
                        self.comment_list.open = false;
                    }
                    Some(ReplyAction::PrBlank) => {
                        self.comment_target = CommentTarget::PrLevel;
                        self.comment_editing = true;
                        self.start_comment_editing();
                        self.comment_list.open = false;
                    }
                    None => {}
                }
            }
            KeyCode::Char('+') => {
                let target = self
                    .comment_list_items()
                    .get(self.comment_list.index)
                    .and_then(|item| match item {
                        CommentListItem::Thread(thread) => thread
                            .comments
                            .first()
                            .map(|c| crate::types::ReactionTarget::ReviewComment(c.id)),
                        CommentListItem::PrComment(comment) => {
                            comment.id.map(crate::types::ReactionTarget::IssueComment)
                        }
                    });
                if let Some(target) = target {
                    self.reaction_selector_target = Some(target);
                    self.reaction_selector_index = 0;
                    self.reaction_selector_open = true;
                }
            }
            KeyCode::Char('o') => {
                let bodies: Vec<String> = self
                    .comment_list_items()
                    .get(self.comment_list.index)
                    .map(|item| match item {
                        CommentListItem::Thread(thread) => {
                            thread.comments.iter().map(|c| c.body.clone()).collect()
                        }
                        CommentListItem::PrComment(comment) => vec![comment.body.clone()],
                    })
                    .unwrap_or_default();
                if !bodies.is_empty() {
                    let mut urls: Vec<(String, String)> = Vec::new();
                    let mut commit_body = String::new();
                    let mut seen = std::collections::HashSet::new();
                    let (owner, repo) = self
                        .current_pr_key()
                        .map(|(owner, repo, _)| (owner, repo))
                        .unwrap_or_else(|| {
                            (self.local_repo.owner.clone(), self.local_repo.repo.clone())
                        });
                    let repo_base_url = format!("https://github.com/{owner}/{repo}");
                    for body in &bodies {
                        commit_body.push_str(body);
                        commit_body.push('\n');
                        for entry in
                            crate::ui::review_view::extract_urls(body, Some(&repo_base_url))
                        {
                            if seen.insert(entry.1.clone()) {
                                urls.push(entry);
                            }
                        }
                    }
                    let mut items = self.build_url_selector_items(&urls);
                    items.extend(self.build_commit_selector_items(&commit_body));
                    match items.len() {
                        0 => {}
                        1 => {
                            self.open_url_selector_item(&items[0]);
                        }
                        _ => {
                            self.open_target_selector(items);
                        }
                    }
                }
            }
            KeyCode::Char('e') => {
                let comment_id = self
                    .comment_list_items()
                    .get(self.comment_list.index)
                    .and_then(|item| match item {
                        CommentListItem::Thread(thread) => thread.comments.first().map(|c| c.id),
                        CommentListItem::PrComment(_) => None,
                    });
                if let Some(id) = comment_id {
                    self.resolve_thread_by_comment_id(id);
                }
            }
            // `M` is canonical (matches Diff). Keep `m` as alias — no moved jump here.
            KeyCode::Char('m') | KeyCode::Char('M') => {
                enum MinimizeTarget {
                    Thread(u64),
                    PrNode(String),
                }
                let target = self
                    .comment_list_items()
                    .get(self.comment_list.index)
                    .and_then(|item| match item {
                        CommentListItem::Thread(thread) => thread
                            .comments
                            .first()
                            .map(|c| MinimizeTarget::Thread(c.id)),
                        CommentListItem::PrComment(comment) => {
                            Some(MinimizeTarget::PrNode(comment.node_id.clone()))
                        }
                    });
                match target {
                    Some(MinimizeTarget::Thread(id)) => self.minimize_first_comment_in_thread(id),
                    Some(MinimizeTarget::PrNode(node_id)) => self.minimize_comment_node(node_id),
                    None => {}
                }
            }
            KeyCode::Char('z') => {
                self.hide_resolved_comments = !self.hide_resolved_comments;
                self.versions.bump_comments();
                self.comment_list.index = 0;
                self.comment_list.scroll = 0;
                self.comment_list.detail_max_scroll_index.set(usize::MAX);
                let msg = if self.hide_resolved_comments {
                    "Resolved/minimized comments hidden"
                } else {
                    "Resolved/minimized comments shown"
                };
                self.flash_message = Some((msg.to_string(), self.tick_count + 25));
            }
            _ => {}
        }

        true
    }

    pub(super) fn handle_reaction_selector_key(&mut self, key: KeyEvent) -> bool {
        if !self.reaction_selector_open {
            return false;
        }

        if let Some(index) =
            self.popup_list_target(key, self.reaction_selector_index, REACTION_NAMES.len())
        {
            self.reaction_selector_index = index;
            return true;
        }
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => {
                self.reaction_selector_open = false;
            }
            KeyCode::Enter => {
                if let Some(operation) = self.background_operation() {
                    self.flash_message = Some((
                        format!("{} is still running", operation.label()),
                        self.tick_count + 25,
                    ));
                    self.reaction_selector_open = false;
                    return true;
                }
                if let Some(target) = self.reaction_selector_target.take() {
                    let content = REACTION_NAMES[self.reaction_selector_index].to_string();
                    let owner = self.local_repo.owner.clone();
                    let repo = self.local_repo.repo.clone();
                    self.apply_local_reaction(&target, &content);
                    self.pending_action = Some(PendingAction::AddReaction {
                        owner,
                        repo,
                        target,
                        content,
                    });
                }
                self.reaction_selector_open = false;
            }
            _ => {}
        }

        true
    }

    pub(super) fn handle_url_selector_key(&mut self, key: KeyEvent) -> bool {
        if !self.code_nav.url_selector_open {
            return false;
        }

        let visible_count = self.url_selector_visible_indices().len();
        if self.code_nav.url_selector_searching {
            match key.code {
                KeyCode::Esc => self.code_nav.url_selector_open = false,
                KeyCode::Tab => self.code_nav.url_selector_searching = false,
                KeyCode::Up | KeyCode::Down => {
                    if let Some(index) =
                        self.popup_list_target(key, self.code_nav.url_selector_index, visible_count)
                    {
                        self.code_nav.url_selector_index = index;
                    }
                }
                KeyCode::Enter => self.open_selected_url_selector_item(),
                KeyCode::Backspace => {
                    if self.code_nav.url_selector_search.pop().is_some() {
                        self.reset_url_selector_selection();
                    }
                }
                KeyCode::Char(character) => {
                    self.code_nav.url_selector_search.push(character);
                    self.reset_url_selector_selection();
                }
                _ => {}
            }
            return true;
        }

        if let Some(index) =
            self.popup_list_target(key, self.code_nav.url_selector_index, visible_count)
        {
            self.code_nav.url_selector_index = index;
            return true;
        }
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => self.code_nav.url_selector_open = false,
            KeyCode::Char('/') => self.code_nav.url_selector_searching = true,
            KeyCode::Enter => self.open_selected_url_selector_item(),
            _ => {}
        }

        true
    }

    fn reset_url_selector_selection(&mut self) {
        self.code_nav.url_selector_index = 0;
        self.set_popup_list_scroll(0);
    }

    fn open_selected_url_selector_item(&mut self) {
        let selected = self
            .url_selector_visible_indices()
            .get(self.code_nav.url_selector_index)
            .copied();
        if let Some(item) = selected
            .and_then(|index| self.code_nav.url_selector_urls.get(index))
            .cloned()
        {
            self.open_url_selector_item(&item);
            self.code_nav.url_selector_open = false;
        }
    }

    pub(super) fn handle_global_search_key(&mut self, key: KeyEvent) -> bool {
        if !self.code_nav.global_search_open {
            return false;
        }

        if let Some(index) = self.popup_list_target(
            key,
            self.code_nav.global_search_index,
            self.code_nav.global_search_results.len(),
        ) {
            self.code_nav.global_search_index = index;
            return true;
        }
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => {
                self.code_nav.global_search_open = false;
            }
            KeyCode::Enter => {
                if let Some(&(file_idx, line_offset, _)) = self
                    .code_nav
                    .global_search_results
                    .get(self.code_nav.global_search_index)
                {
                    self.push_jump_mark();
                    self.reveal_file_in_file_list(file_idx);
                    self.diff_file_index = file_idx;
                    self.focused_dir = None;
                    self.diff_cursor = line_offset;
                    self.diff_focus = DiffFocus::DiffContent;
                    self.pr_panel_view = PrPanelView::None;
                    self.clamp_diff_scroll();
                    self.code_nav.global_search_open = false;
                }
            }
            _ => {}
        }

        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reaction_is_not_applied_locally_while_another_mutation_runs() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        app.pr_comments = std::sync::Arc::new(vec![crate::types::PrComment {
            is_minimized: false,
            id: Some(7),
            node_id: String::new(),
            html_url: String::new(),
            author: "reviewer".to_string(),
            body: "comment".to_string(),
            created_at: String::new(),
            updated_at: String::new(),
            comment_type: crate::types::PrCommentType::IssueComment,
            review_id: None,
            commit_id: None,
            reactions: std::collections::HashMap::new(),
        }]);
        app.reaction_selector_open = true;
        app.reaction_selector_target = Some(crate::types::ReactionTarget::IssueComment(7));
        app.active_operation = Some(ActiveOperation::AddingReaction);

        app.handle_reaction_selector_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));

        assert!(app.pr_comments[0].reactions.is_empty());
        assert!(app.pending_action.is_none());
    }

    #[test]
    fn help_category_tabs_cycle_with_tab_and_arrows_and_reset_scroll() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        app.help.open = true;
        app.help.scroll.set(5);
        let tab_count = 1 + app.available_help_categories().len();
        assert!(tab_count > 3);

        app.handle_help_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE));
        assert_eq!(app.help_tab(), 1);
        assert_eq!(app.help_scroll(), 0);
        assert_eq!(app.help_selected(), 0);

        app.handle_help_key(KeyEvent::new(KeyCode::Right, KeyModifiers::NONE));
        assert_eq!(app.help_tab(), 2);

        app.handle_help_key(KeyEvent::new(KeyCode::BackTab, KeyModifiers::SHIFT));
        assert_eq!(app.help_tab(), 1);

        app.handle_help_key(KeyEvent::new(KeyCode::Left, KeyModifiers::NONE));
        assert_eq!(app.help_tab(), 0);

        // Wrapping backward from All selects the last tab (Symbols on List).
        app.handle_help_key(KeyEvent::new(KeyCode::Left, KeyModifiers::NONE));
        assert_eq!(app.help_tab(), tab_count - 1);
    }

    #[test]
    fn help_paging_and_search_editing_controls_work() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        app.help.open = true;
        app.set_help_viewport(10);
        app.set_help_max_scroll(30);

        app.handle_help_key(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::CONTROL));
        assert_eq!(app.help_scroll(), 5);

        app.handle_help_key(KeyEvent::new(KeyCode::PageDown, KeyModifiers::NONE));
        assert_eq!(app.help_scroll(), 15);

        app.handle_help_key(KeyEvent::new(KeyCode::End, KeyModifiers::NONE));
        assert_eq!(app.help_scroll(), 30);

        app.handle_help_key(KeyEvent::new(KeyCode::Home, KeyModifiers::NONE));
        assert_eq!(app.help_scroll(), 0);

        // Enter search editing and verify word deletion + arrow selection + Q safety.
        app.handle_help_key(KeyEvent::new(KeyCode::Char('/'), KeyModifiers::NONE));
        assert!(app.help_search_editing());
        for c in "copy url".chars() {
            app.handle_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
        }
        assert_eq!(app.help_query(), "copy url");

        // Pressing uppercase Q while editing help search must type 'Q', not quit the app.
        app.handle_key(KeyEvent::new(KeyCode::Char('Q'), KeyModifiers::SHIFT));
        assert!(app.running);
        assert_eq!(app.help_query(), "copy urlQ");

        app.handle_help_key(KeyEvent::new(KeyCode::Char('w'), KeyModifiers::CONTROL));
        assert_eq!(app.help_query(), "copy ");

        app.handle_help_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        assert_eq!(app.help_selected(), 1);
    }

    #[test]
    fn help_command_palette_executes_matching_action_on_enter() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        app.set_review_screen_for_test(crate::types::DiffFocus::DiffContent);
        assert_eq!(app.diff_view_mode, crate::types::DiffViewMode::Unified);

        app.handle_key(KeyEvent::new(KeyCode::Char('?'), KeyModifiers::NONE));
        assert!(app.help_open());
        for c in "split".chars() {
            app.handle_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
        }
        assert!(app.help_search_editing());

        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));

        assert!(!app.help_open());
        assert_eq!(app.diff_view_mode, crate::types::DiffViewMode::SideBySide);
    }

    #[test]
    fn help_command_palette_executes_multi_key_chord_after_selection() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        assert!(!app.draft_filter_popup);

        app.handle_key(KeyEvent::new(KeyCode::Char('?'), KeyModifiers::NONE));
        for c in "filter drafts".chars() {
            app.handle_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
        }
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));

        assert!(!app.help_open());
        assert!(app.draft_filter_popup);
    }

    #[test]
    fn help_command_palette_esc_exits_search_and_enter_runs_selected_entry() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        app.handle_key(KeyEvent::new(KeyCode::Char('?'), KeyModifiers::NONE));
        for c in "task log".chars() {
            app.handle_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
        }
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert!(app.help_open());
        assert!(!app.help_search_editing());

        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));

        assert!(!app.help_open());
        assert!(app.task_log_open());
    }

    #[test]
    fn comment_list_yy_copies_selected_comment_body_for_threads_and_pr_comments() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        app.set_review_screen_for_test(crate::types::DiffFocus::DiffContent);
        app.diff_comments = std::sync::Arc::new(std::collections::HashMap::from([(
            "src/lib.rs".into(),
            vec![crate::types::CommentThread {
                node_id: "t1".into(),
                path: "src/lib.rs".into(),
                line: Some(10),
                original_line: Some(10),
                side: "RIGHT".into(),
                is_resolved: false,
                is_outdated: false,
                comments: vec![
                    crate::types::ReviewComment {
                        is_minimized: false,
                        id: 1,
                        node_id: "rc1".into(),
                        review_id: None,
                        author: "alice".into(),
                        body: "Please rename this".into(),
                        created_at: "2026-07-12T00:00:00Z".into(),
                        updated_at: String::new(),
                        html_url: "https://example.com/1".into(),
                        path: "src/lib.rs".into(),
                        line: Some(10),
                        original_line: Some(10),
                        side: "RIGHT".into(),
                        reactions: Default::default(),
                    },
                    crate::types::ReviewComment {
                        is_minimized: false,
                        id: 2,
                        node_id: "rc2".into(),
                        review_id: None,
                        author: "bob".into(),
                        body: "Done".into(),
                        created_at: "2026-07-12T00:01:00Z".into(),
                        updated_at: String::new(),
                        html_url: "https://example.com/2".into(),
                        path: "src/lib.rs".into(),
                        line: Some(10),
                        original_line: Some(10),
                        side: "RIGHT".into(),
                        reactions: Default::default(),
                    },
                ],
            }],
        )]));
        app.pr_comments = std::sync::Arc::new(vec![crate::types::PrComment {
            id: Some(3),
            node_id: "c1".into(),
            author: "carol".into(),
            body: "Looks good overall".into(),
            created_at: "2026-07-12T00:02:00Z".into(),
            updated_at: String::new(),
            html_url: "https://example.com/3".into(),
            comment_type: crate::types::PrCommentType::IssueComment,
            review_id: None,
            commit_id: None,
            is_minimized: false,
            reactions: Default::default(),
        }]);
        app.comment_list.open = true;
        app.comment_list.index = 0;

        assert_eq!(
            app.selected_comment_copy_text().as_deref(),
            Some("Please rename this\n\nDone")
        );
        app.handle_comment_list_key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE));
        app.handle_comment_list_key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE));
        assert_eq!(app.flash_message(), Some("Copied comment"));

        app.comment_list.index = 1;
        assert_eq!(
            app.selected_comment_copy_text().as_deref(),
            Some("Looks good overall")
        );
    }
}
