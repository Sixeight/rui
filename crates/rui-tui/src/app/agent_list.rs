use super::background_agent::{AgentSession, LaunchedAgent, agent_backend_for_spec};
use super::*;
use crossterm::event::{KeyCode, KeyEvent};
use tokio::task::JoinHandle;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct WorktreeAgentTarget {
    pub(super) path: PathBuf,
    pub(super) branch: String,
}

#[derive(Default)]
pub(super) struct AgentList {
    pub(super) open: bool,
    pub(super) search: super::search_state::SearchState,
    pub(super) choosing_worktree: bool,
    pub(super) preview_open: bool,
    pub(super) selected: usize,
    pub(super) sessions: Vec<AgentSession>,
    pub(super) worktrees: Vec<(PathBuf, String)>,
    pub(super) refresh: Option<JoinHandle<Result<Vec<AgentSession>>>>,
    pub(super) loaded: bool,
    pub(super) manual_refresh: bool,
    pub(super) launch: Option<JoinHandle<Result<LaunchedAgent>>>,
    pub(super) last_refresh: Option<std::time::Instant>,
    pub(super) error: Option<String>,
    pub(super) refresh_error: Option<String>,
    pub(super) switcher: super::agent_switcher::AgentSwitcher,
    pub(super) stop_target: Option<String>,
    pub(super) worktree_form: Option<super::agent_worktree::WorktreeForm>,
    pub(super) create_worktree: Option<JoinHandle<Result<(WorktreeAgentTarget, String)>>>,
    pub(super) details: super::agent_details::AgentDetails,
    pub(super) details_refresh: Option<JoinHandle<super::agent_details::AgentDetails>>,
    pub(super) last_details_refresh: Option<std::time::Instant>,
    pub(super) viewport_rows: std::cell::Cell<usize>,
}

impl App {
    pub(super) fn visible_agent_sessions(&self) -> Vec<usize> {
        let query = self.agent_list.search.query();
        if query.is_empty() {
            return (0..self.agent_list.sessions.len()).collect();
        }
        let query = query.to_lowercase();
        self.agent_list
            .sessions
            .iter()
            .enumerate()
            .filter_map(|(index, session)| {
                let pr = self
                    .agent_session_pr(session)
                    .map(|pr| format!("#{} {}", pr.number, pr.title))
                    .unwrap_or_default();
                format!(
                    "{} {} {} {} {pr}",
                    session.identity,
                    session.cwd.display(),
                    self.agent_session_branch(session),
                    session.state
                )
                .to_lowercase()
                .contains(&query)
                .then_some(index)
            })
            .collect()
    }

    pub(super) fn clamp_agent_selection(&mut self) {
        if !self.agent_list.choosing_worktree {
            let visible = self.visible_agent_sessions();
            if !visible.contains(&self.agent_list.selected) {
                self.agent_list.selected = visible.first().copied().unwrap_or(usize::MAX);
            }
        }
    }

    fn agent_list_rows(&self) -> Vec<usize> {
        if self.agent_list.choosing_worktree {
            (0..self.agent_list.worktrees.len()).collect()
        } else {
            self.visible_agent_sessions()
        }
    }

    fn move_agent_list(&mut self, movement: super::list_nav::ListMove) {
        let rows = self.agent_list_rows();
        let position = rows
            .iter()
            .position(|&index| index == self.agent_list.selected)
            .unwrap_or(0);
        if let Some(target) = movement.target(position, rows.len()) {
            self.agent_list.selected = rows[target];
        }
    }

    pub(super) fn open_agent_list(&mut self) {
        self.clear_pending_prefix();
        self.refresh_agent_worktrees();
        self.agent_list.open = true;
        self.agent_list.search.cancel();
        self.agent_list.choosing_worktree = false;
        self.agent_list.selected = 0;
        self.agent_list.last_refresh = None;
        self.agent_list.manual_refresh = false;
        self.agent_list.last_details_refresh = None;
        self.agent_list.error = None;
        self.agent_list.refresh_error = None;
        self.agent_list.stop_target = None;
        self.agent_list.worktree_form = None;
    }

    pub(super) fn refresh_agent_worktrees(&mut self) {
        let worktrees = local::list_worktrees(&self.local_repo)
            .into_iter()
            .filter_map(|(path, branch)| Some((path.canonicalize().ok()?, branch)))
            .collect::<Vec<_>>();
        self.local_worktrees = worktrees.clone();
        self.agent_list.worktrees = worktrees;
    }

    pub(super) fn request_agent_list_refresh(&mut self) {
        if self.agent_list.refresh.is_none() {
            self.agent_list.last_refresh = None;
            self.agent_list.refresh_error = None;
        }
    }

