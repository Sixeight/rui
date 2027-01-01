use super::run_support::should_defer_pr_moved_detection;
use super::run_tasks::{BgTasks, ChecksHydrationKey, PullRequestKey, UnresolvedHydrationKey};
use super::*;

const CHECKS_REFRESH_BATCH_SIZE: usize = 10;
const LIST_PREFETCH_DWELL: std::time::Duration = std::time::Duration::from_millis(240);
#[cfg(test)]
const CHECKS_REFRESH_HYDRATED_RESERVE: usize = 2;
const CHECKS_PRIORITY_SIZE: usize = CHECKS_REFRESH_BATCH_SIZE - 2;
const PENDING_CHECKS_TTL_TICKS: usize = 63;
const ACTIVE_CHECKS_TTL_TICKS: usize = 375;
#[cfg(test)]
const SUCCESS_CHECKS_TTL_TICKS: usize = 1_500;
const UNRESOLVED_REFRESH_BATCH_SIZE: usize = 3;
const UNRESOLVED_PRIORITY_SIZE: usize = UNRESOLVED_REFRESH_BATCH_SIZE - 1;
#[cfg(test)]
const UNRESOLVED_TTL_TICKS: usize = 3_750;

fn unresolved_key(pr: &PullRequest) -> UnresolvedHydrationKey {
    UnresolvedHydrationKey {
        owner: pr.owner.clone(),
        repo: pr.repo.clone(),
        number: pr.number,
        head_oid: pr.head_oid.clone(),
        updated_at: pr.updated_at.clone(),
    }
}

fn unresolved_refresh_batch_at(
    prs: &[PullRequest],
    refreshed_at: &HashMap<UnresolvedHydrationKey, usize>,
    priority_indices: &[usize],
    background_cursor: usize,
    now: usize,
    ttl_ticks: usize,
) -> (Vec<UnresolvedHydrationKey>, usize) {
    let is_due = |pr: &PullRequest| {
        pr.state == crate::types::PrState::Open
            && pr.is_author
            && refreshed_at
                .get(&unresolved_key(pr))
                .is_none_or(|last| now.wrapping_sub(*last) >= ttl_ticks)
    };
    let mut selected_indices = HashSet::new();
    let mut selected = Vec::new();
    for &index in priority_indices {
        let Some(pr) = prs.get(index) else { continue };
        if is_due(pr) && selected_indices.insert(index) {
            selected.push(unresolved_key(pr));
            if selected.len() == UNRESOLVED_PRIORITY_SIZE {
                break;
            }
        }
    }

    let background_indices = priority_indices.to_vec();
    let mut background: Vec<_> = background_indices
        .into_iter()
        .filter(|index| !selected_indices.contains(index))
        .filter(|&index| prs.get(index).is_some_and(is_due))
        .collect();
    background.sort_unstable();
    let background_count = UNRESOLVED_REFRESH_BATCH_SIZE
        .saturating_sub(selected.len())
        .min(background.len());
    if !background.is_empty() {
        let start = background_cursor % background.len();
        selected.extend((0..background_count).map(|offset| {
            let index = background[(start + offset) % background.len()];
            unresolved_key(&prs[index])
        }));
    }
    (selected, background_cursor.saturating_add(background_count))
}

fn should_refresh_checks(pr: &PullRequest) -> bool {
    pr.checks_state != crate::types::ChecksState::Success
        || pr
            .check_runs
            .iter()
            .any(|run| run.conclusion == "CANCELLED")
}

fn checks_key(pr: &PullRequest) -> github::client::ChecksKey {
    github::client::ChecksKey {
        owner: pr.owner.clone(),
        repo: pr.repo.clone(),
        number: pr.number,
        draft: pr.draft,
        review_state: pr.review_state,
    }
}

fn list_prefetch_selection_ready(
    selection: &mut Option<(PullRequestKey, std::time::Instant)>,
    key: PullRequestKey,
    now: std::time::Instant,
) -> bool {
    match selection {
        Some((selected_key, since)) if *selected_key == key => {
            now.saturating_duration_since(*since) >= LIST_PREFETCH_DWELL
        }
        _ => {
            *selection = Some((key, now));
            false
        }
    }
}

fn retain_matching_prefetch(bg_tasks: &mut BgTasks, cache_key: &(String, String, u64)) -> bool {
    let Some((handle, pending_key)) = bg_tasks.prefetch.take() else {
        return false;
    };
    if &pending_key == cache_key {
        bg_tasks.prefetch = Some((handle, pending_key));
        true
    } else {
        handle.abort();
        false
    }
}

fn checks_hydration_key(pr: &PullRequest) -> ChecksHydrationKey {
    (
        pr.owner.clone(),
        pr.repo.clone(),
        pr.number,
        pr.head_oid.clone(),
    )
}

fn checks_priority_indices(visible: &[usize], selected: usize) -> Vec<usize> {
    let Some(selected_pos) = visible.iter().position(|&index| index == selected) else {
        return visible.to_vec();
    };
    let mut prioritized = Vec::with_capacity(visible.len());
    prioritized.push(selected);
    for distance in 1..visible.len() {
        if let Some(pos) = selected_pos.checked_sub(distance) {
            prioritized.push(visible[pos]);
        }
        if selected_pos + distance < visible.len() {
            prioritized.push(visible[selected_pos + distance]);
        }
    }
    prioritized
}

fn checks_refresh_ttl_ticks(pr: &PullRequest, success_ttl_ticks: usize) -> usize {
    if pr
        .check_runs
        .iter()
        .any(|run| run.state == crate::types::ChecksState::Pending)
    {
        return PENDING_CHECKS_TTL_TICKS;
    }
    match pr.checks_state {
        crate::types::ChecksState::Pending => PENDING_CHECKS_TTL_TICKS,
        crate::types::ChecksState::Failure | crate::types::ChecksState::Unknown => {
            ACTIVE_CHECKS_TTL_TICKS
        }
        crate::types::ChecksState::Success if should_refresh_checks(pr) => ACTIVE_CHECKS_TTL_TICKS,
        crate::types::ChecksState::Success => success_ttl_ticks,
    }
}

fn checks_refresh_batch_at(
    prs: &[PullRequest],
    refreshed_at: &HashMap<ChecksHydrationKey, usize>,
    priority_indices: &[usize],
    background_cursor: usize,
    now: usize,
    success_ttl_ticks: usize,
) -> (Vec<github::client::ChecksKey>, usize) {
    let is_due = |pr: &PullRequest| {
        refreshed_at
            .get(&checks_hydration_key(pr))
            .is_none_or(|last| {
                now.wrapping_sub(*last) >= checks_refresh_ttl_ticks(pr, success_ttl_ticks)
            })
    };
    let mut selected_indices = HashSet::new();
    let mut selected = Vec::new();
    for &index in priority_indices {
        let Some(pr) = prs.get(index) else { continue };
        if is_due(pr) && selected_indices.insert(index) {
            selected.push(checks_key(pr));
            if selected.len() == CHECKS_PRIORITY_SIZE {
                break;
            }
        }
    }

    // Only hydrate visible PRs; filtered-out rows (e.g. Other in monorepos) stay cold.
    let mut background: Vec<_> = priority_indices
        .iter()
        .copied()
        .filter(|index| !selected_indices.contains(index))
        .filter(|&index| prs.get(index).is_some_and(is_due))
        .collect();
    background.sort_unstable();
    let background_count = CHECKS_REFRESH_BATCH_SIZE
        .saturating_sub(selected.len())
        .min(background.len());
    if !background.is_empty() {
        let start = background_cursor % background.len();
        selected.extend((0..background_count).map(|offset| {
            let index = background[(start + offset) % background.len()];
            checks_key(&prs[index])
        }));
    }

    (selected, background_cursor.saturating_add(background_count))
}

#[cfg(test)]
fn non_success_check_keys(prs: &[PullRequest]) -> Vec<github::client::ChecksKey> {
    prs.iter()
        .filter(|pr| should_refresh_checks(pr))
        .map(checks_key)
        .collect()
}

