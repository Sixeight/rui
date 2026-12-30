use std::collections::BTreeMap;

use super::*;
use crate::rex_status::{
    BlockedKind, BlockedPrompt, ProgramState, ProgramStatusReport, RexSnapshot, current_epoch,
    diff_wire_bytes, fnv1a_hash, join_id, report_from, sanitize_id_segment, sanitize_title,
    write_batch,
};

const DEFAULT_AGENT_APP: &str = "claude-code";

impl App {
    pub(super) fn rex_snapshot(&self) -> RexSnapshot {
        let task_log_open = self.task_log_open();
        let blocking = self.blocking_operation();
        RexSnapshot {
            title: Some(self.rex_root_title()),
            error_line: if task_log_open {
                None
            } else {
                self.error_message().map(str::to_string)
            },
            // `draw_blocking_loading` runs only while the task log is closed,
            // and it is painted after confirm popups.
            blocking: if task_log_open {
                None
            } else {
                blocking.map(ActiveOperation::label)
            },
            blocked: self.rex_blocked_prompt(),
            activity: self.rex_activity_label(if task_log_open { blocking } else { None }),
        }
    }

    pub(super) fn rex_records(&self) -> BTreeMap<Option<String>, ProgramStatusReport> {
        let mut records = BTreeMap::new();
        records.insert(None, report_from(&self.rex_snapshot()));

        let embedded = self.agent_terminal.borrow().as_ref().map(|agent| {
            let (items, apps) = agent.program_status_snapshot();
            (agent.title.clone(), items, apps)
        });
        let embedded_has_status = embedded
            .as_ref()
            .is_some_and(|(_, items, _)| !items.is_empty());

        let mut embedded_matched = false;
        let mut agents: Vec<(&String, &String)> = self.background_agent_states.iter().collect();
        agents.sort_by_key(|(a, _)| *a);

        let agent_app = self.rex_agent_app();
        for (identity, raw_state) in agents {
            let (base_id, fallback_title) = self.rex_agent_record_key_and_title(identity);
            if embedded_has_status
                && embedded
                    .as_ref()
                    .is_some_and(|(title, _, _)| title == identity)
            {
                embedded_matched = true;
                if let Some((_, items, apps)) = embedded.as_ref() {
                    insert_embedded_records(
                        &mut records,
                        &base_id,
                        &fallback_title,
                        Some(agent_app.as_str()),
                        items,
                        apps,
                    );
                }
                continue;
            }

            let Some(state) = parse_background_agent_state(raw_state) else {
                continue;
            };
            records.insert(
                Some(base_id.clone()),
                ProgramStatusReport {
                    id: Some(base_id),
                    app: Some(agent_app.clone()),
                    state,
                    kind: None,
                    progress: None,
                    title: Some(sanitize_title(&fallback_title)),
                    msg: None,
                },
            );
        }

        if embedded_has_status
            && !embedded_matched
            && let Some((title, items, apps)) = embedded.as_ref()
        {
            insert_embedded_records(&mut records, "terminal", title, None, items, apps);
        }

        records
    }

    pub(super) fn emit_rex_status_if_changed(
        &mut self,
        out: &mut impl std::io::Write,
        in_tmux: bool,
    ) {
        let next = self.rex_records();
        let epoch = current_epoch();
        let bytes = diff_wire_bytes(
            self.rex_sync.status_epoch,
            self.rex_sync.status_sent.as_ref(),
            epoch,
            &next,
            in_tmux,
        );
        if bytes.is_empty() {
            return;
        }
        if write_batch(out, &bytes).is_ok() {
            self.rex_sync.status_sent = Some(next);
            self.rex_sync.status_epoch = epoch;
        }
    }

    fn rex_root_title(&self) -> String {
        let repo = format!("{}/{}", self.local_repo.owner, self.local_repo.repo);
        if self.local_mode {
            return repo;
        }
        if let Screen::Review(index) = self.screen
            && let Some(pr) = self.pull_requests.get(index)
        {
            return format!("{}/{} #{}", pr.owner, pr.repo, pr.number);
        }
        repo
    }

