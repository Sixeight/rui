use super::*;
use crate::types::PrMutationChange;

fn is_status_only_file(file: &DiffFile) -> bool {
    matches!(
        file.hunks.as_slice(),
        [DiffHunk {
            header,
            lines,
        }] if header.is_empty() && matches!(lines.as_slice(), [DiffLine::Header(_)])
    )
}

fn local_file_fingerprints(root: &std::path::Path, files: &[DiffFile]) -> HashMap<String, u64> {
    use std::hash::{Hash, Hasher};

    files
        .iter()
        .filter(|file| is_status_only_file(file))
        .filter_map(|file| {
            let content = std::fs::read(root.join(&file.path)).ok()?;
            let mut hasher = std::collections::hash_map::DefaultHasher::new();
            content.hash(&mut hasher);
            Some((file.path.clone(), hasher.finish()))
        })
        .collect()
}

fn changed_local_file_paths(
    previous: &[DiffFile],
    current: &[DiffFile],
    previous_fingerprints: &HashMap<String, u64>,
    current_fingerprints: &HashMap<String, u64>,
) -> HashSet<String> {
    let previous_by_path: HashMap<&str, &DiffFile> = previous
        .iter()
        .map(|file| (file.path.as_str(), file))
        .collect();

    current
        .iter()
        .filter(|current| {
            previous_by_path
                .get(current.path.as_str())
                .is_none_or(|previous| {
                    previous.previous_path != current.previous_path
                        || previous.hunks != current.hunks
                        || previous.status != current.status
                        || previous.added != current.added
                        || previous.removed != current.removed
                        || previous.truncated != current.truncated
                        || (is_status_only_file(previous)
                            && is_status_only_file(current)
                            && previous_fingerprints.get(current.path.as_str())
                                != current_fingerprints.get(current.path.as_str()))
                })
        })
        .map(|file| file.path.clone())
        .collect()
}

impl App {
    pub(super) fn handle_pr_list_progress(&mut self, prs: Vec<PullRequest>) -> bool {
        if self.local_mode || self.requested_pr_list_scope() != PrListScope::Mine {
            return false;
        }
        if self.pr_list_scope != PrListScope::Mine {
            self.pr_list_fetched_at = 0;
        }
        self.pr_list_scope = PrListScope::Mine;
        self.apply_pr_list_refresh_result(prs, false);
        self.loading = false;
        self.bg_refreshing = true;
        true
    }

    pub(super) fn apply_pr_details(
        &mut self,
        details: PullRequest,
        updated_at: &str,
        head_oid: &str,
    ) -> bool {
        if !details.details_hydrated
            || details.updated_at != updated_at
            || details.head_oid != head_oid
        {
            return false;
        }
        let Some(pr) = self.pull_requests.iter_mut().find(|pr| {
            pr.owner == details.owner
                && pr.repo == details.repo
                && pr.number == details.number
                && pr.updated_at == updated_at
                && pr.head_oid == head_oid
        }) else {
            return false;
        };
        pr.preserve_details_from(&details);
        self.versions.bump_prs();
        if !self.bg_refreshing {
            self.save_current_pr_cache();
        }
        true
    }
    pub(super) fn save_current_pr_cache(&self) {
        if !self.local_mode && self.pr_list_scope != crate::types::PrListScope::Mine {
            github::client::save_pr_cache(
                &self.local_repo.owner,
                &self.local_repo.repo,
                &self.pull_requests,
                self.pr_list_fetched_at,
                self.pr_list_scope,
                &self.local_pr_mutations,
            );
        }
    }

    /// List removal without the cache write — for callers that remove several
    /// rows and want a single save at the end instead of an fsync per row.
    fn remove_pr_row(&mut self, index: usize) {
        if index >= self.pull_requests.len() {
            return;
        }
        let mut returned_to_list = false;

        let marked_numbers: HashSet<u64> = self
            .marked_prs
            .iter()
            .filter_map(|&i| self.pull_requests.get(i).map(|p| p.number))
            .collect();
        let removed = self.pull_requests.remove(index);
        let removed_key = (removed.owner, removed.repo, removed.number);
        if self.close_confirm_target.as_ref() == Some(&removed_key) {
            self.close_close_confirm();
        }
        self.pending_action = match self.pending_action.take() {
            Some(PendingAction::FetchDiff(i)) if i == index => None,
            Some(PendingAction::FetchDiff(i)) if i > index => Some(PendingAction::FetchDiff(i - 1)),
            Some(PendingAction::FetchDiffAndLocalCheckout(i)) if i == index => None,
            Some(PendingAction::FetchDiffAndLocalCheckout(i)) if i > index => {
                Some(PendingAction::FetchDiffAndLocalCheckout(i - 1))
            }
            Some(PendingAction::RefreshDiff(i)) if i == index => None,
            Some(PendingAction::RefreshDiff(i)) if i > index => {
                Some(PendingAction::RefreshDiff(i - 1))
            }
            other => other,
        };
        self.record_pr_mutation(&removed_key, PrMutationChange::Removed);
        self.versions.bump_prs();
        self.marked_prs = self
            .pull_requests
            .iter()
            .enumerate()
            .filter(|(_, p)| marked_numbers.contains(&p.number))
            .map(|(i, _)| i)
            .collect();
        match self.screen {
            Screen::List => {
                if self.selected_index > index {
                    self.selected_index -= 1;
                }
            }
            Screen::Review(idx) => {
                if idx == index {
                    self.screen = Screen::List;
                    self.diff_filter_popup = false;
                    self.diff_filter_popup_index = 0;
                    self.language_filter_popup = false;
                    self.language_filter_popup_index = 0;
                    self.selected_index = index.saturating_sub(1);
                    returned_to_list = true;
                } else if idx > index {
                    // The cursor names the same PR as the review screen, and
                    // the shared popups read the cursor while the review screen
                    // decides what they act on — so both shift together or they
                    // aim at different PRs.
                    self.screen = Screen::Review(idx - 1);
                    self.selected_index = idx - 1;
                }
            }
        }
        if returned_to_list {
            self.clear_review_state_after_pr_removed();
        }
        self.clamp_selection();
    }

    fn clear_review_state_after_pr_removed(&mut self) {
        self.file_list_view_mode = FileListViewMode::default();
        self.restore_list_search();
        self.review.cancel();
        self.clear_pending_prefix();
        self.close_markdown_preview();
        self.images.viewer_url = None;
        self.diff_search.clear_query();
        self.diff_search.match_idx = None;
        self.comment_editing = false;
        self.comment_target = CommentTarget::None;
        self.editing_pending_comment = None;
        self.submit_state.open = false;
        self.review_summary_open = false;
        self.ci_popup.open = false;
        self.comment_list.open = false;
        self.reaction_selector_open = false;
        self.code_nav.url_selector_open = false;
        self.code_nav.url_selector_searching = false;
        self.code_nav.definition_selector_open = false;
        self.code_nav.reference_selector_open = false;
        self.code_nav.symbol_outline_open = false;
        self.code_nav.global_search_open = false;
        self.moved_comparison = None;
        self.commit_selector_open = false;
        self.line_commit_popup_open = false;
        self.rerequest_confirm = false;
        self.leave_review_confirm = None;
        self.close_draft_confirm();
        self.close_close_confirm();
        self.merge_state.open = false;
        self.diff_filter_popup = false;
        self.diff_filter_popup_index = 0;
        self.language_filter_popup = false;
        self.language_filter_popup_index = 0;
    }

    pub(super) fn handle_toggle_draft_success(
        &mut self,
        key: &run_tasks::PullRequestKey,
        is_draft: bool,
    ) {
        self.record_pr_mutation(key, PrMutationChange::Draft(is_draft));
        if let Some(pr) = self
            .pull_requests
            .iter_mut()
            .find(|pr| pr.owner == key.0 && pr.repo == key.1 && pr.number == key.2)
        {
            pr.draft = is_draft;
            self.versions.bump_prs();
            self.clamp_selection();
        }
        let label = if is_draft {
            "Converted to draft"
        } else {
            "Marked as ready"
        };
        self.flash_message = Some((label.to_string(), self.tick_count + 25));
        self.save_current_pr_cache();
    }

    pub(super) fn handle_set_pr_labels_success(
        &mut self,
        key: &run_tasks::PullRequestKey,
        labels: Vec<crate::types::PrLabel>,
    ) {
        self.record_pr_mutation(key, PrMutationChange::Labels(labels.clone()));
        if let Some(pr) = self
            .pull_requests
            .iter_mut()
            .find(|pr| pr.owner == key.0 && pr.repo == key.1 && pr.number == key.2)
        {
            pr.labels = labels;
            self.versions.bump_prs();
            self.clamp_selection();
        }
        self.flash_message = Some(("Labels updated".to_string(), self.tick_count + 25));
        self.save_current_pr_cache();
    }