#[cfg(test)]
fn checks_refresh_batch(
    prs: &[PullRequest],
    hydrated_keys: &HashSet<ChecksHydrationKey>,
    missing_cursor: usize,
    active_cursor: usize,
    stable_cursor: usize,
) -> (Vec<github::client::ChecksKey>, usize, usize, usize) {
    let (missing, hydrated): (Vec<_>, Vec<_>) = prs
        .iter()
        .partition(|pr| !hydrated_keys.contains(&checks_hydration_key(pr)));
    let (active, stable): (Vec<_>, Vec<_>) = hydrated
        .into_iter()
        .partition(|pr| should_refresh_checks(pr));

    let hydrated_reserve = CHECKS_REFRESH_HYDRATED_RESERVE.min(active.len() + stable.len());
    let missing_count = missing
        .len()
        .min(CHECKS_REFRESH_BATCH_SIZE.saturating_sub(hydrated_reserve));
    let missing_start = if missing.is_empty() {
        0
    } else {
        missing_cursor % missing.len()
    };
    let mut selected: Vec<_> = (0..missing_count)
        .map(|offset| missing[(missing_start + offset) % missing.len()])
        .map(checks_key)
        .collect();

    let remaining = CHECKS_REFRESH_BATCH_SIZE.saturating_sub(selected.len());
    let stable_reserve = if !active.is_empty() && !stable.is_empty() {
        CHECKS_REFRESH_HYDRATED_RESERVE.min(stable.len())
    } else {
        0
    };
    let active_count = active.len().min(remaining.saturating_sub(stable_reserve));
    let active_start = if active.is_empty() {
        0
    } else {
        active_cursor % active.len()
    };
    selected.extend(
        (0..active_count)
            .map(|offset| active[(active_start + offset) % active.len()])
            .map(checks_key),
    );

    let remaining = CHECKS_REFRESH_BATCH_SIZE.saturating_sub(selected.len());
    let stable_count = remaining.min(stable.len());
    let stable_start = if stable.is_empty() {
        0
    } else {
        stable_cursor % stable.len()
    };
    selected.extend(
        (0..stable_count)
            .map(|offset| stable[(stable_start + offset) % stable.len()])
            .map(checks_key),
    );

    (
        selected,
        missing_cursor.saturating_add(missing_count),
        active_cursor.saturating_add(active_count),
        stable_cursor.saturating_add(stable_count),
    )
}

fn has_pending_checks_hydration(
    prs: &[PullRequest],
    visible: &[usize],
    refreshed_at: &HashMap<ChecksHydrationKey, usize>,
) -> bool {
    visible.iter().any(|&index| {
        prs.get(index)
            .is_some_and(|pr| !refreshed_at.contains_key(&checks_hydration_key(pr)))
    })
}

impl App {
    pub(super) fn handle_flash_expiry(&mut self) -> bool {
        if let Some((_, expire)) = &self.flash_message
            && self.tick_count >= *expire
        {
            self.flash_message = None;
            return true;
        }
        false
    }

    pub(super) fn schedule_list_prefetch(&self, bg_tasks: &mut BgTasks) {
        if self.pr_list_scope == PrListScope::Mine {
            self.schedule_pr_details(bg_tasks);
            return;
        }
        if !matches!(self.screen, Screen::List)
            || self.loading
            || bg_tasks.prefetch.is_some()
            || self.tick_count < bg_tasks.list_prefetch_retry_after
            || self.tick_count < bg_tasks.checks_refresh_blocked_until
            || self.tick_count < self.pr_list_refresh_after
        {
            bg_tasks.prefetch_selection = None;
            return;
        }
        let Some(pr) = self.pull_requests.get(self.selected_index) else {
            bg_tasks.prefetch_selection = None;
            return;
        };
        let key = (pr.owner.clone(), pr.repo.clone(), pr.number);
        if self
            .diff_cache
            .peek(&key)
            .is_some_and(|cached| cached.matches_head(&pr.head_oid))
        {
            bg_tasks.prefetch_selection = None;
            return;
        }
        if !list_prefetch_selection_ready(
            &mut bg_tasks.prefetch_selection,
            key,
            std::time::Instant::now(),
        ) {
            return;
        }
        self.schedule_diff_prefetch(self.selected_index, bg_tasks);
    }

    fn schedule_pr_details(&self, bg_tasks: &mut BgTasks) {
        if self.local_mode
            || !matches!(self.screen, Screen::List)
            || self.loading
            || bg_tasks.pr_details.is_some()
            || self.tick_count < bg_tasks.pr_details_retry_after
            || self.tick_count < bg_tasks.checks_refresh_blocked_until
        {
            bg_tasks.prefetch_selection = None;
            return;
        }
        let Some(pr) = self.pull_requests.get(self.selected_index) else {
            return;
        };
        if pr.details_hydrated {
            bg_tasks.prefetch_selection = None;
            return;
        }
        let key = (pr.owner.clone(), pr.repo.clone(), pr.number);
        if !list_prefetch_selection_ready(
            &mut bg_tasks.prefetch_selection,
            key.clone(),
            std::time::Instant::now(),
        ) {
            return;
        }
        let (owner, repo, number) = key.clone();
        let state = pr.state;
        let handle = crate::telemetry::spawn_blocking_result("fetch_pr_details", move || {
            github::client::fetch_pr_details(&owner, &repo, number, state)
        });
        bg_tasks.pr_details = Some((handle, key, pr.updated_at.clone(), pr.head_oid.clone()));
    }

    pub(super) fn schedule_diff_prefetch(&self, index: usize, bg_tasks: &mut BgTasks) {
        bg_tasks.prefetch_selection = None;
        let Some(pr) = self.pull_requests.get(index) else {
            return;
        };

        let cache_key = (pr.owner.clone(), pr.repo.clone(), pr.number);
        if retain_matching_prefetch(bg_tasks, &cache_key) {
            return;
        }
        if self
            .diff_cache
            .peek(&cache_key)
            .is_some_and(|cached| cached.matches_head(&pr.head_oid))
        {
            return;
        }

        let owner = pr.owner.clone();
        let repo = pr.repo.clone();
        let number = pr.number;
        let additions = pr.additions;
        let deletions = pr.deletions;
        let changed_files = pr.changed_files;
        let head_oid = pr.head_oid.clone();
        let moved_deferred = should_defer_pr_moved_detection(&self.config, pr);
        let auto_generated = self.config.files.auto_generated.clone();
        let test_patterns = self.config.files.tests.clone();
        let handle = crate::telemetry::spawn_blocking_result("prefetch_diff", move || {
            let prepared =
                crate::pipeline::github_diff_pipeline::run_default_github_pr_diff_pipeline(
                    crate::pipeline::model::GitHubPrFilesRequest {
                        owner,
                        repo,
                        number,
                        auto_generated,
                        test_patterns,
                    },
                    &crate::pipeline::model::PipelineContext::default(),
                )?;
            let moved = if moved_deferred {
                MovedCodeMap::empty()
            } else {
                detect_moved_code(&prepared.files, 3)
            };
            let data = github::client::DiffData {
                files: prepared.files,
                viewed: None,
                generated_patterns: prepared.generated_patterns,
                documentation_patterns: prepared.documentation_patterns,
                comments: HashMap::new(),
                pr_comments: Vec::new(),
                pr_body: None,
                pr_reactions: None,
                head_sha: head_oid,
                base_sha: String::new(),
                head_ref_name: String::new(),
                base_ref_name: String::new(),
                additions,
                deletions,
                changed_files,
                commits: Vec::new(),
                last_review_sha: None,
                comment_etag: None,
            };
            Ok((data, moved, moved_deferred))
        });
        bg_tasks.prefetch = Some((handle, cache_key));
    }

    /// Drops the etag for a PR whose comments are about to be refetched, and
    /// makes the seeding check due right away so the blind window stays short.
    pub(super) fn reset_comment_etag(&mut self) {
        self.comment_etag = None;
        self.last_etag_check = self
            .tick_count
            .wrapping_sub(self.config.refresh.ticks().comments);
    }