    fn rex_agent_app(&self) -> String {
        let cli = self.agent_backend_spec().cli;
        match cli.resolved_preset() {
            rui_core::agent_cli::ResolvedAgentCliPreset::Claude => DEFAULT_AGENT_APP.to_string(),
            rui_core::agent_cli::ResolvedAgentCliPreset::Codex => "codex".to_string(),
            rui_core::agent_cli::ResolvedAgentCliPreset::Antigravity => "antigravity".to_string(),
            rui_core::agent_cli::ResolvedAgentCliPreset::Opencode => "opencode".to_string(),
            rui_core::agent_cli::ResolvedAgentCliPreset::Custom => cli
                .program_name()
                .and_then(|program| {
                    std::path::Path::new(program)
                        .file_stem()
                        .or_else(|| std::path::Path::new(program).file_name())
                        .and_then(|s| s.to_str())
                })
                .map(sanitize_id_segment)
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "agent".to_string()),
        }
    }

    fn rex_agent_record_key_and_title(&self, identity: &str) -> (String, String) {
        if rui_core::background_agent::is_repo_agent(identity) {
            return ("agents/repo".to_string(), "Repository".to_string());
        }
        if let Some((owner, repo, number)) =
            rui_core::background_agent::agent_pull_request(identity)
            && let Some(pr) = self
                .pull_requests
                .iter()
                .find(|pr| pr.number == number && pr.owner == owner && pr.repo == repo)
        {
            let same_repo = pr.owner == self.local_repo.owner && pr.repo == self.local_repo.repo;
            let id = if same_repo {
                format!("agents/pr-{}", pr.number)
            } else {
                format!(
                    "agents/pr-{:08x}-{}",
                    fnv1a_hash(identity.as_bytes()),
                    pr.number
                )
            };
            let title = if same_repo {
                format!("PR #{}", pr.number)
            } else {
                format!("{}/{} #{}", pr.owner, pr.repo, pr.number)
            };
            return (id, title);
        }
        if let Some((path, branch)) = self
            .local_worktrees
            .iter()
            .find(|(path, _)| super::background_agent::worktree_agent_identity(path) == identity)
        {
            let hash = fnv1a_hash(path.to_string_lossy().as_bytes());
            let title = if branch.is_empty() {
                path.file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_else(|| identity.to_string())
            } else {
                branch.clone()
            };
            return (format!("agents/wt-{hash:08x}"), title);
        }
        let slug = sanitize_id_segment(identity);
        let id = format!(
            "agents/{}-{:08x}",
            slug.chars().take(20).collect::<String>(),
            fnv1a_hash(identity.as_bytes())
        );
        (id, identity.to_string())
    }

    fn rex_blocked_prompt(&self) -> Option<BlockedPrompt> {
        Some(match self.active_overlay()? {
            OverlayState::CloseConfirm => BlockedPrompt {
                kind: BlockedKind::Permission,
                msg: "Close PR?",
            },
            OverlayState::MergePopup => BlockedPrompt {
                kind: BlockedKind::Permission,
                msg: "Merge PR?",
            },
            OverlayState::BackgroundAgentStopConfirm => BlockedPrompt {
                kind: BlockedKind::Permission,
                msg: "Stop background agent?",
            },
            OverlayState::LeaveReviewConfirm => self.rex_leave_prompt(),
            OverlayState::DraftConfirm => BlockedPrompt {
                kind: BlockedKind::Question,
                msg: self.rex_draft_prompt(),
            },
            OverlayState::RerequestConfirm => BlockedPrompt {
                kind: BlockedKind::Question,
                msg: "Re-request review?",
            },
            OverlayState::SubmitPopup => BlockedPrompt {
                kind: BlockedKind::Question,
                msg: "Submit review?",
            },
            _ => return None,
        })
    }

    fn rex_leave_prompt(&self) -> BlockedPrompt {
        if self.leave_review_confirm() == Some(LeaveReview::App) {
            BlockedPrompt {
                kind: BlockedKind::Permission,
                msg: "Quit rui?",
            }
        } else if !self.pending_review_comments().is_empty() {
            BlockedPrompt {
                kind: BlockedKind::Permission,
                msg: "Discard pending review?",
            }
        } else {
            BlockedPrompt {
                kind: BlockedKind::Question,
                msg: "Leave review?",
            }
        }
    }

    fn rex_draft_prompt(&self) -> &'static str {
        if let Some(target) = self.draft_confirm_target() {
            return if target.make_draft {
                "Convert to draft?"
            } else {
                "Mark as ready?"
            };
        }
        if self
            .pull_requests()
            .get(self.selected_index())
            .is_some_and(|pr| pr.draft)
        {
            "Mark as ready?"
        } else {
            "Convert to draft?"
        }
    }

    fn rex_activity_label(
        &self,
        covered_blocking: Option<ActiveOperation>,
    ) -> Option<&'static str> {
        if let Some(operation) = covered_blocking {
            return Some(operation.label());
        }
        if let Some(operation) = self
            .background_operation()
            .filter(|op| *op != ActiveOperation::RefreshingLocalChanges)
        {
            return Some(operation.label());
        }
        if self.is_loading() {
            return Some("Loading review requests");
        }
        if self.is_diff_loading() {
            return Some("Loading diff");
        }
        if self.is_line_commit_loading() {
            return Some("Finding commit");
        }
        if self.is_raw_diff_loading() {
            return Some("Loading full diff");
        }
        if self.is_ci_checks_loading() {
            return Some("Loading CI checks");
        }
        if self.is_annotation_computing_any() {
            return Some("Computing annotations");
        }
        if self.is_content_loading() {
            return Some("Loading content");
        }
        None
    }
}