    pub(super) fn handle_merge_success(
        &mut self,
        result: super::run_tasks::MergeTaskResult,
    ) -> (String, usize) {
        const FLASH_TICKS: usize = 40;
        // Long enough to read the follow-up instruction, not just the verdict.
        const STACK_FLASH_TICKS: usize = 80;

        let index = self.pull_requests.iter().position(|pr| {
            pr.owner == result.key.0 && pr.repo == result.key.1 && pr.number == result.key.2
        });
        let merged_label = match result.outcome {
            super::run_tasks::MergeTaskOutcome::Merged => "PR merged!",
            super::run_tasks::MergeTaskOutcome::MergedInsteadOfAuto => "PR was ready — merged!",
            super::run_tasks::MergeTaskOutcome::AutoMergeEnabled => {
                self.record_pr_mutation(&result.key, PrMutationChange::AutoMerge(true));
                if let Some(index) = index {
                    let mut to_mark = vec![index];
                    for lower in crate::types::stack_open_members_below(index, &self.pull_requests)
                    {
                        if !self.pull_requests[lower].draft {
                            to_mark.push(lower);
                        }
                    }
                    for i in to_mark {
                        let pr = &mut self.pull_requests[i];
                        let key = (pr.owner.clone(), pr.repo.clone(), pr.number);
                        pr.auto_merge_enabled = true;
                        if key != result.key {
                            self.record_pr_mutation(&key, PrMutationChange::AutoMerge(true));
                        }
                    }
                    self.versions.bump_prs();
                }
                self.save_current_pr_cache();
                return ("Auto Merge enabled!".to_string(), FLASH_TICKS);
            }
            super::run_tasks::MergeTaskOutcome::AutoMergeDisabled { stack_top_pr } => {
                self.record_pr_mutation(&result.key, PrMutationChange::AutoMerge(false));
                let mut to_clear = Vec::new();
                if let Some(index) = index {
                    to_clear.push(index);
                }
                if let Some(top_number) = stack_top_pr {
                    let top_key = (result.key.0.clone(), result.key.1.clone(), top_number);
                    if top_key != result.key {
                        self.record_pr_mutation(&top_key, PrMutationChange::AutoMerge(false));
                    }
                    if let Some(top_idx) = self.pull_requests.iter().position(|pr| {
                        pr.owner == result.key.0
                            && pr.repo == result.key.1
                            && pr.number == top_number
                    }) {
                        if !to_clear.contains(&top_idx) {
                            to_clear.push(top_idx);
                        }
                        for lower in
                            crate::types::stack_open_members_below(top_idx, &self.pull_requests)
                        {
                            if !to_clear.contains(&lower) {
                                to_clear.push(lower);
                            }
                        }
                    } else if let Some(index) = index {
                        for lower in
                            crate::types::stack_open_members_below(index, &self.pull_requests)
                        {
                            if !to_clear.contains(&lower) {
                                to_clear.push(lower);
                            }
                        }
                    }
                }
                if !to_clear.is_empty() {
                    for i in to_clear {
                        let pr = &mut self.pull_requests[i];
                        let key = (pr.owner.clone(), pr.repo.clone(), pr.number);
                        pr.auto_merge_enabled = false;
                        if key != result.key {
                            self.record_pr_mutation(&key, PrMutationChange::AutoMerge(false));
                        }
                    }
                    self.versions.bump_prs();
                }
                self.save_current_pr_cache();
                return ("Auto Merge disabled!".to_string(), FLASH_TICKS);
            }
        };

        self.merged_background_agents
            .insert(super::background_agent::agent_identity(
                &result.key.0,
                &result.key.1,
                result.key.2,
            ));

        let Some(index) = index else {
            self.record_pr_mutation(&result.key, PrMutationChange::Removed);
            self.save_current_pr_cache();
            return (merged_label.to_string(), FLASH_TICKS);
        };

        // The popup only warns about stranded PRs above for the
        // history-rewriting methods — a merge commit keeps this PR's commits
        // reachable — so the flash has to apply the same rule or the two
        // contradict each other.
        let dependents_above = if matches!(
            self.merge_state.method,
            crate::types::MergeMethod::Squash | crate::types::MergeMethod::Rebase
        ) {
            crate::types::stack_dependents_above_count(index, &self.pull_requests)
        } else {
            0
        };
        let official_stack = self.pull_requests[index].stack_number.is_some();

        // The async merge API merges the target and every official-stack member
        // below it in one shot (whether called directly or as the auto-merge
        // fallback), so those rows leave the list together. Removal must run
        // highest-index-first: the positions of stack members bear no relation
        // to list order, and removing a lower index first would shift the
        // target onto an unrelated PR.
        let mut to_remove = match result.outcome {
            super::run_tasks::MergeTaskOutcome::Merged
            | super::run_tasks::MergeTaskOutcome::MergedInsteadOfAuto => {
                crate::types::stack_open_members_below(index, &self.pull_requests)
            }
            _ => Vec::new(),
        };
        to_remove.push(index);
        to_remove.sort_unstable_by(|a, b| b.cmp(a));
        for i in to_remove {
            let pr = &self.pull_requests[i];
            self.merged_background_agents
                .insert(super::background_agent::agent_identity(
                    &pr.owner, &pr.repo, pr.number,
                ));
            self.remove_pr_row(i);
        }
        self.save_current_pr_cache();

        let append_warning = |message: String| match &result.post_merge_warning {
            Some(warning) => format!("{message}; {warning}"),
            None => message,
        };

        match result.stack_sync {
            super::run_tasks::StackSyncOutcome::Succeeded => {
                return (
                    append_warning(format!("{merged_label} Stack synced automatically")),
                    STACK_FLASH_TICKS,
                );
            }
            super::run_tasks::StackSyncOutcome::Failed(error) => {
                return (
                    append_warning(format!(
                        "PR merged, but automatic stack sync failed: {error}"
                    )),
                    STACK_FLASH_TICKS,
                );
            }
            super::run_tasks::StackSyncOutcome::NotNeeded => {}
        }

        if dependents_above == 0 {
            return (append_warning(merged_label.to_string()), FLASH_TICKS);
        }
        let message = if official_stack {
            format!(
                "{merged_label} {dependents_above} stacked PR(s) still open — run `gh stack sync` to rebase"
            )
        } else {
            // Legacy base-chained PRs are not in an official stack, so
            // `gh stack sync` cannot pick them up.
            format!(
                "{merged_label} {dependents_above} dependent PR(s) still open — they need a rebase"
            )
        };
        (append_warning(message), STACK_FLASH_TICKS)
    }