    pub(super) fn schedule_comment_etag_check(&mut self, bg_tasks: &mut BgTasks) {
        if self.local_mode
            || bg_tasks.etag.is_some()
            || bg_tasks.diff.is_some()
            || self.tick_count.wrapping_sub(self.last_etag_check)
                < self.config.refresh.ticks().comments
        {
            return;
        }
        let Screen::Review(idx) = self.screen else {
            return;
        };
        if bg_tasks.comments.is_some() || self.diff_loading {
            return;
        }
        let Some(pr) = self.pull_requests.get(idx) else {
            return;
        };

        self.last_etag_check = self.tick_count;
        // Review threads alone miss conversation comments and approvals.
        let endpoints = github::client::comment_watch_endpoints(&pr.owner, &pr.repo, pr.number)
            .into_iter()
            .collect::<Vec<_>>();
        let etag = self.comment_etag.clone();
        let pr_key = (pr.owner.clone(), pr.repo.clone(), pr.number);
        bg_tasks.etag = Some((
            crate::telemetry::spawn_blocking("check_comment_etags", move || {
                github::client::check_etags(&endpoints, etag.as_deref())
            }),
            pr_key,
        ));
    }

    pub(super) fn schedule_failed_checks_refresh(&mut self, bg_tasks: &mut BgTasks) {
        let visible = self.checks_refresh_indices();
        let hydration_pending = has_pending_checks_hydration(
            &self.pull_requests,
            visible.as_ref(),
            &bg_tasks.checks_refreshed_at,
        );
        let refresh_interval = if hydration_pending {
            0
        } else {
            PENDING_CHECKS_TTL_TICKS
        };
        if self.local_mode
            || visible.is_empty()
            || bg_tasks.checks.is_some()
            || bg_tasks.pr_list.is_some()
            || self.loading
            || self.pending_action.is_some()
            || self.pr_list_refresh_pending
            || self.tick_count < bg_tasks.checks_refresh_blocked_until
            || self
                .tick_count
                .wrapping_sub(bg_tasks.last_failed_checks_refresh)
                < refresh_interval
        {
            return;
        }

        // A green PR under review is the one row where a flip to red matters now.
        let success_ttl_ticks = match self.screen {
            Screen::Review(_) => ACTIVE_CHECKS_TTL_TICKS,
            Screen::List => self.config.refresh.ticks().checks_success,
        };
        let priority_indices = checks_priority_indices(visible.as_ref(), self.selected_index);
        let (keys, background_cursor) = checks_refresh_batch_at(
            &self.pull_requests,
            &bg_tasks.checks_refreshed_at,
            &priority_indices,
            bg_tasks.checks_background_cursor,
            self.tick_count,
            success_ttl_ticks,
        );
        if keys.is_empty() {
            return;
        }
        bg_tasks.checks_background_cursor = background_cursor;

        bg_tasks.last_failed_checks_refresh = self.tick_count;
        if matches!(self.screen, Screen::List) {
            self.bg_refreshing = true;
        }
        let pr_keys = keys
            .iter()
            .map(|key| (key.owner.clone(), key.repo.clone(), key.number))
            .collect();
        bg_tasks.checks_status_generation = self.pr_status_generation;
        bg_tasks.checks = Some((
            crate::telemetry::spawn_blocking("refresh_checks", move || {
                github::client::refresh_checks_with_rate_limit(&keys)
            }),
            pr_keys,
        ));
    }

    fn checks_refresh_indices(&self) -> Vec<usize> {
        match self.screen {
            Screen::List => self
                .visible_prs()
                .iter()
                .copied()
                .filter(|&index| self.pull_requests[index].state == crate::types::PrState::Open)
                .collect(),
            // The per-state TTL in `checks_refresh_batch_at` paces this single PR.
            Screen::Review(index) => self
                .pull_requests
                .get(index)
                .map(|_| vec![index])
                .unwrap_or_default(),
        }
    }

    pub(super) fn schedule_unresolved_refresh(&mut self, bg_tasks: &mut BgTasks) {
        if self.local_mode
            || !matches!(self.screen, Screen::List)
            || bg_tasks.unresolved.is_some()
            || bg_tasks.pr_list.is_some()
            || bg_tasks.checks.is_some()
            || self.loading
            || self.pending_action.is_some()
            || self.tick_count < bg_tasks.checks_refresh_blocked_until
        {
            return;
        }

        let visible = self.visible_prs();
        if !visible.iter().any(|&index| {
            self.pull_requests
                .get(index)
                .is_some_and(|pr| pr.state == crate::types::PrState::Open && pr.is_author)
        }) {
            return;
        }
        let priority_indices = checks_priority_indices(visible.as_ref(), self.selected_index);
        let (keys, cursor) = unresolved_refresh_batch_at(
            &self.pull_requests,
            &bg_tasks.unresolved_refreshed_at,
            &priority_indices,
            bg_tasks.unresolved_background_cursor,
            self.tick_count,
            self.config.refresh.ticks().unresolved,
        );
        if keys.is_empty() {
            return;
        }
        bg_tasks.unresolved_background_cursor = cursor;
        let started_revision = self.pr_mutation_revision;
        let task_keys = keys.clone();
        bg_tasks.unresolved = Some((
            crate::telemetry::spawn_blocking_observed(
                "refresh_unresolved_threads",
                move || {
                    let numbers: Vec<_> = task_keys
                        .iter()
                        .map(|key| (key.owner.clone(), key.repo.clone(), key.number))
                        .collect();
                    let results = github::client::fetch_unresolved_review_thread_counts(&numbers);
                    task_keys.into_iter().zip(results).collect()
                },
                |results: &Vec<_>| {
                    if results.iter().all(|(_, result)| result.is_ok()) {
                        "ok"
                    } else {
                        "error"
                    }
                },
            ),
            started_revision,
        ));
    }

    pub(super) fn schedule_pr_list_refresh(&mut self, bg_tasks: &BgTasks) {
        let refresh_interval = match self.screen {
            Screen::Review(_) => self.config.refresh.ticks().pr_list.saturating_mul(4),
            _ => self.config.refresh.ticks().pr_list,
        };
        if self.local_mode
            || self.loading
            || bg_tasks.pr_list.is_some()
            || bg_tasks.checks.is_some()
            || bg_tasks.toggle_draft.is_some()
            || bg_tasks.close_pr.is_some()
            || bg_tasks.merge.is_some()
            || self.pending_action.is_some()
            || self.pull_requests.is_empty()
            || self.tick_count < self.pr_list_refresh_after
            || self.tick_count.wrapping_sub(self.last_pr_list_refresh) < refresh_interval
        {
            return;
        }

        self.last_pr_list_refresh = self.tick_count;
        self.pending_action = Some(PendingAction::RefreshPrList);
    }

    pub(super) async fn drain_image_tasks(&mut self, bg_tasks: &mut BgTasks) -> bool {
        let mut needs_redraw = false;
        let mut remaining = Vec::new();
        for (url, handle) in bg_tasks.images.drain(..) {
            if !handle.is_finished() {
                remaining.push((url, handle));
                continue;
            }
            let result = handle.await;
            self.images.in_flight.borrow_mut().remove(&url);
            match result {
                Ok(Ok(crate::media::RemoteMedia::Image(image))) => {
                    // The protocol is built at render time, from the frame that
                    // actually puts the image on screen.
                    self.record_image_fetch_success(
                        url,
                        ImageState::Loaded(Box::new(crate::app::LoadedImage::new(image))),
                    );
                }
                Ok(Ok(crate::media::RemoteMedia::Video)) => {
                    self.record_image_fetch_success(url, ImageState::Video);
                }
                // A panicked decode counts as a failed attempt like any other,
                // so the URL is retried instead of spinning forever.
                Ok(Err(_)) => {
                    self.record_image_fetch_failure(url);
                }
                Err(_) => {
                    self.record_image_fetch_failure(url);
                }
            }
            needs_redraw = true;
        }
        bg_tasks.images = remaining;
        needs_redraw
    }

