use super::*;
#[cfg(test)]
use crate::types::PrStatePresentation as _;
use crossterm::event::{KeyCode, KeyEvent};

impl App {
    pub(super) fn handle_list_pending_y_key(&mut self, key: KeyEvent) -> bool {
        if self.pending_prefix != Some(PendingPrefix::Yank) {
            return false;
        }

        self.clear_pending_prefix();
        self.flash_message = None;
        if key.code == KeyCode::Char('y') {
            if self.marked_prs.is_empty() {
                if let Some(pr) = self.pull_requests.get(self.selected_index) {
                    let ref_str = format!("{}/{}#{}", pr.owner, pr.repo, pr.number);
                    copy_to_clipboard(&ref_str);
                    self.flash_message = Some((format!("Copied: {ref_str}"), self.tick_count + 25));
                }
            } else {
                let refs: Vec<String> = self
                    .marked_prs
                    .iter()
                    .copied()
                    .collect::<std::collections::BTreeSet<_>>()
                    .into_iter()
                    .filter_map(|i| self.pull_requests.get(i))
                    .map(|pr| format!("{}/{}#{}", pr.owner, pr.repo, pr.number))
                    .collect();
                let text = refs.join("\n");
                let count = refs.len();
                copy_to_clipboard(&text);
                self.marked_prs.clear();
                self.flash_message =
                    Some((format!("Copied {count} PR refs"), self.tick_count + 25));
            }
        }

        true
    }

    pub(super) fn handle_list_pending_f_key(&mut self, key: KeyEvent) -> bool {
        if self.pending_prefix != Some(PendingPrefix::Filter) {
            return false;
        }

        self.clear_pending_prefix();
        self.flash_message = None;
        match key.code {
            KeyCode::Char('a') => {
                crate::telemetry::record_action("open_attention_filter");
                self.attention_filter_popup = true;
                self.attention_filter_popup_index = self.current_attention_filter_index();
            }
            KeyCode::Char('d') => {
                crate::telemetry::record_action("open_draft_filter");
                self.draft_filter_popup = true;
                self.draft_filter_popup_index = self.current_draft_filter_index();
            }
            KeyCode::Char('o') => {
                crate::telemetry::record_action("open_owner_filter");
                self.owner_filter_popup = true;
                self.owner_filter_popup_pending = self.pr_owner_filter.clone();
                self.owner_filter_popup_index = 0;
            }
            KeyCode::Char('c') => {
                crate::telemetry::record_action("open_ci_filter");
                self.ci_filter_popup = true;
                self.ci_filter_popup_pending = self.ci_filter.clone();
                self.ci_filter_popup_index = self.current_ci_filter_index();
            }
            KeyCode::Char('h') if !self.local_mode => {
                crate::telemetry::record_action("toggle_pr_history");
                self.show_pr_history = !self.show_pr_history;
                self.pr_owner_filter =
                    crate::types::PrOwnerFilter::single(crate::types::PrOwnerKind::Mine);
                if self.show_pr_history {
                    self.ci_filter = CiFilter::all();
                    self.draft_filter = DraftFilter::All;
                    self.attention_filter = AttentionFilter::All;
                    if let Some((prs, fetched_at)) = self.stashed_history_pr_list.take() {
                        if self.pr_list_scope != crate::types::PrListScope::Mine
                            && !self.pull_requests.is_empty()
                        {
                            self.stashed_open_pr_list = Some((
                                self.pr_list_scope,
                                std::mem::replace(&mut self.pull_requests, prs),
                                self.pr_list_fetched_at,
                            ));
                        } else {
                            self.pull_requests = prs;
                        }
                        self.pr_list_scope = crate::types::PrListScope::Mine;
                        self.pr_list_fetched_at = fetched_at;
                        self.marked_prs.clear();
                        self.pr_version = self.pr_version.wrapping_add(1);
                    } else if self.pr_list_scope != crate::types::PrListScope::Mine
                        && !self.pull_requests.is_empty()
                    {
                        self.stashed_open_pr_list = Some((
                            self.pr_list_scope,
                            self.pull_requests.clone(),
                            self.pr_list_fetched_at,
                        ));
                    }
                } else {
                    if let Some((scope, prs, fetched_at)) = self.stashed_open_pr_list.take() {
                        if self.pr_list_scope == crate::types::PrListScope::Mine
                            && !self.pull_requests.is_empty()
                        {
                            self.stashed_history_pr_list = Some((
                                std::mem::replace(&mut self.pull_requests, prs),
                                self.pr_list_fetched_at,
                            ));
                        } else {
                            self.pull_requests = prs;
                        }
                        self.pr_list_scope = scope;
                        self.pr_list_fetched_at = fetched_at;
                        self.marked_prs.clear();
                        self.pr_version = self.pr_version.wrapping_add(1);
                    } else if self.pr_list_scope == crate::types::PrListScope::Mine
                        && !self.pull_requests.is_empty()
                    {
                        self.stashed_history_pr_list = Some((
                            std::mem::take(&mut self.pull_requests),
                            self.pr_list_fetched_at,
                        ));
                        self.marked_prs.clear();
                        self.pr_version = self.pr_version.wrapping_add(1);
                    }
                }
                self.clamp_selection();
                self.pending_action = Some(PendingAction::RefreshPrList);
                self.flash_message = Some((
                    if self.show_pr_history {
                        "My PRs: open, merged and closed"
                    } else {
                        "My PRs: open only"
                    }
                    .to_string(),
                    self.tick_count.saturating_add(40),
                ));
            }
            KeyCode::Char('m') => {
                crate::telemetry::record_action("toggle_muted_filter");
                self.hide_muted = !self.hide_muted;
                self.clamp_selection();
                let label = if self.hide_muted {
                    "Hide muted"
                } else {
                    "Show muted"
                };
                self.flash_message = Some((label.to_string(), self.tick_count + 25));
            }
            KeyCode::Char('s') => {
                crate::telemetry::record_action("change_pr_sort");
                self.sort_key = self.sort_key.next();
                self.clamp_selection();
            }
            KeyCode::Char('S') => {
                crate::telemetry::record_action("change_pr_sort_direction");
                self.sort_dir = self.sort_dir.toggle();
                self.clamp_selection();
            }
            _ => {}
        }

        true
    }

