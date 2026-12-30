use super::*;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ListMove {
    By(isize),
    First,
    Last,
}

impl ListMove {
    pub(super) fn target(self, position: usize, len: usize) -> Option<usize> {
        let last = len.checked_sub(1)?;
        Some(match self {
            ListMove::By(delta) => position.min(last).saturating_add_signed(delta).min(last),
            ListMove::First => 0,
            ListMove::Last => last,
        })
    }
}

impl App {
    /// Maps the movement keys every list shares. `page` is the number of rows the list shows.
    pub(super) fn list_move(&mut self, key: KeyEvent, page: usize) -> Option<ListMove> {
        self.list_move_with_page(key, |_| page)
    }

    /// Maps the movement keys every list shares, computing `page` only for page-scroll keys.
    pub(super) fn list_move_with_page(
        &mut self,
        key: KeyEvent,
        page: impl FnOnce(&Self) -> usize,
    ) -> Option<ListMove> {
        let jump_pending = self.pending_prefix == Some(PendingPrefix::Jump);
        if jump_pending {
            self.clear_pending_prefix();
        }
        let control = key.modifiers.contains(KeyModifiers::CONTROL);
        Some(match key.code {
            KeyCode::Char('j') | KeyCode::Down => ListMove::By(1),
            KeyCode::Char('k') | KeyCode::Up => ListMove::By(-1),
            KeyCode::Char('d') if control => ListMove::By((page(self).max(1) as isize / 2).max(1)),
            KeyCode::Char('u') if control => ListMove::By(-(page(self).max(1) as isize / 2).max(1)),
            KeyCode::Char('f') if control => ListMove::By(page(self).max(1) as isize),
            KeyCode::Char('b') if control => ListMove::By(-(page(self).max(1) as isize)),
            KeyCode::PageDown => ListMove::By(page(self).max(1) as isize),
            KeyCode::PageUp => ListMove::By(-(page(self).max(1) as isize)),
            KeyCode::Char('g') if jump_pending => ListMove::First,
            KeyCode::Char('g') => {
                self.start_prefix(PendingPrefix::Jump);
                ListMove::By(0)
            }
            KeyCode::Char('G') | KeyCode::End => ListMove::Last,
            KeyCode::Home => ListMove::First,
            _ => return None,
        })
    }

    /// Target position for a popup list whose visible rows were recorded while drawing.
    pub(super) fn popup_list_target(
        &mut self,
        key: KeyEvent,
        position: usize,
        len: usize,
    ) -> Option<usize> {
        let movement = self.list_move(key, self.popup_list_rows.get())?;
        Some(movement.target(position, len).unwrap_or(position))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app() -> App {
        App::new_test(LocalRepo {
            root: "/missing/repo".into(),
            owner: "owner".into(),
            repo: "repo".into(),
        })
    }

    fn plain(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn ctrl(c: char) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL)
    }

    const ROWS: usize = 12;

    fn review_app() -> App {
        let mut app = app();
        app.screen = Screen::Review(0);
        app.pull_requests = vec![PullRequest::for_test("owner", "repo", 1)];
        app
    }

    type Open = fn(&mut App);
    type Selected = fn(&App) -> usize;

