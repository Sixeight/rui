use super::keys::{
    apply_merge_focus_selection, cycle_merge_focus_with_stack, should_cycle_merge_snippet,
};
use super::*;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

/// Move the caret by rows as they are drawn rather than by logical lines.
///
/// A wrapped paragraph is one line to `TextArea` but many rows on screen, so
/// left to itself Down skips the whole paragraph. Returns false for keys that
/// mean the same thing either way — those stay with `TextArea`.
pub(super) fn apply_visual_move(ta: &mut TextArea<'static>, width: usize, key: KeyEvent) -> bool {
    use crate::ui::review_view::{VisualMove, visual_move};
    use ratatui_textarea::CursorMove;

    let ctrl = key.modifiers == KeyModifiers::CONTROL;
    let movement = match key.code {
        KeyCode::Up if key.modifiers.is_empty() => VisualMove::Up,
        KeyCode::Down if key.modifiers.is_empty() => VisualMove::Down,
        KeyCode::Char('p') if ctrl => VisualMove::Up,
        KeyCode::Char('n') if ctrl => VisualMove::Down,
        // Shift extends the selection in `TextArea`; leave those alone rather
        // than move without selecting.
        KeyCode::Home if !key.modifiers.contains(KeyModifiers::SHIFT) => VisualMove::LineStart,
        KeyCode::End if !key.modifiers.contains(KeyModifiers::SHIFT) => VisualMove::LineEnd,
        // Emacs bindings for the same two moves; leaving them logical would
        // just recreate the inconsistency one key over.
        KeyCode::Char('a') if ctrl => VisualMove::LineStart,
        KeyCode::Char('e') if ctrl => VisualMove::LineEnd,
        _ => return false,
    };

    let cursor = ta.cursor();
    let (row, col) = visual_move(ta.lines(), (cursor.0, cursor.1), width, movement, None);
    ta.move_cursor(CursorMove::Jump(
        row.try_into().unwrap_or(u16::MAX),
        col.try_into().unwrap_or(u16::MAX),
    ));
    true
}

impl App {
    fn toggle_merge_stack_scope(&mut self) -> bool {
        if let Some(MergePopupMode::Single {
            stack_top: Some(_),
            merge_stack,
            ..
        }) = &mut self.merge_state.mode
        {
            *merge_stack = !*merge_stack;
            return true;
        }
        false
    }

    fn apply_merge_focused_option(&mut self) {
        self.merge_state.method =
            apply_merge_focus_selection(self.merge_state.focus, self.merge_state.method);
        match self.merge_state.focus {
            MergeFocus::ScopeSingle => {
                if let Some(MergePopupMode::Single {
                    stack_top: Some(_),
                    merge_stack,
                    ..
                }) = &mut self.merge_state.mode
                {
                    *merge_stack = false;
                }
            }
            MergeFocus::ScopeStack => {
                if let Some(MergePopupMode::Single {
                    stack_top: Some(_),
                    merge_stack,
                    ..
                }) = &mut self.merge_state.mode
                {
                    *merge_stack = true;
                }
            }
            _ => {}
        }
    }

