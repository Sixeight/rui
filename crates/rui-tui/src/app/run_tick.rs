use super::run_support::apply_prefetch_metadata_to_matching_pr;
use super::run_tasks::BgTasks;
use super::*;

const RATE_LIMIT_COOLDOWN_TICKS: usize = 4_500;
const PR_LIST_REFRESH_TICKS: usize = 375;
const EVENT_TICK_MILLIS: usize = 80;
const GRAPHQL_RATE_LIMIT_RESERVE: u64 = 500;

fn graphql_budget_delay_ticks_at(
    rate_limit: &github::client::RateLimit,
    now_unix_seconds: i64,
) -> usize {
    let Some(reset_at) = github::client::parse_github_timestamp_unix_seconds(&rate_limit.reset_at)
    else {
        return if rate_limit.remaining <= GRAPHQL_RATE_LIMIT_RESERVE {
            RATE_LIMIT_COOLDOWN_TICKS
        } else {
            0
        };
    };
    let seconds_until_reset = reset_at.saturating_sub(now_unix_seconds).max(0) as u64;
    let delay_seconds = if rate_limit.remaining <= GRAPHQL_RATE_LIMIT_RESERVE {
        seconds_until_reset.saturating_add(15)
    } else if rate_limit.cost > 0 {
        rate_limit
            .cost
            .saturating_mul(seconds_until_reset)
            .div_ceil(rate_limit.remaining - GRAPHQL_RATE_LIMIT_RESERVE)
    } else {
        0
    };
    usize::try_from(delay_seconds)
        .unwrap_or(usize::MAX)
        .saturating_mul(1_000)
        .div_ceil(EVENT_TICK_MILLIS)
}

fn pr_list_refresh_delay_ticks(rate_limit: Option<&github::client::RateLimit>) -> usize {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64;
    pr_list_refresh_delay_ticks_at(rate_limit, now)
}

fn pr_list_refresh_delay_ticks_at(
    rate_limit: Option<&github::client::RateLimit>,
    now_unix_seconds: i64,
) -> usize {
    let Some(rate_limit) = rate_limit else {
        return PR_LIST_REFRESH_TICKS;
    };
    if rate_limit.remaining == 0 {
        if let Some(reset_at) =
            github::client::parse_github_timestamp_unix_seconds(&rate_limit.reset_at)
        {
            let wait_seconds = reset_at.saturating_sub(now_unix_seconds).saturating_add(15);
            if let Ok(wait_seconds) = usize::try_from(wait_seconds)
                && wait_seconds > 0
            {
                return wait_seconds
                    .saturating_mul(1_000)
                    .div_ceil(EVENT_TICK_MILLIS);
            }
        }
        return RATE_LIMIT_COOLDOWN_TICKS;
    }
    if rate_limit.cost > 0 && rate_limit.remaining < rate_limit.cost.saturating_mul(5) {
        return 1_500;
    }
    if rate_limit.remaining < 100 {
        return 750;
    }
    PR_LIST_REFRESH_TICKS
}

/// How long the rate limit wants the list left alone. The polling cadence is
/// not part of this: `schedule_pr_list_refresh` paces itself, and folding the
/// interval in here would make a manual refresh wait for it too.
fn pr_list_backoff_ticks(rate_limit_delay: usize, budget_delay: usize) -> (usize, bool) {
    let backing_off = rate_limit_delay > PR_LIST_REFRESH_TICKS;
    let delay = if backing_off { rate_limit_delay } else { 0 };
    (delay.max(budget_delay), backing_off)
}

fn is_graphql_rate_limited(message: &str) -> bool {
    let message = message.to_ascii_lowercase();
    message.contains("rate_limit") || message.contains("rate limit")
}

fn format_merge_failure_message(err: &anyhow::Error) -> String {
    let message = format!("{err:#}");
    if message.starts_with("Auto-merge")
        || message.starts_with("Merge failed:")
        || message.starts_with("Merged, but")
    {
        message
    } else {
        format!("Merge failed: {message}")
    }
}

fn format_merge_task_failure_message(
    operation: Option<ActiveOperation>,
    err: &anyhow::Error,
) -> String {
    if operation == Some(ActiveOperation::DisablingAutoMerge) {
        format!("Disable Auto Merge failed: {err:#}")
    } else {
        format_merge_failure_message(err)
    }
}

fn prefetch_matches_pr_head(
    pull_requests: &[PullRequest],
    key: &super::run_tasks::PullRequestKey,
    head_sha: &str,
) -> bool {
    pull_requests.iter().any(|pr| {
        pr.owner == key.0
            && pr.repo == key.1
            && pr.number == key.2
            && !pr.head_oid.is_empty()
            && pr.head_oid == head_sha
    })
}

impl App {
    fn ci_popup_pr(&self) -> Option<&PullRequest> {
        match self.screen {
            Screen::Review(index) if self.ci_popup.open => self.pull_requests.get(index),
            _ => None,
        }
    }

    /// Returns whether the gutter changed. An empty answer is still an answer:
    /// it is how a re-run that fixed the failure removes the old annotations.
    pub(super) fn apply_ci_annotations(
        &mut self,
        annotations: Option<Vec<crate::pipeline::ci::CiAnnotation>>,
    ) -> bool {
        let Some(annotations) = annotations else {
            return false;
        };
        if annotations.is_empty() && self.ci_annotation_map.is_empty() {
            return false;
        }
        self.ci_annotation_map = crate::pipeline::ci::build_annotation_map(annotations);
        self.versions.bump_ci();
        true
    }

    pub(super) fn open_review_has_no_failed_checks(&self) -> bool {
        let Screen::Review(index) = self.screen else {
            return false;
        };
        let Some(pr) = self.pull_requests.get(index) else {
            return false;
        };
        pr.status_hydrated
            && self.review.head_sha.as_deref() == Some(pr.head_oid.as_str())
            && pr
                .check_runs
                .iter()
                .all(|run| run.state != crate::types::ChecksState::Failure)
    }

    /// Annotations are fetched once per diff load, so a checks change on the
    /// open PR has to ask for them again or the gutter keeps the old run's.
    fn ci_annotation_refetch_key(
        &self,
        pr_keys: &[(String, String, u64)],
    ) -> Option<(String, String, String)> {
        let Screen::Review(index) = self.screen else {
            return None;
        };
        let pr = self.pull_requests.get(index)?;
        let sha = self.review.head_sha.clone()?;
        pr_keys
            .iter()
            .any(|key| pr.owner == key.0 && pr.repo == key.1 && pr.number == key.2)
            .then(|| (pr.owner.clone(), pr.repo.clone(), sha))
    }

    /// The threads just fetched for the open PR already answer what the list
    /// row's unresolved count polls for, so reuse them instead of waiting.
    pub(super) fn sync_unresolved_count_from_review_threads(&mut self) {
        let Screen::Review(index) = self.screen else {
            return;
        };
        // A thread the status query did not match defaults to unresolved, so a
        // failed or partial status fetch would inflate the count.
        if self
            .diff_comments
            .values()
            .flatten()
            .any(|thread| thread.node_id.is_empty())
        {
            return;
        }
        let unresolved = self
            .diff_comments
            .values()
            .flatten()
            .filter(|thread| !thread.is_resolved)
            .count() as u64;
        let Some(pr) = self.pull_requests.get_mut(index) else {
            return;
        };
        if pr.unresolved_threads_hydrated && pr.unresolved_review_thread_count == unresolved {
            return;
        }
        pr.unresolved_review_thread_count = unresolved;
        pr.unresolved_threads_hydrated = true;
        self.versions.bump_prs();
    }

    fn reset_ci_detail_view(&mut self) {
        self.ci_popup.annotation_scroll = 0;
        self.ci_popup.detail_pending_scroll.set(None);
        self.ci_popup.detail_end_offset.set(None);
        self.set_ci_detail_cursor(0);
        self.ci_popup.detail_pending_focus_group.set(None);
        self.clear_ci_log_render_meta();
    }

    /// What identifies one execution of a check, keyed by the log cache key.
    fn check_run_attempts(
        &self,
        pr_keys: &[(String, String, u64)],
    ) -> HashMap<String, (crate::types::ChecksState, Option<String>, Option<String>)> {
        self.pull_requests
            .iter()
            .filter(|pr| {
                pr_keys
                    .iter()
                    .any(|key| pr.owner == key.0 && pr.repo == key.1 && pr.number == key.2)
            })
            .flat_map(|pr| &pr.check_runs)
            .map(|run| {
                (
                    run.details_url.clone(),
                    (run.state, run.started_at.clone(), run.completed_at.clone()),
                )
            })
            .collect()
    }

    fn apply_ci_checks_updates(
        &mut self,
        pr_keys: &[(String, String, u64)],
        updates: Vec<Option<github::client::ChecksUpdate>>,
    ) -> HashSet<super::run_tasks::ChecksHydrationKey> {
        let selected = self
            .ci_popup_pr()
            .and_then(|pr| pr.check_runs.get(self.ci_popup.index))
            .map(|run| (run.name.clone(), run.details_url.clone()));
        let attempts_before = self.check_run_attempts(pr_keys);
        let hydrated = super::run_support::apply_checks_updates_to_prs(
            &mut self.pull_requests,
            pr_keys,
            updates,
        );
        crate::types::reconcile_pr_draft_checks(
            &mut self.pull_requests,
            &mut self.local_pr_mutations,
            &hydrated,
        );
        for (url, attempt) in self.check_run_attempts(pr_keys) {
            if attempts_before
                .get(&url)
                .is_some_and(|before| *before != attempt)
            {
                self.evict_ci_log(&url);
                if selected
                    .as_ref()
                    .is_some_and(|(_, reading)| *reading == url)
                {
                    self.reset_ci_detail_view();
                }
            }
        }
        if let Some((name, url)) = selected {
            let index = self.ci_popup_pr().and_then(|pr| {
                pr.check_runs
                    .iter()
                    .position(|run| run.name == name && run.details_url == url)
            });
            if let Some(index) = index {
                if self.ci_popup.detail_max_scroll_index.get() == self.ci_popup.index {
                    self.ci_popup.detail_max_scroll_index.set(index);
                }
                self.ci_popup.index = index;
            } else {
                self.ensure_ci_selection_is_visible();
                self.reset_ci_detail_view();
            }
        } else if self.ci_popup.open
            && let Some(&index) = self.visible_ci_check_indices().first()
        {
            self.ci_popup.index = index;
        }
        hydrated
    }

    pub(super) fn refresh_local_worktrees(&mut self) {
        self.local_worktrees = local::list_worktrees(&self.local_repo);
    }

    pub(super) fn schedule_or_defer_pr_list_refresh(&mut self) {
        if self.pending_action.is_none() {
            self.pending_action = Some(PendingAction::RefreshPrList);
        } else if !matches!(self.pending_action, Some(PendingAction::RefreshPrList)) {
            self.pr_list_refresh_pending = true;
        }
    }

    fn release_deferred_pr_list_refresh(&mut self) {
        if !self.pr_list_refresh_pending {
            return;
        }
        // Keep the flag until we can actually schedule — dropping it made Other
        // filter stick on an involved-only list (empty) after checks coalescing.
        if self.tick_count >= self.pr_list_refresh_after && self.pending_action.is_none() {
            self.pr_list_refresh_pending = false;
            self.pending_action = Some(PendingAction::RefreshPrList);
        }
    }

    #[cfg(test)]
    pub(super) async fn handle_tick_event(&mut self, bg_tasks: &mut BgTasks) -> bool {
        self.handle_tick_event_elapsed(bg_tasks, 1).await
    }