    fn list_case(overlay: OverlayState) -> Option<(Open, Selected)> {
        use OverlayState as O;
        let case: (Open, Selected) = match overlay {
            O::ListActions => (
                |app| {
                    let mut pr = PullRequest::for_test("owner", "repo", 1);
                    pr.is_author = true;
                    pr.review_state = crate::types::ReviewState::Mine;
                    app.pull_requests = vec![pr];
                    app.list_action_popup = true;
                    assert!(app.available_list_actions().len() > 2);
                },
                |app| app.list_action_popup_index,
            ),
            O::LabelEditor => (
                |app| {
                    let pr = PullRequest::for_test("owner", "repo", 1);
                    app.pull_requests = vec![pr];
                    app.repo_labels_cache.insert(
                        ("owner".into(), "repo".into()),
                        (0..ROWS)
                            .map(|index| crate::types::PrLabel {
                                name: format!("label-{index:02}"),
                                color: None,
                            })
                            .collect(),
                    );
                    app.open_label_editor_for_current_pr();
                },
                |app| {
                    app.label_editor
                        .as_ref()
                        .map_or(usize::MAX, |editor| editor.index)
                },
            ),
            O::Sections => (
                |app| {
                    for index in 0..ROWS {
                        app.pr_groups.create(&format!("section {index}")).unwrap();
                    }
                    app.open_section_manager();
                },
                |app| {
                    app.section_popup
                        .as_ref()
                        .map_or(usize::MAX, |popup| popup.index)
                },
            ),
            O::FetchRemote => (
                |app| {
                    app.fetch_remote_popup = Some(super::fetch_remote::FetchRemotePopup::new(
                        (0..ROWS).map(|index| format!("remote-{index}")).collect(),
                        super::fetch_remote::FetchRemoteContinuation::LaunchCheckout,
                    ));
                },
                |app| {
                    app.fetch_remote_popup
                        .as_ref()
                        .map_or(usize::MAX, |popup| popup.index)
                },
            ),
            O::CommentList => (
                |app| {
                    *app = review_app();
                    let threads = (0..ROWS)
                        .map(|index| crate::types::CommentThread {
                            node_id: format!("{index}"),
                            path: format!("{index}.rs"),
                            line: None,
                            original_line: None,
                            side: "RIGHT".into(),
                            comments: Vec::new(),
                            is_resolved: false,
                            is_outdated: false,
                        })
                        .collect();
                    app.diff_comments = std::sync::Arc::new(std::collections::HashMap::from([(
                        "src".into(),
                        threads,
                    )]));
                    app.comment_list.open = true;
                },
                |app| app.comment_list.index,
            ),
            O::CiPopup => (
                |app| {
                    *app = review_app();
                    app.pull_requests[0].check_runs = (0..ROWS)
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
                    app.ci_popup.open = true;
                },
                |app| app.ci_popup.index,
            ),
            O::ReactionSelector => (
                |app| {
                    *app = review_app();
                    app.reaction_selector_open = true;
                },
                |app| app.reaction_selector_index,
            ),
            O::UrlSelector => (
                |app| {
                    *app = review_app();
                    app.code_nav.url_selector_urls = (0..ROWS)
                        .map(|index| UrlSelectorItem {
                            label: format!("link {index}"),
                            display_value: format!("https://example.com/{index}"),
                            action: UrlSelectorAction::OpenUrl(format!(
                                "https://example.com/{index}"
                            )),
                        })
                        .collect();
                    app.code_nav.url_selector_open = true;
                },
                |app| app.code_nav.url_selector_index,
            ),
            O::DefinitionSelector => (
                |app| {
                    *app = review_app();
                    app.code_nav.definition_selector_items = (0..ROWS)
                        .map(|index| DefinitionCandidate {
                            symbol: "helper".into(),
                            kind: "fn",
                            path: format!("{index}.rs"),
                            new_line: 1,
                            target: DefinitionTarget::Diff(MovedJumpTarget {
                                file_index: 0,
                                diff_idx: 1,
                            }),
                        })
                        .collect();
                    app.code_nav.definition_selector_open = true;
                },
                |app| app.code_nav.definition_selector_index,
            ),
            O::ReferenceSelector => (
                |app| {
                    *app = review_app();
                    app.code_nav.reference_selector_items = (0..ROWS)
                        .map(|index| ReferenceCandidate {
                            symbol: "helper".into(),
                            path: format!("{index}.rs"),
                            new_line: 1,
                            target: MovedJumpTarget {
                                file_index: 0,
                                diff_idx: 1,
                            },
                        })
                        .collect();
                    app.code_nav.reference_selector_open = true;
                },
                |app| app.code_nav.reference_selector_index,
            ),
            O::SymbolOutline => (
                |app| {
                    *app = review_app();
                    app.code_nav.symbol_outline_items = (0..ROWS)
                        .map(|index| rui_core::definition::SymbolOutline {
                            file_index: 0,
                            diff_idx: index,
                            new_line: index as u64 + 1,
                            kind: "fn",
                            name: format!("symbol_{index}"),
                            signature: format!("fn symbol_{index}()"),
                            fan_in: 0,
                        })
                        .collect();
                    app.code_nav.symbol_outline_open = true;
                },
                |app| app.code_nav.symbol_outline_index,
            ),
            O::GlobalSearch => (
                |app| {
                    *app = review_app();
                    app.code_nav.global_search_results = (0..ROWS)
                        .map(|index| (0, index, format!("match {index}")))
                        .collect();
                    app.code_nav.global_search_open = true;
                },
                |app| app.code_nav.global_search_index,
            ),
            O::ReviewSummary => (
                |app| {
                    *app = review_app();
                    app.review.pending_comments = (0..ROWS)
                        .map(|index| crate::types::PendingReviewComment {
                            id: index as u64,
                            path: format!("{index}.rs"),
                            line: Some(1),
                            side: "RIGHT".into(),
                            body: format!("comment {index}"),
                            start_line: None,
                            start_side: None,
                            in_reply_to: None,
                        })
                        .collect();
                    app.review_summary_open = true;
                },
                |app| app.review_summary_selected,
            ),
            O::CommitSelector => (
                |app| {
                    *app = review_app();
                    app.pr_commits = (0..ROWS)
                        .map(|index| PrCommit {
                            sha: format!("{index:040}"),
                            short_sha: format!("{index:07}"),
                            message_headline: format!("commit {index}"),
                            author: "author".into(),
                            committed_at: "2026-03-10T12:34:56Z".into(),
                        })
                        .collect();
                    app.commit_selector_open = true;
                },
                |app| app.commit_selector_index,
            ),
            O::AgentList => (
                |app| {
                    app.agent_list.open = true;
                    app.agent_list.sessions = (0..ROWS)
                        .map(|index| super::super::background_agent::AgentSession {
                            identity: format!("agent-{index}"),
                            cwd: format!("/tmp/agent-{index}").into(),
                            state: "working".into(),
                            started_at: 0,
                            in_window: false,
                        })
                        .collect();
                    app.agent_list.viewport_rows.set(4);
                },
                |app| app.agent_list.selected,
            ),
            O::DiffFilter => (
                |app| {
                    *app = review_app();
                    app.diff_filter_popup = true;
                },
                |app| app.diff_filter_popup_index,
            ),
            O::LanguageFilter => (
                |app| {
                    *app = review_app();
                    app.language_filter_popup_options = std::iter::once(None)
                        .chain((0..ROWS).map(|index| Some(format!("lang{index}"))))
                        .collect();
                    app.language_filter_popup = true;
                },
                |app| app.language_filter_popup_index,
            ),
            O::DraftFilter => (
                |app| app.draft_filter_popup = true,
                |app| app.draft_filter_popup_index,
            ),
            O::OwnerFilter => (
                |app| app.owner_filter_popup = true,
                |app| app.owner_filter_popup_index,
            ),
            O::CiFilter => (
                |app| app.ci_filter_popup = true,
                |app| app.ci_filter_popup_index,
            ),
            O::AttentionFilter => (
                |app| app.attention_filter_popup = true,
                |app| app.attention_filter_popup_index,
            ),
            O::TaskLog
            | O::AgentMessages
            | O::Help
            | O::MovedComparison
            | O::CommentEditing
            | O::DraftConfirm
            | O::CloseConfirm
            | O::BackgroundAgentStopConfirm
            | O::LeaveReviewConfirm
            | O::RerequestConfirm
            | O::MergePopup
            | O::SubmitPopup
            | O::LineCommitPopup
            | O::UrlInput
            | O::AgentInstruction => return None,
        };
        Some(case)
    }