    fn submit_merge_popup(&mut self) {
        match self.merge_state.mode.clone() {
            Some(MergePopupMode::Single {
                pr,
                stack_top,
                merge_stack,
                clear_marks,
            }) => {
                let target_key = if merge_stack {
                    stack_top.unwrap_or(pr)
                } else {
                    pr
                };
                let Some(pr_idx) = self.pull_requests.iter().position(|candidate| {
                    candidate.owner == target_key.0
                        && candidate.repo == target_key.1
                        && candidate.number == target_key.2
                }) else {
                    self.flash_message = Some((
                        "Target PR is no longer in list".to_string(),
                        self.tick_count + 25,
                    ));
                    self.close_merge_popup();
                    return;
                };
                let pr = &self.pull_requests[pr_idx];
                match super::key_list::merge_pending_action(pr) {
                    Ok(operation) => {
                        self.pending_action = self.capture_merge_action(pr_idx, operation);
                        if clear_marks {
                            self.marked_prs.clear();
                        }
                    }
                    Err(reason) => {
                        self.flash_message = Some((reason.to_string(), self.tick_count + 25));
                    }
                }
            }
            Some(MergePopupMode::Multiple { targets, .. }) => {
                let mut resolved = Vec::with_capacity(targets.len());
                for key in &targets {
                    let Some(idx) = self.pull_requests.iter().position(|candidate| {
                        candidate.owner == key.0
                            && candidate.repo == key.1
                            && candidate.number == key.2
                    }) else {
                        self.flash_message = Some((
                            format!("#{}: PR is no longer in list", key.2),
                            self.tick_count + 25,
                        ));
                        self.close_merge_popup();
                        return;
                    };
                    let pr = &self.pull_requests[idx];
                    match super::key_list::merge_pending_action(pr) {
                        Ok(super::key_list::MergeOperation::PostComment) => {
                            self.flash_message = Some((
                                format!("#{}: auto-merge is already enabled", pr.number),
                                self.tick_count + 25,
                            ));
                            return;
                        }
                        Ok(operation) => resolved.push((idx, operation)),
                        Err(reason) => {
                            self.flash_message =
                                Some((format!("#{}: {reason}", pr.number), self.tick_count + 25));
                            return;
                        }
                    }
                }
                let mut actions = Vec::with_capacity(resolved.len());
                for (idx, operation) in resolved {
                    if let Some(action) = self.build_merge_action(idx, operation) {
                        actions.push(action);
                    }
                }
                self.close_merge_popup();
                self.marked_prs.clear();
                for action in actions {
                    self.queued_github_mutations.push_back(action);
                }
                self.release_queued_github_mutation();
            }
            None => {
                let pr_idx = self.merge_target_pr_index();
                if let Some(pr_idx) = pr_idx
                    && let Some(pr) = self.pull_requests.get(pr_idx)
                {
                    match super::key_list::merge_pending_action(pr) {
                        Ok(operation) => {
                            self.pending_action = self.capture_merge_action(pr_idx, operation)
                        }
                        Err(reason) => {
                            self.flash_message = Some((reason.to_string(), self.tick_count + 25));
                        }
                    }
                }
            }
        }
    }

    pub(super) fn handle_merge_popup_key(&mut self, key: KeyEvent) -> bool {
        if !self.merge_state.open {
            return false;
        }

        if self.merge_posts_comment() {
            let width = self.text_input_width();
            match key.code {
                KeyCode::Esc => {
                    self.close_merge_popup();
                }
                KeyCode::Tab | KeyCode::BackTab => {
                    let reverse = key.code == KeyCode::BackTab;
                    let merge_body = textarea_text(&self.merge_state.body);
                    if should_cycle_merge_snippet(&merge_body, &self.config.snippets.merge) {
                        self.cycle_merge_snippet(reverse);
                    }
                }
                _ if is_newline_key(key) => self.merge_state.body.insert_newline(),
                _ if apply_visual_move(&mut self.merge_state.body, width, key) => {}
                KeyCode::Char('e') if key.modifiers.contains(KeyModifiers::ALT) => {
                    self.launch_editor = true;
                }
                KeyCode::Enter => {
                    if textarea_text(&self.merge_state.body).trim().is_empty() {
                        self.flash_message =
                            Some(("Comment cannot be empty".to_string(), self.tick_count + 25));
                        return true;
                    }
                    if self.merge_state.target.is_some() {
                        self.pending_action = Some(PendingAction::PostMergeComment);
                    }
                }
                _ => {
                    self.merge_state.body.input(key);
                }
            }
            return true;
        }

        if key.code == KeyCode::Char('s') && key.modifiers.contains(KeyModifiers::ALT) {
            self.toggle_merge_stack_scope();
            return true;
        }

        let has_stack_scope = self.merge_popup_has_stack_toggle();
        let is_option_focus = matches!(
            self.merge_state.focus,
            MergeFocus::ScopeSingle
                | MergeFocus::ScopeStack
                | MergeFocus::MethodSquash
                | MergeFocus::MethodMerge
                | MergeFocus::MethodRebase
        );
        if is_option_focus {
            match key.code {
                KeyCode::Esc | KeyCode::Char('q') => {
                    self.close_merge_popup();
                }
                KeyCode::Tab => {
                    self.merge_state.focus = cycle_merge_focus_with_stack(
                        self.merge_state.focus,
                        false,
                        has_stack_scope,
                    );
                }
                KeyCode::BackTab => {
                    self.merge_state.focus =
                        cycle_merge_focus_with_stack(self.merge_state.focus, true, has_stack_scope);
                }
                KeyCode::Char(' ') => {
                    self.apply_merge_focused_option();
                }
                KeyCode::Enter => {
                    self.apply_merge_focused_option();
                    self.submit_merge_popup();
                }
                _ => {}
            }
        } else {
            let width = self.text_input_width();
            match key.code {
                KeyCode::Esc => {
                    self.close_merge_popup();
                }
                KeyCode::Tab | KeyCode::BackTab => {
                    let reverse = key.code == KeyCode::BackTab;
                    let merge_body = textarea_text(&self.merge_state.body);
                    if should_cycle_merge_snippet(&merge_body, &self.config.snippets.merge) {
                        self.cycle_merge_snippet(reverse);
                    } else {
                        self.merge_state.focus = if reverse {
                            MergeFocus::MethodRebase
                        } else if has_stack_scope {
                            MergeFocus::ScopeSingle
                        } else {
                            MergeFocus::MethodSquash
                        };
                    }
                }
                _ if is_newline_key(key) => {
                    self.merge_state.body.insert_newline();
                }
                _ if apply_visual_move(&mut self.merge_state.body, width, key) => {}
                KeyCode::Char('e') if key.modifiers.contains(KeyModifiers::ALT) => {
                    self.launch_editor = true;
                }
                KeyCode::Enter => {
                    self.submit_merge_popup();
                }
                _ => {
                    self.merge_state.body.input(key);
                }
            }
        }

        true
    }