    pub(super) fn handle_agent_list_key(&mut self, key: KeyEvent) -> bool {
        if self.agent_list.worktree_form.is_some() {
            return self.handle_agent_worktree_key(key);
        }
        if let Some(identity) = self.agent_list.stop_target.clone() {
            match key.code {
                KeyCode::Char('y') | KeyCode::Enter => {
                    self.agent_list.stop_target = None;
                    match self.agent_backend().stop_agent(&identity) {
                        Ok(()) => {
                            if let Some(refresh) = self.agent_list.refresh.take() {
                                refresh.abort();
                            }
                            self.agent_list.error = None;
                            self.agent_list
                                .sessions
                                .retain(|session| session.identity != identity);
                            self.forget_background_agent(&identity);
                            self.agent_list.last_refresh = None;
                        }
                        Err(error) => {
                            self.agent_list.error = Some(format!("Could not stop agent: {error:#}"))
                        }
                    }
                }
                KeyCode::Esc | KeyCode::Char('n' | 'q') => self.agent_list.stop_target = None,
                _ => {}
            }
            return true;
        }
        if self.agent_list.search.editing && !self.agent_list.choosing_worktree {
            match key.code {
                KeyCode::Esc => self.agent_list.search.cancel(),
                KeyCode::Enter => self.agent_list.search.stop_editing(),
                _ if is_newline_key(key) => {}
                _ => {
                    self.agent_list.search.text.input(key);
                }
            }
            self.clamp_agent_selection();
            return true;
        }
        self.clamp_agent_selection();
        if self.agent_list.choosing_worktree {
            self.agent_list.selected = self
                .agent_list
                .selected
                .min(self.agent_list.worktrees.len().saturating_sub(1));
        }
        if let Some(movement) = self.list_move(key, self.agent_list.viewport_rows.get()) {
            self.move_agent_list(movement);
            return true;
        }
        match key.code {
            KeyCode::Char('/') if !self.agent_list.choosing_worktree => {
                self.agent_list.search.start_editing();
            }
            KeyCode::Tab => self.agent_list.open = false,
            KeyCode::Char('n')
                if self.agent_list.launch.is_none()
                    && self.agent_list.create_worktree.is_none() =>
            {
                self.refresh_agent_worktrees();
                self.agent_list.choosing_worktree = true;
                self.agent_list.selected = 0;
            }
            KeyCode::Char('N')
                if self.agent_list.launch.is_none()
                    && self.agent_list.create_worktree.is_none() =>
            {
                self.open_agent_worktree_form();
            }
            KeyCode::Char('R')
                if !self.agent_list.choosing_worktree
                    && self.agent_list.launch.is_none()
                    && self.agent_list.create_worktree.is_none() =>
            {
                self.open_repo_agent();
            }
            KeyCode::Char('v') if !self.agent_list.choosing_worktree => {
                self.agent_list.preview_open = !self.agent_list.preview_open;
            }
            KeyCode::Char('r') => {
                self.agent_list.error = None;
                self.agent_list.refresh_error = None;
                self.refresh_agent_worktrees();
                self.agent_list.last_refresh = None;
                self.agent_list.manual_refresh = true;
                self.agent_list.last_details_refresh = None;
            }
            KeyCode::Enter
                if self.agent_list.choosing_worktree
                    && self.agent_list.launch.is_none()
                    && self.agent_list.create_worktree.is_none() =>
            {
                if let Some((path, branch)) =
                    self.agent_list.worktrees.get(self.agent_list.selected)
                {
                    let target = WorktreeAgentTarget {
                        path: path.clone(),
                        branch: branch.clone(),
                    };
                    self.clear_agent_instruction_targets();
                    self.worktree_agent_launch_target = Some(target);
                    self.agent_instruction = TextArea::default();
                    self.agent_instruction_popup = true;
                }
            }
            KeyCode::Enter => {
                if let Some(session) = self.agent_list.sessions.get(self.agent_list.selected) {
                    self.attach_background_agent = Some(session.identity.clone());
                    self.background_agent_window_requested = false;
                }
            }
            KeyCode::Char('d') if !self.agent_list.choosing_worktree => {
                if let Some(session) = self.agent_list.sessions.get(self.agent_list.selected) {
                    self.detach_background_agent = Some(session.identity.clone());
                }
            }
            KeyCode::Char('x') if !self.agent_list.choosing_worktree => {
                self.agent_list.stop_target = self
                    .agent_list
                    .sessions
                    .get(self.agent_list.selected)
                    .map(|session| session.identity.clone());
            }
            KeyCode::Esc | KeyCode::Char('q') => {
                if self.agent_list.choosing_worktree {
                    self.agent_list.choosing_worktree = false;
                    self.agent_list.selected = 0;
                } else if key.code == KeyCode::Esc && !self.agent_list.search.query().is_empty() {
                    self.agent_list.search.cancel();
                    self.clamp_agent_selection();
                } else {
                    self.agent_list.open = false;
                }
            }
            _ => {}
        }
        true
    }

    pub(super) fn start_worktree_agent(
        &mut self,
        target: WorktreeAgentTarget,
        instruction: String,
    ) {
        if self.agent_list.launch.is_some() {
            return;
        }
        self.agent_list.error = None;
        self.agent_list.choosing_worktree = false;
        self.agent_list.selected = 0;
        if let Some(handle) = self.agent_list.refresh.take() {
            handle.abort();
        }
        let backend_spec = self.agent_backend_spec();
        self.agent_list.launch = Some(crate::telemetry::spawn_blocking_result(
            "launch_worktree_agent",
            move || {
                let backend = agent_backend_for_spec(&backend_spec);
                let launched = backend.launch_worktree_agent(
                    &target.path,
                    &target.branch,
                    Some(&instruction),
                )?;
                if launched.created {
                    super::background_agent::sync_rex_agent_theme(
                        backend.as_ref(),
                        &launched.identity,
                    );
                }
                Ok(launched)
            },
        ));
        self.set_flash_message("Starting worktree Agent".into());
    }