    /// Take what arrived. The attempts spent getting here are forgotten: they
    /// are what stops a dead URL, and a URL that answered is not one.
    fn record_image_fetch_success(&self, url: String, state: ImageState) {
        self.images.fetch_attempts.borrow_mut().remove(&url);
        let protected = self.images.protected.borrow();
        self.images
            .cache
            .borrow_mut()
            .insert_protecting(url, state, &protected);
    }

    fn record_image_fetch_failure(&self, url: String) {
        let protected = self.images.protected.borrow();
        let mut cache = self.images.cache.borrow_mut();
        if matches!(
            cache.peek(&url),
            Some(ImageState::Loaded(_) | ImageState::Video)
        ) {
            // A later fetch of the same URL already succeeded.
            return;
        }
        {
            let mut spent = self.images.fetch_attempts.borrow_mut();
            let attempts = spent.entry(url.clone()).or_insert(0);
            *attempts = attempts.saturating_add(1);
        }
        cache.insert_protecting(
            url,
            ImageState::Failed {
                retry_after: self.tick_count + IMAGE_RETRY_TICKS,
            },
            &protected,
        );
    }

    pub(super) async fn drain_snippet_tasks(&mut self, bg_tasks: &mut BgTasks) -> bool {
        let mut needs_redraw = false;
        let mut remaining = Vec::new();
        for handle in bg_tasks.snippets.drain(..) {
            if handle.is_finished() {
                if let Ok((url, result)) = handle.await {
                    match result {
                        Ok(lines) => {
                            self.snippet_cache
                                .borrow_mut()
                                .insert(url, SnippetState::Loaded(lines));
                        }
                        Err(_) => {
                            self.snippet_cache
                                .borrow_mut()
                                .insert(url, SnippetState::Failed);
                        }
                    }
                    needs_redraw = true;
                }
            } else {
                remaining.push(handle);
            }
        }
        bg_tasks.snippets = remaining;
        needs_redraw
    }

    pub(super) async fn drain_pr_title_tasks(&mut self, bg_tasks: &mut BgTasks) -> bool {
        let mut needs_redraw = false;
        let mut remaining = Vec::new();
        for handle in bg_tasks.pr_titles.drain(..) {
            if handle.is_finished() {
                match handle.await {
                    Ok((owner, repo, Ok(titles))) => {
                        needs_redraw |= crate::markdown::cache_pr_titles(&owner, &repo, titles);
                    }
                    Ok((owner, repo, Err(error))) => {
                        tracing::debug!(%owner, %repo, %error, "failed to fetch linked PR titles");
                    }
                    Err(error) => crate::telemetry::record_join_error("fetch_pr_titles", &error),
                }
            } else {
                remaining.push(handle);
            }
        }
        bg_tasks.pr_titles = remaining;
        needs_redraw
    }

    pub(super) async fn drain_ci_log_tasks(&mut self, bg_tasks: &mut BgTasks) -> bool {
        let mut needs_redraw = false;
        let mut remaining = Vec::new();
        for handle in bg_tasks.ci_logs.drain(..) {
            if handle.is_finished() {
                if let Ok((key, result)) = handle.await {
                    // Evicted while in flight: this is the log of an attempt
                    // that has since been superseded.
                    if !matches!(self.ci_log_state(&key), Some(CiLogState::Loading)) {
                        continue;
                    }
                    let state = match result {
                        Ok(log) => CiLogState::Loaded(Arc::new(log)),
                        Err(error) => CiLogState::Failed(format!("{error:#}")),
                    };
                    self.cache_ci_log(key, state);
                    needs_redraw = true;
                }
            } else {
                remaining.push(handle);
            }
        }
        bg_tasks.ci_logs = remaining;
        needs_redraw
    }

    pub(super) fn apply_completed_annotation(
        &mut self,
        key: AnnotatedDiffKey,
        result: Result<super::run_tasks::AnnotationResult, tokio::task::JoinError>,
    ) {
        self.annotation_computing.borrow_mut().remove(&key);
        match result {
            Ok(Ok((_, annotated, bc_key, breadcrumbs))) => {
                if self.cached_annotated_diff.borrow_mut().get(&key).is_none() {
                    self.cached_annotated_diff
                        .borrow_mut()
                        .insert(key, annotated);
                }
                if self.cached_breadcrumbs.borrow_mut().get(&bc_key).is_none() {
                    self.cached_breadcrumbs
                        .borrow_mut()
                        .insert(bc_key, breadcrumbs);
                }
            }
            Ok(Err(err)) => {
                self.set_error_message(format!("{err:#}"));
            }
            Err(err) => {
                self.set_error_message(format!("{err:#}"));
            }
        }
    }

    pub(super) async fn drain_annotation_tasks(&mut self, bg_tasks: &mut BgTasks) -> bool {
        let mut needs_redraw = false;
        let mut remaining = Vec::new();
        for (handle, key) in bg_tasks.annotations.drain(..) {
            if handle.is_finished() {
                self.apply_completed_annotation(key, handle.await);
                needs_redraw = true;
            } else {
                remaining.push((handle, key));
            }
        }
        bg_tasks.annotations = remaining;
        needs_redraw
    }
}

fn failure_summary_is_ready(summary: &str, resolved: bool) -> bool {
    !summary.is_empty() || resolved
}

fn summary_retry_key(owner: &str, repo: &str, number: u64) -> String {
    format!("{owner}/{repo}/{number}")
}

impl App {
    pub(super) async fn drain_check_summaries(&mut self, bg_tasks: &mut BgTasks) -> bool {
        let Some((handle, _)) = bg_tasks.check_summaries.as_ref() else {
            return false;
        };
        if !handle.is_finished() {
            return false;
        }
        let (handle, keys) = bg_tasks.check_summaries.take().unwrap();
        match handle.await {
            Ok(Some(pages)) => self.apply_check_summaries(bg_tasks, pages),
            _ => {
                for key in keys {
                    bg_tasks
                        .summary_retry_at
                        .insert(key, self.tick_count.saturating_add(750));
                }
                false
            }
        }
    }

    fn apply_check_summaries(
        &mut self,
        bg_tasks: &mut BgTasks,
        pages: Vec<github::client::CheckSummaryPage>,
    ) -> bool {
        let mut changed = false;
        for page in pages {
            let Some(pr) = self.pull_requests.iter_mut().find(|pr| {
                pr.owner == page.owner && pr.repo == page.repo && pr.number == page.number
            }) else {
                continue;
            };
            if page.head_oid.is_empty() || pr.head_oid != page.head_oid {
                bg_tasks.summary_retry_at.insert(
                    summary_retry_key(&page.owner, &page.repo, page.number),
                    self.tick_count.saturating_add(375),
                );
                continue;
            }
            let owner = pr.owner.clone();
            let repo = pr.repo.clone();
            let number = pr.number;
            let head = pr.head_oid.clone();
            let mut resolved = Vec::new();
            for run in &mut pr.check_runs {
                if let Some(row) = page.rows.iter().rev().find(|row| row.name == run.name) {
                    let replace = if page.failures_only {
                        run.state == crate::types::ChecksState::Failure
                            && run.output_summary.is_empty()
                    } else {
                        true
                    };
                    if replace && run.output_summary != row.summary {
                        run.output_summary.clone_from(&row.summary);
                        changed = true;
                    }
                }
                if run.state == crate::types::ChecksState::Failure {
                    resolved.push(format!(
                        "{owner}/{repo}/{number}@{head}:{}:{}",
                        run.name,
                        run.completed_at.as_deref().unwrap_or("")
                    ));
                }
            }
            bg_tasks.summary_resolved.extend(resolved);
        }
        if changed {
            self.versions.bump_prs();
        }
        changed
    }

