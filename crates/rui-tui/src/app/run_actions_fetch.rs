use super::run_tasks::BgTasks;
use super::*;

fn build_pr_list_refresh_result(
    fetch_prs: impl FnOnce() -> Result<github::client::PrListFetch>,
    _fetch_checks: impl FnOnce(&mut [PullRequest]),
) -> Result<github::client::PrListFetch> {
    fetch_prs()
}

impl App {
    pub(super) fn start_commit_diff_task(&mut self, bg_tasks: &mut BgTasks) {
        if let Some((handle, _, _)) = bg_tasks.commit_diff.take() {
            handle.abort();
        }
        self.commit_diff_files = None;
        self.commit_moved_code = None;
        self.file_version += 1;
        self.diff_file_index = 0;
        self.reset_diff_scroll();

        if matches!(self.commit_range, CommitRange::All) {
            return;
        }
        // Tag the fetch with the PR and range it belongs to; the result is
        // dropped if the user has moved on by the time it lands.
        let Some(pr_key) = self.current_pr_key() else {
            return;
        };
        let expected_range = self.commit_range.clone();
        if self.local_mode {
            let local = self.local_repo.clone();
            let base_sha = self.base_sha.clone().unwrap_or_default();
            let head_sha = self.review.head_sha.clone().unwrap_or_default();
            let commits = self.pr_commits.clone();
            let auto_generated = self.config.files.auto_generated.clone();
            let test_patterns = self.config.files.tests.clone();
            let range = self.commit_range.clone();
            bg_tasks.commit_diff = Some((
                crate::telemetry::spawn_blocking_result("fetch_local_commit_diff", move || {
                    let (base, head) = match range {
                        CommitRange::Uncommitted => (head_sha, None),
                        CommitRange::Single(idx) => {
                            let Some(head) = commits.get(idx) else {
                                return Ok((Vec::new(), MovedCodeMap::empty()));
                            };
                            let base = match idx.checked_sub(1).and_then(|i| commits.get(i)) {
                                Some(previous) => previous.sha.clone(),
                                None => base_sha,
                            };
                            (base, Some(head.sha.clone()))
                        }
                        CommitRange::All | CommitRange::SinceLastReview(_) => {
                            return Ok((Vec::new(), MovedCodeMap::empty()));
                        }
                    };
                    let prepared =
                        crate::pipeline::local_diff_pipeline::run_default_local_diff_pipeline(
                            crate::pipeline::model::LocalDiffRequest {
                                local_repo: local,
                                base_sha: base.clone(),
                                head_sha: head.clone(),
                                context_lines: 3,
                                auto_generated,
                                test_patterns,
                                generated_patterns: Vec::new(),
                                documentation_patterns: Vec::new(),
                                include_local_generated_patterns: false,
                                log: None,
                            },
                            &crate::pipeline::model::PipelineContext::default(),
                        )?;
                    drop(prepared.raw);
                    let moved = detect_moved_code(&prepared.files, 3);
                    Ok((prepared.files, moved))
                }),
                pr_key,
                expected_range,
            ));
            return;
        }
        let Screen::Review(pr_idx) = self.screen else {
            return;
        };
        let Some(pr) = self.pull_requests.get(pr_idx) else {
            return;
        };
        let owner = pr.owner.clone();
        let repo = pr.repo.clone();
        let generated_patterns = self.generated_patterns.clone();
        let documentation_patterns = self.documentation_patterns.clone();
        let auto_generated = self.config.files.auto_generated.clone();
        let test_patterns = self.config.files.tests.clone();

        match self.commit_range.clone() {
            CommitRange::All => {}
            CommitRange::Uncommitted => {}
            CommitRange::Single(idx) => {
                let commits = self.pr_commits.clone();
                let base_sha = self.base_sha.clone();
                bg_tasks.commit_diff = Some((
                    crate::telemetry::spawn_blocking_result(
                        "fetch_github_commit_diff",
                        move || {
                            let Some(head) = commits.get(idx).map(|c| c.sha.clone()) else {
                                return Ok((Vec::new(), MovedCodeMap::empty()));
                            };
                            let base = match idx.checked_sub(1).and_then(|i| commits.get(i)) {
                                Some(previous) => previous.sha.clone(),
                                None => base_sha.unwrap_or_default(),
                            };
                            let prepared =
                        crate::pipeline::github_diff_pipeline::run_default_github_compare_diff_pipeline(
                            crate::pipeline::model::GitHubCompareRequest {
                                owner,
                                repo,
                                base,
                                head,
                                generated_patterns,
                                documentation_patterns,
                                auto_generated,
                                test_patterns,
                            },
                            &crate::pipeline::model::PipelineContext::default(),
                        )?;
                            let moved = detect_moved_code(&prepared.files, 3);
                            Ok((prepared.files, moved))
                        },
                    ),
                    pr_key.clone(),
                    expected_range,
                ));
            }
            CommitRange::SinceLastReview(sha) => {
                let head = self.review.head_sha.clone().unwrap_or_default();
                bg_tasks.commit_diff = Some((
                    crate::telemetry::spawn_blocking_result("fetch_since_review_diff", move || {
                        let prepared =
                        crate::pipeline::github_diff_pipeline::run_default_github_compare_diff_pipeline(
                            crate::pipeline::model::GitHubCompareRequest {
                                owner,
                                repo,
                                base: sha,
                                head,
                                generated_patterns,
                                documentation_patterns,
                                auto_generated,
                                test_patterns,
                            },
                            &crate::pipeline::model::PipelineContext::default(),
                        )?;
                        let moved = detect_moved_code(&prepared.files, 3);
                        Ok((prepared.files, moved))
                    }),
                    pr_key.clone(),
                    expected_range,
                ));
            }
        }
    }