    pub(super) fn handle_submit_popup_key(&mut self, key: KeyEvent) -> bool {
        if !self.submit_state.open {
            return false;
        }

        let is_event_focus = matches!(
            self.submit_state.focus,
            SubmitFocus::EventComment
                | SubmitFocus::EventApprove
                | SubmitFocus::EventRequestChanges
        );
        if is_event_focus {
            match key.code {
                KeyCode::Esc | KeyCode::Char('q') => {
                    self.submit_state.open = false;
                }
                KeyCode::Tab => {
                    self.submit_state.focus = match self.submit_state.focus {
                        SubmitFocus::EventComment => {
                            if self.is_current_pr_mine() {
                                SubmitFocus::EventRequestChanges
                            } else {
                                SubmitFocus::EventApprove
                            }
                        }
                        SubmitFocus::EventApprove => SubmitFocus::EventRequestChanges,
                        SubmitFocus::EventRequestChanges => SubmitFocus::Body,
                        SubmitFocus::Body => unreachable!(),
                    };
                }
                KeyCode::BackTab => {
                    self.submit_state.focus = match self.submit_state.focus {
                        SubmitFocus::EventComment => SubmitFocus::Body,
                        SubmitFocus::EventApprove => SubmitFocus::EventComment,
                        SubmitFocus::EventRequestChanges => {
                            if self.is_current_pr_mine() {
                                SubmitFocus::EventComment
                            } else {
                                SubmitFocus::EventApprove
                            }
                        }
                        SubmitFocus::Body => unreachable!(),
                    };
                }
                KeyCode::Enter => {
                    if self.submit_state.focus == SubmitFocus::EventApprove
                        && self.is_current_pr_mine()
                    {
                        self.flash_message = Some((
                            "Cannot approve your own PR".to_string(),
                            self.tick_count + 25,
                        ));
                    } else {
                        self.submit_state.event = match self.submit_state.focus {
                            SubmitFocus::EventComment => ReviewEvent::Comment,
                            SubmitFocus::EventApprove => ReviewEvent::Approve,
                            SubmitFocus::EventRequestChanges => ReviewEvent::RequestChanges,
                            SubmitFocus::Body => unreachable!(),
                        };
                        self.pending_action = Some(PendingAction::SubmitReview);
                    }
                }
                _ => {}
            }
        } else {
            let width = self.text_input_width();
            match key.code {
                KeyCode::Esc => {
                    self.submit_state.open = false;
                }
                KeyCode::Tab => {
                    if textarea_is_empty(&self.submit_state.body) {
                        textarea_set(&mut self.submit_state.body, &lgtm_message());
                    } else {
                        self.submit_state.focus = SubmitFocus::EventComment;
                    }
                }
                _ if is_newline_key(key) => {
                    self.submit_state.body.insert_newline();
                }
                KeyCode::Enter => {
                    self.pending_action = Some(PendingAction::SubmitReview);
                }
                _ if apply_visual_move(&mut self.submit_state.body, width, key) => {}
                KeyCode::Char('e') if key.modifiers.contains(KeyModifiers::ALT) => {
                    self.launch_editor = true;
                }
                _ => {
                    self.submit_state.body.input(key);
                }
            }
        }

        true
    }

