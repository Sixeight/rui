use super::*;
use crossterm::event::{KeyCode, KeyEvent};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ListAction {
    ClearRequest,
    Approve,
    EditLabels,
    MoveToSection,
    DetachBackgroundAgent,
    StopBackgroundAgent,
    RerunFailedCi,
    RerequestReviewers,
    UpdateBranch,
    MarkReady,
    ConvertToDraft,
    Merge,
    MergeStack,
    DisableAutoMerge,
    ClosePr,
}

impl ListAction {
    fn supports_multiple(self) -> bool {
        matches!(
            self,
            Self::MoveToSection
                | Self::ClearRequest
                | Self::RerunFailedCi
                | Self::RerequestReviewers
                | Self::UpdateBranch
                | Self::MarkReady
                | Self::ConvertToDraft
                | Self::Merge
                | Self::DisableAutoMerge
        )
    }

    fn label(self, pr: &PullRequest) -> &'static str {
        match self {
            Self::ClearRequest => "Clear request",
            Self::Approve => "Approve PR",
            Self::EditLabels => "Edit labels",
            Self::MoveToSection => "Move to section",
            Self::DetachBackgroundAgent => "Detach Agent to background",
            Self::StopBackgroundAgent => "Stop background Agent",
            Self::RerunFailedCi => "Rerun failed CI",
            Self::RerequestReviewers => "Re-request reviewers",
            Self::UpdateBranch => "Update branch from base",
            Self::MarkReady => "Mark ready for review",
            Self::ConvertToDraft => "Convert to draft",
            Self::Merge if pr.auto_merge_enabled => "Post comment",
            Self::Merge => "Merge / enable auto-merge",
            Self::MergeStack => "Merge stack / enable auto-merge",
            Self::DisableAutoMerge => "Disable Auto Merge",
            // Spelled out because the branch deletion is not undoable, and
            // kept last so it does not sit next to Convert to draft.
            Self::ClosePr => "Close PR (delete branch)",
        }
    }
}

impl App {
    pub(super) fn open_pr_action_popup(&mut self) {
        if self.available_list_actions().is_empty() {
            return;
        }
        self.list_action_popup = true;
        self.list_action_popup_index = 0;
        self.list_action_search.clear();
        self.list_action_searching = false;
    }

    fn list_actions_for(&self, pr: &PullRequest) -> Vec<ListAction> {
        let in_review = matches!(self.screen, Screen::Review(_));
        let mut actions = Vec::new();
        if self.pr_request(pr).is_some() {
            actions.push(ListAction::ClearRequest);
        }
        if in_review && !pr.is_author && pr.state == crate::types::PrState::Open {
            actions.push(ListAction::Approve);
        }
        if self.background_agent_available(pr) {
            if self.background_agent_in_window(pr) {
                actions.push(ListAction::DetachBackgroundAgent);
            }
            actions.push(ListAction::StopBackgroundAgent);
        }
        let can_move = !in_review
            && !self.show_pr_history
            && pr.state == crate::types::PrState::Open
            && self.repo_in_scope(&pr.owner, &pr.repo);
        if pr.state != crate::types::PrState::Open {
            if !self.local_mode {
                actions.push(ListAction::EditLabels);
            }
            return actions;
        }
        if pr.is_author {
            if pr.check_runs.iter().any(|run| {
                run.state == crate::types::ChecksState::Failure
                    && run.details_url.contains("/actions/runs/")
            }) {
                actions.push(ListAction::RerunFailedCi);
            }
            if pr.reviewers.iter().any(|reviewer| !reviewer.is_bot) {
                actions.push(ListAction::RerequestReviewers);
            }
            if matches!(pr.merge_state_status.as_deref(), Some("BEHIND")) && !pr.head_oid.is_empty()
            {
                actions.push(ListAction::UpdateBranch);
            }
        }
        if pr.draft {
            actions.push(ListAction::MarkReady);
        } else {
            actions.push(ListAction::ConvertToDraft);
        }
        if !pr.draft {
            actions.push(ListAction::Merge);
        }
        if pr.auto_merge_enabled {
            actions.push(ListAction::DisableAutoMerge);
        }
        if !self.local_mode {
            actions.push(ListAction::EditLabels);
        }
        if can_move {
            actions.push(ListAction::MoveToSection);
        }
        if pr.is_author {
            actions.push(ListAction::ClosePr);
        }
        actions
    }

