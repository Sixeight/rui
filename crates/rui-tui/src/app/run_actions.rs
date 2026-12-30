use super::run_tasks::BgTasks;
use super::*;

fn should_sync_stack_after_merge(
    stack_number: Option<u64>,
    dependents_above: usize,
    method: MergeMethod,
) -> bool {
    stack_number.is_some()
        && dependents_above > 0
        && matches!(method, MergeMethod::Squash | MergeMethod::Rebase)
}

impl App {
    pub(super) fn merge_target_pr_index(&self) -> Option<usize> {
        match self.screen {
            Screen::Review(idx) => Some(idx),
            Screen::List => Some(self.selected_index),
        }
    }

    fn deferred_diff_action(
        &self,
        action: &PendingAction,
    ) -> Option<super::run_tasks::DeferredDiffAction> {
        let (index, local_checkout, force_full_fetch) = match action {
            PendingAction::FetchDiff(index) => (*index, false, false),
            PendingAction::FetchDiffAndLocalCheckout(index) => (*index, true, false),
            PendingAction::RefreshDiff(index) => (*index, false, true),
            _ => return None,
        };
        let pr = self.pull_requests.get(index)?;
        Some(super::run_tasks::DeferredDiffAction {
            key: (pr.owner.clone(), pr.repo.clone(), pr.number),
            local_checkout,
            force_full_fetch,
        })
    }

    pub(super) fn release_deferred_diff_action(&mut self, bg_tasks: &mut BgTasks) {
        if self.pending_action.is_some()
            || self.active_operation.is_some()
            || self.blocking_operation().is_some()
            || bg_tasks.diff.is_some()
        {
            return;
        }
        let Some(deferred) = bg_tasks.deferred_diff.take() else {
            return;
        };
        if !self.is_current_pr(&deferred.key) {
            return;
        }
        let Some(index) = self.pull_requests.iter().position(|pr| {
            pr.owner == deferred.key.0 && pr.repo == deferred.key.1 && pr.number == deferred.key.2
        }) else {
            return;
        };
        self.pending_action = Some(if deferred.force_full_fetch {
            PendingAction::RefreshDiff(index)
        } else if deferred.local_checkout {
            PendingAction::FetchDiffAndLocalCheckout(index)
        } else {
            PendingAction::FetchDiff(index)
        });
    }

    pub(super) fn build_merge_action(
        &self,
        index: usize,
        operation: super::key_list::MergeOperation,
    ) -> Option<PendingAction> {
        if operation == super::key_list::MergeOperation::PostComment {
            return Some(PendingAction::PostMergeComment);
        }
        let pr = self.pull_requests.get(index)?;
        let stack_sync_pr = crate::types::stack_next_open_member_above(index, &self.pull_requests)
            .map(|above| {
                let dependent = &self.pull_requests[above];
                (dependent.number, dependent.head_ref_name.clone())
            });
        let request = MergeRequest {
            key: (pr.owner.clone(), pr.repo.clone(), pr.number),
            method: self.merge_state.method,
            comment: textarea_text(&self.merge_state.body),
            stack_number: pr.stack_number,
            stack_dependents: crate::types::stack_dependents_above_count(
                index,
                &self.pull_requests,
            ),
            head_ref_name: pr.head_ref_name.clone(),
            stack_sync_pr,
        };
        Some(match operation {
            super::key_list::MergeOperation::PostComment => unreachable!(),
            super::key_list::MergeOperation::Merge => PendingAction::MergePr(request),
            super::key_list::MergeOperation::EnableAutoMerge => {
                PendingAction::EnableAutoMerge(request)
            }
        })
    }

    pub(super) fn capture_merge_action(
        &mut self,
        index: usize,
        operation: super::key_list::MergeOperation,
    ) -> Option<PendingAction> {
        let action = self.build_merge_action(index, operation)?;
        if operation != super::key_list::MergeOperation::PostComment {
            self.close_merge_popup();
        }
        Some(action)
    }

