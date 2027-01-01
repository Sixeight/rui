use super::background_agent::{
    AgentBackendSpec, LaunchedAgent, agent_backend_for_spec, agent_identity,
};
use super::run_tasks::{BgTasks, PullRequestKey};
use super::*;
use anyhow::Context;
use crossterm::event::{KeyCode, KeyEvent};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct AgentTarget {
    pub(super) key: PullRequestKey,
    pub(super) branch: String,
    pub(super) initial_prompt: Option<String>,
    pub(super) fetch_remote: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RunningAgentOption {
    pub(crate) identity: String,
    pub(crate) label: String,
    pub(crate) state: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SendPromptState {
    pub(crate) targets: Vec<RunningAgentOption>,
    pub(crate) selected: usize,
    pub(crate) context: super::agent_context::ScreenContext,
    pub(crate) clear_line_selection_on_send: bool,
    pub(crate) loading_targets: bool,
    pub(crate) target_error: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct PendingAgentPromptSend {
    pub(super) identity: String,
    pub(super) label: String,
    pub(super) prompt: String,
}

enum FetchRemoteResolution {
    Ready(AgentTarget),
    OpenedPopup,
    Deferred(AgentTarget),
}

const AGENT_AWAITING_INPUT: &str = "blocked";

impl App {
    pub(super) fn agent_backend_spec(&self) -> AgentBackendSpec {
        AgentBackendSpec::from(&self.config.agent)
    }

    pub(super) fn agent_backend(&self) -> Box<dyn rui_core::background_agent::AgentBackend> {
        agent_backend_for_spec(&self.agent_backend_spec())
    }

    pub(super) fn background_agent_identity_for_pr(&self, pr: &PullRequest) -> Option<String> {
        if self.local_mode || self.available_background_agents.is_empty() {
            return None;
        }
        let identity = agent_identity(&pr.owner, &pr.repo, pr.number);
        if self.available_background_agents.contains(&identity) {
            return Some(identity);
        }
        if pr.owner != self.local_repo.owner || pr.repo != self.local_repo.repo {
            return None;
        }
        self.local_worktrees
            .iter()
            .filter(|(_, branch)| *branch == pr.head_ref_name)
            .map(|(path, _)| super::background_agent::worktree_agent_identity(path))
            .find(|identity| self.available_background_agents.contains(identity))
    }

    pub(super) fn background_agent_animation_visible(&self) -> bool {
        if self.agent_list.open {
            return !self.agent_list.choosing_worktree
                && self
                    .agent_list
                    .sessions
                    .iter()
                    .any(|session| session.state == "working");
        }
        if !self
            .background_agent_states
            .values()
            .any(|state| state == "working")
        {
            return false;
        }
        let working = |index: usize| {
            self.pull_requests
                .get(index)
                .is_some_and(|pr| self.background_agent_state(pr) == Some("working"))
        };
        match self.screen {
            Screen::List => self.visible_prs().iter().any(|&index| working(index)),
            Screen::Review(index) => working(index),
        }
    }

    pub fn has_available_background_agents(&self) -> bool {
        !self.local_mode && !self.available_background_agents.is_empty()
    }

    pub fn background_agent_available(&self, pr: &PullRequest) -> bool {
        self.background_agent_identity_for_pr(pr).is_some()
    }

    pub fn background_agent_in_window(&self, pr: &PullRequest) -> bool {
        self.background_agent_identity_for_pr(pr)
            .is_some_and(|identity| self.window_attached_background_agents.contains(&identity))
    }

    pub fn background_agent_state(&self, pr: &PullRequest) -> Option<&str> {
        let identity = self.background_agent_identity_for_pr(pr)?;
        self.background_agent_states
            .get(&identity)
            .map(String::as_str)
    }

    pub(super) fn mark_background_agent_window_state(&mut self, identity: &str, in_window: bool) {
        if in_window {
            self.window_attached_background_agents
                .insert(identity.to_string());
        } else {
            self.window_attached_background_agents.remove(identity);
        }
        for session in &mut self.agent_list.sessions {
            if session.identity == identity {
                session.in_window = in_window;
            }
        }
        self.request_agent_list_refresh();
    }

    pub(super) fn agent_awaits_input(&self, pr: &PullRequest) -> bool {
        self.background_agent_state(pr) == Some(AGENT_AWAITING_INPUT)
    }

    pub(super) fn awaiting_input_agents(&self) -> Vec<usize> {
        if !self
            .background_agent_states
            .values()
            .any(|state| state == AGENT_AWAITING_INPUT)
        {
            return Vec::new();
        }
        (0..self.pull_requests.len())
            .filter(|&index| self.agent_awaits_input(&self.pull_requests[index]))
            .collect()
    }

    pub(super) fn forget_background_agent(&mut self, identity: &str) {
        let awaiting_input = self.awaiting_input_agents();
        self.available_background_agents.remove(identity);
        self.background_agent_states.remove(identity);
        self.window_attached_background_agents.remove(identity);
        self.clamp_list_selection_if_changed(&awaiting_input);
    }

    pub(super) fn clamp_list_selection_if_changed(&mut self, awaiting_input: &[usize]) {
        if matches!(self.screen, Screen::List) && self.awaiting_input_agents() != awaiting_input {
            self.clamp_selection();
        }
    }

    pub(super) fn attach_background_agent_if_running(&mut self) -> bool {
        let pr = match self.screen {
            Screen::Review(index) => self.pull_requests.get(index),
            Screen::List => self.pull_requests.get(self.selected_index),
        };
        let Some(identity) = pr.and_then(|pr| self.background_agent_identity_for_pr(pr)) else {
            return false;
        };
        self.attach_background_agent = Some(identity);
        self.background_agent_window_requested = false;
        true
    }

    pub(super) fn request_background_agent_detach(&mut self) {
        let index = match self.screen {
            Screen::Review(index) => index,
            Screen::List => self.selected_index,
        };
        let Some(pr) = self.pull_requests.get(index) else {
            return;
        };
        let Some(identity) = self.background_agent_identity_for_pr(pr) else {
            self.set_flash_message(format!("No background Agent session for PR #{}", pr.number));
            return;
        };
        self.detach_background_agent = Some(identity);
    }

    pub(super) fn request_background_agent_stop(&mut self) {
        let index = match self.screen {
            Screen::Review(index) => index,
            Screen::List => self.selected_index,
        };
        let Some(pr) = self.pull_requests.get(index) else {
            return;
        };
        let Some(identity) = self.background_agent_identity_for_pr(pr) else {
            self.set_flash_message(format!("No background Agent session for PR #{}", pr.number,));
            return;
        };

        self.background_agent_stop_target = Some((identity, pr.number));
    }

    pub(super) fn handle_background_agent_stop_confirm_key(&mut self, key: KeyEvent) -> bool {
        let Some((identity, number)) = self.background_agent_stop_target.as_ref() else {
            return false;
        };
        match key.code {
            KeyCode::Enter | KeyCode::Char('y') => {
                let identity = identity.clone();
                let number = *number;
                self.background_agent_stop_target = None;
                crate::telemetry::record_action("stop_background_agent");
                match self.agent_backend().stop_agent(&identity) {
                    Ok(()) => {
                        self.forget_background_agent(&identity);
                        self.set_flash_message(format!("Stopped background Agent for PR #{number}"))
                    }
                    Err(error) => self.set_error_flash_message(format!(
                        "Could not stop background Agent for PR #{number}: {error:#}"
                    )),
                }
            }
            KeyCode::Esc | KeyCode::Char('n') | KeyCode::Char('q') => {
                self.background_agent_stop_target = None;
            }
            _ => {}
        }
        true
    }

    pub(super) fn clear_agent_instruction_targets(&mut self) {
        self.agent_instruction_launch_target = None;
        self.worktree_agent_launch_target = None;
        self.repo_agent_one_shot_prompt = false;
        self.agent_prompt_send_state = None;
        self.agent_prompt_targets_refresh_requested = false;
        self.agent_list.worktree_form = None;
    }

    pub(super) fn handle_background_agent_instruction_key(&mut self, key: KeyEvent) -> bool {
        if !self.agent_instruction_popup {
            return false;
        }

        match key.code {
            KeyCode::Esc => {
                self.agent_instruction_popup = false;
                self.clear_agent_instruction_targets();
                self.agent_instruction = TextArea::default();
            }
            KeyCode::Tab | KeyCode::BackTab => {
                if let Some(state) = self.agent_prompt_send_state.as_mut() {
                    if state.targets.len() > 1 {
                        if key.code == KeyCode::BackTab {
                            state.selected = state
                                .selected
                                .checked_sub(1)
                                .unwrap_or(state.targets.len() - 1);
                        } else {
                            state.selected = (state.selected + 1) % state.targets.len();
                        }
                    }
                } else if !self.repo_agent_one_shot_prompt
                    && self.worktree_agent_instruction_label().is_none()
                {
                    self.cycle_background_agent_instruction_template(key.code == KeyCode::BackTab);
                }
            }
            KeyCode::Enter if !is_newline_key(key) => {
                let instruction = textarea_text(&self.agent_instruction);
                if let Some(state) = self.agent_prompt_send_state.as_ref() {
                    if instruction.trim().is_empty() {
                        self.agent_prompt_send_state = None;
                        self.agent_prompt_targets_refresh_requested = false;
                        self.agent_instruction_popup = false;
                        self.agent_instruction = TextArea::default();
                        self.set_flash_message("Cancelled empty Agent prompt".into());
                        return true;
                    }
                    if state.loading_targets && state.targets.is_empty() {
                        self.set_flash_message("Loading running Agents…".into());
                        return true;
                    }
                    if state.targets.is_empty() {
                        let message = state
                            .target_error
                            .clone()
                            .unwrap_or_else(|| "No running background Agent".into());
                        self.set_error_flash_message(message);
                        return true;
                    }
                    let state = self.agent_prompt_send_state.take().unwrap();
                    self.agent_prompt_targets_refresh_requested = false;
                    self.agent_instruction_popup = false;
                    self.agent_instruction = TextArea::default();
                    if let Some(target) = state.targets.get(state.selected) {
                        if state.clear_line_selection_on_send {
                            self.comment_selection_anchor = None;
                        }
                        let prompt = super::agent_context::compose_prompt_with_context(
                            &state.context,
                            &instruction,
                        );
                        self.set_flash_message(format!("Sending prompt to {}", target.label));
                        self.pending_agent_prompt_send = Some(PendingAgentPromptSend {
                            identity: target.identity.clone(),
                            label: target.label.clone(),
                            prompt,
                        });
                    }
                    return true;
                }
                if self.repo_agent_one_shot_prompt {
                    self.repo_agent_one_shot_prompt = false;
                    self.agent_instruction_popup = false;
                    self.agent_instruction = TextArea::default();
                    if instruction.trim().is_empty() {
                        self.set_flash_message("Cancelled empty repo Agent instruction".into());
                    } else {
                        self.one_shot_repo_agent_pending = Some(instruction);
                        self.one_shot_repo_agent_running = true;
                        self.set_flash_message("Running one-shot repo Agent".into());
                    }
                    return true;
                }
                if let Some(form) = self.agent_list.worktree_form.take() {
                    let branch = textarea_text(&form.branch).trim().to_string();
                    self.agent_instruction_popup = false;
                    self.agent_instruction = TextArea::default();
                    self.create_agent_worktree(branch, instruction);
                    return true;
                }
                if let Some(target) = self.worktree_agent_launch_target.take() {
                    self.agent_instruction_popup = false;
                    self.agent_instruction = TextArea::default();
                    self.start_worktree_agent(target, instruction);
                    return true;
                }
                if let Some(mut target) = self.agent_instruction_launch_target.take() {
                    target.initial_prompt = (!instruction.trim().is_empty()).then_some(instruction);
                    self.agent_instruction_popup = false;
                    self.agent_instruction = TextArea::default();
                    self.pending_action = Some(PendingAction::LaunchBackgroundAgent(target));
                    return true;
                }
                self.agent_instruction_popup = false;
                self.agent_instruction = TextArea::default();
            }
            _ if is_newline_key(key) => self.agent_instruction.insert_newline(),
            _ => {
                self.agent_instruction.input(key);
            }
        }
        true
    }

    fn agent_prompt_snippets(&self, is_author: bool) -> &[crate::config::AgentPromptSnippet] {
        if is_author {
            &self.config.snippets.agent_authored_pr
        } else {
            &self.config.snippets.agent_review_pr
        }
    }

    fn cycle_background_agent_instruction_template(&mut self, reverse: bool) {
        let is_author = self
            .agent_instruction_launch_target
            .as_ref()
            .is_some_and(|target| {
                self.pull_requests.iter().any(|pr| {
                    pr.owner == target.key.0
                        && pr.repo == target.key.1
                        && pr.number == target.key.2
                        && pr.is_author
                })
            });
        let templates = self.agent_prompt_snippets(is_author);
        if templates.is_empty() {
            return;
        }
        let current = textarea_text(&self.agent_instruction);
        let current_index = templates
            .iter()
            .position(|template| current == template.prompt);
        let next_index = match current_index {
            Some(index) if reverse => index.checked_sub(1).unwrap_or(templates.len() - 1),
            Some(index) => (index + 1) % templates.len(),
            None if current.is_empty() && reverse => templates.len() - 1,
            None if current.is_empty() => 0,
            None => return,
        };
        let prompt = templates[next_index].prompt.clone();
        textarea_set(&mut self.agent_instruction, &prompt);
        self.agent_instruction
            .move_cursor(ratatui_textarea::CursorMove::End);
    }

    async fn stop_merged_background_agents(&mut self, bg_tasks: &mut BgTasks) -> bool {
        let mut changed = false;
        if bg_tasks
            .background_agent_cleanup
            .as_ref()
            .is_some_and(|handle| handle.is_finished())
            && let Some(handle) = bg_tasks.background_agent_cleanup.take()
        {
            match handle.await {
                Ok(Ok(results)) => {
                    for (identity, result) in results {
                        match result {
                            Ok(true) => {
                                self.forget_background_agent(&identity);
                                if self.attach_background_agent.as_deref() == Some(&identity) {
                                    self.attach_background_agent = None;
                                    self.finish_agent_switch(None);
                                }
                                self.set_flash_message(format!(
                                    "Stopped background Agent for merged PR ({identity})"
                                ));
                            }
                            Ok(false) => {}
                            Err(error) => self.set_error_flash_message(format!(
                                "Could not check or stop background Agent ({identity}): {error:#}"
                            )),
                        }
                    }
                }
                Ok(Err(error)) => self.set_error_flash_message(format!(
                    "Could not check Agents for merged PRs: {error:#}"
                )),
                Err(error) => {
                    crate::telemetry::record_join_error("background_agent_cleanup", &error);
                    self.set_error_flash_message(format!("Agent merge check failed: {error}"));
                }
            }
            changed = true;
        }
        if bg_tasks.background_agent_cleanup.is_none()
            && !self.available_background_agents.is_empty()
            && (!self.merged_background_agents.is_empty()
                || bg_tasks
                    .last_background_agent_merge_check
                    .is_none_or(|last| last.elapsed() >= std::time::Duration::from_secs(30)))
        {
            let backend_spec = self.agent_backend_spec();
            let merged = std::mem::take(&mut self.merged_background_agents);
            bg_tasks.last_background_agent_merge_check = Some(std::time::Instant::now());
            bg_tasks.background_agent_cleanup = Some(crate::telemetry::spawn_blocking_result(
                "background_agent_cleanup",
                move || {
                    agent_backend_for_spec(&backend_spec)
                        .stop_merged_agents(&merged, &mut github::client::fetch_pr_merged)
                },
            ));
        }
        changed
    }

    fn publish_repo_status(&mut self) {
        if self.loading || self.pr_list_fetched_at == 0 {
            return;
        }
        let LocalRepo { owner, repo, .. } = &self.local_repo;
        if let Some(writer) = self.repo_status.as_mut() {
            writer.publish(&rui_core::repo_status::RepoStatus::new(
                owner,
                repo,
                self.pr_list_scope,
                &self.pull_requests,
                &self.inbox_store,
                &self.muted_prs,
                &self.background_agent_states,
                &self.pr_groups,
            ));
        }
    }

    pub(super) async fn refresh_background_agent_status(&mut self, bg_tasks: &mut BgTasks) -> bool {
        if self.local_mode || bg_tasks.background_agent.is_some() {
            return false;
        }
        let mut changed = false;
        if bg_tasks
            .background_agent_status
            .as_ref()
            .is_some_and(|handle| handle.is_finished())
            && let Some(handle) = bg_tasks.background_agent_status.take()
        {
            let (snapshot, listed) = match handle.await {
                Ok(Ok(snapshot)) => (snapshot, true),
                Ok(Err(_)) => (
                    super::background_agent::AgentStatusSnapshot::default(),
                    false,
                ),
                Err(error) => {
                    crate::telemetry::record_join_error("background_agent_status", &error);
                    (
                        super::background_agent::AgentStatusSnapshot::default(),
                        false,
                    )
                }
            };
            let available: HashSet<String> = snapshot.states.keys().cloned().collect();
            let window_attached = if !listed {
                HashSet::new()
            } else if snapshot.reports_window_attachment {
                snapshot.window_attached
            } else {
                self.window_attached_background_agents
                    .iter()
                    .filter(|identity| available.contains(*identity))
                    .cloned()
                    .collect()
            };
            changed = self.available_background_agents != available
                || self.background_agent_states != snapshot.states
                || self.window_attached_background_agents != window_attached;
            let awaiting_input = self.awaiting_input_agents();
            self.available_background_agents = available;
            self.background_agent_states = snapshot.states;
            self.window_attached_background_agents = window_attached;
            self.clamp_list_selection_if_changed(&awaiting_input);
            if listed {
                self.publish_repo_status();
            }
        }
        if bg_tasks.background_agent_status.is_none()
            && bg_tasks
                .last_background_agent_check
                .is_none_or(|last| last.elapsed() >= std::time::Duration::from_secs(2))
        {
            let backend_spec = self.agent_backend_spec();
            bg_tasks.last_background_agent_check = Some(std::time::Instant::now());
            bg_tasks.background_agent_status = Some(crate::telemetry::spawn_blocking_result(
                "background_agent_status",
                move || agent_backend_for_spec(&backend_spec).agent_status_snapshot(),
            ));
        }
        changed | self.stop_merged_background_agents(bg_tasks).await
    }

    pub(super) fn request_background_agent(&mut self) {
        if self.local_mode {
            self.set_flash_message("Background agents require a pull request".to_string());
            return;
        }
        let index = match self.screen {
            Screen::Review(index) => index,
            Screen::List => self.selected_index,
        };
        let Some(pr) = self.pull_requests.get(index) else {
            return;
        };
        let target = AgentTarget {
            key: (pr.owner.clone(), pr.repo.clone(), pr.number),
            branch: pr.head_ref_name.clone(),
            initial_prompt: None,
            fetch_remote: None,
        };
        let prompt = self
            .agent_prompt_snippets(pr.is_author)
            .iter()
            .find(|snippet| snippet.when.is_some_and(|when| when.matches(pr)))
            .map(|snippet| snippet.prompt.clone());
        self.clear_agent_instruction_targets();
        self.agent_instruction_launch_target = Some(target);
        self.agent_instruction = TextArea::default();
        if let Some(prompt) = prompt {
            textarea_set(&mut self.agent_instruction, &prompt);
            self.agent_instruction
                .move_cursor(ratatui_textarea::CursorMove::End);
        }
        self.agent_instruction_popup = true;
    }

    pub(super) fn handle_background_agent_action(
        &mut self,
        bg_tasks: &mut BgTasks,
        target: AgentTarget,
    ) {
        if self.local_repo.root.as_os_str().is_empty() {
            self.set_error_flash_message(
                "Cannot create a checkout outside a local git repository".to_string(),
            );
            return;
        }
        if target.key.0 != self.local_repo.owner || target.key.1 != self.local_repo.repo {
            self.set_error_flash_message(format!(
                "Cannot create a checkout for {}/{} from the local {}/{} repository",
                target.key.0, target.key.1, self.local_repo.owner, self.local_repo.repo,
            ));
            return;
        }
        if bg_tasks.local_checkout.is_some()
            || bg_tasks.background_agent.is_some()
            || self.active_operation.is_some()
            || self.local_checkout_loading()
            || self.fetch_remote_popup.is_some()
            || (!bg_tasks.queued_background_agents.is_empty() && target.fetch_remote.is_none())
        {
            self.set_flash_message(format!("Queued Agent for PR #{}", target.key.2));
            if target.fetch_remote.is_some() {
                bg_tasks.queued_background_agents.push_front(target);
            } else {
                bg_tasks.queued_background_agents.push_back(target);
            }
            return;
        }
        match self.resolve_background_agent_fetch_remote(target, true) {
            FetchRemoteResolution::Ready(target) => self.start_background_agent(bg_tasks, target),
            FetchRemoteResolution::OpenedPopup => {}
            FetchRemoteResolution::Deferred(target) => {
                bg_tasks.queued_background_agents.push_front(target);
            }
        }
    }

    fn resolve_background_agent_fetch_remote(
        &mut self,
        mut target: AgentTarget,
        allow_popup: bool,
    ) -> FetchRemoteResolution {
        if target.fetch_remote.is_some()
            || local::worktree_path_for_branch(&self.local_repo, &target.branch).is_some()
        {
            return FetchRemoteResolution::Ready(target);
        }
        let remotes = local::remote_names(&self.local_repo.root).unwrap_or_default();
        match remotes.as_slice() {
            [remote] => {
                target.fetch_remote = Some(remote.clone());
                FetchRemoteResolution::Ready(target)
            }
            [] => {
                target.fetch_remote = Some("origin".into());
                FetchRemoteResolution::Ready(target)
            }
            _ if !allow_popup => FetchRemoteResolution::Deferred(target),
            _ => {
                self.fetch_remote_popup = Some(super::fetch_remote::FetchRemotePopup::new(
                    remotes,
                    super::fetch_remote::FetchRemoteContinuation::BackgroundAgent(target),
                ));
                FetchRemoteResolution::OpenedPopup
            }
        }
    }

    fn start_background_agent(&mut self, bg_tasks: &mut BgTasks, target: AgentTarget) {
        if let Some(handle) = bg_tasks.background_agent_status.take() {
            handle.abort();
        }
        bg_tasks.last_background_agent_check = None;
        let local_repo = self.local_repo.clone();
        let request = target.clone();
        let remote = request
            .fetch_remote
            .clone()
            .unwrap_or_else(|| "origin".to_string());
        self.start_operation(ActiveOperation::PreparingLaunchWorktree);
        let progress = self.operation_progress.clone();
        let backend_spec = self.agent_backend_spec();
        let handle =
            crate::telemetry::spawn_blocking_result("launch_background_agent", move || {
                let log = |message: &str| {
                    if let Ok(mut progress) = progress.lock() {
                        *progress = message.to_string();
                    }
                };
                let worktree = local::ensure_pull_request_worktree(
                    &local_repo,
                    &request.branch,
                    request.key.2,
                    &remote,
                    &log,
                )?;
                log("Starting background agent");
                let backend = agent_backend_for_spec(&backend_spec);
                let launched = backend.launch_with_initial_prompt(
                    &request.key.0,
                    &request.key.1,
                    request.key.2,
                    &worktree,
                    &request.branch,
                    request.initial_prompt.as_deref(),
                )?;
                if launched.created {
                    super::background_agent::sync_rex_agent_theme(
                        backend.as_ref(),
                        &launched.identity,
                    );
                }
                Ok(launched)
            });
        bg_tasks.background_agent = Some((handle, target));
    }

    fn complete_background_agent(&mut self, target: AgentTarget, result: Result<LaunchedAgent>) {
        self.finish_local_checkout_operation();
        self.refresh_local_worktrees();
        match result {
            Ok(agent) => {
                self.available_background_agents
                    .insert(agent.identity.clone());
                let prompt_error = agent
                    .initial_prompt_error
                    .map(|error| format!("; initial prompt not sent: {error}"))
                    .unwrap_or_default();
                self.set_flash_message(format!(
                    "Agent {} for PR #{} (ba to open){prompt_error}",
                    if agent.created {
                        "started"
                    } else {
                        "available"
                    },
                    target.key.2,
                ));
            }
            Err(error) => {
                self.set_error_flash_message(format!("Agent for PR #{}: {error:#}", target.key.2));
            }
        }
    }

    pub(super) async fn poll_background_agent(&mut self, bg_tasks: &mut BgTasks) -> bool {
        let mut changed = false;
        if bg_tasks
            .background_agent
            .as_ref()
            .is_some_and(|(handle, _)| handle.is_finished())
            && let Some((handle, target)) = bg_tasks.background_agent.take()
        {
            let result = match handle.await {
                Ok(result) => result,
                Err(error) => {
                    crate::telemetry::record_join_error("launch_background_agent", &error);
                    Err(error.into())
                }
            };
            self.complete_background_agent(target, result);
            changed = true;
        }
        if bg_tasks.background_agent.is_none()
            && bg_tasks.local_checkout.is_none()
            && self.active_operation.is_none()
            && !self.local_checkout_loading()
            && self.fetch_remote_popup.is_none()
            && let Some(target) = bg_tasks.queued_background_agents.pop_front()
        {
            let allow_popup = !self.is_text_input_active();
            match self.resolve_background_agent_fetch_remote(target, allow_popup) {
                FetchRemoteResolution::Ready(target) => {
                    self.start_background_agent(bg_tasks, target);
                    changed = true;
                }
                FetchRemoteResolution::OpenedPopup => {
                    changed = true;
                }
                FetchRemoteResolution::Deferred(target) => {
                    bg_tasks.queued_background_agents.push_front(target);
                }
            }
        }
        changed
    }

    pub(super) fn request_one_shot_repo_agent(&mut self) {
        if self.local_mode {
            self.set_error_flash_message("The repo Agent needs GitHub mode".into());
            return;
        }
        if self.one_shot_repo_agent_running || self.one_shot_repo_agent_pending.is_some() {
            self.set_flash_message("A one-shot repo Agent is already running".into());
            return;
        }
        self.clear_agent_instruction_targets();
        self.repo_agent_one_shot_prompt = true;
        self.agent_instruction = TextArea::default();
        self.agent_instruction_popup = true;
    }

    fn complete_one_shot_repo_agent(&mut self, result: Result<String>) {
        self.one_shot_repo_agent_running = false;
        match result {
            Ok(output) => {
                let sanitized = sanitize_one_shot_response(&output);
                let full = if sanitized.is_empty() {
                    "Done".to_string()
                } else {
                    sanitized
                };
                let summary = one_shot_summary_line(&full);
                self.record_agent_message(full);
                self.flash_message = Some((
                    format!("Agent: {summary}"),
                    self.tick_count + ONE_SHOT_NOTIFY_TICKS,
                ));
                self.pending_terminal_alerts.push(summary);
            }
            Err(error) => {
                let message = format!("Repo Agent failed: {error:#}");
                self.record_agent_message(message.clone());
                self.set_error_flash_message(message);
            }
        }
    }

    pub(super) async fn poll_one_shot_repo_agent(&mut self, bg_tasks: &mut BgTasks) -> bool {
        if bg_tasks
            .one_shot_repo_agent
            .as_ref()
            .is_some_and(JoinHandle::is_finished)
            && let Some(handle) = bg_tasks.one_shot_repo_agent.take()
        {
            let result = match handle.await {
                Ok(result) => result,
                Err(error) => {
                    crate::telemetry::record_join_error("one_shot_repo_agent", &error);
                    Err(error.into())
                }
            };
            self.complete_one_shot_repo_agent(result);
            return true;
        }
        if bg_tasks.one_shot_repo_agent.is_none()
            && let Some(prompt) = self.one_shot_repo_agent_pending.take()
        {
            let LocalRepo { root, owner, repo } = self.local_repo.clone();
            let Some(status) = rui_core::repo_status::status_path(&owner, &repo) else {
                self.complete_one_shot_repo_agent(Err(anyhow::anyhow!(
                    "Could not resolve the PR status path"
                )));
                return true;
            };
            let command = match self
                .agent_backend()
                .repo_agent_one_shot_command(&owner, &repo, &root, &status, &prompt)
            {
                Ok(command) => command,
                Err(error) => {
                    self.complete_one_shot_repo_agent(Err(error));
                    return true;
                }
            };
            self.one_shot_repo_agent_running = true;
            bg_tasks.one_shot_repo_agent = Some(tokio::spawn(async move {
                run_one_shot_repo_agent_command(&command).await
            }));
            return true;
        }
        self.one_shot_repo_agent_running
    }

    fn running_agent_label_with_cwd(
        &self,
        identity: &str,
        cwd: Option<&std::path::Path>,
    ) -> String {
        if rui_core::background_agent::is_repo_agent(identity) {
            return "Repo Agent".to_string();
        }
        if let Some((owner, repo, number)) =
            rui_core::background_agent::agent_pull_request(identity)
        {
            if !self.local_mode
                && let Some(pr) = self
                    .pull_requests
                    .iter()
                    .find(|pr| pr.owner == owner && pr.repo == repo && pr.number == number)
                && !pr.head_ref_name.is_empty()
            {
                return format!("PR #{number} ({})", pr.head_ref_name);
            }
            if let Some(cwd) = cwd {
                let canonical = cwd.canonicalize().unwrap_or_else(|_| cwd.to_path_buf());
                if let Some((_, branch)) = self
                    .local_worktrees
                    .iter()
                    .find(|(path, _)| path == &canonical)
                {
                    return format!("PR #{number} ({branch})");
                }
            }
            return format!("PR #{number}");
        }
        if let Some((_, branch)) = self
            .local_worktrees
            .iter()
            .find(|(path, _)| super::background_agent::worktree_agent_identity(path) == identity)
        {
            if !self.local_mode
                && let Some(pr) = self.pull_requests.iter().find(|pr| {
                    pr.owner == self.local_repo.owner
                        && pr.repo == self.local_repo.repo
                        && pr.head_ref_name == *branch
                })
            {
                return format!("PR #{} ({branch})", pr.number);
            }
            return format!("Worktree ({branch})");
        }
        if let Some(cwd) = cwd {
            let canonical = cwd.canonicalize().unwrap_or_else(|_| cwd.to_path_buf());
            if let Some((_, branch)) = self
                .local_worktrees
                .iter()
                .find(|(path, _)| path == &canonical)
            {
                return format!("Worktree ({branch})");
            }
            if let Some(name) = canonical.file_name().and_then(|n| n.to_str()) {
                return format!("Agent ({name})");
            }
        }
        identity.to_string()
    }

    pub(super) fn running_agent_prompt_targets(&self) -> Vec<RunningAgentOption> {
        self.running_agent_prompt_targets_with_cwds(&HashMap::new())
    }

    fn running_agent_prompt_targets_with_cwds(
        &self,
        cwds: &HashMap<String, PathBuf>,
    ) -> Vec<RunningAgentOption> {
        let mut all_identities: HashSet<String> = self.available_background_agents.clone();
        if let Some(attached) = self.attached_agent_identity() {
            all_identities.insert(attached);
        }
        if all_identities.is_empty() {
            return Vec::new();
        }

        let visible_identity = self.visible_agent_identity();
        let attached_identity = self.attached_agent_identity();
        let current_pr_identity = match self.screen {
            Screen::Review(index) => self.pull_requests.get(index),
            Screen::List => self.pull_requests.get(self.selected_index),
        }
        .and_then(|pr| self.background_agent_identity_for_pr(pr));

        let canonical_root = (!self.local_repo.root.as_os_str().is_empty()).then(|| {
            self.local_repo
                .root
                .canonicalize()
                .unwrap_or_else(|_| self.local_repo.root.clone())
        });
        let worktree_identity_for_root = canonical_root
            .as_deref()
            .map(super::background_agent::worktree_agent_identity);
        let mut root_cwd_matches: Vec<String> = canonical_root
            .as_ref()
            .map(|root| {
                all_identities
                    .iter()
                    .filter(|identity| {
                        cwds.get(*identity).is_some_and(|cwd| {
                            let canonical = cwd.canonicalize().unwrap_or_else(|_| cwd.clone());
                            &canonical == root
                        })
                    })
                    .cloned()
                    .collect()
            })
            .unwrap_or_default();
        root_cwd_matches.sort_by(|a, b| {
            let a_repo = rui_core::background_agent::is_repo_agent(a);
            let b_repo = rui_core::background_agent::is_repo_agent(b);
            (a_repo, a).cmp(&(b_repo, b))
        });

        let repo_identity = (!self.local_repo.owner.is_empty() && !self.local_repo.repo.is_empty())
            .then(|| {
                rui_core::background_agent::repo_agent_identity(
                    &self.local_repo.owner,
                    &self.local_repo.repo,
                )
            });

        let mut ordered = Vec::new();
        let mut seen = HashSet::new();
        let mut push_identity = |identity: String| {
            if all_identities.contains(&identity) && seen.insert(identity.clone()) {
                let state = self
                    .background_agent_states
                    .get(&identity)
                    .cloned()
                    .unwrap_or_else(|| "idle".to_string());
                let label = self.running_agent_label_with_cwd(
                    &identity,
                    cwds.get(&identity).map(PathBuf::as_path),
                );
                ordered.push(RunningAgentOption {
                    identity,
                    label,
                    state,
                });
            }
        };

        if let Some(id) = visible_identity {
            push_identity(id);
        }
        if let Some(id) = current_pr_identity {
            push_identity(id);
        }
        if let Some(id) = worktree_identity_for_root {
            push_identity(id);
        }
        for id in root_cwd_matches {
            push_identity(id);
        }
        if let Some(id) = attached_identity {
            push_identity(id);
        }
        if let Some(id) = repo_identity {
            push_identity(id);
        }

        let mut rest: Vec<RunningAgentOption> = all_identities
            .into_iter()
            .filter(|id| !seen.contains(id))
            .map(|identity| {
                let state = self
                    .background_agent_states
                    .get(&identity)
                    .cloned()
                    .unwrap_or_else(|| "idle".to_string());
                let label = self.running_agent_label_with_cwd(
                    &identity,
                    cwds.get(&identity).map(PathBuf::as_path),
                );
                RunningAgentOption {
                    identity,
                    label,
                    state,
                }
            })
            .collect();
        rest.sort_by(|a, b| {
            let rank = |s: &str| match s {
                "blocked" => 0u8,
                "working" => 1,
                "idle" => 2,
                "done" => 3,
                _ => 4,
            };
            (rank(&a.state), &a.label, &a.identity).cmp(&(rank(&b.state), &b.label, &b.identity))
        });
        ordered.extend(rest);
        ordered
    }

    pub(super) fn request_send_prompt_to_agent(&mut self) {
        if self.local_mode && self.local_worktrees.is_empty() {
            self.refresh_agent_worktrees();
        }
        let targets = self.running_agent_prompt_targets();
        if !self.local_mode && targets.is_empty() {
            self.set_flash_message("No running background Agent (start one with ba or br)".into());
            return;
        }
        let context = self.capture_screen_context();
        let clear_line_selection_on_send = matches!(self.screen, Screen::Review(_))
            && self.diff_focus == DiffFocus::DiffContent
            && self.comment_selection_anchor.is_some();
        let loading_targets = self.local_mode && targets.is_empty();
        self.clear_agent_instruction_targets();
        self.agent_prompt_send_state = Some(SendPromptState {
            targets,
            selected: 0,
            context,
            clear_line_selection_on_send,
            loading_targets,
            target_error: None,
        });
        self.agent_prompt_targets_refresh_requested = self.local_mode;
        self.agent_instruction = TextArea::default();
        self.agent_instruction_popup = true;
    }

    fn apply_discovered_prompt_sessions(
        &mut self,
        result: Result<Vec<super::background_agent::AgentSession>>,
    ) {
        let Some(state) = self.agent_prompt_send_state.as_ref() else {
            return;
        };
        let previous_identity = state
            .targets
            .get(state.selected)
            .map(|target| target.identity.clone());
        match result {
            Ok(sessions) => {
                let mut cwds = HashMap::with_capacity(sessions.len());
                let mut available = HashSet::with_capacity(sessions.len());
                let mut states = HashMap::with_capacity(sessions.len());
                for session in sessions {
                    available.insert(session.identity.clone());
                    states.insert(session.identity.clone(), session.state);
                    cwds.insert(session.identity, session.cwd);
                }
                self.available_background_agents = available;
                self.background_agent_states = states;
                let targets = self.running_agent_prompt_targets_with_cwds(&cwds);
                let selected = previous_identity
                    .and_then(|prev| targets.iter().position(|t| t.identity == prev))
                    .unwrap_or(0);
                if let Some(state) = self.agent_prompt_send_state.as_mut() {
                    state.targets = targets;
                    state.selected = selected;
                    state.loading_targets = false;
                    state.target_error = None;
                }
            }
            Err(error) => {
                if let Some(state) = self.agent_prompt_send_state.as_mut() {
                    state.loading_targets = false;
                    state.target_error = Some(format!("Could not list agents: {error:#}"));
                }
            }
        }
    }

    pub(super) async fn poll_agent_prompt_send(&mut self, bg_tasks: &mut BgTasks) -> bool {
        let mut changed = false;
        if bg_tasks
            .agent_prompt_targets
            .as_ref()
            .is_some_and(JoinHandle::is_finished)
            && let Some(handle) = bg_tasks.agent_prompt_targets.take()
        {
            let result = match handle.await {
                Ok(result) => result,
                Err(error) => {
                    crate::telemetry::record_join_error("discover_prompt_agents", &error);
                    Err(error.into())
                }
            };
            self.apply_discovered_prompt_sessions(result);
            changed = true;
        }
        if self.agent_prompt_targets_refresh_requested && bg_tasks.agent_prompt_targets.is_none() {
            self.agent_prompt_targets_refresh_requested = false;
            let backend_spec = self.agent_backend_spec();
            bg_tasks.agent_prompt_targets = Some(crate::telemetry::spawn_blocking_result(
                "discover_prompt_agents",
                move || agent_backend_for_spec(&backend_spec).sessions(),
            ));
            changed = true;
        }
        if bg_tasks
            .agent_prompt_send
            .as_ref()
            .is_some_and(|(handle, _)| handle.is_finished())
            && let Some((handle, label)) = bg_tasks.agent_prompt_send.take()
        {
            match handle.await {
                Ok(Ok(())) => {
                    self.set_flash_message(format!("Sent prompt to {label}"));
                }
                Ok(Err(error)) => {
                    self.set_error_flash_message(format!(
                        "Could not send prompt to {label}: {error:#}"
                    ));
                }
                Err(error) => {
                    crate::telemetry::record_join_error("send_agent_prompt", &error);
                    self.set_error_flash_message(format!(
                        "Could not send prompt to {label}: {error}"
                    ));
                }
            }
            changed = true;
        }
        if bg_tasks.agent_prompt_send.is_none()
            && let Some(request) = self.pending_agent_prompt_send.take()
        {
            let backend_spec = self.agent_backend_spec();
            let resolved_kind = rui_core::background_agent::resolve_backend_spec_kind(
                &backend_spec,
                rui_core::rex_client::RexEndpoint::is_available_fast(),
            );
            if resolved_kind == rui_core::background_agent::AgentBackendKind::Claude
                && let Some(result) =
                    self.try_send_prompt_to_attached_pty(&request.identity, &request.prompt)
            {
                match result {
                    Ok(()) => self.set_flash_message(format!("Sent prompt to {}", request.label)),
                    Err(error) => self.set_error_flash_message(format!(
                        "Could not send prompt to {}: {error:#}",
                        request.label
                    )),
                }
                return true;
            }
            let identity = request.identity;
            let prompt = request.prompt;
            let label = request.label;
            bg_tasks.agent_prompt_send = Some((
                crate::telemetry::spawn_blocking_result("send_agent_prompt", move || {
                    agent_backend_for_spec(&backend_spec).send_prompt(&identity, &prompt)
                }),
                label,
            ));
            changed = true;
        }
        changed
    }
}

const ONE_SHOT_REPO_AGENT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(300);
const ONE_SHOT_NOTIFY_MAX_CHARS: usize = 200;
const ONE_SHOT_NOTIFY_TICKS: usize = 100;

fn sanitize_one_shot_response(text: &str) -> String {
    text.replace("\r\n", "\n")
        .replace('\r', "\n")
        .replace('\t', "    ")
        .chars()
        .filter(|&c| c == '\n' || !c.is_control())
        .collect::<String>()
        .trim()
        .to_string()
}

fn one_shot_summary_line(text: &str) -> String {
    let mut non_empty = text
        .lines()
        .map(|line| line.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|line| !line.is_empty());
    let Some(first) = non_empty.next() else {
        return "Done".to_string();
    };
    let has_more_lines = non_empty.next().is_some();
    const SUFFIX: &str = " (H for full)";
    const ELLIPSIS_SUFFIX: &str = "… (H for full)";
    let char_count = first.chars().count();
    if !has_more_lines && char_count <= ONE_SHOT_NOTIFY_MAX_CHARS {
        return first;
    }
    if has_more_lines && char_count + SUFFIX.chars().count() <= ONE_SHOT_NOTIFY_MAX_CHARS {
        return format!("{first}{SUFFIX}");
    }
    let keep = ONE_SHOT_NOTIFY_MAX_CHARS.saturating_sub(ELLIPSIS_SUFFIX.chars().count());
    let prefix: String = first.chars().take(keep).collect();
    format!("{prefix}{ELLIPSIS_SUFFIX}")
}

async fn run_one_shot_repo_agent_command(
    command: &rui_core::background_agent::OneShotAgentCommand,
) -> Result<String> {
    run_one_shot_repo_agent_command_with_timeout(command, ONE_SHOT_REPO_AGENT_TIMEOUT).await
}

async fn run_one_shot_repo_agent_command_with_timeout(
    command: &rui_core::background_agent::OneShotAgentCommand,
    timeout: std::time::Duration,
) -> Result<String> {
    let child = tokio::process::Command::new(&command.program)
        .args(&command.args)
        .current_dir(&command.cwd)
        .envs(command.env.iter().map(|(k, v)| (k.as_str(), v.as_str())))
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .env_remove(crate::rex_resume::TOKEN_ENV)
        .kill_on_drop(true)
        .spawn()
        .context("Could not start one-shot repo Agent")?;
    let output = tokio::time::timeout(timeout, child.wait_with_output())
        .await
        .context("One-shot repo Agent timed out")?
        .context("Could not read one-shot repo Agent output")?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        let detail = if stderr.is_empty() {
            String::from_utf8_lossy(&output.stdout).trim().to_string()
        } else {
            stderr
        };
        let label = command.program.display();
        if detail.is_empty() {
            anyhow::bail!("{label} exited with {}", output.status);
        }
        anyhow::bail!("{label}: {detail}");
    }
    let response =
        String::from_utf8(output.stdout).context("One-shot repo Agent output is not UTF-8")?;
    Ok(response.trim().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::KeyModifiers;

    fn app() -> App {
        let mut app = App::new_test(LocalRepo {
            root: PathBuf::from("/missing/repo"),
            owner: "owner".into(),
            repo: "repo".into(),
        });
        let first = PullRequest::for_test("owner", "repo", 1);
        let mut second = first.clone();
        second.number = 2;
        second.head_ref_name = "second".into();
        app.pull_requests = vec![first, second];
        app.screen = Screen::Review(0);
        app
    }

    #[test]
    fn repo_status_waits_for_the_pr_list_before_writing() {
        let mut app = app();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("status.json");
        app.repo_status = Some(rui_core::repo_status::RepoStatusWriter::new(path.clone()));
        app.loading = true;
        app.publish_repo_status();
        assert!(
            !path.exists(),
            "an unloaded list is not an empty repository"
        );
        app.loading = false;
        app.publish_repo_status();
        assert!(
            !path.exists(),
            "a list that was never fetched is not an empty repository"
        );
        app.pr_list_fetched_at = 1;
        app.publish_repo_status();
        let written: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(written["pull_requests"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn worktree_agent_remains_attachable_after_a_pull_request_is_created() {
        let mut app = app();
        app.pull_requests[0].head_ref_name = "feature".into();
        app.local_worktrees = vec![(PathBuf::from("/tmp/feature"), "feature".into())];
        let identity = "rui-agent-worktree:%2ftmp%2ffeature";
        app.available_background_agents.insert(identity.into());
        app.background_agent_states
            .insert(identity.into(), "blocked".into());
        assert!(app.background_agent_available(&app.pull_requests[0]));
        assert_eq!(
            app.background_agent_state(&app.pull_requests[0]),
            Some("blocked")
        );
        assert!(app.attach_background_agent_if_running());
        assert_eq!(app.attach_background_agent.as_deref(), Some(identity));
    }

    #[tokio::test]
    async fn background_agent_requests_launch_in_order_after_success_or_failure() {
        for success in [false, true] {
            let mut app = app();
            app.start_operation(ActiveOperation::PreparingLaunchWorktree);
            let first = AgentTarget {
                key: ("owner".into(), "repo".into(), 1),
                branch: "first".into(),
                initial_prompt: None,
                fetch_remote: None,
            };
            let handle = tokio::spawn(std::future::pending());
            let mut tasks = BgTasks {
                background_agent: Some((handle, first.clone())),
                ..BgTasks::default()
            };
            for number in [2, 3] {
                app.handle_pending_action(
                    PendingAction::LaunchBackgroundAgent(AgentTarget {
                        key: ("owner".into(), "repo".into(), number),
                        branch: format!("branch-{number}"),
                        initial_prompt: Some(format!("prompt-{number}")),
                        fetch_remote: None,
                    }),
                    &mut tasks,
                );
            }
            assert_eq!(tasks.queued_background_agents.len(), 2);
            assert!(!app.poll_background_agent(&mut tasks).await);
            tasks.background_agent.take().unwrap().0.abort();
            let handle = tokio::spawn(async move {
                if success {
                    Ok(LaunchedAgent {
                        identity: agent_identity("owner", "repo", 1),
                        created: true,
                        initial_prompt_error: None,
                    })
                } else {
                    Err(anyhow::anyhow!("launch failed"))
                }
            });
            while !handle.is_finished() {
                tokio::task::yield_now().await;
            }
            tasks.background_agent = Some((handle, first));
            app.screen = Screen::Review(1);
            assert!(app.poll_background_agent(&mut tasks).await);
            for number in [2, 3] {
                let (handle, target) = tasks.background_agent.as_ref().unwrap();
                assert_eq!(target.key.2, number);
                assert_eq!(target.branch, format!("branch-{number}"));
                assert_eq!(target.initial_prompt, Some(format!("prompt-{number}")));
                assert!(app.local_checkout_loading());
                while !handle.is_finished() {
                    tokio::task::yield_now().await;
                }
                assert!(app.poll_background_agent(&mut tasks).await);
            }
            assert!(tasks.queued_background_agents.is_empty());
            assert!(tasks.background_agent.is_none());
            assert!(!app.local_checkout_loading());
            assert_eq!(
                app.background_agent_available(&app.pull_requests[0]),
                success
            );
        }
    }

    #[tokio::test]
    async fn background_agent_requests_preserve_queue_order_when_idle() {
        let mut app = app();
        let first = AgentTarget {
            key: ("owner".into(), "repo".into(), 1),
            branch: "first".into(),
            initial_prompt: None,
            fetch_remote: None,
        };
        let mut tasks = BgTasks::default();
        tasks.queued_background_agents.push_back(first.clone());
        assert!(tasks.has_pending());
        app.handle_pending_action(
            PendingAction::LaunchBackgroundAgent(AgentTarget {
                key: ("owner".into(), "repo".into(), 2),
                branch: "second".into(),
                initial_prompt: None,
                fetch_remote: None,
            }),
            &mut tasks,
        );
        assert_eq!(tasks.queued_background_agents.len(), 2);
        assert!(app.poll_background_agent(&mut tasks).await);
        let (handle, target) = tasks.background_agent.take().unwrap();
        assert_eq!(target.key, first.key);
        assert_eq!(target.branch, first.branch);
        assert_eq!(target.fetch_remote.as_deref(), Some("origin"));
        assert_eq!(tasks.queued_background_agents.front().unwrap().key.2, 2);
        assert!(handle.await.unwrap().is_err());
    }

    #[tokio::test]
    async fn background_agent_requests_wait_for_local_checkout_and_other_operations() {
        let mut app = app();
        app.start_operation(ActiveOperation::PreparingWorktree);
        let mut tasks = BgTasks {
            local_checkout: Some(tokio::spawn(std::future::pending())),
            ..BgTasks::default()
        };
        let target = AgentTarget {
            key: ("owner".into(), "repo".into(), 2),
            branch: "second".into(),
            initial_prompt: Some("instruction".into()),
            fetch_remote: None,
        };
        app.handle_pending_action(
            PendingAction::LaunchBackgroundAgent(target.clone()),
            &mut tasks,
        );
        assert_eq!(tasks.queued_background_agents.front(), Some(&target));
        assert!(!app.poll_background_agent(&mut tasks).await);
        tasks.local_checkout.take().unwrap().abort();
        app.finish_local_checkout_operation();
        app.start_operation(ActiveOperation::PostingComment);
        assert!(!app.poll_background_agent(&mut tasks).await);
        app.active_operation = None;
        assert!(app.poll_background_agent(&mut tasks).await);
        let (handle, launched) = tasks.background_agent.take().unwrap();
        assert_eq!(launched.key, target.key);
        assert_eq!(launched.branch, target.branch);
        assert_eq!(launched.initial_prompt, target.initial_prompt);
        assert_eq!(launched.fetch_remote.as_deref(), Some("origin"));
        assert!(handle.await.unwrap().is_err());
    }

    #[test]
    fn background_agent_uses_the_selected_fetch_remote() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

        let dir = tempfile::tempdir().unwrap();
        let git = |args: &[&str]| {
            let output = std::process::Command::new("git")
                .args(args)
                .current_dir(dir.path())
                .output()
                .unwrap();
            assert!(output.status.success());
        };
        git(&["init", "-b", "main"]);
        git(&["remote", "add", "origin", "https://github.com/owner/repo"]);
        git(&[
            "remote",
            "add",
            "upstream",
            "https://github.com/parent/repo",
        ]);

        let mut app = app();
        app.local_repo.root = dir.path().to_path_buf();
        let mut tasks = BgTasks::default();
        app.handle_background_agent_action(
            &mut tasks,
            AgentTarget {
                key: ("owner".into(), "repo".into(), 1),
                branch: "feature".into(),
                initial_prompt: None,
                fetch_remote: None,
            },
        );
        app.handle_fetch_remote_key(KeyEvent::new(KeyCode::Char('j'), KeyModifiers::NONE));
        app.handle_fetch_remote_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));

        let Some(PendingAction::LaunchBackgroundAgent(target)) = app.pending_action.take() else {
            panic!("selected remote should resume the background Agent action");
        };
        assert_eq!(target.fetch_remote.as_deref(), Some("upstream"));
        assert!(tasks.background_agent.is_none());
    }

    #[tokio::test]
    async fn queued_background_agents_do_not_clobber_open_fetch_remote_popup() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

        let dir = tempfile::tempdir().unwrap();
        let git = |args: &[&str]| {
            let output = std::process::Command::new("git")
                .args(args)
                .current_dir(dir.path())
                .output()
                .unwrap();
            assert!(output.status.success());
        };
        git(&["init", "-b", "main"]);
        git(&["remote", "add", "origin", "https://github.com/owner/repo"]);
        git(&[
            "remote",
            "add",
            "upstream",
            "https://github.com/parent/repo",
        ]);

        let mut app = app();
        app.local_repo.root = dir.path().to_path_buf();
        let mut tasks = BgTasks::default();
        for number in [1, 2] {
            tasks.queued_background_agents.push_back(AgentTarget {
                key: ("owner".into(), "repo".into(), number),
                branch: format!("feature-{number}"),
                initial_prompt: Some(format!("prompt-{number}")),
                fetch_remote: None,
            });
        }

        // First poll opens fetch_remote_popup for PR #1 and leaves PR #2 queued.
        assert!(app.poll_background_agent(&mut tasks).await);
        assert!(app.fetch_remote_popup.is_some());
        assert_eq!(tasks.queued_background_agents.len(), 1);
        assert_eq!(tasks.queued_background_agents[0].key.2, 2);

        // Next tick while popup is still open must NOT pop PR #2 or overwrite PR #1's popup.
        assert!(!app.poll_background_agent(&mut tasks).await);
        assert_eq!(tasks.queued_background_agents.len(), 1);
        assert_eq!(tasks.queued_background_agents[0].key.2, 2);

        // A new LaunchBackgroundAgent while fetch_remote_popup is open must queue instead of clobbering.
        app.handle_background_agent_action(
            &mut tasks,
            AgentTarget {
                key: ("owner".into(), "repo".into(), 3),
                branch: "feature-3".into(),
                initial_prompt: Some("prompt-3".into()),
                fetch_remote: None,
            },
        );
        assert_eq!(tasks.queued_background_agents.len(), 2);
        assert_eq!(tasks.queued_background_agents[1].key.2, 3);

        // Confirming the popup must still resume PR #1.
        app.handle_fetch_remote_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        let Some(PendingAction::LaunchBackgroundAgent(target)) = app.pending_action.take() else {
            panic!("selected remote should resume PR #1");
        };
        assert_eq!(target.key.2, 1);
        assert_eq!(target.initial_prompt.as_deref(), Some("prompt-1"));
        assert_eq!(target.fetch_remote.as_deref(), Some("origin"));
    }

    #[tokio::test]
    async fn queued_background_agent_waits_for_agent_instruction_popup_before_opening_fetch_remote()
    {
        let dir = tempfile::tempdir().unwrap();
        let git = |args: &[&str]| {
            let output = std::process::Command::new("git")
                .args(args)
                .current_dir(dir.path())
                .output()
                .unwrap();
            assert!(output.status.success());
        };
        git(&["init", "-b", "main"]);
        git(&["remote", "add", "origin", "https://github.com/owner/repo"]);
        git(&[
            "remote",
            "add",
            "upstream",
            "https://github.com/parent/repo",
        ]);

        let mut app = app();
        app.local_repo.root = dir.path().to_path_buf();
        let mut tasks = BgTasks::default();
        tasks.queued_background_agents.push_back(AgentTarget {
            key: ("owner".into(), "repo".into(), 1),
            branch: "feature-1".into(),
            initial_prompt: Some("prompt-1".into()),
            fetch_remote: None,
        });

        // User is currently typing a prompt for another PR via ga.
        app.request_background_agent();
        assert!(app.agent_instruction_popup);

        // Poll must not interrupt the prompt popup with fetch_remote_popup or drop PR #1.
        assert!(!app.poll_background_agent(&mut tasks).await);
        assert!(app.fetch_remote_popup.is_none());
        assert_eq!(tasks.queued_background_agents.len(), 1);
        assert_eq!(tasks.queued_background_agents[0].key.2, 1);

        // Once the instruction popup closes, the next poll opens fetch_remote_popup for PR #1.
        app.agent_instruction_popup = false;
        assert!(app.poll_background_agent(&mut tasks).await);
        assert!(app.fetch_remote_popup.is_some());
        assert!(tasks.queued_background_agents.is_empty());
    }

    #[test]
    fn request_background_agent_clears_stale_worktree_targets() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

        let mut app = app();
        app.worktree_agent_launch_target = Some(super::agent_list::WorktreeAgentTarget {
            path: std::path::PathBuf::from("/tmp/stale-wt"),
            branch: "stale".into(),
        });
        app.agent_list.worktree_form = Some(super::agent_worktree::WorktreeForm {
            branch: TextArea::new(vec!["stale-branch".into()]),
        });

        app.request_background_agent();
        textarea_set(&mut app.agent_instruction, "fix ci");
        app.handle_background_agent_instruction_key(KeyEvent::new(
            KeyCode::Enter,
            KeyModifiers::NONE,
        ));

        let Some(PendingAction::LaunchBackgroundAgent(target)) = app.pending_action else {
            panic!("ga submission must launch PR background agent, not stale worktree target");
        };
        assert_eq!(target.key.2, 1);
        assert_eq!(target.initial_prompt.as_deref(), Some("fix ci"));
        assert!(app.agent_list.launch.is_none());
        assert!(app.agent_list.create_worktree.is_none());
    }

    #[test]
    fn pending_b_key_preserves_existing_error_flash_when_opening_ba() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

        let mut app = app();
        app.set_error_flash_message("Agent for PR #1: git fetch failed".into());
        app.start_prefix(PendingPrefix::Agent);

        app.handle_key_list(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE));

        assert!(app.agent_instruction_popup);
        assert_eq!(
            app.flash_message(),
            Some("Agent for PR #1: git fetch failed")
        );
    }

    #[tokio::test]
    async fn background_agent_merge_cleanup_updates_only_successfully_stopped_sessions() {
        for (result, available) in [
            (Ok(true), false),
            (Ok(false), true),
            (Err(anyhow::anyhow!("check failed")), true),
        ] {
            let mut app = app();
            let identity = agent_identity("owner", "repo", 1);
            let other = agent_identity("owner", "repo", 2);
            app.available_background_agents = HashSet::from([identity.clone(), other.clone()]);
            let target = identity.clone();
            let handle = tokio::spawn(async move { Ok(vec![(target, result)]) });
            while !handle.is_finished() {
                tokio::task::yield_now().await;
            }
            let mut tasks = BgTasks {
                background_agent_cleanup: Some(handle),
                last_background_agent_merge_check: Some(std::time::Instant::now()),
                ..BgTasks::default()
            };
            assert!(app.stop_merged_background_agents(&mut tasks).await);
            assert_eq!(
                app.available_background_agents.contains(&identity),
                available
            );
            assert!(app.available_background_agents.contains(&other));
            assert!(tasks.background_agent_cleanup.is_none());
        }
    }

    #[test]
    fn background_agent_merge_success_queues_only_merged_pr_sessions() {
        use super::super::run_tasks::{MergeTaskOutcome, MergeTaskResult, StackSyncOutcome};
        for (outcome, stops) in [
            (MergeTaskOutcome::Merged, true),
            (MergeTaskOutcome::MergedInsteadOfAuto, true),
            (MergeTaskOutcome::AutoMergeEnabled, false),
        ] {
            let mut app = app();
            app.handle_merge_success(MergeTaskResult {
                key: ("owner".into(), "repo".into(), 1),
                outcome,
                stack_sync: StackSyncOutcome::NotNeeded,
                post_merge_warning: None,
            });
            assert_eq!(
                app.merged_background_agents
                    .contains(&agent_identity("owner", "repo", 1)),
                stops
            );
            assert!(
                !app.merged_background_agents
                    .contains(&agent_identity("owner", "repo", 2))
            );
        }
    }

    #[test]
    fn background_agent_refresh_queues_confirmed_merges_but_not_missing_or_closed_prs() {
        for state in [
            crate::types::PrState::Merged,
            crate::types::PrState::Closed,
            crate::types::PrState::Open,
        ] {
            let mut app = app();
            let mut pr = app.pull_requests[0].clone();
            pr.state = state;
            app.handle_pr_list_refresh_result(vec![pr]);
            assert_eq!(
                app.merged_background_agents
                    .contains(&agent_identity("owner", "repo", 1)),
                state == crate::types::PrState::Merged
            );
            assert!(
                !app.merged_background_agents
                    .contains(&agent_identity("owner", "repo", 2))
            );
        }
    }

    #[test]
    fn background_agent_instruction_templates_are_empty_unless_configured() {
        let mut app = app();
        app.pull_requests[1].is_author = true;
        app.request_background_agent();
        app.screen = Screen::Review(1);
        for key in [
            KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE),
            KeyEvent::new(KeyCode::BackTab, KeyModifiers::SHIFT),
        ] {
            app.handle_background_agent_instruction_key(key);
            assert_eq!(textarea_text(&app.agent_instruction), "");
        }
    }

    #[test]
    fn background_agent_instruction_templates_follow_the_launch_pr_author() {
        for (is_author, expected) in [
            (true, vec!["/fix-pr-comments", "/fix-ci"]),
            (false, vec!["/watch-review"]),
        ] {
            let mut app = app();
            app.config.snippets.agent_authored_pr = vec![
                conditional("/fix-pr-comments", None),
                conditional("/fix-ci", None),
            ];
            app.config.snippets.agent_review_pr = vec![conditional("/watch-review", None)];
            app.pull_requests[0].is_author = is_author;
            app.pull_requests[1].is_author = !is_author;
            app.request_background_agent();
            app.screen = Screen::Review(1);
            for template in &expected {
                app.handle_background_agent_instruction_key(KeyEvent::new(
                    KeyCode::Tab,
                    KeyModifiers::NONE,
                ));
                assert_eq!(textarea_text(&app.agent_instruction), *template);
            }
            app.handle_background_agent_instruction_key(KeyEvent::new(
                KeyCode::Tab,
                KeyModifiers::NONE,
            ));
            assert_eq!(textarea_text(&app.agent_instruction), expected[0]);
            app.handle_background_agent_instruction_key(KeyEvent::new(
                KeyCode::BackTab,
                KeyModifiers::SHIFT,
            ));
            assert_eq!(
                textarea_text(&app.agent_instruction),
                *expected.last().unwrap()
            );
        }
    }

    fn conditional(
        prompt: &str,
        when: Option<crate::config::AgentPromptCondition>,
    ) -> crate::config::AgentPromptSnippet {
        crate::config::AgentPromptSnippet {
            prompt: prompt.into(),
            when,
        }
    }

    #[test]
    fn background_agent_instruction_starts_with_the_first_prompt_matching_the_pr_state() {
        use crate::config::AgentPromptCondition::{ChecksFailed, Conflicting};
        let mut app = app();
        app.config.snippets.agent_authored_pr = vec![
            conditional("/fix-conflict", Some(Conflicting)),
            conditional("/fix-ci", Some(ChecksFailed)),
            conditional("/watch-pr", None),
        ];
        app.pull_requests[0].is_author = true;
        app.pull_requests[0].conflicting = true;
        app.pull_requests[0].checks_state = rui_core::types::ChecksState::Failure;

        app.request_background_agent();
        assert_eq!(textarea_text(&app.agent_instruction), "/fix-conflict");

        app.handle_background_agent_instruction_key(KeyEvent::new(
            KeyCode::Tab,
            KeyModifiers::NONE,
        ));
        assert_eq!(textarea_text(&app.agent_instruction), "/fix-ci");

        app.pull_requests[0].conflicting = false;
        app.request_background_agent();
        assert_eq!(textarea_text(&app.agent_instruction), "/fix-ci");
    }

    #[test]
    fn background_agent_instruction_starts_empty_when_no_prompt_matches() {
        use crate::config::AgentPromptCondition::ChecksFailed;
        let mut app = app();
        app.config.snippets.agent_review_pr = vec![
            conditional("/fix-ci", Some(ChecksFailed)),
            conditional("/watch-review", None),
        ];
        app.request_background_agent();
        assert_eq!(textarea_text(&app.agent_instruction), "");
    }

    #[test]
    fn background_agent_bw_attaches_in_window_from_list_and_review() {
        for screen in [Screen::List, Screen::Review(0)] {
            let mut app = app();
            app.screen = screen;
            let identity = agent_identity("owner", "repo", 1);
            app.available_background_agents.insert(identity.clone());
            for code in [KeyCode::Char('b'), KeyCode::Char('w')] {
                let key = KeyEvent::new(code, KeyModifiers::NONE);
                match app.screen {
                    Screen::List => app.handle_key_list(key),
                    Screen::Review(_) => app.handle_key_review(key),
                }
            }
            assert_eq!(
                app.attach_background_agent.as_deref(),
                Some(identity.as_str())
            );
            assert!(app.background_agent_window_requested);
            assert!(app.attach_background_agent_if_running());
            assert!(!app.background_agent_window_requested);
        }
    }

    #[test]
    fn background_agent_ba_starts_or_attaches_from_list_and_review() {
        for screen in [Screen::List, Screen::Review(0)] {
            for available in [false, true] {
                let mut app = app();
                app.screen = match screen {
                    Screen::List => Screen::List,
                    Screen::Review(index) => Screen::Review(index),
                };
                let identity = agent_identity("owner", "repo", 1);
                if available {
                    app.available_background_agents.insert(identity.clone());
                }
                for code in [KeyCode::Char('b'), KeyCode::Char('a')] {
                    let key = KeyEvent::new(code, KeyModifiers::NONE);
                    match app.screen {
                        Screen::List => app.handle_key_list(key),
                        Screen::Review(_) => app.handle_key_review(key),
                    }
                }
                assert_eq!(app.agent_instruction_popup, !available);
                assert_eq!(
                    app.attach_background_agent.as_deref(),
                    available.then_some(identity.as_str())
                );
                assert!(!app.background_agent_window_requested);
                assert!(!app.launch_agent);
                assert!(app.pending_action.is_none());
            }
        }
    }

    #[test]
    fn background_agent_gw_has_no_action_or_hint() {
        for screen in [Screen::List, Screen::Review(0)] {
            let mut app = app();
            app.screen = match screen {
                Screen::List => Screen::List,
                Screen::Review(index) => Screen::Review(index),
            };
            app.available_background_agents
                .insert(agent_identity("owner", "repo", 1));
            assert!(
                !app.available_prefix_hints(PendingPrefix::Jump)
                    .iter()
                    .any(|hint| hint.keys == "W")
            );
            for code in [KeyCode::Char('g'), KeyCode::Char('W')] {
                let key = KeyEvent::new(code, KeyModifiers::NONE);
                match app.screen {
                    Screen::List => app.handle_key_list(key),
                    Screen::Review(_) => app.handle_key_review(key),
                }
            }
            assert!(app.attach_background_agent.is_none());
            assert!(!app.agent_instruction_popup);
            assert!(app.pending_action.is_none());
        }
    }

    #[test]
    fn background_agent_upper_gi_has_no_action_or_hint() {
        for screen in [Screen::List, Screen::Review(0)] {
            let mut app = app();
            app.screen = screen;
            app.available_background_agents
                .insert(agent_identity("owner", "repo", 1));
            assert!(
                !app.available_prefix_hints(PendingPrefix::Jump)
                    .iter()
                    .any(|hint| hint.keys == "I")
            );
            for code in [KeyCode::Char('g'), KeyCode::Char('I')] {
                let key = KeyEvent::new(code, KeyModifiers::NONE);
                match app.screen {
                    Screen::List => app.handle_key_list(key),
                    Screen::Review(_) => app.handle_key_review(key),
                }
            }
            assert!(app.attach_background_agent.is_none());
            assert!(!app.agent_instruction_popup);
            assert!(app.pending_action.is_none());
        }
    }

    #[test]
    fn background_agent_request_keeps_the_pr_and_initial_prompt_selected_at_dispatch() {
        let mut app = app();
        app.request_background_agent();
        app.handle_background_agent_instruction_key(KeyEvent::new(
            KeyCode::Char('p'),
            KeyModifiers::NONE,
        ));
        app.screen = Screen::Review(1);
        app.handle_background_agent_instruction_key(KeyEvent::new(
            KeyCode::Enter,
            KeyModifiers::NONE,
        ));
        let Some(PendingAction::LaunchBackgroundAgent(target)) = app.pending_action else {
            panic!("background agent request missing");
        };
        assert_eq!(target.key, ("owner".into(), "repo".into(), 1));
        assert_eq!(target.branch, app.pull_requests[0].head_ref_name);
        assert_eq!(target.initial_prompt.as_deref(), Some("p"));
        assert!(!app.agent_instruction_popup);
    }

    #[test]
    fn background_agent_request_can_start_without_an_initial_prompt() {
        let mut app = app();
        app.request_background_agent();
        app.handle_background_agent_instruction_key(KeyEvent::new(
            KeyCode::Enter,
            KeyModifiers::NONE,
        ));

        let Some(PendingAction::LaunchBackgroundAgent(target)) = app.pending_action else {
            panic!("background agent request missing");
        };
        assert!(target.initial_prompt.is_none());
        assert!(!app.agent_instruction_popup);
    }

    #[test]
    fn background_agent_request_opens_initial_prompt_before_scheduling_launch() {
        let mut app = app();
        app.request_background_agent();

        assert!(app.agent_instruction_popup);
        assert!(app.pending_action.is_none());
    }

    #[test]
    fn background_agent_completion_does_not_replace_another_pr_checkout() {
        for created in [false, true] {
            let mut app = app();
            let target = AgentTarget {
                key: ("owner".into(), "repo".into(), 1),
                branch: "first".into(),
                initial_prompt: None,
                fetch_remote: None,
            };
            app.screen = Screen::Review(1);
            app.worktree_path = Some(PathBuf::from("/tmp/second"));
            app.start_operation(ActiveOperation::PreparingLaunchWorktree);
            app.start_operation(ActiveOperation::PostingComment);
            app.complete_background_agent(
                target,
                Ok(LaunchedAgent {
                    identity: "identity".into(),
                    created,
                    initial_prompt_error: None,
                }),
            );
            assert_eq!(app.worktree_path, Some(PathBuf::from("/tmp/second")));
            assert!(app.attach_background_agent.is_none());
            assert!(!app.local_checkout_loading());
            assert_eq!(app.active_operation, Some(ActiveOperation::PostingComment));
        }
    }

    #[test]
    fn background_agent_completion_does_not_attach_to_the_session() {
        for created in [false, true] {
            let mut app = app();
            app.complete_background_agent(
                AgentTarget {
                    key: ("owner".into(), "repo".into(), 1),
                    branch: "first".into(),
                    initial_prompt: None,
                    fetch_remote: None,
                },
                Ok(LaunchedAgent {
                    identity: "identity".into(),
                    created,
                    initial_prompt_error: None,
                }),
            );
            assert!(app.attach_background_agent.is_none());
        }
    }

    #[test]
    fn background_agent_completion_reports_when_initial_prompt_was_not_sent() {
        let mut app = app();
        app.complete_background_agent(
            AgentTarget {
                key: ("owner".into(), "repo".into(), 1),
                branch: "first".into(),
                initial_prompt: Some("first instruction".into()),
                fetch_remote: None,
            },
            Ok(LaunchedAgent {
                identity: "identity".into(),
                created: false,
                initial_prompt_error: Some(
                    "an agent was already running; use ba to enter the instruction".into(),
                ),
            }),
        );

        let message = &app.flash_message.as_ref().unwrap().0;
        assert!(message.contains("Agent available for PR #1"));
        assert!(message.contains("initial prompt not sent"));
        assert!(message.contains("use ba"));
    }

    #[test]
    fn background_agent_status_appears_in_footer_for_current_pr() {
        use ratatui::{Terminal, backend::TestBackend};

        let mut app = app();
        app.loading = false;
        app.pull_requests[0].title = "First PR".into();
        app.pull_requests[1].title = "Second PR".into();
        app.muted_prs.insert(1);
        app.complete_background_agent(
            AgentTarget {
                key: ("owner".into(), "repo".into(), 1),
                branch: "first".into(),
                initial_prompt: None,
                fetch_remote: None,
            },
            Ok(LaunchedAgent {
                identity: "rui-agent-owner/repo-1".into(),
                created: true,
                initial_prompt_error: None,
            }),
        );
        app.flash_message = None;

        for screen in [Screen::List, Screen::Review(0)] {
            app.screen = screen;
            for width in [80, 160] {
                let mut terminal = Terminal::new(TestBackend::new(width, 16)).unwrap();
                terminal.draw(|frame| app.draw(frame)).unwrap();
                let rows = terminal
                    .backend()
                    .buffer()
                    .content()
                    .chunks(width as usize)
                    .map(|row| row.iter().map(|cell| cell.symbol()).collect::<String>())
                    .collect::<Vec<_>>();
                let row = rows.iter().find(|row| row.contains("First PR")).unwrap();
                assert!(!row.contains("Agent: running"), "{row}");
                assert!(rows.last().unwrap().starts_with("⚙"));
                if matches!(app.screen, Screen::List) {
                    let marker = row.find("⚙ ").unwrap();
                    assert!(marker < row.find("#1").unwrap());
                    assert!(marker < row.find("First PR").unwrap());
                }
                assert!(
                    !rows
                        .iter()
                        .any(|row| row.contains("Second PR") && row.contains("⚙ "))
                );
            }
        }
        for screen in [Screen::List, Screen::Review(1)] {
            app.screen = screen;
            app.selected_index = 1;
            let mut terminal = Terminal::new(TestBackend::new(80, 16)).unwrap();
            terminal.draw(|frame| app.draw(frame)).unwrap();
            let footer = terminal.backend().buffer().content()[80 * 15..]
                .iter()
                .map(|cell| cell.symbol())
                .collect::<String>();
            assert!(!footer.contains("⚙"));
        }
    }

    #[test]
    fn background_agent_status_stays_visible_with_a_long_pr_title() {
        use ratatui::{Terminal, backend::TestBackend};

        let mut app = app();
        app.loading = false;
        app.pull_requests[0].title = "長いタイトル".repeat(30);
        app.available_background_agents
            .insert("rui-agent-owner/repo-1".into());
        app.bg_refreshing = true;
        for screen in [Screen::List, Screen::Review(0)] {
            app.screen = screen;
            for width in [60, 80, 160] {
                let mut terminal = Terminal::new(TestBackend::new(width, 16)).unwrap();
                terminal.draw(|frame| app.draw(frame)).unwrap();
                let footer = terminal
                    .backend()
                    .buffer()
                    .content()
                    .chunks(width as usize)
                    .last()
                    .unwrap()
                    .iter()
                    .map(|cell| cell.symbol())
                    .collect::<String>();
                assert!(footer.starts_with("⚙"), "width {width}: {footer}");
                assert!(footer.contains("Refreshing"), "{footer}");
            }
        }
    }

    #[tokio::test]
    async fn background_agent_status_changes_refresh_markers_and_footer() {
        use ratatui::{Terminal, backend::TestBackend};

        let mut app = app();
        app.loading = false;
        app.pull_requests[0].title = "First PR".into();
        let mut tasks = BgTasks {
            last_background_agent_check: Some(std::time::Instant::now()),
            last_background_agent_merge_check: Some(std::time::Instant::now()),
            ..BgTasks::default()
        };
        for (state, marker, label, color) in [
            ("working", "⚙", "working", crate::ui::theme::yellow()),
            (
                "blocked",
                "?",
                "input needed · ba: respond",
                crate::ui::theme::red(),
            ),
            ("done", "⚙", "done", crate::ui::theme::green()),
        ] {
            let sessions = super::background_agent::AgentStatusSnapshot {
                states: HashMap::from([("rui-agent-owner/repo-1".into(), state.to_string())]),
                ..Default::default()
            };
            let handle = tokio::spawn(async move { Ok(sessions) });
            while !handle.is_finished() {
                tokio::task::yield_now().await;
            }
            tasks.background_agent_status = Some(handle);
            assert!(app.refresh_background_agent_status(&mut tasks).await);
            assert!(app.background_agent_available(&app.pull_requests[0]));
            for screen in [Screen::List, Screen::Review(0)] {
                app.screen = screen;
                let mut terminal = Terminal::new(TestBackend::new(80, 16)).unwrap();
                terminal.draw(|frame| app.draw(frame)).unwrap();
                let rows = terminal
                    .backend()
                    .buffer()
                    .content()
                    .chunks(80)
                    .map(|row| row.iter().map(|cell| cell.symbol()).collect::<String>())
                    .collect::<Vec<_>>();
                assert!(
                    rows.last()
                        .unwrap()
                        .starts_with(&format!("{marker} {label}"))
                );
                assert_eq!(terminal.backend().buffer()[(0, 15)].fg, color);
                assert_eq!(
                    terminal.backend().buffer()[(0, 15)]
                        .modifier
                        .contains(ratatui::style::Modifier::BOLD),
                    state == "blocked",
                );
                if matches!(app.screen, Screen::List) {
                    let row_index = rows
                        .iter()
                        .position(|row| row.contains("First PR"))
                        .unwrap();
                    let row = &rows[row_index];
                    assert!(row.contains(&format!("{marker} ")), "{row}");
                    let cell = terminal
                        .backend()
                        .buffer()
                        .content()
                        .chunks(80)
                        .nth(row_index)
                        .unwrap()
                        .iter()
                        .find(|cell| cell.symbol() == marker)
                        .unwrap();
                    assert_eq!(cell.fg, color);
                    assert_eq!(
                        cell.modifier.contains(ratatui::style::Modifier::BOLD),
                        state == "blocked"
                    );
                }
            }
        }
    }

    #[tokio::test]
    async fn repo_status_keeps_agent_states_when_the_status_poll_fails() {
        let mut app = app();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("status.json");
        app.repo_status = Some(rui_core::repo_status::RepoStatusWriter::new(path.clone()));
        app.loading = false;
        app.pr_list_fetched_at = 1;
        let mut tasks = BgTasks {
            last_background_agent_check: Some(std::time::Instant::now()),
            last_background_agent_merge_check: Some(std::time::Instant::now()),
            ..BgTasks::default()
        };
        for result in [
            Ok(super::background_agent::AgentStatusSnapshot {
                states: HashMap::from([(
                    "rui-agent-owner/repo-1".to_string(),
                    "working".to_string(),
                )]),
                ..Default::default()
            }),
            Err(anyhow::anyhow!("claude agents failed")),
        ] {
            let handle = tokio::spawn(async move { result });
            while !handle.is_finished() {
                tokio::task::yield_now().await;
            }
            tasks.background_agent_status = Some(handle);
            app.refresh_background_agent_status(&mut tasks).await;
        }
        let written: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(written["pull_requests"][0]["agent"], "working");
    }

    #[tokio::test]
    async fn selection_leaves_a_pr_whose_agent_stops_waiting_for_input() {
        let mut app = app();
        app.screen = Screen::List;
        app.pull_requests[0].draft = true;
        app.draft_filter = crate::types::DraftFilter::Open;
        app.available_background_agents
            .insert("rui-agent-owner/repo-1".into());
        app.background_agent_states
            .insert("rui-agent-owner/repo-1".into(), "blocked".into());
        app.selected_index = 0;
        assert!(app.visible_prs().contains(&0));
        let mut tasks = BgTasks {
            last_background_agent_check: Some(std::time::Instant::now()),
            last_background_agent_merge_check: Some(std::time::Instant::now()),
            ..BgTasks::default()
        };
        let handle = tokio::spawn(async {
            Ok(super::background_agent::AgentStatusSnapshot {
                states: HashMap::from([(
                    "rui-agent-owner/repo-1".to_string(),
                    "working".to_string(),
                )]),
                ..Default::default()
            })
        });
        while !handle.is_finished() {
            tokio::task::yield_now().await;
        }
        tasks.background_agent_status = Some(handle);

        assert!(app.refresh_background_agent_status(&mut tasks).await);

        assert_eq!(app.selected_index, 1);
    }

    #[test]
    fn forgetting_an_agent_that_needs_input_moves_selection_off_its_hidden_pr() {
        let mut app = app();
        app.screen = Screen::List;
        app.pull_requests[0].draft = true;
        app.draft_filter = crate::types::DraftFilter::Open;
        app.available_background_agents
            .insert("rui-agent-owner/repo-1".into());
        app.background_agent_states
            .insert("rui-agent-owner/repo-1".into(), "blocked".into());
        app.selected_index = 0;
        assert!(app.visible_prs().contains(&0));

        app.forget_background_agent("rui-agent-owner/repo-1");

        assert!(!app.background_agent_available(&app.pull_requests[0]));
        assert_eq!(app.selected_index, 1);
    }

    #[tokio::test]
    async fn background_agent_status_tracks_window_attachment_and_shows_in_footer() {
        use ratatui::{Terminal, backend::TestBackend};

        let mut app = app();
        app.loading = false;
        app.screen = Screen::List;
        let identity = "rui-agent-owner/repo-1".to_string();
        let mut tasks = BgTasks {
            last_background_agent_check: Some(std::time::Instant::now()),
            last_background_agent_merge_check: Some(std::time::Instant::now()),
            ..BgTasks::default()
        };
        let snapshot = super::background_agent::AgentStatusSnapshot {
            states: HashMap::from([(identity.clone(), "working".into())]),
            window_attached: HashSet::from([identity.clone()]),
            reports_window_attachment: true,
        };
        let handle = tokio::spawn(async move { Ok(snapshot) });
        while !handle.is_finished() {
            tokio::task::yield_now().await;
        }
        tasks.background_agent_status = Some(handle);
        assert!(app.refresh_background_agent_status(&mut tasks).await);
        assert!(app.background_agent_in_window(&app.pull_requests[0]));

        let mut terminal = Terminal::new(TestBackend::new(100, 16)).unwrap();
        terminal.draw(|frame| app.draw(frame)).unwrap();
        let footer: String = terminal.backend().buffer().content()[100 * 15..]
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(footer.contains("window"), "{footer}");

        app.forget_background_agent(&identity);
        assert!(!app.background_agent_in_window(&app.pull_requests[0]));
    }

    #[tokio::test]
    async fn background_agent_status_restores_existing_agents_and_clears_exited_agents() {
        let mut app = app();
        app.screen = Screen::Review(1);
        let mut tasks = BgTasks {
            last_background_agent_check: Some(std::time::Instant::now()),
            last_background_agent_merge_check: Some(std::time::Instant::now()),
            ..BgTasks::default()
        };
        for (sessions, changed) in [
            (HashSet::from(["rui-agent-owner/repo-1".to_string()]), true),
            (HashSet::from(["rui-agent-owner/repo-1".to_string()]), false),
            (HashSet::new(), true),
        ] {
            let running = !sessions.is_empty();
            let handle = tokio::spawn(async move {
                Ok(super::background_agent::AgentStatusSnapshot {
                    states: sessions
                        .into_iter()
                        .map(|name| (name, "working".to_string()))
                        .collect(),
                    ..Default::default()
                })
            });
            while !handle.is_finished() {
                tokio::task::yield_now().await;
            }
            tasks.background_agent_status = Some(handle);

            assert_eq!(
                app.refresh_background_agent_status(&mut tasks).await,
                changed
            );
            assert_eq!(
                app.background_agent_available(&app.pull_requests[0]),
                running
            );
            assert!(!app.background_agent_available(&app.pull_requests[1]));
            assert!(!app.background_agent_available(&PullRequest::for_test("other", "repo", 1)));
            assert!(!app.background_agent_available(&PullRequest::for_test("owner", "other", 1)));
            assert!(tasks.background_agent_status.is_none());
        }
        app.available_background_agents
            .insert("rui-agent-owner/repo-1".into());
        app.local_mode = true;
        tasks.last_background_agent_check = None;
        assert!(!app.background_agent_available(&app.pull_requests[0]));
        assert!(!app.refresh_background_agent_status(&mut tasks).await);
        assert!(tasks.background_agent_status.is_none());
    }

    #[tokio::test]
    async fn background_agent_status_failure_clears_stale_running_indicator() {
        let mut app = app();
        app.available_background_agents
            .insert("rui-agent-owner/repo-1".into());
        let handle = tokio::spawn(async { Err(anyhow::anyhow!("Claude Code unavailable")) });
        while !handle.is_finished() {
            tokio::task::yield_now().await;
        }
        let mut tasks = BgTasks {
            last_background_agent_check: Some(std::time::Instant::now()),
            last_background_agent_merge_check: Some(std::time::Instant::now()),
            background_agent_status: Some(handle),
            ..BgTasks::default()
        };
        assert!(app.refresh_background_agent_status(&mut tasks).await);
        assert!(!app.background_agent_available(&app.pull_requests[0]));
    }

    #[tokio::test]
    async fn background_agent_status_check_does_not_block_or_overlap_launch() {
        let mut app = app();
        let handle = tokio::spawn(std::future::pending());
        let id = handle.id();
        let mut tasks = BgTasks {
            background_agent_status: Some(handle),
            ..BgTasks::default()
        };
        assert!(!app.refresh_background_agent_status(&mut tasks).await);
        assert_eq!(tasks.background_agent_status.as_ref().unwrap().id(), id);
        assert!(!app.local_reload_is_blocked(&tasks));
        app.handle_background_agent_action(
            &mut tasks,
            AgentTarget {
                key: ("owner".into(), "repo".into(), 1),
                branch: "first".into(),
                initial_prompt: None,
                fetch_remote: None,
            },
        );
        assert!(tasks.background_agent_status.is_none());
        assert!(!app.refresh_background_agent_status(&mut tasks).await);
        assert!(tasks.background_agent_status.is_none());
        assert!(
            tasks
                .background_agent
                .take()
                .unwrap()
                .0
                .await
                .unwrap()
                .is_err()
        );
    }

    #[test]
    fn background_agent_is_unavailable_in_local_mode() {
        let mut app = app();
        app.local_mode = true;
        app.request_background_agent();
        assert!(app.pending_action.is_none());
    }

    #[tokio::test]
    async fn background_agent_preparation_stays_active_during_ticks() {
        let mut app = app();
        app.start_operation(ActiveOperation::PreparingLaunchWorktree);
        let mut tasks = BgTasks {
            background_agent: Some((
                tokio::spawn(std::future::pending()),
                AgentTarget {
                    key: ("owner".into(), "repo".into(), 1),
                    branch: "first".into(),
                    initial_prompt: None,
                    fetch_remote: None,
                },
            )),
            ..BgTasks::default()
        };

        app.handle_tick_event(&mut tasks).await;

        assert!(app.local_checkout_loading());
        assert!(app.blocking_operation().is_none());
        assert!(tasks.has_pending());
        tasks.background_agent.take().unwrap().0.abort();
    }

    #[test]
    fn background_agent_failure_preserves_other_operations() {
        let mut app = app();
        app.start_operation(ActiveOperation::PreparingLaunchWorktree);
        app.start_operation(ActiveOperation::PostingComment);
        app.complete_background_agent(
            AgentTarget {
                key: ("owner".into(), "repo".into(), 1),
                branch: "first".into(),
                initial_prompt: None,
                fetch_remote: None,
            },
            Err(anyhow::anyhow!("Claude Code unavailable")),
        );
        assert!(!app.local_checkout_loading());
        assert_eq!(app.active_operation, Some(ActiveOperation::PostingComment));
        assert!(app.attach_background_agent.is_none());
        assert!(
            app.flash_message
                .as_ref()
                .unwrap()
                .0
                .contains("Claude Code unavailable")
        );
    }

    #[test]
    fn background_agent_rejects_a_pr_from_another_repository() {
        let mut app = app();
        let mut tasks = BgTasks::default();
        app.handle_background_agent_action(
            &mut tasks,
            AgentTarget {
                key: ("owner".into(), "another".into(), 1),
                branch: "first".into(),
                initial_prompt: None,
                fetch_remote: None,
            },
        );
        assert!(tasks.background_agent.is_none());
        assert!(!app.local_checkout_loading());
    }

    #[test]
    fn one_shot_repo_agent_opens_prompt_submits_and_rejects_empty_or_duplicate() {
        let mut app = app();
        app.config.snippets.agent_authored_pr = vec![crate::config::AgentPromptSnippet {
            prompt: "/fix-ci".into(),
            when: None,
        }];
        app.request_one_shot_repo_agent();
        assert!(app.agent_instruction_popup);
        assert!(app.is_one_shot_repo_agent_prompt());

        // Tab must not insert PR templates in one-shot repo Agent mode.
        app.handle_background_agent_instruction_key(KeyEvent::new(
            KeyCode::Tab,
            KeyModifiers::NONE,
        ));
        assert_eq!(textarea_text(&app.agent_instruction), "");

        // Empty submission cancels without starting.
        app.handle_background_agent_instruction_key(KeyEvent::new(
            KeyCode::Enter,
            KeyModifiers::NONE,
        ));
        assert!(!app.agent_instruction_popup);
        assert!(!app.is_one_shot_repo_agent_prompt());
        assert!(!app.one_shot_repo_agent_running());
        assert!(app.one_shot_repo_agent_pending.is_none());

        // Non-empty submission queues a one-shot run.
        app.request_one_shot_repo_agent();
        textarea_set(&mut app.agent_instruction, "move failing PRs to Needs fix");
        app.handle_background_agent_instruction_key(KeyEvent::new(
            KeyCode::Enter,
            KeyModifiers::NONE,
        ));
        assert!(!app.agent_instruction_popup);
        assert!(app.one_shot_repo_agent_running());
        assert_eq!(
            app.one_shot_repo_agent_pending.as_deref(),
            Some("move failing PRs to Needs fix")
        );

        // Duplicate request while running is rejected.
        app.request_one_shot_repo_agent();
        assert!(!app.agent_instruction_popup);
        assert!(
            app.flash_message
                .as_ref()
                .is_some_and(|(text, _)| text.contains("already running"))
        );

        // Local mode rejects one-shot repo Agent.
        let mut local_app = app_in_local_mode();
        local_app.request_one_shot_repo_agent();
        assert!(!local_app.agent_instruction_popup);
        assert!(
            local_app
                .flash_message
                .as_ref()
                .is_some_and(|(text, _)| text.contains("GitHub mode"))
        );
    }

    fn app_in_local_mode() -> App {
        let mut app = app();
        app.local_mode = true;
        app
    }

    #[tokio::test]
    async fn one_shot_repo_agent_completion_notifies_and_records_full_message() {
        let mut app = app();
        app.one_shot_repo_agent_running = true;
        let handle = tokio::spawn(async {
            Ok(
                "Moved #1 and #2 to Needs fix.\r\n- #1: lint failed\x07\r\n- #2: test failed\n"
                    .to_string(),
            )
        });
        while !handle.is_finished() {
            tokio::task::yield_now().await;
        }
        let mut tasks = BgTasks {
            one_shot_repo_agent: Some(handle),
            ..BgTasks::default()
        };

        assert!(app.poll_one_shot_repo_agent(&mut tasks).await);
        assert!(!app.one_shot_repo_agent_running());
        assert!(tasks.one_shot_repo_agent.is_none());
        assert_eq!(
            app.agent_messages().last().map(|m| m.text.as_str()),
            Some("Moved #1 and #2 to Needs fix.\n- #1: lint failed\n- #2: test failed")
        );
        let flash = app.flash_message.as_ref().unwrap().0.as_str();
        assert!(
            flash.starts_with("Agent: Moved #1 and #2 to Needs fix."),
            "{flash}"
        );
        assert!(flash.contains("H for full"), "{flash}");
        assert!(!app.pending_terminal_alerts.is_empty());

        // Single-line response omits the multi-line hint.
        app.one_shot_repo_agent_running = true;
        let single = tokio::spawn(async { Ok("Muted #3.".to_string()) });
        while !single.is_finished() {
            tokio::task::yield_now().await;
        }
        tasks.one_shot_repo_agent = Some(single);
        assert!(app.poll_one_shot_repo_agent(&mut tasks).await);
        assert_eq!(
            app.flash_message.as_ref().map(|(text, _)| text.as_str()),
            Some("Agent: Muted #3.")
        );

        // Failure records the error and shows an error flash.
        app.one_shot_repo_agent_running = true;
        let failed = tokio::spawn(async { Err(anyhow::anyhow!("Claude Code: rate limited")) });
        while !failed.is_finished() {
            tokio::task::yield_now().await;
        }
        tasks.one_shot_repo_agent = Some(failed);
        assert!(app.poll_one_shot_repo_agent(&mut tasks).await);
        assert!(!app.one_shot_repo_agent_running());
        assert!(
            app.agent_messages()
                .last()
                .is_some_and(|m| m.text.contains("rate limited"))
        );
        assert!(
            app.flash_message
                .as_ref()
                .is_some_and(|(text, _)| text.contains("rate limited"))
        );
    }

    #[tokio::test]
    async fn one_shot_repo_agent_command_runner_handles_output_errors_and_timeout() {
        let dir = tempfile::tempdir().unwrap();
        let ok_cmd = rui_core::background_agent::OneShotAgentCommand {
            program: "sh".into(),
            args: vec![
                "-c".into(),
                "printf '  done line 1\\n%s  \\n' \"$RUI_TEST_VAL\"".into(),
            ],
            cwd: dir.path().to_path_buf(),
            env: vec![("RUI_TEST_VAL".into(), "line 2".into())],
        };
        assert_eq!(
            run_one_shot_repo_agent_command(&ok_cmd).await.unwrap(),
            "done line 1\nline 2"
        );

        let fail_cmd = rui_core::background_agent::OneShotAgentCommand {
            program: "sh".into(),
            args: vec!["-c".into(), "echo 'boom stderr' >&2; exit 1".into()],
            cwd: dir.path().to_path_buf(),
            env: Vec::new(),
        };
        let err = run_one_shot_repo_agent_command(&fail_cmd)
            .await
            .unwrap_err();
        assert!(err.to_string().contains("boom stderr"), "{err:#}");

        let slow_cmd = rui_core::background_agent::OneShotAgentCommand {
            program: "sleep".into(),
            args: vec!["10".into()],
            cwd: dir.path().to_path_buf(),
            env: Vec::new(),
        };
        let err = run_one_shot_repo_agent_command_with_timeout(
            &slow_cmd,
            std::time::Duration::from_millis(10),
        )
        .await
        .unwrap_err();
        assert!(err.to_string().contains("timed out"), "{err:#}");
    }

    #[test]
    fn bp_opens_one_shot_repo_agent_prompt_on_list_and_review_screens_and_renders_status() {
        use ratatui::{Terminal, backend::TestBackend};

        for (label, screen, focus) in [
            ("list", Screen::List, DiffFocus::FileList),
            ("review-files", Screen::Review(0), DiffFocus::FileList),
            ("review-diff", Screen::Review(0), DiffFocus::DiffContent),
        ] {
            let mut app = app();
            app.loading = false;
            app.diff_loading = false;
            app.screen = screen;
            app.diff_focus = focus;

            app.handle_key(KeyEvent::new(KeyCode::Char('b'), KeyModifiers::NONE));
            app.handle_key(KeyEvent::new(KeyCode::Char('p'), KeyModifiers::NONE));

            assert!(
                app.agent_instruction_popup,
                "bp should open prompt on {label}"
            );
            assert!(app.is_one_shot_repo_agent_prompt());

            let mut terminal = Terminal::new(TestBackend::new(100, 24)).unwrap();
            terminal.draw(|frame| app.draw(frame)).unwrap();
            let rendered: String = terminal
                .backend()
                .buffer()
                .content()
                .iter()
                .map(|cell| cell.symbol())
                .collect();
            assert!(rendered.contains("One-shot Repo Agent"), "{rendered}");
            assert!(
                rendered.contains("Instruction for repo Agent:"),
                "{rendered}"
            );
            assert!(!rendered.contains("templates"), "{rendered}");

            textarea_set(&mut app.agent_instruction, "check CI");
            app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
            assert!(!app.agent_instruction_popup);
            assert!(app.one_shot_repo_agent_running());

            terminal.draw(|frame| app.draw(frame)).unwrap();
            let rendered: String = terminal
                .backend()
                .buffer()
                .content()
                .iter()
                .map(|cell| cell.symbol())
                .collect();
            assert!(rendered.contains("Running repo Agent"), "{rendered}");
        }
    }

    #[tokio::test]
    async fn stopping_merged_agent_clears_pending_agent_switcher_state() {
        let mut app = app();
        let identity = "rui-agent-owner/repo-1".to_string();
        app.agent_list
            .sessions
            .push(super::background_agent::AgentSession {
                identity: identity.clone(),
                cwd: "/tmp/wt".into(),
                state: "working".into(),
                started_at: 0,
                in_window: false,
            });
        app.agent_list.switcher.open = true;
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(
            app.attach_background_agent.as_deref(),
            Some(identity.as_str())
        );

        let mut bg_tasks = BgTasks::default();
        let id_for_task = identity.clone();
        bg_tasks.background_agent_cleanup =
            Some(tokio::spawn(
                async move { Ok(vec![(id_for_task, Ok(true))]) },
            ));
        tokio::task::yield_now().await;
        while !bg_tasks
            .background_agent_cleanup
            .as_ref()
            .unwrap()
            .is_finished()
        {
            tokio::task::yield_now().await;
        }

        app.stop_merged_background_agents(&mut bg_tasks).await;
        assert!(app.attach_background_agent.is_none());

        app.finish_agent_switch(Some("unrelated failure".into()));
        assert!(
            !app.agent_list.switcher.open,
            "stale switcher.pending must not re-open switcher after merged-agent cleanup"
        );
    }

    #[test]
    fn send_prompt_bm_requires_running_agent_and_cycles_targets_with_context() {
        let mut app = app();
        let mut pr = PullRequest::for_test("owner", "repo", 7);
        pr.title = "Add context prompt".into();
        pr.head_ref_name = "feat/context".into();
        pr.base_ref_name = "main".into();
        app.pull_requests = vec![pr];
        app.screen = Screen::Review(0);
        app.pr_panel_view = PrPanelView::None;
        app.diff_focus = DiffFocus::DiffContent;
        app.diff_files = vec![DiffFile::from_patch(
            "src/app.rs",
            "@@ -1,2 +1,3 @@\n fn a() {}\n+fn b() {}\n fn c() {}",
            "modified",
        )];
        app.diff_file_index = 0;

        // With no running agent, bm flashes an actionable message instead of opening popup.
        app.start_prefix(PendingPrefix::Agent);
        app.handle_key(KeyEvent::new(KeyCode::Char('m'), KeyModifiers::NONE));
        assert!(!app.agent_instruction_popup);
        assert!(
            app.flash_message
                .as_ref()
                .is_some_and(|(msg, _)| msg.contains("No running background Agent"))
        );

        // Render diff so cursor maps are populated, select line 2.
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 30)).unwrap();
        terminal
            .draw(|frame| crate::ui::review_view::draw(frame, &app))
            .unwrap();
        let mut rows: Vec<usize> = app
            .diff_cursor_maps()
            .diff_lines
            .values()
            .copied()
            .collect();
        rows.sort_unstable();
        rows.dedup();
        app.comment_selection_anchor = Some(rows[1]);
        app.diff_cursor = rows[1];

        let pr_agent = agent_identity("owner", "repo", 7);
        let repo_agent = rui_core::background_agent::repo_agent_identity("owner", "repo");
        app.available_background_agents.insert(pr_agent.clone());
        app.available_background_agents.insert(repo_agent.clone());
        app.background_agent_states
            .insert(pr_agent.clone(), "working".into());
        app.background_agent_states
            .insert(repo_agent.clone(), "idle".into());

        // Open send-prompt popup via bm: current PR agent is default target 0, repo agent is 1.
        app.start_prefix(PendingPrefix::Agent);
        app.handle_key(KeyEvent::new(KeyCode::Char('m'), KeyModifiers::NONE));
        assert!(app.agent_instruction_popup);
        let state = app.agent_prompt_send_state.as_ref().unwrap();
        assert_eq!(state.targets.len(), 2);
        assert_eq!(state.targets[0].identity, pr_agent);
        assert_eq!(state.targets[1].identity, repo_agent);
        assert_eq!(state.selected, 0);
        assert!(state.context.formatted.contains("+ 2 | fn b() {}"));

        // Verify popup renders target agent, context summary, diff preview, and Tab hint.
        terminal
            .draw(|frame| crate::ui::review_view::draw(frame, &app))
            .unwrap();
        let rendered: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(rendered.contains("Send Prompt to Agent"), "{rendered}");
        assert!(rendered.contains("PR #7 (feat/context)"), "{rendered}");
        assert!(rendered.contains("Context:"), "{rendered}");
        assert!(rendered.contains("src/app.rs:2"), "{rendered}");
        assert!(rendered.contains("+ 2 | fn b() {}"), "{rendered}");
        assert!(rendered.contains("Tab/S-Tab agent"), "{rendered}");

        // Tab cycles target to repo agent; BackTab returns to PR agent.
        app.handle_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE));
        assert_eq!(app.agent_prompt_send_state.as_ref().unwrap().selected, 1);
        app.handle_key(KeyEvent::new(KeyCode::BackTab, KeyModifiers::SHIFT));
        assert_eq!(app.agent_prompt_send_state.as_ref().unwrap().selected, 0);

        // Submit prompt: closes popup, clears line selection, queues composed prompt.
        textarea_set(&mut app.agent_instruction, "この関数のテストを書いて");
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(!app.agent_instruction_popup);
        assert_eq!(app.comment_selection_anchor, None);

        let pending = app.pending_agent_prompt_send.as_ref().unwrap();
        assert_eq!(pending.identity, pr_agent);
        assert!(pending.prompt.contains("<rui_context>"));
        assert!(pending.prompt.contains("+ 2 | fn b() {}"));
        assert!(pending.prompt.ends_with("この関数のテストを書いて"));
    }

    #[tokio::test]
    async fn poll_agent_prompt_send_delivers_via_command_backend_and_flashes_success() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let adapter = dir.path().join("adapter");
        std::fs::write(
            &adapter,
            "#!/bin/sh\nroot=$(dirname \"$0\")\nif [ \"$1\" = send-prompt ]; then\n  printf '%s' \"$RUI_AGENT_PROMPT\" > \"$root/received-prompt\"\n  exit 0\nfi\nexit 0\n",
        )
        .unwrap();
        std::fs::set_permissions(&adapter, std::fs::Permissions::from_mode(0o700)).unwrap();

        let mut app = app();
        app.config.agent.backend = crate::config::AgentBackendMode::Command;
        app.config.agent.backend_command = vec![adapter.to_string_lossy().into_owned()];
        app.pending_agent_prompt_send = Some(PendingAgentPromptSend {
            identity: "rui-agent-owner/repo-7".into(),
            label: "PR #7 (feat/context)".into(),
            prompt: "<rui_context>\nFile: src/app.rs\n</rui_context>\n\nexplain".into(),
        });

        let mut tasks = BgTasks::default();
        assert!(app.poll_agent_prompt_send(&mut tasks).await);
        assert!(tasks.agent_prompt_send.is_some());
        while !tasks.agent_prompt_send.as_ref().unwrap().0.is_finished() {
            tokio::task::yield_now().await;
        }
        assert!(app.poll_agent_prompt_send(&mut tasks).await);
        assert!(tasks.agent_prompt_send.is_none());
        assert_eq!(
            std::fs::read_to_string(dir.path().join("received-prompt")).unwrap(),
            "<rui_context>\nFile: src/app.rs\n</rui_context>\n\nexplain"
        );
        assert!(
            app.flash_message
                .as_ref()
                .is_some_and(|(msg, _)| msg == "Sent prompt to PR #7 (feat/context)")
        );
    }

    #[test]
    fn send_prompt_bm_works_from_list_screen_and_cancels_empty_prompt_preserving_selection() {
        let mut app = app();
        let mut pr = PullRequest::for_test("owner", "repo", 12);
        pr.title = "Improve caching".into();
        pr.head_ref_name = "feat/cache".into();
        pr.base_ref_name = "main".into();
        app.pull_requests = vec![pr];
        app.screen = Screen::List;
        app.selected_index = 0;

        let repo_agent = rui_core::background_agent::repo_agent_identity("owner", "repo");
        app.available_background_agents.insert(repo_agent.clone());
        app.background_agent_states
            .insert(repo_agent.clone(), "idle".into());

        // bm on List screen captures selected PR context.
        app.handle_key(KeyEvent::new(KeyCode::Char('b'), KeyModifiers::NONE));
        app.handle_key(KeyEvent::new(KeyCode::Char('m'), KeyModifiers::NONE));
        assert!(app.agent_instruction_popup);
        let state = app.agent_prompt_send_state.as_ref().unwrap();
        assert_eq!(state.targets[0].identity, repo_agent);
        assert!(state.context.formatted.contains("PR: #12 Improve caching"));

        // Empty submission cancels without queuing a send.
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(!app.agent_instruction_popup);
        assert!(app.pending_agent_prompt_send.is_none());
        assert!(
            app.flash_message
                .as_ref()
                .is_some_and(|(msg, _)| msg.contains("Cancelled empty Agent prompt"))
        );

        // On Review screen with a line selection, empty submit preserves comment_selection_anchor.
        app.screen = Screen::Review(0);
        app.pr_panel_view = PrPanelView::None;
        app.diff_focus = DiffFocus::DiffContent;
        app.comment_selection_anchor = Some(3);
        app.handle_key(KeyEvent::new(KeyCode::Char('b'), KeyModifiers::NONE));
        app.handle_key(KeyEvent::new(KeyCode::Char('m'), KeyModifiers::NONE));
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(app.comment_selection_anchor, Some(3));
    }

    #[tokio::test]
    async fn send_prompt_bm_in_local_mode_discovers_running_agents_and_prioritizes_current_checkout()
     {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let current_wt = dir.path().join("current-wt");
        let other_wt = dir.path().join("other-wt");
        std::fs::create_dir_all(&current_wt).unwrap();
        std::fs::create_dir_all(&other_wt).unwrap();
        let current_wt = current_wt.canonicalize().unwrap();
        let other_wt = other_wt.canonicalize().unwrap();

        let adapter = dir.path().join("adapter");
        let sessions_json = serde_json::json!([
            {
                "identity": "rui-agent-owner/repo-99",
                "cwd": other_wt,
                "state": "working",
                "started_at": 1
            },
            {
                "identity": "rui-agent-owner/repo-42",
                "cwd": current_wt,
                "state": "idle",
                "started_at": 2
            }
        ])
        .to_string();
        std::fs::write(dir.path().join("sessions.json"), sessions_json).unwrap();
        std::fs::write(
            &adapter,
            "#!/bin/sh\nroot=$(dirname \"$0\")\ncase \"$1\" in\n  sessions) cat \"$root/sessions.json\" ;;\n  send-prompt)\n    printf '%s|%s' \"$RUI_AGENT_IDENTITY\" \"$RUI_AGENT_PROMPT\" > \"$root/sent\"\n    ;;\nesac\n",
        )
        .unwrap();
        std::fs::set_permissions(&adapter, std::fs::Permissions::from_mode(0o700)).unwrap();

        let mut app = App::new_test(LocalRepo {
            root: current_wt.clone(),
            owner: "owner".into(),
            repo: "repo".into(),
        });
        app.local_mode = true;
        app.config.agent.backend = crate::config::AgentBackendMode::Command;
        app.config.agent.backend_command = vec![adapter.to_string_lossy().into_owned()];
        let mut dummy = PullRequest::for_test("owner", "repo", 0);
        dummy.head_ref_name = "feat/local".into();
        dummy.base_ref_name = "main".into();
        app.pull_requests = vec![dummy];
        app.screen = Screen::Review(0);
        app.pr_panel_view = PrPanelView::None;
        app.diff_focus = DiffFocus::DiffContent;
        app.diff_files = vec![DiffFile::from_patch(
            "src/local.rs",
            "@@ -1,1 +1,2 @@\n fn a() {}\n+fn added_locally() {}",
            "modified",
        )];
        app.diff_file_index = 0;

        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 30)).unwrap();
        terminal
            .draw(|frame| crate::ui::review_view::draw(frame, &app))
            .unwrap();
        let mut rows: Vec<usize> = app
            .diff_cursor_maps()
            .diff_lines
            .values()
            .copied()
            .collect();
        rows.sort_unstable();
        rows.dedup();
        app.comment_selection_anchor = Some(rows[1]);
        app.diff_cursor = rows[1];

        // Open bm in --local mode: popup opens immediately in loading state and schedules discovery.
        app.handle_key(KeyEvent::new(KeyCode::Char('b'), KeyModifiers::NONE));
        app.handle_key(KeyEvent::new(KeyCode::Char('m'), KeyModifiers::NONE));
        assert!(app.agent_instruction_popup);
        assert!(
            app.agent_prompt_send_state
                .as_ref()
                .unwrap()
                .loading_targets
        );
        assert!(app.agent_prompt_targets_refresh_requested);

        // Discovery completes asynchronously and prioritizes the agent in current_wt.
        let mut tasks = BgTasks::default();
        assert!(app.poll_agent_prompt_send(&mut tasks).await);
        while !tasks.agent_prompt_targets.as_ref().unwrap().is_finished() {
            tokio::task::yield_now().await;
        }
        assert!(app.poll_agent_prompt_send(&mut tasks).await);

        let state = app.agent_prompt_send_state.as_ref().unwrap();
        assert!(!state.loading_targets);
        assert_eq!(state.targets.len(), 2);
        assert_eq!(state.targets[0].identity, "rui-agent-owner/repo-42");
        assert_eq!(state.targets[1].identity, "rui-agent-owner/repo-99");
        assert!(state.context.summary.starts_with("Local · src/local.rs:2"));

        // Submit prompt and verify delivery to the current-worktree agent.
        textarea_set(&mut app.agent_instruction, "この行を確認して");
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(!app.agent_instruction_popup);
        assert_eq!(app.comment_selection_anchor, None);

        assert!(app.poll_agent_prompt_send(&mut tasks).await);
        while !tasks.agent_prompt_send.as_ref().unwrap().0.is_finished() {
            tokio::task::yield_now().await;
        }
        assert!(app.poll_agent_prompt_send(&mut tasks).await);

        let sent = std::fs::read_to_string(dir.path().join("sent")).unwrap();
        assert!(sent.starts_with("rui-agent-owner/repo-42|<rui_context>\nMode: Local diff"));
        assert!(sent.contains("+ 2 | fn added_locally() {}"));
        assert!(sent.ends_with("この行を確認して"));
    }
}