    fn list_actions_for_index(&self, index: usize) -> Vec<ListAction> {
        let pr = &self.pull_requests[index];
        let mut actions = self.list_actions_for(pr);
        if pr.state == crate::types::PrState::Open
            && !pr.draft
            && !pr.conflicting
            && super::key_list::stack_merge_top_index(index, &self.pull_requests).is_some()
        {
            if let Some(pos) = actions
                .iter()
                .position(|action| *action == ListAction::Merge)
            {
                actions.insert(pos + 1, ListAction::MergeStack);
            } else {
                actions.push(ListAction::MergeStack);
            }
        }
        actions
    }

    fn marked_merge_is_available(&self, targets: &[usize]) -> bool {
        if targets.iter().any(|&index| {
            super::key_list::merge_popup_block_reason(&self.pull_requests[index]).is_some()
        }) {
            return false;
        }
        let collapsed = crate::types::collapse_official_stack_targets(targets, &self.pull_requests);
        !collapsed.is_empty()
            && collapsed.iter().all(|&index| {
                let pr = &self.pull_requests[index];
                !pr.auto_merge_enabled && super::key_list::merge_pending_action(pr).is_ok()
            })
    }

    fn list_action_targets(&self) -> Vec<usize> {
        if let Screen::Review(index) = self.screen {
            return self
                .pull_requests
                .get(index)
                .map(|_| vec![index])
                .unwrap_or_default();
        }
        if self.focused_pr_group.is_some() {
            return Vec::new();
        }
        if self.marked_prs.is_empty() {
            return self
                .pull_requests
                .get(self.selected_index)
                .map(|_| vec![self.selected_index])
                .unwrap_or_default();
        }
        let mut indices: Vec<_> = self
            .marked_prs
            .iter()
            .copied()
            .filter(|index| *index < self.pull_requests.len())
            .collect();
        indices.sort_unstable();
        indices
    }

    fn list_actions_for_targets(&self) -> Vec<ListAction> {
        let targets = self.list_action_targets();
        let Some(&first) = targets.first() else {
            return Vec::new();
        };
        let mut actions = self.list_actions_for_index(first);
        if matches!(self.screen, Screen::List) && !self.marked_prs.is_empty() {
            actions.retain(|action| action.supports_multiple());
            for &index in &targets[1..] {
                let available = self.list_actions_for(&self.pull_requests[index]);
                actions.retain(|action| available.contains(action));
            }
            if targets.len() > 1 && !self.marked_merge_is_available(&targets) {
                actions.retain(|action| *action != ListAction::Merge);
            }
        }
        actions
    }

    pub(crate) fn list_action_target_summary(&self) -> Option<String> {
        let targets = self.list_action_targets();
        if targets.is_empty() {
            return None;
        }
        if matches!(self.screen, Screen::List) && !self.marked_prs.is_empty() && targets.len() > 1 {
            return Some(format!("{} PRs selected", targets.len()));
        }
        let pr = self.pull_requests.get(targets[0])?;
        Some(format!("#{} — {}", pr.number, pr.title))
    }