    fn start_merge_task(
        &mut self,
        bg_tasks: &mut BgTasks,
        request: MergeRequest,
        enable_auto_merge: bool,
    ) {
        let (owner, repo, number) = request.key.clone();
        let key = request.key;
        let local_repo = self.local_repo.clone();
        let comment = request.comment;
        self.merge_state.open = false;
        self.start_operation(if enable_auto_merge {
            ActiveOperation::EnablingAutoMerge
        } else {
            ActiveOperation::MergingPullRequest
        });
        self.comment_post_flash_pending = false;
        self.pr_mutation_revision = self.pr_mutation_revision.wrapping_add(1);

        if enable_auto_merge {
            let method = request.method;
            let include_stack = request.stack_number.is_some();
            let sync_stack = should_sync_stack_after_merge(
                request.stack_number,
                request.stack_dependents,
                method,
            );
            let stack_sync_pr = request.stack_sync_pr;
            bg_tasks.merge = Some(crate::telemetry::spawn_blocking_result(
                "enable_auto_merge",
                move || {
                    let result = github::client::enable_pr_auto_merge(
                        &owner,
                        &repo,
                        number,
                        method,
                        &comment,
                        include_stack,
                    )?;
                    let (outcome, stack_sync) = match result {
                        github::client::AutoMergeActionResult::Enabled => (
                            super::run_tasks::MergeTaskOutcome::AutoMergeEnabled,
                            super::run_tasks::StackSyncOutcome::NotNeeded,
                        ),
                        github::client::AutoMergeActionResult::MergedInstead => {
                            let stack_sync = if sync_stack
                                && let Some((sync_number, sync_head_ref)) = stack_sync_pr
                            {
                                let sync_result = (|| -> Result<()> {
                                    let worktree = local::ensure_worktree(
                                        &local_repo,
                                        &sync_head_ref,
                                        &|_| {},
                                    )?;
                                    github::client::checkout_stack_for_pr(
                                        &worktree,
                                        &owner,
                                        &repo,
                                        sync_number,
                                    )?;
                                    github::client::sync_stack(&worktree)
                                })();
                                match sync_result {
                                    Ok(()) => super::run_tasks::StackSyncOutcome::Succeeded,
                                    Err(error) => super::run_tasks::StackSyncOutcome::Failed(
                                        format!("{error:#}"),
                                    ),
                                }
                            } else {
                                super::run_tasks::StackSyncOutcome::NotNeeded
                            };
                            (
                                super::run_tasks::MergeTaskOutcome::MergedInsteadOfAuto,
                                stack_sync,
                            )
                        }
                    };
                    Ok(super::run_tasks::MergeTaskResult {
                        key,
                        outcome,
                        stack_sync,
                        post_merge_warning: None,
                    })
                },
            ));
        } else {
            let method = request.method;
            let stack_number = request.stack_number;
            let sync_stack =
                should_sync_stack_after_merge(stack_number, request.stack_dependents, method);
            let head_ref_name = request.head_ref_name;
            bg_tasks.merge = Some(crate::telemetry::spawn_blocking_result(
                "merge_pr",
                move || {
                    let stack_worktree = if sync_stack {
                        let worktree =
                            local::ensure_worktree(&local_repo, &head_ref_name, &|_| {})?;
                        github::client::checkout_stack_for_pr(&worktree, &owner, &repo, number)?;
                        Some(worktree)
                    } else {
                        None
                    };
                    let post_merge_warning =
                        github::client::merge_pr(&owner, &repo, number, method, &comment)?;
                    let stack_sync = if let Some(worktree) = stack_worktree {
                        let result = github::client::sync_stack(&worktree);
                        match result {
                            Ok(()) => super::run_tasks::StackSyncOutcome::Succeeded,
                            Err(error) => {
                                super::run_tasks::StackSyncOutcome::Failed(format!("{error:#}"))
                            }
                        }
                    } else {
                        super::run_tasks::StackSyncOutcome::NotNeeded
                    };
                    Ok(super::run_tasks::MergeTaskResult {
                        key,
                        outcome: super::run_tasks::MergeTaskOutcome::Merged,
                        stack_sync,
                        post_merge_warning,
                    })
                },
            ));
        }
    }

    fn start_disable_auto_merge_task(
        &mut self,
        bg_tasks: &mut BgTasks,
        key: (String, String, u64),
    ) {
        let (owner, repo, number) = key.clone();
        self.merge_state.open = false;
        self.start_operation(ActiveOperation::DisablingAutoMerge);
        self.pr_mutation_revision = self.pr_mutation_revision.wrapping_add(1);
        bg_tasks.merge = Some(crate::telemetry::spawn_blocking_result(
            "disable_auto_merge",
            move || {
                let outcome = github::client::disable_pr_auto_merge(&owner, &repo, number)?;
                let stack_top_pr = match outcome {
                    github::client::DisableAutoMergeOutcome::Single => None,
                    github::client::DisableAutoMergeOutcome::Stack { top_pr_number } => {
                        Some(top_pr_number)
                    }
                };
                Ok(super::run_tasks::MergeTaskResult {
                    key,
                    outcome: super::run_tasks::MergeTaskOutcome::AutoMergeDisabled { stack_top_pr },
                    stack_sync: super::run_tasks::StackSyncOutcome::NotNeeded,
                    post_merge_warning: None,
                })
            },
        ));
    }

    fn conflicting_operation(&self, action: &PendingAction) -> Option<ActiveOperation> {
        if !action.starts_exclusive_operation() {
            return None;
        }
        let runs_during_preparation = match action {
            PendingAction::MergePr(request) => !should_sync_stack_after_merge(
                request.stack_number,
                request.stack_dependents,
                request.method,
            ),
            PendingAction::EnableAutoMerge(request) => {
                !(request.stack_sync_pr.is_some()
                    && should_sync_stack_after_merge(
                        request.stack_number,
                        request.stack_dependents,
                        request.method,
                    ))
            }
            PendingAction::FetchCommitDiff => !self.local_mode,
            PendingAction::FetchDiffAndLocalCheckout(_) => true,
            _ => action.starts_github_mutation(),
        };
        self.active_operation.or(self
            .local_checkout_operation
            .filter(|operation| operation.blocks_input() || !runs_during_preparation))
    }