    pub(super) fn handle_commit_selector_key(&mut self, key: KeyEvent) -> bool {
        if !self.commit_selector_open {
            return false;
        }

        let has_last_review = self.last_review_sha.is_some();
        let local_extra = usize::from(self.local_mode);
        let extra = if has_last_review { 1 } else { 0 };
        if self.pending_prefix == Some(PendingPrefix::Yank) {
            self.clear_pending_prefix();
            self.flash_message = None;
            let commit_idx = self
                .commit_selector_index
                .checked_sub(1 + extra + local_extra);
            match key.code {
                KeyCode::Char('y') => {
                    if let Some(commit) = commit_idx.and_then(|i| self.pr_commits.get(i)) {
                        let sha = commit.sha.clone();
                        copy_to_clipboard(&sha);
                        self.flash_message = Some((
                            format!("Copied: {}", &sha[..7.min(sha.len())]),
                            self.tick_count + 25,
                        ));
                    }
                    return true;
                }
                KeyCode::Char('g') => {
                    if let Some(commit) = commit_idx.and_then(|i| self.pr_commits.get(i))
                        && let Screen::Review(pr_idx) = self.screen
                        && let Some(pr) = self.pull_requests.get(pr_idx)
                    {
                        let url = format!(
                            "https://github.com/{}/{}/commit/{}",
                            pr.owner, pr.repo, commit.sha
                        );
                        copy_to_clipboard(&url);
                        self.flash_message =
                            Some(("Copied commit permalink".to_string(), self.tick_count + 25));
                    }
                    return true;
                }
                _ => {}
            }
        }
        let len = self.pr_commits.len() + 1 + extra + local_extra;
        if let Some(index) = self.popup_list_target(key, self.commit_selector_index, len) {
            self.commit_selector_index = index;
            return true;
        }
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => {
                self.commit_selector_open = false;
            }
            KeyCode::Enter => {
                if self.local_mode && self.commit_selector_index <= 1 {
                    self.commit_selector_open = false;
                    let mode = if self.commit_selector_index == 0 {
                        crate::local::LocalDiffMode::MainBranch
                    } else {
                        crate::local::LocalDiffMode::Uncommitted
                    };
                    self.set_local_diff_mode(mode);
                    return true;
                }
                self.commit_selector_open = false;
                if self.commit_selector_index == 0 {
                    self.commit_range = CommitRange::All;
                } else if self.local_mode && self.commit_selector_index == 1 {
                    self.commit_range = CommitRange::Uncommitted;
                } else if has_last_review && self.commit_selector_index == 1 {
                    self.commit_range =
                        CommitRange::SinceLastReview(self.last_review_sha.clone().unwrap());
                } else {
                    // The index can outlive the list it was chosen against —
                    // fall back to the whole PR rather than name a commit that
                    // is not there.
                    let commit_idx = self
                        .commit_selector_index
                        .checked_sub(1 + extra + local_extra)
                        .filter(|idx| *idx < self.pr_commits.len());
                    self.commit_range = match commit_idx {
                        Some(idx) => CommitRange::Single(idx),
                        None => CommitRange::All,
                    };
                }
                self.pending_action = Some(PendingAction::FetchCommitDiff);
            }
            KeyCode::Char('y') => {
                self.start_prefix(PendingPrefix::Yank);
            }
            _ => {}
        }