    pub(super) async fn handle_tick_event_elapsed(
        &mut self,
        bg_tasks: &mut BgTasks,
        elapsed_ticks: usize,
    ) -> bool {
        let previous_tick = self.tick_count;
        let previous_second = previous_tick.saturating_mul(EVENT_TICK_MILLIS) / 1_000;
        self.tick_count = self.tick_count.wrapping_add(elapsed_ticks);
        let mut tick_redraw = self.tick_count.saturating_mul(EVENT_TICK_MILLIS) / 1_000
            != previous_second
            && self.ci_popup_pr().is_some_and(|pr| {
                pr.check_runs
                    .iter()
                    .any(|run| run.is_running() && run.started_at.is_some())
            });
        let mut needs_redraw = false;

        if self.poll_description_summary(bg_tasks).await {
            tick_redraw = true;
        }

        if self.poll_background_agent(bg_tasks).await {
            tick_redraw = true;
        }
        if self.poll_one_shot_repo_agent(bg_tasks).await {
            tick_redraw = true;
        }
        if self.poll_agent_prompt_send(bg_tasks).await {
            tick_redraw = true;
        }
        if self.clear_orphaned_local_checkout_operation(
            bg_tasks.local_checkout.is_some() || bg_tasks.background_agent.is_some(),
        ) {
            self.set_error_flash_message("Local checkout stopped unexpectedly".to_string());
            tick_redraw = true;
        }

        if self.advance_fold_preview(elapsed_ticks) {
            tick_redraw = true;
        }

        if self.handle_flash_expiry() {
            tick_redraw = true;
        }
        if self.import_graph_skipped.replace(false) {
            self.set_error_flash_message(
                "Too many files to group by dependency; sorting by path".to_string(),
            );
            tick_redraw = true;
        }
        if self.resolve_pending_moved_jump() {
            tick_redraw = true;
        }
        if self.resolve_pending_fold_anchor() {
            tick_redraw = true;
        }
        if self.resolve_pending_diff_jump() {
            tick_redraw = true;
        }
        if self.resolve_pending_cluster_jump() {
            tick_redraw = true;
        }
        if let Some(ref handle) = bg_tasks.fetch_pr_by_url
            && handle.is_finished()
        {
            let handle = bg_tasks.fetch_pr_by_url.take().unwrap();
            match handle.await {
                Ok(Ok(pr)) => {
                    let base = format!("https://github.com/{}/{}", pr.owner, pr.repo);
                    crate::ui::review_view::set_repo_base_url(&base);
                    self.pull_requests.push(pr);
                    let idx = self.pull_requests.len() - 1;
                    self.versions.bump_prs();
                    self.suspend_list_search();
                    self.screen = Screen::Review(idx);
                    self.selected_index = idx;
                    self.diff_files.clear();
                    self.versions.bump_files();
                    self.clear_error_message();
                    self.diff_focus = if self.review_sidebar_open {
                        DiffFocus::FileList
                    } else {
                        DiffFocus::DiffContent
                    };
                    self.diff_filter = DiffFilter::All;
                    self.language_filter = None;
                    self.pr_panel_view = PrPanelView::Conversation;
                    self.clear_conversation_row_maps();
                    self.reset_comment_etag();
                    self.worktree_path = None;
                    match self.pending_action.take() {
                        Some(PendingAction::RefreshPrList) => {
                            self.pr_list_refresh_pending = true;
                        }
                        Some(PendingAction::LaunchBackgroundAgent(target)) => {
                            bg_tasks.queued_background_agents.push_back(target);
                        }
                        _ => {}
                    }
                    self.pending_action = Some(PendingAction::FetchDiff(idx));
                }
                Ok(Err(e)) => {
                    self.diff_loading = false;
                    self.set_error_message(format!("{e:#}"));
                }
                Err(e) => {
                    crate::telemetry::record_join_error("fetch_pr_by_url", &e);
                    self.diff_loading = false;
                    self.set_error_message(format!("{e:#}"));
                }
            }
            tick_redraw = true;
        }
        if let Some((receiver, started_revision)) = &bg_tasks.pr_list_progress {
            let latest = receiver.try_iter().last();
            if *started_revision == self.pr_mutation_revision
                && let Some(prs) = latest
            {
                tick_redraw |= self.handle_pr_list_progress(prs);
            }
        }
        if let Some((ref handle, ..)) = bg_tasks.pr_details
            && handle.is_finished()
        {
            let (handle, key, updated_at, head_oid) = bg_tasks.pr_details.take().unwrap();
            match handle.await {
                Ok(Ok(details)) => {
                    if (details.owner.clone(), details.repo.clone(), details.number) == key {
                        tick_redraw |= self.apply_pr_details(details, &updated_at, &head_oid);
                    }
                }
                Ok(Err(error)) => {
                    bg_tasks.pr_details_retry_after = self.tick_count.saturating_add(750);
                    tracing::warn!(error = %error, "pr_details_fetch_failed");
                }
                Err(error) => {
                    bg_tasks.pr_details_retry_after = self.tick_count.saturating_add(750);
                    crate::telemetry::record_join_error("fetch_pr_details", &error);
                }
            }
        }
        if let Some((ref handle, _)) = bg_tasks.pr_list
            && handle.is_finished()
        {
            let (handle, started_revision) = bg_tasks.pr_list.take().unwrap();
            bg_tasks.pr_list_progress = None;
            match handle.await {
                Ok(Ok(result)) => {
                    tracing::info!(
                        operation = "refresh_pr_list",
                        pr_count = result.prs.len(),
                        rate_limit_remaining = result
                            .rate_limit
                            .as_ref()
                            .map(|rate_limit| rate_limit.remaining),
                        rate_limit_cost =
                            result.rate_limit.as_ref().map(|rate_limit| rate_limit.cost),
                        "pr_list_refreshed"
                    );
                    let budget_delay = result
                        .rate_limit
                        .as_ref()
                        .map(|rate_limit| {
                            let now = std::time::SystemTime::now()
                                .duration_since(std::time::UNIX_EPOCH)
                                .unwrap_or_default()
                                .as_secs() as i64;
                            graphql_budget_delay_ticks_at(rate_limit, now)
                        })
                        .unwrap_or(0);
                    let (backoff, backing_off) = pr_list_backoff_ticks(
                        pr_list_refresh_delay_ticks(result.rate_limit.as_ref()),
                        budget_delay,
                    );
                    self.pr_list_refresh_after = self.tick_count.saturating_add(backoff);
                    bg_tasks.checks_refresh_blocked_until = match result.rate_limit.as_ref() {
                        Some(rate_limit) if rate_limit.remaining <= GRAPHQL_RATE_LIMIT_RESERVE => {
                            self.tick_count.saturating_add(budget_delay)
                        }
                        _ if backing_off => self
                            .pr_list_refresh_after
                            .saturating_sub(PR_LIST_REFRESH_TICKS),
                        _ => 0,
                    };
                    if started_revision == self.pr_mutation_revision {
                        self.pr_list_fetched_at = result.fetched_at;
                        self.pr_list_scope = result.scope;
                        self.handle_pr_list_refresh_result(result.prs);
                        self.start_closed_section_pr_lookup(bg_tasks);
                        if !self.pr_list_scope.covers(self.requested_pr_list_scope()) {
                            self.pr_list_refresh_pending = true;
                        }
                    }
                }
                Ok(Err(e)) => {
                    let message = format!("{e:#}");
                    bg_tasks.checks_refresh_blocked_until = bg_tasks
                        .checks_refresh_blocked_until
                        .max(self.tick_count.saturating_add(750));
                    if is_graphql_rate_limited(&message) {
                        self.pr_list_refresh_after =
                            self.tick_count.saturating_add(RATE_LIMIT_COOLDOWN_TICKS);
                        bg_tasks.checks_refresh_blocked_until = self.pr_list_refresh_after;
                    }
                    self.set_error_message(message);
                }
                Err(e) => {
                    crate::telemetry::record_join_error("refresh_pr_list", &e);
                    bg_tasks.checks_refresh_blocked_until = bg_tasks
                        .checks_refresh_blocked_until
                        .max(self.tick_count.saturating_add(750));
                    self.set_error_message(format!("{e:#}"));
                }
            }
            self.loading = false;
            self.bg_refreshing = bg_tasks.checks.is_some();
            bg_tasks.last_failed_checks_refresh = self.tick_count.saturating_sub(188);
            self.release_deferred_pr_list_refresh();
            tick_redraw = true;
        }
        if let Some(ref handle) = bg_tasks.closed_section_prs
            && handle.is_finished()
        {
            match bg_tasks.closed_section_prs.take().unwrap().await {
                Ok(Ok(closed)) => tick_redraw |= self.remove_closed_prs_from_sections(&closed),
                Ok(Err(error)) => {
                    tracing::warn!(error = %format!("{error:#}"), "closed_section_pr_lookup_failed")
                }
                Err(error) => {
                    crate::telemetry::record_join_error("fetch_closed_section_prs", &error)
                }
            }
        }
        if let Some((ref handle, _)) = bg_tasks.unresolved
            && handle.is_finished()
        {
            let (handle, started_revision) = bg_tasks.unresolved.take().unwrap();
            if let Ok(results) = handle.await
                && started_revision == self.pr_mutation_revision
            {
                for (key, result) in results {
                    bg_tasks
                        .unresolved_refreshed_at
                        .insert(key.clone(), self.tick_count);
                    let Ok(count) = result else { continue };
                    if let Some(pr) = self.pull_requests.iter_mut().find(|pr| {
                        pr.owner == key.owner
                            && pr.repo == key.repo
                            && pr.number == key.number
                            && pr.head_oid == key.head_oid
                            && pr.updated_at == key.updated_at
                    }) && (pr.unresolved_review_thread_count != count
                        || !pr.unresolved_threads_hydrated)
                    {
                        pr.unresolved_review_thread_count = count;
                        pr.unresolved_threads_hydrated = true;
                        self.versions.bump_prs();
                    }
                }
                let mut inbox_changed = false;
                for pr in &self.pull_requests {
                    inbox_changed |= self.inbox_store.observe(pr);
                }
                if inbox_changed {
                    self.inbox_store.save();
                }
                self.save_current_pr_cache();
            }
            tick_redraw = true;
        }
        if let Some((ref handle, _)) = bg_tasks.prefetch
            && handle.is_finished()
        {
            let (handle, key) = bg_tasks.prefetch.take().unwrap();
            match handle.await {
                Ok(Ok((data, moved, _)))
                    if !data.files.is_empty()
                        && prefetch_matches_pr_head(&self.pull_requests, &key, &data.head_sha) =>
                {
                    apply_prefetch_metadata_to_matching_pr(&mut self.pull_requests, &key, &data);
                    let current_review_needs_files = bg_tasks.diff.is_none()
                        && self.is_current_pr(&key)
                        && (self.diff_loading
                            || (self.diff_files.is_empty()
                                && self.commit_diff_files.is_none()
                                && self.worktree_path.is_none()
                                && !self.local_checkout_loading()));
                    if current_review_needs_files {
                        self.diff_files = data.files.clone();
                        self.moved_code = moved.clone();
                        self.versions.bump_files();
                        self.restore_diff_position_after_fetch(&key);
                        self.diff_loading = true;
                        let (owner, repo, number) = key.clone();
                        bg_tasks.diff = Some((
                            crate::telemetry::spawn_blocking_result(
                                "fetch_diff_metadata",
                                move || {
                                    let data = github::client::fetch_all_diff_data(
                                        &owner, &repo, number, false,
                                    )?;
                                    Ok((data, MovedCodeMap::empty(), false))
                                },
                            ),
                            key.clone(),
                        ));
                        tick_redraw = true;
                    }
                    self.diff_cache.insert(
                        key,
                        DiffCacheEntry {
                            files: data.files,
                            moved_code: moved,
                            comments: Arc::new(HashMap::new()),
                            pr_comments: Arc::new(Vec::new()),
                            comments_loaded: false,
                            head_sha: data.head_sha,
                            pr_node_id: None,
                            ci_annotation_map: HashMap::new(),
                        },
                    );
                }
                result
                    if bg_tasks.diff.is_none() && self.is_current_pr(&key) && self.diff_loading =>
                {
                    if let Err(error) = result {
                        crate::telemetry::record_join_error("prefetch_diff", &error);
                    }
                    let (owner, repo, number) = key.clone();
                    bg_tasks.diff = Some((
                        crate::telemetry::spawn_blocking_result("fetch_diff", move || {
                            let data =
                                github::client::fetch_all_diff_data(&owner, &repo, number, true)?;
                            Ok((data, MovedCodeMap::empty(), true))
                        }),
                        key,
                    ));
                }
                _ => {
                    bg_tasks.list_prefetch_retry_after = self.tick_count.saturating_add(750);
                }
            }
        }
        if let Some((ref handle, _)) = bg_tasks.moved
            && handle.is_finished()
        {
            let (handle, key) = bg_tasks.moved.take().unwrap();
            if let Ok(moved) = handle.await {
                if let Some(entry) = self.diff_cache.get_mut(&key) {
                    entry.moved_code = moved.clone();
                }
                if self.is_current_pr(&key) {
                    let previous_items = self.file_list_nav_items();
                    self.moved_code = moved;
                    self.versions.bump_files();
                    self.preserve_file_list_position_after_reorder(&previous_items);
                    self.prime_review_annotations_for_active_panel();
                    tick_redraw = true;
                }
            }
        }
        if let Some((ref handle, _, _)) = bg_tasks.commit_diff
            && handle.is_finished()
        {
            let (handle, key, expected_range) = bg_tasks.commit_diff.take().unwrap();
            if let Ok(Ok((mut files, moved))) = handle.await
                && self.is_current_pr(&key)
                && self.commit_range == expected_range
            {
                super::state_helpers::apply_file_flags(
                    &mut files,
                    &self.generated_patterns,
                    &self.documentation_patterns,
                    &self.config.files.auto_generated,
                    &self.config.files.tests,
                );
                self.commit_moved_code = Some(moved);
                self.commit_diff_files = Some(files);
                self.versions.bump_files();
                self.diff_file_index = 0;
                self.reset_diff_scroll();
                tick_redraw = true;
            }
        }
        if let Some((ref handle, _, _)) = bg_tasks.line_commit
            && handle.is_finished()
        {
            let (handle, expected_pr_key, expected_file_version) =
                bg_tasks.line_commit.take().unwrap();
            self.line_commit_loading = false;
            let still_matching = matches!(self.screen, Screen::Review(_))
                && self.current_pr_key() == expected_pr_key
                && self.versions.files() == expected_file_version;
            match handle.await {
                Ok(Some(commit)) if still_matching => {
                    self.line_commit = Some(commit);
                    self.line_commit_popup_open = true;
                    self.flash_message = None;
                    tick_redraw = true;
                }
                Ok(None) if still_matching => {
                    self.line_commit = None;
                    self.line_commit_popup_open = false;
                    self.flash_message = Some((
                        "Commit not found for this line".to_string(),
                        self.tick_count + 30,
                    ));
                    tick_redraw = true;
                }
                Ok(_) => {}
                Err(e) => {
                    crate::telemetry::record_join_error("resolve_line_commit", &e);
                    if still_matching {
                        self.set_error_flash_message(format!("Line commit lookup failed: {e}"));
                        tick_redraw = true;
                    }
                }
            }
        }
        if let Some((ref handle, _)) = bg_tasks.raw_diff
            && handle.is_finished()
        {
            let (handle, key) = bg_tasks.raw_diff.take().unwrap();
            if let Ok(Ok(raw_files)) = handle.await
                && self.is_current_pr(&key)
            {
                if self.apply_raw_diff(raw_files)
                    && let Screen::Review(idx) = self.screen
                    && let Some(pr) = self.pull_requests.get(idx)
                {
                    let key = (pr.owner.clone(), pr.repo.clone(), pr.number);
                    let files_for_moved = self.diff_files.clone();
                    bg_tasks.moved = Some((
                        crate::telemetry::spawn_blocking("detect_moved_code", move || {
                            detect_moved_code(&files_for_moved, 3)
                        }),
                        key,
                    ));
                }
                tick_redraw = true;
            }
            self.raw_diff_loading = false;
        }
        if let Some(ref handle) = bg_tasks.local_checkout
            && handle.is_finished()
        {
            let handle = bg_tasks.local_checkout.take().unwrap();
            self.finish_local_checkout_operation();
            let local_checkout_target_changed = self
                .local_checkout_pr
                .take()
                .is_some_and(|key| !self.is_current_pr(&key));
            let post_checkout_action = self.post_checkout_action.take();
            let left_launch_pr = self
                .launch_checkout_pr
                .take()
                .is_some_and(|key| self.launch_target_pr_key() != Some(key));
            match handle.await {
                Ok(Ok(_)) if left_launch_pr || local_checkout_target_changed => {
                    self.refresh_local_worktrees();
                    self.flash_message =
                        Some(("Local checkout ready".to_string(), self.tick_count + 25));
                    let should_prepare_current_pr = local_checkout_target_changed
                        && !left_launch_pr
                        && self.pending_action.is_none()
                        && !self.diff_loading
                        && !self.bg_refreshing
                        && self.worktree_path.is_none()
                        && self.base_sha.is_some()
                        && self.review.head_sha.is_some()
                        && match self.screen {
                            Screen::Review(index) => self
                                .pull_requests
                                .get(index)
                                .is_some_and(|pr| self.has_local_worktree(&pr.head_ref_name)),
                            Screen::List => false,
                        };
                    if should_prepare_current_pr {
                        if self.active_operation.is_some() {
                            self.queued_github_mutations
                                .push_back(PendingAction::LocalCheckout);
                        } else {
                            self.pending_action = Some(PendingAction::LocalCheckout);
                        }
                    }
                    tick_redraw = true;
                }
                Ok(Ok((files, moved, wt))) => {
                    if !files.is_empty() {
                        let old_viewed: std::collections::HashSet<String> = self
                            .diff_files
                            .iter()
                            .filter(|f| f.viewed)
                            .map(|f| f.path.clone())
                            .collect();
                        self.diff_files = files;
                        self.moved_code = moved;
                        self.versions.bump_files();
                        for file in &mut self.diff_files {
                            if old_viewed.contains(&file.path) {
                                file.viewed = true;
                            }
                        }
                        super::state_helpers::apply_file_flags(
                            &mut self.diff_files,
                            &self.generated_patterns,
                            &self.documentation_patterns,
                            &self.config.files.auto_generated,
                            &self.config.files.tests,
                        );
                        self.diff_file_index = self
                            .diff_file_index
                            .min(self.diff_files.len().saturating_sub(1));
                        self.clamp_selection();
                    }
                    self.worktree_path = Some(wt);
                    self.diff_loading = false;
                    self.refresh_local_worktrees();
                    self.flash_message =
                        Some(("Local checkout ready".to_string(), self.tick_count + 25));
                    match post_checkout_action {
                        Some(PostCheckoutAction::Agent) => {
                            self.launch_agent = true;
                        }
                        Some(PostCheckoutAction::Editor) => {
                            self.launch_editor_in_worktree = true;
                        }
                        Some(PostCheckoutAction::EditorAtCursor { base_side }) => {
                            self.open_file_in_editor(base_side);
                        }
                        Some(PostCheckoutAction::Shell) => {
                            self.launch_shell_in_worktree = true;
                        }
                        None => {}
                    }
                    tick_redraw = true;
                }
                Ok(Err(e)) => {
                    if !local_checkout_target_changed
                        && bg_tasks.diff.is_none()
                        && bg_tasks.prefetch.is_none()
                        && bg_tasks.fetch_pr_by_url.is_none()
                    {
                        self.diff_loading = false;
                    }
                    self.set_error_flash_message(format!("Checkout failed: {e:#}"));
                    tick_redraw = true;
                }
                Err(e) => {
                    crate::telemetry::record_join_error("local_checkout", &e);
                    if !local_checkout_target_changed
                        && bg_tasks.diff.is_none()
                        && bg_tasks.prefetch.is_none()
                        && bg_tasks.fetch_pr_by_url.is_none()
                    {
                        self.diff_loading = false;
                    }
                    self.set_error_flash_message(format!("Checkout failed: {e}"));
                    tick_redraw = true;
                }
            }
        }
        if let Some(ref handle) = bg_tasks.local_reload
            && handle.is_finished()
        {
            let handle = bg_tasks.local_reload.take().unwrap();
            self.finish_local_reload_operation();
            self.bg_refreshing = false;
            self.diff_loading = false;
            match handle.await {
                Ok(Ok((
                    files,
                    moved,
                    branch,
                    gen_patterns,
                    documentation_patterns,
                    commits,
                    base_sha,
                    head_sha,
                ))) => {
                    self.handle_local_reload_success(
                        files,
                        moved,
                        branch,
                        gen_patterns,
                        documentation_patterns,
                        commits,
                        base_sha,
                        head_sha,
                    );
                    tick_redraw = true;
                }
                Ok(Err(e)) => {
                    self.set_error_flash_message(format!("Reload failed: {e:#}"));
                    tick_redraw = true;
                }
                Err(e) => {
                    crate::telemetry::record_join_error("local_reload", &e);
                    self.set_error_flash_message(format!("Reload failed: {e}"));
                    tick_redraw = true;
                }
            }
        }
        if let Some((ref handle, _)) = bg_tasks.ci_annotations
            && handle.is_finished()
        {
            let (handle, key) = bg_tasks.ci_annotations.take().unwrap();
            if let Ok(annotations) = handle.await {
                let is_current = self.review.head_sha.as_deref() == Some(key.2.as_str())
                    && self
                        .current_pr_key()
                        .is_some_and(|(owner, repo, _)| owner == key.0 && repo == key.1);
                if is_current && self.apply_ci_annotations(annotations) {
                    if let Screen::Review(idx) = self.screen
                        && let Some(pr) = self.pull_requests.get(idx)
                    {
                        let cache_key = (pr.owner.clone(), pr.repo.clone(), pr.number);
                        if let Some(entry) = self.diff_cache.get_mut(&cache_key) {
                            entry.ci_annotation_map = self.ci_annotation_map.clone();
                        }
                    }
                    tick_redraw = true;
                }
            }
        }
        if let Some(ref handle) = bg_tasks.toggle_draft
            && handle.is_finished()
        {
            let handle = bg_tasks.toggle_draft.take().unwrap();
            self.active_operation = None;
            match handle.await {
                Ok(Ok((key, is_draft))) => {
                    self.handle_toggle_draft_success(&key, is_draft);
                }
                Ok(Err(e)) => {
                    self.set_error_flash_message(format!("Draft toggle failed: {e:#}"));
                }
                Err(e) => {
                    crate::telemetry::record_join_error("toggle_draft", &e);
                    self.set_error_flash_message(format!("Draft toggle failed: {e}"));
                }
            }
            self.release_deferred_pr_list_refresh();
            tick_redraw = true;
        }
        if let Some(ref handle) = bg_tasks.set_pr_labels
            && handle.is_finished()
        {
            let handle = bg_tasks.set_pr_labels.take().unwrap();
            self.active_operation = None;
            match handle.await {
                Ok(Ok((key, labels))) => {
                    self.handle_set_pr_labels_success(&key, labels);
                }
                Ok(Err(e)) => {
                    self.set_error_flash_message(format!("Label update failed: {e:#}"));
                }
                Err(e) => {
                    crate::telemetry::record_join_error("set_pr_labels", &e);
                    self.set_error_flash_message(format!("Label update failed: {e}"));
                }
            }
            self.release_deferred_pr_list_refresh();
            tick_redraw = true;
        }
        if let Some((ref handle, _)) = bg_tasks.repo_labels
            && handle.is_finished()
        {
            let (handle, repo_key) = bg_tasks.repo_labels.take().unwrap();
            let result = match handle.await {
                Ok(result) => result,
                Err(error) => {
                    crate::telemetry::record_join_error("fetch_repo_labels", &error);
                    Err(anyhow::anyhow!("{error}"))
                }
            };
            tick_redraw |= self.apply_repo_labels_result(repo_key, result);
        }
        if let Some(ref handle) = bg_tasks.close_pr
            && handle.is_finished()
        {
            let handle = bg_tasks.close_pr.take().unwrap();
            self.active_operation = None;
            match handle.await {
                Ok(Ok((key, outcome))) => {
                    let closed = self.handle_close_pr_success(&key);
                    // The close already landed, so a branch that survived is a
                    // note appended to a success — never a "Close failed".
                    let message = match outcome {
                        github::client::ClosePrOutcome::BranchDeleted => {
                            format!("{closed}, branch deleted")
                        }
                        github::client::ClosePrOutcome::BranchKept(reason) => {
                            format!("{closed} (branch kept: {reason})")
                        }
                    };
                    self.flash_message = Some((message, self.tick_count + 40));
                    self.schedule_or_defer_pr_list_refresh();
                }
                Ok(Err(e)) => {
                    self.set_error_flash_message(format!("Close failed: {e:#}"));
                }
                Err(e) => {
                    crate::telemetry::record_join_error("close_pr", &e);
                    self.set_error_flash_message(format!("Close failed: {e}"));
                }
            }
            self.release_deferred_pr_list_refresh();
            tick_redraw = true;
        }
        if let Some(ref handle) = bg_tasks.merge
            && handle.is_finished()
        {
            let handle = bg_tasks.merge.take().unwrap();
            let operation = self.active_operation.take();
            match handle.await {
                Ok(Ok(result)) => {
                    let (message, flash_ticks) = self.handle_merge_success(result);
                    self.flash_message = Some((message, self.tick_count + flash_ticks));
                    self.merge_state.body = TextArea::default();
                    self.schedule_or_defer_pr_list_refresh();
                }
                Ok(Err(e)) => {
                    self.set_error_flash_message(format_merge_task_failure_message(operation, &e));
                }
                Err(e) => {
                    crate::telemetry::record_join_error("merge_pr", &e);
                    let err = anyhow::Error::msg(e.to_string());
                    self.set_error_flash_message(format_merge_task_failure_message(
                        operation, &err,
                    ));
                }
            }
            self.release_deferred_pr_list_refresh();
            tick_redraw = true;
        }
        {
            let mut remaining = Vec::new();
            for handle in bg_tasks.toggle_thread.drain(..) {
                if handle.is_finished() {
                    self.active_operation = match self.active_operation {
                        Some(ActiveOperation::UpdatingThread { .. }) => None,
                        operation => operation,
                    };
                    match handle.await {
                        Ok((key, comment_id, resolved, Ok(()))) => {
                            if self.is_current_pr(&key) {
                                self.toggle_thread_resolved(comment_id, resolved);
                                self.versions.bump_comments();
                                self.rebuild_comment_index();
                            }
                            self.pr_mutation_revision = self.pr_mutation_revision.wrapping_add(1);
                            if let Some(pr) = self.pull_requests.iter_mut().find(|pr| {
                                pr.owner == key.0 && pr.repo == key.1 && pr.number == key.2
                            }) {
                                pr.unresolved_review_thread_count = if resolved {
                                    pr.unresolved_review_thread_count.saturating_sub(1)
                                } else {
                                    pr.unresolved_review_thread_count.saturating_add(1)
                                };
                                self.versions.bump_prs();
                                self.save_current_pr_cache();
                            }
                            let msg = if resolved {
                                "Thread resolved"
                            } else {
                                "Thread unresolved"
                            };
                            self.flash_message = Some((msg.to_string(), self.tick_count + 25));
                        }
                        Ok((_, _, _, Err(e))) => {
                            self.set_error_flash_message(format!("Thread update failed: {e:#}"));
                        }
                        Err(e) => {
                            crate::telemetry::record_join_error("toggle_thread_resolved", &e);
                            self.set_error_flash_message(format!("Thread update failed: {e}"));
                        }
                    }
                    tick_redraw = true;
                } else {
                    remaining.push(handle);
                }
            }
            bg_tasks.toggle_thread = remaining;
        }
        if let Some(ref handle) = bg_tasks.github_mutation
            && handle.is_finished()
        {
            let handle = bg_tasks.github_mutation.take().unwrap();
            let completed_operation = self.active_operation.take();
            match handle.await {
                Ok(Ok(message)) => {
                    self.flash_message = Some((message, self.tick_count + 25));
                    if matches!(
                        completed_operation,
                        Some(
                            ActiveOperation::RequestingReview
                                | ActiveOperation::RerunningCi
                                | ActiveOperation::UpdatingBranch
                        )
                    ) {
                        if self.tick_count >= self.pr_list_refresh_after {
                            self.bg_refreshing = true;
                            self.schedule_or_defer_pr_list_refresh();
                        } else {
                            self.pr_list_refresh_pending = true;
                        }
                    }
                }
                Ok(Err(e)) => {
                    self.set_error_flash_message(format!("GitHub operation failed: {e:#}"));
                }
                Err(e) => {
                    crate::telemetry::record_join_error("github_mutation", &e);
                    self.set_error_flash_message(format!("GitHub operation failed: {e}"));
                }
            }
            tick_redraw = true;
        }
        tick_redraw |= self.drain_check_summaries(bg_tasks).await;
        self.schedule_list_prefetch(bg_tasks);
        if let Some((ref handle, _)) = bg_tasks.comments
            && handle.is_finished()
        {
            let (handle, key) = bg_tasks.comments.take().unwrap();
            if let Ok(Ok(refresh)) = handle.await
                && self.is_current_pr(&key)
            {
                let mut changed = false;
                if let Some(comments) = refresh.review_threads {
                    self.diff_comments = Arc::new(comments);
                    self.rebuild_comment_index();
                    changed = true;
                }
                if let Some(pr_comments) = refresh.pr_comments {
                    self.pr_comments = Arc::new(pr_comments);
                    changed = true;
                }
                if let Some(last_review_sha) = refresh.last_review_sha {
                    self.last_review_sha = last_review_sha;
                }
                self.comments_loaded = true;
                if changed {
                    self.versions.bump_comments();
                    self.build_timeline();
                    self.sync_unresolved_count_from_review_threads();
                    self.flash_message =
                        Some(("Comments updated".to_string(), self.tick_count + 25));
                    tick_redraw = true;
                }
            }
        }
        if let Some((ref handle, _)) = bg_tasks.checks
            && handle.is_finished()
        {
            let (handle, pr_keys) = bg_tasks.checks.take().unwrap();
            let was_bg_refreshing = self.bg_refreshing;
            match handle.await {
                Ok(result) => {
                    let has_updates = result.updates.iter().any(Option::is_some);
                    if let Some(rate_limit) = result.rate_limit.as_ref() {
                        let now = std::time::SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)
                            .unwrap_or_default()
                            .as_secs() as i64;
                        let delay = graphql_budget_delay_ticks_at(rate_limit, now);
                        let deadline = self.tick_count.saturating_add(delay);
                        bg_tasks.checks_refresh_blocked_until =
                            bg_tasks.checks_refresh_blocked_until.max(deadline);
                        self.pr_list_refresh_after = self.pr_list_refresh_after.max(deadline);
                    }
                    let checks_are_current =
                        bg_tasks.checks_status_generation == self.pr_status_generation;
                    if has_updates && checks_are_current {
                        let pending_mutations = self.local_pr_mutations.len();
                        let before =
                            super::run_support::checks_poll_snapshot(&self.pull_requests, &pr_keys);
                        let hydrated = self.apply_ci_checks_updates(&pr_keys, result.updates);
                        let changed = before
                            != super::run_support::checks_poll_snapshot(
                                &self.pull_requests,
                                &pr_keys,
                            );
                        if !changed && pending_mutations != self.local_pr_mutations.len() {
                            self.save_current_pr_cache();
                        }
                        if hydrated.is_empty() {
                            // Every update was for a head the list has not caught up
                            // with; nothing became current, so wait for the list
                            // refresh instead of refetching at once.
                            bg_tasks.checks_refresh_blocked_until = bg_tasks
                                .checks_refresh_blocked_until
                                .max(self.tick_count.saturating_add(PR_LIST_REFRESH_TICKS));
                        }
                        for key in hydrated {
                            bg_tasks.checks_refreshed_at.insert(key, self.tick_count);
                        }
                        if changed {
                            self.versions.bump_prs();
                            let mut inbox_changed = false;
                            for pr in &self.pull_requests {
                                inbox_changed |= self.inbox_store.observe(pr);
                            }
                            if inbox_changed {
                                self.inbox_store.save();
                            }
                            self.save_current_pr_cache();
                            tick_redraw = true;
                            // Replaces a fetch in flight: it may have read the
                            // runs from before this change.
                            if let Some(key) = self.ci_annotation_refetch_key(&pr_keys) {
                                if self.open_review_has_no_failed_checks() {
                                    tick_redraw |= self.apply_ci_annotations(Some(Vec::new()));
                                } else {
                                    let (owner, repo, sha) = key.clone();
                                    bg_tasks.ci_annotations = Some((
                                        crate::telemetry::spawn_blocking(
                                            "fetch_check_annotations",
                                            move || {
                                                github::client::fetch_check_annotations(
                                                    &owner, &repo, &sha,
                                                )
                                            },
                                        ),
                                        key,
                                    ));
                                }
                            }
                            if self.ci_popup.open {
                                self.ci_summary_refresh = true;
                            }
                        }
                    } else if has_updates && !checks_are_current {
                        tracing::debug!(
                            checks_status_generation = bg_tasks.checks_status_generation,
                            current_status_generation = self.pr_status_generation,
                            "discarding_stale_checks_refresh"
                        );
                    } else {
                        bg_tasks.checks_refresh_blocked_until = bg_tasks
                            .checks_refresh_blocked_until
                            .max(self.tick_count.saturating_add(750));
                    }
                }
                Err(error) => {
                    crate::telemetry::record_join_error("refresh_checks", &error);
                    bg_tasks.checks_refresh_blocked_until = self.tick_count.saturating_add(750);
                }
            }
            if matches!(self.screen, Screen::List) {
                self.bg_refreshing = bg_tasks.pr_list.is_some();
            }
            // The spinner animated on its own redraws; its last frame needs one too.
            tick_redraw |= was_bg_refreshing && !self.bg_refreshing;
            if bg_tasks.pr_list.is_none() {
                self.release_deferred_pr_list_refresh();
            }
        }
        if let Some((ref handle, _)) = bg_tasks.etag
            && handle.is_finished()
        {
            let (handle, key) = bg_tasks.etag.take().unwrap();
            if let Ok(github::client::EtagCheckResult::Modified(update)) = handle.await
                && self.is_current_pr(&key)
            {
                let update: github::client::EtagUpdate = update;
                let should_refresh = self.comment_etag.is_some();
                self.comment_etag = Some(update.etag);
                if should_refresh
                    && bg_tasks.comments.is_none()
                    && let Screen::Review(idx) = self.screen
                    && let Some(pr) = self.pull_requests.get(idx)
                {
                    let pr_key = (pr.owner.clone(), pr.repo.clone(), pr.number);
                    let (owner, repo, number) = pr_key.clone();
                    let pages = update.pages;
                    let existing = Arc::clone(&self.pr_comments);
                    bg_tasks.comments = Some((
                        crate::telemetry::spawn_blocking_result("refresh_comments", move || {
                            github::client::comments_from_etag_pages(
                                &owner,
                                &repo,
                                number,
                                &pages,
                                existing.as_ref(),
                            )
                        }),
                        pr_key,
                    ));
                }
            }
        }
        if bg_tasks.pr_list.is_none()
            && bg_tasks.checks.is_none()
            && bg_tasks.toggle_draft.is_none()
            && bg_tasks.set_pr_labels.is_none()
            && bg_tasks.close_pr.is_none()
            && bg_tasks.merge.is_none()
        {
            self.release_deferred_pr_list_refresh();
        }
        self.schedule_pr_list_refresh(bg_tasks);
        self.schedule_failed_checks_refresh(bg_tasks);
        self.schedule_unresolved_refresh(bg_tasks);
        self.schedule_comment_etag_check(bg_tasks);
        self.schedule_code_owner_refresh(bg_tasks);
        self.schedule_check_summaries(bg_tasks);
        self.schedule_repo_labels_fetch(bg_tasks);