    pub(super) fn handle_pending_action(&mut self, action: PendingAction, bg_tasks: &mut BgTasks) {
        let action_name = action.telemetry_name();
        crate::telemetry::record_action(action_name);
        let action_span = tracing::info_span!(
            "app.action",
            operation = action_name,
            github_mutation = action.starts_github_mutation()
        );
        let _action_guard = action_span.enter();

        if let PendingAction::LaunchBackgroundAgent(target) = action {
            self.handle_background_agent_action(bg_tasks, target);
            return;
        }

        if let Some(operation) = self.conflicting_operation(&action) {
            if matches!(action, PendingAction::LocalReload) {
                self.local_reload_requested = true;
            } else if let Some(deferred) = self.deferred_diff_action(&action) {
                bg_tasks.deferred_diff = Some(deferred);
            } else if action.can_queue_github_mutation() {
                self.queued_github_mutations.push_back(action);
                self.flash_message = Some((
                    format!("Queued after {}", operation.label()),
                    self.tick_count + 25,
                ));
            } else {
                self.flash_message = Some((
                    format!("{} is still running", operation.label()),
                    self.tick_count + 25,
                ));
            }
            return;
        }
        if action.uses_diff_task() && bg_tasks.diff.is_some() {
            if let Some(deferred) = self.deferred_diff_action(&action) {
                let already_loading = bg_tasks
                    .diff
                    .as_ref()
                    .is_some_and(|(_, key)| *key == deferred.key);
                if !already_loading || deferred.force_full_fetch {
                    bg_tasks.deferred_diff = Some(deferred);
                }
            } else {
                self.flash_message = Some((
                    "Another diff operation is still running".to_string(),
                    self.tick_count + 25,
                ));
            }
            return;
        }

        match action {
            PendingAction::FetchDiff(idx) => self.handle_fetch_diff_action(idx, bg_tasks, false),
            PendingAction::FetchDiffAndLocalCheckout(idx) => {
                self.handle_fetch_diff_action(idx, bg_tasks, false);
            }
            PendingAction::RefreshDiff(idx) => self.handle_fetch_diff_action(idx, bg_tasks, true),
            PendingAction::RefreshPrList => self.handle_refresh_pr_list_action(bg_tasks),
            PendingAction::PostComment => {
                if let Screen::Review(idx) = self.screen
                    && let Some(pr) = self.pull_requests.get(idx)
                {
                    let cache_key = (pr.owner.clone(), pr.repo.clone(), pr.number);
                    let request = self.review.post_request(
                        cache_key.clone(),
                        self.comment_target.clone(),
                        textarea_text(&self.comment),
                    );
                    if let Some(key) = comment_draft_key(&self.comment_target) {
                        self.review.take_draft(&key);
                    }
                    self.comment = TextArea::default();
                    self.comment_editing = false;
                    self.comment_target = CommentTarget::None;
                    self.start_operation(ActiveOperation::PostingComment);
                    self.comment_post_flash_pending = true;
                    let handle =
                        crate::telemetry::spawn_blocking_result("post_comment", move || {
                            let data = rui_core::review::post_comment(request)?;
                            Ok((data, MovedCodeMap::empty(), false))
                        });
                    if bg_tasks
                        .prefetch
                        .as_ref()
                        .is_some_and(|(_, key)| *key == cache_key)
                        && let Some((prefetch_handle, _)) = bg_tasks.prefetch.take()
                    {
                        prefetch_handle.abort();
                    }
                    bg_tasks.diff = Some((handle, cache_key));
                }
            }
            PendingAction::PostMergeComment => {
                if let Some(key) = self.merge_state.target.take() {
                    let request = self.review.post_request(
                        key.clone(),
                        CommentTarget::PrLevel,
                        textarea_text(&self.merge_state.body),
                    );
                    self.merge_state.body = TextArea::default();
                    self.merge_state.open = false;
                    self.start_operation(ActiveOperation::PostingComment);
                    self.comment_post_flash_pending = true;
                    let handle =
                        crate::telemetry::spawn_blocking_result("post_merge_comment", move || {
                            let data = rui_core::review::post_comment(request)?;
                            Ok((data, MovedCodeMap::empty(), false))
                        });
                    if bg_tasks
                        .prefetch
                        .as_ref()
                        .is_some_and(|(_, prefetch_key)| *prefetch_key == key)
                        && let Some((prefetch_handle, _)) = bg_tasks.prefetch.take()
                    {
                        prefetch_handle.abort();
                    }
                    bg_tasks.diff = Some((handle, key));
                }
            }
            PendingAction::SubmitReview => {
                if let Screen::Review(idx) = self.screen
                    && let Some(pr) = self.pull_requests.get(idx)
                {
                    let cache_key = (pr.owner.clone(), pr.repo.clone(), pr.number);
                    let request = self.review.submit_request(
                        cache_key.clone(),
                        self.submit_state.event,
                        textarea_text(&self.submit_state.body),
                    );
                    self.submit_state.open = false;
                    self.submit_state.body = TextArea::default();
                    self.submit_state.event = ReviewEvent::Comment;
                    self.submit_state.focus = SubmitFocus::Body;
                    self.start_operation(ActiveOperation::SubmittingReview);
                    self.comment_post_flash_pending = false;
                    let handle =
                        crate::telemetry::spawn_blocking_result("submit_review", move || {
                            let data = rui_core::review::submit_review(request)?;
                            Ok((data, MovedCodeMap::empty(), false))
                        });
                    if bg_tasks
                        .prefetch
                        .as_ref()
                        .is_some_and(|(_, key)| *key == cache_key)
                        && let Some((prefetch_handle, _)) = bg_tasks.prefetch.take()
                    {
                        prefetch_handle.abort();
                    }
                    bg_tasks.diff = Some((handle, cache_key));
                }
            }
            PendingAction::FetchRawDiff => self.handle_fetch_raw_diff_action(bg_tasks),
            PendingAction::LocalReload => self.handle_local_reload_action(bg_tasks),
            PendingAction::LocalCheckout => self.handle_local_checkout_action(bg_tasks),
            PendingAction::LaunchCheckout => self.handle_launch_checkout_action(bg_tasks),
            PendingAction::LaunchBackgroundAgent(target) => {
                self.handle_background_agent_action(bg_tasks, target);
            }
            PendingAction::ToggleDraft { key, make_draft } => {
                let (owner, repo, number) = key.clone();
                self.start_operation(ActiveOperation::ChangingDraftStatus { make_draft });
                self.pr_mutation_revision = self.pr_mutation_revision.wrapping_add(1);
                let handle = crate::telemetry::spawn_blocking_result("toggle_draft", move || {
                    github::client::toggle_pr_draft(&owner, &repo, number, make_draft)?;
                    Ok((key, make_draft))
                });
                bg_tasks.toggle_draft = Some(handle);
            }
            PendingAction::SetPrLabels { key, labels } => {
                let (owner, repo, number) = key.clone();
                self.start_operation(ActiveOperation::UpdatingLabels);
                self.pr_mutation_revision = self.pr_mutation_revision.wrapping_add(1);
                let handle = crate::telemetry::spawn_blocking_result("set_pr_labels", move || {
                    let updated = github::client::set_pr_labels(&owner, &repo, number, &labels)?;
                    Ok((key, updated))
                });
                bg_tasks.set_pr_labels = Some(handle);
            }
            PendingAction::ClosePr(target_key) => {
                let pr = match target_key {
                    Some(ref key) => self
                        .pull_requests
                        .iter()
                        .find(|pr| pr.owner == key.0 && pr.repo == key.1 && pr.number == key.2),
                    None => self.pull_requests.get(self.selected_index),
                };
                if let Some(pr) = pr
                    && pr.state == crate::types::PrState::Open
                    && pr.is_author
                {
                    let owner = pr.owner.clone();
                    let repo = pr.repo.clone();
                    let number = pr.number;
                    let key = (owner.clone(), repo.clone(), number);
                    self.start_operation(ActiveOperation::ClosingPullRequest);
                    self.comment_post_flash_pending = false;
                    self.pr_mutation_revision = self.pr_mutation_revision.wrapping_add(1);
                    let handle = crate::telemetry::spawn_blocking_result("close_pr", move || {
                        let outcome = github::client::close_pr(&owner, &repo, number)?;
                        Ok((key, outcome))
                    });
                    bg_tasks.close_pr = Some(handle);
                }
            }
            PendingAction::MergePr(request) => {
                self.start_merge_task(bg_tasks, request, false);
            }
            PendingAction::EnableAutoMerge(request) => {
                self.start_merge_task(bg_tasks, request, true);
            }
            PendingAction::DisableAutoMerge { key } => {
                self.start_disable_auto_merge_task(bg_tasks, key);
            }
            PendingAction::ToggleThreadResolved {
                comment_id,
                thread_node_id,
                resolved,
            } => {
                let Some(key) = self.current_pr_key() else {
                    return;
                };
                self.start_operation(ActiveOperation::UpdatingThread { resolved });
                let handle = crate::telemetry::spawn_blocking_observed(
                    "toggle_thread_resolved",
                    move || {
                        let result = if resolved {
                            github::client::resolve_review_thread(&thread_node_id)
                        } else {
                            github::client::unresolve_review_thread(&thread_node_id)
                        };
                        (key, comment_id, resolved, result)
                    },
                    |(_, _, _, result)| if result.is_ok() { "ok" } else { "error" },
                );
                bg_tasks.toggle_thread.push(handle);
            }
            PendingAction::RequestReviewers {
                owner,
                repo,
                number,
                reviewers,
                team_reviewers,
            } => {
                self.start_operation(ActiveOperation::RequestingReview);
                bg_tasks.github_mutation = Some(crate::telemetry::spawn_blocking_result(
                    "request_reviewers",
                    move || {
                        github::client::request_reviewers(
                            &owner,
                            &repo,
                            number,
                            &reviewers,
                            &team_reviewers,
                        )
                    },
                ));
            }
            PendingAction::RerunCi {
                owner,
                repo,
                details_urls,
                failed_only,
            } => {
                self.start_operation(ActiveOperation::RerunningCi);
                bg_tasks.github_mutation = Some(crate::telemetry::spawn_blocking_result(
                    "rerun_ci",
                    move || {
                        if failed_only {
                            github::client::rerun_failed_ci(&owner, &repo, &details_urls)?;
                        } else if let Some(details_url) = details_urls.first() {
                            github::client::rerun_ci(&owner, &repo, details_url)?;
                        }
                        Ok("CI rerun triggered".to_string())
                    },
                ));
            }
            PendingAction::UpdateBranch {
                owner,
                repo,
                number,
                expected_head_sha,
            } => {
                self.start_operation(ActiveOperation::UpdatingBranch);
                self.pr_mutation_revision = self.pr_mutation_revision.wrapping_add(1);
                bg_tasks.github_mutation = Some(crate::telemetry::spawn_blocking_result(
                    "update_branch",
                    move || {
                        github::client::update_pr_branch(
                            &owner,
                            &repo,
                            number,
                            &expected_head_sha,
                        )?;
                        Ok("Branch update requested".to_string())
                    },
                ));
            }
            PendingAction::AddReaction {
                owner,
                repo,
                target,
                content,
            } => {
                self.start_operation(ActiveOperation::AddingReaction);
                bg_tasks.github_mutation = Some(crate::telemetry::spawn_blocking_result(
                    "add_reaction",
                    move || {
                        github::client::add_reaction(&owner, &repo, &target, &content)?;
                        Ok("Reaction added".to_string())
                    },
                ));
            }
            PendingAction::MinimizeComment { node_id } => {
                self.start_operation(ActiveOperation::MinimizingComment);
                bg_tasks.github_mutation = Some(crate::telemetry::spawn_blocking_result(
                    "minimize_comment",
                    move || {
                        github::client::minimize_comment(&node_id, "OUTDATED")?;
                        Ok("Comment minimized".to_string())
                    },
                ));
            }
            PendingAction::FetchPrByUrl(owner, repo, number) => {
                self.handle_fetch_pr_by_url_action(owner, repo, number, bg_tasks)
            }
            PendingAction::FetchCommitDiff => self.start_commit_diff_task(bg_tasks),
            PendingAction::FetchLineCommit => self.start_line_commit_task(bg_tasks),
        }
    }