    pub(super) fn handle_list_pending_g_key(&mut self, key: KeyEvent) -> bool {
        if self.pending_prefix != Some(PendingPrefix::Jump) {
            return false;
        }

        self.clear_pending_prefix();
        match key.code {
            KeyCode::Char('g') => {
                self.move_pr_list(super::list_nav::ListMove::First);
            }
            KeyCode::Char('G') => {
                self.move_pr_list(super::list_nav::ListMove::Last);
            }
            KeyCode::Char('f') => {
                if self.local_mode
                    || self.worktree_path.is_some()
                    || self.current_pr_has_local_worktree()
                {
                    self.launch_editor_in_worktree = true;
                } else {
                    self.post_checkout_action = Some(PostCheckoutAction::Editor);
                    self.pending_action = Some(PendingAction::LaunchCheckout);
                }
            }
            KeyCode::Char('t') => {
                if self.local_mode
                    || self.worktree_path.is_some()
                    || self.current_pr_has_local_worktree()
                {
                    self.launch_shell_in_worktree = true;
                } else {
                    self.post_checkout_action = Some(PostCheckoutAction::Shell);
                    self.pending_action = Some(PendingAction::LaunchCheckout);
                }
            }
            _ => return false,
        }

        true
    }

    pub(super) fn handle_list_pending_b_key(&mut self, key: KeyEvent) -> bool {
        if self.pending_prefix != Some(PendingPrefix::Agent) {
            return false;
        }

        self.clear_pending_prefix();
        match key.code {
            KeyCode::Char('a') => {
                if !self.attach_background_agent_if_running() {
                    if !self.local_mode {
                        self.request_background_agent();
                    } else if self.local_mode
                        || self.worktree_path.is_some()
                        || self.current_pr_has_local_worktree()
                    {
                        self.launch_agent = true;
                    } else {
                        self.post_checkout_action = Some(PostCheckoutAction::Agent);
                        self.pending_action = Some(PendingAction::LaunchCheckout);
                    }
                }
            }
            KeyCode::Char('w') => {
                if self.attach_background_agent_if_running() {
                    self.background_agent_window_requested = true;
                } else {
                    self.set_flash_message("No background Agent available".into());
                }
            }
            KeyCode::Char('l') => self.open_agent_list(),
            KeyCode::Char('r') => self.toggle_repo_agent(),
            KeyCode::Char('p') => self.request_one_shot_repo_agent(),
            KeyCode::Char('h') => self.open_agent_messages(),
            _ => return false,
        }

        true
    }