    pub(super) fn start_line_commit_task(&mut self, bg_tasks: &mut BgTasks) {
        if let Some((handle, _, _)) = bg_tasks.line_commit.take() {
            handle.abort();
        }
        let Some(query) = self.line_commit_query.take() else {
            self.line_commit_loading = false;
            return;
        };
        let expected_pr_key = self.current_pr_key();
        let expected_file_version = self.file_version;
        let commits = self.pr_commits.clone();
        let base_sha = self.base_sha.clone().unwrap_or_default();
        let head_sha = self.review.head_sha.clone().unwrap_or_default();

        let local_root = if self.local_mode {
            Some(self.local_repo.root.clone())
        } else {
            self.worktree_path.clone()
        };

        if let Some(root) = local_root {
            bg_tasks.line_commit = Some((
                crate::telemetry::spawn_blocking("resolve_local_line_commit", move || {
                    crate::line_commit::resolve_line_commit_local(
                        &root, &base_sha, &head_sha, &commits, &query,
                    )
                }),
                expected_pr_key,
                expected_file_version,
            ));
            return;
        }

        let Screen::Review(pr_idx) = self.screen else {
            self.line_commit_loading = false;
            return;
        };
        let Some(pr) = self.pull_requests.get(pr_idx) else {
            self.line_commit_loading = false;
            return;
        };
        let owner = pr.owner.clone();
        let repo = pr.repo.clone();
        bg_tasks.line_commit = Some((
            crate::telemetry::spawn_blocking("resolve_github_line_commit", move || {
                crate::line_commit::resolve_line_commit_github(
                    &owner, &repo, &base_sha, &commits, &query,
                )
            }),
            expected_pr_key,
            expected_file_version,
        ));
    }

    pub(super) fn handle_fetch_diff_action(
        &mut self,
        idx: usize,
        bg_tasks: &mut BgTasks,
        force_full_fetch: bool,
    ) {
        let Some(pr) = self.pull_requests.get(idx) else {
            self.diff_loading = false;
            return;
        };
        let owner = pr.owner.clone();
        let repo = pr.repo.clone();
        let number = pr.number;
        let head_oid = pr.head_oid.clone();
        let cache_key = (owner.clone(), repo.clone(), number);
        bg_tasks.moved = None;
        bg_tasks.ci_annotations = None;
        let mut needs_comment_reindex = false;
        let cache_is_current = !force_full_fetch
            && self
                .diff_cache
                .peek(&cache_key)
                .is_some_and(|cached| cached.matches_head(&head_oid));
        if force_full_fetch {
            if let Some((handle, _)) = bg_tasks.prefetch.take() {
                handle.abort();
            }
            tracing::info!(operation = "refresh_diff", "forcing_full_fetch");
            let handle = crate::telemetry::spawn_blocking_result("refresh_diff", move || {
                let data = github::client::fetch_all_diff_data(&owner, &repo, number, true)?;
                Ok((data, MovedCodeMap::empty(), true))
            });
            bg_tasks.diff = Some((handle, cache_key));
        } else if !cache_is_current {
            self.diff_cache.remove(&cache_key);
            tracing::info!(operation = "fetch_diff", cache = "miss", "cache_lookup");
            self.schedule_diff_prefetch(idx, bg_tasks);
        } else if let Some(cached) = self.diff_cache.get(&cache_key) {
            tracing::info!(operation = "fetch_diff", cache = "hit", "cache_lookup");
            self.diff_files = cached.files.clone();
            self.moved_code = cached.moved_code.clone();
            self.file_version += 1;
            if cached.comments_loaded {
                self.diff_comments = cached.comments.clone();
                needs_comment_reindex = true;
                self.comments_version += 1;
                self.pr_comments = cached.pr_comments.clone();
                self.comments_loaded = true;
                self.ci_annotation_map = cached.ci_annotation_map.clone();
                self.ci_version = self.ci_version.wrapping_add(1);
                if !cached.head_sha.is_empty() {
                    self.review.head_sha = Some(cached.head_sha.clone());
                }
                if let Some(ref node_id) = cached.pr_node_id {
                    self.pr_node_id = Some(node_id.clone());
                }
                self.build_timeline();
            } else {
                self.comments_loaded = false;
            }
            if let Some(pos) = self.diff_position_cache.get(&cache_key) {
                self.diff_file_index = pos.file_index.min(self.diff_files.len().saturating_sub(1));
                self.diff_scroll = pos.scroll;
                self.diff_cursor = pos.cursor;
                self.diff_h_scroll = pos.h_scroll;
            } else {
                self.diff_file_index = 0;
                self.reset_diff_scroll();
            }
            self.clamp_selection();
            self.bg_refreshing = true;
            let handle =
                crate::telemetry::spawn_blocking_result("refresh_cached_diff", move || {
                    let data = github::client::fetch_all_diff_data(&owner, &repo, number, false)?;
                    Ok((data, MovedCodeMap::empty(), false))
                });
            bg_tasks.diff = Some((handle, cache_key));
        }
        self.schedule_failed_checks_refresh(bg_tasks);
        if needs_comment_reindex {
            self.rebuild_comment_index();
        }
    }