    pub(super) fn open_repo_agent(&mut self) {
        if self.local_mode {
            self.report_agent_error("The repo Agent needs GitHub mode".into());
            return;
        }
        let LocalRepo { root, owner, repo } = self.local_repo.clone();
        let identity = rui_core::background_agent::repo_agent_identity(&owner, &repo);
        if self.available_background_agents.contains(&identity)
            || self
                .agent_list
                .sessions
                .iter()
                .any(|session| session.identity == identity)
        {
            self.attach_background_agent = Some(identity);
            self.background_agent_window_requested = false;
            return;
        }
        if self.agent_list.launch.is_some() {
            self.set_flash_message("Wait for the Agent that is starting".into());
            return;
        }
        let Some(status) = rui_core::repo_status::status_path(&owner, &repo) else {
            self.report_agent_error("Could not resolve the PR status path".into());
            return;
        };
        self.agent_list.error = None;
        if let Some(handle) = self.agent_list.refresh.take() {
            handle.abort();
        }
        let backend_spec = self.agent_backend_spec();
        self.agent_list.launch = Some(crate::telemetry::spawn_blocking_result(
            "launch_repo_agent",
            move || {
                let backend = agent_backend_for_spec(&backend_spec);
                let launched = backend.launch_repo_agent(&owner, &repo, &root, &status)?;
                if launched.created {
                    super::background_agent::sync_rex_agent_theme(
                        backend.as_ref(),
                        &launched.identity,
                    );
                }
                Ok(launched)
            },
        ));
        self.set_flash_message("Starting repo Agent".into());
    }

    fn report_agent_error(&mut self, message: String) {
        if self.agent_list.open {
            self.agent_list.error = Some(message);
        } else {
            self.set_error_flash_message(message);
        }
    }

    pub(super) async fn poll_agent_list(&mut self) -> bool {
        let mut changed = self.poll_agent_worktree_creation().await;
        if self
            .agent_list
            .launch
            .as_ref()
            .is_some_and(JoinHandle::is_finished)
            && let Some(handle) = self.agent_list.launch.take()
        {
            match handle.await {
                Ok(Ok(agent)) => {
                    self.available_background_agents
                        .insert(agent.identity.clone());
                    self.agent_list.last_refresh = None;
                    let repo_agent = rui_core::background_agent::repo_agent_identity(
                        &self.local_repo.owner,
                        &self.local_repo.repo,
                    );
                    if (self.agent_list.open
                        || (agent.identity == repo_agent && !self.is_text_input_active()))
                        && !self.agent_instruction_popup
                    {
                        self.attach_background_agent = Some(agent.identity);
                        self.background_agent_window_requested = false;
                    }
                    if let Some(error) = agent.initial_prompt_error {
                        self.set_flash_message(format!(
                            "Agent available; initial prompt not sent: {error}"
                        ));
                    } else {
                        self.set_flash_message("Agent available (bl to open)".into());
                    }
                }
                Ok(Err(error)) => {
                    self.report_agent_error(format!("Could not start agent: {error:#}"))
                }
                Err(error) => self.report_agent_error(format!("Could not start agent: {error}")),
            }
            changed = true;
        }
        if self
            .agent_list
            .refresh
            .as_ref()
            .is_some_and(JoinHandle::is_finished)
            && let Some(handle) = self.agent_list.refresh.take()
        {
            let was_loaded = self.agent_list.loaded;
            let was_manual_refresh = std::mem::take(&mut self.agent_list.manual_refresh);
            let prev_sessions = self.agent_list.sessions.clone();
            let prev_error = self.agent_list.refresh_error.clone();
            match handle.await {
                Ok(Ok(sessions)) => {
                    self.apply_agent_list_sessions(sessions);
                    self.agent_list.refresh_error = None;
                }
                Ok(Err(error)) => {
                    self.agent_list.sessions.clear();
                    self.agent_list.refresh_error =
                        Some(format!("Could not list agents: {error:#}"));
                }
                Err(error) => {
                    self.agent_list.sessions.clear();
                    self.agent_list.refresh_error = Some(format!("Could not list agents: {error}"));
                }
            }
            self.agent_list.loaded = true;
            if !was_loaded
                || was_manual_refresh
                || self.agent_list.sessions != prev_sessions
                || self.agent_list.refresh_error != prev_error
            {
                changed = true;
            }
        }
        if (self.agent_list.open || self.agent_list.switcher.open)
            && self.agent_list.refresh.is_none()
            && self.agent_list.launch.is_none()
            && self
                .agent_list
                .last_refresh
                .is_none_or(|last| last.elapsed() >= std::time::Duration::from_secs(2))
        {
            let backend_spec = self.agent_backend_spec();
            self.agent_list.last_refresh = Some(std::time::Instant::now());
            self.agent_list.refresh = Some(crate::telemetry::spawn_blocking_result(
                "list_agents",
                move || agent_backend_for_spec(&backend_spec).sessions(),
            ));
        }
        changed | self.poll_agent_details().await
    }