        if self.local_reload_requested
            && !self.local_reload_is_blocked(bg_tasks)
            && self.pending_action.is_none()
        {
            self.local_reload_requested = false;
            self.pending_action = Some(PendingAction::LocalReload);
        }

        self.release_queued_github_mutation();

        let splash_animation_visible = self.loading
            || (matches!(self.screen, Screen::List)
                && self.pull_requests.is_empty()
                && !self.agent_list.open);
        let spinner_animation_visible = self.bg_refreshing
            || self.diff_loading
            || self.active_operation.is_some()
            || self.local_checkout_loading()
            || self
                .label_editor
                .as_ref()
                .is_some_and(|editor| editor.loading);
        let splash_frame_changed = previous_tick / 2 != self.tick_count / 2
            || previous_tick / 3 != self.tick_count / 3
            || previous_tick / 4 != self.tick_count / 4;
        let spinner_frame_changed =
            previous_tick / 3 != self.tick_count / 3 || previous_tick / 4 != self.tick_count / 4;
        let has_animation = self.background_agent_animation_visible()
            || (splash_animation_visible && splash_frame_changed)
            || (self.agent_list_mascot_visible()
                && crate::ui::mascot_frame_changed(previous_tick, self.tick_count))
            || (spinner_animation_visible && spinner_frame_changed);
        needs_redraw |= self.drain_code_owner_task(bg_tasks).await;
        needs_redraw |= self.drain_image_tasks(bg_tasks).await;
        needs_redraw |= self.drain_snippet_tasks(bg_tasks).await;
        needs_redraw |= self.drain_pr_title_tasks(bg_tasks).await;
        needs_redraw |= self.drain_ci_log_tasks(bg_tasks).await;
        needs_redraw |= self.drain_annotation_tasks(bg_tasks).await;

        if tick_redraw || has_animation {
            needs_redraw = true;
        }

        needs_redraw
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stale_key() -> super::super::run_tasks::PullRequestKey {
        ("owner".to_string(), "repo".to_string(), 1)
    }

    fn two_pr_app() -> App {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        app.pull_requests = vec![
            PullRequest::for_test("owner", "repo", 1),
            PullRequest::for_test("owner", "repo", 2),
        ];
        // The user left PR #1 while its fetches were still in flight and is now
        // reviewing PR #2.
        app.screen = Screen::Review(1);
        app
    }