fn should_forward_agent_state(state: ProgramState) -> bool {
    matches!(
        state,
        ProgramState::Blocked | ProgramState::Error | ProgramState::Done
    )
}

fn parse_background_agent_state(state: &str) -> Option<ProgramState> {
    let parsed = match state {
        "idle" => ProgramState::Idle,
        "working" => ProgramState::Working,
        "done" => ProgramState::Done,
        "blocked" => ProgramState::Blocked,
        "error" => ProgramState::Error,
        _ => return None,
    };
    should_forward_agent_state(parsed).then_some(parsed)
}

fn insert_embedded_records(
    out: &mut BTreeMap<Option<String>, ProgramStatusReport>,
    base_id: &str,
    fallback_title: &str,
    fallback_app: Option<&str>,
    items: &[crate::rex_status::ReceivedProgramStatus],
    apps: &[(String, Option<String>)],
) {
    let app_for = |id: &str| -> Option<String> {
        apps.iter()
            .find(|(key, _)| key == id)
            .and_then(|(_, app)| app.clone())
            .or_else(|| fallback_app.map(str::to_string))
    };

    for item in items {
        if !should_forward_agent_state(item.state) {
            continue;
        }
        let Some(full_id) = join_id(base_id, &item.id) else {
            continue;
        };
        let title = item.title.clone().or_else(|| {
            if item.id.is_empty() {
                let sanitized = sanitize_title(fallback_title);
                (!sanitized.is_empty()).then_some(sanitized)
            } else {
                None
            }
        });
        out.insert(
            Some(full_id.clone()),
            ProgramStatusReport {
                id: Some(full_id),
                app: app_for(&item.id),
                state: item.state,
                kind: item.kind,
                progress: item.progress,
                title,
                msg: item.msg.clone(),
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rex_status::{
        BlockedKind, EPOCH_TEST_LOCK, ProgramState, ProgramStatusReport,
        notify_terminal_left_with_tmux,
    };
    use base64::Engine;
    use base64::engine::general_purpose::STANDARD;

    fn local_repo() -> LocalRepo {
        LocalRepo {
            root: std::path::PathBuf::from("/tmp/rui-test"),
            owner: "Sixeight".to_string(),
            repo: "rui".to_string(),
        }
    }

    fn quiet_app() -> App {
        let mut app = App::new_test(local_repo());
        app.loading = false;
        app
    }

    fn status_of(app: &App) -> ProgramStatusReport {
        report_from(&app.rex_snapshot())
    }

    fn assert_status(app: &App, state: ProgramState, kind: Option<BlockedKind>, msg: Option<&str>) {
        let report = status_of(app);
        assert_eq!(report.state, state, "{report:?}");
        assert_eq!(report.kind, kind, "{report:?}");
        assert_eq!(report.msg.as_deref(), msg, "{report:?}");
    }

    fn pending_comment() -> PendingReviewComment {
        PendingReviewComment {
            id: 1,
            path: "a.rs".into(),
            line: Some(1),
            side: "RIGHT".into(),
            body: "note".into(),
            start_line: None,
            start_side: None,
            in_reply_to: None,
        }
    }

    fn expected_root_title_b64() -> String {
        STANDARD.encode("Sixeight/rui")
    }

    #[test]
    fn close_confirm_outranks_posting_comment() {
        let mut app = quiet_app();
        app.loading = true;
        app.close_confirm = true;
        app.active_operation = Some(ActiveOperation::PostingComment);
        assert_status(
            &app,
            ProgramState::Blocked,
            Some(BlockedKind::Permission),
            Some("Close PR?"),
        );
    }

    #[test]
    fn diff_loading_reports_loading_diff() {
        let mut app = quiet_app();
        app.diff_loading = true;
        assert_status(&app, ProgramState::Working, None, Some("Loading diff"));
    }

    #[test]
    fn blocking_operation_outranks_close_confirm() {
        let mut app = quiet_app();
        app.loading = true;
        app.close_confirm = true;
        app.active_operation = Some(ActiveOperation::PostingComment);
        app.local_checkout_operation = Some(ActiveOperation::LoadingWorktreeDiff);
        assert_status(
            &app,
            ProgramState::Working,
            None,
            Some("Loading local diff"),
        );
    }

    #[test]
    fn posting_comment_outranks_diff_loading() {
        let mut app = quiet_app();
        app.diff_loading = true;
        app.bg_refreshing = true;
        app.active_operation = Some(ActiveOperation::PostingComment);
        assert_status(&app, ProgramState::Working, None, Some("Posting comment"));
    }

    #[test]
    fn background_and_local_refresh_stay_idle() {
        let mut app = quiet_app();
        app.bg_refreshing = true;
        assert_status(&app, ProgramState::Idle, None, None);

        app.active_operation = Some(ActiveOperation::RefreshingLocalChanges);
        assert_status(&app, ProgramState::Idle, None, None);

        // Initial startup loading still reports Working even when bg_refreshing is true.
        app.loading = true;
        assert_status(
            &app,
            ProgramState::Working,
            None,
            Some("Loading review requests"),
        );
    }

    #[test]
    fn root_title_includes_pr_number_in_review_screen() {
        let mut app = quiet_app();
        assert_eq!(status_of(&app).title.as_deref(), Some("Sixeight/rui"));

        app.pull_requests = vec![PullRequest::for_test("Sixeight", "rui", 42)];
        app.screen = Screen::Review(0);
        assert_eq!(status_of(&app).title.as_deref(), Some("Sixeight/rui #42"));
    }

    #[test]
    fn loading_sources_use_stable_labels() {
        let mut diff = quiet_app();
        diff.line_commit_loading = true;
        diff.raw_diff_loading = true;
        assert_status(&diff, ProgramState::Working, None, Some("Finding commit"));

        let mut raw = quiet_app();
        raw.raw_diff_loading = true;
        assert_status(&raw, ProgramState::Working, None, Some("Loading full diff"));

        let mut checks = quiet_app();
        checks.screen = Screen::Review(0);
        checks.pull_requests = vec![PullRequest::for_test("o", "r", 1)];
        checks.ci_popup.open = true;
        assert_status(
            &checks,
            ProgramState::Working,
            None,
            Some("Loading CI checks"),
        );

        let annotations = quiet_app();
        annotations
            .annotation_computing
            .borrow_mut()
            .insert(AnnotatedDiffKey {
                file_index: 0,
                file_version: 0,
                comments_version: 0,
                ci_version: 0,
                ignore_whitespace: false,
                show_comments: true,
                hide_resolved: true,
                review_mode: false,
                adaptive_context: true,
            });
        assert_status(
            &annotations,
            ProgramState::Working,
            None,
            Some("Computing annotations"),
        );

        let content = quiet_app();
        content
            .snippet_fetch_queue
            .borrow_mut()
            .push("https://example.invalid/blob".to_string());
        assert_status(
            &content,
            ProgramState::Working,
            None,
            Some("Loading content"),
        );

        let startup = App::new_test(local_repo());
        assert!(startup.is_loading());
        assert_status(
            &startup,
            ProgramState::Working,
            None,
            Some("Loading review requests"),
        );
    }

    #[test]
    fn error_first_line_outranks_confirm_and_work() {
        let mut app = quiet_app();
        app.error_message = Some("disk full\nretry later".to_string());
        app.close_confirm = true;
        app.local_checkout_operation = Some(ActiveOperation::LoadingWorktreeDiff);
        assert_status(&app, ProgramState::Error, None, Some("disk full"));

        app.error_message = Some(" \nhidden".to_string());
        assert_status(&app, ProgramState::Error, None, Some("Error"));
    }

    #[test]
    fn task_log_hides_the_error_and_the_please_wait_popup() {
        let mut app = quiet_app();
        app.error_message = Some("disk full".to_string());
        app.task_log.open = true;
        app.diff_loading = true;
        assert_status(&app, ProgramState::Working, None, Some("Loading diff"));

        app.local_checkout_operation = Some(ActiveOperation::LoadingWorktreeDiff);
        app.leave_review_confirm = Some(LeaveReview::App);
        assert_status(
            &app,
            ProgramState::Blocked,
            Some(BlockedKind::Permission),
            Some("Quit rui?"),
        );

        app.leave_review_confirm = None;
        app.close_confirm = true;
        assert_status(
            &app,
            ProgramState::Working,
            None,
            Some("Loading local diff"),
        );
    }

    #[test]
    fn help_covers_a_close_confirm() {
        let mut app = quiet_app();
        app.help.open = true;
        app.close_confirm = true;
        app.comment_editing = true;
        assert_status(&app, ProgramState::Idle, None, None);
    }

    #[test]
    fn confirm_overlays_use_fixed_prompts() {
        let mut merge = quiet_app();
        merge.merge_state.open = true;
        assert_status(
            &merge,
            ProgramState::Blocked,
            Some(BlockedKind::Permission),
            Some("Merge PR?"),
        );

        let mut stop = quiet_app();
        stop.background_agent_stop_target = Some(("agent".to_string(), 1));
        assert_status(
            &stop,
            ProgramState::Blocked,
            Some(BlockedKind::Permission),
            Some("Stop background agent?"),
        );

        let mut again = quiet_app();
        again.rerequest_confirm = true;
        assert_status(
            &again,
            ProgramState::Blocked,
            Some(BlockedKind::Question),
            Some("Re-request review?"),
        );

        let mut submit = quiet_app();
        submit.submit_state.open = true;
        assert_status(
            &submit,
            ProgramState::Blocked,
            Some(BlockedKind::Question),
            Some("Submit review?"),
        );
    }

    #[test]
    fn leave_review_prompts_follow_the_target_and_pending_comments() {
        let mut app = quiet_app();
        app.review.pending_comments.push(pending_comment());
        app.leave_review_confirm = Some(LeaveReview::App);
        assert_status(
            &app,
            ProgramState::Blocked,
            Some(BlockedKind::Permission),
            Some("Quit rui?"),
        );

        app.leave_review_confirm = Some(LeaveReview::Screen);
        assert_status(
            &app,
            ProgramState::Blocked,
            Some(BlockedKind::Permission),
            Some("Discard pending review?"),
        );

        app.review.pending_comments.clear();
        assert_status(
            &app,
            ProgramState::Blocked,
            Some(BlockedKind::Question),
            Some("Leave review?"),
        );

        app.leave_review_confirm = Some(LeaveReview::ReviewMode);
        assert_status(
            &app,
            ProgramState::Blocked,
            Some(BlockedKind::Question),
            Some("Leave review?"),
        );
    }

    #[test]
    fn draft_confirm_follows_the_selected_pr() {
        let mut app = quiet_app();
        app.pull_requests = vec![PullRequest::for_test("o", "r", 1)];
        app.draft_confirm = true;
        assert_status(
            &app,
            ProgramState::Blocked,
            Some(BlockedKind::Question),
            Some("Convert to draft?"),
        );

        app.pull_requests[0].draft = true;
        assert_status(
            &app,
            ProgramState::Blocked,
            Some(BlockedKind::Question),
            Some("Mark as ready?"),
        );
    }

    #[test]
    fn background_agents_skip_working_and_emit_actionable_states_with_clear() {
        let _guard = EPOCH_TEST_LOCK
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let mut app = quiet_app();
        app.pull_requests = vec![PullRequest::for_test("Sixeight", "rui", 12)];
        let identity = super::background_agent::agent_identity("Sixeight", "rui", 12);
        app.background_agent_states
            .insert(identity.clone(), "working".to_string());

        // Background working agent stays quiet on the outer terminal.
        let mut buf = Vec::new();
        app.emit_rex_status_if_changed(&mut buf, false);
        let text = String::from_utf8(buf).unwrap();
        assert!(!text.contains("agents/pr-12"));

        // Transition to blocked emits only the child record.
        app.background_agent_states
            .insert(identity.clone(), "blocked".to_string());
        let mut buf = Vec::new();
        app.emit_rex_status_if_changed(&mut buf, false);
        let text = String::from_utf8(buf).unwrap();
        assert!(!text.contains("app=rui"));
        assert!(text.contains("app=claude-code:state=blocked:id=agents/pr-12"));
        assert!(text.contains(&format!("title={}", STANDARD.encode("PR #12"))));

        // Transition to done updates the child record.
        app.background_agent_states
            .insert(identity.clone(), "done".to_string());
        let mut buf = Vec::new();
        app.emit_rex_status_if_changed(&mut buf, false);
        let text = String::from_utf8(buf).unwrap();
        assert!(!text.contains("app=rui"));
        assert!(text.contains("app=claude-code:state=done:id=agents/pr-12"));

        // Returning to working clears the outer child record.
        app.background_agent_states
            .insert(identity.clone(), "working".to_string());
        let mut buf = Vec::new();
        app.emit_rex_status_if_changed(&mut buf, false);
        assert_eq!(buf, b"\x1b]7501;state=clear:id=agents/pr-12\x1b\\");
    }

    #[test]
    fn embedded_terminal_status_overrides_matching_background_agent_and_skips_working_subrecords() {
        let _guard = EPOCH_TEST_LOCK
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let mut app = quiet_app();
        app.pull_requests = vec![PullRequest::for_test("Sixeight", "rui", 7)];
        let identity = super::background_agent::agent_identity("Sixeight", "rui", 7);
        app.background_agent_states
            .insert(identity.clone(), "working".to_string());

        let mut command = portable_pty::CommandBuilder::new("/bin/sh");
        command.args(["-c", "read line"]);
        let mut agent =
            super::agent_terminal::AgentTerminal::start(command, identity, 40, 8).unwrap();
        agent.inject_vt_for_test(
            b"\x1b]7501;state=blocked:kind=permission:progress=60:app=claude-code:msg=UnVuIHRlc3RzPw==\x1b\\\
              \x1b]7501;state=working:id=cargo/test:msg=UnVubmluZw==\x1b\\\
              \x1b]7501;state=error:id=cargo/lint:msg=RmFpbGVk\x1b\\",
        );
        *app.agent_terminal.borrow_mut() = Some(agent);

        let records = app.rex_records();
        let root_agent = records.get(&Some("agents/pr-7".to_string())).unwrap();
        assert_eq!(root_agent.state, ProgramState::Blocked);
        assert_eq!(root_agent.kind, Some(BlockedKind::Permission));
        assert_eq!(root_agent.progress, Some(60));
        assert_eq!(root_agent.title.as_deref(), Some("PR #7"));
        assert_eq!(root_agent.msg.as_deref(), Some("Run tests?"));

        assert!(!records.contains_key(&Some("agents/pr-7/cargo/test".to_string())));

        let sub = records
            .get(&Some("agents/pr-7/cargo/lint".to_string()))
            .unwrap();
        assert_eq!(sub.state, ProgramState::Error);
        assert_eq!(sub.app.as_deref(), Some("claude-code"));
        assert_eq!(sub.msg.as_deref(), Some("Failed"));
    }

    #[test]
    fn emit_writes_a_changed_report_and_retries_after_a_failed_write() {
        let _guard = EPOCH_TEST_LOCK
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let mut app = quiet_app();
        let mut broken = BrokenWrite;
        app.emit_rex_status_if_changed(&mut broken, false);
        assert!(app.rex_sync.status_sent.is_none());

        let idle_seq = format!(
            "\x1b]7501;app=rui:state=idle:title={}\x1b\\",
            expected_root_title_b64()
        );
        let mut buf = Vec::new();
        app.emit_rex_status_if_changed(&mut buf, false);
        assert_eq!(buf, idle_seq.as_bytes());
        app.emit_rex_status_if_changed(&mut buf, false);
        assert_eq!(buf, idle_seq.as_bytes());

        app.diff_loading = true;
        app.emit_rex_status_if_changed(&mut buf, false);
        let working_seq = format!(
            "{idle_seq}\x1b]7501;app=rui:state=working:title={}:msg=TG9hZGluZyBkaWZm\x1b\\",
            expected_root_title_b64()
        );
        assert_eq!(buf, working_seq.as_bytes());
    }

    #[test]
    fn emit_rewrites_the_same_report_after_the_terminal_epoch_advances() {
        let _guard = EPOCH_TEST_LOCK
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let mut app = quiet_app();
        let mut buf = Vec::new();
        app.emit_rex_status_if_changed(&mut buf, false);
        let once = buf.len();
        app.emit_rex_status_if_changed(&mut buf, false);
        assert_eq!(buf.len(), once);

        notify_terminal_left_with_tmux(&mut Vec::new(), false);
        app.emit_rex_status_if_changed(&mut buf, false);
        assert_eq!(buf.len(), once * 2);
        let expected_tail = format!(
            "\x1b]7501;app=rui:state=idle:title={}\x1b\\",
            expected_root_title_b64()
        );
        assert!(buf.ends_with(expected_tail.as_bytes()));
        assert_eq!(
            app.rex_sync.status_epoch,
            crate::rex_status::current_epoch()
        );
    }

    #[test]
    fn emit_wraps_with_tmux_passthrough_when_in_tmux() {
        let _guard = EPOCH_TEST_LOCK
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let mut app = quiet_app();
        let mut buf = Vec::new();
        app.emit_rex_status_if_changed(&mut buf, true);
        let expected = format!(
            "\x1bPtmux;\x1b\x1b]7501;app=rui:state=idle:title={}\x1b\x1b\\\x1b\\",
            expected_root_title_b64()
        );
        assert_eq!(buf, expected.as_bytes());
    }

    #[test]
    fn rex_records_report_configured_agent_app_name() {
        let mut app = quiet_app();
        let owner = app.local_repo.owner.clone();
        let repo = app.local_repo.repo.clone();
        app.pull_requests
            .push(PullRequest::for_test(&owner, &repo, 12));
        app.background_agent_states.insert(
            rui_core::background_agent::agent_identity(&owner, &repo, 12),
            "blocked".into(),
        );

        for (command, expected_app) in [
            (vec![], "claude-code"),
            (vec!["codex".into()], "codex"),
            (vec!["agy".into()], "antigravity"),
            (vec!["opencode".into()], "opencode"),
            (vec!["/opt/bin/my-agent".into()], "my-agent"),
        ] {
            app.config.agent.command = command;
            let records = app.rex_records();
            let rec = records
                .get(&Some("agents/pr-12".to_string()))
                .expect("agent record");
            assert_eq!(rec.app.as_deref(), Some(expected_app));
        }
    }

    struct BrokenWrite;

    impl std::io::Write for BrokenWrite {
        fn write(&mut self, _buf: &[u8]) -> std::io::Result<usize> {
            Err(std::io::Error::other("closed"))
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
}
