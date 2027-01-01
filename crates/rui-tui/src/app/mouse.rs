use super::*;

impl App {
    pub(crate) fn register_url_selector_row(&self, area: ratatui::layout::Rect, item_index: usize) {
        self.screen_links
            .borrow_mut()
            .register_url_selector_row(area, item_index);
    }

    pub(crate) fn register_click_region(
        &self,
        area: ratatui::layout::Rect,
        target: super::screen_links::ClickTarget,
    ) {
        self.screen_links
            .borrow_mut()
            .register_click_region(area, target);
    }

    #[cfg(test)]
    pub(crate) fn last_opened_url(&self) -> Option<String> {
        self.last_opened_url.borrow().clone()
    }

    pub(super) fn open_clicked_url(&mut self, url: &str) {
        let outcome = open_in_browser(url);
        #[cfg(test)]
        {
            *self.last_opened_url.borrow_mut() = Some(url.to_string());
        }
        let message = match outcome {
            super::app_support::OpenUrlOutcome::Opened => format!("Opened {url}"),
            super::app_support::OpenUrlOutcome::CopiedToClipboard => format!("Copied {url}"),
            super::app_support::OpenUrlOutcome::Unavailable => format!("Could not open {url}"),
        };
        self.set_flash_message(message);
    }

    fn current_repo_base_url(&self) -> Option<String> {
        let (owner, repo) = self
            .current_pr_key()
            .map(|(owner, repo, _)| (owner, repo))
            .unwrap_or_else(|| (self.local_repo.owner.clone(), self.local_repo.repo.clone()));
        if owner.is_empty() || repo.is_empty() {
            None
        } else {
            Some(format!("https://github.com/{owner}/{repo}"))
        }
    }

    pub(super) fn handle_screen_link_click(&mut self, column: u16, row: u16) -> bool {
        if self.active_overlay() == Some(OverlayState::UrlSelector) {
            let item_index = self.screen_links.borrow().url_selector_item_at(column, row);
            if let Some(item) = item_index
                .and_then(|idx| self.code_nav.url_selector_urls.get(idx))
                .cloned()
            {
                self.open_url_selector_item(&item);
                self.code_nav.url_selector_open = false;
                return true;
            }
        }

        let repo_base_url = self.current_repo_base_url();
        let url = self
            .screen_links
            .borrow()
            .url_at(column, row, repo_base_url.as_deref());
        if let Some(url) = url {
            self.open_clicked_url(&url);
            return true;
        }
        false
    }