    #[tokio::test]
    async fn worktree_preparation_survives_github_mutation_success_and_failure() {
        for succeeds in [true, false] {
            let mut app = two_pr_app();
            app.start_operation(ActiveOperation::PreparingWorktree);
            app.start_operation(ActiveOperation::AddingReaction);
            app.queued_github_mutations
                .push_back(PendingAction::ToggleDraft {
                    key: stale_key(),
                    make_draft: false,
                });
            let mut bg_tasks = BgTasks {
                local_checkout: Some(tokio::spawn(std::future::pending())),
                github_mutation: Some(tokio::spawn(async move {
                    if succeeds {
                        Ok("Reaction added".to_string())
                    } else {
                        Err(anyhow::anyhow!("API request failed"))
                    }
                })),
                ..BgTasks::default()
            };
            tokio::task::yield_now().await;

            app.handle_tick_event(&mut bg_tasks).await;

            assert!(bg_tasks.github_mutation.is_none());
            assert!(app.local_checkout_loading());
            assert_eq!(
                app.background_operation(),
                Some(ActiveOperation::PreparingWorktree)
            );
            assert!(matches!(
                app.pending_action,
                Some(PendingAction::ToggleDraft { key: (_, _, 1), .. })
            ));
            bg_tasks.local_checkout.take().unwrap().abort();
        }
    }

    #[tokio::test]
    async fn worktree_preparation_success_and_failure_preserve_pending_github_mutation() {
        for succeeds in [true, false] {
            let mut app = two_pr_app();
            app.start_operation(ActiveOperation::PreparingWorktree);
            app.start_operation(ActiveOperation::AddingReaction);
            app.local_checkout_pr = app.current_pr_key();
            let mut bg_tasks = BgTasks {
                local_checkout: Some(tokio::spawn(async move {
                    if succeeds {
                        Ok((Vec::new(), MovedCodeMap::empty(), PathBuf::from("/tmp/wt")))
                    } else {
                        Err(anyhow::anyhow!("Checkout failed"))
                    }
                })),
                github_mutation: Some(tokio::spawn(std::future::pending())),
                ..BgTasks::default()
            };
            tokio::task::yield_now().await;

            app.handle_tick_event(&mut bg_tasks).await;

            assert!(!app.local_checkout_loading());
            assert_eq!(app.local_checkout_pr, None);
            assert_eq!(
                app.background_operation(),
                Some(ActiveOperation::AddingReaction)
            );
            assert_eq!(app.worktree_path.is_some(), succeeds);
            bg_tasks.github_mutation.take().unwrap().abort();
        }
    }

    #[tokio::test]
    async fn worktree_preparation_result_is_discarded_after_switching_prs_during_mutation() {
        let mut app = two_pr_app();
        app.start_operation(ActiveOperation::PreparingWorktree);
        app.start_operation(ActiveOperation::AddingReaction);
        app.local_checkout_pr = Some(stale_key());
        let mut bg_tasks = BgTasks {
            local_checkout: Some(tokio::spawn(async {
                Ok((Vec::new(), MovedCodeMap::empty(), PathBuf::from("/tmp/wt")))
            })),
            github_mutation: Some(tokio::spawn(std::future::pending())),
            ..BgTasks::default()
        };
        tokio::task::yield_now().await;

        app.handle_tick_event(&mut bg_tasks).await;

        assert!(!app.local_checkout_loading());
        assert_eq!(app.worktree_path, None);
        assert_eq!(app.active_operation, Some(ActiveOperation::AddingReaction));
        bg_tasks.github_mutation.take().unwrap().abort();
    }

    #[test]
    fn green_checks_of_another_head_do_not_rule_out_failed_annotations() {
        let mut app = two_pr_app();
        app.pull_requests[1].status_hydrated = true;
        app.pull_requests[1].head_oid = "old".into();
        app.review.head_sha = Some("new".into());
        assert!(!app.open_review_has_no_failed_checks());
        app.pull_requests[1].head_oid = "new".into();
        assert!(app.open_review_has_no_failed_checks());
    }

    #[tokio::test]
    async fn ci_elapsed_clock_redraws_during_api_cooldown_and_stops_when_closed() {
        let mut app = two_pr_app();
        app.loading = false;
        app.tick_count = 100;
        app.ci_popup.open = true;
        app.pull_requests[1]
            .check_runs
            .push(crate::types::CheckRun {
                name: "test".into(),
                state: crate::types::ChecksState::Pending,
                status: String::new(),
                details_url: String::new(),
                conclusion: String::new(),
                started_at: Some("2026-07-21T10:00:00Z".into()),
                completed_at: None,
                output_summary: String::new(),
            });
        let mut tasks = BgTasks {
            checks_refresh_blocked_until: 5000,
            ..BgTasks::default()
        };
        assert!(app.handle_tick_event_elapsed(&mut tasks, 13).await);
        assert!(tasks.checks.is_none());
        app.ci_popup.open = false;
        assert!(!app.handle_tick_event_elapsed(&mut tasks, 13).await);
        app.ci_popup.open = true;
        app.pull_requests[1].check_runs[0].state = ChecksState::Success;
        assert!(!app.handle_tick_event_elapsed(&mut tasks, 13).await);
    }

    #[test]
    fn ci_elapsed_refresh_keeps_selection_when_completed_checks_reorder() {
        let mut app = two_pr_app();
        app.ci_popup.open = true;
        let run = |name: &str| crate::types::CheckRun {
            name: name.into(),
            state: ChecksState::Pending,
            status: String::new(),
            details_url: format!("https://github.com/owner/repo/{name}"),
            conclusion: String::new(),
            started_at: None,
            completed_at: None,
            output_summary: String::new(),
        };
        let a = run("build");
        let b = run("test");
        app.pull_requests[1].check_runs = vec![a.clone(), b.clone()];
        app.ci_popup.index = 1;
        app.ci_popup.annotation_scroll = 7;
        let update = |check_runs| {
            Some(github::client::ChecksUpdate {
                checks_state: ChecksState::Success,
                check_runs,
                draft: false,
                conflicting: false,
                mergeable_state: None,
                review_decision: None,
                merge_state_status: None,
                reviewers: Vec::new(),
                review_state: ReviewState::Mine,
                directly_requested: false,
                head_ref_name: String::new(),
                head_oid: String::new(),
                required_approving_review_count: 0,
                requires_code_owner_reviews: false,
            })
        };
        let keys = vec![("owner".into(), "repo".into(), 2)];
        app.apply_ci_checks_updates(&keys, vec![update(vec![b, a.clone()])]);
        assert_eq!(app.ci_popup.index, 0);
        assert_eq!(app.ci_popup.annotation_scroll, 7);
        app.apply_ci_checks_updates(&keys, vec![update(vec![a])]);
        assert_eq!(app.ci_popup.index, 0);
        assert_eq!(app.ci_popup.annotation_scroll, 0);
    }

    fn ci_elapsed_completed_check(name: &str) -> crate::types::CheckRun {
        crate::types::CheckRun {
            name: name.into(),
            state: ChecksState::Success,
            status: String::new(),
            details_url: format!("https://github.com/owner/repo/{name}"),
            conclusion: "SUCCESS".into(),
            started_at: Some("2026-07-21T10:00:00Z".into()),
            completed_at: Some("2026-07-21T10:01:00Z".into()),
            output_summary: String::new(),
        }
    }

    fn ci_elapsed_checks_update(
        check_runs: Vec<crate::types::CheckRun>,
        head_oid: &str,
    ) -> github::client::ChecksUpdate {
        github::client::ChecksUpdate {
            checks_state: ChecksState::Success,
            check_runs,
            draft: false,
            conflicting: false,
            mergeable_state: None,
            review_decision: None,
            merge_state_status: None,
            reviewers: Vec::new(),
            review_state: ReviewState::Mine,
            directly_requested: false,
            head_ref_name: String::new(),
            head_oid: head_oid.into(),
            required_approving_review_count: 0,
            requires_code_owner_reviews: false,
        }
    }

    #[test]
    fn ci_elapsed_stale_head_refresh_preserves_selection_and_detail_position() {
        let mut app = two_pr_app();
        app.ci_popup.open = true;
        app.pull_requests[1].head_oid = "current-head".into();
        app.pull_requests[1].check_runs = vec![
            ci_elapsed_completed_check("build"),
            ci_elapsed_completed_check("test"),
        ];
        app.ci_popup.index = 1;
        app.ci_popup.annotation_scroll = 7;
        app.set_ci_detail_cursor(9);
        app.ci_popup.detail_max_scroll_index.set(1);
        let keys = vec![("owner".into(), "repo".into(), 2)];
        let update =
            ci_elapsed_checks_update(vec![ci_elapsed_completed_check("build")], "previous-head");

        let hydrated = app.apply_ci_checks_updates(&keys, vec![Some(update)]);

        assert!(hydrated.is_empty());
        assert_eq!(app.pull_requests[1].check_runs.len(), 2);
        assert_eq!(app.pull_requests[1].head_oid, "current-head");
        assert_eq!(app.ci_popup.index, 1);
        assert_eq!(app.ci_popup.annotation_scroll, 7);
        assert_eq!(app.ci_detail_cursor(), 9);
        assert_eq!(app.ci_popup.detail_max_scroll_index.get(), 1);
    }

    #[test]
    fn ci_annotations_are_refetched_only_for_the_open_pr_with_a_known_head() {
        let mut app = two_pr_app();
        let open = vec![("owner".to_string(), "repo".to_string(), 2)];
        let other = vec![("owner".to_string(), "repo".to_string(), 1)];
        assert_eq!(
            app.ci_annotation_refetch_key(&open),
            None,
            "head not loaded yet"
        );

        app.review.head_sha = Some("abc".into());
        assert_eq!(
            app.ci_annotation_refetch_key(&open),
            Some(("owner".to_string(), "repo".to_string(), "abc".to_string()))
        );
        assert_eq!(app.ci_annotation_refetch_key(&other), None);

        app.screen = Screen::List;
        assert_eq!(app.ci_annotation_refetch_key(&open), None);
    }

    #[test]
    fn a_successful_empty_annotation_fetch_clears_the_previous_runs_annotations() {
        let mut app = two_pr_app();
        let stale = crate::pipeline::ci::CiAnnotation {
            path: "src/lib.rs".into(),
            start_line: 1,
            end_line: 1,
            level: crate::pipeline::ci::AnnotationLevel::Failure,
            message: "fixed by the re-run".into(),
            title: String::new(),
            check_name: "test".into(),
        };
        app.ci_annotation_map = crate::pipeline::ci::build_annotation_map(vec![stale]);
        let version = app.versions.ci();

        assert!(
            !app.apply_ci_annotations(None),
            "a failed fetch is not an answer"
        );
        assert!(!app.ci_annotation_map.is_empty());

        assert!(app.apply_ci_annotations(Some(Vec::new())));
        assert!(app.ci_annotation_map.is_empty());
        assert_ne!(app.versions.ci(), version);

        assert!(
            !app.apply_ci_annotations(Some(Vec::new())),
            "nothing to clear, nothing to redraw"
        );
    }

    #[test]
    fn the_detail_cursor_restarts_when_the_log_being_read_is_dropped() {
        let mut app = two_pr_app();
        app.ci_popup.open = true;
        app.pull_requests[1].head_oid = "head".into();
        let run = ci_elapsed_completed_check("test");
        app.pull_requests[1].check_runs = vec![run.clone()];
        app.ci_popup.index = 0;
        app.cache_ci_log(
            run.details_url.clone(),
            CiLogState::Loaded(Arc::new("long log\n".repeat(50))),
        );
        app.set_ci_detail_cursor(40);
        let mut again = run.clone();
        again.completed_at = Some("2026-07-21T10:09:00Z".into());
        let keys = vec![("owner".into(), "repo".into(), 2)];

        app.apply_ci_checks_updates(
            &keys,
            vec![Some(ci_elapsed_checks_update(vec![again], "head"))],
        );

        assert_eq!(
            app.ci_detail_cursor(),
            0,
            "cursor points past the dropped log"
        );
    }

    #[test]
    fn cached_ci_log_is_dropped_when_its_check_ran_again() {
        let mut app = two_pr_app();
        app.pull_requests[1].head_oid = "head".into();
        let kept = ci_elapsed_completed_check("build");
        let rerun = ci_elapsed_completed_check("test");
        app.pull_requests[1].check_runs = vec![kept.clone(), rerun.clone()];
        for run in [&kept, &rerun] {
            app.cache_ci_log(
                run.details_url.clone(),
                CiLogState::Loaded(Arc::new("log of the first attempt".into())),
            );
        }
        let mut second_attempt = rerun.clone();
        second_attempt.completed_at = Some("2026-07-21T10:09:00Z".into());
        let keys = vec![("owner".into(), "repo".into(), 2)];

        app.apply_ci_checks_updates(
            &keys,
            vec![Some(ci_elapsed_checks_update(
                vec![kept.clone(), second_attempt],
                "head",
            ))],
        );

        assert!(
            app.ci_log_state(&rerun.details_url).is_none(),
            "log of a superseded attempt is still served"
        );
        assert!(app.ci_log_state(&kept.details_url).is_some());
    }

    #[test]
    fn ci_elapsed_removed_selection_falls_back_to_a_filtered_visible_check() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

        let mut app = two_pr_app();
        app.ci_popup.open = true;
        app.pull_requests[1].check_runs = ["build", "test-linux", "test-macos"]
            .map(ci_elapsed_completed_check)
            .to_vec();
        app.handle_ci_popup_key(KeyEvent::new(KeyCode::Char('/'), KeyModifiers::NONE));
        for character in "test".chars() {
            app.handle_ci_popup_key(KeyEvent::new(KeyCode::Char(character), KeyModifiers::NONE));
        }
        app.handle_ci_popup_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(app.ci_popup.index, 1);
        app.ci_popup.annotation_scroll = 7;
        app.set_ci_detail_cursor(9);
        app.ci_popup.detail_pending_scroll.set(Some(3));
        app.ci_popup.detail_end_offset.set(Some(2));
        app.ci_popup.detail_pending_focus_group.set(Some(1));
        let keys = vec![("owner".into(), "repo".into(), 2)];
        let update = ci_elapsed_checks_update(
            vec![
                ci_elapsed_completed_check("test-macos"),
                ci_elapsed_completed_check("build"),
            ],
            "",
        );

        app.apply_ci_checks_updates(&keys, vec![Some(update)]);