    fn apply_agent_list_sessions(&mut self, sessions: Vec<AgentSession>) {
        let selected = self
            .agent_list
            .sessions
            .get(self.agent_list.selected)
            .map(|session| session.identity.clone());
        self.agent_list.sessions = sessions
            .into_iter()
            .filter_map(|mut session| {
                let cwd = session.cwd.canonicalize().ok()?;
                if !self
                    .agent_list
                    .worktrees
                    .iter()
                    .any(|(path, _)| *path == cwd)
                {
                    return None;
                }
                session.cwd = cwd;
                Some(session)
            })
            .collect();
        if !self.agent_list.choosing_worktree {
            self.agent_list.selected = selected
                .and_then(|identity| {
                    self.agent_list
                        .sessions
                        .iter()
                        .position(|session| session.identity == identity)
                })
                .unwrap_or(0);
            self.clamp_agent_selection();
        }
    }

    pub(super) fn agent_list_busy(&self) -> bool {
        self.agent_list.launch.is_some()
            || self.agent_list.refresh.is_some()
            || self.agent_list.create_worktree.is_some()
            || self.agent_list.details_refresh.is_some()
    }

    pub(super) fn agent_list_initial_loading(&self) -> bool {
        !self.agent_list.loaded && self.agent_list.refresh.is_some()
    }

    pub(super) fn agent_list_refresh_indicator_visible(&self) -> bool {
        self.agent_list.refresh.is_some()
            && (!self.agent_list.loaded || self.agent_list.manual_refresh)
    }

    pub(super) fn agent_list_mascot_visible(&self) -> bool {
        let list = &self.agent_list;
        if !list.open {
            return false;
        }
        if list.choosing_worktree {
            list.worktrees.is_empty()
        } else {
            list.sessions.is_empty()
                && list.search.query().is_empty()
                && !self.agent_list_initial_loading()
        }
    }