        true
    }

    pub(super) fn handle_line_commit_popup_key(&mut self, key: KeyEvent) -> bool {
        if !self.line_commit_popup_open {
            return false;
        }

        if self.pending_prefix == Some(PendingPrefix::Yank) {
            self.clear_pending_prefix();
            self.flash_message = None;
            match key.code {
                KeyCode::Char('y') => {
                    if let Some(commit) = &self.line_commit {
                        let sha = commit.sha.clone();
                        copy_to_clipboard(&sha);
                        self.flash_message = Some((
                            format!("Copied: {}", &sha[..7.min(sha.len())]),
                            self.tick_count + 25,
                        ));
                    }
                    return true;
                }
                KeyCode::Char('g') => {
                    if let Some(commit) = &self.line_commit
                        && let Screen::Review(pr_idx) = self.screen
                        && let Some(pr) = self.pull_requests.get(pr_idx)
                    {
                        let url = format!(
                            "https://github.com/{}/{}/commit/{}",
                            pr.owner, pr.repo, commit.sha
                        );
                        copy_to_clipboard(&url);
                        self.flash_message =
                            Some(("Copied commit permalink".to_string(), self.tick_count + 25));
                    }
                    return true;
                }
                _ => {}
            }
        }

        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => {
                self.line_commit_popup_open = false;
                self.line_commit = None;
            }
            KeyCode::Enter => {
                if let Some(commit) = self.line_commit.clone()
                    && let Some(idx) = self.pr_commits.iter().position(|c| c.sha == commit.sha)
                {
                    self.line_commit_popup_open = false;
                    self.line_commit = None;
                    self.commit_range = CommitRange::Single(idx);
                    self.pending_action = Some(PendingAction::FetchCommitDiff);
                }
            }
            KeyCode::Char('y') => {
                self.start_prefix(PendingPrefix::Yank);
            }
            _ => {}
        }

        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    fn review_test_app() -> App {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        app.local_mode = true;
        app.screen = Screen::Review(0);
        let mut pr = PullRequest::for_test("owner", "repo", 0);
        pr.title = "feature".to_string();
        pr.author = "author".to_string();
        pr.is_author = true;
        pr.review_state = crate::types::ReviewState::Mine;
        app.pull_requests = vec![pr];
        app.pr_commits = vec![PrCommit {
            sha: "abcdef123456".to_string(),
            short_sha: "abcdef1".to_string(),
            message_headline: "feature commit".to_string(),
            author: "author".to_string(),
            committed_at: "2026-03-10T12:34:56Z".to_string(),
        }];
        app
    }

    fn test_app() -> App {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        app.merge_state.open = true;
        app.merge_state.focus = MergeFocus::Body;
        app
    }

    /// The selector index outlives the commit list it was chosen against, so
    /// Enter must never hand a range that the list cannot answer.
    #[test]
    fn commit_selector_enter_ignores_an_index_past_the_commit_list() {
        let mut app = review_test_app();
        app.local_mode = false;
        app.pr_commits = vec![
            app.pr_commits[0].clone(),
            PrCommit {
                sha: "beefbeefbeef".to_string(),
                short_sha: "beefbee".to_string(),
                message_headline: "second commit".to_string(),
                author: "author".to_string(),
                committed_at: "2026-03-11T12:34:56Z".to_string(),
            },
        ];
        app.commit_selector_open = true;
        app.commit_selector_index = 9;

        app.handle_commit_selector_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));

        if let CommitRange::Single(idx) = app.commit_range {
            assert!(
                idx < app.pr_commits.len(),
                "selected commit {idx} is outside the {} commits of this PR",
                app.pr_commits.len()
            )
        }
    }

    #[test]
    fn handle_merge_popup_key_keeps_j_as_body_input() {
        let mut app = test_app();

        app.handle_merge_popup_key(KeyEvent::new(KeyCode::Char('j'), KeyModifiers::NONE));

        assert_eq!(textarea_text(&app.merge_state.body), "j");
        assert_eq!(app.merge_state.focus, MergeFocus::Body);
    }

    #[test]
    fn merge_popup_enter_chooses_auto_merge_for_a_normal_pr() {
        let mut app = test_app();
        app.pull_requests
            .push(PullRequest::for_test("owner", "repo", 1));
        app.pull_requests[0].is_author = true;

        app.handle_merge_popup_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));

        assert!(matches!(
            app.pending_action,
            Some(PendingAction::EnableAutoMerge(_))
        ));
        assert!(!app.merge_state.open);
    }

    #[test]
    fn merge_popup_enter_chooses_auto_merge_for_an_official_stacked_pr() {
        let mut app = test_app();
        app.pull_requests
            .push(PullRequest::for_test("owner", "repo", 1));
        app.pull_requests[0].is_author = true;
        app.pull_requests[0].stack_number = Some(42);

        app.handle_merge_popup_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));

        assert!(matches!(
            app.pending_action,
            Some(PendingAction::EnableAutoMerge(_))
        ));
    }

    #[test]
    fn merge_popup_enter_chooses_immediate_merge_for_a_legacy_stacked_pr() {
        let mut app = test_app();
        app.pull_requests
            .push(PullRequest::for_test("owner", "repo", 1));
        app.pull_requests[0].is_author = true;
        app.pull_requests[0].stacked_base_ref_name = "parent-branch".to_string();

        app.handle_merge_popup_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));

        assert!(matches!(
            app.pending_action,
            Some(PendingAction::MergePr(_))
        ));
    }

    #[test]
    fn merge_popup_enter_posts_comment_when_auto_merge_is_enabled() {
        let mut app = test_app();
        app.pull_requests
            .push(PullRequest::for_test("owner", "repo", 1));
        app.pull_requests[0].is_author = true;
        app.pull_requests[0].auto_merge_enabled = true;
        app.merge_state.posts_comment = true;
        app.merge_state.target = Some(("owner".to_string(), "repo".to_string(), 1));
        textarea_set(&mut app.merge_state.body, "Thanks!");

        app.handle_merge_popup_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));

        assert!(matches!(
            app.pending_action,
            Some(PendingAction::PostMergeComment)
        ));
    }

    #[test]
    fn merge_popup_posts_comment_for_the_pr_on_the_review_screen() {
        let mut app = test_app();
        app.pull_requests = vec![
            PullRequest::for_test("owner", "repo", 1),
            PullRequest::for_test("owner", "repo", 2),
        ];
        app.pull_requests[1].is_author = true;
        app.pull_requests[1].auto_merge_enabled = true;
        app.selected_index = 0;
        app.screen = Screen::Review(1);
        app.merge_state.posts_comment = true;
        app.merge_state.target = Some(("owner".to_string(), "repo".to_string(), 2));
        textarea_set(&mut app.merge_state.body, "Thanks!");

        assert!(app.merge_posts_comment());
        app.handle_merge_popup_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));

        assert!(matches!(
            app.pending_action,
            Some(PendingAction::PostMergeComment)
        ));
    }

    #[test]
    fn auto_merge_comment_popup_accepts_body_input() {
        let mut app = test_app();
        app.pull_requests
            .push(PullRequest::for_test("owner", "repo", 1));
        app.pull_requests[0].is_author = true;
        app.pull_requests[0].auto_merge_enabled = true;
        app.merge_state.posts_comment = true;
        app.merge_state.target = Some(("owner".to_string(), "repo".to_string(), 1));

        app.handle_merge_popup_key(KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE));

        assert_eq!(app.merge_state.focus, MergeFocus::Body);
        assert_eq!(textarea_text(&app.merge_state.body), "x");
        assert!(app.pending_action.is_none());
    }

    #[test]
    fn auto_merge_comment_popup_rejects_an_empty_body() {
        let mut app = test_app();
        app.pull_requests
            .push(PullRequest::for_test("owner", "repo", 1));
        app.pull_requests[0].is_author = true;
        app.pull_requests[0].auto_merge_enabled = true;
        app.merge_state.posts_comment = true;
        app.merge_state.target = Some(("owner".to_string(), "repo".to_string(), 1));

        app.handle_merge_popup_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));

        assert!(app.pending_action.is_none());
        assert_eq!(
            app.flash_message
                .as_ref()
                .map(|(message, _)| message.as_str()),
            Some("Comment cannot be empty")
        );
    }

    #[test]
    fn auto_merge_comment_popup_keeps_its_meaning_after_pr_state_changes() {
        let mut app = test_app();
        let mut pr = PullRequest::for_test("owner", "repo", 1);
        pr.is_author = true;
        pr.auto_merge_enabled = true;
        app.pull_requests = vec![pr];
        app.merge_state.posts_comment = true;
        app.merge_state.target = Some(("owner".to_string(), "repo".to_string(), 1));
        textarea_set(&mut app.merge_state.body, "Thanks!");

        app.pull_requests[0].auto_merge_enabled = false;
        app.handle_merge_popup_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));

        assert!(app.merge_posts_comment());
        assert!(matches!(
            app.pending_action,
            Some(PendingAction::PostMergeComment)
        ));
    }

    /// A single long paragraph is many rows on screen, so Down has to walk
    /// those rows instead of leaving the line entirely.
    #[test]
    fn arrow_keys_move_by_wrapped_rows_inside_one_long_line() {
        let mut app = test_app();
        let width = app.text_input_width();
        let long = "word ".repeat(width);
        textarea_set(&mut app.merge_state.body, &long);
        app.merge_state
            .body
            .move_cursor(ratatui_textarea::CursorMove::Jump(0, 0));

        app.handle_merge_popup_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));

        let ratatui_textarea::DataCursor(row, col) = app.merge_state.body.cursor();
        assert_eq!(row, 0, "Down left the only logical line");
        assert!(col > 0, "Down did not advance to the next wrapped row");
    }

    #[test]
    fn merge_popup_offers_an_external_editor() {
        let mut app = test_app();

        app.handle_merge_popup_key(KeyEvent::new(KeyCode::Char('e'), KeyModifiers::ALT));

        assert!(app.launch_editor);
        assert_eq!(
            textarea_text(&app.merge_state.body),
            "",
            "Alt+E typed an e as well"
        );
    }

    #[test]
    fn end_stops_at_the_end_of_the_wrapped_row_not_the_logical_line() {
        let mut app = test_app();
        let width = app.text_input_width();
        let long = "word ".repeat(width);
        textarea_set(&mut app.merge_state.body, &long);
        app.merge_state
            .body
            .move_cursor(ratatui_textarea::CursorMove::Jump(0, 0));

        app.handle_merge_popup_key(KeyEvent::new(KeyCode::End, KeyModifiers::NONE));

        let ratatui_textarea::DataCursor(_, col) = app.merge_state.body.cursor();
        assert!(col > 0 && col < long.chars().count(), "End jumped to {col}");
    }

    #[test]
    fn handle_merge_popup_key_keeps_arrow_navigation_inside_body() {
        let mut app = test_app();
        textarea_set(&mut app.merge_state.body, "first\nsecond");

        app.handle_merge_popup_key(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE));

        assert_eq!(app.merge_state.focus, MergeFocus::Body);
    }

    #[test]
    fn handle_commit_selector_key_selects_uncommitted_in_local_mode() {
        let mut app = review_test_app();
        app.commit_selector_open = true;
        app.commit_selector_index = 1;

        app.handle_commit_selector_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));

        assert_eq!(app.commit_range, CommitRange::Uncommitted);
        assert!(matches!(
            app.pending_action,
            Some(PendingAction::LocalReload)
        ));
        assert_eq!(
            app.local_diff_mode,
            crate::local::LocalDiffMode::Uncommitted
        );
    }

    #[test]
    fn handle_commit_selector_key_selects_base_diff_in_local_mode() {
        let mut app = review_test_app();
        app.local_diff_mode = crate::local::LocalDiffMode::Uncommitted;
        app.commit_selector_open = true;
        app.commit_selector_index = 0;

        app.handle_commit_selector_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));

        assert_eq!(app.local_diff_mode, crate::local::LocalDiffMode::MainBranch);
        assert_eq!(app.commit_range, CommitRange::All);
        assert!(matches!(
            app.pending_action,
            Some(PendingAction::LocalReload)
        ));
    }

    #[test]
    fn handle_line_commit_popup_enter_filters_to_commit() {
        let mut app = review_test_app();
        app.line_commit_popup_open = true;
        app.line_commit = Some(app.pr_commits[0].clone());

        app.handle_line_commit_popup_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));

        assert!(!app.line_commit_popup_open);
        assert_eq!(app.commit_range, CommitRange::Single(0));
        assert!(matches!(
            app.pending_action,
            Some(PendingAction::FetchCommitDiff)
        ));
    }

    #[test]
    fn handle_line_commit_popup_esc_closes() {
        let mut app = review_test_app();
        app.line_commit_popup_open = true;
        app.line_commit = Some(app.pr_commits[0].clone());

        app.handle_line_commit_popup_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));

        assert!(!app.line_commit_popup_open);
        assert!(app.line_commit.is_none());
    }

    fn official_stack_pr(number: u64, stack_number: u64, stack_position: u64) -> PullRequest {
        let mut pr = PullRequest::for_test("owner", "repo", number);
        pr.is_author = true;
        pr.stack_number = Some(stack_number);
        pr.stack_position = Some(stack_position);
        pr
    }

    #[test]
    fn merge_popup_alt_s_toggles_stack_scope_and_merges_stack_top() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        app.pull_requests = vec![official_stack_pr(11, 100, 1), official_stack_pr(12, 100, 2)];
        app.open_merge_popup_for_index(0, false, false);

        assert_eq!(app.merge_popup_title(), " Merge ");
        app.handle_merge_popup_key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::ALT));
        assert_eq!(app.merge_popup_title(), " Merge Stack ");
        assert_eq!(textarea_text(&app.merge_state.body), "");

        app.handle_merge_popup_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));

        match app.pending_action {
            Some(PendingAction::EnableAutoMerge(ref req)) => {
                assert_eq!(req.key.2, 12);
                assert_eq!(req.stack_number, Some(100));
            }
            _ => panic!("expected EnableAutoMerge for stack top #12"),
        }
        assert!(!app.merge_state.open);
    }

    #[test]
    fn merge_popup_tab_and_space_select_scope_chip_before_submit() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        app.pull_requests = vec![official_stack_pr(11, 100, 1), official_stack_pr(12, 100, 2)];
        app.open_merge_popup_for_index(0, false, false);
        textarea_set(&mut app.merge_state.body, "Ship it");

        app.handle_merge_popup_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE));
        assert_eq!(app.merge_state.focus, MergeFocus::ScopeSingle);
        app.handle_merge_popup_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE));
        assert_eq!(app.merge_state.focus, MergeFocus::ScopeStack);
        app.handle_merge_popup_key(KeyEvent::new(KeyCode::Char(' '), KeyModifiers::NONE));
        assert_eq!(app.merge_popup_title(), " Merge Stack ");
        assert!(app.merge_state.open);

        app.handle_merge_popup_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE));
        assert_eq!(app.merge_state.focus, MergeFocus::MethodSquash);
        app.handle_merge_popup_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE));
        assert_eq!(app.merge_state.focus, MergeFocus::MethodMerge);
        app.handle_merge_popup_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));

        match app.pending_action {
            Some(PendingAction::EnableAutoMerge(ref req)) => {
                assert_eq!(req.key.2, 12);
                assert_eq!(req.method, MergeMethod::Merge);
                assert_eq!(req.stack_number, Some(100));
            }
            _ => panic!("expected EnableAutoMerge with Merge method for #12"),
        }
    }

    #[test]
    fn batch_merge_submit_queues_collapsed_targets_and_clears_marks() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        let mut plain = PullRequest::for_test("owner", "repo", 20);
        plain.is_author = true;
        app.pull_requests = vec![
            official_stack_pr(11, 100, 1),
            official_stack_pr(12, 100, 2),
            plain,
        ];
        app.marked_prs = [0, 1, 2].into_iter().collect();
        app.open_merge_popup_for_marked_prs();

        app.handle_merge_popup_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));

        assert!(!app.merge_state.open);
        assert!(app.marked_prs.is_empty());
        match app.pending_action {
            Some(PendingAction::EnableAutoMerge(ref req)) => assert_eq!(req.key.2, 12),
            _ => panic!("expected first batch merge to target #12"),
        }
        assert_eq!(app.queued_github_mutations.len(), 1);
        match app.queued_github_mutations.front() {
            Some(PendingAction::EnableAutoMerge(req)) => assert_eq!(req.key.2, 20),
            _ => panic!("expected queued batch merge to target #20"),
        }
    }

    #[test]
    fn batch_merge_esc_preserves_marked_prs() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        app.pull_requests = vec![official_stack_pr(11, 100, 1), official_stack_pr(12, 100, 2)];
        app.marked_prs = [0, 1].into_iter().collect();
        app.open_merge_popup_for_marked_prs();

        app.handle_merge_popup_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));

        assert!(!app.merge_state.open);
        assert_eq!(app.marked_prs.len(), 2);
        assert!(app.pending_action.is_none());
    }

    #[test]
    fn merge_popup_enter_enables_auto_merge_for_other_authors_pr() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        let mut pr = PullRequest::for_test("owner", "repo", 42);
        pr.is_author = false;
        pr.author = "dependabot[bot]".to_string();
        app.pull_requests = vec![pr];
        app.open_merge_popup_for_index(0, false, false);

        assert!(app.merge_state.open);
        app.handle_merge_popup_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));

        match app.pending_action {
            Some(PendingAction::EnableAutoMerge(ref req)) => assert_eq!(req.key.2, 42),
            _ => panic!("expected EnableAutoMerge for #42"),
        }
        assert!(!app.merge_state.open);
    }
}