    pub(super) fn schedule_check_summaries(&mut self, bg_tasks: &mut BgTasks) {
        if self.local_mode || bg_tasks.check_summaries.is_some() {
            return;
        }
        let mut queries = Vec::new();
        if self.ci_summary_refresh {
            self.ci_summary_refresh = false;
            if let Screen::Review(index) = self.screen
                && let Some(pr) = self.pull_requests.get(index)
            {
                queries.push(github::client::CheckSummaryQuery {
                    owner: pr.owner.clone(),
                    repo: pr.repo.clone(),
                    number: pr.number,
                    failures_only: false,
                });
            }
        }
        for pr in &self.pull_requests {
            if queries.len() >= 8 {
                break;
            }
            if queries.iter().any(|query| {
                query.owner == pr.owner && query.repo == pr.repo && query.number == pr.number
            }) {
                continue;
            }
            let retry_key = summary_retry_key(&pr.owner, &pr.repo, pr.number);
            if bg_tasks
                .summary_retry_at
                .get(&retry_key)
                .is_some_and(|at| self.tick_count < *at)
            {
                continue;
            }
            let prefix = format!("{}/{}/{}@{}", pr.owner, pr.repo, pr.number, pr.head_oid);
            let needs = pr.check_runs.iter().any(|run| {
                if run.state != crate::types::ChecksState::Failure {
                    return false;
                }
                let key = format!(
                    "{prefix}:{}:{}",
                    run.name,
                    run.completed_at.as_deref().unwrap_or("")
                );
                !failure_summary_is_ready(
                    &run.output_summary,
                    bg_tasks.summary_resolved.contains(&key),
                )
            });
            if needs {
                queries.push(github::client::CheckSummaryQuery {
                    owner: pr.owner.clone(),
                    repo: pr.repo.clone(),
                    number: pr.number,
                    failures_only: true,
                });
            }
        }
        if queries.is_empty() {
            return;
        }
        let keys = queries
            .iter()
            .map(|query| summary_retry_key(&query.owner, &query.repo, query.number))
            .collect();
        bg_tasks.check_summaries = Some((
            crate::telemetry::spawn_blocking("fetch_check_summaries", move || {
                github::client::fetch_check_summaries(&queries)
            }),
            keys,
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn prefetch_test_app() -> App {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/missing/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        app.loading = false;
        app.pull_requests = vec![
            PullRequest::for_test("owner", "repo", 1),
            PullRequest::for_test("owner", "repo", 2),
        ];
        app
    }

    #[test]
    fn automatic_list_prefetch_waits_for_selection_to_settle() {
        let mut app = prefetch_test_app();
        let mut tasks = BgTasks::default();

        app.schedule_list_prefetch(&mut tasks);
        assert!(tasks.prefetch.is_none());
        assert!(tasks.has_pending());

        app.selected_index = 1;
        app.schedule_list_prefetch(&mut tasks);
        assert!(tasks.prefetch.is_none());
        assert_eq!(tasks.prefetch_selection.as_ref().unwrap().0.2, 2);
    }

    #[test]
    fn automatic_list_prefetch_dwell_uses_elapsed_time_and_resets_for_another_pr() {
        let first = ("owner".to_string(), "repo".to_string(), 1);
        let second = ("owner".to_string(), "repo".to_string(), 2);
        let start = std::time::Instant::now();
        let mut selection = None;

        assert!(!list_prefetch_selection_ready(
            &mut selection,
            first.clone(),
            start,
        ));
        assert!(!list_prefetch_selection_ready(
            &mut selection,
            first.clone(),
            start + std::time::Duration::from_millis(239),
        ));
        assert!(list_prefetch_selection_ready(
            &mut selection,
            first,
            start + std::time::Duration::from_millis(240),
        ));
        assert!(!list_prefetch_selection_ready(
            &mut selection,
            second.clone(),
            start + std::time::Duration::from_millis(240),
        ));
        assert!(!list_prefetch_selection_ready(
            &mut selection,
            second.clone(),
            start + std::time::Duration::from_millis(479),
        ));
        assert!(list_prefetch_selection_ready(
            &mut selection,
            second,
            start + std::time::Duration::from_millis(480),
        ));
    }

    #[test]
    fn automatic_list_prefetch_waits_out_api_cooldowns() {
        for checks_cooldown in [true, false] {
            let mut app = prefetch_test_app();
            app.tick_count = 100;
            let mut tasks = BgTasks::default();
            app.schedule_list_prefetch(&mut tasks);
            assert!(tasks.has_pending());
            if checks_cooldown {
                tasks.checks_refresh_blocked_until = 200;
            } else {
                app.pr_list_refresh_after = 200;
            }

            app.schedule_list_prefetch(&mut tasks);
            app.tick_count += 10;
            app.schedule_list_prefetch(&mut tasks);

            assert!(tasks.prefetch.is_none());
            assert!(!tasks.has_pending());
        }
    }

    #[test]
    fn automatic_list_prefetch_stops_waiting_after_leaving_the_list() {
        let mut app = prefetch_test_app();
        let mut tasks = BgTasks::default();
        app.schedule_list_prefetch(&mut tasks);
        assert!(tasks.has_pending());

        app.screen = Screen::Review(0);
        app.schedule_list_prefetch(&mut tasks);
        assert!(!tasks.has_pending());
    }

    #[test]
    fn automatic_list_prefetch_waits_out_failure_retry_delay() {
        let mut app = prefetch_test_app();
        app.tick_count = 100;
        let mut tasks = BgTasks {
            list_prefetch_retry_after: 200,
            ..BgTasks::default()
        };

        app.schedule_list_prefetch(&mut tasks);
        assert!(!tasks.has_pending());

        app.tick_count = 199;
        app.schedule_list_prefetch(&mut tasks);
        assert!(!tasks.has_pending());

        app.tick_count = 200;
        app.schedule_list_prefetch(&mut tasks);
        assert!(tasks.prefetch_selection.is_some());
        assert!(tasks.prefetch.is_none());
    }

    #[test]
    fn automatic_list_prefetch_stops_waiting_when_the_selected_head_is_cached() {
        let mut app = prefetch_test_app();
        app.pull_requests[0].head_oid = "head".to_string();
        let key = ("owner".to_string(), "repo".to_string(), 1);
        let mut tasks = BgTasks::default();
        app.schedule_list_prefetch(&mut tasks);
        assert!(tasks.has_pending());
        app.diff_cache.insert(
            key,
            DiffCacheEntry {
                files: vec![DiffFile::from_status("src/lib.rs", "modified")],
                moved_code: MovedCodeMap::empty(),
                comments: Arc::new(HashMap::new()),
                pr_comments: Arc::new(Vec::new()),
                comments_loaded: true,
                head_sha: "head".to_string(),
                pr_node_id: None,
                ci_annotation_map: HashMap::new(),
            },
        );

        app.schedule_list_prefetch(&mut tasks);

        assert!(!tasks.has_pending());
    }

    #[test]
    fn foreground_prefetch_keeps_an_existing_fetch_without_waiting_for_selection_dwell() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let app = prefetch_test_app();
            let key = ("owner".to_string(), "repo".to_string(), 1);
            let mut tasks = BgTasks::default();
            app.schedule_list_prefetch(&mut tasks);
            assert!(tasks.prefetch_selection.is_some());
            tasks.prefetch = Some((tokio::spawn(async { std::future::pending().await }), key));

            app.schedule_diff_prefetch(0, &mut tasks);

            assert!(tasks.prefetch.is_some());
            assert!(tasks.prefetch_selection.is_none());
        });
    }

    #[test]
    fn failure_summary_waits_until_the_text_or_a_completed_fetch() {
        assert!(!super::failure_summary_is_ready("", false));
        assert!(super::failure_summary_is_ready("boom", false));
        assert!(super::failure_summary_is_ready("", true));
    }

    #[test]
    fn foreground_prefetch_keeps_matching_task_and_replaces_another_pr() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();