    pub(crate) fn worktree_agent_instruction_label(&self) -> Option<String> {
        self.worktree_agent_launch_target
            .as_ref()
            .map(|target| target.branch.clone())
            .or_else(|| {
                self.agent_list
                    .worktree_form
                    .as_ref()
                    .map(|form| textarea_text(&form.branch).trim().to_string())
            })
            .map(|branch| format!("Optional first instruction for {branch}:"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    fn app() -> App {
        App::new_test(LocalRepo {
            root: "/missing/repo".into(),
            owner: "owner".into(),
            repo: "repo".into(),
        })
    }

    fn key(app: &mut App, code: char) {
        app.handle_key(KeyEvent::new(KeyCode::Char(code), KeyModifiers::NONE));
    }

    #[test]
    fn shift_r_opens_the_running_repo_agent_instead_of_launching_another() {
        let mut app = app();
        app.agent_list.open = true;
        let identity = rui_core::background_agent::repo_agent_identity("owner", "repo");
        app.agent_list.sessions.push(AgentSession {
            identity: identity.clone(),
            cwd: "/missing/repo".into(),
            state: "done".into(),
            started_at: 0,
            in_window: false,
        });
        key(&mut app, 'R');
        assert_eq!(app.attach_background_agent, Some(identity));
        assert!(app.agent_list.launch.is_none());
    }

    #[test]
    fn shift_r_does_not_start_a_repo_agent_in_local_mode() {
        let mut app = app();
        app.local_mode = true;
        app.agent_list.open = true;
        key(&mut app, 'R');
        assert!(app.agent_list.launch.is_none());
        assert!(app.agent_list.error.is_some());
    }

    #[test]
    fn alt_r_opens_the_running_repo_agent_from_any_screen() {
        let identity = rui_core::background_agent::repo_agent_identity("owner", "repo");
        for screen in [Screen::List, Screen::Review(0)] {
            let mut app = app();
            app.pull_requests
                .push(PullRequest::for_test("owner", "repo", 1));
            app.screen = screen;
            app.help.open = true;
            app.available_background_agents.insert(identity.clone());
            app.handle_key(KeyEvent::new(KeyCode::Char('r'), KeyModifiers::ALT));
            assert_eq!(app.attach_background_agent.as_ref(), Some(&identity));
            assert!(!app.background_agent_window_requested);
            assert!(app.agent_list.launch.is_none());
        }
    }

    #[test]
    fn alt_r_is_ignored_while_typing_or_waiting_for_a_worktree_diff() {
        let identity = rui_core::background_agent::repo_agent_identity("owner", "repo");
        for typing in [true, false] {
            let mut app = app();
            app.available_background_agents.insert(identity.clone());
            if typing {
                app.comment_editing = true;
            } else {
                app.local_checkout_operation = Some(ActiveOperation::LoadingWorktreeDiff);
            }
            app.handle_key(KeyEvent::new(KeyCode::Char('r'), KeyModifiers::ALT));
            assert!(app.attach_background_agent.is_none(), "typing={typing}");
        }
    }

    #[tokio::test]
    async fn alt_r_while_the_repo_agent_is_starting_does_not_blame_another_agent() {
        let mut app = app();
        app.agent_list.launch = Some(tokio::spawn(std::future::pending()));
        app.handle_key(KeyEvent::new(KeyCode::Char('r'), KeyModifiers::ALT));
        let (text, _) = app.flash_message.as_ref().unwrap();
        assert!(!text.contains("Another"), "{text}");
    }

    #[tokio::test]
    async fn repo_agent_launch_failure_is_shown_when_the_list_is_closed() {
        let mut app = app();
        app.agent_list.launch = Some(tokio::spawn(async { anyhow::bail!("launch denied") }));
        while !app.agent_list.launch.as_ref().unwrap().is_finished() {
            tokio::task::yield_now().await;
        }
        assert!(app.poll_agent_list().await);
        assert!(
            app.flash_message
                .as_ref()
                .is_some_and(|(text, _)| text.contains("launch denied"))
        );
    }

    #[tokio::test]
    async fn launched_repo_agent_does_not_attach_while_typing() {
        let mut app = app();
        app.comment_editing = true;
        let identity = rui_core::background_agent::repo_agent_identity("owner", "repo");
        app.agent_list.launch = Some(tokio::spawn(async move {
            Ok(LaunchedAgent {
                identity,
                created: true,
                initial_prompt_error: None,
            })
        }));
        while !app.agent_list.launch.as_ref().unwrap().is_finished() {
            tokio::task::yield_now().await;
        }
        assert!(app.poll_agent_list().await);
        assert!(app.attach_background_agent.is_none());
    }

    #[test]
    fn alt_r_reports_local_mode_without_the_agent_list() {
        let mut app = app();
        app.local_mode = true;
        app.handle_key(KeyEvent::new(KeyCode::Char('r'), KeyModifiers::ALT));
        assert!(app.agent_list.launch.is_none());
        assert!(app.attach_background_agent.is_none());
        assert!(
            app.flash_message
                .as_ref()
                .is_some_and(|(text, _)| text.contains("GitHub mode"))
        );
    }

    #[tokio::test]
    async fn launched_repo_agent_attaches_after_the_list_is_closed() {
        let mut app = app();
        let identity = rui_core::background_agent::repo_agent_identity("owner", "repo");
        let launched = identity.clone();
        app.agent_list.launch = Some(tokio::spawn(async move {
            Ok(LaunchedAgent {
                identity: launched,
                created: true,
                initial_prompt_error: None,
            })
        }));
        while !app.agent_list.launch.as_ref().unwrap().is_finished() {
            tokio::task::yield_now().await;
        }
        assert!(app.poll_agent_list().await);
        assert_eq!(app.attach_background_agent, Some(identity));
    }

    fn many_agents_app() -> App {
        let mut app = app();
        app.agent_list.open = true;
        for index in 0..100 {
            let cwd = PathBuf::from(format!("/tmp/agent-{index}"));
            app.agent_list
                .worktrees
                .push((cwd.clone(), format!("b{index}")));
            app.agent_list.sessions.push(AgentSession {
                identity: format!("agent-{index}"),
                cwd,
                state: "working".into(),
                started_at: 0,
                in_window: false,
            });
        }
        app
    }

    #[test]
    fn agent_list_moves_by_page_and_jumps_to_both_ends_like_the_pr_list() {
        let ctrl = |c| KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL);
        let plain = |code| KeyEvent::new(code, KeyModifiers::NONE);
        for (choosing_worktree, page) in [(false, 34), (true, 32)] {
            let mut app = many_agents_app();
            app.agent_list.choosing_worktree = choosing_worktree;
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 40))
                .unwrap()
                .draw(|frame| app.draw(frame))
                .unwrap();
            assert_eq!(app.agent_list.viewport_rows.get(), page);
            let half = page / 2;
            let steps: [(Vec<KeyEvent>, usize); 9] = [
                (vec![ctrl('d')], half),
                (vec![ctrl('u')], 0),
                (vec![ctrl('f')], page),
                (vec![ctrl('b')], 0),
                (vec![plain(KeyCode::PageDown)], page),
                (vec![plain(KeyCode::PageUp)], 0),
                (vec![plain(KeyCode::Char('G'))], 99),
                (
                    vec![plain(KeyCode::Char('g')), plain(KeyCode::Char('g'))],
                    0,
                ),
                (vec![plain(KeyCode::End)], 99),
            ];
            for (keys, expected) in steps {
                for key in keys {
                    app.handle_key(key);
                }
                assert_eq!(app.agent_list.selected, expected, "{choosing_worktree}");
            }
            app.handle_key(plain(KeyCode::Home));
            assert_eq!(app.agent_list.selected, 0);
            assert!(app.agent_list.open);
        }
    }