    const ALL_OVERLAYS: [OverlayState; 36] = {
        use OverlayState as O;
        [
            O::TaskLog,
            O::AgentMessages,
            O::Help,
            O::ListActions,
            O::LabelEditor,
            O::Sections,
            O::FetchRemote,
            O::CommentList,
            O::CiPopup,
            O::ReactionSelector,
            O::UrlSelector,
            O::DefinitionSelector,
            O::MovedComparison,
            O::ReferenceSelector,
            O::SymbolOutline,
            O::GlobalSearch,
            O::CommentEditing,
            O::ReviewSummary,
            O::DraftConfirm,
            O::CloseConfirm,
            O::BackgroundAgentStopConfirm,
            O::LeaveReviewConfirm,
            O::RerequestConfirm,
            O::MergePopup,
            O::SubmitPopup,
            O::CommitSelector,
            O::LineCommitPopup,
            O::UrlInput,
            O::AgentInstruction,
            O::AgentList,
            O::DiffFilter,
            O::LanguageFilter,
            O::DraftFilter,
            O::OwnerFilter,
            O::CiFilter,
            O::AttentionFilter,
        ]
    };

    fn assert_shared_movement(name: &str, app: &mut App, selected: Selected, rows: Selected) {
        ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 40))
            .unwrap()
            .draw(|frame| app.draw(frame))
            .unwrap();
        let page = rows(app);
        assert!((1..40).contains(&page), "{name}: drew {page} rows");
        let half = (page / 2).max(1);
        let press = |app: &mut App, keys: &[KeyEvent]| {
            for &key in keys {
                app.handle_key(key);
            }
            selected(app)
        };
        let g = plain(KeyCode::Char('g'));
        let last = press(app, &[plain(KeyCode::Char('G'))]);
        assert!(last >= 2 && last != usize::MAX, "{name}: G went to {last}");
        let steps: [(&[KeyEvent], usize); 14] = [
            (&[plain(KeyCode::Char('j'))], last),
            (&[g, g], 0),
            (&[plain(KeyCode::Char('k'))], 0),
            (&[plain(KeyCode::Char('j'))], 1),
            (&[plain(KeyCode::Down), plain(KeyCode::Up)], 1),
            (&[ctrl('u')], 0),
            (&[ctrl('d')], half.min(last)),
            (&[ctrl('u')], 0),
            (&[ctrl('f')], page.min(last)),
            (&[ctrl('b')], 0),
            (&[plain(KeyCode::PageDown)], page.min(last)),
            (&[plain(KeyCode::PageUp)], 0),
            (&[plain(KeyCode::End)], last),
            (&[plain(KeyCode::Home)], 0),
        ];
        for (keys, expected) in steps {
            assert_eq!(press(app, keys), expected, "{name}: {keys:?}");
        }
        press(app, &[g, plain(KeyCode::Esc)]);
        assert_eq!(app.pending_prefix, None, "{name}: g leaked past Esc");
    }

    #[test]
    fn every_list_overlay_accepts_the_shared_movement_keys() {
        let mut covered = 0;
        for overlay in ALL_OVERLAYS {
            let Some((open, selected)) = list_case(overlay) else {
                continue;
            };
            covered += 1;
            let mut app = app();
            open(&mut app);
            assert_eq!(app.active_overlay(), Some(overlay));
            let rows: Selected = if overlay == OverlayState::AgentList {
                |app| app.agent_list.viewport_rows.get()
            } else {
                |app| app.popup_list_rows.get()
            };
            assert_shared_movement(&format!("{overlay:?}"), &mut app, selected, rows);
        }
        assert_eq!(covered, 21);
    }

    #[test]
    fn the_agent_switcher_accepts_the_shared_movement_keys() {
        let mut app = app();
        (list_case(OverlayState::AgentList).unwrap().0)(&mut app);
        app.agent_list.open = false;
        app.agent_list.switcher.open = true;
        assert_shared_movement(
            "AgentSwitcher",
            &mut app,
            |app| app.agent_switcher_selected(&app.agent_switcher_identities()),
            |app| app.popup_list_rows.get(),
        );
    }

    #[test]
    fn list_move_maps_the_shared_movement_keys() {
        let cases = [
            (plain(KeyCode::Char('j')), ListMove::By(1)),
            (plain(KeyCode::Down), ListMove::By(1)),
            (plain(KeyCode::Char('k')), ListMove::By(-1)),
            (plain(KeyCode::Up), ListMove::By(-1)),
            (ctrl('d'), ListMove::By(5)),
            (ctrl('u'), ListMove::By(-5)),
            (ctrl('f'), ListMove::By(10)),
            (ctrl('b'), ListMove::By(-10)),
            (plain(KeyCode::PageDown), ListMove::By(10)),
            (plain(KeyCode::PageUp), ListMove::By(-10)),
            (plain(KeyCode::Char('G')), ListMove::Last),
            (plain(KeyCode::End), ListMove::Last),
            (plain(KeyCode::Home), ListMove::First),
        ];
        for (key, expected) in cases {
            assert_eq!(app().list_move(key, 10), Some(expected), "{key:?}");
        }
        for key in [
            plain(KeyCode::Char('d')),
            plain(KeyCode::Char('f')),
            plain(KeyCode::Enter),
        ] {
            assert_eq!(app().list_move(key, 10), None, "{key:?}");
        }
    }

    #[test]
    fn list_move_jumps_to_the_top_only_on_gg() {
        let mut app = app();
        assert_eq!(
            app.list_move(plain(KeyCode::Char('g')), 10),
            Some(ListMove::By(0))
        );
        assert_eq!(
            app.list_move(plain(KeyCode::Char('g')), 10),
            Some(ListMove::First)
        );
        app.list_move(plain(KeyCode::Char('g')), 10);
        assert_eq!(app.list_move(plain(KeyCode::Enter), 10), None);
        assert_eq!(app.pending_prefix, None);
    }

    #[test]
    fn list_move_keeps_page_moves_at_least_one_row() {
        assert_eq!(app().list_move(ctrl('d'), 1), Some(ListMove::By(1)));
        assert_eq!(app().list_move(ctrl('f'), 0), Some(ListMove::By(1)));
    }

    #[test]
    fn target_clamps_to_the_list() {
        assert_eq!(ListMove::By(5).target(3, 6), Some(5));
        assert_eq!(ListMove::By(-5).target(3, 6), Some(0));
        assert_eq!(ListMove::By(1).target(usize::MAX, 6), Some(5));
        assert_eq!(ListMove::First.target(3, 6), Some(0));
        assert_eq!(ListMove::Last.target(3, 6), Some(5));
        assert_eq!(ListMove::Last.target(0, 0), None);
    }
}