    pub(super) fn handle_refresh_pr_list_action(&mut self, bg_tasks: &mut BgTasks) {
        if self.tick_count < self.pr_list_refresh_after {
            self.pr_list_refresh_pending = true;
            return;
        }
        let scope_upgrade = !self.pr_list_scope.covers(self.requested_pr_list_scope());
        if bg_tasks.pr_list.is_some()
            || (!scope_upgrade && bg_tasks.checks.is_some())
            || bg_tasks.toggle_draft.is_some()
            || bg_tasks.close_pr.is_some()
            || bg_tasks.merge.is_some()
        {
            self.pr_list_refresh_pending = true;
            return;
        }
        if !self.pull_requests.is_empty() {
            self.bg_refreshing = true;
        }
        self.pr_status_generation = self.pr_status_generation.wrapping_add(1);
        let started_revision = self.pr_mutation_revision;
        let owner = self.local_repo.owner.clone();
        let repo = self.local_repo.repo.clone();
        let scope = self.requested_pr_list_scope();
        let full_refresh = std::mem::take(&mut self.pr_list_full_refresh_requested);
        let (sender, receiver) = std::sync::mpsc::channel();
        bg_tasks.pr_list_progress = Some((receiver, started_revision));
        let handle = crate::telemetry::spawn_blocking_result("refresh_pr_list", move || {
            build_pr_list_refresh_result(
                || {
                    github::client::fetch_review_requests_with_cache(
                        &owner,
                        &repo,
                        scope,
                        full_refresh,
                        Some(sender),
                    )
                },
                github::client::fetch_checks,
            )
        });
        bg_tasks.pr_list = Some((handle, started_revision));
        self.last_pr_list_refresh = self.tick_count;
    }

    pub(super) fn handle_fetch_raw_diff_action(&mut self, bg_tasks: &mut BgTasks) {
        if let Screen::Review(idx) = self.screen
            && let Some(pr) = self.pull_requests.get(idx)
        {
            let pr_key = (pr.owner.clone(), pr.repo.clone(), pr.number);
            let (owner, repo, number) = pr_key.clone();
            let handle = crate::telemetry::spawn_blocking_result("fetch_raw_diff", move || {
                github::client::fetch_raw_diff(&owner, &repo, number)
            });
            bg_tasks.raw_diff = Some((handle, pr_key));
        }
    }

    pub(super) fn handle_local_reload_action(&mut self, bg_tasks: &mut BgTasks) {
        if bg_tasks.local_reload.is_some() {
            return;
        }
        self.start_operation(ActiveOperation::RefreshingLocalChanges);
        let lr = self.local_repo.clone();
        let local_diff_mode = self.local_diff_mode;
        let auto_generated = self.config.files.auto_generated.clone();
        let test_patterns = self.config.files.tests.clone();
        let progress = self.operation_progress.clone();
        let handle = crate::telemetry::spawn_blocking_result("reload_local_diff", move || {
            *progress.lock().unwrap() = "Reading repository...".to_string();
            let branch = local::current_branch(&lr.root)?;
            let base = local::default_base_branch(&lr.root)?;
            let merge_base_sha = local::merge_base(&lr.root, &base, "HEAD")?;
            let head_sha = local::current_commit(&lr.root)?;
            let diff_base = local::local_mode_diff_base(
                local_diff_mode,
                &branch,
                &base,
                &merge_base_sha,
                &head_sha,
            )
            .to_string();
            let prepared = crate::pipeline::local_diff_pipeline::run_default_local_diff_pipeline(
                crate::pipeline::model::LocalDiffRequest {
                    local_repo: lr.clone(),
                    base_sha: diff_base,
                    head_sha: None,
                    context_lines: 3,
                    auto_generated,
                    test_patterns,
                    generated_patterns: Vec::new(),
                    documentation_patterns: Vec::new(),
                    include_local_generated_patterns: true,
                    log: Some(std::sync::Arc::new(move |msg: &str| {
                        *progress.lock().unwrap() = msg.to_string();
                    })),
                },
                &crate::pipeline::model::PipelineContext::default(),
            )?;
            drop(prepared.raw);
            let moved = detect_moved_code(&prepared.files, 3);
            let commits = local::list_commits_since_base(&lr.root, &merge_base_sha)?;
            Ok((
                prepared.files,
                moved,
                branch,
                prepared.generated_patterns,
                prepared.documentation_patterns,
                commits,
                merge_base_sha,
                head_sha,
            ))
        });
        bg_tasks.local_reload = Some(handle);
    }