    fn handle_click_target(&mut self, column: u16, row: u16) -> bool {
        use super::screen_links::ClickTarget;
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

        let Some(target) = self.screen_links.borrow().click_target_at(column, row) else {
            return false;
        };

        if self.pending_prefix.is_some() {
            return match target {
                ClickTarget::Key(code) => {
                    self.handle_key(KeyEvent::new(code, KeyModifiers::NONE));
                    true
                }
                _ => false,
            };
        }

        if self.help.open
            || self.task_log.open
            || self.agent_messages_open
            || self.error_message().is_some()
            || self.blocking_operation().is_some()
        {
            return false;
        }

        match self.active_overlay() {
            None => {}
            Some(OverlayState::AgentList) => match target {
                ClickTarget::TopTabPrs
                | ClickTarget::TopTabAgents
                | ClickTarget::AgentListSession(_)
                | ClickTarget::Key(_) => {}
                _ => return false,
            },
            Some(_) => return false,
        }

        match target {
            ClickTarget::TopTabPrs => {
                if self.agent_list.open {
                    self.agent_list.open = false;
                    return true;
                }
                false
            }
            ClickTarget::TopTabAgents => {
                if !self.local_mode && !self.agent_list.open {
                    self.open_agent_list();
                    return true;
                }
                false
            }
            ClickTarget::PrListPr(index) => {
                if !matches!(self.screen, Screen::List) || !self.visible_prs().contains(&index) {
                    return false;
                }
                if self.focused_pr_group.is_none() && self.selected_index == index {
                    self.open_review_pr(index);
                } else {
                    self.focused_pr_group = None;
                    self.selected_index = index;
                }
                true
            }
            ClickTarget::PrListGroup(name) => {
                if !matches!(self.screen, Screen::List) {
                    return false;
                }
                if self.focused_pr_group.as_deref() == Some(name.as_str()) {
                    self.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
                } else {
                    self.focused_pr_group = Some(name);
                }
                true
            }
            ClickTarget::ReviewBack => {
                if !matches!(self.screen, Screen::Review(_)) {
                    return false;
                }
                let narrow = self.terminal_size().0 < 100;
                if self.diff_focus == DiffFocus::DiffContent
                    && (narrow || !self.review_sidebar_open)
                {
                    self.review_sidebar_open = true;
                    self.diff_focus = DiffFocus::FileList;
                    return true;
                }
                self.handle_key(KeyEvent::new(KeyCode::Char('h'), KeyModifiers::NONE));
                true
            }
            ClickTarget::ReviewOpenCi => {
                if !matches!(self.screen, Screen::Review(_)) || self.local_mode {
                    return false;
                }
                self.toggle_checks_panel();
                true
            }
            ClickTarget::ReviewOpenComments => {
                if !matches!(self.screen, Screen::Review(_)) {
                    return false;
                }
                self.toggle_comment_list_popup();
                true
            }
            ClickTarget::ReviewOpenCommits => {
                if !matches!(self.screen, Screen::Review(_)) {
                    return false;
                }
                self.toggle_commit_selector();
                true
            }
            ClickTarget::FileListConversation => {
                if !matches!(self.screen, Screen::Review(_)) {
                    return false;
                }
                let already = self.pr_panel_view == PrPanelView::Conversation;
                self.pr_panel_view = PrPanelView::Conversation;
                self.focused_dir = None;
                self.reset_diff_scroll();
                if already || self.terminal_size().0 < 100 {
                    self.diff_focus = DiffFocus::DiffContent;
                }
                true
            }
            ClickTarget::FileListDirectory(dir) => {
                if !matches!(self.screen, Screen::Review(_)) {
                    return false;
                }
                self.pr_panel_view = PrPanelView::None;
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
                }
                self.versions.bump_collapsed();
                true
            }
            ClickTarget::FileListFile(index) => {
                if !matches!(self.screen, Screen::Review(_)) || index >= self.diff_files().len() {
                    return false;
                }
                let already_selected = self.pr_panel_view == PrPanelView::None
                    && self.focused_dir.is_none()
                    && self.diff_file_index == index;
                self.pr_panel_view = PrPanelView::None;
                self.focused_dir = None;
                if !already_selected {
                    self.diff_file_index = index;
                    self.reset_diff_scroll();
                }
                self.request_bg_annotation(index);
                if already_selected || self.terminal_size().0 < 100 {
                    self.diff_focus = DiffFocus::DiffContent;
                }
                true
            }
            ClickTarget::AgentListSession(index) => {
                if !self.agent_list.open || self.agent_list.choosing_worktree {
                    return false;
                }
                if self.agent_list.selected == index {
                    self.handle_agent_list_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
                } else {
                    self.agent_list.selected = index;
                }
                true
            }
            ClickTarget::AgentPanelFocus | ClickTarget::AgentPanelMenu => false,
            ClickTarget::Key(code) => {
                self.handle_key(KeyEvent::new(code, KeyModifiers::NONE));
                if self.pending_prefix.is_some() {
                    self.reveal_pending_prefix_now();
                }
                true
            }
        }
    }

    #[cfg(test)]
    pub(super) fn handle_mouse(&mut self, mouse: crossterm::event::MouseEvent) -> bool {
        self.handle_mouse_inner(mouse, true)
    }

    pub(super) fn handle_mouse_for_loop(&mut self, mouse: crossterm::event::MouseEvent) -> bool {
        self.handle_mouse_inner(mouse, false)
    }

    fn handle_mouse_inner(
        &mut self,
        mouse: crossterm::event::MouseEvent,
        count_forwarded_as_changed: bool,
    ) -> bool {
        match self.handle_agent_terminal_mouse_outcome(mouse) {
            super::agent_terminal::AgentInputOutcome::Ignored => {}
            super::agent_terminal::AgentInputOutcome::Forwarded => {
                return count_forwarded_as_changed;
            }
            super::agent_terminal::AgentInputOutcome::Redraw => return true,
        }
        use crossterm::event::{MouseButton, MouseEventKind};
        if matches!(mouse.kind, MouseEventKind::Down(MouseButton::Left)) {
            if self.handle_screen_link_click(mouse.column, mouse.row) {
                return true;
            }
            return self.handle_click_target(mouse.column, mouse.row);
        }
        if self.section_popup.is_some() {
            return true;
        }
        if self.active_overlay() == Some(OverlayState::AgentList) {
            let key = match mouse.kind {
                MouseEventKind::ScrollUp => Some(crossterm::event::KeyCode::Up),
                MouseEventKind::ScrollDown => Some(crossterm::event::KeyCode::Down),
                _ => None,
            };
            if let Some(key) = key {
                self.handle_agent_list_key(crossterm::event::KeyEvent::new(
                    key,
                    crossterm::event::KeyModifiers::NONE,
                ));
            }
            return true;
        }

        if self.task_log.open {
            let delta = match mouse.kind {
                MouseEventKind::ScrollUp => -3,
                MouseEventKind::ScrollDown => 3,
                _ => return true,
            };
            self.scroll_task_log(delta);
            return true;
        }

        if self.help.open {
            let delta = match mouse.kind {
                MouseEventKind::ScrollUp => -3,
                MouseEventKind::ScrollDown => 3,
                _ => return true,
            };
            self.scroll_help(delta);
            return true;
        }

        if self.agent_messages_open {
            match mouse.kind {
                MouseEventKind::ScrollUp => self.scroll_agent_messages(-1),
                MouseEventKind::ScrollDown => self.scroll_agent_messages(1),
                _ => {}
            }
            return true;
        }

        if self.moved_comparison.is_some() {
            if self.active_overlay() == Some(OverlayState::MovedComparison) {
                let delta = match mouse.kind {
                    MouseEventKind::ScrollUp => -3,
                    MouseEventKind::ScrollDown => 3,
                    _ => return false,
                };
                self.scroll_moved_comparison(delta);
                return true;
            }
            return false;
        }
        let scroll_lines: usize = 3;
        let before = (
            self.focused_pr_group.clone(),
            self.selected_index,
            self.diff_file_index,
            self.diff_cursor,
            self.diff_scroll,
        );

        match mouse.kind {
            MouseEventKind::ScrollUp => match &self.screen {
                Screen::List => self.move_list_selection_by(-(scroll_lines as isize)),
                Screen::Review(_) => match self.diff_focus {
                    DiffFocus::FileList => {
                        for _ in 0..scroll_lines {
                            self.file_list_move(-1);
                        }
                    }
                    DiffFocus::DiffContent => {
                        self.diff_cursor = self.diff_cursor.saturating_sub(scroll_lines);
                        self.clamp_diff_scroll();
                    }
                },
            },
            MouseEventKind::ScrollDown => match &self.screen {
                Screen::List => self.move_list_selection_by(scroll_lines as isize),
                Screen::Review(_) => match self.diff_focus {
                    DiffFocus::FileList => {
                        for _ in 0..scroll_lines {
                            self.file_list_move(1);
                        }
                    }
                    DiffFocus::DiffContent => {
                        self.diff_cursor += scroll_lines;
                        self.clamp_diff_scroll();
                    }
                },
            },
            _ => {}
        }

        before
            != (
                self.focused_pr_group.clone(),
                self.selected_index,
                self.diff_file_index,
                self.diff_cursor,
                self.diff_scroll,
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::{KeyModifiers, MouseEvent, MouseEventKind};

    #[test]
    fn mouse_scroll_at_the_top_reports_no_visual_change() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        let event = MouseEvent {
            kind: MouseEventKind::ScrollUp,
            column: 0,
            row: 0,
            modifiers: KeyModifiers::NONE,
        };

        assert!(!app.handle_mouse(event));
    }

    #[test]
    fn mouse_scroll_moves_help_overlay_without_scrolling_underlying_list() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        app.help.open = true;
        app.set_help_viewport(10);
        app.set_help_max_scroll(20);

        let down = MouseEvent {
            kind: MouseEventKind::ScrollDown,
            column: 0,
            row: 0,
            modifiers: KeyModifiers::NONE,
        };
        assert!(app.handle_mouse(down));
        assert_eq!(app.help_scroll(), 3);
        assert_eq!(app.selected_index(), 0);

        let up = MouseEvent {
            kind: MouseEventKind::ScrollUp,
            column: 0,
            row: 0,
            modifiers: KeyModifiers::NONE,
        };
        assert!(app.handle_mouse(up));
        assert_eq!(app.help_scroll(), 0);
    }

    fn find_text_position(buffer: &ratatui::buffer::Buffer, needle: &str) -> Option<(u16, u16)> {
        let area = *buffer.area();
        for y in area.y..area.bottom() {
            let mut row_text = String::new();
            let mut col_starts = Vec::new();
            for x in area.x..area.right() {
                let cell = &buffer[(x, y)];
                if cell.diff_option == ratatui::buffer::CellDiffOption::Skip {
                    continue;
                }
                col_starts.push((row_text.len(), x));
                let sym = cell.symbol();
                row_text.push_str(if sym.is_empty() { " " } else { sym });
            }
            if let Some(byte_idx) = row_text.find(needle)
                && let Some(&(_, col)) = col_starts.iter().find(|&&(b, _)| b >= byte_idx)
            {
                return Some((col, y));
            }
        }
        None
    }

    #[test]
    fn left_click_opens_plain_url_rendered_in_review_diff() {
        use crossterm::event::MouseButton;
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        app.set_diff_files_for_test(vec![crate::types::DiffFile::from_patch(
            "src/main.rs",
            "@@ -1,1 +1,2 @@\n fn main() {}\n+// See https://example.com/docs/guide for details\n",
            "modified",
        )]);
        app.screen = Screen::Review(0);
        app.diff_focus = DiffFocus::DiffContent;
        app.review_sidebar_open = false;

        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(100, 20)).unwrap();
        terminal.draw(|frame| app.draw(frame)).unwrap();

        let (col, row) = find_text_position(
            terminal.backend().buffer(),
            "https://example.com/docs/guide",
        )
        .expect("URL should be rendered in diff");

        let click = MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: col + 10,
            row,
            modifiers: KeyModifiers::NONE,
        };
        assert!(app.handle_mouse(click));
        assert_eq!(
            app.last_opened_url().as_deref(),
            Some("https://example.com/docs/guide")
        );

        // Clicking plain non-URL text does not open anything.
        let (fn_col, fn_row) =
            find_text_position(terminal.backend().buffer(), "fn main()").expect("code line");
        *app.last_opened_url.borrow_mut() = None;
        assert!(!app.handle_mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: fn_col,
            row: fn_row,
            modifiers: KeyModifiers::NONE,
        }));
        assert_eq!(app.last_opened_url(), None);
    }

    #[test]
    fn left_click_opens_markdown_link_rendered_in_pr_conversation() {
        use crossterm::event::MouseButton;
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "acme".to_string(),
            repo: "rocket".to_string(),
        });
        let mut pr = crate::types::PullRequest::for_test("acme", "rocket", 7);
        pr.body = "Read the [Design Doc](https://example.com/design-spec) carefully.".to_string();
        app.pull_requests = vec![pr];
        app.screen = Screen::Review(0);
        app.pr_panel_view = PrPanelView::Conversation;
        app.review_sidebar_open = false;

        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(100, 24)).unwrap();
        terminal.draw(|frame| app.draw(frame)).unwrap();

        let (col, row) = find_text_position(terminal.backend().buffer(), "Design Doc")
            .expect("markdown link label should be rendered");

        assert!(app.handle_mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: col + 2,
            row,
            modifiers: KeyModifiers::NONE,
        }));
        assert_eq!(
            app.last_opened_url().as_deref(),
            Some("https://example.com/design-spec")
        );
    }

    #[test]
    fn left_click_on_url_selector_row_opens_untruncated_url_and_closes_popup() {
        use crossterm::event::MouseButton;
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "acme".to_string(),
            repo: "rocket".to_string(),
        });
        let long_url = "https://github.com/acme/rocket/actions/runs/1234567890/job/9876543210";
        app.screen = Screen::Review(0);
        app.pull_requests = vec![crate::types::PullRequest::for_test("acme", "rocket", 1)];
        app.open_url_selector(&[
            (
                "PR page".to_string(),
                "https://github.com/acme/rocket/pull/1".to_string(),
            ),
            ("CI job".to_string(), long_url.to_string()),
        ]);
        assert!(app.code_nav.url_selector_open);

        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(70, 20)).unwrap();
        terminal.draw(|frame| app.draw(frame)).unwrap();

        let (col, row) = find_text_position(terminal.backend().buffer(), "CI job")
            .expect("CI job row should be rendered");

        assert!(app.handle_mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: col,
            row,
            modifiers: KeyModifiers::NONE,
        }));
        assert_eq!(app.last_opened_url().as_deref(), Some(long_url));
        assert!(!app.code_nav.url_selector_open);
    }

    #[test]
    fn left_click_selects_and_opens_pr_from_list() {
        use crossterm::event::MouseButton;
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "acme".to_string(),
            repo: "rocket".to_string(),
        });
        app.loading = false;
        let mut pr1 = crate::types::PullRequest::for_test("acme", "rocket", 1);
        pr1.title = "First PR".to_string();
        let mut pr2 = crate::types::PullRequest::for_test("acme", "rocket", 2);
        pr2.title = "Second PR".to_string();
        app.pull_requests = vec![pr1, pr2];

        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(60, 20)).unwrap();
        terminal.draw(|frame| app.draw(frame)).unwrap();

        let (col, row) =
            find_text_position(terminal.backend().buffer(), "Second PR").expect("second PR row");
        let click = MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: col,
            row,
            modifiers: KeyModifiers::NONE,
        };
        // First tap selects the row.
        assert!(app.handle_mouse(click));
        assert_eq!(app.selected_index, 1);
        assert!(matches!(app.screen, Screen::List));

        // Second tap on the selected row opens the PR review screen.
        assert!(app.handle_mouse(click));
        assert!(matches!(app.screen, Screen::Review(1)));
    }

    #[test]
    fn left_click_switches_between_prs_and_agents_tabs() {
        use crossterm::event::MouseButton;
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "acme".to_string(),
            repo: "rocket".to_string(),
        });
        app.loading = false;
        app.pull_requests = vec![crate::types::PullRequest::for_test("acme", "rocket", 1)];

        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(60, 20)).unwrap();
        terminal.draw(|frame| app.draw(frame)).unwrap();

        let (col, row) =
            find_text_position(terminal.backend().buffer(), "Agents").expect("Agents tab");
        assert!(app.handle_mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: col,
            row,
            modifiers: KeyModifiers::NONE,
        }));
        assert!(app.agent_list.open);

        terminal.draw(|frame| app.draw(frame)).unwrap();
        let (col, row) = find_text_position(terminal.backend().buffer(), "PRs").expect("PRs tab");
        assert!(app.handle_mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: col,
            row,
            modifiers: KeyModifiers::NONE,
        }));
        assert!(!app.agent_list.open);
    }

    #[test]
    fn left_click_on_file_list_and_review_header_navigates_on_narrow_screen() {
        use crossterm::event::MouseButton;
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "acme".to_string(),
            repo: "rocket".to_string(),
        });
        app.loading = false;
        let mut pr = crate::types::PullRequest::for_test("acme", "rocket", 7);
        pr.title = "Mobile review".to_string();
        app.pull_requests = vec![pr];
        app.set_diff_files_for_test(vec![
            crate::types::DiffFile::from_patch(
                "src/first.rs",
                "@@ -1,1 +1,1 @@\n-a\n+b",
                "modified",
            ),
            crate::types::DiffFile::from_patch(
                "src/second.rs",
                "@@ -1,1 +1,1 @@\n-c\n+d",
                "modified",
            ),
        ]);
        app.screen = Screen::Review(0);
        app.diff_focus = DiffFocus::FileList;
        app.pr_panel_view = PrPanelView::None;
        app.review_sidebar_open = true;

        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(46, 20)).unwrap();
        terminal.draw(|frame| app.draw(frame)).unwrap();

        let (col, row) =
            find_text_position(terminal.backend().buffer(), "second.rs").expect("second.rs row");
        assert!(app.handle_mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: col,
            row,
            modifiers: KeyModifiers::NONE,
        }));
        assert_eq!(app.diff_file_index, 1);
        assert_eq!(app.diff_focus, DiffFocus::DiffContent);

        // Tapping the review header bar returns to the file list on narrow screens.
        terminal.draw(|frame| app.draw(frame)).unwrap();
        assert!(app.handle_mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: 2,
            row: 0,
            modifiers: KeyModifiers::NONE,
        }));
        assert_eq!(app.diff_focus, DiffFocus::FileList);

        // Tapping the review header bar from the file list returns to the PR list.
        terminal.draw(|frame| app.draw(frame)).unwrap();
        assert!(app.handle_mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: 2,
            row: 0,
            modifiers: KeyModifiers::NONE,
        }));
        assert!(matches!(app.screen, Screen::List));
    }

    #[test]
    fn left_click_on_footer_hint_and_which_key_executes_command() {
        use crossterm::event::MouseButton;
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "acme".to_string(),
            repo: "rocket".to_string(),
        });
        app.loading = false;
        app.pull_requests = vec![crate::types::PullRequest::for_test("acme", "rocket", 1)];

        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(80, 24)).unwrap();
        terminal.draw(|frame| app.draw(frame)).unwrap();

        let (col, row) =
            find_text_position(terminal.backend().buffer(), "filter").expect("filter footer hint");
        assert!(app.handle_mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: col,
            row,
            modifiers: KeyModifiers::NONE,
        }));
        assert_eq!(app.pending_prefix(), Some(PendingPrefix::Filter));

        terminal.draw(|frame| app.draw(frame)).unwrap();
        let (col, row) =
            find_text_position(terminal.backend().buffer(), "draft").expect("draft which-key row");
        assert!(app.handle_mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: col,
            row,
            modifiers: KeyModifiers::NONE,
        }));
        assert_eq!(app.pending_prefix(), None);
        assert!(app.draft_filter_popup);
    }
}
