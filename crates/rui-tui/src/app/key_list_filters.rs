use super::*;
use crossterm::event::{KeyCode, KeyEvent};

impl App {
    pub(crate) const OWNER_FILTER_OPTIONS: &'static [(
        char,
        &'static str,
        crate::types::PrOwnerKind,
    )] = &[
        ('r', "Requested", crate::types::PrOwnerKind::Requested),
        ('m', "Mine", crate::types::PrOwnerKind::Mine),
        ('i', "Involved", crate::types::PrOwnerKind::Involved),
        ('o', "Other", crate::types::PrOwnerKind::Other),
    ];

    pub(super) fn handle_owner_filter_popup_key(&mut self, key: KeyEvent) {
        let len = 1 + Self::OWNER_FILTER_OPTIONS.len();
        if let Some(index) = self.popup_list_target(key, self.owner_filter_popup_index, len) {
            self.owner_filter_popup_index = index;
            return;
        }
        if let Some(index) = Self::OWNER_FILTER_OPTIONS
            .iter()
            .position(|(shortcut, _, _)| key.code == KeyCode::Char(*shortcut))
            .map(|index| index + 1)
        {
            self.owner_filter_popup_index = index;
            self.toggle_owner_filter(index);
            return;
        }

        match key.code {
            KeyCode::Char('d') => {
                self.apply_owner_filter(self.config.ui.list.owner.clone());
                self.owner_filter_popup_index = 0;
                return;
            }
            KeyCode::Char('a') => {
                self.apply_owner_filter(crate::types::PrOwnerFilter::all());
                self.owner_filter_popup_index = 1;
                return;
            }
            _ => {}
        }

        match key.code {
            KeyCode::Char(' ') => {
                self.toggle_owner_filter(self.owner_filter_popup_index);
            }
            KeyCode::Enter => {
                let filter = if self.owner_filter_popup_index == 0 {
                    self.config.ui.list.owner.clone()
                } else {
                    let (_, _, kind) =
                        Self::OWNER_FILTER_OPTIONS[self.owner_filter_popup_index - 1];
                    crate::types::PrOwnerFilter::single(kind)
                };
                self.apply_owner_filter(filter);
                self.owner_filter_popup = false;
            }
            KeyCode::Char('q') | KeyCode::Esc => {
                self.owner_filter_popup = false;
            }
            _ => {}
        }
    }

    pub(super) fn handle_url_input_popup_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Esc => {
                self.url_input_popup = false;
                self.url_input = TextArea::default();
            }
            KeyCode::Enter => {
                let input = self.url_input.lines()[0].clone();
                self.url_input_popup = false;
                self.url_input = TextArea::default();
                if let Some((owner, repo, number)) = super::state::parse_pr_url_input(
                    &input,
                    &self.local_repo.owner,
                    &self.local_repo.repo,
                ) {
                    self.pending_action =
                        Some(super::PendingAction::FetchPrByUrl(owner, repo, number));
                } else {
                    self.flash_message =
                        Some(("Invalid PR URL or number".to_string(), self.tick_count + 30));
                }
            }
            _ => {
                self.url_input.input(key);
            }
        }
    }

    fn apply_owner_filter(&mut self, filter: crate::types::PrOwnerFilter) {
        crate::telemetry::record_action("apply_owner_filter");
        if filter != crate::types::PrOwnerFilter::single(crate::types::PrOwnerKind::Mine) {
            self.show_pr_history = false;
        }
        self.owner_filter_popup_pending = filter.clone();
        self.pr_owner_filter = filter;
        let needs_full_refresh = !self.pr_list_scope.covers(self.requested_pr_list_scope());
        self.clamp_selection();
        if needs_full_refresh {
            self.pending_action = Some(super::PendingAction::RefreshPrList);
            self.flash_message = Some((
                if self.tick_count < self.pr_list_refresh_after {
                    "PR list refresh queued".to_string()
                } else {
                    "Fetching PRs…".to_string()
                },
                self.tick_count.saturating_add(40),
            ));
        }
    }

    fn toggle_owner_filter(&mut self, idx: usize) {
        use crate::types::PrOwnerFilter;
        if idx == 0 {
            self.owner_filter_popup_pending = self.config.ui.list.owner.clone();
        } else {
            let (_, _, kind) = Self::OWNER_FILTER_OPTIONS[idx - 1];
            if self.owner_filter_popup_pending.is_all() {
                self.owner_filter_popup_pending.0 = Self::OWNER_FILTER_OPTIONS
                    .iter()
                    .map(|(_, _, kind)| *kind)
                    .collect();
            }
            if self.owner_filter_popup_pending.0.contains(&kind) {
                self.owner_filter_popup_pending.0.remove(&kind);
            } else {
                self.owner_filter_popup_pending.0.insert(kind);
            }
            if self.owner_filter_popup_pending.0.is_empty()
                || self.owner_filter_popup_pending.0.len() == Self::OWNER_FILTER_OPTIONS.len()
            {
                self.owner_filter_popup_pending = PrOwnerFilter::all();
            }
        }
        self.apply_owner_filter(self.owner_filter_popup_pending.clone());
    }

    pub(crate) const CI_FILTER_OPTIONS: &'static [(&'static str, Option<crate::types::CiState>)] =
        &[
            ("All", None),
            ("Passed", Some(crate::types::CiState::Passed)),
            ("Failed", Some(crate::types::CiState::Failed)),
            ("Pending", Some(crate::types::CiState::Pending)),
        ];

    pub(super) fn current_ci_filter_index(&self) -> usize {
        for (i, (_, state)) in Self::CI_FILTER_OPTIONS.iter().enumerate() {
            let matches = match state {
                None => self.ci_filter.is_all(),
                Some(s) => self.ci_filter.0 == std::collections::BTreeSet::from([*s]),
            };
            if matches {
                return i;
            }
        }
        0
    }

    pub(super) fn handle_ci_filter_popup_key(&mut self, key: KeyEvent) {
        let len = Self::CI_FILTER_OPTIONS.len();
        if let Some(index) = self.popup_list_target(key, self.ci_filter_popup_index, len) {
            self.ci_filter_popup_index = index;
            return;
        }
        match key.code {
            KeyCode::Char(' ') => {
                self.toggle_ci_filter_pending(self.ci_filter_popup_index);
            }
            KeyCode::Enter => {
                crate::telemetry::record_action("apply_ci_filter");
                self.ci_filter = self.ci_filter_popup_pending.clone();
                self.clamp_selection();
                self.ci_filter_popup = false;
            }
            KeyCode::Char('q') | KeyCode::Esc => {
                self.ci_filter_popup = false;
            }
            _ => {}
        }
    }

    fn toggle_ci_filter_pending(&mut self, idx: usize) {
        use crate::types::CiFilter;
        let (_, state) = Self::CI_FILTER_OPTIONS[idx];
        match state {
            None => {
                self.ci_filter_popup_pending = CiFilter::all();
            }
            Some(s) => {
                if self.ci_filter_popup_pending.is_all() {
                    self.ci_filter_popup_pending = CiFilter::single(s);
                } else if self.ci_filter_popup_pending.0.contains(&s) {
                    self.ci_filter_popup_pending.0.remove(&s);
                    if self.ci_filter_popup_pending.0.is_empty() {
                        self.ci_filter_popup_pending = CiFilter::all();
                    }
                } else {
                    self.ci_filter_popup_pending.0.insert(s);
                }
            }
        }
    }

    pub(crate) const DRAFT_FILTER_OPTIONS: &'static [(&'static str, crate::types::DraftFilter)] = &[
        ("All", crate::types::DraftFilter::All),
        ("Open", crate::types::DraftFilter::Open),
        ("Draft", crate::types::DraftFilter::Draft),
    ];

    pub(super) fn current_draft_filter_index(&self) -> usize {
        for (i, (_, filter)) in Self::DRAFT_FILTER_OPTIONS.iter().enumerate() {
            if self.draft_filter == *filter {
                return i;
            }
        }
        0
    }

    pub(super) fn handle_draft_filter_popup_key(&mut self, key: KeyEvent) {
        let len = Self::DRAFT_FILTER_OPTIONS.len();
        if let Some(index) = self.popup_list_target(key, self.draft_filter_popup_index, len) {
            self.draft_filter_popup_index = index;
            return;
        }
        match key.code {
            KeyCode::Enter => {
                crate::telemetry::record_action("apply_draft_filter");
                let (_, filter) = Self::DRAFT_FILTER_OPTIONS[self.draft_filter_popup_index];
                self.draft_filter = filter;
                self.clamp_selection();
                self.draft_filter_popup = false;
            }
            KeyCode::Char('q') | KeyCode::Esc => {
                self.draft_filter_popup = false;
            }
            _ => {}
        }
    }

    pub(crate) const ATTENTION_FILTER_OPTIONS: &'static [(
        &'static str,
        crate::types::AttentionFilter,
    )] = &[
        ("All", crate::types::AttentionFilter::All),
        ("Actionable", crate::types::AttentionFilter::Actionable),
        ("Ready", crate::types::AttentionFilter::Ready),
        ("Waiting", crate::types::AttentionFilter::Waiting),
        ("Parked", crate::types::AttentionFilter::Parked),
    ];

    pub(super) fn current_attention_filter_index(&self) -> usize {
        Self::ATTENTION_FILTER_OPTIONS
            .iter()
            .position(|(_, filter)| self.attention_filter == *filter)
            .unwrap_or(0)
    }

    pub(super) fn handle_attention_filter_popup_key(&mut self, key: KeyEvent) {
        let len = Self::ATTENTION_FILTER_OPTIONS.len();
        if let Some(index) = self.popup_list_target(key, self.attention_filter_popup_index, len) {
            self.attention_filter_popup_index = index;
            return;
        }
        match key.code {
            KeyCode::Enter => {
                crate::telemetry::record_action("apply_attention_filter");
                let (_, filter) = Self::ATTENTION_FILTER_OPTIONS[self.attention_filter_popup_index];
                self.attention_filter = filter;
                self.clamp_selection();
                self.attention_filter_popup = false;
            }
            KeyCode::Char('q') | KeyCode::Esc => {
                self.attention_filter_popup = false;
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{
        AttentionFilter, CiFilter, CiState, DraftFilter, PrListScope, PrOwnerFilter, PrOwnerKind,
    };
    use crossterm::event::KeyModifiers;

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn test_app() -> App {
        App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        })
    }

    #[test]
    fn pr_history_owner_change_restores_open_scope_and_preserves_cooldown() {
        let mut app = test_app();
        app.show_pr_history = true;
        app.pr_list_scope = PrListScope::Mine;
        app.pr_owner_filter = PrOwnerFilter::single(PrOwnerKind::Mine);
        app.pr_list_refresh_after = 9_999;

        app.apply_owner_filter(PrOwnerFilter::single(PrOwnerKind::Requested));

        assert!(!app.show_pr_history);
        assert_eq!(app.requested_pr_list_scope(), PrListScope::Involved);
        assert_eq!(app.pr_list_refresh_after, 9_999);
        assert!(matches!(
            app.pending_action,
            Some(PendingAction::RefreshPrList)
        ));
    }

    #[test]
    fn attention_filter_applies_only_after_enter() {
        let mut app = test_app();
        app.attention_filter_popup = true;

        app.handle_attention_filter_popup_key(key(KeyCode::Down));
        assert_eq!(app.attention_filter, AttentionFilter::All);

        app.handle_attention_filter_popup_key(key(KeyCode::Enter));
        assert_eq!(app.attention_filter, AttentionFilter::Actionable);
        assert!(!app.attention_filter_popup);
    }

    #[test]
    fn attention_filter_escape_keeps_current_value() {
        let mut app = test_app();
        app.attention_filter = AttentionFilter::Ready;
        app.attention_filter_popup = true;
        app.attention_filter_popup_index = app.current_attention_filter_index();

        app.handle_attention_filter_popup_key(key(KeyCode::Down));
        app.handle_attention_filter_popup_key(key(KeyCode::Esc));

        assert_eq!(app.attention_filter, AttentionFilter::Ready);
        assert!(!app.attention_filter_popup);
    }

    #[test]
    fn attention_filter_stops_at_both_endpoints_before_enter_applies() {
        let mut app = test_app();
        app.attention_filter_popup = true;
        app.attention_filter_popup_index = 0;

        app.handle_attention_filter_popup_key(key(KeyCode::Up));
        assert_eq!(app.attention_filter_popup_index, 0);
        assert_eq!(app.attention_filter, AttentionFilter::All);

        for _ in 0..10 {
            app.handle_attention_filter_popup_key(key(KeyCode::Down));
        }
        assert_eq!(app.attention_filter_popup_index, 4);
        assert_eq!(app.attention_filter, AttentionFilter::All);

        app.handle_attention_filter_popup_key(key(KeyCode::Enter));
        assert_eq!(app.attention_filter, AttentionFilter::Parked);
        assert!(!app.attention_filter_popup);
    }

    #[test]
    fn owner_filter_all_allows_deselecting_one_kind() {
        let mut app = test_app();
        app.pr_owner_filter = PrOwnerFilter::all();
        app.owner_filter_popup = true;
        app.owner_filter_popup_pending = PrOwnerFilter::all();
        app.owner_filter_popup_index = 1;

        app.handle_owner_filter_popup_key(key(KeyCode::Char(' ')));
        assert_eq!(
            app.owner_filter_popup_pending,
            PrOwnerFilter(std::collections::BTreeSet::from([
                PrOwnerKind::Mine,
                PrOwnerKind::Involved,
                PrOwnerKind::Other,
            ]))
        );
        assert_eq!(app.pr_owner_filter, app.owner_filter_popup_pending);
        assert!(app.owner_filter_popup);
    }

    #[test]
    fn owner_filter_enter_on_default_applies_config_value() {
        let mut app = test_app();
        app.pr_owner_filter = PrOwnerFilter::single(PrOwnerKind::Mine);
        app.owner_filter_popup_pending = app.pr_owner_filter.clone();
        app.owner_filter_popup_index = 0;
        app.owner_filter_popup = true;

        app.handle_owner_filter_popup_key(key(KeyCode::Enter));

        assert_eq!(app.pr_owner_filter, app.config.ui.list.owner);
        assert!(!app.owner_filter_popup);
    }

    #[test]
    fn owner_filter_enter_selects_only_highlighted_kind() {
        for pending in [
            PrOwnerFilter::all(),
            PrOwnerFilter::involved(),
            PrOwnerFilter::single(PrOwnerKind::Mine),
        ] {
            for (index, (_, _, kind)) in App::OWNER_FILTER_OPTIONS.iter().enumerate() {
                let mut app = test_app();
                app.pr_list_scope = PrListScope::Involved;
                app.pr_owner_filter = PrOwnerFilter::involved();
                app.owner_filter_popup_pending = pending.clone();
                app.owner_filter_popup_index = index + 1;
                app.owner_filter_popup = true;

                app.handle_owner_filter_popup_key(key(KeyCode::Enter));

                assert_eq!(
                    app.pr_owner_filter,
                    PrOwnerFilter::single(*kind),
                    "highlighted {kind:?}, pending {pending:?}"
                );
                assert!(!app.owner_filter_popup);
                assert_eq!(
                    matches!(app.pending_action, Some(PendingAction::RefreshPrList)),
                    *kind == PrOwnerKind::Other
                );
            }
        }
    }

    #[test]
    fn ci_filter_all_to_single_to_empty_restores_all() {
        let mut app = test_app();
        app.ci_filter_popup_pending = CiFilter::all();
        app.ci_filter_popup_index = 1;

        app.handle_ci_filter_popup_key(key(KeyCode::Char(' ')));
        assert_eq!(
            app.ci_filter_popup_pending,
            CiFilter::single(CiState::Passed)
        );

        app.handle_ci_filter_popup_key(key(KeyCode::Char(' ')));
        assert!(app.ci_filter_popup_pending.is_all());
    }

    #[test]
    fn owner_filter_escape_keeps_applied_selection() {
        let mut app = test_app();
        app.pr_owner_filter = PrOwnerFilter::involved();
        app.owner_filter_popup = true;
        app.owner_filter_popup_pending = PrOwnerFilter::involved();
        app.owner_filter_popup_index = 1;

        app.handle_owner_filter_popup_key(key(KeyCode::Char(' ')));
        app.handle_owner_filter_popup_key(key(KeyCode::Esc));

        assert_eq!(
            app.pr_owner_filter,
            PrOwnerFilter(std::collections::BTreeSet::from([
                PrOwnerKind::Mine,
                PrOwnerKind::Involved,
            ]))
        );
        assert!(!app.owner_filter_popup);
    }

    #[test]
    fn owner_filter_shortcuts_toggle_and_apply_immediately() {
        for (index, (shortcut, _, kind)) in App::OWNER_FILTER_OPTIONS.iter().enumerate() {
            let mut app = test_app();
            app.pr_owner_filter = PrOwnerFilter::single(*kind);
            app.owner_filter_popup_pending = app.pr_owner_filter.clone();
            app.owner_filter_popup = true;

            app.handle_owner_filter_popup_key(key(KeyCode::Char(*shortcut)));

            assert!(app.pr_owner_filter.is_all());
            assert!(app.owner_filter_popup);
            assert_eq!(app.owner_filter_popup_index, index + 1);
            assert_eq!(app.owner_filter_popup_pending, app.pr_owner_filter);
        }
    }

    #[test]
    fn owner_filter_default_and_all_shortcuts_apply_immediately() {
        let mut app = test_app();
        app.pr_owner_filter = PrOwnerFilter::single(PrOwnerKind::Mine);
        app.owner_filter_popup_pending = app.pr_owner_filter.clone();
        app.owner_filter_popup = true;

        app.handle_owner_filter_popup_key(key(KeyCode::Char('d')));

        assert_eq!(app.pr_owner_filter, app.config.ui.list.owner);
        assert_eq!(app.owner_filter_popup_pending, app.pr_owner_filter);
        assert!(app.owner_filter_popup);

        app.handle_owner_filter_popup_key(key(KeyCode::Char('a')));

        assert!(app.pr_owner_filter.is_all());
        assert_eq!(app.owner_filter_popup_pending, app.pr_owner_filter);
        assert!(app.owner_filter_popup);
    }

    #[test]
    fn ci_filter_escape_does_not_apply_pending_selection() {
        let mut app = test_app();
        app.ci_filter_popup = true;
        app.ci_filter_popup_pending = CiFilter::all();
        app.ci_filter_popup_index = 1;

        app.handle_ci_filter_popup_key(key(KeyCode::Char(' ')));
        app.handle_ci_filter_popup_key(key(KeyCode::Esc));

        assert_eq!(app.ci_filter, CiFilter::all());
        assert!(!app.ci_filter_popup);
        assert_eq!(
            app.ci_filter_popup_pending,
            CiFilter::single(CiState::Passed)
        );
    }

    #[test]
    fn apply_owner_filter_refreshes_when_upgrading_to_all_open_scope() {
        let mut app = test_app();
        app.pr_list_scope = PrListScope::Involved;
        app.pr_owner_filter = PrOwnerFilter::involved();

        app.apply_owner_filter(PrOwnerFilter::all());

        assert!(app.pr_owner_filter.is_all());
        assert!(matches!(
            app.pending_action,
            Some(crate::app::PendingAction::RefreshPrList)
        ));
    }

    #[test]
    fn apply_other_filter_preserves_cooldown_and_requests_refresh() {
        let mut app = test_app();
        app.pr_list_scope = PrListScope::Involved;
        app.pr_list_refresh_after = 9_999;
        app.pr_owner_filter = PrOwnerFilter::involved();

        app.apply_owner_filter(PrOwnerFilter::single(PrOwnerKind::Other));

        assert_eq!(app.pr_list_refresh_after, 9_999);
        assert!(matches!(
            app.pending_action,
            Some(crate::app::PendingAction::RefreshPrList)
        ));
        assert!(
            app.flash_message
                .as_ref()
                .is_some_and(|(msg, _)| msg.contains("refresh queued"))
        );
    }

    #[test]
    fn apply_owner_filter_skips_refresh_when_all_open_already_loaded() {
        let mut app = test_app();
        app.pr_list_scope = PrListScope::AllOpen;
        app.pr_owner_filter = PrOwnerFilter::involved();

        app.apply_owner_filter(PrOwnerFilter::single(PrOwnerKind::Other));

        assert!(app.pending_action.is_none());
    }

    #[test]
    fn selecting_every_owner_kind_normalizes_to_all_and_fetches_all_open_prs() {
        let mut app = test_app();
        app.pr_list_scope = PrListScope::Involved;
        app.pr_owner_filter = PrOwnerFilter::involved();
        app.owner_filter_popup = true;
        app.owner_filter_popup_pending = PrOwnerFilter::involved();
        app.owner_filter_popup_index = 4;

        app.handle_owner_filter_popup_key(key(KeyCode::Char(' ')));

        assert!(app.pr_owner_filter.is_all());
        assert!(app.owner_filter_popup);
        assert!(matches!(
            app.pending_action,
            Some(crate::app::PendingAction::RefreshPrList)
        ));
        assert_eq!(app.pr_list_refresh_after, 0);
    }

    #[test]
    fn active_pr_filters_render_as_highlighted_chips() {
        let mut app = test_app();
        app.pr_owner_filter = PrOwnerFilter::single(PrOwnerKind::Mine);
        app.draft_filter = DraftFilter::Open;
        app.attention_filter = AttentionFilter::Ready;
        app.ci_filter = CiFilter::single(CiState::Failed);
        app.hide_muted = true;
        app.loading = false;

        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(200, 10)).unwrap();
        terminal
            .draw(|frame| crate::ui::list::draw(frame, &app))
            .unwrap();
        let title = (0..200)
            .map(|x| terminal.backend().buffer().cell((x, 1)).unwrap().symbol())
            .collect::<String>();

        for filter in [" owner mine ", " Open only ", " Attention ready ", " CI ✗ "] {
            assert!(title.contains(filter), "missing {filter:?} in {title:?}");
        }
        let failed_ci_color = (0..200)
            .find_map(|x| {
                let cell = terminal.backend().buffer().cell((x, 1))?;
                (cell.symbol() == "✗").then_some(cell.fg)
            })
            .unwrap();
        assert_eq!(failed_ci_color, crate::ui::theme::red());
        assert!(!title.contains("Skip muted"));
        assert!(!title.contains(" Muted "));

        app.hide_muted = false;
        terminal
            .draw(|frame| crate::ui::list::draw(frame, &app))
            .unwrap();
        let title = (0..200)
            .map(|x| terminal.backend().buffer().cell((x, 1)).unwrap().symbol())
            .collect::<String>();
        assert!(
            title.contains(" Muted "),
            "missing visible category in {title:?}"
        );
        assert!(!title.contains("Skip muted"));
    }
}