    #[test]
    fn agent_list_page_moves_skip_sessions_hidden_by_search() {
        let mut app = many_agents_app();
        app.agent_list.search.text.insert_str("agent-9");
        app.handle_key(KeyEvent::new(KeyCode::Char('G'), KeyModifiers::NONE));
        assert_eq!(app.agent_list.selected, 99);
        app.handle_key(KeyEvent::new(KeyCode::Home, KeyModifiers::NONE));
        assert_eq!(app.agent_list.selected, 9);
        app.handle_key(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::CONTROL));
        assert!(
            app.visible_agent_sessions()
                .contains(&app.agent_list.selected)
        );
    }

    #[test]
    fn agent_list_single_g_does_not_move_or_leak_into_the_next_key() {
        let mut app = many_agents_app();
        app.agent_list.selected = 5;
        key(&mut app, 'g');
        assert_eq!(app.agent_list.selected, 5);
        key(&mut app, 'j');
        assert_eq!(app.agent_list.selected, 6);
        key(&mut app, 'g');
        assert_eq!(app.agent_list.selected, 6);
    }

    #[test]
    fn agent_list_search_filters_and_opens_the_matching_session() {
        let mut app = app();
        app.agent_list.open = true;
        for branch in ["auth", "billing"] {
            let cwd = PathBuf::from(format!("/tmp/{branch}"));
            app.agent_list.worktrees.push((cwd.clone(), branch.into()));
            app.agent_list.sessions.push(AgentSession {
                identity: branch.into(),
                cwd,
                state: "working".into(),
                started_at: 0,
                in_window: false,
            });
        }
        key(&mut app, '/');
        for c in "BILL".chars() {
            key(&mut app, c);
        }
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(app.attach_background_agent.is_none());
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(app.attach_background_agent.as_deref(), Some("billing"));
    }

    #[test]
    fn agent_list_search_matches_pr_and_path_and_keeps_refresh_selection() {
        let mut app = app();
        let dir = tempfile::tempdir().unwrap();
        let cwd = dir.path().canonicalize().unwrap();
        app.agent_list.open = true;
        app.agent_list.worktrees = vec![(cwd.clone(), "feat/billing".into())];
        let session = |identity: &str| AgentSession {
            identity: identity.into(),
            cwd: cwd.clone(),
            state: "blocked".into(),
            started_at: 0,
            in_window: false,
        };
        let mut pr = PullRequest::for_test("owner", "repo", 42);
        pr.head_ref_name = "feat/billing".into();
        pr.title = "Fix 日本語 checkout".into();
        app.pull_requests.push(pr);
        app.apply_agent_list_sessions(vec![session("first"), session("second")]);
        for query in [
            "#42",
            "CHECKOUT",
            "日本語",
            "billing",
            "blocked",
            &cwd.display().to_string(),
        ] {
            textarea_set(&mut app.agent_list.search.text, query);
            assert_eq!(app.visible_agent_sessions(), vec![0, 1], "{query}");
        }
        app.agent_list.selected = 1;
        app.apply_agent_list_sessions(vec![session("second"), session("first")]);
        assert_eq!(app.agent_list.selected, 0);
        assert_eq!(app.agent_list.sessions[0].identity, "second");
    }

    #[test]
    fn agent_list_search_paste_no_match_and_escape_do_not_act_on_hidden_sessions() {
        let mut app = app();
        app.agent_list.open = true;
        app.agent_list.sessions = vec![AgentSession {
            identity: "only".into(),
            cwd: "/tmp/auth".into(),
            state: "done".into(),
            started_at: 0,
            in_window: false,
        }];
        key(&mut app, '/');
        app.handle_paste("missing\nagent");
        assert_eq!(app.agent_list.search.query(), "missingagent");
        assert!(app.visible_agent_sessions().is_empty());
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(100, 20)).unwrap();
        terminal.draw(|frame| app.draw(frame)).unwrap();
        let text = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect::<String>();
        assert!(text.contains("missingagent"));
        assert!(text.contains("No agents matching \"missingagent\""));
        assert!(!text.contains("/tmp/auth"));
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        key(&mut app, 'j');
        key(&mut app, 'x');
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(app.agent_list.stop_target.is_none());
        assert!(app.attach_background_agent.is_none());
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert!(app.agent_list.open);
        assert_eq!(app.agent_list.selected, 0);
        assert_eq!(app.visible_agent_sessions(), vec![0]);
    }

    #[test]
    fn tab_opens_agent_list_from_the_pr_list_without_a_pull_request() {
        let mut app = app();
        app.handle_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE));
        assert!(app.agent_list.open);
        assert_eq!(app.active_overlay(), Some(OverlayState::AgentList));
        assert!(app.pull_requests.is_empty());
        assert!(
            app.available_root_hints()
                .iter()
                .any(|hint| hint.keys == "Tab")
        );
    }

    #[test]
    fn tab_returns_from_agents_to_the_same_pr_selection() {
        let mut app = app();
        app.selected_index = 4;
        app.handle_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE));
        app.handle_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE));
        assert!(!app.agent_list.open);
        assert!(matches!(app.screen, Screen::List));
        assert_eq!(app.selected_index, 4);
    }

    #[test]
    fn agent_list_bl_works_from_github_review_but_not_local_mode_or_tab() {
        for focus in [DiffFocus::FileList, DiffFocus::DiffContent] {
            let mut app = app();
            app.screen = Screen::Review(0);
            app.diff_focus = focus;
            key(&mut app, 'b');
            assert!(
                app.available_prefix_hints(PendingPrefix::Agent)
                    .iter()
                    .any(|hint| hint.keys == "l")
            );
            key(&mut app, 'l');
            assert!(app.agent_list.open);

            let mut tab_app = app;
            tab_app.agent_list.open = false;
            tab_app.handle_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE));
            assert!(!tab_app.agent_list.open);

            let mut local_app = super::tests::app();
            local_app.local_mode = true;
            local_app.screen = Screen::Review(0);
            local_app.diff_focus = focus;
            key(&mut local_app, 'b');
            assert!(
                !local_app
                    .available_prefix_hints(PendingPrefix::Agent)
                    .iter()
                    .any(|hint| hint.keys == "l")
            );
            key(&mut local_app, 'l');
            assert!(!local_app.agent_list.open);
            local_app.handle_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE));
            assert!(!local_app.agent_list.open);
        }
    }

    #[test]
    fn agent_list_opens_without_a_pull_request_in_list() {
        let mut app = app();
        assert!(app.pull_requests.is_empty());
        assert!(
            app.available_prefix_hints(PendingPrefix::Agent)
                .iter()
                .any(|hint| hint.keys == "l")
        );
        key(&mut app, 'b');
        key(&mut app, 'l');
        assert!(app.agent_list.open);
        assert_eq!(app.active_overlay(), Some(OverlayState::AgentList));
        assert_eq!(app.keymap_context(), KeymapContext::AgentList);
    }

    #[test]
    fn agent_list_initial_prompt_keeps_the_selected_worktree_after_selection_changes() {
        let mut app = app();
        app.agent_list.open = true;
        app.agent_list.choosing_worktree = true;
        app.agent_list.worktrees = vec![
            ("/tmp/one".into(), "one".into()),
            ("/tmp/two".into(), "two".into()),
        ];
        key(&mut app, 'j');
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(app.agent_instruction_popup);
        assert_eq!(
            app.worktree_agent_launch_target.as_ref().unwrap().path,
            PathBuf::from("/tmp/two")
        );
        assert!(app.agent_instruction_launch_target.is_none());
        app.agent_list.selected = 0;
        key(&mut app, 'x');
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert!(app.worktree_agent_launch_target.is_none());
        assert!(app.agent_list.open);
        assert!(app.agent_list.launch.is_none());
        assert!(app.pull_requests.is_empty());
    }

    #[test]
    fn agent_list_filters_sessions_by_checkout_and_preserves_selection_during_refresh() {
        let mut app = app();
        let dir = tempfile::tempdir().unwrap();
        let cwd = dir.path().canonicalize().unwrap();
        app.agent_list.worktrees = vec![(cwd.clone(), "feature".into())];
        let first = AgentSession {
            identity: "first".into(),
            cwd: cwd.clone(),
            state: "blocked".into(),
            started_at: 0,
            in_window: false,
        };
        let second = AgentSession {
            identity: "second".into(),
            cwd: cwd.clone(),
            state: "done".into(),
            started_at: 0,
            in_window: false,
        };
        let unrelated = AgentSession {
            identity: "unrelated".into(),
            cwd: "/missing/another-repo".into(),
            state: "working".into(),
            started_at: 0,
            in_window: false,
        };
        app.apply_agent_list_sessions(vec![first.clone(), second.clone(), unrelated.clone()]);
        assert_eq!(app.agent_list.sessions.len(), 2);
        app.agent_list.selected = 1;
        app.apply_agent_list_sessions(vec![second.clone(), first, unrelated]);
        assert_eq!(app.agent_list.selected, 0);
        assert_eq!(app.agent_list.sessions[0], second);
        app.agent_list.open = true;
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(app.attach_background_agent.as_deref(), Some("second"));
        assert!(!app.background_agent_window_requested);
        key(&mut app, 'x');
        key(&mut app, 'n');
        assert!(app.agent_list.stop_target.is_none());
        assert!(!app.agent_list.choosing_worktree);
    }

    #[tokio::test]
    async fn agent_list_unchanged_background_refresh_does_not_request_redraw() {
        let mut app = app();
        app.agent_list.open = true;
        app.agent_list.last_refresh = Some(std::time::Instant::now());

        // Initial load marks the list loaded and requests a redraw.
        app.agent_list.refresh = Some(tokio::spawn(async { Ok(Vec::new()) }));
        while !app.agent_list.refresh.as_ref().unwrap().is_finished() {
            tokio::task::yield_now().await;
        }
        assert!(app.poll_agent_list().await);

        // Subsequent unchanged background refresh stays silent.
        app.agent_list.refresh = Some(tokio::spawn(async { Ok(Vec::new()) }));
        while !app.agent_list.refresh.as_ref().unwrap().is_finished() {
            tokio::task::yield_now().await;
        }
        assert!(!app.poll_agent_list().await);
    }

    #[tokio::test]
    async fn agent_list_retains_launch_failure_after_a_successful_refresh() {
        let mut app = app();
        app.agent_list.open = true;
        app.agent_list.last_refresh = Some(std::time::Instant::now());
        app.agent_list.launch = Some(tokio::spawn(async { anyhow::bail!("launch denied") }));
        app.agent_list.refresh = Some(tokio::spawn(async { Ok(Vec::new()) }));
        while !app.agent_list.launch.as_ref().unwrap().is_finished()
            || !app.agent_list.refresh.as_ref().unwrap().is_finished()
        {
            tokio::task::yield_now().await;
        }
        assert!(app.poll_agent_list().await);
        assert!(
            app.agent_list
                .error
                .as_deref()
                .unwrap()
                .contains("launch denied")
        );
        assert!(app.agent_list.refresh_error.is_none());
    }

    #[tokio::test]
    async fn agent_list_launch_completion_does_not_attach_after_the_list_is_closed() {
        let mut app = app();
        app.agent_list.launch = Some(tokio::spawn(async {
            Ok(LaunchedAgent {
                identity: "rui-agent-worktree:example".into(),
                created: true,
                initial_prompt_error: None,
            })
        }));
        while !app.agent_list.launch.as_ref().unwrap().is_finished() {
            tokio::task::yield_now().await;
        }
        assert!(app.poll_agent_list().await);
        assert!(app.attach_background_agent.is_none());
        assert!(
            app.available_background_agents
                .contains("rui-agent-worktree:example")
        );
    }

    #[test]
    fn agent_list_renders_before_pr_creation_and_in_a_small_terminal() {
        let mut app = app();
        app.agent_list.open = true;
        app.agent_list.sessions = vec![AgentSession {
            identity: "rui-agent-worktree:example".into(),
            cwd: "/tmp/feature".into(),
            state: "blocked".into(),
            started_at: 0,
            in_window: false,
        }];
        app.agent_list.worktrees = vec![("/tmp/feature".into(), "feature".into())];
        for (width, height) in [(120, 40), (20, 8), (1, 1)] {
            let mut terminal =
                ratatui::Terminal::new(ratatui::backend::TestBackend::new(width, height)).unwrap();
            terminal.draw(|frame| app.draw(frame)).unwrap();
            if width == 120 {
                let text = terminal
                    .backend()
                    .buffer()
                    .content()
                    .iter()
                    .map(|cell| cell.symbol())
                    .collect::<String>();
                assert!(text.contains("Agents"), "{text}");
                assert!(text.contains("input needed"), "{text}");
                assert!(text.contains("feature"), "{text}");
                assert!(text.contains("/tmp/feature"), "{text}");
                assert!(text.contains("n start"), "{text}");
                assert!(text.contains("Tab PRs"), "{text}");
                assert!(!text.contains("fetching pull requests"), "{text}");
                let border = &terminal.backend().buffer()[(0, 1)];
                assert_eq!(border.symbol(), "╭");
                assert_eq!(border.fg, crate::ui::theme::border_focused());
                let cells = terminal.backend().buffer().content();
                let marker = cells.iter().find(|cell| cell.symbol() == "▶").unwrap();
                assert_eq!(marker.fg, crate::ui::theme::selection_cursor_fg());
                assert_eq!(marker.bg, crate::ui::theme::selected_row_bg());
                assert!(marker.modifier.contains(ratatui::style::Modifier::BOLD));
                let path = cells
                    .windows(4)
                    .find(|cells| {
                        cells.iter().map(|cell| cell.symbol()).collect::<String>() == "/tmp"
                    })
                    .unwrap();
                assert_eq!(path[0].fg, crate::ui::theme::text_muted());
            }
        }
    }

    #[test]
    fn agent_session_pr_matches_encoded_identity_and_branch_fallback() {
        let mut app = app();
        let mut pr = PullRequest::for_test("org.name", "my_repo", 77);
        pr.head_ref_name = "feat/smooth".into();
        let mut local_pr = PullRequest::for_test("owner", "repo", 88);
        local_pr.head_ref_name = "feat/worktree".into();
        app.pull_requests = vec![pr, local_pr];
        app.agent_list.worktrees = vec![("/tmp/wt".into(), "feat/worktree".into())];

        let encoded_session = AgentSession {
            identity: rui_core::background_agent::agent_identity("org.name", "my_repo", 77),
            cwd: "/tmp/other".into(),
            state: "working".into(),
            started_at: 0,
            in_window: false,
        };
        assert_eq!(
            app.agent_session_pr(&encoded_session).map(|p| p.number),
            Some(77)
        );

        let branch_session = AgentSession {
            identity: "rui-agent-worktree:wt".into(),
            cwd: "/tmp/wt".into(),
            state: "working".into(),
            started_at: 0,
            in_window: false,
        };
        assert_eq!(
            app.agent_session_pr(&branch_session).map(|p| p.number),
            Some(88)
        );

        app.agent_list.sessions = vec![encoded_session, branch_session];
        assert_eq!(app.visible_agent_sessions(), vec![0, 1]);
    }

    #[test]
    fn agent_list_d_requests_detach_for_selected_visible_session() {
        let mut app = app();
        app.agent_list.open = true;
        app.agent_list.sessions = vec![AgentSession {
            identity: "rui-agent-owner/repo-1".into(),
            cwd: "/tmp/auth".into(),
            state: "working".into(),
            started_at: 0,
            in_window: true,
        }];
        key(&mut app, 'd');
        assert_eq!(
            app.detach_background_agent.as_deref(),
            Some("rui-agent-owner/repo-1")
        );

        app.detach_background_agent = None;
        app.agent_list.choosing_worktree = true;
        key(&mut app, 'd');
        assert!(app.detach_background_agent.is_none());

        app.agent_list.choosing_worktree = false;
        textarea_set(&mut app.agent_list.search.text, "missing");
        key(&mut app, 'd');
        assert!(app.detach_background_agent.is_none());
    }
}