    pub(super) fn handle_list_pending_z_key(&mut self, key: KeyEvent) -> bool {
        if self.pending_prefix != Some(PendingPrefix::Fold) {
            return false;
        }

        self.clear_pending_prefix();
        self.flash_message = None;
        match key.code {
            KeyCode::Char('f') => self.toggle_section_fold_at_cursor(),
            KeyCode::Char('M') => self.fold_all_sections(true),
            KeyCode::Char('R') => self.fold_all_sections(false),
            _ => return false,
        }

        true
    }

    pub(super) fn handle_list_popup_key(&mut self, key: KeyEvent) -> bool {
        if self.list_action_popup {
            self.handle_list_action_popup_key(key);
            return true;
        }
        if self.url_input_popup {
            self.handle_url_input_popup_key(key);
            return true;
        }
        if self.draft_filter_popup {
            self.handle_draft_filter_popup_key(key);
            return true;
        }
        if self.owner_filter_popup {
            self.handle_owner_filter_popup_key(key);
            return true;
        }
        if self.ci_filter_popup {
            self.handle_ci_filter_popup_key(key);
            return true;
        }
        if self.attention_filter_popup {
            self.handle_attention_filter_popup_key(key);
            return true;
        }

        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{AttentionFilter, DiffViewMode};
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    #[test]
    fn list_fp_does_not_toggle_diff_layout() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        assert_eq!(app.diff_view_mode, DiffViewMode::Unified);

        app.pending_prefix = Some(PendingPrefix::Filter);
        assert!(
            app.handle_list_pending_f_key(KeyEvent::new(KeyCode::Char('p'), KeyModifiers::NONE))
        );

        // Diff layout is meaningless on List — keep unified.
        assert_eq!(app.diff_view_mode, DiffViewMode::Unified);
        assert!(app.flash_message.is_none());
    }