    pub(super) fn release_queued_github_mutation(&mut self) {
        if self.pending_action.is_none()
            && self
                .queued_github_mutations
                .front()
                .is_some_and(|action| self.conflicting_operation(action).is_none())
        {
            self.pending_action = self.queued_github_mutations.pop_front();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn worktree_preparation_allows_ci_rerun_without_waiting() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();

        runtime.block_on(async {
            for operation in [
                ActiveOperation::PreparingWorktree,
                ActiveOperation::PreparingLaunchWorktree,
            ] {
                let mut app = test_app();
                app.start_operation(operation);
                let mut bg_tasks = BgTasks {
                    local_checkout: Some(tokio::spawn(std::future::pending())),
                    ..BgTasks::default()
                };

                app.handle_pending_action(
                    PendingAction::RerunCi {
                        owner: "owner".into(),
                        repo: "repo".into(),
                        details_urls: Vec::new(),
                        failed_only: false,
                    },
                    &mut bg_tasks,
                );

                assert!(bg_tasks.github_mutation.is_some(), "{operation:?}");
                assert!(app.queued_github_mutations.is_empty());
                assert!(app.local_checkout_loading());
                assert_eq!(
                    app.background_operation(),
                    Some(ActiveOperation::RerunningCi)
                );
                bg_tasks
                    .github_mutation
                    .take()
                    .unwrap()
                    .await
                    .unwrap()
                    .unwrap();
                bg_tasks.local_checkout.take().unwrap().abort();
            }
        });
    }

    #[test]
    fn worktree_preparation_releases_queued_github_mutations_in_order() {
        let mut app = test_app();
        app.start_operation(ActiveOperation::PreparingWorktree);
        for number in [1, 2] {
            app.queued_github_mutations
                .push_back(PendingAction::ToggleDraft {
                    key: ("owner".into(), "repo".into(), number),
                    make_draft: false,
                });
        }

        app.release_queued_github_mutation();

        assert!(matches!(
            app.pending_action,
            Some(PendingAction::ToggleDraft { key: (_, _, 1), .. })
        ));
        assert!(matches!(
            app.queued_github_mutations.front(),
            Some(PendingAction::ToggleDraft { key: (_, _, 2), .. })
        ));
        assert!(app.local_checkout_loading());
    }

    #[test]
    fn worktree_preparation_keeps_local_reload_waiting_during_a_github_mutation() {
        let mut app = test_app();
        app.start_operation(ActiveOperation::PreparingWorktree);
        app.start_operation(ActiveOperation::AddingReaction);
        app.active_operation = None;
        let mut bg_tasks = BgTasks::default();

        assert!(app.local_checkout_loading());
        app.handle_pending_action(PendingAction::LocalReload, &mut bg_tasks);

        assert!(app.local_reload_requested);
        assert!(bg_tasks.local_reload.is_none());
    }

    #[test]
    fn worktree_preparation_keeps_github_mutations_serial() {
        let mut app = test_app();
        app.start_operation(ActiveOperation::PreparingWorktree);
        app.start_operation(ActiveOperation::AddingReaction);
        let mut bg_tasks = BgTasks::default();

        app.handle_pending_action(
            PendingAction::ToggleDraft {
                key: ("owner".into(), "repo".into(), 1),
                make_draft: false,
            },
            &mut bg_tasks,
        );
        app.finish_local_checkout_operation();
        app.release_queued_github_mutation();

        assert_eq!(app.queued_github_mutations.len(), 1);
        assert!(bg_tasks.toggle_draft.is_none());
        assert!(app.pending_action.is_none());
        assert_eq!(app.active_operation, Some(ActiveOperation::AddingReaction));
    }

    #[test]
    fn worktree_preparation_queues_stack_sync_until_checkout_finishes() {
        let mut app = test_app();
        app.start_operation(ActiveOperation::PreparingWorktree);
        let mut bg_tasks = BgTasks::default();

        app.handle_pending_action(
            PendingAction::MergePr(MergeRequest {
                key: ("owner".into(), "repo".into(), 1),
                method: MergeMethod::Squash,
                comment: String::new(),
                stack_number: Some(1),
                stack_dependents: 1,
                head_ref_name: "feature".into(),
                stack_sync_pr: None,
            }),
            &mut bg_tasks,
        );
        app.release_queued_github_mutation();

        assert!(app.pending_action.is_none());
        assert!(bg_tasks.merge.is_none());
        assert_eq!(app.queued_github_mutations.len(), 1);
        app.finish_local_checkout_operation();
        app.release_queued_github_mutation();
        assert!(matches!(
            app.pending_action,
            Some(PendingAction::MergePr(_))
        ));
    }

    #[test]
    fn worktree_preparation_queues_stacked_auto_merge_with_sync_target_until_checkout_finishes() {
        let mut app = test_app();
        app.start_operation(ActiveOperation::PreparingWorktree);
        let mut bg_tasks = BgTasks::default();

        app.handle_pending_action(
            PendingAction::EnableAutoMerge(MergeRequest {
                key: ("owner".into(), "repo".into(), 1),
                method: MergeMethod::Squash,
                comment: String::new(),
                stack_number: Some(1),
                stack_dependents: 1,
                head_ref_name: "feature-1".into(),
                stack_sync_pr: Some((2, "feature-2".into())),
            }),
            &mut bg_tasks,
        );
        app.release_queued_github_mutation();

        assert!(app.pending_action.is_none());
        assert!(bg_tasks.merge.is_none());
        assert_eq!(app.queued_github_mutations.len(), 1);
        app.finish_local_checkout_operation();
        app.release_queued_github_mutation();
        assert!(matches!(
            app.pending_action,
            Some(PendingAction::EnableAutoMerge(_))
        ));
    }

    #[test]
    fn worktree_preparation_allows_github_commit_diff_selection() {
        let mut app = test_app();
        app.start_operation(ActiveOperation::PreparingWorktree);
        app.commit_diff_files = Some(Vec::new());
        let mut bg_tasks = BgTasks::default();

        app.handle_pending_action(PendingAction::FetchCommitDiff, &mut bg_tasks);

        assert!(app.commit_diff_files.is_none());
        assert!(app.local_checkout_loading());
        assert!(app.flash_message.is_none());
    }

    #[tokio::test]
    async fn worktree_preparation_releases_deferred_diff_after_github_operation_finishes() {
        let mut app = test_app();
        app.start_operation(ActiveOperation::PreparingWorktree);
        let mut bg_tasks = BgTasks {
            local_checkout: Some(tokio::spawn(std::future::pending())),
            diff: Some((
                tokio::spawn(std::future::pending()),
                ("owner".into(), "repo".into(), 1),
            )),
            ..BgTasks::default()
        };

        app.handle_pending_action(PendingAction::RefreshDiff(0), &mut bg_tasks);
        assert!(bg_tasks.deferred_diff.is_some());
        bg_tasks.diff.take().unwrap().0.abort();
        app.release_deferred_diff_action(&mut bg_tasks);

        assert!(matches!(
            app.pending_action,
            Some(PendingAction::RefreshDiff(0))
        ));
        assert!(app.local_checkout_loading());
        bg_tasks.local_checkout.take().unwrap().abort();
    }

    #[test]
    fn deferred_checkout_navigation_waits_for_local_diff_loading() {
        let mut app = test_app();
        app.start_operation(ActiveOperation::LoadingWorktreeDiff);
        let mut bg_tasks = BgTasks {
            deferred_diff: Some(super::super::run_tasks::DeferredDiffAction {
                key: ("owner".into(), "repo".into(), 1),
                local_checkout: true,
                force_full_fetch: false,
            }),
            ..BgTasks::default()
        };

        app.release_deferred_diff_action(&mut bg_tasks);

        assert!(app.pending_action.is_none());
        assert!(bg_tasks.deferred_diff.is_some());
        app.finish_local_checkout_operation();
        app.release_deferred_diff_action(&mut bg_tasks);
        assert!(matches!(
            app.pending_action,
            Some(PendingAction::FetchDiffAndLocalCheckout(0))
        ));
    }

    #[test]
    fn github_mutation_queued_while_another_operation_is_running() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".into(),
            repo: "repo".into(),
        });
        app.active_operation = Some(ActiveOperation::ChangingDraftStatus { make_draft: false });
        let mut bg_tasks = BgTasks::default();
        let action = PendingAction::ToggleDraft {
            key: ("owner".into(), "repo".into(), 2),
            make_draft: false,
        };

        app.handle_pending_action(action, &mut bg_tasks);

        assert_eq!(app.queued_github_mutations.len(), 1);
        assert!(bg_tasks.toggle_draft.is_none());
    }

    #[test]
    fn enable_auto_merge_queued_while_another_operation_is_running() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".into(),
            repo: "repo".into(),
        });
        app.active_operation = Some(ActiveOperation::ChangingDraftStatus { make_draft: false });
        let mut bg_tasks = BgTasks::default();

        app.handle_pending_action(
            PendingAction::EnableAutoMerge(MergeRequest {
                key: ("owner".into(), "repo".into(), 2),
                method: MergeMethod::Squash,
                comment: "queued body".into(),
                stack_number: None,
                stack_dependents: 0,
                head_ref_name: "feature".into(),
                stack_sync_pr: None,
            }),
            &mut bg_tasks,
        );

        assert_eq!(app.queued_github_mutations.len(), 1);
        assert!(bg_tasks.merge.is_none());
    }

    #[test]
    fn capture_merge_action_records_next_open_stack_member_for_auto_merge_sync() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".into(),
            repo: "repo".into(),
        });
        let mut bottom = PullRequest::for_test("owner", "repo", 11);
        bottom.is_author = true;
        bottom.stack_number = Some(100);
        bottom.stack_position = Some(1);
        bottom.head_ref_name = "stack-1".into();
        let mut middle = PullRequest::for_test("owner", "repo", 12);
        middle.is_author = true;
        middle.stack_number = Some(100);
        middle.stack_position = Some(2);
        middle.head_ref_name = "stack-2".into();
        let mut top = PullRequest::for_test("owner", "repo", 13);
        top.is_author = true;
        top.stack_number = Some(100);
        top.stack_position = Some(3);
        top.head_ref_name = "stack-3".into();
        app.pull_requests = vec![bottom, top, middle];

        let action = app
            .capture_merge_action(0, super::key_list::MergeOperation::EnableAutoMerge)
            .unwrap();

        assert!(matches!(
            action,
            PendingAction::EnableAutoMerge(MergeRequest {
                key: (_, _, 11),
                stack_number: Some(100),
                stack_dependents: 2,
                stack_sync_pr: Some((12, ref branch)),
                ..
            }) if branch == "stack-2"
        ));
    }

    #[test]
    fn queued_auto_merge_keeps_each_pr_and_popup_input() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".into(),
            repo: "repo".into(),
        });
        let mut first = PullRequest::for_test("owner", "repo", 1);
        first.is_author = true;
        let mut second = PullRequest::for_test("owner", "repo", 2);
        second.is_author = true;
        app.pull_requests = vec![first, second];
        app.active_operation = Some(ActiveOperation::ChangingDraftStatus { make_draft: false });
        app.merge_state.method = MergeMethod::Squash;
        textarea_set(&mut app.merge_state.body, "first body");
        let first = app
            .capture_merge_action(0, super::key_list::MergeOperation::EnableAutoMerge)
            .unwrap();
        app.merge_state.method = MergeMethod::Rebase;
        textarea_set(&mut app.merge_state.body, "second body");
        let second = app
            .capture_merge_action(1, super::key_list::MergeOperation::EnableAutoMerge)
            .unwrap();
        let mut bg_tasks = BgTasks::default();

        app.handle_pending_action(first, &mut bg_tasks);
        app.handle_pending_action(second, &mut bg_tasks);

        assert!(matches!(
            app.queued_github_mutations.front(),
            Some(PendingAction::EnableAutoMerge(MergeRequest {
                key: (_, _, 1),
                method: MergeMethod::Squash,
                comment,
                ..
            })) if comment == "first body"
        ));
        assert!(matches!(
            app.queued_github_mutations.back(),
            Some(PendingAction::EnableAutoMerge(MergeRequest {
                key: (_, _, 2),
                method: MergeMethod::Rebase,
                comment,
                ..
            })) if comment == "second body"
        ));
    }

    #[test]
    fn merge_comment_does_not_replace_an_active_merge_operation() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".into(),
            repo: "repo".into(),
        });
        app.active_operation = Some(ActiveOperation::EnablingAutoMerge);
        app.merge_state.target = Some(("owner".into(), "repo".into(), 2));
        textarea_set(&mut app.merge_state.body, "Thanks!");
        let mut bg_tasks = BgTasks::default();

        app.handle_pending_action(PendingAction::PostMergeComment, &mut bg_tasks);

        assert_eq!(
            app.active_operation,
            Some(ActiveOperation::EnablingAutoMerge)
        );
        assert!(bg_tasks.diff.is_none());
        assert_eq!(
            app.merge_state.target,
            Some(("owner".into(), "repo".into(), 2))
        );
    }

    #[test]
    fn queued_github_mutations_are_released_in_fifo_order() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".into(),
            repo: "repo".into(),
        });
        app.queued_github_mutations
            .push_back(PendingAction::ToggleDraft {
                key: ("owner".into(), "repo".into(), 1),
                make_draft: false,
            });
        app.queued_github_mutations
            .push_back(PendingAction::ToggleDraft {
                key: ("owner".into(), "repo".into(), 2),
                make_draft: false,
            });

        app.release_queued_github_mutation();

        assert!(matches!(
            app.pending_action,
            Some(PendingAction::ToggleDraft {
                key: (_, _, 1),
                make_draft: false,
            })
        ));
        assert_eq!(app.queued_github_mutations.len(), 1);
    }

    #[test]
    fn queued_github_mutation_does_not_overwrite_an_existing_action() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".into(),
            repo: "repo".into(),
        });
        app.pending_action = Some(PendingAction::RefreshPrList);
        app.queued_github_mutations
            .push_back(PendingAction::ToggleDraft {
                key: ("owner".into(), "repo".into(), 2),
                make_draft: false,
            });

        app.release_queued_github_mutation();

        assert!(matches!(
            app.pending_action,
            Some(PendingAction::RefreshPrList)
        ));
        assert_eq!(app.queued_github_mutations.len(), 1);
    }

    fn test_app() -> App {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        app.pull_requests = vec![PullRequest::for_test("owner", "repo", 1)];
        app.screen = Screen::Review(0);
        app
    }

    #[test]
    fn diff_navigation_is_released_after_busy_diff_task_finishes() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();

        runtime.block_on(async {
            let mut app = test_app();
            let mut bg_tasks = BgTasks {
                diff: Some((
                    tokio::spawn(std::future::pending()),
                    ("owner".to_string(), "repo".to_string(), 9),
                )),
                ..BgTasks::default()
            };

            app.handle_pending_action(PendingAction::FetchDiff(0), &mut bg_tasks);

            assert_eq!(
                bg_tasks.deferred_diff,
                Some(super::super::run_tasks::DeferredDiffAction {
                    key: ("owner".to_string(), "repo".to_string(), 1),
                    local_checkout: false,
                    force_full_fetch: false,
                })
            );
            bg_tasks.diff.take().unwrap().0.abort();
            app.release_deferred_diff_action(&mut bg_tasks);
            assert!(matches!(
                app.pending_action,
                Some(PendingAction::FetchDiff(0))
            ));
        });
    }

    #[test]
    fn local_checkout_navigation_waits_for_active_github_operation() {
        let mut app = test_app();
        app.active_operation = Some(ActiveOperation::AddingReaction);
        let mut bg_tasks = BgTasks::default();

        app.handle_pending_action(PendingAction::FetchDiffAndLocalCheckout(0), &mut bg_tasks);

        assert!(
            bg_tasks
                .deferred_diff
                .as_ref()
                .is_some_and(|action| action.local_checkout)
        );
        assert!(app.pending_action.is_none());
    }

    #[test]
    fn review_refresh_waits_for_a_busy_diff_then_keeps_the_full_fetch() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();

        runtime.block_on(async {
            let mut app = test_app();
            let mut bg_tasks = BgTasks {
                diff: Some((
                    tokio::spawn(std::future::pending()),
                    ("owner".to_string(), "repo".to_string(), 1),
                )),
                ..BgTasks::default()
            };

            app.handle_pending_action(PendingAction::RefreshDiff(0), &mut bg_tasks);

            assert!(
                bg_tasks
                    .deferred_diff
                    .as_ref()
                    .is_some_and(|action| action.force_full_fetch)
            );
            bg_tasks.diff.take().unwrap().0.abort();
            app.release_deferred_diff_action(&mut bg_tasks);
            assert!(matches!(
                app.pending_action,
                Some(PendingAction::RefreshDiff(0))
            ));
        });
    }

    #[test]
    fn local_worktree_diff_waits_for_github_diff_metadata() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();

        runtime.block_on(async {
            let mut app = test_app();
            let mut bg_tasks = BgTasks::default();

            app.handle_pending_action(PendingAction::FetchDiffAndLocalCheckout(0), &mut bg_tasks);

            assert!(bg_tasks.diff.is_some() || bg_tasks.prefetch.is_some());
            assert!(bg_tasks.local_checkout.is_none());
            if let Some((handle, _)) = bg_tasks.diff.take() {
                handle.abort();
            }
            if let Some((handle, _)) = bg_tasks.prefetch.take() {
                handle.abort();
            }
        });
    }

    #[test]
    fn local_reload_waits_for_an_active_operation() {
        let mut app = test_app();
        app.local_mode = true;
        app.active_operation = Some(ActiveOperation::RefreshingLocalChanges);
        let mut bg_tasks = BgTasks::default();

        app.handle_pending_action(PendingAction::LocalReload, &mut bg_tasks);

        assert!(app.local_reload_requested);
        assert!(app.pending_action.is_none());
    }

    #[test]
    fn deferred_diff_is_discarded_after_user_leaves_target_pr() {
        let mut app = test_app();
        app.pull_requests
            .push(PullRequest::for_test("owner", "repo", 2));
        let mut bg_tasks = BgTasks {
            diff: Some((
                tokio::runtime::Builder::new_current_thread()
                    .build()
                    .unwrap()
                    .spawn(std::future::pending()),
                ("owner".to_string(), "repo".to_string(), 9),
            )),
            ..BgTasks::default()
        };

        app.handle_pending_action(PendingAction::FetchDiff(0), &mut bg_tasks);
        bg_tasks.diff.take().unwrap().0.abort();
        app.screen = Screen::Review(1);
        app.release_deferred_diff_action(&mut bg_tasks);

        assert!(app.pending_action.is_none());
        assert!(bg_tasks.deferred_diff.is_none());
    }

    #[test]
    fn current_pr_diff_is_not_fetched_twice() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();

        runtime.block_on(async {
            let mut app = test_app();
            let mut bg_tasks = BgTasks {
                diff: Some((
                    tokio::spawn(std::future::pending()),
                    ("owner".to_string(), "repo".to_string(), 1),
                )),
                ..BgTasks::default()
            };

            app.handle_pending_action(PendingAction::FetchDiff(0), &mut bg_tasks);

            assert!(bg_tasks.deferred_diff.is_none());
            bg_tasks.diff.take().unwrap().0.abort();
        });
    }

    #[test]
    fn automatic_stack_sync_only_runs_for_stranded_official_stack_prs() {
        assert!(should_sync_stack_after_merge(
            Some(42),
            2,
            MergeMethod::Squash
        ));
        assert!(should_sync_stack_after_merge(
            Some(42),
            1,
            MergeMethod::Rebase
        ));
        assert!(!should_sync_stack_after_merge(
            Some(42),
            1,
            MergeMethod::Merge
        ));
        assert!(!should_sync_stack_after_merge(
            Some(42),
            0,
            MergeMethod::Squash
        ));
        assert!(!should_sync_stack_after_merge(None, 2, MergeMethod::Squash));
    }
}