    pub(crate) fn available_list_actions(&self) -> Vec<&'static str> {
        let targets = self.list_action_targets();
        let Some(&first) = targets.first() else {
            return Vec::new();
        };
        let multiple =
            matches!(self.screen, Screen::List) && !self.marked_prs.is_empty() && targets.len() > 1;
        self.list_actions_for_targets()
            .into_iter()
            .map(|action| {
                if multiple && action == ListAction::Merge {
                    "Merge / enable auto-merge"
                } else {
                    action.label(&self.pull_requests[first])
                }
            })
            .collect()
    }

    pub(crate) fn list_action_popup(&self) -> bool {
        self.list_action_popup
    }

    pub(crate) fn list_action_popup_index(&self) -> usize {
        self.list_action_popup_index
    }

    pub(crate) fn list_action_search(&self) -> &str {
        &self.list_action_search
    }

    pub(crate) fn list_action_searching(&self) -> bool {
        self.list_action_searching
    }

    pub(crate) fn list_action_visible_indices(&self) -> Vec<usize> {
        let query = self.list_action_search.to_lowercase();
        self.available_list_actions()
            .iter()
            .enumerate()
            .filter(|(_, label)| label.to_lowercase().contains(&query))
            .map(|(index, _)| index)
            .collect()
    }

    pub(super) fn handle_list_action_popup_key(&mut self, key: KeyEvent) {
        let actions = self.list_actions_for_targets();
        let visible_indices = self.list_action_visible_indices();
        if self.list_action_searching {
            match key.code {
                KeyCode::Esc => self.list_action_popup = false,
                KeyCode::Tab => self.list_action_searching = false,
                KeyCode::Up | KeyCode::Down | KeyCode::Enter => {}
                KeyCode::Backspace => {
                    self.list_action_search.pop();
                    self.list_action_popup_index = 0;
                }
                KeyCode::Char(character)
                    if !key.modifiers.intersects(
                        crossterm::event::KeyModifiers::CONTROL
                            | crossterm::event::KeyModifiers::ALT,
                    ) =>
                {
                    self.list_action_search.push(character);
                    self.list_action_popup_index = 0;
                }
                _ => {}
            }
            if !matches!(key.code, KeyCode::Up | KeyCode::Down | KeyCode::Enter) {
                return;
            }
        }
        if let Some(index) =
            self.popup_list_target(key, self.list_action_popup_index, visible_indices.len())
        {
            self.list_action_popup_index = index;
            return;
        }
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => self.list_action_popup = false,
            KeyCode::Char('/') => self.list_action_searching = true,
            KeyCode::Enter => {
                if let Some(action) = visible_indices
                    .get(self.list_action_popup_index)
                    .and_then(|index| actions.get(*index))
                    .copied()
                {
                    self.list_action_popup = false;
                    self.run_list_action(action);
                }
            }
            _ => {}
        }
    }

    fn run_list_action(&mut self, action: ListAction) {
        let targets = self.list_action_targets();
        let batch_marked = matches!(self.screen, Screen::List) && !self.marked_prs.is_empty();
        let single_index = match self.screen {
            Screen::Review(index) => index,
            Screen::List => self.selected_index,
        };
        if action == ListAction::Approve {
            self.open_approve_popup();
            return;
        }
        if action == ListAction::ClearRequest {
            self.clear_requests_for(&targets);
            if batch_marked {
                self.marked_prs.clear();
            }
            self.clamp_selection();
            return;
        }
        if action == ListAction::EditLabels {
            self.open_label_editor_for_current_pr();
            return;
        }
        if action == ListAction::MoveToSection {
            if self.list_actions_for_targets().contains(&action) {
                self.open_section_move(
                    targets
                        .into_iter()
                        .map(|index| self.pr_store_key(&self.pull_requests[index]))
                        .collect(),
                    None,
                );
            }
            return;
        }
        if matches!(action, ListAction::MarkReady | ListAction::ConvertToDraft) {
            if batch_marked {
                if self.list_actions_for_targets().contains(&action) {
                    self.open_draft_confirm_for_marked_prs();
                }
            } else {
                self.open_draft_confirm_for_index(single_index, false);
            }
            return;
        }
        if action == ListAction::Merge {
            if batch_marked {
                if self.list_actions_for_targets().contains(&action) {
                    self.open_merge_popup_for_marked_prs();
                }
            } else {
                self.open_merge_popup_for_index(single_index, false, false);
            }
            return;
        }
        if action == ListAction::MergeStack {
            if self.list_actions_for_targets().contains(&action) {
                self.open_merge_popup_for_index(single_index, true, false);
            }
            return;
        }
        if batch_marked {
            if !self.list_actions_for_targets().contains(&action) {
                return;
            }
            let pending = self.pending_action.take();
            for index in targets {
                let pr = self.pull_requests[index].clone();
                self.run_list_action_for(action, pr);
                if let Some(pending) = self.pending_action.take() {
                    self.queued_github_mutations.push_back(pending);
                }
            }
            self.pending_action = pending;
            self.release_queued_github_mutation();
            self.marked_prs.clear();
        } else if let Some(pr) = self.pull_requests.get(single_index).cloned() {
            self.run_list_action_for(action, pr);
        }
    }

    fn run_list_action_for(&mut self, action: ListAction, pr: PullRequest) {
        match action {
            ListAction::ClearRequest
            | ListAction::Approve
            | ListAction::EditLabels
            | ListAction::MoveToSection
            | ListAction::MarkReady
            | ListAction::ConvertToDraft
            | ListAction::Merge
            | ListAction::MergeStack => {}
            ListAction::DetachBackgroundAgent => self.request_background_agent_detach(),
            ListAction::StopBackgroundAgent => self.request_background_agent_stop(),
            ListAction::RerunFailedCi => {
                let details_urls = pr
                    .check_runs
                    .iter()
                    .filter(|run| {
                        run.state == crate::types::ChecksState::Failure
                            && run.details_url.contains("/actions/runs/")
                    })
                    .map(|run| run.details_url.clone())
                    .collect();
                self.pending_action = Some(PendingAction::RerunCi {
                    owner: pr.owner,
                    repo: pr.repo,
                    details_urls,
                    failed_only: true,
                });
            }
            ListAction::RerequestReviewers => {
                let (reviewers, team_reviewers) = pr.rerequest_targets();
                self.pending_action = Some(PendingAction::RequestReviewers {
                    owner: pr.owner,
                    repo: pr.repo,
                    number: pr.number,
                    reviewers,
                    team_reviewers,
                });
            }
            ListAction::UpdateBranch => {
                self.pending_action = Some(PendingAction::UpdateBranch {
                    owner: pr.owner,
                    repo: pr.repo,
                    number: pr.number,
                    expected_head_sha: pr.head_oid,
                });
            }
            ListAction::DisableAutoMerge => {
                self.pending_action = Some(PendingAction::DisableAutoMerge {
                    key: (pr.owner, pr.repo, pr.number),
                });
            }
            ListAction::ClosePr => self.open_close_confirm_for_current_pr(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::KeyModifiers;

    fn action_search_app() -> App {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".into(),
            repo: "repo".into(),
        });
        let mut pr = PullRequest::for_test("owner", "repo", 1);
        pr.is_author = true;
        app.pull_requests = vec![pr];
        app.handle_key_list(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE));
        app
    }

    fn marked_action_app() -> App {
        let mut app = action_search_app();
        let mut second = app.pull_requests[0].clone();
        second.number = 2;
        app.pull_requests.push(second);
        app.pull_requests
            .push(PullRequest::for_test("other", "repo", 3));
        app.marked_prs = [1, 0].into_iter().collect();
        app.selected_index = 2;
        for pr in &mut app.pull_requests[..2] {
            pr.auto_merge_enabled = true;
            pr.merge_state_status = Some("BEHIND".into());
            pr.head_oid = format!("head-{}", pr.number);
            pr.reviewers.push(crate::types::ReviewerInfo {
                login: "reviewer".into(),
                state: crate::types::ReviewerState::Pending,
                is_bot: false,
                is_team: false,
            });
        }
        app
    }

    #[test]
    fn marked_actions_show_only_common_batch_actions_without_cursor_pr() {
        let mut app = marked_action_app();
        assert_eq!(
            app.available_list_actions(),
            vec![
                "Re-request reviewers",
                "Update branch from base",
                "Convert to draft",
                "Disable Auto Merge",
                "Move to section",
            ]
        );
        app.pull_requests[1].auto_merge_enabled = false;
        assert!(!app.available_list_actions().contains(&"Disable Auto Merge"));
        app.pull_requests[1].is_author = false;
        assert_eq!(
            app.available_list_actions(),
            vec!["Convert to draft", "Move to section"]
        );
    }

    #[test]
    fn marked_actions_search_enqueues_each_pr_and_preserves_cursor() {
        for (query, expected) in [
            ("reviewers", "request_reviewers"),
            ("update branch", "update_branch"),
            ("disable", "disable_auto_merge"),
        ] {
            let mut app = marked_action_app();
            type_action_search(&mut app, query);
            app.handle_list_action_popup_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
            let action = app.pending_action.as_ref().expect("first PR action");
            assert_eq!(action.telemetry_name(), expected);
            assert_eq!(app.queued_github_mutations.len(), 1);
            let actions = std::iter::once(action).chain(app.queued_github_mutations.iter());
            let numbers: Vec<u64> = actions
                .map(|action| match action {
                    PendingAction::RequestReviewers { number, .. }
                    | PendingAction::UpdateBranch { number, .. } => *number,
                    PendingAction::DisableAutoMerge { key } => key.2,
                    _ => panic!("unexpected action"),
                })
                .collect();
            assert_eq!(numbers, vec![1, 2]);
            assert_eq!(app.selected_index, 2);
            assert!(app.marked_prs.is_empty());
            assert!(!app.list_action_popup);
        }
    }

    #[test]
    fn marked_actions_rerun_ci_keeps_each_repository_and_urls() {
        let mut app = marked_action_app();
        app.pull_requests[1].repo = "another".into();
        for pr in &mut app.pull_requests[..2] {
            pr.check_runs.push(crate::types::CheckRun {
                name: "test".into(),
                state: crate::types::ChecksState::Failure,
                status: String::new(),
                details_url: format!(
                    "https://github.com/owner/{}/actions/runs/{}",
                    pr.repo, pr.number
                ),
                conclusion: "failure".into(),
                started_at: None,
                completed_at: None,
                output_summary: String::new(),
            });
        }
        type_action_search(&mut app, "rerun");
        app.handle_list_action_popup_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        for (action, repo, number) in [
            (app.pending_action.as_ref().unwrap(), "repo", 1),
            (app.queued_github_mutations.front().unwrap(), "another", 2),
        ] {
            match action {
                PendingAction::RerunCi {
                    repo: actual,
                    details_urls,
                    failed_only,
                    ..
                } => {
                    assert_eq!(actual, repo);
                    assert_eq!(
                        details_urls,
                        &[format!(
                            "https://github.com/owner/{repo}/actions/runs/{number}"
                        )]
                    );
                    assert!(*failed_only);
                }
                _ => panic!("expected CI rerun"),
            }
        }
    }

    #[test]
    fn marked_actions_keep_existing_pending_action_and_queue_order() {
        let mut app = marked_action_app();
        app.pending_action = Some(PendingAction::RefreshPrList);
        app.queued_github_mutations
            .push_back(PendingAction::DisableAutoMerge {
                key: ("existing".into(), "repo".into(), 9),
            });
        app.run_list_action(ListAction::DisableAutoMerge);
        assert!(matches!(
            app.pending_action,
            Some(PendingAction::RefreshPrList)
        ));
        let numbers: Vec<_> = app
            .queued_github_mutations
            .iter()
            .map(|action| match action {
                PendingAction::DisableAutoMerge { key } => key.2,
                _ => panic!("expected disable auto merge"),
            })
            .collect();
        assert_eq!(numbers, vec![9, 1, 2]);
    }

    #[test]
    fn unseen_changes_add_no_list_action() {
        let mut app = marked_action_app();
        for pr in &mut app.pull_requests {
            app.inbox_store.observe(pr);
            pr.comment_count += 1;
        }
        assert!(
            !app.available_list_actions()
                .contains(&"Mark changes as seen")
        );
    }

    #[test]
    fn marked_actions_do_not_fall_back_to_cursor_for_stale_marks() {
        let mut app = action_search_app();
        app.marked_prs.insert(99);
        assert!(app.available_list_actions().is_empty());
        app.run_list_action(ListAction::MarkReady);
        app.run_list_action(ListAction::ConvertToDraft);
        assert!(!app.draft_confirm);
    }

    fn type_action_search(app: &mut App, query: &str) {
        for character in std::iter::once('/').chain(query.chars()) {
            app.handle_list_action_popup_key(KeyEvent::new(
                KeyCode::Char(character),
                KeyModifiers::NONE,
            ));
        }
    }

    #[test]
    fn action_search_enter_runs_matching_action() {
        let mut app = action_search_app();
        type_action_search(&mut app, "CLOSE");
        app.handle_list_action_popup_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(app.list_action_search(), "CLOSE");
        assert!(app.close_confirm);
        assert!(!app.draft_confirm);
        assert!(!app.list_action_popup);
    }

    #[test]
    fn action_search_empty_results_do_not_execute() {
        let mut app = action_search_app();
        type_action_search(&mut app, "zzzz");
        app.handle_list_action_popup_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(app.list_action_popup);
        assert!(!app.draft_confirm);
        assert!(!app.close_confirm);
    }

    #[test]
    fn action_search_backspace_and_reopening_reset_selection() {
        let mut app = action_search_app();
        type_action_search(&mut app, "x");
        app.handle_list_action_popup_key(KeyEvent::new(KeyCode::Backspace, KeyModifiers::NONE));
        app.handle_list_action_popup_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        assert_eq!(app.list_action_popup_index, 1);
        type_action_search(&mut app, "close");
        app.handle_list_action_popup_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        app.handle_key_list(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE));
        assert_eq!(app.list_action_search(), "");
        assert!(!app.list_action_searching());
        app.handle_list_action_popup_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(app.draft_confirm);
    }

    #[test]
    fn action_search_navigation_and_tab_run_filtered_selection() {
        let mut app = action_search_app();
        app.pull_requests[0].auto_merge_enabled = true;
        type_action_search(&mut app, "to");
        assert_eq!(app.list_action_visible_indices().len(), 3);
        app.handle_list_action_popup_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE));
        app.handle_list_action_popup_key(KeyEvent::new(KeyCode::Char('j'), KeyModifiers::NONE));
        assert_eq!(app.list_action_popup_index, 1);
        app.handle_list_action_popup_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(matches!(
            app.pending_action,
            Some(PendingAction::DisableAutoMerge { .. })
        ));
    }

    #[test]
    fn action_search_owns_global_shortcut_characters() {
        let mut app = action_search_app();
        app.handle_key(KeyEvent::new(KeyCode::Char('/'), KeyModifiers::NONE));
        app.handle_key(KeyEvent::new(KeyCode::Char('Q'), KeyModifiers::NONE));
        app.handle_key(KeyEvent::new(KeyCode::Char('?'), KeyModifiers::NONE));
        assert!(app.running);
        assert!(!app.help_open);
        assert_eq!(app.list_action_search(), "Q?");
    }

    #[test]
    fn action_search_renders_filtered_results_and_empty_state() {
        use ratatui::{Terminal, backend::TestBackend};
        let mut app = action_search_app();
        type_action_search(&mut app, "close");
        for (query, expected) in [
            ("close", "Close PR (delete branch)"),
            ("zzzz", "No matching actions"),
        ] {
            app.list_action_search = query.into();
            let mut terminal = Terminal::new(TestBackend::new(80, 12)).unwrap();
            terminal
                .draw(|frame| crate::ui::list::draw(frame, &app))
                .unwrap();
            let buffer = terminal.backend().buffer();
            let rendered = (0..12)
                .map(|y| {
                    (0..80)
                        .map(|x| buffer.cell((x, y)).unwrap().symbol())
                        .collect::<String>()
                })
                .collect::<Vec<_>>()
                .join("\n");
            assert!(rendered.contains(expected), "{rendered}");
            assert!(!rendered.contains("Convert to draft"), "{rendered}");
            assert!(rendered.contains("Enter run"), "{rendered}");
        }
    }

    #[test]
    fn auto_merge_pr_offers_comment_and_disable_as_separate_actions() {
        let app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        let mut pr = PullRequest::for_test("owner", "repo", 1);
        pr.is_author = true;
        pr.auto_merge_enabled = true;

        let actions = app.list_actions_for(&pr);

        assert!(actions.contains(&ListAction::Merge));
        assert!(actions.contains(&ListAction::DisableAutoMerge));
        assert_eq!(ListAction::Merge.label(&pr), "Post comment");
        assert_eq!(
            ListAction::DisableAutoMerge.label(&pr),
            "Disable Auto Merge"
        );
    }

    #[test]
    fn detach_background_agent_action_appears_only_when_in_window_and_requests_detach() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        let pr = PullRequest::for_test("owner", "repo", 1);
        app.pull_requests = vec![pr];
        let identity = "rui-agent-owner/repo-1".to_string();
        app.available_background_agents.insert(identity.clone());

        assert!(
            !app.available_list_actions()
                .contains(&"Detach Agent to background")
        );
        assert!(
            app.available_list_actions()
                .contains(&"Stop background Agent")
        );

        app.window_attached_background_agents
            .insert(identity.clone());
        let actions = app.available_list_actions();
        let detach_pos = actions
            .iter()
            .position(|label| *label == "Detach Agent to background")
            .expect("detach action should appear");
        let stop_pos = actions
            .iter()
            .position(|label| *label == "Stop background Agent")
            .expect("stop action should appear");
        assert!(detach_pos < stop_pos);

        app.run_list_action(ListAction::DetachBackgroundAgent);
        assert_eq!(
            app.detach_background_agent.as_deref(),
            Some(identity.as_str())
        );
        assert!(app.background_agent_stop_target.is_none());
    }

    #[test]
    fn disable_auto_merge_action_enqueues_only_the_disable() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        let mut pr = PullRequest::for_test("owner", "repo", 1);
        pr.is_author = true;
        pr.auto_merge_enabled = true;
        app.pull_requests = vec![pr];

        app.run_list_action(ListAction::DisableAutoMerge);

        assert!(matches!(
            app.pending_action,
            Some(PendingAction::DisableAutoMerge { key: (_, _, 1) })
        ));
        assert!(!app.merge_popup);
    }

    /// Team slugs must travel in `team_reviewers`, not `reviewers` — a slug in
    /// the users field 422s the whole REST request.
    #[test]
    fn rerequest_action_routes_team_slugs_into_team_reviewers() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        let mut pr = PullRequest::for_test("owner", "repo", 1);
        pr.is_author = true;
        pr.reviewers.push(crate::types::ReviewerInfo {
            login: "frontend".to_string(),
            state: crate::types::ReviewerState::Pending,
            is_bot: false,
            is_team: true,
        });
        app.pull_requests = vec![pr];
        app.selected_index = 0;

        app.run_list_action(ListAction::RerequestReviewers);

        match app.pending_action {
            Some(PendingAction::RequestReviewers {
                ref reviewers,
                ref team_reviewers,
                ..
            }) => {
                assert!(reviewers.is_empty());
                assert_eq!(team_reviewers, &["frontend".to_string()]);
            }
            _ => panic!("expected RequestReviewers pending action"),
        }
    }

    fn official_stack_pr(number: u64, stack_number: u64, stack_position: u64) -> PullRequest {
        let mut pr = PullRequest::for_test("owner", "repo", number);
        pr.is_author = true;
        pr.stack_number = Some(stack_number);
        pr.stack_position = Some(stack_position);
        pr
    }

    #[test]
    fn merge_stack_action_is_offered_for_non_top_official_stack_pr_only() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        app.pull_requests = vec![official_stack_pr(11, 100, 1), official_stack_pr(12, 100, 2)];

        app.selected_index = 0;
        assert!(
            app.available_list_actions()
                .contains(&"Merge stack / enable auto-merge")
        );

        app.selected_index = 1;
        assert!(
            !app.available_list_actions()
                .contains(&"Merge stack / enable auto-merge")
        );

        app.selected_index = 0;
        app.run_list_action(ListAction::MergeStack);
        assert!(app.merge_popup);
        assert_eq!(
            app.merge_popup_mode,
            Some(MergePopupMode::Single {
                pr: ("owner".into(), "repo".into(), 11),
                stack_top: Some(("owner".into(), "repo".into(), 12)),
                merge_stack: true,
                clear_marks: false,
            })
        );
    }

    #[test]
    fn marked_merge_action_is_offered_for_mergeable_marked_prs_and_opens_popup() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        app.pull_requests = vec![
            official_stack_pr(11, 100, 1),
            official_stack_pr(12, 100, 2),
            {
                let mut pr = PullRequest::for_test("owner", "repo", 20);
                pr.is_author = true;
                pr
            },
        ];
        app.marked_prs = [0, 1, 2].into_iter().collect();

        assert!(
            app.available_list_actions()
                .contains(&"Merge / enable auto-merge")
        );
        assert!(
            !app.available_list_actions()
                .contains(&"Merge stack / enable auto-merge")
        );

        app.run_list_action(ListAction::Merge);
        assert!(app.merge_popup);
        assert_eq!(
            app.merge_popup_mode,
            Some(MergePopupMode::Multiple {
                targets: vec![
                    ("owner".into(), "repo".into(), 12),
                    ("owner".into(), "repo".into(), 20),
                ],
                marked_count: 3,
            })
        );
    }

    #[test]
    fn edit_labels_action_is_offered_for_any_pr_in_list_and_review_and_opens_editor() {
        for (screen, is_author) in [
            (Screen::List, true),
            (Screen::List, false),
            (Screen::Review(0), true),
            (Screen::Review(0), false),
        ] {
            let mut app = App::new_test(crate::local::LocalRepo {
                root: std::path::PathBuf::from("/tmp/repo"),
                owner: "owner".into(),
                repo: "repo".into(),
            });
            let mut pr = PullRequest::for_test("owner", "repo", 5);
            pr.is_author = is_author;
            app.pull_requests = vec![pr];
            app.screen = screen;

            assert!(app.available_list_actions().contains(&"Edit labels"));
            app.open_pr_action_popup();
            type_action_search(&mut app, "label");
            app.handle_list_action_popup_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));

            assert!(!app.list_action_popup);
            assert_eq!(
                app.label_editor().map(|editor| editor.key.clone()),
                Some(("owner".into(), "repo".into(), 5))
            );
        }
    }

    #[test]
    fn other_authors_open_pr_exposes_merge_actions_without_author_only_mutations() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        let mut pr = PullRequest::for_test("owner", "repo", 42);
        pr.is_author = false;
        pr.author = "dependabot[bot]".to_string();
        pr.head_oid = "abc123".to_string();
        pr.merge_state_status = Some("BEHIND".to_string());
        app.pull_requests = vec![pr];

        let actions = app.available_list_actions();
        assert!(actions.contains(&"Merge / enable auto-merge"));
        assert!(actions.contains(&"Convert to draft"));
        assert!(!actions.contains(&"Disable Auto Merge"));
        assert!(!actions.contains(&"Update branch from base"));
        assert!(!actions.contains(&"Close PR (delete branch)"));

        app.pull_requests[0].draft = true;
        let draft_actions = app.available_list_actions();
        assert!(draft_actions.contains(&"Mark ready for review"));
        assert!(!draft_actions.contains(&"Merge / enable auto-merge"));

        app.pull_requests[0].draft = false;
        app.pull_requests[0].auto_merge_enabled = true;
        let auto_actions = app.available_list_actions();
        assert!(auto_actions.contains(&"Post comment"));
        assert!(auto_actions.contains(&"Disable Auto Merge"));
    }

    #[test]
    fn other_authors_official_stack_pr_offers_merge_stack_action() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        let mut first = official_stack_pr(11, 100, 1);
        first.is_author = false;
        first.author = "renovate[bot]".to_string();
        let mut second = official_stack_pr(12, 100, 2);
        second.is_author = false;
        second.author = "renovate[bot]".to_string();
        app.pull_requests = vec![first, second];
        app.selected_index = 0;

        assert!(
            app.available_list_actions()
                .contains(&"Merge stack / enable auto-merge")
        );
    }

    #[test]
    fn marked_mark_ready_action_is_offered_for_marked_draft_prs_and_opens_confirm() {
        let mut app = marked_action_app();
        app.pull_requests[0].draft = true;
        app.pull_requests[1].draft = true;
        app.pull_requests[2].draft = false;

        let actions = app.available_list_actions();
        assert!(actions.contains(&"Mark ready for review"));
        assert!(!actions.contains(&"Convert to draft"));

        type_action_search(&mut app, "mark ready");
        app.handle_list_action_popup_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));

        assert!(!app.list_action_popup);
        assert!(app.draft_confirm);
        assert_eq!(app.marked_prs.len(), 2);

        app.handle_draft_confirm_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));

        assert!(!app.draft_confirm);
        assert!(app.marked_prs.is_empty());
        assert!(matches!(
            app.pending_action,
            Some(PendingAction::ToggleDraft {
                key: (_, _, 1),
                make_draft: false,
            })
        ));
        assert!(matches!(
            app.queued_github_mutations.front(),
            Some(PendingAction::ToggleDraft {
                key: (_, _, 2),
                make_draft: false,
            })
        ));
    }

    #[test]
    fn marked_draft_actions_are_omitted_when_marked_prs_mix_draft_and_ready() {
        let mut app = marked_action_app();
        app.pull_requests[0].draft = true;
        app.pull_requests[1].draft = false;

        let actions = app.available_list_actions();
        assert!(!actions.contains(&"Mark ready for review"));
        assert!(!actions.contains(&"Convert to draft"));
    }
}