    #[test]
    fn list_root_p_does_not_toggle_diff_layout() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });

        app.handle_key_list(KeyEvent::new(KeyCode::Char('p'), KeyModifiers::NONE));

        assert_eq!(app.diff_view_mode, DiffViewMode::Unified);
        assert!(app.flash_message.is_none());
    }

    #[test]
    fn list_attention_filter_waits_for_popup_confirmation() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });

        app.pending_prefix = Some(PendingPrefix::Filter);
        app.handle_list_pending_f_key(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE));

        assert_eq!(app.attention_filter, AttentionFilter::All);
        assert!(app.attention_filter_popup);
    }

    #[test]
    fn owner_filter_popup_always_opens_on_default() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        app.pr_owner_filter = crate::types::PrOwnerFilter::single(crate::types::PrOwnerKind::Mine);

        app.pending_prefix = Some(PendingPrefix::Filter);
        app.handle_list_pending_f_key(KeyEvent::new(KeyCode::Char('o'), KeyModifiers::NONE));

        assert_eq!(app.owner_filter_popup_index, 0);
        assert_eq!(app.owner_filter_popup_pending, app.pr_owner_filter);
    }

    #[test]
    fn pr_history_toggle_selects_mine_and_requests_refresh() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        app.pr_owner_filter = crate::types::PrOwnerFilter::all();
        app.pending_prefix = Some(PendingPrefix::Filter);

        app.handle_list_pending_f_key(KeyEvent::new(KeyCode::Char('h'), KeyModifiers::NONE));

        assert_eq!(
            app.pr_owner_filter,
            crate::types::PrOwnerFilter::single(crate::types::PrOwnerKind::Mine)
        );
        assert!(matches!(
            app.pending_action,
            Some(PendingAction::RefreshPrList)
        ));
        assert!(app.show_pr_history);
        assert_eq!(app.requested_pr_list_scope(), PrListScope::Mine);

        app.pr_list_scope = PrListScope::Mine;
        app.pending_action = None;
        app.pending_prefix = Some(PendingPrefix::Filter);
        app.handle_list_pending_f_key(KeyEvent::new(KeyCode::Char('h'), KeyModifiers::NONE));

        assert!(!app.show_pr_history);
        assert_eq!(app.requested_pr_list_scope(), PrListScope::Involved);
        assert!(matches!(
            app.pending_action,
            Some(PendingAction::RefreshPrList)
        ));
    }

    #[test]
    fn pr_history_toggle_swaps_stashed_lists_immediately() {
        let mut app = App::new_test(LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        let mut open_pr = PullRequest::for_test("owner", "repo", 10);
        open_pr.is_author = false;
        let mut merged_pr = PullRequest::for_test("owner", "repo", 20);
        merged_pr.state = crate::types::PrState::Merged;
        merged_pr.is_author = true;

        app.pr_list_scope = PrListScope::Involved;
        app.pull_requests = vec![open_pr.clone()];

        // First toggle into history stashes the open list.
        app.pending_prefix = Some(PendingPrefix::Filter);
        app.handle_list_pending_f_key(KeyEvent::new(KeyCode::Char('h'), KeyModifiers::NONE));
        assert!(app.show_pr_history);

        // Simulate receiving the history list.
        app.pr_list_scope = PrListScope::Mine;
        app.pull_requests = vec![merged_pr.clone()];

        // Toggling back restores the open list immediately without waiting for refresh.
        app.pending_prefix = Some(PendingPrefix::Filter);
        app.handle_list_pending_f_key(KeyEvent::new(KeyCode::Char('h'), KeyModifiers::NONE));
        assert!(!app.show_pr_history);
        assert_eq!(app.pr_list_scope, PrListScope::Involved);
        assert_eq!(
            app.pull_requests
                .iter()
                .map(|pr| pr.number)
                .collect::<Vec<_>>(),
            vec![10]
        );

        // Toggling into history again restores the stashed history list immediately.
        app.pending_prefix = Some(PendingPrefix::Filter);
        app.handle_list_pending_f_key(KeyEvent::new(KeyCode::Char('h'), KeyModifiers::NONE));
        assert!(app.show_pr_history);
        assert_eq!(app.pr_list_scope, PrListScope::Mine);
        assert_eq!(
            app.pull_requests
                .iter()
                .map(|pr| pr.number)
                .collect::<Vec<_>>(),
            vec![20]
        );
    }

    #[test]
    fn pr_history_render_shows_states_and_filter_with_semantic_colors() {
        let mut app = App::new_test(LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        app.pull_requests = [
            crate::types::PrState::Open,
            crate::types::PrState::Merged,
            crate::types::PrState::Closed,
        ]
        .into_iter()
        .enumerate()
        .map(|(index, state)| {
            let mut pr = PullRequest::for_test("owner", "repo", 101 + index as u64);
            pr.state = state;
            pr.is_author = true;
            pr.author = "me".to_string();
            pr.title = [
                "feat: Add search",
                "fix: Handle empty input",
                "docs: Update usage",
            ][index]
                .to_string();
            pr.updated_at = "2026-09-29T01:00:00Z".to_string();
            pr.created_at = pr.updated_at.clone();
            pr
        })
        .collect();
        app.loading = false;
        app.pending_prefix = Some(PendingPrefix::Filter);
        app.handle_list_pending_f_key(KeyEvent::new(KeyCode::Char('h'), KeyModifiers::NONE));
        app.flash_message = None;

        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(130, 18)).unwrap();
        terminal
            .draw(|frame| crate::ui::list::draw(frame, &app))
            .unwrap();
        let buffer = terminal.backend().buffer();
        let lines = (0..18)
            .map(|y| {
                (0..130)
                    .map(|x| buffer.cell((x, y)).unwrap().symbol())
                    .collect::<String>()
            })
            .collect::<Vec<_>>();
        let text = lines.join("\n");
        assert!(text.contains("history: all states"));
        for (state, label) in [
            (crate::types::PrState::Merged, "merged"),
            (crate::types::PrState::Closed, "closed"),
        ] {
            let (x, y) = (0..18)
                .find_map(|y| {
                    (0..124).find_map(|x| {
                        let rendered = (x..x + 6)
                            .map(|x| buffer.cell((x, y)).unwrap().symbol())
                            .collect::<String>();
                        (rendered == label).then_some((x, y))
                    })
                })
                .unwrap();
            assert_eq!(buffer.cell((x, y)).unwrap().fg, state.color());
        }
    }

    #[test]
    fn list_muted_filter_remains_an_immediate_toggle() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        assert!(!app.hide_muted);

        app.pending_prefix = Some(PendingPrefix::Filter);
        app.handle_list_pending_f_key(KeyEvent::new(KeyCode::Char('m'), KeyModifiers::NONE));

        assert!(app.hide_muted);
    }
}