    pub(super) fn handle_local_checkout_action(&mut self, bg_tasks: &mut BgTasks) {
        if bg_tasks.local_checkout.is_some() {
            return;
        }
        if let Screen::Review(idx) = self.screen
            && let Some(pr) = self.pull_requests.get(idx)
        {
            self.local_checkout_pr = Some((pr.owner.clone(), pr.repo.clone(), pr.number));
            let lr = self.local_repo.clone();
            let branch = pr.head_ref_name.clone();
            let base_sha = self.base_sha.clone().unwrap_or_default();
            let head_sha = self.review.head_sha.clone().unwrap_or_default();
            let test_patterns = self.config.files.tests.clone();
            let operation = if local::worktree_path_for_branch(&self.local_repo, &branch).is_some()
            {
                ActiveOperation::LoadingWorktreeDiff
            } else {
                ActiveOperation::PreparingWorktree
            };
            self.start_operation(operation);
            let progress = self.operation_progress.clone();
            let handle = crate::telemetry::spawn_blocking_result("prepare_worktree", move || {
                let log = |msg: &str| {
                    *progress.lock().unwrap() = msg.to_string();
                };
                let wt = local::ensure_worktree_up_to_date(&lr, &branch, &log)?;
                let progress_log = progress.clone();
                log(&format!(
                    "$ git diff -U10 {}...{}",
                    &base_sha[..base_sha.len().min(7)],
                    &head_sha[..head_sha.len().min(7)],
                ));
                log("Parsing diff...");
                let prepared =
                    crate::pipeline::local_diff_pipeline::run_default_local_diff_pipeline(
                        crate::pipeline::model::LocalDiffRequest {
                            local_repo: lr,
                            base_sha,
                            head_sha: Some(head_sha),
                            context_lines: 10,
                            auto_generated: Vec::new(),
                            test_patterns,
                            generated_patterns: Vec::new(),
                            documentation_patterns: Vec::new(),
                            include_local_generated_patterns: false,
                            log: Some(std::sync::Arc::new(move |msg: &str| {
                                *progress_log.lock().unwrap() = msg.to_string();
                            })),
                        },
                        &crate::pipeline::model::PipelineContext::default(),
                    )?;
                drop(prepared.raw);
                let moved = detect_moved_code(&prepared.files, 3);
                Ok((prepared.files, moved, wt))
            });
            bg_tasks.local_checkout = Some(handle);
        }
    }

    pub(super) fn handle_launch_checkout_action(&mut self, bg_tasks: &mut BgTasks) {
        if bg_tasks.local_checkout.is_some() {
            return;
        }
        let pr = match self.screen {
            Screen::Review(idx) => self.pull_requests.get(idx).cloned(),
            Screen::List => self.pull_requests.get(self.selected_index).cloned(),
        };
        if let Some(pr) = pr {
            if pr.owner != self.local_repo.owner || pr.repo != self.local_repo.repo {
                self.set_error_flash_message(format!(
                    "Cannot create a checkout for {}/{} from the local {}/{} repository",
                    pr.owner, pr.repo, self.local_repo.owner, self.local_repo.repo
                ));
                return;
            }
            let remote = match self.selected_fetch_remote.take() {
                Some(remote) => remote,
                None if local::worktree_path_for_branch(&self.local_repo, &pr.head_ref_name)
                    .is_some() =>
                {
                    "origin".to_string()
                }
                None => {
                    if self.fetch_remote_popup.is_some() {
                        return;
                    }
                    let Some(remote) = self.fetch_remote_or_open(
                        super::fetch_remote::FetchRemoteContinuation::LaunchCheckout,
                    ) else {
                        return;
                    };
                    remote
                }
            };
            let lr = self.local_repo.clone();
            let branch = pr.head_ref_name.clone();
            let number = pr.number;
            self.launch_checkout_pr = Some((pr.owner.clone(), pr.repo.clone(), pr.number));
            self.start_operation(ActiveOperation::PreparingLaunchWorktree);
            let progress = self.operation_progress.clone();
            let handle = crate::telemetry::spawn_blocking_result("launch_checkout", move || {
                let log = |msg: &str| {
                    *progress.lock().unwrap() = msg.to_string();
                };
                let wt = local::ensure_pull_request_worktree(&lr, &branch, number, &remote, &log)?;
                Ok((Vec::new(), MovedCodeMap::empty(), wt))
            });
            bg_tasks.local_checkout = Some(handle);
        }
    }