        runtime.block_on(async {
            let matching_key = ("owner".to_string(), "repo".to_string(), 2);
            let mut bg_tasks = BgTasks {
                prefetch: Some((
                    tokio::spawn(async { std::future::pending().await }),
                    matching_key.clone(),
                )),
                ..BgTasks::default()
            };

            assert!(retain_matching_prefetch(&mut bg_tasks, &matching_key));
            assert!(bg_tasks.prefetch.is_some());

            let other_key = ("owner".to_string(), "repo".to_string(), 3);
            assert!(!retain_matching_prefetch(&mut bg_tasks, &other_key));
            assert!(bg_tasks.prefetch.is_none());
        });
    }

    fn app_with_images() -> App {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        #[allow(deprecated)]
        let picker = Picker::from_fontsize((8, 16).into());
        app.images.picker = Some(Some(picker));
        app
    }

    /// Ask for `url`, let the fetch fail, and wait out the retry delay. Returns
    /// whether a fetch was actually attempted. `evict` fills the cache in
    /// between, the way a conversation holding more images than the cache does
    /// while the fetch is in flight.
    fn attempt_failed_fetch(app: &mut App, url: &str, evict: bool) -> bool {
        app.request_image_fetch(url);
        let queued = !app.images.fetch_queue.borrow().is_empty();
        app.images.fetch_queue.borrow_mut().clear();
        if queued {
            if evict {
                app.images
                    .cache
                    .borrow_mut()
                    .set_limits_for_test(IMAGE_CACHE_MAX_BYTES, 16);
                for index in 0..20 {
                    app.images.cache.borrow_mut().insert(
                        format!("https://example.com/other{index}.png"),
                        ImageState::Video,
                    );
                }
            }
            app.images.in_flight.borrow_mut().remove(url);
            app.record_image_fetch_failure(url.to_string());
        }
        app.tick_count += IMAGE_RETRY_TICKS;
        queued
    }

    #[test]
    fn a_url_that_always_fails_is_fetched_only_the_allowed_number_of_times() {
        let mut app = app_with_images();
        let attempts = (0..10)
            .filter(|_| attempt_failed_fetch(&mut app, "https://example.com/broken.png", false))
            .count();
        assert_eq!(attempts, usize::from(MAX_IMAGE_FETCH_ATTEMPTS));
    }

    #[test]
    fn an_image_that_arrives_owes_nothing_for_the_attempts_it_took() {
        let mut app = app_with_images();
        let url = "https://example.com/slow.png";
        assert!(attempt_failed_fetch(&mut app, url, false));

        app.record_image_fetch_success(
            url.to_string(),
            ImageState::Loaded(Box::new(crate::app::LoadedImage::new(
                image::DynamicImage::new_rgba8(4, 4),
            ))),
        );

        // Evicted later in the session, it starts over as a first load — which
        // is also what reserves the full slot for it in the conversation.
        app.images.cache.borrow_mut().remove(url);
        app.request_image_fetch(url);
        assert_eq!(app.images.fetch_queue.borrow().len(), 1);
        assert!(matches!(
            app.images.cache.borrow().peek(url),
            Some(ImageState::Loading { attempts: 0 })
        ));
    }

    #[test]
    fn a_failing_url_stops_being_refetched_even_when_the_cache_is_busy() {
        let mut app = app_with_images();
        let attempts = (0..10)
            .filter(|_| attempt_failed_fetch(&mut app, "https://example.com/broken.png", true))
            .count();
        assert_eq!(attempts, usize::from(MAX_IMAGE_FETCH_ATTEMPTS));
    }

    fn make_pr() -> PullRequest {
        PullRequest {
            owner: "owner".to_string(),
            repo: "repo".to_string(),
            number: 1,
            title: "title".to_string(),
            body: String::new(),
            author: "author".to_string(),
            is_author: true,
            is_assignee: false,
            state: crate::types::PrState::Open,
            created_at: "2024-01-01T00:00:00Z".to_string(),
            updated_at: "2024-01-01T00:00:00Z".to_string(),
            closed_at: None,
            checks_state: crate::types::ChecksState::Unknown,
            status_hydrated: false,
            details_hydrated: false,
            labels: Vec::new(),
            review_state: crate::types::ReviewState::Mine,
            draft: false,
            reviewers: Vec::new(),
            check_runs: Vec::new(),
            head_ref_name: String::new(),
            head_oid: String::new(),
            base_ref_name: String::new(),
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
    fn schedule_pr_list_refresh_enqueues_same_action_as_manual_refresh() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        let bg_tasks = BgTasks::default();
        app.pull_requests = vec![make_pr()];
        app.loading = false;
        app.tick_count = 375;

        app.schedule_pr_list_refresh(&bg_tasks);

        assert!(matches!(
            app.pending_action,
            Some(PendingAction::RefreshPrList)
        ));
        assert_eq!(app.last_pr_list_refresh, 375);
    }

    #[test]
    fn schedule_pr_list_refresh_continues_while_reviewing() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        let bg_tasks = BgTasks::default();
        app.pull_requests = vec![make_pr()];
        app.screen = Screen::Review(0);
        app.loading = false;
        app.tick_count = 375;

        app.schedule_pr_list_refresh(&bg_tasks);

        assert!(app.pending_action.is_none());
        app.tick_count = 1_500;
        app.schedule_pr_list_refresh(&bg_tasks);

        assert!(matches!(
            app.pending_action,
            Some(PendingAction::RefreshPrList)
        ));
        assert_eq!(app.last_pr_list_refresh, 1_500);
    }

    #[test]
    fn non_success_check_keys_excludes_success_prs() {
        let mut success = make_pr();
        success.checks_state = crate::types::ChecksState::Success;
        let mut failed = make_pr();
        failed.number = 2;
        failed.checks_state = crate::types::ChecksState::Failure;
        let mut pending = make_pr();
        pending.number = 3;
        pending.checks_state = crate::types::ChecksState::Pending;
        let keys = non_success_check_keys(&[success, failed, pending]);

        assert_eq!(keys.len(), 2);
        assert_eq!(keys[0].number, 2);
        assert_eq!(keys[1].number, 3);
    }

    #[test]
    fn failed_checks_with_runs_still_running_refresh_at_the_pending_interval() {
        let mut pr = make_pr();
        pr.checks_state = crate::types::ChecksState::Failure;
        pr.check_runs.push(crate::types::CheckRun {
            name: "test".to_string(),
            state: crate::types::ChecksState::Pending,
            status: String::new(),
            details_url: String::new(),
            conclusion: String::new(),
            started_at: None,
            completed_at: None,
            output_summary: String::new(),
        });

        assert_eq!(checks_refresh_ttl_ticks(&pr, 0), PENDING_CHECKS_TTL_TICKS);
    }

    #[test]
    fn non_success_check_keys_includes_pending_prs() {
        let mut pending = make_pr();
        pending.checks_state = crate::types::ChecksState::Pending;

        let keys = non_success_check_keys(&[pending]);

        assert_eq!(keys.len(), 1);
    }

    #[test]
    fn non_success_check_keys_includes_cancelled_success_for_revalidation() {
        let mut cancelled = make_pr();
        cancelled.checks_state = crate::types::ChecksState::Success;
        cancelled.check_runs.push(crate::types::CheckRun {
            name: "cancelled".to_string(),
            state: crate::types::ChecksState::Success,
            status: String::new(),
            details_url: String::new(),
            conclusion: "CANCELLED".to_string(),
            started_at: None,
            completed_at: None,
            output_summary: String::new(),
        });

        let keys = non_success_check_keys(&[cancelled]);

        assert_eq!(keys.len(), 1);
    }

    #[test]
    fn checks_refresh_batch_prioritizes_failed_prs_without_details() {
        let mut prs = Vec::new();
        for number in 1..=12 {
            let mut pr = make_pr();
            pr.number = number;
            pr.checks_state = crate::types::ChecksState::Failure;
            prs.push(pr);
        }
        let mut hydrated = make_pr();
        hydrated.number = 99;
        hydrated.checks_state = crate::types::ChecksState::Failure;
        hydrated.check_runs.push(crate::types::CheckRun {
            name: "ci".to_string(),
            state: crate::types::ChecksState::Failure,
            status: String::new(),
            details_url: String::new(),
            conclusion: "FAILURE".to_string(),
            started_at: None,
            completed_at: None,
            output_summary: String::new(),
        });
        let hydrated_keys = std::collections::HashSet::from([checks_hydration_key(&hydrated)]);
        prs.push(hydrated);
        let (keys, _, _, _) = checks_refresh_batch(&prs, &hydrated_keys, 0, 0, 0);

        assert_eq!(keys.len(), 10);
        assert_eq!(keys.iter().filter(|key| key.number <= 12).count(), 9);
        assert!(keys.iter().any(|key| key.number == 99));
    }

    #[test]
    fn checks_refresh_batch_rotates_through_missing_details() {
        let prs: Vec<_> = (1..=12)
            .map(|number| {
                let mut pr = make_pr();
                pr.number = number;
                pr.checks_state = crate::types::ChecksState::Failure;
                pr
            })
            .collect();

        let hydrated_keys = std::collections::HashSet::new();
        let (_, missing_cursor, active_cursor, stable_cursor) =
            checks_refresh_batch(&prs, &hydrated_keys, 0, 0, 0);
        let (second, _, _, _) = checks_refresh_batch(
            &prs,
            &hydrated_keys,
            missing_cursor,
            active_cursor,
            stable_cursor,
        );

        assert!(second.iter().any(|key| key.number == 11));
        assert!(second.iter().any(|key| key.number == 12));
    }

    #[test]
    fn checks_refresh_batch_hydrates_cached_success_prs() {
        let mut success = make_pr();
        success.head_oid = "head-1".to_string();
        success.checks_state = crate::types::ChecksState::Success;
        success.merge_state_status = Some("CLEAN".to_string());

        let (keys, _, _, _) =
            checks_refresh_batch(&[success], &std::collections::HashSet::new(), 0, 0, 0);

        assert_eq!(keys.len(), 1);
        assert_eq!(keys[0].number, 1);
    }

    #[test]
    fn checks_refresh_batch_prioritizes_selection_neighborhood_and_keeps_background_slots() {
        let prs: Vec<_> = (1..=12)
            .map(|number| {
                let mut pr = make_pr();
                pr.number = number;
                pr.head_oid = format!("head-{number}");
                pr
            })
            .collect();
        let visible: Vec<_> = (0..12).collect();
        let priority = checks_priority_indices(&visible, 5);

        let (keys, _) = checks_refresh_batch_at(
            &prs,
            &HashMap::new(),
            &priority,
            0,
            0,
            SUCCESS_CHECKS_TTL_TICKS,
        );

        assert_eq!(keys.len(), 10);
        assert_eq!(keys[0].number, 6);
        assert!(keys[..8].iter().all(|key| (2..=10).contains(&key.number)));
        assert!(keys[8..].iter().any(|key| key.number == 1));
    }

    #[test]
    fn checks_refresh_batch_skips_prs_outside_visible_set() {
        let prs: Vec<_> = (1..=5)
            .map(|number| {
                let mut pr = make_pr();
                pr.number = number;
                pr.head_oid = format!("head-{number}");
                pr
            })
            .collect();
        // Only the middle three rows are visible; 1 and 5 stay cold.
        let visible = vec![1, 2, 3];
        let priority = checks_priority_indices(&visible, 2);

        let (keys, _) = checks_refresh_batch_at(
            &prs,
            &HashMap::new(),
            &priority,
            0,
            0,
            SUCCESS_CHECKS_TTL_TICKS,
        );

        let numbers: Vec<_> = keys.iter().map(|key| key.number).collect();
        assert_eq!(numbers, vec![3, 2, 4]);
        assert!(!numbers.contains(&1));
        assert!(!numbers.contains(&5));
    }

    #[test]
    fn checks_refresh_batch_respects_state_ttl_per_head() {
        let mut pending = make_pr();
        pending.number = 1;
        pending.head_oid = "pending-head".to_string();
        pending.checks_state = crate::types::ChecksState::Pending;
        let mut success = make_pr();
        success.number = 2;
        success.head_oid = "success-head".to_string();
        success.checks_state = crate::types::ChecksState::Success;
        let refreshed_at = HashMap::from([
            (checks_hydration_key(&pending), 100),
            (checks_hydration_key(&success), 100),
        ]);

        let (before_pending_ttl, _) = checks_refresh_batch_at(
            &[pending.clone(), success.clone()],
            &refreshed_at,
            &[0, 1],
            0,
            162,
            SUCCESS_CHECKS_TTL_TICKS,
        );
        let (at_pending_ttl, _) = checks_refresh_batch_at(
            &[pending, success],
            &refreshed_at,
            &[0, 1],
            0,
            163,
            SUCCESS_CHECKS_TTL_TICKS,
        );

        assert!(before_pending_ttl.is_empty());
        assert_eq!(at_pending_ttl.len(), 1);
        assert_eq!(at_pending_ttl[0].number, 1);
    }

    #[test]
    fn schedule_pr_list_refresh_waits_for_rate_limit_cooldown() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        let bg_tasks = BgTasks::default();
        app.pull_requests = vec![make_pr()];
        app.loading = false;
        app.tick_count = 375;
        app.pr_list_refresh_after = 750;

        app.schedule_pr_list_refresh(&bg_tasks);

        assert!(app.pending_action.is_none());
    }

    #[test]
    fn failed_checks_refresh_waits_during_api_budget_cooldown() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        let mut failed = make_pr();
        failed.checks_state = crate::types::ChecksState::Failure;
        app.pull_requests = vec![failed];
        app.tick_count = 1_000;
        app.pr_list_refresh_after = 5_500;
        let mut bg_tasks = BgTasks {
            checks_refresh_blocked_until: 5_500,
            ..BgTasks::default()
        };

        app.schedule_failed_checks_refresh(&mut bg_tasks);

        assert!(bg_tasks.checks.is_none());
    }

    fn refresh_test_app() -> App {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".into(),
            repo: "repo".into(),
        });
        app.local_mode = false;
        app.loading = false;
        let mut pr = make_pr();
        pr.checks_state = crate::types::ChecksState::Success;
        app.pull_requests = vec![pr];
        app
    }

    #[test]
    fn pr_list_poll_follows_the_configured_interval() {
        let mut app = refresh_test_app();
        app.config.refresh.pr_list_secs = 60;
        app.tick_count = 749;
        app.schedule_pr_list_refresh(&BgTasks::default());
        assert!(app.pending_action.is_none(), "polled before 60s elapsed");

        app.tick_count = 750;
        app.schedule_pr_list_refresh(&BgTasks::default());
        assert!(matches!(
            app.pending_action,
            Some(PendingAction::RefreshPrList)
        ));
    }

    #[tokio::test]
    async fn comment_poll_follows_the_configured_interval() {
        let mut app = refresh_test_app();
        app.config.refresh.comments_secs = 10;
        app.screen = Screen::Review(0);
        app.tick_count = 1_000;
        app.last_etag_check = 1_000 - 125;
        let mut bg_tasks = BgTasks::default();

        app.schedule_comment_etag_check(&mut bg_tasks);

        assert!(bg_tasks.etag.is_some(), "10s interval was ignored");
        bg_tasks.etag.take().unwrap().0.abort();
    }

    #[tokio::test]
    async fn green_checks_of_the_open_review_are_polled_at_the_active_cadence() {
        let mut app = refresh_test_app();
        app.tick_count = 100 + ACTIVE_CHECKS_TTL_TICKS;
        let refreshed_at = HashMap::from([(checks_hydration_key(&app.pull_requests[0]), 100)]);

        let mut on_list = BgTasks {
            checks_refreshed_at: refreshed_at.clone(),
            ..BgTasks::default()
        };
        app.schedule_failed_checks_refresh(&mut on_list);
        assert!(
            on_list.checks.is_none(),
            "list rows keep the long green TTL"
        );

        app.screen = Screen::Review(0);
        let mut in_review = BgTasks {
            checks_refreshed_at: refreshed_at,
            ..BgTasks::default()
        };
        app.schedule_failed_checks_refresh(&mut in_review);
        assert!(
            in_review.checks.is_some(),
            "open PR waited the long green TTL"
        );
        in_review.checks.take().unwrap().0.abort();
    }

    #[test]
    fn unresolved_counts_follow_the_configured_ttl() {
        let pr = make_pr();
        let refreshed_at = HashMap::from([(unresolved_key(&pr), 100)]);
        let prs = [pr];

        let (early, _) = unresolved_refresh_batch_at(&prs, &refreshed_at, &[0], 0, 849, 750);
        let (due, _) = unresolved_refresh_batch_at(&prs, &refreshed_at, &[0], 0, 850, 750);

        assert!(early.is_empty());
        assert_eq!(due.len(), 1);
    }

    #[tokio::test]
    async fn a_log_fetch_that_outlived_its_eviction_is_not_cached() {
        let mut app = refresh_test_app();
        let key = "https://github.com/owner/repo/actions/runs/1/job/2".to_string();
        app.request_ci_log_fetch(crate::app::CiLogRequest {
            key: key.clone(),
            owner: "owner".into(),
            repo: "repo".into(),
            details_url: key.clone(),
            check_name: "test".into(),
        });
        app.evict_ci_log(&key);
        let landed = key.clone();
        let mut bg_tasks = BgTasks {
            ci_logs: vec![tokio::spawn(async move {
                (landed, Ok("log of the superseded attempt".to_string()))
            })],
            ..BgTasks::default()
        };
        tokio::task::yield_now().await;

        app.drain_ci_log_tasks(&mut bg_tasks).await;

        assert!(app.ci_log_state(&key).is_none());
    }

    #[tokio::test]
    async fn comment_etag_reset_makes_the_next_check_due_immediately() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".into(),
            repo: "repo".into(),
        });
        app.local_mode = false;
        app.pull_requests = vec![make_pr()];
        app.screen = Screen::Review(0);
        app.tick_count = 1_000;
        app.last_etag_check = 990;
        app.comment_etag = Some("stale".into());
        let mut bg_tasks = BgTasks::default();

        app.schedule_comment_etag_check(&mut bg_tasks);
        assert!(bg_tasks.etag.is_none(), "checked again inside the interval");

        app.reset_comment_etag();
        assert!(app.comment_etag.is_none());
        app.schedule_comment_etag_check(&mut bg_tasks);
        assert!(bg_tasks.etag.is_some(), "seed check waited a full interval");
        bg_tasks.etag.take().unwrap().0.abort();
    }

    #[test]
    fn checks_poll_targets_only_the_open_review_regardless_of_state_or_popup() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".into(),
            repo: "repo".into(),
        });
        let mut pr = make_pr();
        pr.checks_state = crate::types::ChecksState::Pending;
        app.pull_requests = vec![pr.clone(), pr];
        app.screen = Screen::Review(1);
        assert_eq!(app.checks_refresh_indices(), vec![1]);
        app.ci_popup.open = true;
        assert_eq!(app.checks_refresh_indices(), vec![1]);
        app.ci_popup.open = false;
        for state in [
            crate::types::ChecksState::Failure,
            crate::types::ChecksState::Success,
            crate::types::ChecksState::Unknown,
        ] {
            app.pull_requests[1].checks_state = state;
            assert_eq!(app.checks_refresh_indices(), vec![1]);
        }
        app.screen = Screen::Review(9);
        assert!(app.checks_refresh_indices().is_empty());
    }

    #[tokio::test]
    async fn ci_elapsed_poll_respects_budget_and_existing_request() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".into(),
            repo: "repo".into(),
        });
        let mut pr = make_pr();
        pr.checks_state = crate::types::ChecksState::Pending;
        app.pull_requests = vec![pr];
        app.screen = Screen::Review(0);
        app.ci_popup.open = true;
        app.loading = false;
        app.tick_count = 1000;
        let mut tasks = BgTasks {
            checks_refresh_blocked_until: 5000,
            ..BgTasks::default()
        };
        app.schedule_failed_checks_refresh(&mut tasks);
        assert!(tasks.checks.is_none());
        tasks.checks_refresh_blocked_until = 0;
        tasks.checks = Some((tokio::spawn(std::future::pending()), Vec::new()));
        app.schedule_failed_checks_refresh(&mut tasks);
        assert_eq!(tasks.last_failed_checks_refresh, 0);
        assert!(!app.bg_refreshing);
        tasks.checks.take().unwrap().0.abort();
    }

    #[test]
    fn pr_history_list_does_not_poll_closed_pr_checks_or_unresolved_threads() {
        let mut app = App::new_test(LocalRepo {
            root: PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        let mut pr = make_pr();
        pr.is_author = true;
        pr.state = crate::types::PrState::Closed;
        app.pull_requests = vec![pr];
        app.show_pr_history = true;
        app.pr_owner_filter = PrOwnerFilter::single(crate::types::PrOwnerKind::Mine);
        assert!(app.checks_refresh_indices().is_empty());
        let (keys, _) =
            unresolved_refresh_batch_at(&app.pull_requests, &HashMap::new(), &[0], 0, 1000, 750);
        assert!(keys.is_empty());

        app.screen = Screen::Review(0);
        assert_eq!(app.checks_refresh_indices(), vec![0]);
        assert!(super::super::run_support::should_skip_automatic_local_diff(
            &app.config,
            &app.pull_requests[0],
        ));
    }

    #[test]
    fn unresolved_refresh_prioritizes_visible_selection_and_excludes_non_authors() {
        let mut background = make_pr();
        background.number = 1;
        let mut selected = make_pr();
        selected.number = 2;
        let mut assigned = make_pr();
        assigned.number = 3;
        assigned.is_author = false;
        assigned.is_assignee = true;

        let (keys, _) = unresolved_refresh_batch_at(
            &[background, selected, assigned],
            &HashMap::new(),
            &[1, 0, 2],
            0,
            0,
            UNRESOLVED_TTL_TICKS,
        );

        assert_eq!(keys[0].number, 2);
        assert!(keys.iter().any(|key| key.number == 1));
        assert!(!keys.iter().any(|key| key.number == 3));
    }

    #[test]
    fn start_prefix_leaves_flash_message_untouched_for_which_key_overlay() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        app.start_prefix(PendingPrefix::Filter);
        app.tick_count = 100;

        assert_eq!(app.pending_prefix(), Some(PendingPrefix::Filter));
        assert_eq!(app.flash_message(), None);
        assert!(!app.handle_flash_expiry());
    }

    #[test]
    fn handle_flash_expiry_clears_expired_toast_messages() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        app.set_flash_message("Copied URL".to_string());
        app.tick_count = 100;

        assert!(app.handle_flash_expiry());
        assert_eq!(app.flash_message(), None);
    }

    #[test]
    fn drain_annotation_tasks_clears_failed_task_from_computing_set() {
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
            let key = AnnotatedDiffKey {
                file_index: 0,
                file_version: 0,
                comments_version: 0,
                ci_version: 0,
                ignore_whitespace: false,
                show_comments: true,
                hide_resolved: true,
                review_mode: false,
                adaptive_context: true,
            };
            app.annotation_computing.borrow_mut().insert(key.clone());

            let mut bg_tasks = BgTasks::default();
            let handle =
                tokio::task::spawn_blocking(|| -> crate::app::run_tasks::AnnotationResult {
                    panic!("annotation task failed");
                });
            bg_tasks.annotations.push((handle, key.clone()));
            for _ in 0..50 {
                if bg_tasks.annotations[0].0.is_finished() {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }

            let needs_redraw = app.drain_annotation_tasks(&mut bg_tasks).await;

            assert!(needs_redraw);
            assert!(!app.annotation_computing.borrow().contains(&key));
            assert!(bg_tasks.annotations.is_empty());
        });
    }
}