    pub(super) fn handle_close_pr_success(
        &mut self,
        key: &run_tasks::PullRequestKey,
    ) -> &'static str {
        if let Some(index) = self
            .pull_requests
            .iter()
            .position(|pr| pr.owner == key.0 && pr.repo == key.1 && pr.number == key.2)
        {
            self.remove_pr_row(index);
        } else {
            self.record_pr_mutation(key, PrMutationChange::Removed);
        }
        self.save_current_pr_cache();
        "PR closed"
    }

    pub(super) fn handle_pr_list_refresh_result(&mut self, prs: Vec<PullRequest>) {
        self.apply_pr_list_refresh_result(prs, true);
    }

    pub(super) fn apply_pr_list_refresh_result(
        &mut self,
        mut prs: Vec<PullRequest>,
        complete: bool,
    ) {
        for pr in &prs {
            if pr.state == crate::types::PrState::Merged {
                self.merged_background_agents
                    .insert(super::background_agent::agent_identity(
                        &pr.owner, &pr.repo, pr.number,
                    ));
            }
        }
        if complete {
            crate::types::reconcile_pr_mutations(
                &prs,
                &mut self.local_pr_mutations,
                &self.local_repo.owner,
                &self.local_repo.repo,
                self.pr_list_scope,
            );
        }
        crate::types::apply_pr_mutations(
            &mut prs,
            &self.local_pr_mutations,
            crate::types::PrMutationSource::List(self.pr_list_scope),
        );
        // The list comes back in whatever order the server gives it, so an
        // index means nothing across a refresh. Note which PR the cursor is on
        // before anything renumbers it: the review restore below moves
        // `selected_index` into the *new* list, so reading it afterwards would
        // mix coordinates.
        let list_cursor_number = match self.screen {
            Screen::List => self
                .pull_requests
                .get(self.selected_index)
                .map(|pr| pr.number),
            // The review screen has its own restore, which owns the cursor
            // while it is up.
            Screen::Review(_) => None,
        };

        let pending_diff_target = match self.pending_action {
            Some(PendingAction::FetchDiff(i)) => self
                .pull_requests
                .get(i)
                .map(|pr| (0u8, (pr.owner.clone(), pr.repo.clone(), pr.number))),
            Some(PendingAction::FetchDiffAndLocalCheckout(i)) => self
                .pull_requests
                .get(i)
                .map(|pr| (1u8, (pr.owner.clone(), pr.repo.clone(), pr.number))),
            Some(PendingAction::RefreshDiff(i)) => self
                .pull_requests
                .get(i)
                .map(|pr| (2u8, (pr.owner.clone(), pr.repo.clone(), pr.number))),
            _ => None,
        };

        self.preserve_cached_pr_details(&mut prs);
        self.restore_review_selection_after_pr_refresh(&mut prs);

        let marked_numbers: HashSet<u64> = self
            .marked_prs
            .iter()
            .filter_map(|&i| self.pull_requests.get(i).map(|p| p.number))
            .collect();
        self.pull_requests = prs;
        if let Some((kind, key)) = pending_diff_target {
            self.pending_action = self
                .pull_requests
                .iter()
                .position(|pr| pr.owner == key.0 && pr.repo == key.1 && pr.number == key.2)
                .map(|new_idx| match kind {
                    0 => PendingAction::FetchDiff(new_idx),
                    1 => PendingAction::FetchDiffAndLocalCheckout(new_idx),
                    _ => PendingAction::RefreshDiff(new_idx),
                });
        }
        if let Some(ref target) = self.close_confirm_target {
            let still_closable = self.pull_requests.iter().any(|pr| {
                pr.owner == target.0
                    && pr.repo == target.1
                    && pr.number == target.2
                    && pr.state == crate::types::PrState::Open
                    && pr.is_author
            });
            if !still_closable {
                self.close_close_confirm();
            }
        }
        if let Some(number) = list_cursor_number
            && let Some(index) = self.pull_requests.iter().position(|pr| pr.number == number)
        {
            self.selected_index = index;
        }
        self.versions.bump_prs();
        let mut inbox_changed = false;
        for pr in &self.pull_requests {
            if pr.state == crate::types::PrState::Open {
                inbox_changed |= self.inbox_store.observe(pr);
            }
        }
        self.marked_prs = self
            .pull_requests
            .iter()
            .enumerate()
            .filter(|(_, p)| marked_numbers.contains(&p.number))
            .map(|(i, _)| i)
            .collect();

        let active_numbers: HashSet<u64> = self.pull_requests.iter().map(|p| p.number).collect();
        if self.pr_list_scope != crate::types::PrListScope::Mine {
            inbox_changed |= self.inbox_store.retain_repo(
                &self.local_repo.owner,
                &self.local_repo.repo,
                &active_numbers,
            );
        }
        if inbox_changed {
            self.inbox_store.save();
        }
        if self.pr_list_scope == crate::types::PrListScope::AllOpen {
            let before = self.muted_prs.len();
            self.muted_prs.retain(|n| active_numbers.contains(n));
            if self.muted_prs.len() != before {
                github::client::save_muted_prs(
                    &self.local_repo.owner,
                    &self.local_repo.repo,
                    &self.muted_prs,
                );
            }
            if self.pr_groups.retain(&active_numbers) {
                github::client::save_pr_groups(
                    &self.local_repo.owner,
                    &self.local_repo.repo,
                    &self.pr_groups,
                );
            }
        }

        if complete {
            self.refresh_local_worktrees();
        }
        self.clamp_selection();

        if complete {
            self.save_current_pr_cache();
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn handle_local_reload_success(
        &mut self,
        files: Vec<DiffFile>,
        moved: MovedCodeMap,
        branch: String,
        gen_patterns: Vec<(String, bool)>,
        documentation_patterns: Vec<(String, bool)>,
        commits: Vec<PrCommit>,
        base_sha: String,
        head_sha: String,
    ) {
        let current_fingerprints = local_file_fingerprints(&self.local_repo.root, &files);
        let changed_files = if self.versions.files() == 0 {
            HashSet::new()
        } else {
            changed_local_file_paths(
                &self.diff_files,
                &files,
                &self.local_file_fingerprints,
                &current_fingerprints,
            )
        };
        let old_viewed: std::collections::HashSet<String> = self
            .diff_files
            .iter()
            .filter(|f| f.viewed)
            .map(|f| f.path.clone())
            .collect();

        self.diff_files = files;
        self.local_file_fingerprints = current_fingerprints;
        self.changed_files = changed_files;
        self.moved_code = moved;
        self.generated_patterns = gen_patterns;
        self.documentation_patterns = documentation_patterns;
        self.pr_commits = commits;
        self.base_sha = Some(base_sha);
        self.review.head_sha = Some(head_sha);
        let on_default_branch = self
            .pull_requests
            .first()
            .map(|pr| local::branch_matches_default_base(&branch, &pr.base_ref_name))
            .unwrap_or(false);
        self.commit_range = match self.local_diff_mode {
            local::LocalDiffMode::Uncommitted => CommitRange::Uncommitted,
            local::LocalDiffMode::MainBranch if on_default_branch => CommitRange::Uncommitted,
            local::LocalDiffMode::MainBranch => CommitRange::All,
        };
        self.commit_diff_files = None;
        self.commit_moved_code = None;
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
        if let Some(pr) = self.pull_requests.get_mut(0) {
            pr.title = branch;
            pr.changed_files = self.diff_files.len() as u64;
            pr.commit_count = self.pr_commits.len() as u64;
        }
        self.build_timeline();
        self.clamp_selection();
    }

    fn restore_review_selection_after_pr_refresh(&mut self, prs: &mut [PullRequest]) {
        let mut returned_to_list = false;
        if let Screen::Review(old_idx) = self.screen
            && let Some(cur) = self.pull_requests.get(old_idx)
        {
            let key = (cur.owner.clone(), cur.repo.clone(), cur.number);
            let old_head_ref = cur.head_ref_name.clone();
            let old_head_oid = cur.head_oid.clone();
            let old_base_ref = cur.base_ref_name.clone();
            let old_stacked_base_ref = cur.stacked_base_ref_name.clone();
            let old_stack_number = cur.stack_number;
            let old_stack_size = cur.stack_size;
            let old_stack_position = cur.stack_position;
            let old_additions = cur.additions;
            let old_deletions = cur.deletions;
            let old_changed = cur.changed_files;
            let old_updated_at = cur.updated_at.clone();
            if let Some(new_idx) = prs
                .iter()
                .position(|p| p.owner == key.0 && p.repo == key.1 && p.number == key.2)
            {
                self.screen = Screen::Review(new_idx);
                self.selected_index = new_idx;
                let same_revision = prs[new_idx].updated_at == old_updated_at
                    && (prs[new_idx].head_oid.is_empty()
                        || old_head_oid.is_empty()
                        || prs[new_idx].head_oid == old_head_oid);
                if same_revision && !old_head_ref.is_empty() {
                    prs[new_idx].head_ref_name = old_head_ref;
                    prs[new_idx].base_ref_name = old_base_ref;
                    prs[new_idx].stacked_base_ref_name = old_stacked_base_ref;
                    prs[new_idx].stack_number = old_stack_number;
                    prs[new_idx].stack_size = old_stack_size;
                    prs[new_idx].stack_position = old_stack_position;
                }
                if same_revision && old_changed > 0 {
                    prs[new_idx].additions = old_additions;
                    prs[new_idx].deletions = old_deletions;
                    prs[new_idx].changed_files = old_changed;
                }
            } else {
                self.screen = Screen::List;
                self.diff_filter_popup = false;
                self.diff_filter_popup_index = 0;
                self.language_filter_popup = false;
                self.language_filter_popup_index = 0;
                self.selected_index = old_idx.saturating_sub(1);
                returned_to_list = true;
            }
        }
        if returned_to_list {
            self.clear_review_state_after_pr_removed();
        }
    }

    fn preserve_cached_pr_details(&self, prs: &mut [PullRequest]) {
        let cached_by_key: HashMap<_, _> = self
            .pull_requests
            .iter()
            .map(|pr| ((pr.owner.clone(), pr.repo.clone(), pr.number), pr))
            .collect();

        for pr in prs {
            let key = (pr.owner.clone(), pr.repo.clone(), pr.number);
            let Some(cached) = cached_by_key.get(&key) else {
                continue;
            };

            let same_revision = pr.updated_at == cached.updated_at
                && (pr.head_oid.is_empty()
                    || cached.head_oid.is_empty()
                    || pr.head_oid == cached.head_oid);
            pr.preserve_details_from(cached);
            let same_head = !pr.head_oid.is_empty() && pr.head_oid == cached.head_oid;
            let cached_check_is_running = cached
                .check_runs
                .iter()
                .any(|run| run.state == crate::types::ChecksState::Pending);
            let list_refresh_without_check_details =
                pr.checks_state == crate::types::ChecksState::Unknown && pr.check_runs.is_empty();
            if same_head && list_refresh_without_check_details {
                pr.checks_state = cached.checks_state;
                pr.status_hydrated = cached.status_hydrated;
                pr.check_runs = cached.check_runs.clone();
            } else if same_head
                && cached_check_is_running
                && pr.checks_state != crate::types::ChecksState::Success
            {
                pr.checks_state = cached.checks_state;
                pr.check_runs = cached.check_runs.clone();
            } else if same_head
                && pr.checks_state == crate::types::ChecksState::Failure
                && cached.checks_state == crate::types::ChecksState::Failure
                && !cached.check_runs.is_empty()
            {
                pr.check_runs = cached.check_runs.clone();
            }
            if same_head && pr.merge_state_status.as_deref() == Some("UNKNOWN") {
                if cached.conflicting {
                    pr.conflicting = true;
                }
                if pr.review_decision.is_none() {
                    pr.review_decision = cached.review_decision.clone();
                }
            }
            if !pr.unresolved_threads_hydrated {
                pr.unresolved_review_thread_count = cached.unresolved_review_thread_count;
                pr.unresolved_threads_hydrated =
                    same_revision && cached.unresolved_threads_hydrated;
            }
            if self.pr_list_scope == crate::types::PrListScope::Mine && same_revision {
                pr.conflicting = cached.conflicting;
                pr.review_decision = cached.review_decision.clone();
                pr.merge_state_status = cached.merge_state_status.clone();
                pr.reviewers = cached.reviewers.clone();
                pr.required_approving_review_count = cached.required_approving_review_count;
                pr.requires_code_owner_reviews = cached.requires_code_owner_reviews;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changed_local_file_paths_marks_added_and_modified_files_only() {
        let previous = vec![
            DiffFile::from_patch("same.rs", "@@ -1,1 +1,1 @@\n-old\n+same", "modified"),
            DiffFile::from_patch("changed.rs", "@@ -1,1 +1,1 @@\n-old\n+old", "modified"),
        ];
        let current = vec![
            DiffFile::from_patch("same.rs", "@@ -1,1 +1,1 @@\n-old\n+same", "modified"),
            DiffFile::from_patch("changed.rs", "@@ -1,1 +1,1 @@\n-old\n+new", "modified"),
            DiffFile::from_patch("added.rs", "@@ -0,0 +1,1 @@\n+added", "added"),
        ];

        assert_eq!(
            changed_local_file_paths(&previous, &current, &HashMap::new(), &HashMap::new()),
            std::collections::HashSet::from(["changed.rs".to_string(), "added.rs".to_string(),])
        );
    }

    #[test]
    fn changed_local_file_paths_marks_binary_files_when_their_fingerprint_changes() {
        let previous = vec![DiffFile::from_status("image.png", "modified")];
        let current = vec![DiffFile::from_status("image.png", "modified")];
        let previous_fingerprints = HashMap::from([(String::from("image.png"), 1)]);
        let current_fingerprints = HashMap::from([(String::from("image.png"), 2)]);

        assert_eq!(
            changed_local_file_paths(
                &previous,
                &current,
                &previous_fingerprints,
                &current_fingerprints,
            ),
            HashSet::from([String::from("image.png")])
        );
    }

    #[test]
    fn handle_local_reload_success_tracks_changed_files_for_the_file_list() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        app.local_mode = true;
        app.versions.bump_files();
        app.pull_requests = vec![local_pr()];
        app.diff_files = vec![
            DiffFile::from_patch("same.rs", "@@ -1,1 +1,1 @@\n-old\n+same", "modified"),
            DiffFile::from_patch("changed.rs", "@@ -1,1 +1,1 @@\n-old\n+old", "modified"),
        ];

        app.handle_local_reload_success(
            vec![
                DiffFile::from_patch("same.rs", "@@ -1,1 +1,1 @@\n-old\n+same", "modified"),
                DiffFile::from_patch("changed.rs", "@@ -1,1 +1,1 @@\n-old\n+new", "modified"),
                DiffFile::from_patch("added.rs", "@@ -0,0 +1,1 @@\n+added", "added"),
            ],
            MovedCodeMap::empty(),
            "feature".to_string(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
            "base".to_string(),
            "head".to_string(),
        );

        assert!(!app.file_changed_since_refresh("same.rs"));
        assert!(app.file_changed_since_refresh("changed.rs"));
        assert!(app.file_changed_since_refresh("added.rs"));
    }

    fn local_pr() -> PullRequest {
        PullRequest {
            owner: "owner".to_string(),
            repo: "repo".to_string(),
            number: 0,
            title: "feature".to_string(),
            body: String::new(),
            author: "author".to_string(),
            is_author: true,
            is_assignee: false,
            state: crate::types::PrState::Open,
            created_at: String::new(),
            updated_at: String::new(),
            closed_at: None,
            checks_state: crate::types::ChecksState::Unknown,
            status_hydrated: false,
            details_hydrated: false,
            labels: Vec::new(),
            review_state: crate::types::ReviewState::Mine,
            draft: false,
            reviewers: Vec::new(),
            check_runs: Vec::new(),
            head_ref_name: "feature".to_string(),
            head_oid: String::new(),
            base_ref_name: "origin/main".to_string(),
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
    fn pr_history_progress_displays_partial_rows_without_advancing_checkpoint_or_clearing_mutations()
     {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: "/tmp/repo".into(),
            owner: "owner".into(),
            repo: "repo".into(),
        });
        app.local_mode = false;
        app.show_pr_history = true;
        app.pr_list_scope = crate::types::PrListScope::Mine;
        app.pr_list_fetched_at = 123;
        app.loading = true;
        app.local_pr_mutations.push(crate::types::PrMutation {
            key: ("owner".into(), "repo".into(), 2),
            source: crate::types::PrMutationSource::List(crate::types::PrListScope::Mine),
            removed: true,
            ..Default::default()
        });
        assert!(app.handle_pr_list_progress(vec![local_pr()]));
        assert_eq!(app.pull_requests.len(), 1);
        assert!(!app.loading);
        assert!(app.bg_refreshing);
        assert_eq!(app.pr_list_fetched_at, 123);
        assert_eq!(app.local_pr_mutations.len(), 1);
    }

    #[test]
    fn pr_history_refresh_only_observes_open_prs_in_inbox() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: "/tmp/repo".into(),
            owner: "owner".into(),
            repo: "repo".into(),
        });
        app.local_mode = false;
        app.show_pr_history = true;
        app.pr_list_scope = crate::types::PrListScope::Mine;

        let mut open = local_pr();
        open.number = 1;
        open.state = crate::types::PrState::Open;
        let mut merged = local_pr();
        merged.number = 2;
        merged.state = crate::types::PrState::Merged;
        let mut closed = local_pr();
        closed.number = 3;
        closed.state = crate::types::PrState::Closed;

        app.apply_pr_list_refresh_result(vec![open.clone(), merged.clone(), closed.clone()], false);

        // Open PR was already observed (second observe returns false); merged/closed were skipped.
        assert!(!app.inbox_store.observe(&open));
        assert!(app.inbox_store.observe(&merged));
        assert!(app.inbox_store.observe(&closed));
    }

    #[tokio::test]
    #[ignore = "requires authenticated GitHub CLI and RUI_TEST_HISTORY_REPO=owner/repo; updates the history cache"]
    async fn pr_history_live_fetch_allows_navigation_and_hydrates_selected_pr() {
        let target = std::env::var("RUI_TEST_HISTORY_REPO").unwrap();
        let (owner, repo) = target.split_once('/').unwrap();
        let dir = tempfile::tempdir().unwrap();
        let mut app = App::new_test(crate::local::LocalRepo {
            root: dir.path().into(),
            owner: owner.into(),
            repo: repo.into(),
        });
        app.local_mode = false;
        app.show_pr_history = true;
        app.loading = true;
        app.pr_list_full_refresh_requested = true;
        let mut tasks = super::super::run_tasks::BgTasks::default();
        app.handle_refresh_pr_list_action(&mut tasks);
        let prs = tasks
            .pr_list_progress
            .as_ref()
            .unwrap()
            .0
            .recv_timeout(std::time::Duration::from_secs(30))
            .unwrap();
        assert!(prs.len() >= 100);
        assert!(app.handle_pr_list_progress(prs));
        assert!(!tasks.pr_list.as_ref().unwrap().0.is_finished());
        app.handle_key(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Char('j'),
            crossterm::event::KeyModifiers::NONE,
        ));
        assert_eq!(app.selected_index, 1);
        let pr = &app.pull_requests[1];
        tasks.prefetch_selection = Some((
            (pr.owner.clone(), pr.repo.clone(), pr.number),
            std::time::Instant::now() - std::time::Duration::from_secs(1),
        ));
        app.schedule_list_prefetch(&mut tasks);
        assert!(tasks.prefetch.is_none());
        let (handle, _, updated_at, head_oid) = tasks.pr_details.take().unwrap();
        let details = handle.await.unwrap().unwrap();
        assert!(app.apply_pr_details(details, &updated_at, &head_oid));
        assert!(app.pull_requests[1].details_hydrated);
        let (handle, _) = tasks.pr_list.take().unwrap();
        let result = handle.await.unwrap().unwrap();
        assert!(result.prs.len() >= 100);
        eprintln!(
            "Live history: navigation and selected details worked while fetching {} PRs",
            result.prs.len()
        );
    }

    #[tokio::test]
    async fn pr_history_page_arrival_allows_navigation_while_fetch_is_pending() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: "/tmp/repo".into(),
            owner: "owner".into(),
            repo: "repo".into(),
        });
        app.local_mode = false;
        app.show_pr_history = true;
        app.pr_owner_filter = crate::types::PrOwnerFilter::single(crate::types::PrOwnerKind::Mine);
        app.loading = true;
        let mut first = local_pr();
        first.number = 1;
        first.state = crate::types::PrState::Merged;
        let mut second = first.clone();
        second.number = 2;
        let (sender, receiver) = std::sync::mpsc::channel();
        sender.send(vec![first, second]).unwrap();
        let (_finish, finished) = tokio::sync::oneshot::channel::<github::client::PrListFetch>();
        let mut tasks = super::super::run_tasks::BgTasks {
            pr_list: Some((
                tokio::spawn(async move { finished.await.map_err(anyhow::Error::from) }),
                app.pr_mutation_revision,
            )),
            pr_list_progress: Some((receiver, app.pr_mutation_revision)),
            ..Default::default()
        };
        assert!(app.handle_tick_event(&mut tasks).await);
        assert!(!tasks.pr_list.as_ref().unwrap().0.is_finished());
        assert!(!app.loading);
        app.handle_key(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Char('j'),
            crossterm::event::KeyModifiers::NONE,
        ));
        assert_eq!(app.selected_index, 1);
        assert_eq!(app.pr_list_fetched_at, 0);
    }

    #[test]
    fn pr_history_progress_does_not_replace_a_different_list_scope() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: "/tmp/repo".into(),
            owner: "owner".into(),
            repo: "repo".into(),
        });
        app.local_mode = false;
        app.pull_requests = vec![local_pr()];
        assert!(!app.handle_pr_list_progress(Vec::new()));
        assert_eq!(app.pull_requests.len(), 1);
    }

    #[test]
    fn pr_history_details_apply_only_to_the_requested_revision() {
        for (updated_at, head_oid, expected) in [
            ("a", "head", true),
            ("b", "head", false),
            ("a", "other", false),
        ] {
            let mut app = App::new_test(crate::local::LocalRepo {
                root: "/tmp/repo".into(),
                owner: "owner".into(),
                repo: "repo".into(),
            });
            let mut pr = local_pr();
            pr.updated_at = updated_at.into();
            pr.head_oid = head_oid.into();
            app.pull_requests = vec![pr.clone()];
            pr.updated_at = "a".into();
            pr.head_oid = "head".into();
            pr.details_hydrated = true;
            pr.body = "description".into();
            pr.changed_files = 12;
            assert_eq!(app.apply_pr_details(pr, "a", "head"), expected);
            assert_eq!(app.pull_requests[0].details_hydrated, expected);
        }
    }

    #[test]
    fn handle_local_reload_success_recomputes_generated_flags() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        app.pull_requests = vec![local_pr()];
        let mut files = vec![DiffFile::from_status("gen/foo.rs", "modified")];
        files[0].generated = false;

        app.handle_local_reload_success(
            files,
            MovedCodeMap::empty(),
            "feature".to_string(),
            vec![("gen/**".to_string(), true)],
            Vec::new(),
            Vec::new(),
            "base".to_string(),
            "head".to_string(),
        );

        assert!(app.diff_files[0].generated);
        assert!(app.flash_message.is_none());
    }

    #[test]
    fn handle_local_reload_success_updates_local_commit_metadata() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        app.pull_requests = vec![local_pr()];
        let commits = vec![PrCommit {
            sha: "abcdef123456".to_string(),
            short_sha: "abcdef1".to_string(),
            message_headline: "feature commit".to_string(),
            author: "author".to_string(),
            committed_at: "2026-03-10T12:34:56Z".to_string(),
        }];

        app.handle_local_reload_success(
            vec![DiffFile::from_status("src/main.rs", "modified")],
            MovedCodeMap::empty(),
            "feature".to_string(),
            vec![],
            vec![],
            commits.clone(),
            "base123".to_string(),
            "head456".to_string(),
        );

        assert_eq!(app.pr_commits, commits);
        assert_eq!(app.pull_requests[0].commit_count, 1);
        assert_eq!(app.base_sha.as_deref(), Some("base123"));
        assert_eq!(app.review.head_sha.as_deref(), Some("head456"));
        assert_eq!(app.commit_range, CommitRange::All);
    }

    #[test]
    fn handle_local_reload_success_selects_uncommitted_on_default_branch() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        app.pull_requests = vec![local_pr()];
        app.pull_requests[0].base_ref_name = "origin/main".to_string();

        app.handle_local_reload_success(
            vec![DiffFile::from_status("src/main.rs", "modified")],
            MovedCodeMap::empty(),
            "main".to_string(),
            vec![],
            vec![],
            Vec::new(),
            "base123".to_string(),
            "head456".to_string(),
        );

        assert_eq!(app.commit_range, CommitRange::Uncommitted);
    }

    #[test]
    fn handle_local_reload_success_preserves_uncommitted_mode_on_feature_branch() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        app.local_mode = true;
        app.local_diff_mode = crate::local::LocalDiffMode::Uncommitted;
        app.pull_requests = vec![local_pr()];

        app.handle_local_reload_success(
            vec![DiffFile::from_status("src/main.rs", "modified")],
            MovedCodeMap::empty(),
            "feature".to_string(),
            vec![],
            vec![],
            Vec::new(),
            "head123".to_string(),
            "head456".to_string(),
        );

        assert_eq!(app.commit_range, CommitRange::Uncommitted);
    }

    #[test]
    fn handle_local_reload_success_keeps_running_with_empty_uncommitted_diff() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        app.local_mode = true;
        app.screen = Screen::Review(0);
        app.pull_requests = vec![local_pr()];
        app.pull_requests[0].base_ref_name = "origin/main".to_string();
        app.pr_panel_view = PrPanelView::None;

        app.handle_local_reload_success(
            Vec::new(),
            MovedCodeMap::empty(),
            "main".to_string(),
            vec![],
            vec![],
            Vec::new(),
            "base123".to_string(),
            "head456".to_string(),
        );

        assert!(app.running);
        assert!(matches!(app.screen, Screen::Review(0)));
        assert!(app.diff_files.is_empty());
        assert_eq!(app.commit_range, CommitRange::Uncommitted);
        assert_eq!(app.pr_panel_view, PrPanelView::None);
    }

    #[test]
    fn restore_review_selection_after_pr_refresh_drops_removed_pr_from_list() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        let mut reviewed_pr = local_pr();
        reviewed_pr.number = 1;
        reviewed_pr.title = "stale".to_string();
        let mut remaining_pr = local_pr();
        remaining_pr.number = 2;
        remaining_pr.title = "remaining".to_string();
        app.pull_requests = vec![reviewed_pr];
        app.screen = Screen::Review(0);
        app.selected_index = 0;
        app.diff_filter_popup = true;
        app.file_list_view_mode = FileListViewMode::Categories;

        let mut refreshed = vec![remaining_pr];
        app.restore_review_selection_after_pr_refresh(&mut refreshed);

        assert!(matches!(app.screen, Screen::List));
        assert_eq!(app.selected_index, 0);
        assert_eq!(refreshed.len(), 1);
        assert_eq!(refreshed[0].number, 2);
        assert!(!app.diff_filter_popup);
        assert_eq!(app.file_list_view_mode, FileListViewMode::Categories);
    }

    #[test]
    fn restore_review_selection_after_pr_refresh_accepts_an_empty_description() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        let mut existing = local_pr();
        existing.number = 1;
        existing.body = "existing description".to_string();
        app.pull_requests = vec![existing];
        app.screen = Screen::Review(0);
        app.selected_index = 0;

        let mut refreshed = vec![PullRequest {
            number: 1,
            body: String::new(),
            ..local_pr()
        }];
        app.restore_review_selection_after_pr_refresh(&mut refreshed);

        assert!(refreshed[0].body.is_empty());
    }

    #[test]
    fn handle_pr_list_refresh_result_accepts_fresh_description_after_pr_activity() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        let mut cached = local_pr();
        cached.number = 1;
        cached.updated_at = "2026-07-23T10:00:00Z".to_string();
        cached.body = "existing description".to_string();
        app.pull_requests = vec![cached];

        let mut refreshed = local_pr();
        refreshed.number = 1;
        refreshed.updated_at = "2026-07-23T10:01:00Z".to_string();
        refreshed.body = "updated description".to_string();

        app.handle_pr_list_refresh_result(vec![refreshed]);

        assert_eq!(app.pull_requests[0].body, "updated description");
    }

    #[test]
    fn handle_pr_list_refresh_result_does_not_replace_fresh_ci_failure_with_cached_success() {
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
            let mut cached = local_pr();
            cached.number = 1;
            cached.updated_at = "2026-07-16T10:00:00Z".to_string();
            cached.checks_state = crate::types::ChecksState::Success;
            cached.check_runs = vec![crate::types::CheckRun {
                name: "ci".to_string(),
                state: crate::types::ChecksState::Success,
                status: String::new(),
                details_url: String::new(),
                conclusion: "SUCCESS".to_string(),
                started_at: Some("2026-07-16T10:01:00Z".to_string()),
                completed_at: Some("2026-07-16T10:05:00Z".to_string()),
                output_summary: String::new(),
            }];
            app.pull_requests = vec![cached];

            let mut refreshed = local_pr();
            refreshed.number = 1;
            refreshed.updated_at = "2026-07-16T10:00:00Z".to_string();
            refreshed.checks_state = crate::types::ChecksState::Failure;

            app.handle_pr_list_refresh_result(vec![refreshed]);

            assert_eq!(
                app.pull_requests[0].checks_state,
                crate::types::ChecksState::Failure
            );
            assert!(app.pull_requests[0].check_runs.is_empty());
        });
    }

    #[test]
    fn handle_pr_list_refresh_result_keeps_running_checks_for_the_same_head() {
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
            let mut cached = local_pr();
            cached.number = 1;
            cached.head_oid = "same-head".to_string();
            cached.checks_state = crate::types::ChecksState::Pending;
            cached.check_runs = vec![crate::types::CheckRun {
                name: "ci".to_string(),
                state: crate::types::ChecksState::Pending,
                status: String::new(),
                details_url: String::new(),
                conclusion: String::new(),
                started_at: Some("2026-07-16T10:01:00Z".to_string()),
                completed_at: None,
                output_summary: String::new(),
            }];
            app.pull_requests = vec![cached];

            let mut refreshed = local_pr();
            refreshed.number = 1;
            refreshed.head_oid = "same-head".to_string();
            refreshed.checks_state = crate::types::ChecksState::Failure;

            app.handle_pr_list_refresh_result(vec![refreshed]);

            assert_eq!(
                app.pull_requests[0].checks_state,
                crate::types::ChecksState::Pending
            );
            assert_eq!(app.pull_requests[0].check_runs.len(), 1);
        });
    }

    #[test]
    fn handle_pr_list_refresh_result_keeps_a_failure_while_other_checks_run() {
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
            let run = |name: &str, state| crate::types::CheckRun {
                name: name.to_string(),
                state,
                status: String::new(),
                details_url: String::new(),
                conclusion: String::new(),
                started_at: None,
                completed_at: None,
                output_summary: String::new(),
            };
            let mut cached = local_pr();
            cached.number = 1;
            cached.head_oid = "same-head".to_string();
            cached.checks_state = crate::types::ChecksState::Failure;
            cached.check_runs = vec![
                run("lint", crate::types::ChecksState::Failure),
                run("test", crate::types::ChecksState::Pending),
            ];
            app.pull_requests = vec![cached];

            let mut refreshed = local_pr();
            refreshed.number = 1;
            refreshed.head_oid = "same-head".to_string();
            refreshed.checks_state = crate::types::ChecksState::Pending;

            app.handle_pr_list_refresh_result(vec![refreshed]);

            assert_eq!(
                app.pull_requests[0].checks_state,
                crate::types::ChecksState::Failure
            );
            assert_eq!(app.pull_requests[0].check_runs.len(), 2);
        });
    }

    #[test]
    fn handle_pr_list_refresh_result_keeps_failed_check_details_for_the_same_head() {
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
            let mut cached = local_pr();
            cached.number = 1;
            cached.head_oid = "same-head".to_string();
            cached.checks_state = crate::types::ChecksState::Failure;
            cached.check_runs = vec![crate::types::CheckRun {
                name: "failed ci".to_string(),
                state: crate::types::ChecksState::Failure,
                status: String::new(),
                details_url: String::new(),
                conclusion: "FAILURE".to_string(),
                started_at: None,
                completed_at: None,
                output_summary: String::new(),
            }];
            app.pull_requests = vec![cached];

            let mut refreshed = local_pr();
            refreshed.number = 1;
            refreshed.head_oid = "same-head".to_string();
            refreshed.checks_state = crate::types::ChecksState::Failure;

            app.handle_pr_list_refresh_result(vec![refreshed]);

            assert_eq!(app.pull_requests[0].check_runs.len(), 1);
            assert_eq!(app.pull_requests[0].check_runs[0].name, "failed ci");
        });
    }

    #[test]
    fn handle_pr_list_refresh_result_accepts_failure_over_cached_cancelled_success() {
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
            let mut cached = local_pr();
            cached.number = 1;
            cached.head_oid = "same-head".to_string();
            cached.checks_state = crate::types::ChecksState::Success;
            cached.check_runs = vec![crate::types::CheckRun {
                name: "cancelled ci".to_string(),
                state: crate::types::ChecksState::Success,
                status: String::new(),
                details_url: String::new(),
                conclusion: "CANCELLED".to_string(),
                started_at: None,
                completed_at: None,
                output_summary: String::new(),
            }];
            app.pull_requests = vec![cached];

            let mut refreshed = local_pr();
            refreshed.number = 1;
            refreshed.head_oid = "same-head".to_string();
            refreshed.checks_state = crate::types::ChecksState::Failure;

            app.handle_pr_list_refresh_result(vec![refreshed]);

            assert_eq!(
                app.pull_requests[0].checks_state,
                crate::types::ChecksState::Failure
            );
            assert!(app.pull_requests[0].check_runs.is_empty());
        });
    }

    #[test]
    fn handle_pr_list_refresh_result_accepts_an_empty_description() {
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
            let mut cached = local_pr();
            cached.number = 1;
            cached.checks_state = crate::types::ChecksState::Success;
            cached.check_runs = vec![crate::types::CheckRun {
                name: "ci".to_string(),
                state: crate::types::ChecksState::Success,
                status: String::new(),
                details_url: "https://example.com/ci".to_string(),
                conclusion: "SUCCESS".to_string(),
                started_at: None,
                completed_at: None,
                output_summary: String::new(),
            }];
            cached.reviewers = vec![crate::types::ReviewerInfo {
                login: "reviewer".to_string(),
                state: crate::types::ReviewerState::Approved,
                is_bot: false,
                is_team: false,
            }];
            cached.head_ref_name = "feature/cached".to_string();
            cached.base_ref_name = "main".to_string();
            cached.body = "cached body".to_string();
            cached.directly_requested = true;
            cached.conflicting = true;
            app.pull_requests = vec![cached];

            let mut refreshed = local_pr();
            refreshed.number = 1;
            refreshed.title = "fresh title".to_string();
            refreshed.checks_state = crate::types::ChecksState::Unknown;
            refreshed.check_runs = Vec::new();
            refreshed.reviewers = Vec::new();
            refreshed.head_ref_name = String::new();
            refreshed.base_ref_name = String::new();
            refreshed.body = String::new();
            refreshed.directly_requested = false;
            refreshed.conflicting = false;

            app.handle_pr_list_refresh_result(vec![refreshed]);

            let pr = &app.pull_requests[0];
            assert_eq!(pr.title, "fresh title");
            assert_eq!(pr.checks_state, crate::types::ChecksState::Unknown);
            assert!(pr.check_runs.is_empty());
            assert!(pr.reviewers.is_empty());
            assert!(pr.head_ref_name.is_empty());
            assert!(pr.base_ref_name.is_empty());
            assert!(pr.body.is_empty());
            assert!(!pr.directly_requested);
            assert!(!pr.conflicting);
        });
    }

    #[test]
    fn handle_lightweight_pr_refresh_keeps_cached_check_details_for_the_same_head() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        let mut cached = local_pr();
        cached.number = 1;
        cached.head_oid = "same-head".to_string();
        cached.checks_state = crate::types::ChecksState::Success;
        cached.status_hydrated = true;
        cached.check_runs = vec![crate::types::CheckRun {
            name: "ci".to_string(),
            state: crate::types::ChecksState::Success,
            status: String::new(),
            details_url: "https://example.com/ci".to_string(),
            conclusion: "SUCCESS".to_string(),
            started_at: None,
            completed_at: None,
            output_summary: String::new(),
        }];
        cached.conflicting = true;
        cached.review_decision = Some("APPROVED".to_string());
        cached.merge_state_status = Some("BEHIND".to_string());
        cached.required_approving_review_count = 2;
        cached.requires_code_owner_reviews = true;
        app.pull_requests = vec![cached];

        let mut refreshed = local_pr();
        refreshed.number = 1;
        refreshed.head_oid = "same-head".to_string();
        refreshed.conflicting = false;
        refreshed.review_decision = Some("CHANGES_REQUESTED".to_string());
        refreshed.merge_state_status = Some("DIRTY".to_string());
        refreshed.required_approving_review_count = 3;
        refreshed.requires_code_owner_reviews = false;

        app.handle_pr_list_refresh_result(vec![refreshed]);

        let pr = &app.pull_requests[0];
        assert_eq!(pr.checks_state, crate::types::ChecksState::Success);
        assert!(pr.status_hydrated);
        assert_eq!(pr.check_runs.len(), 1);
        assert!(!pr.conflicting);
        assert_eq!(pr.review_decision.as_deref(), Some("CHANGES_REQUESTED"));
        assert_eq!(pr.merge_state_status.as_deref(), Some("DIRTY"));
        assert_eq!(pr.required_approving_review_count, 3);
        assert!(!pr.requires_code_owner_reviews);
    }

    #[test]
    fn handle_pr_list_refresh_clears_cached_review_when_list_reports_no_review() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        let mut cached = local_pr();
        cached.number = 1;
        cached.head_oid = "same-head".to_string();
        cached.conflicting = true;
        cached.review_decision = Some("APPROVED".to_string());
        cached.merge_state_status = Some("BEHIND".to_string());
        app.pull_requests = vec![cached];

        let mut refreshed = local_pr();
        refreshed.number = 1;
        refreshed.head_oid = "same-head".to_string();

        app.handle_pr_list_refresh_result(vec![refreshed]);

        let pr = &app.pull_requests[0];
        assert!(!pr.conflicting);
        assert_eq!(pr.review_decision, None);
        assert_eq!(pr.merge_state_status, None);
    }

    #[test]
    fn handle_pr_list_refresh_keeps_conflict_and_review_while_merge_state_is_unknown() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        let mut cached = local_pr();
        cached.number = 1;
        cached.head_oid = "same-head".to_string();
        cached.conflicting = true;
        cached.review_decision = Some("CHANGES_REQUESTED".to_string());
        cached.merge_state_status = Some("DIRTY".to_string());
        app.pull_requests = vec![cached];

        let mut refreshed = local_pr();
        refreshed.number = 1;
        refreshed.head_oid = "same-head".to_string();
        refreshed.review_decision = None;
        refreshed.merge_state_status = Some("UNKNOWN".to_string());

        app.handle_pr_list_refresh_result(vec![refreshed]);

        let pr = &app.pull_requests[0];
        assert!(pr.conflicting);
        assert_eq!(pr.review_decision.as_deref(), Some("CHANGES_REQUESTED"));
    }

    #[test]
    fn handle_pr_list_refresh_result_accepts_an_empty_description_after_head_change() {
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
            let mut cached = local_pr();
            cached.number = 1;
            cached.head_oid = "old-head".to_string();
            cached.updated_at = "2026-07-16T10:00:00Z".to_string();
            cached.body = "old body".to_string();
            cached.unresolved_review_thread_count = 3;
            app.pull_requests = vec![cached];

            let mut refreshed = local_pr();
            refreshed.number = 1;
            refreshed.head_oid = "new-head".to_string();
            refreshed.updated_at = "2026-07-16T10:01:00Z".to_string();

            app.handle_pr_list_refresh_result(vec![refreshed]);

            assert!(app.pull_requests[0].body.is_empty());
            assert_eq!(app.pull_requests[0].unresolved_review_thread_count, 3);
            assert!(!app.pull_requests[0].unresolved_threads_hydrated);
        });
    }

    #[test]
    fn handle_pr_list_refresh_result_keeps_hydrated_unresolved_threads_for_same_revision() {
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
            let mut cached = local_pr();
            cached.number = 1;
            cached.head_oid = "same-head".to_string();
            cached.updated_at = "2026-07-16T10:00:00Z".to_string();
            cached.unresolved_review_thread_count = 1;
            cached.unresolved_threads_hydrated = true;
            app.pull_requests = vec![cached];

            let mut refreshed = local_pr();
            refreshed.number = 1;
            refreshed.head_oid = "same-head".to_string();
            refreshed.updated_at = "2026-07-16T10:00:00Z".to_string();

            app.handle_pr_list_refresh_result(vec![refreshed]);

            assert_eq!(app.pull_requests[0].unresolved_review_thread_count, 1);
            assert!(app.pull_requests[0].unresolved_threads_hydrated);
        });
    }

    #[test]
    fn pr_list_refresh_preserves_unresolved_count_until_details_arrive() {
        for (head, updated_at, hydrated) in [
            ("head", "before", true),
            ("head", "after", false),
            ("different-head", "after", false),
        ] {
            let mut app = refresh_test_app();
            let mut cached = local_pr();
            cached.head_oid = "head".into();
            cached.updated_at = "before".into();
            cached.unresolved_review_thread_count = 3;
            cached.unresolved_threads_hydrated = true;
            let mut refreshed = cached.clone();
            refreshed.head_oid = head.into();
            refreshed.updated_at = updated_at.into();
            refreshed.unresolved_review_thread_count = 0;
            refreshed.unresolved_threads_hydrated = false;
            app.pull_requests = vec![cached];

            app.handle_pr_list_refresh_result(vec![refreshed.clone()]);
            assert_eq!(app.pull_requests[0].unresolved_review_thread_count, 3);
            assert_eq!(app.pull_requests[0].unresolved_threads_hydrated, hydrated);

            app.handle_pr_list_refresh_result(vec![refreshed.clone()]);
            assert_eq!(app.pull_requests[0].unresolved_review_thread_count, 3);
            assert_eq!(app.pull_requests[0].unresolved_threads_hydrated, hydrated);

            refreshed.unresolved_threads_hydrated = true;
            app.handle_pr_list_refresh_result(vec![refreshed]);
            assert_eq!(app.pull_requests[0].unresolved_review_thread_count, 0);
            assert!(app.pull_requests[0].unresolved_threads_hydrated);
        }
    }

    #[test]
    fn pr_list_refresh_does_not_preserve_unresolved_count_from_another_repo() {
        let mut app = refresh_test_app();
        let mut cached = local_pr();
        cached.unresolved_review_thread_count = 3;
        cached.unresolved_threads_hydrated = true;
        let mut refreshed = cached.clone();
        refreshed.repo = "another-repo".into();
        refreshed.unresolved_review_thread_count = 0;
        refreshed.unresolved_threads_hydrated = false;
        app.pull_requests = vec![cached];

        app.handle_pr_list_refresh_result(vec![refreshed]);

        assert_eq!(app.pull_requests[0].unresolved_review_thread_count, 0);
        assert!(!app.pull_requests[0].unresolved_threads_hydrated);
    }

    #[test]
    fn handle_merge_success_removes_pr_when_auto_merge_falls_back_to_merge() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        let mut pr = local_pr();
        pr.number = 1;
        app.pull_requests = vec![pr];

        let (message, _) = app.handle_merge_success(super::run_tasks::MergeTaskResult {
            key: ("owner".to_string(), "repo".to_string(), 1),
            outcome: super::run_tasks::MergeTaskOutcome::MergedInsteadOfAuto,
            stack_sync: super::run_tasks::StackSyncOutcome::NotNeeded,
            post_merge_warning: None,
        });

        assert_eq!(message, "PR was ready — merged!");
        assert!(app.pull_requests.is_empty());
    }

    #[test]
    fn merge_result_targets_pr_identity_after_list_reorder() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        let mut first = local_pr();
        first.number = 1;
        let mut second = local_pr();
        second.number = 2;
        app.pull_requests = vec![second, first];

        app.handle_merge_success(super::run_tasks::MergeTaskResult {
            key: ("owner".to_string(), "repo".to_string(), 1),
            outcome: super::run_tasks::MergeTaskOutcome::Merged,
            stack_sync: super::run_tasks::StackSyncOutcome::NotNeeded,
            post_merge_warning: None,
        });

        assert_eq!(app.pull_requests.len(), 1);
        assert_eq!(app.pull_requests[0].number, 2);
    }

    fn stacked_pr(number: u64, stack_number: u64, stack_position: u64) -> PullRequest {
        let mut pr = local_pr();
        pr.number = number;
        pr.stack_number = Some(stack_number);
        pr.stack_position = Some(stack_position);
        pr
    }

    /// The async merge API merges the chosen PR and everything below it in one
    /// go, so the members below have to leave the list together with the
    /// target. The below member sits at a *smaller* index than the target on
    /// purpose: removing it first would shift the target's index onto an
    /// unrelated PR.
    #[test]
    fn merged_stack_pr_removes_the_members_below_it() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        let mut unrelated = local_pr();
        unrelated.number = 99;
        app.pull_requests = vec![
            stacked_pr(11, 100, 1),
            unrelated,
            stacked_pr(13, 100, 3),
            stacked_pr(12, 100, 2),
        ];

        let (message, _) = app.handle_merge_success(super::run_tasks::MergeTaskResult {
            key: ("owner".to_string(), "repo".to_string(), 13),
            outcome: super::run_tasks::MergeTaskOutcome::Merged,
            stack_sync: super::run_tasks::StackSyncOutcome::NotNeeded,
            post_merge_warning: None,
        });

        assert_eq!(message, "PR merged!");
        assert_eq!(app.pull_requests.len(), 1);
        assert_eq!(app.pull_requests[0].number, 99);
    }

    #[test]
    fn merged_stack_pr_with_open_prs_above_points_at_stack_sync() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        app.pull_requests = vec![
            stacked_pr(11, 100, 1),
            stacked_pr(12, 100, 2),
            stacked_pr(13, 100, 3),
        ];

        let (message, ticks) = app.handle_merge_success(super::run_tasks::MergeTaskResult {
            key: ("owner".to_string(), "repo".to_string(), 11),
            outcome: super::run_tasks::MergeTaskOutcome::Merged,
            stack_sync: super::run_tasks::StackSyncOutcome::NotNeeded,
            post_merge_warning: None,
        });

        assert_eq!(
            message,
            "PR merged! 2 stacked PR(s) still open — run `gh stack sync` to rebase"
        );
        assert!(ticks > 40);
        assert_eq!(app.pull_requests.len(), 2);
        assert_eq!(app.pull_requests[0].number, 12);
    }

    #[test]
    fn merged_stack_pr_reports_automatic_stack_sync_success() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        app.pull_requests = vec![stacked_pr(11, 100, 1), stacked_pr(12, 100, 2)];

        let (message, _) = app.handle_merge_success(super::run_tasks::MergeTaskResult {
            key: ("owner".to_string(), "repo".to_string(), 11),
            outcome: super::run_tasks::MergeTaskOutcome::Merged,
            stack_sync: super::run_tasks::StackSyncOutcome::Succeeded,
            post_merge_warning: None,
        });

        assert_eq!(message, "PR merged! Stack synced automatically");
    }

    #[test]
    fn merged_stack_pr_keeps_merge_success_when_automatic_stack_sync_fails() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        app.pull_requests = vec![stacked_pr(11, 100, 1), stacked_pr(12, 100, 2)];

        let (message, _) = app.handle_merge_success(super::run_tasks::MergeTaskResult {
            key: ("owner".to_string(), "repo".to_string(), 11),
            outcome: super::run_tasks::MergeTaskOutcome::Merged,
            stack_sync: super::run_tasks::StackSyncOutcome::Failed("conflict".to_string()),
            post_merge_warning: None,
        });

        assert_eq!(
            message,
            "PR merged, but automatic stack sync failed: conflict"
        );
    }

    #[test]
    fn merged_stack_pr_reports_comment_failure_after_automatic_sync() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        app.pull_requests = vec![stacked_pr(11, 100, 1), stacked_pr(12, 100, 2)];

        let (message, _) = app.handle_merge_success(super::run_tasks::MergeTaskResult {
            key: ("owner".to_string(), "repo".to_string(), 11),
            outcome: super::run_tasks::MergeTaskOutcome::Merged,
            stack_sync: super::run_tasks::StackSyncOutcome::Succeeded,
            post_merge_warning: Some("comment failed to post: HTTP 502".to_string()),
        });

        assert_eq!(
            message,
            "PR merged! Stack synced automatically; comment failed to post: HTTP 502"
        );
    }

    /// Legacy base-chained PRs are not part of an official stack, so
    /// `gh stack sync` cannot help them — the message must not suggest it.
    #[test]
    fn merged_legacy_parent_warns_about_dependent_prs_without_stack_sync() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        let mut parent = local_pr();
        parent.number = 1;
        parent.head_ref_name = "parent-branch".to_string();
        let mut child = local_pr();
        child.number = 2;
        child.base_ref_name = "parent-branch".to_string();
        app.pull_requests = vec![parent, child];

        let (message, _) = app.handle_merge_success(super::run_tasks::MergeTaskResult {
            key: ("owner".to_string(), "repo".to_string(), 1),
            outcome: super::run_tasks::MergeTaskOutcome::Merged,
            stack_sync: super::run_tasks::StackSyncOutcome::NotNeeded,
            post_merge_warning: None,
        });

        assert_eq!(
            message,
            "PR merged! 1 dependent PR(s) still open — they need a rebase"
        );
        assert_eq!(app.pull_requests.len(), 1);
        assert_eq!(app.pull_requests[0].number, 2);
    }

    /// The popup suppresses the stranded-PRs warning for merge commits, so
    /// the post-merge flash has to stay consistent and not demand a sync.
    #[test]
    fn merged_stack_pr_skips_the_sync_hint_for_merge_commits() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        app.merge_state.method = crate::types::MergeMethod::Merge;
        app.pull_requests = vec![stacked_pr(11, 100, 1), stacked_pr(12, 100, 2)];

        let (message, ticks) = app.handle_merge_success(super::run_tasks::MergeTaskResult {
            key: ("owner".to_string(), "repo".to_string(), 11),
            outcome: super::run_tasks::MergeTaskOutcome::Merged,
            stack_sync: super::run_tasks::StackSyncOutcome::NotNeeded,
            post_merge_warning: None,
        });

        assert_eq!(message, "PR merged!");
        assert_eq!(ticks, 40);
    }

    /// The auto-merge fallback runs the async merge API, which merges the
    /// target and every official-stack member below it in one shot.
    #[test]
    fn auto_merge_fallback_removes_official_stack_members_below() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        app.pull_requests = vec![
            stacked_pr(11, 100, 1),
            stacked_pr(12, 100, 2),
            stacked_pr(13, 100, 3),
            stacked_pr(14, 100, 4),
        ];

        let (message, _) = app.handle_merge_success(super::run_tasks::MergeTaskResult {
            key: ("owner".to_string(), "repo".to_string(), 13),
            outcome: super::run_tasks::MergeTaskOutcome::MergedInsteadOfAuto,
            stack_sync: super::run_tasks::StackSyncOutcome::NotNeeded,
            post_merge_warning: None,
        });

        assert_eq!(
            message,
            "PR was ready — merged! 1 stacked PR(s) still open — run `gh stack sync` to rebase"
        );
        assert_eq!(app.pull_requests.len(), 1);
        assert_eq!(app.pull_requests[0].number, 14);
    }

    #[test]
    fn auto_merge_enabled_marks_the_pr_and_eligible_members_below_without_touching_the_list() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        let mut draft_below = stacked_pr(10, 100, 1);
        draft_below.draft = true;
        app.pull_requests = vec![
            draft_below,
            stacked_pr(11, 100, 2),
            stacked_pr(12, 100, 3),
            stacked_pr(13, 100, 4),
        ];

        let (message, ticks) = app.handle_merge_success(super::run_tasks::MergeTaskResult {
            key: ("owner".to_string(), "repo".to_string(), 12),
            outcome: super::run_tasks::MergeTaskOutcome::AutoMergeEnabled,
            stack_sync: super::run_tasks::StackSyncOutcome::NotNeeded,
            post_merge_warning: None,
        });

        assert_eq!(message, "Auto Merge enabled!");
        assert_eq!(ticks, 40);
        assert_eq!(app.pull_requests.len(), 4);
        assert!(!app.pull_requests[0].auto_merge_enabled);
        assert!(app.pull_requests[1].auto_merge_enabled);
        assert!(app.pull_requests[2].auto_merge_enabled);
        assert!(!app.pull_requests[3].auto_merge_enabled);
    }

    #[test]
    fn auto_merge_disabled_marks_the_pr_without_touching_the_list() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        let mut pr = stacked_pr(11, 100, 1);
        pr.auto_merge_enabled = true;
        let mut above = stacked_pr(12, 100, 2);
        above.auto_merge_enabled = true;
        app.pull_requests = vec![pr, above];

        let (message, ticks) = app.handle_merge_success(super::run_tasks::MergeTaskResult {
            key: ("owner".to_string(), "repo".to_string(), 11),
            outcome: super::run_tasks::MergeTaskOutcome::AutoMergeDisabled { stack_top_pr: None },
            stack_sync: super::run_tasks::StackSyncOutcome::NotNeeded,
            post_merge_warning: None,
        });

        assert_eq!(message, "Auto Merge disabled!");
        assert_eq!(ticks, 40);
        assert_eq!(app.pull_requests.len(), 2);
        assert!(!app.pull_requests[0].auto_merge_enabled);
        assert!(app.pull_requests[1].auto_merge_enabled);
    }

    #[test]
    fn stack_auto_merge_disabled_clears_covering_top_pr_and_members_below() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        let mut bottom = stacked_pr(11, 100, 1);
        bottom.auto_merge_enabled = true;
        let mut middle = stacked_pr(12, 100, 2);
        middle.auto_merge_enabled = true;
        let mut top = stacked_pr(13, 100, 3);
        top.auto_merge_enabled = true;
        app.pull_requests = vec![bottom, middle, top];

        let (message, ticks) = app.handle_merge_success(super::run_tasks::MergeTaskResult {
            key: ("owner".to_string(), "repo".to_string(), 11),
            outcome: super::run_tasks::MergeTaskOutcome::AutoMergeDisabled {
                stack_top_pr: Some(12),
            },
            stack_sync: super::run_tasks::StackSyncOutcome::NotNeeded,
            post_merge_warning: None,
        });

        assert_eq!(message, "Auto Merge disabled!");
        assert_eq!(ticks, 40);
        assert!(!app.pull_requests[0].auto_merge_enabled);
        assert!(!app.pull_requests[1].auto_merge_enabled);
        assert!(app.pull_requests[2].auto_merge_enabled);
    }

    #[test]
    fn merged_plain_pr_keeps_the_short_flash() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        let mut pr = local_pr();
        pr.number = 1;
        app.pull_requests = vec![pr];

        let (message, ticks) = app.handle_merge_success(super::run_tasks::MergeTaskResult {
            key: ("owner".to_string(), "repo".to_string(), 1),
            outcome: super::run_tasks::MergeTaskOutcome::Merged,
            stack_sync: super::run_tasks::StackSyncOutcome::NotNeeded,
            post_merge_warning: None,
        });

        assert_eq!(message, "PR merged!");
        assert_eq!(ticks, 40);
        assert!(app.pull_requests.is_empty());
    }

    #[test]
    fn merged_muted_pr_stays_hidden_if_refresh_still_returns_it() {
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
            let mut muted = local_pr();
            muted.number = 1;
            let mut visible = local_pr();
            visible.number = 2;
            app.pull_requests = vec![muted.clone(), visible.clone()];
            app.muted_prs.insert(1);
            app.hide_muted = true;

            app.handle_merge_success(super::run_tasks::MergeTaskResult {
                key: ("owner".to_string(), "repo".to_string(), 1),
                outcome: super::run_tasks::MergeTaskOutcome::Merged,
                stack_sync: super::run_tasks::StackSyncOutcome::NotNeeded,
                post_merge_warning: None,
            });
            app.handle_pr_list_refresh_result(vec![muted, visible]);

            let visible = app.visible_prs();
            assert_eq!(visible.as_ref(), &vec![0]);
            assert_eq!(app.pull_requests.len(), 1);
            assert_eq!(app.pull_requests[visible[0]].number, 2);
        });
    }

    /// A background refresh lands every few seconds and can reorder the list.
    /// The cursor has to stay on the PR it was on, or moving through the list
    /// looks like the keys are being ignored.
    #[test]
    fn handle_pr_list_refresh_result_keeps_the_list_cursor_on_the_same_pr() {
        let mut app = refresh_test_app();
        app.pull_requests = numbered_prs(&[1, 2, 3]);
        app.selected_index = 1;

        app.handle_pr_list_refresh_result(numbered_prs(&[3, 1, 2]));

        assert_eq!(app.pull_requests[app.selected_index].number, 2);
    }

    /// The PR under the cursor can also disappear — closed, merged, filtered
    /// out. Then there is nothing to follow and the index is all that is left.
    #[test]
    fn handle_pr_list_refresh_result_clamps_the_cursor_when_its_pr_is_gone() {
        let mut app = refresh_test_app();
        app.pull_requests = numbered_prs(&[1, 2, 3]);
        app.selected_index = 2;

        app.handle_pr_list_refresh_result(numbered_prs(&[1, 2]));

        // The stale index falls off the end, so clamping pulls it back to the
        // first visible row.
        assert_eq!(app.selected_index, 0);
    }

    /// Following by number writes an index into the whole list, while the
    /// cursor has to stay on a *visible* row — the two must not disagree while
    /// a filter is on.
    #[test]
    fn handle_pr_list_refresh_result_follows_the_cursor_within_the_visible_rows() {
        let mut app = refresh_test_app();
        app.pull_requests = numbered_prs(&[1, 2, 3]);
        app.muted_prs.insert(1);
        app.hide_muted = true;
        app.selected_index = 1;

        // PR2 moves to the front while the stale index still points at a
        // visible row, so clamping alone would leave the cursor on PR3 — only
        // following by number lands it back on PR2.
        app.handle_pr_list_refresh_result(numbered_prs(&[2, 3, 1]));

        assert_eq!(app.pull_requests[app.selected_index].number, 2);
        assert!(
            app.visible_prs().contains(&app.selected_index),
            "the cursor landed on a hidden row"
        );
    }

    #[test]
    fn pr_history_refresh_preserves_status_only_for_unchanged_prs() {
        let mut app = refresh_test_app();
        app.pr_list_scope = crate::types::PrListScope::Mine;
        let mut cached = local_pr();
        cached.updated_at = "2026-09-29T01:00:00Z".to_string();
        cached.head_oid = "head".to_string();
        cached.review_decision = Some("CHANGES_REQUESTED".to_string());
        cached.merge_state_status = Some("BLOCKED".to_string());
        cached.conflicting = true;
        cached.required_approving_review_count = 2;
        app.pull_requests = vec![cached.clone()];
        let mut fetched = cached;
        fetched.review_decision = None;
        fetched.merge_state_status = None;
        fetched.conflicting = false;
        fetched.required_approving_review_count = 0;
        let mut changed = fetched.clone();
        changed.updated_at = "2026-09-29T02:00:00Z".to_string();
        let mut prs = vec![fetched, changed];

        app.preserve_cached_pr_details(&mut prs);

        assert_eq!(prs[0].review_decision.as_deref(), Some("CHANGES_REQUESTED"));
        assert_eq!(prs[0].merge_state_status.as_deref(), Some("BLOCKED"));
        assert!(prs[0].conflicting);
        assert_eq!(prs[0].required_approving_review_count, 2);
        assert!(prs[1].review_decision.is_none());
        assert!(!prs[1].conflicting);
    }

    #[test]
    fn pr_history_refresh_preserves_mutes_outside_authored_results() {
        let mut app = refresh_test_app();
        app.pr_list_scope = crate::types::PrListScope::Mine;
        app.muted_prs.insert(1);

        app.handle_pr_list_refresh_result(numbered_prs(&[2]));

        assert!(app.muted_prs.contains(&1));
    }

    #[test]
    fn involved_refresh_keeps_muted_prs_outside_the_partial_result() {
        let mut app = refresh_test_app();
        app.pr_list_scope = crate::types::PrListScope::Involved;
        app.pull_requests = numbered_prs(&[1, 2]);
        app.muted_prs.insert(1);

        app.handle_pr_list_refresh_result(numbered_prs(&[2]));

        assert!(app.muted_prs.contains(&1));
    }

    #[test]
    fn all_open_refresh_removes_muted_prs_that_are_closed() {
        let mut app = refresh_test_app();
        app.pr_list_scope = crate::types::PrListScope::AllOpen;
        app.pull_requests = numbered_prs(&[1, 2]);
        app.muted_prs.insert(1);

        app.handle_pr_list_refresh_result(numbered_prs(&[2]));

        assert!(!app.muted_prs.contains(&1));
    }

    #[test]
    fn all_open_refresh_removes_grouped_prs_that_are_closed() {
        let mut app = refresh_test_app();
        app.pr_list_scope = crate::types::PrListScope::AllOpen;
        app.pull_requests = numbered_prs(&[1, 2]);
        app.pr_groups
            .assign(1, Some(crate::types::LATER_GROUP))
            .unwrap();

        app.handle_pr_list_refresh_result(numbered_prs(&[2]));

        assert_eq!(app.pr_groups.group_of(1), None);
    }

    #[test]
    fn involved_refresh_keeps_grouped_prs_outside_the_partial_result() {
        let mut app = refresh_test_app();
        app.pr_list_scope = crate::types::PrListScope::Involved;
        app.pull_requests = numbered_prs(&[1, 2]);
        app.pr_groups
            .assign(1, Some(crate::types::LATER_GROUP))
            .unwrap();

        app.handle_pr_list_refresh_result(numbered_prs(&[2]));

        assert_eq!(app.pr_groups.group_of(1), Some(crate::types::LATER_GROUP));
    }

    fn refresh_test_app() -> App {
        App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        })
    }

    fn numbered_pr(number: u64) -> PullRequest {
        PullRequest {
            number,
            ..local_pr()
        }
    }

    fn numbered_prs(numbers: &[u64]) -> Vec<PullRequest> {
        numbers.iter().copied().map(numbered_pr).collect()
    }

    fn block_on<T>(future: impl std::future::Future<Output = T>) -> T {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(future)
    }

    /// Whatever the refresh does to the ordering, the row the cursor lands on
    /// has to be one the list actually draws. A cursor parked on a filtered-out
    /// index is invisible: the highlight disappears and the next `j` jumps.
    #[test]
    fn handle_pr_list_refresh_result_always_leaves_the_list_cursor_on_a_drawn_row() {
        block_on(async {
            struct Case {
                name: &'static str,
                before: &'static [u64],
                cursor: usize,
                after: &'static [u64],
                muted: &'static [u64],
                drafts: &'static [u64],
            }
            let case = |name, before: &'static [u64], cursor, after: &'static [u64]| Case {
                name,
                before,
                cursor,
                after,
                muted: &[],
                drafts: &[],
            };

            let cases = [
                case("reversed", &[1, 2, 3], 1, &[3, 2, 1]),
                case("cursor pr closed", &[1, 2, 3], 1, &[1, 3]),
                case("last pr closed", &[1, 2, 3], 2, &[1, 2]),
                case("prepended", &[1, 2], 1, &[9, 1, 2]),
                case("wholly replaced", &[1, 2], 0, &[7, 8]),
                case("emptied", &[1, 2], 1, &[]),
                case("grown from empty", &[], 0, &[1, 2]),
                case("cursor index already stale", &[1, 2], 7, &[2, 1]),
                Case {
                    muted: &[2],
                    ..case("cursor pr muted away", &[1, 2, 3], 1, &[3, 2, 1])
                },
                Case {
                    muted: &[1, 2],
                    ..case("every row muted away", &[1, 2], 1, &[2, 1])
                },
                Case {
                    drafts: &[3],
                    ..case("cursor pr turned draft", &[1, 2, 3], 2, &[2, 3, 1])
                },
            ];

            for case in cases {
                let name = case.name;
                let mut app = refresh_test_app();
                app.pull_requests = numbered_prs(case.before);
                app.selected_index = case.cursor;
                for number in case.muted {
                    app.muted_prs.insert(*number);
                }
                app.hide_muted = !case.muted.is_empty();
                if !case.drafts.is_empty() {
                    app.draft_filter = DraftFilter::Open;
                }
                let mut refreshed = numbered_prs(case.after);
                for pr in &mut refreshed {
                    pr.draft = case.drafts.contains(&pr.number);
                }

                app.handle_pr_list_refresh_result(refreshed);

                let visible = app.visible_prs();
                if visible.is_empty() {
                    assert_eq!(app.selected_index, 0, "{name}: no fallback row");
                } else {
                    assert!(
                        visible.contains(&app.selected_index),
                        "{name}: cursor at {} is not a drawn row ({visible:?})",
                        app.selected_index
                    );
                    assert!(
                        app.pull_requests.get(app.selected_index).is_some(),
                        "{name}: cursor points past the list"
                    );
                }
            }
        });
    }

    /// While the review screen is open the screen and the cursor are two names
    /// for one PR: the draft and close actions read `selected_index` even
    /// though the popup that offered them validated `Screen::Review(idx)`.
    #[test]
    fn handle_pr_list_refresh_result_keeps_screen_and_cursor_on_one_pr_across_reorderings() {
        block_on(async {
            for after in [
                vec![10, 20, 30],
                vec![30, 20, 10],
                vec![20, 30, 10],
                vec![40, 10, 20, 30],
                vec![20, 30],
            ] {
                let mut app = refresh_test_app();
                app.pull_requests = numbered_prs(&[10, 20, 30]);
                app.selected_index = 1;
                app.screen = Screen::Review(1);

                app.handle_pr_list_refresh_result(numbered_prs(&after));

                let Screen::Review(reviewing) = app.screen else {
                    panic!("{after:?}: left the review screen");
                };
                assert_eq!(
                    app.pull_requests[reviewing].number, 20,
                    "{after:?}: the review screen moved to another PR"
                );
                assert_eq!(
                    app.selected_index, reviewing,
                    "{after:?}: the cursor and the review screen disagree"
                );
            }
        });
    }

    /// The marks are held by PR number too, and the cursor moving must not
    /// renumber them: a bulk action reads `marked_prs` as indices.
    #[test]
    fn handle_pr_list_refresh_result_follows_marks_and_cursor_independently() {
        block_on(async {
            let mut app = refresh_test_app();
            app.pull_requests = numbered_prs(&[1, 2, 3, 4]);
            app.selected_index = 3;
            app.marked_prs = [0, 2].into_iter().collect();

            app.handle_pr_list_refresh_result(numbered_prs(&[4, 3, 2, 1]));

            assert_eq!(app.pull_requests[app.selected_index].number, 4);
            let mut marked: Vec<u64> = app
                .marked_prs
                .iter()
                .map(|&i| app.pull_requests[i].number)
                .collect();
            marked.sort_unstable();
            assert_eq!(marked, vec![1, 3]);
        });
    }

    /// A mark on a PR the refresh drops has to go, not slide onto whichever PR
    /// inherited its index.
    #[test]
    fn handle_pr_list_refresh_result_drops_marks_for_prs_that_are_gone() {
        block_on(async {
            let mut app = refresh_test_app();
            app.pull_requests = numbered_prs(&[1, 2, 3]);
            app.selected_index = 0;
            app.marked_prs = [1].into_iter().collect();

            app.handle_pr_list_refresh_result(numbered_prs(&[3, 1]));

            assert!(app.marked_prs.is_empty(), "a dropped mark survived");
            assert_eq!(app.pull_requests[app.selected_index].number, 1);
        });
    }

    /// Following by number must not resurrect a row the filters hide: the
    /// cursor tracks the PR only as far as the visible rows allow.
    #[test]
    fn handle_pr_list_refresh_result_gives_up_following_a_pr_that_became_hidden() {
        block_on(async {
            let mut app = refresh_test_app();
            app.pull_requests = numbered_prs(&[1, 2, 3]);
            app.selected_index = 1;
            app.draft_filter = DraftFilter::Open;

            let mut refreshed = numbered_prs(&[3, 2, 1]);
            refreshed[1].draft = true;

            app.handle_pr_list_refresh_result(refreshed);

            let visible = app.visible_prs();
            assert!(
                visible.contains(&app.selected_index),
                "the cursor stayed on the now-hidden draft"
            );
            assert_ne!(app.pull_requests[app.selected_index].number, 2);
        });
    }

    /// The cursor follows the PR, not the row: the same number appearing at a
    /// different index is still the PR the user was looking at, even when the
    /// old index happens to be occupied by something else.
    #[test]
    fn handle_pr_list_refresh_result_follows_the_cursor_past_an_insertion() {
        block_on(async {
            let mut app = refresh_test_app();
            app.pull_requests = numbered_prs(&[1, 2, 3]);
            app.selected_index = 0;

            app.handle_pr_list_refresh_result(numbered_prs(&[9, 8, 1, 2, 3]));

            assert_eq!(app.pull_requests[app.selected_index].number, 1);
        });
    }

    /// A refresh that lands while the reviewed PR is gone drops to the list —
    /// and must not leave the cursor pointing past the end of the new list.
    #[test]
    fn handle_pr_list_refresh_result_recovers_when_the_reviewed_pr_disappears() {
        block_on(async {
            let mut app = refresh_test_app();
            app.pull_requests = numbered_prs(&[1, 2, 3]);
            app.selected_index = 2;
            textarea_set(&mut app.search.text, "1");
            app.suspend_list_search();
            app.screen = Screen::Review(2);
            app.diff_filter_popup = true;
            app.diff_filter_popup_index = 2;
            textarea_set(&mut app.search.text, "src/lib.rs");

            app.handle_pr_list_refresh_result(numbered_prs(&[1]));

            assert!(matches!(app.screen, Screen::List), "stayed on a dead PR");
            assert_eq!(app.pull_requests[app.selected_index].number, 1);
            assert_eq!(app.search.query(), "1");
            assert!(!app.diff_filter_popup);
            assert_eq!(app.diff_filter_popup_index, 0);
        });
    }

    #[test]
    fn closing_the_reviewed_pr_restores_list_search() {
        let mut app = refresh_test_app();
        app.pull_requests = numbered_prs(&[1, 2]);
        textarea_set(&mut app.search.text, "2");
        app.suspend_list_search();
        app.screen = Screen::Review(0);
        app.diff_filter_popup = true;
        app.diff_filter_popup_index = 2;
        app.file_list_view_mode = FileListViewMode::Categories;
        textarea_set(&mut app.search.text, "src/lib.rs");

        let pr = &app.pull_requests[0];
        app.handle_close_pr_success(&(pr.owner.clone(), pr.repo.clone(), pr.number));

        assert!(matches!(app.screen, Screen::List));
        assert_eq!(app.search.query(), "2");
        assert_eq!(app.visible_prs().as_ref(), &vec![0]);
        assert!(!app.diff_filter_popup);
        assert_eq!(app.diff_filter_popup_index, 0);
        assert_eq!(app.file_list_view_mode, FileListViewMode::Categories);
    }

    /// Closing a PR above the reviewed one renumbers the review screen. The
    /// cursor has to move with it: the draft and merge popups are shared
    /// between the screens, and one reads the cursor while the other reads the
    /// review index — a disagreement aims them at different PRs.
    #[test]
    fn closing_a_pr_keeps_the_cursor_with_the_review_screen() {
        let mut app = refresh_test_app();
        app.pull_requests = numbered_prs(&[10, 20, 30]);
        app.selected_index = 1;
        app.screen = Screen::Review(1);

        let pr = &app.pull_requests[0];
        app.handle_close_pr_success(&(pr.owner.clone(), pr.repo.clone(), pr.number));

        let Screen::Review(reviewing) = app.screen else {
            panic!("left the review screen");
        };
        assert_eq!(app.pull_requests[reviewing].number, 20);
        assert_eq!(app.selected_index, reviewing);
    }

    #[test]
    fn removing_reviewed_pr_clears_review_overlays_and_active_review_session() {
        let mut app = refresh_test_app();
        app.pull_requests = numbered_prs(&[1, 2]);
        app.screen = Screen::Review(0);
        app.selected_index = 0;
        app.review.reviewing = true;
        app.comment_editing = true;
        app.submit_state.open = true;
        app.review_summary_open = true;
        app.ci_popup.open = true;
        app.code_nav.url_selector_open = true;
        app.code_nav.url_selector_searching = true;
        app.leave_review_confirm = Some(LeaveReview::Screen);

        app.handle_pr_list_refresh_result(numbered_prs(&[2]));

        assert!(matches!(app.screen, Screen::List));
        assert!(!app.review.reviewing);
        assert!(!app.comment_editing);
        assert!(!app.submit_state.open);
        assert!(!app.review_summary_open);
        assert!(!app.ci_popup.open);
        assert!(!app.code_nav.url_selector_open);
        assert!(!app.code_nav.url_selector_searching);
        assert!(app.leave_review_confirm.is_none());
        assert_eq!(app.active_overlay(), None);
    }
}