        assert_eq!(app.ci_popup.search.query(), "test");
        assert_eq!(app.visible_ci_check_indices(), vec![0]);
        assert_eq!(app.ci_popup.index, 0);
        assert_eq!(app.pull_requests[1].check_runs[0].name, "test-macos");
        assert_eq!(app.ci_popup.annotation_scroll, 0);
        assert_eq!(app.ci_detail_cursor(), 0);
        assert_eq!(app.ci_popup.detail_pending_scroll.get(), None);
        assert_eq!(app.ci_popup.detail_end_offset.get(), None);
        assert_eq!(app.ci_popup.detail_pending_focus_group.get(), None);
    }

    #[test]
    fn ci_popup_selects_top_priority_check_when_checks_finish_loading() {
        let mut app = two_pr_app();
        app.toggle_checks_panel();
        assert!(app.ci_popup.open);

        let pass = ci_elapsed_completed_check("pass");
        let mut fail = ci_elapsed_completed_check("fail");
        fail.state = ChecksState::Failure;
        fail.conclusion = "FAILURE".into();
        let keys = vec![("owner".into(), "repo".into(), 2)];
        let update = ci_elapsed_checks_update(vec![pass, fail], "");

        app.apply_ci_checks_updates(&keys, vec![Some(update)]);

        assert_eq!(
            app.pull_requests[1].check_runs[app.ci_popup.index].name,
            "fail"
        );
    }

    #[tokio::test]
    async fn ci_elapsed_completed_popup_stays_idle_with_pending_checks_on_another_pr() {
        let mut app = two_pr_app();
        app.loading = false;
        app.tick_count = 100;
        app.ci_popup.open = true;
        app.pull_requests[0].checks_state = ChecksState::Pending;
        app.pull_requests[1].checks_state = ChecksState::Success;
        app.pull_requests[1].check_runs = vec![ci_elapsed_completed_check("test")];
        let mut tasks = BgTasks::default();
        // The open PR was refreshed just now, so only PR #1's pending checks
        // could make a poll due — and PR #1 is not on screen.
        let open = &app.pull_requests[1];
        tasks.checks_refreshed_at.insert(
            (
                open.owner.clone(),
                open.repo.clone(),
                open.number,
                open.head_oid.clone(),
            ),
            app.tick_count,
        );

        assert!(!app.handle_tick_event_elapsed(&mut tasks, 13).await);
        assert!(!app.handle_tick_event_elapsed(&mut tasks, 13).await);

        assert!(tasks.checks.is_none());
        assert_eq!(tasks.last_failed_checks_refresh, 0);
        assert!(!app.bg_refreshing);
    }

    async fn deliver_checks_result(app: &mut App, tasks: &mut BgTasks) {
        let head_oid = app.pull_requests[1].head_oid.clone();
        tasks.checks_status_generation = app.pr_status_generation;
        tasks.checks = Some((
            tokio::spawn(async move {
                crate::github::client::ChecksRefresh {
                    updates: vec![Some(ci_elapsed_checks_update(
                        vec![ci_elapsed_completed_check("test")],
                        &head_oid,
                    ))],
                    rate_limit: None,
                }
            }),
            vec![("owner".to_string(), "repo".to_string(), 2)],
        ));
        tokio::task::yield_now().await;
        app.handle_tick_event(tasks).await;
    }

    #[test]
    fn a_healthy_budget_never_blocks_a_manual_refresh() {
        assert_eq!(pr_list_backoff_ticks(PR_LIST_REFRESH_TICKS, 0), (0, false));
        assert_eq!(
            pr_list_backoff_ticks(PR_LIST_REFRESH_TICKS, 200),
            (200, false)
        );
        assert_eq!(pr_list_backoff_ticks(1_500, 200), (1_500, true));
        assert_eq!(pr_list_backoff_ticks(750, 4_000), (4_000, true));
    }

    #[tokio::test]
    async fn unchanged_checks_result_records_the_poll_without_invalidating_pr_state() {
        let mut app = two_pr_app();
        app.loading = false;
        app.tick_count = 100;
        let mut tasks = BgTasks::default();

        deliver_checks_result(&mut app, &mut tasks).await;
        let version_after_change = app.versions.prs();
        assert!(version_after_change > 0, "first result changed the PR");

        tasks.checks_refreshed_at.clear();
        deliver_checks_result(&mut app, &mut tasks).await;

        assert_eq!(
            app.versions.prs(),
            version_after_change,
            "identical checks result invalidated pr_version caches"
        );
        assert_eq!(
            tasks.checks_refreshed_at.len(),
            1,
            "the poll must still count so the TTL paces the next one"
        );
    }

    #[tokio::test]
    async fn an_unchanged_checks_result_still_redraws_to_clear_the_list_spinner() {
        let mut app = two_pr_app();
        app.loading = false;
        app.tick_count = 100;
        let mut tasks = BgTasks::default();
        deliver_checks_result(&mut app, &mut tasks).await;

        app.screen = Screen::List;
        app.bg_refreshing = true;
        tasks.checks_refreshed_at.clear();
        // Keep the schedulers quiet so the tick ends with nothing in flight.
        tasks.checks_refresh_blocked_until = usize::MAX;
        app.pr_list_refresh_after = usize::MAX;
        let head_oid = app.pull_requests[1].head_oid.clone();
        tasks.checks_status_generation = app.pr_status_generation;
        tasks.checks = Some((
            tokio::spawn(async move {
                crate::github::client::ChecksRefresh {
                    updates: vec![Some(ci_elapsed_checks_update(
                        vec![ci_elapsed_completed_check("test")],
                        &head_oid,
                    ))],
                    rate_limit: None,
                }
            }),
            vec![("owner".to_string(), "repo".to_string(), 2)],
        ));
        tokio::task::yield_now().await;
        app.pending_action = None;

        let redraw = app.handle_tick_event(&mut tasks).await;

        assert!(!app.bg_refreshing);
        assert!(redraw, "the spinner's last frame would stay on screen");
    }

    #[tokio::test]
    async fn checks_result_for_a_superseded_head_backs_off_instead_of_refetching() {
        let mut app = two_pr_app();
        app.loading = false;
        app.tick_count = 100;
        app.pull_requests[1].head_oid = "head-known".to_string();
        let mut tasks = BgTasks {
            checks_status_generation: app.pr_status_generation,
            ..BgTasks::default()
        };
        tasks.checks = Some((
            tokio::spawn(async {
                crate::github::client::ChecksRefresh {
                    updates: vec![Some(crate::github::client::ChecksUpdate {
                        checks_state: ChecksState::Success,
                        check_runs: Vec::new(),
                        draft: false,
                        conflicting: false,
                        mergeable_state: None,
                        review_decision: None,
                        merge_state_status: None,
                        reviewers: Vec::new(),
                        review_state: crate::types::ReviewState::Other,
                        directly_requested: false,
                        head_ref_name: String::new(),
                        head_oid: "head-pushed-since".to_string(),
                        required_approving_review_count: 0,
                        requires_code_owner_reviews: false,
                    })],
                    rate_limit: None,
                }
            }),
            vec![("owner".to_string(), "repo".to_string(), 2)],
        ));
        tokio::task::yield_now().await;

        app.handle_tick_event(&mut tasks).await;

        assert!(tasks.checks.is_none(), "refetched with no pacing");
        assert!(tasks.checks_refresh_blocked_until > app.tick_count);
    }

    fn prefetched_diff_data(path: &str) -> github::client::DiffData {
        github::client::DiffData {
            files: vec![DiffFile::from_status(path, "modified")],
            viewed: None,
            generated_patterns: Vec::new(),
            documentation_patterns: Vec::new(),
            comments: HashMap::new(),
            pr_comments: Vec::new(),
            pr_body: None,
            pr_reactions: None,
            head_sha: String::new(),
            base_sha: String::new(),
            head_ref_name: String::new(),
            base_ref_name: String::new(),
            additions: 1,
            deletions: 1,
            changed_files: 1,
            commits: Vec::new(),
            last_review_sha: None,
            comment_etag: None,
        }
    }

    #[test]
    fn completed_prefetch_shows_files_while_full_diff_is_still_loading() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();

        runtime.block_on(async {
            let mut app = App::new_test(crate::local::LocalRepo {
                root: std::path::PathBuf::from("/tmp/repo"),
                owner: "owner".to_string(),
                repo: "repo".to_string(),
            });
            let mut pr = PullRequest::for_test("owner", "repo", 1);
            pr.head_oid = "current-head".to_string();
            app.pull_requests = vec![pr];
            app.screen = Screen::Review(0);
            app.diff_loading = true;
            let key = ("owner".to_string(), "repo".to_string(), 1);
            let mut bg_tasks = BgTasks {
                prefetch: Some((
                    tokio::spawn(async {
                        let mut data = prefetched_diff_data("src/available.rs");
                        data.head_sha = "current-head".to_string();
                        Ok((data, MovedCodeMap::empty(), true))
                    }),
                    key,
                )),
                ..BgTasks::default()
            };
            tokio::task::yield_now().await;

            app.handle_tick_event(&mut bg_tasks).await;

            assert!(app.diff_loading);
            assert_eq!(app.diff_files.len(), 1);
            assert_eq!(app.diff_files[0].path, "src/available.rs");
            assert!(bg_tasks.diff.is_some());
        });
    }

    #[tokio::test]
    async fn completed_prefetch_fills_empty_current_review_after_loading_stops() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        let mut pr = PullRequest::for_test("owner", "repo", 1);
        pr.head_oid = "current-head".to_string();
        app.pull_requests = vec![pr];
        app.screen = Screen::Review(0);
        app.pr_panel_view = PrPanelView::Conversation;
        app.diff_loading = false;
        let key = ("owner".to_string(), "repo".to_string(), 1);
        let mut data = prefetched_diff_data("src/available.rs");
        data.head_sha = "current-head".to_string();
        let mut bg_tasks = BgTasks {
            prefetch: Some((
                tokio::spawn(async move { Ok((data, MovedCodeMap::empty(), true)) }),
                key,
            )),
            ..BgTasks::default()
        };
        tokio::task::yield_now().await;

        app.handle_tick_event(&mut bg_tasks).await;

        assert_eq!(app.diff_files().len(), 1);
        assert_eq!(app.diff_files()[0].path, "src/available.rs");
        assert_eq!(app.visible_files().as_ref(), &vec![0]);
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 24)).unwrap();
        terminal.draw(|frame| app.draw(frame)).unwrap();
        let rendered = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect::<String>();
        assert!(rendered.contains("available.rs"), "{rendered}");
    }

    #[tokio::test]
    async fn failed_list_prefetch_backs_off_automatic_retries() {
        for empty_response in [false, true] {
            let mut app = two_pr_app();
            app.local_mode = true;
            app.loading = true;
            app.screen = Screen::List;
            app.tick_count = 100;
            let key = ("owner".into(), "repo".into(), 1);
            let mut tasks = BgTasks {
                prefetch: Some((
                    tokio::spawn(async move {
                        if empty_response {
                            let mut data = prefetched_diff_data("empty");
                            data.files.clear();
                            Ok((data, MovedCodeMap::empty(), false))
                        } else {
                            Err(anyhow::anyhow!("fetch failed"))
                        }
                    }),
                    key,
                )),
                ..BgTasks::default()
            };
            tokio::task::yield_now().await;

            app.handle_tick_event(&mut tasks).await;

            assert!(tasks.prefetch.is_none());
            assert_eq!(tasks.list_prefetch_retry_after, app.tick_count + 750);
        }
    }

    #[test]
    fn prefetch_for_an_older_head_is_not_shown_after_the_pr_updates() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();

        runtime.block_on(async {
            let mut app = App::new_test(crate::local::LocalRepo {
                root: std::path::PathBuf::from("/tmp/repo"),
                owner: "owner".to_string(),
                repo: "repo".to_string(),
            });
            let mut pr = PullRequest::for_test("owner", "repo", 1);
            pr.head_oid = "current-head".to_string();
            app.pull_requests = vec![pr];
            app.screen = Screen::Review(0);
            app.diff_loading = true;
            let key = ("owner".to_string(), "repo".to_string(), 1);
            let mut stale = prefetched_diff_data("stale.rs");
            stale.head_sha = "previous-head".to_string();
            let mut bg_tasks = BgTasks {
                prefetch: Some((
                    tokio::spawn(async move { Ok((stale, MovedCodeMap::empty(), false)) }),
                    key,
                )),
                ..BgTasks::default()
            };
            tokio::task::yield_now().await;

            app.handle_tick_event(&mut bg_tasks).await;

            assert!(app.diff_files.is_empty());
            assert!(bg_tasks.diff.is_some());
            bg_tasks.diff.take().unwrap().0.abort();
        });
    }

    #[test]
    fn completed_prefetch_replaces_cache_from_an_older_head() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();

        runtime.block_on(async {
            let mut app = App::new_test(crate::local::LocalRepo {
                root: std::path::PathBuf::from("/tmp/repo"),
                owner: "owner".to_string(),
                repo: "repo".to_string(),
            });
            let mut pr = PullRequest::for_test("owner", "repo", 1);
            pr.head_oid = "current-head".to_string();
            app.pull_requests = vec![pr];
            app.screen = Screen::List;
            let key = ("owner".to_string(), "repo".to_string(), 1);
            app.diff_cache.insert(
                key.clone(),
                DiffCacheEntry {
                    files: vec![DiffFile::from_status("stale.rs", "modified")],
                    moved_code: MovedCodeMap::empty(),
                    comments: Arc::new(HashMap::new()),
                    pr_comments: Arc::new(Vec::new()),
                    comments_loaded: true,
                    head_sha: "previous-head".to_string(),
                    pr_node_id: None,
                    ci_annotation_map: HashMap::new(),
                },
            );
            let mut current = prefetched_diff_data("current.rs");
            current.head_sha = "current-head".to_string();
            let mut bg_tasks = BgTasks {
                prefetch: Some((
                    tokio::spawn(async move { Ok((current, MovedCodeMap::empty(), false)) }),
                    key.clone(),
                )),
                ..BgTasks::default()
            };
            tokio::task::yield_now().await;

            app.handle_tick_event(&mut bg_tasks).await;

            let cached = app.diff_cache.peek(&key).unwrap();
            assert_eq!(cached.head_sha, "current-head");
            assert_eq!(cached.files[0].path, "current.rs");
        });
    }

    #[test]
    fn fetched_pr_by_url_preserves_list_search() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();

        runtime.block_on(async {
            let mut app = App::new_test(crate::local::LocalRepo {
                root: std::path::PathBuf::from("/tmp/repo"),
                owner: "owner".to_string(),
                repo: "repo".to_string(),
            });
            textarea_set(&mut app.search.text, "needle");
            let mut bg_tasks = BgTasks {
                fetch_pr_by_url: Some(tokio::spawn(async {
                    Ok(PullRequest::for_test("owner", "repo", 1))
                })),
                ..BgTasks::default()
            };
            tokio::task::yield_now().await;

            app.handle_tick_event(&mut bg_tasks).await;
            app.leave_review_screen();

            assert_eq!(app.search.query(), "needle");
        });
    }

    #[test]
    fn completed_moved_detection_keeps_the_selected_file_list_position() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();

        runtime.block_on(async {
            let mut app = App::new_test(crate::local::LocalRepo {
                root: std::path::PathBuf::from("/tmp/repo"),
                owner: "owner".to_string(),
                repo: "repo".to_string(),
            });
            app.pull_requests = vec![PullRequest::for_test("owner", "repo", 1)];
            app.screen = Screen::Review(0);
            app.file_list_view_mode = FileListViewMode::Flat;
            app.diff_files = vec![
                DiffFile::from_patch(
                    "a.rs",
                    "@@ -1,4 +1,2 @@\n-fn moved() {\n-    first();\n-    second();\n-}\n+let kept = compute_value();\n context\n",
                    "modified",
                ),
                DiffFile::from_patch(
                    "z.rs",
                    "@@ -1,1 +1,4 @@\n context\n+fn moved() {\n+    first();\n+    second();\n+}\n",
                    "modified",
                ),
                DiffFile::from_status("m.rs", "modified"),
            ];
            app.diff_file_index = 2;

            assert_eq!(app.visible_files().as_ref(), &vec![0, 2, 1]);

            let files = app.diff_files.clone();
            let mut bg_tasks = BgTasks {
                moved: Some((
                    tokio::task::spawn_blocking(move || detect_moved_code(&files, 3)),
                    ("owner".to_string(), "repo".to_string(), 1),
                )),
                ..BgTasks::default()
            };
            while bg_tasks
                .moved
                .as_ref()
                .is_some_and(|(handle, _)| !handle.is_finished())
            {
                tokio::task::yield_now().await;
            }

            app.handle_tick_event(&mut bg_tasks).await;

            assert_eq!(app.visible_files().as_ref(), &vec![0, 1, 2]);
            assert_eq!(app.diff_file_index, 1);
        });
    }

    #[test]
    fn comments_from_a_previous_pr_are_discarded() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();

        runtime.block_on(async {
            let mut app = two_pr_app();
            let mut bg_tasks = BgTasks {
                comments: Some((
                    tokio::spawn(async {
                        let mut threads = HashMap::new();
                        threads.insert("src/other.rs".to_string(), Vec::new());
                        Ok(github::client::CommentRefresh {
                            review_threads: Some(threads),
                            pr_comments: Some(Vec::new()),
                            last_review_sha: None,
                        })
                    }),
                    stale_key(),
                )),
                ..BgTasks::default()
            };
            tokio::task::yield_now().await;

            app.handle_tick_event(&mut bg_tasks).await;

            assert!(
                app.diff_comments.is_empty(),
                "comments fetched for PR #1 were applied while reviewing PR #2"
            );
        });
    }

    #[test]
    fn etag_from_a_previous_pr_is_discarded() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();

        runtime.block_on(async {
            let mut app = two_pr_app();
            let mut bg_tasks = BgTasks {
                etag: Some((
                    tokio::spawn(async {
                        github::client::EtagCheckResult::Modified(github::client::EtagUpdate {
                            etag: "etag-of-pr-1".to_string(),
                            pages: Vec::new(),
                        })
                    }),
                    stale_key(),
                )),
                ..BgTasks::default()
            };
            tokio::task::yield_now().await;

            app.handle_tick_event(&mut bg_tasks).await;

            assert_eq!(
                app.comment_etag, None,
                "PR #1's comments etag was adopted while reviewing PR #2"
            );
        });
    }

    #[test]
    fn comments_for_the_open_pr_are_applied() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();

        runtime.block_on(async {
            let mut app = two_pr_app();
            let mut bg_tasks = BgTasks {
                comments: Some((
                    tokio::spawn(async {
                        let mut threads = HashMap::new();
                        threads.insert("src/lib.rs".to_string(), Vec::new());
                        Ok(github::client::CommentRefresh {
                            review_threads: Some(threads),
                            pr_comments: Some(Vec::new()),
                            last_review_sha: None,
                        })
                    }),
                    ("owner".to_string(), "repo".to_string(), 2),
                )),
                ..BgTasks::default()
            };
            tokio::task::yield_now().await;

            app.handle_tick_event(&mut bg_tasks).await;

            assert!(app.diff_comments.contains_key("src/lib.rs"));
        });
    }

    #[test]
    fn refreshed_review_threads_update_the_list_rows_unresolved_count() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();

        runtime.block_on(async {
            let mut app = two_pr_app();
            app.pull_requests[1].unresolved_review_thread_count = 5;
            let version = app.versions.prs();
            let thread = |is_resolved| crate::types::CommentThread {
                node_id: "PRRT_known".into(),
                path: "src/lib.rs".into(),
                line: Some(1),
                original_line: None,
                side: "RIGHT".into(),
                comments: Vec::new(),
                is_resolved,
                is_outdated: !is_resolved,
            };
            let mut bg_tasks = BgTasks {
                comments: Some((
                    tokio::spawn(async move {
                        let mut threads = HashMap::new();
                        threads.insert(
                            "src/lib.rs".to_string(),
                            vec![thread(true), thread(false), thread(true)],
                        );
                        Ok(github::client::CommentRefresh {
                            review_threads: Some(threads),
                            pr_comments: Some(Vec::new()),
                            last_review_sha: None,
                        })
                    }),
                    ("owner".to_string(), "repo".to_string(), 2),
                )),
                ..BgTasks::default()
            };
            tokio::task::yield_now().await;

            app.handle_tick_event(&mut bg_tasks).await;

            let pr = &app.pull_requests[1];
            assert_eq!(pr.unresolved_review_thread_count, 1);
            assert!(pr.unresolved_threads_hydrated);
            assert!(
                app.versions.prs() > version,
                "list row would render the old count"
            );
            assert_eq!(app.pull_requests[0].unresolved_review_thread_count, 0);
        });
    }

    #[test]
    fn threads_without_a_known_resolution_do_not_overwrite_the_unresolved_count() {
        let mut app = two_pr_app();
        app.pull_requests[1].unresolved_review_thread_count = 0;
        app.pull_requests[1].unresolved_threads_hydrated = true;
        let version = app.versions.prs();
        // `fetch_thread_status` failed: no node id matched, every thread
        // defaults to unresolved.
        let unmatched = crate::types::CommentThread {
            node_id: String::new(),
            path: "src/lib.rs".into(),
            line: Some(1),
            original_line: None,
            side: "RIGHT".into(),
            comments: Vec::new(),
            is_resolved: false,
            is_outdated: false,
        };
        let mut threads = HashMap::new();
        threads.insert("src/lib.rs".to_string(), vec![unmatched.clone(), unmatched]);
        app.diff_comments = Arc::new(threads);

        app.sync_unresolved_count_from_review_threads();

        assert_eq!(
            app.pull_requests[1].unresolved_review_thread_count, 0,
            "threads of unknown status were counted as unresolved"
        );
        assert_eq!(app.versions.prs(), version);
    }

    #[test]
    fn commit_diff_from_a_previous_pr_is_discarded() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();

        runtime.block_on(async {
            let mut app = two_pr_app();
            let mut bg_tasks = BgTasks {
                commit_diff: Some((
                    tokio::spawn(async {
                        Ok((
                            vec![DiffFile::from_status("src/from-pr-1.rs", "modified")],
                            MovedCodeMap::empty(),
                        ))
                    }),
                    stale_key(),
                    CommitRange::Single(0),
                )),
                ..BgTasks::default()
            };
            tokio::task::yield_now().await;

            app.handle_tick_event(&mut bg_tasks).await;

            assert!(
                app.commit_diff_files.is_none(),
                "commit diff fetched for PR #1 replaced the diff of PR #2"
            );
        });
    }

    #[test]
    fn raw_diff_from_a_previous_pr_is_discarded() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();

        runtime.block_on(async {
            let mut app = two_pr_app();
            // Only truncated files are back-filled from the raw diff.
            app.diff_files = vec![DiffFile::from_patch_with_expected(
                "shared.rs",
                "@@ -1,1 +1,1 @@\n-from\n+to",
                "modified",
                Some(5),
                None,
            )];
            assert!(app.diff_files[0].truncated);
            let mut bg_tasks = BgTasks {
                raw_diff: Some((
                    tokio::spawn(async {
                        let mut files = HashMap::new();
                        files.insert(
                            "shared.rs".to_string(),
                            DiffFile::from_patch(
                                "shared.rs",
                                "@@ -1,1 +1,1 @@\n-from\n+pr-1",
                                "modified",
                            ),
                        );
                        Ok(files)
                    }),
                    stale_key(),
                )),
                ..BgTasks::default()
            };
            tokio::task::yield_now().await;

            app.handle_tick_event(&mut bg_tasks).await;

            assert!(
                app.diff_files[0].hunks.iter().all(|h| h
                    .lines
                    .iter()
                    .all(|l| !matches!(l, crate::types::DiffLine::Added(s) if s == "pr-1"))),
                "raw diff fetched for PR #1 was merged into the diff of PR #2"
            );
        });
    }

    #[test]
    fn format_merge_failure_message_keeps_auto_merge_unavailable_prefix() {
        let err = anyhow::anyhow!(
            "Auto-merge unavailable (PR unstable). Wait for checks to settle, or merge immediately when ready."
        );
        assert_eq!(
            format_merge_failure_message(&err),
            "Auto-merge unavailable (PR unstable). Wait for checks to settle, or merge immediately when ready."
        );
    }

    #[test]
    fn format_merge_failure_message_keeps_the_workflow_scope_instruction_intact() {
        // The client spells out which scope to grant; a "Merge failed:" prefix
        // would push the actionable half of it off the flash line.
        let err = anyhow::anyhow!(
            "Auto-merge blocked: the gh token lacks the `workflow` scope (gh: Pull request Unable to determine if workflow can be created or updated due to timeout; `workflows` scope may be required.). Run `gh auth refresh -h github.com -s workflow`, then retry."
        );
        assert_eq!(format_merge_failure_message(&err), format!("{err}"));
    }

    #[test]
    fn format_merge_failure_message_keeps_comment_only_failures_intact() {
        // The merge itself landed here; prefixing it with "Merge failed" would lie.
        let err = anyhow::anyhow!("Auto-merge enabled, but the comment failed to post: 422");
        assert_eq!(
            format_merge_failure_message(&err),
            "Auto-merge enabled, but the comment failed to post: 422"
        );
        let err = anyhow::anyhow!("Merged, but the comment failed to post: 422");
        assert_eq!(
            format_merge_failure_message(&err),
            "Merged, but the comment failed to post: 422"
        );
    }

    #[test]
    fn format_merge_failure_message_prefixes_generic_errors() {
        let err = anyhow::anyhow!("boom");
        assert_eq!(format_merge_failure_message(&err), "Merge failed: boom");
    }

    #[test]
    fn format_merge_task_failure_message_names_auto_merge_disable() {
        let err = anyhow::anyhow!("boom");
        assert_eq!(
            format_merge_task_failure_message(Some(ActiveOperation::DisablingAutoMerge), &err),
            "Disable Auto Merge failed: boom"
        );
    }

    #[test]
    fn completed_github_mutation_clears_operation_and_flashes_result() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();

        runtime.block_on(async {
            let mut app = App::new_test(crate::local::LocalRepo {
                root: std::path::PathBuf::from("/tmp/repo"),
                owner: "owner".to_string(),
                repo: "repo".to_string(),
            });
            app.active_operation = Some(ActiveOperation::AddingReaction);
            let mut bg_tasks = BgTasks {
                github_mutation: Some(tokio::spawn(async { Ok("Reaction added".to_string()) })),
                ..BgTasks::default()
            };
            tokio::task::yield_now().await;

            app.handle_tick_event(&mut bg_tasks).await;

            assert_eq!(app.active_operation, None);
            assert_eq!(
                app.flash_message.as_ref().map(|message| message.0.as_str()),
                Some("Reaction added")
            );
        });
    }

    #[test]
    fn closed_section_pr_lookup_removes_emptied_sections() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();

        runtime.block_on(async {
            let mut app = App::new_test(crate::local::LocalRepo {
                root: std::path::PathBuf::from("/tmp/repo"),
                owner: "owner".to_string(),
                repo: "repo".to_string(),
            });
            app.pr_groups.assign(9, Some("Done")).unwrap();
            app.pr_groups.assign(8, Some("Active")).unwrap();
            let mut bg_tasks = BgTasks {
                closed_section_prs: Some(tokio::spawn(async { Ok(vec![9]) })),
                ..BgTasks::default()
            };
            tokio::task::yield_now().await;

            app.handle_tick_event(&mut bg_tasks).await;

            assert!(bg_tasks.closed_section_prs.is_none());
            assert_eq!(app.pr_groups.names(), ["Active"]);
        });
    }

    #[test]
    fn completed_branch_update_queues_a_list_refresh() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();

        runtime.block_on(async {
            let mut app = App::new_test(crate::local::LocalRepo {
                root: std::path::PathBuf::from("/tmp/repo"),
                owner: "owner".to_string(),
                repo: "repo".to_string(),
            });
            app.active_operation = Some(ActiveOperation::UpdatingBranch);
            let mut bg_tasks = BgTasks {
                github_mutation: Some(tokio::spawn(async {
                    Ok("Branch update requested".to_string())
                })),
                ..BgTasks::default()
            };
            tokio::task::yield_now().await;

            app.handle_tick_event(&mut bg_tasks).await;

            assert!(matches!(
                app.pending_action,
                Some(PendingAction::RefreshPrList)
            ));
        });
    }

    #[test]
    fn failed_github_mutation_clears_operation_and_flashes_error() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();

        runtime.block_on(async {
            let mut app = App::new_test(crate::local::LocalRepo {
                root: std::path::PathBuf::from("/tmp/repo"),
                owner: "owner".to_string(),
                repo: "repo".to_string(),
            });
            app.active_operation = Some(ActiveOperation::RerunningCi);
            let mut bg_tasks = BgTasks {
                github_mutation: Some(tokio::spawn(async {
                    Err(anyhow::anyhow!("permission denied"))
                })),
                ..BgTasks::default()
            };
            tokio::task::yield_now().await;

            app.handle_tick_event(&mut bg_tasks).await;

            assert_eq!(app.active_operation, None);
            assert!(
                app.flash_message
                    .as_ref()
                    .is_some_and(|message| message.0.contains("permission denied"))
            );
        });
    }
    use crate::app::run_tasks::BgTasks;
    use crate::types::{ChecksState, PrOwnerFilter, PrOwnerKind, PullRequest, ReviewState};
    fn make_pr(number: u64) -> PullRequest {
        PullRequest {
            owner: "owner".to_string(),
            repo: "repo".to_string(),
            number,
            title: format!("PR {number}"),
            body: String::new(),
            author: "author".to_string(),
            is_author: true,
            is_assignee: false,
            state: crate::types::PrState::Open,
            created_at: "2024-01-01T00:00:00Z".to_string(),
            updated_at: "2024-01-01T00:00:00Z".to_string(),
            closed_at: None,
            checks_state: ChecksState::Unknown,
            status_hydrated: false,
            details_hydrated: false,
            labels: Vec::new(),
            review_state: ReviewState::Mine,
            draft: false,
            reviewers: Vec::new(),
            check_runs: Vec::new(),
            head_ref_name: format!("branch-{number}"),
            head_oid: format!("head-{number}"),
            base_ref_name: "main".to_string(),
            stacked_base_ref_name: String::new(),
            stack_number: None,
            stack_size: None,
            stack_position: None,
            additions: 0,
            deletions: 0,
            changed_files: 0,
            directly_requested: false,
            assignees: Vec::new(),
            conflicting: false,
            review_decision: None,
            merge_state_status: None,
            comment_count: 0,
            commit_count: 0,
            review_thread_count: 0,
            unresolved_review_thread_count: 0,
            unresolved_threads_hydrated: false,
            merge_queue_position: None,
            merge_queue_state: None,
            auto_merge_enabled: false,
            required_approving_review_count: 0,
            requires_code_owner_reviews: false,
            reactions: Default::default(),
        }
    }

    #[test]
    fn zero_unresolved_threads_still_completes_hydration() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();

        runtime.block_on(async {
            let mut app = App::new_test(crate::local::LocalRepo {
                root: std::path::PathBuf::from("/tmp/repo"),
                owner: "owner".to_string(),
                repo: "repo".to_string(),
            });
            let pr = make_pr(1);
            let key = crate::app::run_tasks::UnresolvedHydrationKey {
                owner: pr.owner.clone(),
                repo: pr.repo.clone(),
                number: pr.number,
                head_oid: pr.head_oid.clone(),
                updated_at: pr.updated_at.clone(),
            };
            app.pull_requests = vec![pr];
            let mut bg_tasks = BgTasks {
                unresolved: Some((tokio::spawn(async move { vec![(key, Ok(0))] }), 0)),
                ..BgTasks::default()
            };
            tokio::task::yield_now().await;

            app.handle_tick_event(&mut bg_tasks).await;

            assert!(app.pull_requests[0].unresolved_threads_hydrated);
        });
    }

    #[test]
    fn stale_unresolved_result_does_not_overwrite_mutated_pr() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();

        runtime.block_on(async {
            let mut app = App::new_test(crate::local::LocalRepo {
                root: std::path::PathBuf::from("/tmp/repo"),
                owner: "owner".to_string(),
                repo: "repo".to_string(),
            });
            let pr = make_pr(1);
            let key = crate::app::run_tasks::UnresolvedHydrationKey {
                owner: pr.owner.clone(),
                repo: pr.repo.clone(),
                number: pr.number,
                head_oid: pr.head_oid.clone(),
                updated_at: pr.updated_at.clone(),
            };
            app.pull_requests = vec![pr];
            app.pr_mutation_revision = 1;
            let mut bg_tasks = BgTasks {
                unresolved: Some((tokio::spawn(async move { vec![(key, Ok(9))] }), 0)),
                ..BgTasks::default()
            };
            tokio::task::yield_now().await;

            app.handle_tick_event(&mut bg_tasks).await;

            assert_eq!(app.pull_requests[0].unresolved_review_thread_count, 0);
            assert!(!app.pull_requests[0].unresolved_threads_hydrated);
        });
    }

    #[test]
    fn resolving_thread_updates_list_unresolved_count_immediately() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();

        runtime.block_on(async {
            let mut app = App::new_test(crate::local::LocalRepo {
                root: std::path::PathBuf::from("/tmp/repo"),
                owner: "owner".to_string(),
                repo: "repo".to_string(),
            });
            let mut pr = make_pr(1);
            pr.unresolved_review_thread_count = 1;
            app.pull_requests = vec![pr];
            app.screen = Screen::Review(0);

            let mut bg_tasks = BgTasks::default();
            bg_tasks.toggle_thread.push(tokio::spawn(async {
                (
                    ("owner".to_string(), "repo".to_string(), 1),
                    42,
                    true,
                    Ok(()),
                )
            }));
            tokio::task::yield_now().await;

            app.handle_tick_event(&mut bg_tasks).await;

            assert_eq!(app.pull_requests[0].unresolved_review_thread_count, 0);
        });
    }

    #[test]
    fn handle_tick_event_marks_commit_diff_generated_files_before_filtering() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();

        runtime.block_on(async {
            let mut app = App::new_test(crate::local::LocalRepo {
                root: std::path::PathBuf::from("/tmp/repo"),
                owner: "owner".to_string(),
                repo: "repo".to_string(),
            });
            app.hide_generated = true;
            app.generated_patterns = vec![("gen/**".to_string(), true)];
            app.pull_requests = vec![PullRequest::for_test("owner", "repo", 1)];
            app.screen = Screen::Review(0);
            app.commit_range = CommitRange::Single(0);

            let mut bg_tasks = BgTasks {
                commit_diff: Some((
                    tokio::spawn(async {
                        Ok((
                            vec![DiffFile::from_status("gen/output.rs", "modified")],
                            MovedCodeMap::empty(),
                        ))
                    }),
                    ("owner".to_string(), "repo".to_string(), 1),
                    CommitRange::Single(0),
                )),
                ..BgTasks::default()
            };
            tokio::task::yield_now().await;

            app.handle_tick_event(&mut bg_tasks).await;

            assert!(app.diff_files()[0].generated);
            assert!(app.visible_files().is_empty());
        });
    }

    #[test]
    fn handle_tick_event_clamps_list_selection_after_draft_toggle_changes_visibility() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();

        runtime.block_on(async {
            let mut app = App::new_test(crate::local::LocalRepo {
                root: std::path::PathBuf::from("/tmp/repo"),
                owner: "owner".to_string(),
                repo: "repo".to_string(),
            });
            app.pull_requests = vec![make_pr(1), make_pr(2)];
            app.draft_filter = DraftFilter::Open;
            app.selected_index = 0;

            let mut bg_tasks = BgTasks {
                toggle_draft: Some(tokio::spawn(async {
                    Ok((("owner".to_string(), "repo".to_string(), 1), true))
                })),
                ..Default::default()
            };
            tokio::task::yield_now().await;

            app.handle_tick_event(&mut bg_tasks).await;

            assert!(app.pull_requests[0].draft);
            assert_eq!(app.selected_index, 1);
            assert_eq!(app.visible_prs().as_ref(), &vec![1]);
        });
    }

    #[test]
    fn handle_tick_event_removes_merged_pr_from_list_immediately() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();

        runtime.block_on(async {
            let mut app = App::new_test(crate::local::LocalRepo {
                root: std::path::PathBuf::from("/tmp/repo"),
                owner: "owner".to_string(),
                repo: "repo".to_string(),
            });
            app.pull_requests = vec![make_pr(1), make_pr(2)];
            app.selected_index = 0;
            app.active_operation = Some(ActiveOperation::MergingPullRequest);

            let mut bg_tasks = BgTasks {
                merge: Some(tokio::spawn(async {
                    Ok(crate::app::run_tasks::MergeTaskResult {
                        key: ("owner".to_string(), "repo".to_string(), 1),
                        outcome: crate::app::run_tasks::MergeTaskOutcome::Merged,
                        stack_sync: super::run_tasks::StackSyncOutcome::NotNeeded,
                        post_merge_warning: None,
                    })
                })),
                ..Default::default()
            };
            tokio::task::yield_now().await;

            app.handle_tick_event(&mut bg_tasks).await;

            assert_eq!(app.pull_requests.len(), 1);
            assert_eq!(app.pull_requests[0].number, 2);
            assert_eq!(app.selected_index, 0);
            assert!(matches!(
                app.pending_action,
                Some(PendingAction::RefreshPrList)
            ));
            assert_eq!(app.active_operation, None);
        });
    }

    #[test]
    fn late_pr_list_result_does_not_restore_a_merged_pr() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();

        runtime.block_on(async {
            let mut app = App::new_test(crate::local::LocalRepo {
                root: std::path::PathBuf::from("/tmp/repo"),
                owner: "owner".to_string(),
                repo: "repo".to_string(),
            });
            app.pull_requests = vec![make_pr(1), make_pr(2)];

            let (send_list, receive_list) = tokio::sync::oneshot::channel();
            let mut bg_tasks = BgTasks {
                pr_list: Some((
                    tokio::spawn(async move { Ok(receive_list.await.unwrap()) }),
                    app.pr_mutation_revision,
                )),
                merge: Some(tokio::spawn(async {
                    Ok(crate::app::run_tasks::MergeTaskResult {
                        key: ("owner".to_string(), "repo".to_string(), 1),
                        outcome: crate::app::run_tasks::MergeTaskOutcome::Merged,
                        stack_sync: super::run_tasks::StackSyncOutcome::NotNeeded,
                        post_merge_warning: None,
                    })
                })),
                ..Default::default()
            };
            tokio::task::yield_now().await;

            app.handle_tick_event(&mut bg_tasks).await;
            send_list
                .send(crate::github::client::PrListFetch {
                    prs: vec![make_pr(1), make_pr(2)],
                    rate_limit: None,
                    fetched_at: 1,
                    scope: crate::types::PrListScope::Involved,
                })
                .unwrap();
            tokio::task::yield_now().await;
            app.handle_tick_event(&mut bg_tasks).await;

            assert_eq!(
                app.pull_requests
                    .iter()
                    .map(|pr| pr.number)
                    .collect::<Vec<_>>(),
                vec![2]
            );
            assert!(matches!(
                app.pending_action,
                Some(PendingAction::RefreshPrList)
            ));
        });
    }

    #[test]
    fn stale_pr_list_result_still_applies_rate_limit_cooldown() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();

        runtime.block_on(async {
            let mut app = App::new_test(crate::local::LocalRepo {
                root: std::path::PathBuf::from("/tmp/repo"),
                owner: "owner".to_string(),
                repo: "repo".to_string(),
            });
            app.pull_requests = vec![make_pr(1)];
            app.pr_mutation_revision = 1;
            app.tick_count = 100;
            let mut bg_tasks = BgTasks {
                pr_list: Some((
                    tokio::spawn(async {
                        Ok(crate::github::client::PrListFetch {
                            prs: Vec::new(),
                            rate_limit: Some(crate::github::client::RateLimit {
                                cost: 10,
                                remaining: 0,
                                reset_at: String::new(),
                            }),
                            fetched_at: 1,
                            scope: crate::types::PrListScope::Involved,
                        })
                    }),
                    0,
                )),
                ..BgTasks::default()
            };
            tokio::task::yield_now().await;

            app.handle_tick_event(&mut bg_tasks).await;

            assert_eq!(app.pull_requests.len(), 1);
            assert_eq!(app.pr_list_refresh_after, 4_601);
            assert_eq!(bg_tasks.checks_refresh_blocked_until, 4_601);
            assert!(app.pending_action.is_none());
        });
    }

    #[test]
    fn checks_update_does_not_change_pr_after_merge_shifts_indices() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();

        runtime.block_on(async {
            let mut app = App::new_test(crate::local::LocalRepo {
                root: std::path::PathBuf::from("/tmp/repo"),
                owner: "owner".to_string(),
                repo: "repo".to_string(),
            });
            let mut other_pr = make_pr(2);
            other_pr.review_state = ReviewState::Other;
            app.pull_requests = vec![make_pr(1), other_pr];
            app.pr_owner_filter = PrOwnerFilter::single(PrOwnerKind::Requested);

            let mut bg_tasks = BgTasks {
                merge: Some(tokio::spawn(async {
                    Ok(crate::app::run_tasks::MergeTaskResult {
                        key: ("owner".to_string(), "repo".to_string(), 1),
                        outcome: crate::app::run_tasks::MergeTaskOutcome::Merged,
                        stack_sync: super::run_tasks::StackSyncOutcome::NotNeeded,
                        post_merge_warning: None,
                    })
                })),
                checks: Some((
                    tokio::spawn(async {
                        crate::github::client::ChecksRefresh {
                            updates: vec![Some(crate::github::client::ChecksUpdate {
                                checks_state: ChecksState::Success,
                                check_runs: Vec::new(),
                                draft: false,
                                conflicting: false,
                                mergeable_state: Some("MERGEABLE".to_string()),
                                review_decision: None,
                                merge_state_status: None,
                                reviewers: Vec::new(),
                                review_state: ReviewState::Requested,
                                directly_requested: true,
                                head_ref_name: String::new(),
                                head_oid: "head-1".to_string(),
                                required_approving_review_count: 0,
                                requires_code_owner_reviews: false,
                            })],
                            rate_limit: None,
                        }
                    }),
                    vec![("owner".to_string(), "repo".to_string(), 1)],
                )),
                ..Default::default()
            };
            tokio::task::yield_now().await;

            app.handle_tick_event(&mut bg_tasks).await;

            assert_eq!(app.pull_requests[0].number, 2);
            assert_eq!(app.pull_requests[0].review_state, ReviewState::Other);
            assert!(app.visible_prs().is_empty());
        });
    }

    #[test]
    fn stale_checks_result_does_not_overwrite_status_from_a_newer_list_refresh() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();

        runtime.block_on(async {
            let mut app = App::new_test(crate::local::LocalRepo {
                root: std::path::PathBuf::from("/tmp/repo"),
                owner: "owner".to_string(),
                repo: "repo".to_string(),
            });
            let mut pr = make_pr(1);
            pr.conflicting = true;
            pr.review_decision = Some("CHANGES_REQUESTED".to_string());
            pr.merge_state_status = Some("DIRTY".to_string());
            app.pull_requests = vec![pr];
            app.pr_status_generation = 1;
            app.loading = true;

            let mut bg_tasks = BgTasks {
                checks_status_generation: 0,
                checks: Some((
                    tokio::spawn(async {
                        crate::github::client::ChecksRefresh {
                            updates: vec![Some(crate::github::client::ChecksUpdate {
                                checks_state: ChecksState::Success,
                                check_runs: Vec::new(),
                                draft: false,
                                conflicting: false,
                                mergeable_state: Some("MERGEABLE".to_string()),
                                review_decision: Some("APPROVED".to_string()),
                                merge_state_status: Some("CLEAN".to_string()),
                                reviewers: Vec::new(),
                                review_state: ReviewState::Mine,
                                directly_requested: false,
                                head_ref_name: "branch-1".to_string(),
                                head_oid: "head-1".to_string(),
                                required_approving_review_count: 0,
                                requires_code_owner_reviews: false,
                            })],
                            rate_limit: None,
                        }
                    }),
                    vec![("owner".to_string(), "repo".to_string(), 1)],
                )),
                ..BgTasks::default()
            };
            tokio::task::yield_now().await;

            app.handle_tick_event(&mut bg_tasks).await;

            let pr = &app.pull_requests[0];
            assert!(pr.conflicting);
            assert_eq!(pr.review_decision.as_deref(), Some("CHANGES_REQUESTED"));
            assert_eq!(pr.merge_state_status.as_deref(), Some("DIRTY"));
        });
    }

    #[test]
    fn handle_tick_event_marks_auto_merge_enabled_immediately() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();

        runtime.block_on(async {
            let mut app = App::new_test(crate::local::LocalRepo {
                root: std::path::PathBuf::from("/tmp/repo"),
                owner: "owner".to_string(),
                repo: "repo".to_string(),
            });
            app.pull_requests = vec![make_pr(1)];
            app.active_operation = Some(ActiveOperation::EnablingAutoMerge);

            let mut bg_tasks = BgTasks {
                merge: Some(tokio::spawn(async {
                    Ok(crate::app::run_tasks::MergeTaskResult {
                        key: ("owner".to_string(), "repo".to_string(), 1),
                        outcome: crate::app::run_tasks::MergeTaskOutcome::AutoMergeEnabled,
                        stack_sync: super::run_tasks::StackSyncOutcome::NotNeeded,
                        post_merge_warning: None,
                    })
                })),
                ..Default::default()
            };
            tokio::task::yield_now().await;

            app.handle_tick_event(&mut bg_tasks).await;

            assert!(app.pull_requests[0].auto_merge_enabled);
            assert!(matches!(
                app.pending_action,
                Some(PendingAction::RefreshPrList)
            ));
            assert_eq!(app.active_operation, None);
        });
    }

    #[test]
    fn handle_tick_event_removes_closed_pr_from_list_immediately() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();

        runtime.block_on(async {
            let mut app = App::new_test(crate::local::LocalRepo {
                root: std::path::PathBuf::from("/tmp/repo"),
                owner: "owner".to_string(),
                repo: "repo".to_string(),
            });
            app.pull_requests = vec![make_pr(1), make_pr(2)];
            app.selected_index = 0;
            app.active_operation = Some(ActiveOperation::ClosingPullRequest);

            let mut bg_tasks = BgTasks {
                close_pr: Some(tokio::spawn(async {
                    Ok((
                        ("owner".to_string(), "repo".to_string(), 1),
                        github::client::ClosePrOutcome::BranchDeleted,
                    ))
                })),
                ..Default::default()
            };
            tokio::task::yield_now().await;

            app.handle_tick_event(&mut bg_tasks).await;

            assert_eq!(app.pull_requests.len(), 1);
            assert_eq!(app.pull_requests[0].number, 2);
            assert_eq!(app.selected_index, 0);
            assert_eq!(
                app.flash_message.as_ref().map(|(m, _)| m.as_str()),
                Some("PR closed, branch deleted")
            );
            assert!(matches!(
                app.pending_action,
                Some(PendingAction::RefreshPrList)
            ));
            assert_eq!(app.active_operation, None);
        });
    }

    #[test]
    fn a_branch_that_survived_still_counts_as_a_closed_pr() {
        // The close already landed by the time the deletion is attempted, so a
        // kept branch is a note on a success — not an error flash, and not a
        // reason to leave the PR in the list.
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();

        runtime.block_on(async {
            let mut app = App::new_test(crate::local::LocalRepo {
                root: std::path::PathBuf::from("/tmp/repo"),
                owner: "owner".to_string(),
                repo: "repo".to_string(),
            });
            app.pull_requests = vec![make_pr(1), make_pr(2)];
            app.selected_index = 0;
            app.active_operation = Some(ActiveOperation::ClosingPullRequest);

            let mut bg_tasks = BgTasks {
                close_pr: Some(tokio::spawn(async {
                    Ok((
                        ("owner".to_string(), "repo".to_string(), 1),
                        github::client::ClosePrOutcome::BranchKept("protected branch".to_string()),
                    ))
                })),
                ..Default::default()
            };
            tokio::task::yield_now().await;

            app.handle_tick_event(&mut bg_tasks).await;

            assert_eq!(app.pull_requests.len(), 1);
            assert_eq!(app.pull_requests[0].number, 2);
            assert_eq!(
                app.flash_message.as_ref().map(|(m, _)| m.as_str()),
                Some("PR closed (branch kept: protected branch)")
            );
            assert!(app.error_message.is_none());
            assert!(matches!(
                app.pending_action,
                Some(PendingAction::RefreshPrList)
            ));
            assert_eq!(app.active_operation, None);
        });
    }

    fn close_pr_test_app(numbers: &[u64]) -> App {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        app.pull_requests = numbers.iter().copied().map(make_pr).collect();
        app.screen = Screen::List;
        app.active_operation = Some(ActiveOperation::ClosingPullRequest);
        app
    }

    async fn collect_close_pr(
        app: &mut App,
        index: usize,
        outcome: github::client::ClosePrOutcome,
    ) {
        let pr = &app.pull_requests[index];
        let key = (pr.owner.clone(), pr.repo.clone(), pr.number);
        let mut bg_tasks = BgTasks {
            close_pr: Some(tokio::spawn(async move { Ok((key, outcome)) })),
            ..BgTasks::default()
        };
        tokio::task::yield_now().await;
        app.handle_tick_event(&mut bg_tasks).await;
    }

    #[test]
    fn a_branch_kept_without_a_reason_still_reads_as_a_closed_pr() {
        // Nothing in the client is supposed to hand back an empty reason, but
        // the flash is assembled by interpolation: an empty one must not turn
        // a success into a dangling fragment or an error.
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();

        runtime.block_on(async {
            let mut app = close_pr_test_app(&[1, 2]);

            collect_close_pr(
                &mut app,
                0,
                github::client::ClosePrOutcome::BranchKept(String::new()),
            )
            .await;

            let message = app
                .flash_message
                .as_ref()
                .map(|(m, _)| m.clone())
                .expect("a closed PR always flashes");
            assert!(message.starts_with("PR closed"), "message was {message:?}");
            assert!(!message.to_lowercase().contains("failed"));
            assert!(app.error_message.is_none());
            assert_eq!(app.pull_requests.len(), 1);
            assert_eq!(app.active_operation, None);
        });
    }

    #[test]
    fn a_long_branch_delete_failure_still_leads_with_the_close_that_succeeded() {
        // `gh` can answer with a single very long line. The flash renderer
        // clips at the right edge, so what survives is the head of the string:
        // the words that say the close landed have to come first.
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();

        runtime.block_on(async {
            let mut app = close_pr_test_app(&[1, 2]);

            collect_close_pr(
                &mut app,
                0,
                github::client::ClosePrOutcome::BranchKept("x".repeat(4000)),
            )
            .await;

            let message = app
                .flash_message
                .as_ref()
                .map(|(m, _)| m.clone())
                .expect("a closed PR always flashes");
            assert!(message.starts_with("PR closed (branch kept: "));
            assert!(app.error_message.is_none());
            assert_eq!(app.pull_requests.len(), 1);
        });
    }

    #[test]
    fn closing_the_only_pr_from_the_list_screen_leaves_the_cursor_in_range() {
        // Closing from the List screen is the new entry point, and it is the
        // one that can empty the list outright.
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();

        runtime.block_on(async {
            let mut app = close_pr_test_app(&[1]);
            app.selected_index = 0;

            collect_close_pr(&mut app, 0, github::client::ClosePrOutcome::BranchDeleted).await;

            assert!(app.pull_requests.is_empty());
            assert!(matches!(app.screen, Screen::List));
            assert!(app.pull_requests.get(app.selected_index).is_none());
            assert_eq!(
                app.flash_message.as_ref().map(|(m, _)| m.as_str()),
                Some("PR closed, branch deleted")
            );
            assert!(app.error_message.is_none());
        });
    }

    #[test]
    fn closing_a_middle_pr_from_the_list_screen_keeps_the_cursor_on_a_real_pr() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();

        runtime.block_on(async {
            for cursor in [0usize, 1, 2] {
                let mut app = close_pr_test_app(&[1, 2, 3]);
                app.selected_index = cursor;

                collect_close_pr(
                    &mut app,
                    cursor,
                    github::client::ClosePrOutcome::BranchDeleted,
                )
                .await;

                assert_eq!(app.pull_requests.len(), 2, "cursor {cursor}");
                assert!(
                    !app.pull_requests
                        .iter()
                        .any(|pr| pr.number == (cursor as u64) + 1),
                    "cursor {cursor}: the closed PR is still listed"
                );
                assert!(
                    app.pull_requests.get(app.selected_index).is_some(),
                    "cursor {cursor}: selection {} points past the list",
                    app.selected_index
                );
                assert!(matches!(app.screen, Screen::List));
            }
        });
    }

    #[test]
    fn handle_tick_event_keeps_existing_prs_when_pr_list_refresh_fails() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();

        runtime.block_on(async {
            let mut app = App::new_test(crate::local::LocalRepo {
                root: std::path::PathBuf::from("/tmp/repo"),
                owner: "owner".to_string(),
                repo: "repo".to_string(),
            });
            app.pull_requests = vec![make_pr(1), make_pr(2)];
            app.loading = true;
            app.bg_refreshing = true;

            let mut bg_tasks = BgTasks {
                pr_list: Some((
                    tokio::spawn(async {
                        Err::<crate::github::client::PrListFetch, anyhow::Error>(anyhow::anyhow!(
                            "gh: HTTP 502"
                        ))
                    }),
                    app.pr_mutation_revision,
                )),
                ..Default::default()
            };
            tokio::task::yield_now().await;

            app.handle_tick_event(&mut bg_tasks).await;

            assert_eq!(app.pull_requests.len(), 2);
            assert_eq!(app.pull_requests[0].number, 1);
            assert_eq!(app.pull_requests[1].number, 2);
            assert_eq!(app.error_message(), Some("gh: HTTP 502"));
            assert!(!app.loading);
            assert!(!app.bg_refreshing);
        });
    }

    #[test]
    fn handle_tick_event_clears_refreshing_after_list_checks_refresh() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();

        runtime.block_on(async {
            let mut app = App::new_test(crate::local::LocalRepo {
                root: std::path::PathBuf::from("/tmp/repo"),
                owner: "owner".to_string(),
                repo: "repo".to_string(),
            });
            app.bg_refreshing = true;

            let mut bg_tasks = BgTasks {
                checks: Some((
                    tokio::spawn(async {
                        crate::github::client::ChecksRefresh {
                            updates: Vec::new(),
                            rate_limit: None,
                        }
                    }),
                    Vec::new(),
                )),
                ..Default::default()
            };
            tokio::task::yield_now().await;

            app.handle_tick_event(&mut bg_tasks).await;

            assert!(!app.bg_refreshing);
            assert_eq!(bg_tasks.checks_refresh_blocked_until, app.tick_count + 750);
        });
    }

    #[test]
    fn deferred_list_refresh_waits_for_the_pending_action_slot() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        app.pr_list_refresh_pending = true;
        app.pending_action = Some(PendingAction::FetchDiff(0));

        app.release_deferred_pr_list_refresh();
        assert!(matches!(
            app.pending_action,
            Some(PendingAction::FetchDiff(0))
        ));
        assert!(app.pr_list_refresh_pending);

        app.pending_action = None;
        app.release_deferred_pr_list_refresh();
        assert!(matches!(
            app.pending_action,
            Some(PendingAction::RefreshPrList)
        ));
        assert!(!app.pr_list_refresh_pending);
    }

    #[test]
    fn deferred_list_refresh_waits_for_checks_rate_budget() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();

        runtime.block_on(async {
            let mut app = App::new_test(crate::local::LocalRepo {
                root: std::path::PathBuf::from("/tmp/repo"),
                owner: "owner".to_string(),
                repo: "repo".to_string(),
            });
            app.pr_list_refresh_pending = true;
            let mut bg_tasks = BgTasks {
                checks: Some((
                    tokio::spawn(async {
                        crate::github::client::ChecksRefresh {
                            updates: Vec::new(),
                            rate_limit: Some(crate::github::client::RateLimit {
                                cost: 10,
                                remaining: 500,
                                reset_at: String::new(),
                            }),
                        }
                    }),
                    Vec::new(),
                )),
                ..BgTasks::default()
            };
            tokio::task::yield_now().await;

            app.handle_tick_event(&mut bg_tasks).await;

            assert!(app.pending_action.is_none());
            // Keep deferred flag so the refresh retries after the cooldown.
            assert!(app.pr_list_refresh_pending);
            assert_eq!(app.pr_list_refresh_after, app.tick_count + 4_500);
        });
    }

    #[test]
    fn graphql_rate_limit_errors_start_a_cooldown() {
        assert!(is_graphql_rate_limited(
            "gh: API rate limit already exceeded"
        ));
        assert!(is_graphql_rate_limited("code: graphql_rate_limit"));
        assert!(!is_graphql_rate_limited("gh: HTTP 502"));
    }

    #[test]
    fn pr_list_refresh_delay_adapts_to_the_reported_graphql_budget() {
        let healthy = github::client::RateLimit {
            cost: 10,
            remaining: 4_000,
            reset_at: String::new(),
        };
        let low = github::client::RateLimit {
            cost: 20,
            remaining: 80,
            reset_at: String::new(),
        };
        let exhausted = github::client::RateLimit {
            cost: 20,
            remaining: 0,
            reset_at: String::new(),
        };

        assert_eq!(pr_list_refresh_delay_ticks(Some(&healthy)), 375);
        assert_eq!(pr_list_refresh_delay_ticks(Some(&low)), 1_500);
        assert_eq!(pr_list_refresh_delay_ticks(Some(&exhausted)), 4_500);

        let exhausted_until_ten_minutes = github::client::RateLimit {
            cost: 20,
            remaining: 0,
            reset_at: "1970-01-01T00:10:00Z".to_string(),
        };
        assert_eq!(
            pr_list_refresh_delay_ticks_at(Some(&exhausted_until_ten_minutes), 0),
            7_688
        );
    }

    #[test]
    fn graphql_budget_keeps_a_reserve_and_paces_queries_until_reset() {
        let reserve_only = github::client::RateLimit {
            cost: 10,
            remaining: 500,
            reset_at: "1970-01-01T00:10:00Z".to_string(),
        };
        let healthy = github::client::RateLimit {
            cost: 10,
            remaining: 4_000,
            reset_at: "1970-01-01T01:00:00Z".to_string(),
        };

        assert_eq!(graphql_budget_delay_ticks_at(&reserve_only, 0), 7_688);
        assert_eq!(graphql_budget_delay_ticks_at(&healthy, 0), 138);
    }

    #[test]
    fn due_pr_list_refresh_runs_before_detail_hydration() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();

        runtime.block_on(async {
            let mut app = App::new_test(crate::local::LocalRepo {
                root: std::path::PathBuf::from("/tmp/repo"),
                owner: "owner".to_string(),
                repo: "repo".to_string(),
            });
            app.pull_requests = vec![make_pr(1)];
            app.loading = false;
            app.tick_count = 374;
            app.last_pr_list_refresh = 0;
            let mut bg_tasks = BgTasks::default();

            app.handle_tick_event(&mut bg_tasks).await;

            assert!(matches!(
                app.pending_action,
                Some(PendingAction::RefreshPrList)
            ));
            assert!(bg_tasks.checks.is_none());
        });
    }

    #[tokio::test]
    async fn handle_tick_event_does_not_redraw_for_static_flash_message_until_expiry() {
        let mut app = two_pr_app();
        app.loading = false;
        app.tick_count = 100;
        app.flash_message = Some(("Copied".to_string(), 103));
        let mut bg_tasks = BgTasks::default();

        assert!(
            !app.handle_tick_event(&mut bg_tasks).await,
            "flash message should not trigger redraws before expiry"
        );
        assert!(
            !app.handle_tick_event(&mut bg_tasks).await,
            "flash message should still not trigger redraws before expiry"
        );
        assert!(
            app.handle_tick_event(&mut bg_tasks).await,
            "flash message expiry must trigger a redraw"
        );
        assert!(app.flash_message.is_none());
    }

    #[tokio::test]
    async fn handle_tick_event_skips_redundant_redraws_between_spinner_frames() {
        let mut app = two_pr_app();
        app.loading = false;
        app.bg_refreshing = true;
        app.tick_count = 12; // 12/3 == 4, 12/4 == 3
        let mut bg_tasks = BgTasks::default();

        // 12 -> 13: 13/3 == 4, 13/4 == 3 (no visual spinner or dots change)
        assert!(!app.handle_tick_event(&mut bg_tasks).await);
        // 13 -> 14: 14/3 == 4, 14/4 == 3 (still no visual change)
        assert!(!app.handle_tick_event(&mut bg_tasks).await);
        // 14 -> 15: 15/3 == 5 (spinner frame changes!)
        assert!(app.handle_tick_event(&mut bg_tasks).await);
    }

    #[tokio::test]
    async fn empty_agent_list_redraws_only_when_mascot_pose_changes() {
        let mut app = two_pr_app();
        app.loading = false;
        app.agent_list.open = true;
        app.tick_count = 0; // (0/3)%12 == 0 -> idle
        let mut bg_tasks = BgTasks::default();

        // 0 -> 3: (3/3)%12 == 1 -> still idle, no redraw needed
        assert!(!app.handle_tick_event_elapsed(&mut bg_tasks, 3).await);
        // 3 -> 17: (17/3)%12 == 5 -> still idle, no redraw needed
        assert!(!app.handle_tick_event_elapsed(&mut bg_tasks, 14).await);
        // 17 -> 18: (18/3)%12 == 6 -> blink pose starts, redraw needed!
        assert!(app.handle_tick_event_elapsed(&mut bg_tasks, 1).await);
        // 18 -> 20: (20/3)%12 == 6 -> still blinking, no redraw needed
        assert!(!app.handle_tick_event_elapsed(&mut bg_tasks, 2).await);
        // 20 -> 21: (21/3)%12 == 7 -> back to idle, redraw needed!
        assert!(app.handle_tick_event_elapsed(&mut bg_tasks, 1).await);
    }

    #[tokio::test]
    async fn completed_prefetch_does_not_overwrite_in_flight_diff_task() {
        let mut app = two_pr_app();
        app.loading = false;
        app.screen = Screen::Review(0);
        app.diff_loading = true;
        app.active_operation = Some(ActiveOperation::PostingComment);
        let key = ("owner".to_string(), "repo".to_string(), 1u64);

        let mut bg_tasks = BgTasks::default();
        let in_flight = tokio::spawn(async {
            tokio::time::sleep(std::time::Duration::from_secs(60)).await;
            Err(anyhow::anyhow!("never"))
        });
        let original_id = in_flight.id();
        bg_tasks.diff = Some((in_flight, key.clone()));

        let prefetch = tokio::spawn(async { Err(anyhow::anyhow!("prefetch failed")) });
        while !prefetch.is_finished() {
            tokio::task::yield_now().await;
        }
        bg_tasks.prefetch = Some((prefetch, key));

        app.handle_tick_event(&mut bg_tasks).await;

        let current_id = bg_tasks
            .diff
            .as_ref()
            .expect("in-flight diff task must remain")
            .0
            .id();
        assert_eq!(
            current_id, original_id,
            "prefetch completion must not overwrite an active bg_tasks.diff handle"
        );
        if let Some((handle, _)) = bg_tasks.diff.take() {
            handle.abort();
        }
    }

    #[tokio::test]
    async fn same_tick_merge_completion_does_not_clobber_fetch_pr_by_url_pending_action() {
        let mut app = two_pr_app();
        app.loading = false;
        app.screen = Screen::List;
        app.diff_loading = true;
        app.active_operation = Some(ActiveOperation::MergingPullRequest);

        let mut bg_tasks = BgTasks::default();
        let fetched_pr = make_pr(99);
        let fetch_handle = tokio::spawn(async move { Ok(fetched_pr) });
        let merge_handle = tokio::spawn(async move {
            Ok(super::super::run_tasks::MergeTaskResult {
                key: ("owner".to_string(), "repo".to_string(), 1),
                outcome: super::super::run_tasks::MergeTaskOutcome::Merged,
                stack_sync: super::super::run_tasks::StackSyncOutcome::NotNeeded,
                post_merge_warning: None,
            })
        });
        while !fetch_handle.is_finished() || !merge_handle.is_finished() {
            tokio::task::yield_now().await;
        }
        bg_tasks.fetch_pr_by_url = Some(fetch_handle);
        bg_tasks.merge = Some(merge_handle);

        app.handle_tick_event(&mut bg_tasks).await;

        assert!(
            matches!(app.pending_action, Some(PendingAction::FetchDiff(_))),
            "expected FetchDiff to survive same-tick merge completion, got {:?}",
            app.pending_action
                .as_ref()
                .map(PendingAction::telemetry_name)
        );
        assert!(
            app.pr_list_refresh_pending,
            "displaced RefreshPrList must be deferred instead of lost"
        );
    }

    #[tokio::test]
    async fn local_checkout_error_clears_diff_loading_when_no_other_diff_fetch_is_active() {
        let mut app = two_pr_app();
        app.loading = false;
        app.screen = Screen::Review(0);
        app.diff_loading = true;
        app.local_checkout_operation = Some(ActiveOperation::PreparingWorktree);
        app.local_checkout_pr = Some(("owner".to_string(), "repo".to_string(), 1));

        let mut bg_tasks = BgTasks::default();
        let checkout = tokio::spawn(async { Err(anyhow::anyhow!("checkout failed")) });
        while !checkout.is_finished() {
            tokio::task::yield_now().await;
        }
        bg_tasks.local_checkout = Some(checkout);

        app.handle_tick_event(&mut bg_tasks).await;

        assert!(
            !app.diff_loading,
            "diff_loading must not stay stuck true after local_checkout fails"
        );
    }

    #[tokio::test]
    async fn fetch_pr_by_url_completion_preserves_pending_background_agent_launch() {
        let mut app = two_pr_app();
        app.loading = false;
        app.screen = Screen::List;
        let target = super::super::run_agent::AgentTarget {
            key: ("owner".to_string(), "repo".to_string(), 1),
            branch: "feature-1".to_string(),
            initial_prompt: Some("fix ci".to_string()),
            fetch_remote: None,
        };
        app.pending_action = Some(PendingAction::LaunchBackgroundAgent(target.clone()));

        let mut bg_tasks = BgTasks::default();
        let fetched_pr = make_pr(99);
        let fetch_handle = tokio::spawn(async move { Ok(fetched_pr) });
        while !fetch_handle.is_finished() {
            tokio::task::yield_now().await;
        }
        bg_tasks.fetch_pr_by_url = Some(fetch_handle);

        app.handle_tick_event(&mut bg_tasks).await;

        assert!(
            matches!(app.pending_action, Some(PendingAction::FetchDiff(_))),
            "expected FetchDiff to still be scheduled"
        );
        assert_eq!(
            bg_tasks.queued_background_agents.front(),
            Some(&target),
            "pending LaunchBackgroundAgent must be queued instead of dropped"
        );
    }

    #[test]
    fn handle_fetch_diff_action_ignores_out_of_bounds_index() {
        let mut app = two_pr_app();
        app.diff_loading = true;
        let mut bg_tasks = BgTasks::default();

        app.handle_fetch_diff_action(99, &mut bg_tasks, false);

        assert!(!app.diff_loading);
        assert!(bg_tasks.diff.is_none());
    }

    #[tokio::test]
    async fn stale_commit_diff_is_discarded_after_returning_to_all_commits() {
        let mut app = two_pr_app();
        app.commit_range = CommitRange::All;
        let mut bg_tasks = BgTasks {
            commit_diff: Some((
                tokio::spawn(async {
                    Ok((
                        vec![DiffFile::from_status("src/stale-commit.rs", "modified")],
                        MovedCodeMap::empty(),
                    ))
                }),
                ("owner".to_string(), "repo".to_string(), 2),
                CommitRange::Single(0),
            )),
            ..BgTasks::default()
        };
        tokio::task::yield_now().await;

        app.handle_tick_event(&mut bg_tasks).await;

        assert!(app.commit_diff_files.is_none());
    }

    #[tokio::test]
    async fn stale_line_commit_is_discarded_after_leaving_review_screen() {
        let mut app = two_pr_app();
        app.screen = Screen::List;
        app.line_commit_loading = true;
        let mut bg_tasks = BgTasks {
            line_commit: Some((
                tokio::spawn(async {
                    Some(PrCommit {
                        sha: "abc1234".to_string(),
                        short_sha: "abc1234".to_string(),
                        message_headline: "Old commit".to_string(),
                        author: "octocat".to_string(),
                        committed_at: "2026-01-01".to_string(),
                    })
                }),
                Some(("owner".to_string(), "repo".to_string(), 2)),
                app.versions.files(),
            )),
            ..BgTasks::default()
        };
        tokio::task::yield_now().await;

        app.handle_tick_event(&mut bg_tasks).await;

        assert!(!app.line_commit_loading);
        assert!(!app.line_commit_popup_open);
    }

    #[test]
    fn close_confirm_closes_when_target_pr_disappears_on_refresh() {
        let mut app = two_pr_app();
        app.screen = Screen::List;
        app.selected_index = 0;
        app.pull_requests[0].is_author = true;
        app.pull_requests[1].is_author = true;
        app.open_close_confirm_for_current_pr();
        assert!(app.close_confirm);
        assert_eq!(
            app.close_confirm_target,
            Some(("owner".to_string(), "repo".to_string(), 1))
        );

        let remaining = vec![app.pull_requests[1].clone()];
        app.apply_pr_list_refresh_result(remaining, true);

        assert!(
            !app.close_confirm,
            "close confirm must dismiss instead of targeting another PR"
        );
        assert!(app.close_confirm_target.is_none());
    }
}