    pub(super) fn handle_fetch_pr_by_url_action(
        &mut self,
        owner: String,
        repo: String,
        number: u64,
        bg_tasks: &mut BgTasks,
    ) {
        if let Some(idx) = self
            .pull_requests
            .iter()
            .position(|p| p.owner == owner && p.repo == repo && p.number == number)
        {
            let base = format!("https://github.com/{}/{}", owner, repo);
            crate::ui::review_view::set_repo_base_url(&base);
            self.suspend_list_search();
            self.screen = Screen::Review(idx);
            self.selected_index = idx;
            self.diff_loading = true;
            self.comments_loaded = false;
            self.diff_files.clear();
            self.file_version += 1;
            self.clear_error_message();
            self.diff_focus = if self.review_sidebar_open {
                DiffFocus::FileList
            } else {
                DiffFocus::DiffContent
            };
            self.diff_filter = DiffFilter::All;
            self.language_filter = None;
            self.pr_panel_view = PrPanelView::Conversation;
            self.reset_comment_etag();
            self.worktree_path = None;
            self.pending_action = Some(PendingAction::FetchDiff(idx));
        } else {
            self.diff_loading = true;
            self.comments_loaded = false;
            let o = owner.clone();
            let r = repo.clone();
            bg_tasks.fetch_pr_by_url = Some(crate::telemetry::spawn_blocking_result(
                "fetch_pr_by_url",
                move || github::client::fetch_single_pr(&o, &r, number),
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn launch_checkout_from_list_starts_for_the_selected_pr() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let mut app = App::new_test(crate::local::LocalRepo {
                root: std::path::PathBuf::from("/missing/repo"),
                owner: "owner".to_string(),
                repo: "repo".to_string(),
            });
            app.pull_requests = vec![test_pr()];
            app.screen = Screen::List;
            let mut bg_tasks = BgTasks::default();

            app.handle_launch_checkout_action(&mut bg_tasks);

            assert!(bg_tasks.local_checkout.is_some());
            bg_tasks.local_checkout.take().unwrap().abort();
        });
    }

    #[test]
    fn launch_checkout_prompts_for_a_remote_when_multiple_are_configured() {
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

        let mut app = App::new_test(crate::local::LocalRepo {
            root: dir.path().to_path_buf(),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        app.pull_requests = vec![test_pr()];
        app.screen = Screen::List;
        let mut bg_tasks = BgTasks::default();

        app.handle_launch_checkout_action(&mut bg_tasks);

        assert_eq!(app.active_overlay(), Some(OverlayState::FetchRemote));
        assert_eq!(app.fetch_remote_popup_labels(), ["origin", "upstream"]);
        assert!(bg_tasks.local_checkout.is_none());
    }

    #[tokio::test]
    async fn launch_checkout_uses_the_selected_remote() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

        let dir = tempfile::tempdir().unwrap();
        let origin = dir.path().join("origin.git");
        let upstream = dir.path().join("upstream.git");
        let git = |args: &[&str]| {
            let output = std::process::Command::new("git")
                .args(args)
                .current_dir(dir.path())
                .output()
                .unwrap();
            assert!(output.status.success());
        };
        git(&["init", "--bare", origin.to_str().unwrap()]);
        git(&["init", "--bare", upstream.to_str().unwrap()]);
        git(&["init", "-b", "main"]);
        git(&["remote", "add", "origin", origin.to_str().unwrap()]);
        git(&["remote", "add", "upstream", upstream.to_str().unwrap()]);

        let mut app = App::new_test(crate::local::LocalRepo {
            root: dir.path().to_path_buf(),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        app.pull_requests = vec![test_pr()];
        app.screen = Screen::Review(0);
        let mut bg_tasks = BgTasks::default();
        app.handle_launch_checkout_action(&mut bg_tasks);
        app.handle_fetch_remote_key(KeyEvent::new(KeyCode::Char('j'), KeyModifiers::NONE));
        app.handle_fetch_remote_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));

        assert_eq!(app.selected_fetch_remote.as_deref(), Some("upstream"));
        assert!(matches!(
            app.pending_action,
            Some(PendingAction::LaunchCheckout)
        ));
        let action = app.pending_action.take().unwrap();
        app.handle_pending_action(action, &mut bg_tasks);
        let error = bg_tasks
            .local_checkout
            .take()
            .unwrap()
            .await
            .unwrap()
            .unwrap_err()
            .to_string();
        assert!(error.contains("upstream"), "{error}");
    }

    #[test]
    fn launch_checkout_keeps_input_available_while_the_worktree_is_prepared() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let mut app = App::new_test(crate::local::LocalRepo {
                root: std::path::PathBuf::from("/missing/repo"),
                owner: "owner".to_string(),
                repo: "repo".to_string(),
            });
            app.pull_requests = vec![test_pr()];
            app.screen = Screen::Review(0);
            let mut bg_tasks = BgTasks::default();

            app.handle_launch_checkout_action(&mut bg_tasks);

            assert_eq!(app.blocking_operation(), None);
            assert!(app.local_checkout_loading());
            assert_eq!(
                app.launch_checkout_pr,
                Some(("owner".to_string(), "repo".to_string(), 1))
            );
            bg_tasks.local_checkout.take().unwrap().abort();
        });
    }

    #[test]
    fn launch_checkout_result_is_dropped_after_moving_to_another_pr() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let mut app = App::new_test(crate::local::LocalRepo {
                root: std::path::PathBuf::from("/missing/repo"),
                owner: "owner".to_string(),
                repo: "repo".to_string(),
            });
            let mut other = test_pr();
            other.number = 2;
            app.pull_requests = vec![test_pr(), other];
            app.screen = Screen::Review(1);
            app.start_operation(ActiveOperation::PreparingLaunchWorktree);
            app.launch_checkout_pr = Some(("owner".to_string(), "repo".to_string(), 1));
            app.post_checkout_action = Some(PostCheckoutAction::Agent);
            let mut bg_tasks = BgTasks {
                local_checkout: Some(tokio::spawn(async {
                    Ok((
                        Vec::new(),
                        MovedCodeMap::empty(),
                        std::path::PathBuf::from("/tmp/wt"),
                    ))
                })),
                ..BgTasks::default()
            };
            tokio::task::yield_now().await;

            app.handle_tick_event(&mut bg_tasks).await;

            assert!(!app.launch_agent);
            assert_eq!(app.worktree_path, None);
            assert_eq!(app.active_operation, None);
        });
    }

    #[test]
    fn launch_checkout_result_launches_the_agent_on_the_same_pr() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let mut app = App::new_test(crate::local::LocalRepo {
                root: std::path::PathBuf::from("/missing/repo"),
                owner: "owner".to_string(),
                repo: "repo".to_string(),
            });
            app.pull_requests = vec![test_pr()];
            app.screen = Screen::Review(0);
            app.start_operation(ActiveOperation::PreparingLaunchWorktree);
            app.launch_checkout_pr = Some(("owner".to_string(), "repo".to_string(), 1));
            app.post_checkout_action = Some(PostCheckoutAction::Agent);
            let mut bg_tasks = BgTasks {
                local_checkout: Some(tokio::spawn(async {
                    Ok((
                        Vec::new(),
                        MovedCodeMap::empty(),
                        std::path::PathBuf::from("/tmp/wt"),
                    ))
                })),
                ..BgTasks::default()
            };
            tokio::task::yield_now().await;

            app.handle_tick_event(&mut bg_tasks).await;

            assert!(app.launch_agent);
            assert_eq!(app.worktree_path, Some(std::path::PathBuf::from("/tmp/wt")));
        });
    }

    #[test]
    fn launch_checkout_rejects_a_pr_from_another_repository() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        let mut pr = test_pr();
        pr.repo = "other".to_string();
        app.pull_requests = vec![pr];
        app.screen = Screen::List;
        let mut bg_tasks = BgTasks::default();

        app.handle_launch_checkout_action(&mut bg_tasks);

        assert!(bg_tasks.local_checkout.is_none());
        assert_eq!(
            app.flash_message
                .as_ref()
                .map(|(message, _)| message.as_str()),
            Some("Cannot create a checkout for owner/other from the local owner/repo repository")
        );
    }

    #[test]
    fn stale_diff_cache_is_refetched_when_the_pr_head_changes() {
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
            let mut pr = test_pr();
            pr.head_oid = "current-head".to_string();
            app.pull_requests = vec![pr];
            app.screen = Screen::Review(0);
            let cache_key = ("owner".to_string(), "repo".to_string(), 1);
            app.diff_cache.insert(
                cache_key,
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
            let mut bg_tasks = BgTasks::default();

            app.handle_fetch_diff_action(0, &mut bg_tasks, false);

            assert!(app.diff_files.is_empty());
            assert!(bg_tasks.prefetch.is_some());
            assert!(bg_tasks.diff.is_none());
            bg_tasks.prefetch.take().unwrap().0.abort();
        });
    }

    fn test_pr() -> PullRequest {
        let mut pr = PullRequest::for_test("owner", "repo", 1);
        pr.title = "title".to_string();
        pr.author = "author".to_string();
        pr.is_author = true;
        pr
    }

    fn with_queued_blocking_tasks<T>(run: impl FnOnce() -> T) -> T {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .max_blocking_threads(1)
            .enable_all()
            .build()
            .unwrap();
        let (release, wait) = std::sync::mpsc::channel::<()>();
        let (started, ready) = std::sync::mpsc::channel();
        let blocker = runtime.spawn_blocking(move || {
            started.send(()).unwrap();
            let _ = wait.recv();
        });
        ready.recv().unwrap();
        let entered = runtime.enter();
        let result = run();
        drop(entered);
        drop(release);
        runtime.block_on(blocker).unwrap();
        result
    }

    fn checks_open_test_app() -> App {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        let mut pr = test_pr();
        pr.head_oid = "current-head".to_string();
        pr.checks_state = crate::types::ChecksState::Pending;
        app.pull_requests = vec![pr];
        app.loading = false;
        app.local_mode = false;
        app.tick_count = 1_000;
        app
    }

    fn open_pr_checks_request(
        app: &mut App,
        bg_tasks: &mut BgTasks,
    ) -> Option<Vec<super::super::run_tasks::PullRequestKey>> {
        with_queued_blocking_tasks(|| {
            let pr_key = ("owner".to_string(), "repo".to_string(), 1);
            bg_tasks.prefetch = Some((tokio::spawn(std::future::pending()), pr_key));
            app.open_review_pr(0);
            let action = app.pending_action.take().unwrap();
            app.handle_pending_action(action, bg_tasks);
            bg_tasks.prefetch.take().unwrap().0.abort();
            bg_tasks.checks.take().map(|(handle, keys)| {
                handle.abort();
                keys
            })
        })
    }

    #[test]
    fn opening_pr_reuses_fresh_checks_for_the_same_head() {
        let mut app = checks_open_test_app();
        let mut bg_tasks = BgTasks::default();
        bg_tasks.checks_refreshed_at.insert(
            ("owner".into(), "repo".into(), 1, "current-head".into()),
            999,
        );

        let request = open_pr_checks_request(&mut app, &mut bg_tasks);

        assert!(request.is_none());
    }

    #[test]
    fn opening_pr_waits_for_checks_cooldown() {
        let mut app = checks_open_test_app();
        let mut bg_tasks = BgTasks {
            checks_refresh_blocked_until: 1_100,
            ..BgTasks::default()
        };

        let request = open_pr_checks_request(&mut app, &mut bg_tasks);

        assert!(request.is_none());
        assert_eq!(bg_tasks.checks_refresh_blocked_until, 1_100);
    }

    #[test]
    fn opening_pr_fetches_checks_when_the_ttl_expires() {
        let mut app = checks_open_test_app();
        let mut bg_tasks = BgTasks::default();
        bg_tasks.checks_refreshed_at.insert(
            ("owner".into(), "repo".into(), 1, "current-head".into()),
            937,
        );

        let request = open_pr_checks_request(&mut app, &mut bg_tasks);

        assert_eq!(request, Some(vec![("owner".into(), "repo".into(), 1)]));
    }

    #[test]
    fn opening_pr_fetches_checks_for_an_unhydrated_head() {
        let mut app = checks_open_test_app();
        let mut bg_tasks = BgTasks::default();
        bg_tasks.checks_refreshed_at.insert(
            ("owner".into(), "repo".into(), 1, "previous-head".into()),
            999,
        );
        bg_tasks.last_failed_checks_refresh = 999;

        let request = open_pr_checks_request(&mut app, &mut bg_tasks);

        assert_eq!(request, Some(vec![("owner".into(), "repo".into(), 1)]));
    }

    #[test]
    fn opening_pr_preserves_an_in_flight_checks_request() {
        let mut app = checks_open_test_app();
        let (before, after) = with_queued_blocking_tasks(|| {
            let key = ("owner".to_string(), "repo".to_string(), 1);
            let handle = tokio::spawn(std::future::pending());
            let before = handle.id();
            let mut bg_tasks = BgTasks {
                prefetch: Some((tokio::spawn(std::future::pending()), key.clone())),
                checks: Some((handle, vec![key])),
                ..BgTasks::default()
            };
            app.open_review_pr(0);
            let action = app.pending_action.take().unwrap();

            app.handle_pending_action(action, &mut bg_tasks);

            bg_tasks.prefetch.take().unwrap().0.abort();
            let (handle, _) = bg_tasks.checks.take().unwrap();
            let after = handle.id();
            handle.abort();
            (before, after)
        });

        assert_eq!(after, before);
    }

    #[test]
    fn remote_view_of_a_cached_pr_stays_loading_until_its_own_shas_land() {
        use rui_core::remote_control::{CurrentView, RemoteCommand, RemoteReply, ReviewView};
        let mut app = checks_open_test_app();
        let mut next = test_pr();
        next.number = 2;
        next.head_oid = "head-2".into();
        app.pull_requests.push(next);
        app.diff_cache.insert(
            ("owner".into(), "repo".into(), 2),
            DiffCacheEntry {
                files: vec![DiffFile::from_status("src/cached.rs", "modified")],
                moved_code: MovedCodeMap::empty(),
                comments: Arc::new(HashMap::new()),
                pr_comments: Arc::new(Vec::new()),
                comments_loaded: true,
                head_sha: "head-2".into(),
                pr_node_id: None,
                ci_annotation_map: HashMap::new(),
            },
        );
        app.screen = Screen::Review(0);
        app.diff_loading = false;
        app.base_sha = Some("base-1".into());
        app.review.head_sha = Some("head-1".into());
        let view = |app: &mut App, bg_tasks: &mut BgTasks| -> ReviewView {
            match app.apply_remote_command(RemoteCommand::CurrentView, bg_tasks) {
                RemoteReply::View(CurrentView::Review(view)) => view,
                other => panic!("expected the review screen, got {other:?}"),
            }
        };

        let (opened, fetching) = with_queued_blocking_tasks(|| {
            let mut bg_tasks = BgTasks::default();
            app.apply_remote_command(RemoteCommand::OpenPr { pr: 2 }, &mut bg_tasks);
            let opened = view(&mut app, &mut bg_tasks);
            let action = app.pending_action.take().unwrap();
            app.handle_pending_action(action, &mut bg_tasks);
            let fetching = view(&mut app, &mut bg_tasks);
            if let Some((handle, _)) = bg_tasks.diff.take() {
                handle.abort();
            }
            if let Some((handle, _)) = bg_tasks.checks.take() {
                handle.abort();
            }
            (opened, fetching)
        });

        assert_eq!(opened.pr, 2);
        assert!(opened.diff_loading);
        assert_eq!((opened.base_sha, opened.head_sha), (None, None));
        assert!(fetching.diff_loading);
        assert_eq!(fetching.base_sha, None);
        assert_eq!(fetching.file.as_deref(), Some("src/cached.rs"));
    }

    #[test]
    fn scope_upgrade_refresh_waits_for_api_cooldown() {
        let mut app = checks_open_test_app();
        app.pr_list_scope = crate::types::PrListScope::Involved;
        app.pr_owner_filter = crate::types::PrOwnerFilter::single(crate::types::PrOwnerKind::Other);
        app.pr_list_refresh_after = 1_100;
        let mut bg_tasks = BgTasks::default();

        let scheduled = with_queued_blocking_tasks(|| {
            app.handle_refresh_pr_list_action(&mut bg_tasks);
            bg_tasks
                .pr_list
                .take()
                .map(|(handle, _)| handle.abort())
                .is_some()
        });

        assert!(!scheduled);
        assert!(app.pr_list_refresh_pending);
        assert_eq!(app.pr_list_refresh_after, 1_100);
        assert_eq!(app.pr_status_generation, 0);
    }

    #[test]
    fn build_pr_list_refresh_result_does_not_fetch_checks() {
        let checks_called = std::cell::Cell::new(false);

        let result = build_pr_list_refresh_result(
            || {
                Ok(github::client::PrListFetch {
                    prs: vec![test_pr()],
                    rate_limit: None,
                    fetched_at: 1,
                    scope: crate::types::PrListScope::Involved,
                })
            },
            |_| checks_called.set(true),
        )
        .unwrap();

        assert_eq!(result.prs.len(), 1);
        assert!(!checks_called.get());
    }

    #[test]
    fn opening_known_pr_by_url_preserves_list_search() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        app.pull_requests = vec![test_pr()];
        textarea_set(&mut app.search.text, "title");
        let mut bg_tasks = BgTasks::default();

        app.handle_fetch_pr_by_url_action(
            "owner".to_string(),
            "repo".to_string(),
            1,
            &mut bg_tasks,
        );
        app.leave_review_screen();

        assert_eq!(app.search.query(), "title");
    }

    #[test]
    fn opening_another_pr_from_review_does_not_replace_suspended_list_search() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        let mut second_pr = test_pr();
        second_pr.number = 2;
        app.pull_requests = vec![test_pr(), second_pr];
        textarea_set(&mut app.search.text, "title");
        app.suspend_list_search();
        app.screen = Screen::Review(0);
        textarea_set(&mut app.search.text, "src/lib.rs");
        let mut bg_tasks = BgTasks::default();

        app.handle_fetch_pr_by_url_action(
            "owner".to_string(),
            "repo".to_string(),
            2,
            &mut bg_tasks,
        );
        app.leave_review_screen();

        assert_eq!(app.search.query(), "title");
    }

    #[test]
    fn scope_upgrade_refresh_is_not_blocked_by_background_checks() {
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
            app.pr_list_scope = crate::types::PrListScope::Involved;
            app.pr_owner_filter =
                crate::types::PrOwnerFilter::single(crate::types::PrOwnerKind::Other);
            app.tick_count = 400;
            let mut bg_tasks = BgTasks {
                checks: Some((
                    tokio::spawn(async {
                        github::client::ChecksRefresh {
                            updates: Vec::new(),
                            rate_limit: None,
                        }
                    }),
                    Vec::new(),
                )),
                ..BgTasks::default()
            };

            app.handle_refresh_pr_list_action(&mut bg_tasks);

            assert!(bg_tasks.pr_list.is_some());
            assert!(!app.pr_list_refresh_pending);
            assert_eq!(app.pr_status_generation, 1);
            assert_eq!(app.last_pr_list_refresh, 400);
            bg_tasks.checks.take().unwrap().0.abort();
            bg_tasks.pr_list.take().unwrap().0.abort();
        });
    }

    #[test]
    fn refresh_pr_list_action_coalesces_while_a_refresh_is_running() {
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
            let mut bg_tasks = BgTasks {
                pr_list: Some((
                    tokio::spawn(async {
                        Ok(github::client::PrListFetch {
                            prs: Vec::new(),
                            rate_limit: None,
                            fetched_at: 1,
                            scope: crate::types::PrListScope::Involved,
                        })
                    }),
                    41,
                )),
                ..Default::default()
            };

            app.handle_refresh_pr_list_action(&mut bg_tasks);

            assert!(app.pr_list_refresh_pending);
            assert_eq!(bg_tasks.pr_list.as_ref().unwrap().1, 41);
        });
    }

    #[test]
    fn refresh_pr_list_action_coalesces_while_a_pr_mutation_is_running() {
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
            let merge = tokio::spawn(std::future::pending());
            let mut bg_tasks = BgTasks {
                merge: Some(merge),
                ..BgTasks::default()
            };

            app.handle_refresh_pr_list_action(&mut bg_tasks);

            assert!(app.pr_list_refresh_pending);
            assert!(bg_tasks.pr_list.is_none());
            bg_tasks.merge.take().unwrap().abort();
        });
    }
}
