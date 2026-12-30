use super::*;
use anyhow::Context;
use std::process::Stdio;
use tokio::io::AsyncWriteExt;

pub(super) struct DescriptionSummary {
    key: super::run_tasks::PullRequestKey,
    body: String,
    /// What the command reads on stdin: the body, optionally followed by the
    /// shape of the change.
    input: String,
    output: Option<std::result::Result<String, String>>,
    original_expanded: bool,
}

impl App {
    pub(super) fn request_description_summary(&mut self) {
        if self.local_mode {
            self.set_flash_message("Description summary is unavailable in local mode".into());
            return;
        }
        let Screen::Review(index) = self.screen else {
            return;
        };
        if self.config.review.description_summary_command.is_empty() {
            self.set_error_flash_message(
                "Configure review.description_summary_command first".into(),
            );
            return;
        }
        if self
            .description_summary
            .as_ref()
            .is_some_and(|summary| summary.output.is_none())
        {
            self.set_flash_message("Description summary is already running".into());
            return;
        }
        let Some(pr) = self.pull_requests.get(index) else {
            return;
        };
        if pr.body.trim().is_empty() {
            self.set_flash_message("This PR has no Description to summarize".into());
            return;
        }
        let includes_changes = self.config.review.description_summary_includes_changes;
        if includes_changes && self.diff_loading {
            self.set_flash_message("Wait for the diff to load before summarizing".into());
            return;
        }
        let input = if includes_changes {
            format!("{}\n\n{}", pr.body, self.description_summary_changes())
        } else {
            pr.body.clone()
        };
        self.description_summary = Some(DescriptionSummary {
            key: (pr.owner.clone(), pr.repo.clone(), pr.number),
            body: pr.body.clone(),
            input,
            output: None,
            original_expanded: self.description_source_visible,
        });
        self.close_markdown_preview();
        self.pr_panel_view = PrPanelView::Conversation;
        self.diff_focus = DiffFocus::DiffContent;
        self.reset_diff_scroll();
        self.versions.bump_comments();
    }

    /// Files, renames, and changed definitions, so the command can compare the
    /// stated intent with what changed. No diff text is included.
    fn description_summary_changes(&self) -> String {
        let files = self.diff_files();
        let mut out = String::from("---\n\n# Changes in this PR (listed by rui)\n\n## Files\n\n");
        for (index, file) in files.iter().enumerate() {
            let signal = self.file_signal(index);
            let mut parts = vec![
                file.status.clone(),
                format!("+{} -{}", file.added_count(), file.removed_count()),
            ];
            if file.generated {
                parts.push("generated".into());
            } else if file.truncated {
                parts.push("patch not loaded".into());
            } else {
                parts.push(format!("{} signal lines", signal.signal + signal.short));
                if signal.moved > 0 {
                    parts.push(format!("{} moved lines", signal.moved));
                }
                if signal.substitution > 0 {
                    parts.push(format!("{} renamed lines", signal.substitution));
                }
            }
            out.push_str(&format!("- `{}` ({})\n", file.path, parts.join(", ")));
        }
        let pr_substitutions = self.pr_substitutions();
        if !pr_substitutions.is_empty() {
            out.push_str("\n## Renames\n\n");
            for (old, new) in pr_substitutions.pairs() {
                out.push_str(&format!("- `{old}` → `{new}`\n"));
            }
        }
        let outline = crate::definition::build_symbol_outline(files, self.diff_ignore_whitespace);
        if !outline.is_empty() {
            out.push_str("\n## Changed definitions\n\n");
            for symbol in outline {
                let path = files
                    .get(symbol.file_index)
                    .map_or("", |file| file.path.as_str());
                out.push_str(&format!("- `{path}`: `{}`\n", symbol.signature.trim()));
            }
        }
        out
    }

    pub(crate) fn description_summary_output(
        &self,
        pr: &PullRequest,
    ) -> Option<Option<&std::result::Result<String, String>>> {
        self.description_summary
            .as_ref()
            .filter(|summary| {
                summary.key.0 == pr.owner
                    && summary.key.1 == pr.repo
                    && summary.key.2 == pr.number
                    && summary.body == pr.body
            })
            .map(|summary| summary.output.as_ref())
    }

    pub(crate) fn description_body_visible(&self, pr: &PullRequest) -> bool {
        !matches!(self.description_summary_output(pr), Some(Some(Ok(_))))
            || self
                .description_summary
                .as_ref()
                .is_some_and(|summary| summary.original_expanded)
    }

    pub(super) fn set_description_body_expanded(&mut self, expanded: bool) -> bool {
        if self.pr_panel_view != PrPanelView::Conversation
            || self.diff_focus != DiffFocus::DiffContent
        {
            return false;
        }
        let Screen::Review(index) = self.screen else {
            return false;
        };
        let Some(pr) = self.pull_requests.get(index) else {
            return false;
        };
        match self.description_summary_output(pr) {
            Some(Some(Ok(_))) => {}
            Some(_) if self.description_source_visible && expanded => {}
            _ => return false,
        }
        if let Some(summary) = self.description_summary.as_mut()
            && summary.original_expanded != expanded
        {
            summary.original_expanded = expanded;
            self.versions.bump_comments();
            self.reset_diff_scroll();
        }
        true
    }

    pub(super) async fn poll_description_summary(
        &mut self,
        tasks: &mut super::run_tasks::BgTasks,
    ) -> bool {
        if tasks
            .description_summary
            .as_ref()
            .is_some_and(|task| task.is_finished())
        {
            if let Some(task) = tasks.description_summary.take() {
                let result = match task.await {
                    Ok(result) => result.map_err(|error| format!("{error:#}")),
                    Err(error) => Err(format!("Summary task failed: {error}")),
                };
                if let Some(summary) = self.description_summary.as_mut() {
                    summary.output = Some(result);
                    self.versions.bump_comments();
                }
            }
            return true;
        }
        let Some(summary) = self.description_summary.as_ref() else {
            return false;
        };
        if summary.output.is_some() {
            return false;
        }
        if tasks.description_summary.is_none() {
            let command = self.config.review.description_summary_command.clone();
            let body = summary.input.clone();
            let root = self.local_repo.root.clone();
            tasks.description_summary = Some(tokio::spawn(async move {
                run_summary_command(&command, &body, &root).await
            }));
        }
        self.is_current_pr(&summary.key)
    }
}

async fn run_summary_command(
    command: &[String],
    body: &str,
    root: &std::path::Path,
) -> Result<String> {
    run_summary_command_with_timeout(command, body, root, std::time::Duration::from_secs(180)).await
}

async fn run_summary_command_with_timeout(
    command: &[String],
    body: &str,
    root: &std::path::Path,
    timeout: std::time::Duration,
) -> Result<String> {
    let (program, args) = command
        .split_first()
        .context("No summary command configured")?;
    let mut cmd = tokio::process::Command::new(program);
    cmd.args(args);
    if !root.as_os_str().is_empty() {
        cmd.current_dir(root);
    }
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .context("Could not start Description summary command")?;
    let mut stdin = child
        .stdin
        .take()
        .context("Summary command stdin unavailable")?;
    let operation = async {
        let write_input = async {
            stdin
                .write_all(body.as_bytes())
                .await
                .context("Could not send Description to summary command")?;
            drop(stdin);
            Ok::<_, anyhow::Error>(())
        };
        let read_output = async {
            child
                .wait_with_output()
                .await
                .context("Could not read summary command output")
        };
        let (_, output) = tokio::try_join!(write_input, read_output)?;
        if !output.status.success() {
            anyhow::bail!(
                "Summary command failed ({}): {}",
                output.status,
                String::from_utf8_lossy(&output.stderr).trim()
            );
        }
        let summary =
            String::from_utf8(output.stdout).context("Summary command output is not UTF-8")?;
        if summary.trim().is_empty() {
            anyhow::bail!("Summary command returned no text");
        }
        Ok(summary)
    };
    tokio::time::timeout(timeout, operation)
        .await
        .context("Description summary command timed out")?
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app() -> App {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: "/tmp".into(),
            owner: "owner".into(),
            repo: "repo".into(),
        });
        let mut pr = PullRequest::for_test("owner", "repo", 1);
        pr.body = "Description".into();
        app.pull_requests = vec![pr];
        app.screen = Screen::Review(0);
        app.config.review.description_summary_command = vec!["cat".into()];
        app
    }

    fn app_with_changes() -> App {
        let mut app = app();
        app.config.review.description_summary_includes_changes = true;
        app.diff_loading = false;
        app.diff_files = vec![
            crate::types::DiffFile::from_patch(
                "src/core.rs",
                "@@ -1,2 +1,2 @@\n-pub fn load_config() -> Config {\n+pub fn read_config() -> Config {\n     Config::default()",
                "modified",
            ),
            crate::types::DiffFile::from_patch(
                "src/main.rs",
                "@@ -1,1 +1,2 @@\n-    load_config();\n+    read_config();\n+    let retries = 3;",
                "modified",
            ),
        ];
        let mut large = crate::types::DiffFile::from_status("src/large.rs", "modified");
        large.truncated = true;
        app.diff_files.push(large);
        app
    }

    #[test]
    fn description_summary_sends_only_the_body_by_default() {
        let mut app = app();
        app.request_description_summary();
        let summary = app.description_summary.as_ref().unwrap();
        assert_eq!(summary.input, "Description");
    }

    #[test]
    fn description_summary_can_append_the_shape_of_the_change() {
        let mut app = app_with_changes();
        app.request_description_summary();
        let summary = app.description_summary.as_ref().unwrap();

        assert_eq!(summary.body, "Description");
        assert_eq!(
            summary.input,
            "Description\n\n\
             ---\n\n\
             # Changes in this PR (listed by rui)\n\n\
             ## Files\n\n\
             - `src/core.rs` (modified, +1 -1, 2 signal lines)\n\
             - `src/main.rs` (modified, +2 -1, 1 signal lines, 2 renamed lines)\n\
             - `src/large.rs` (modified, +0 -0, patch not loaded)\n\n\
             ## Renames\n\n\
             - `load_config` → `read_config`\n\n\
             ## Changed definitions\n\n\
             - `src/core.rs`: `pub fn read_config() -> Config {`\n"
        );
    }

    #[test]
    fn description_summary_waits_for_the_diff_when_changes_are_included() {
        let mut app = app_with_changes();
        app.diff_loading = true;
        app.request_description_summary();
        assert!(app.description_summary.is_none());
    }

    #[test]
    fn description_summary_shortcut_captures_body_and_opens_conversation() {
        let mut app = app();
        app.pending_prefix = Some(PendingPrefix::Agent);
        app.handle_review_pending_b_key(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Char('s'),
            crossterm::event::KeyModifiers::NONE,
        ));
        assert_eq!(app.pr_panel_view, PrPanelView::Conversation);
        let summary = app.description_summary.as_ref().unwrap();
        assert_eq!(summary.body, "Description");
        assert_eq!(summary.key, ("owner".into(), "repo".into(), 1));
    }

    #[tokio::test]
    async fn description_summary_passes_body_verbatim_and_keeps_arguments_literal() {
        let root = tempfile::tempdir().unwrap();
        let command = vec![
            "sh".into(),
            "-c".into(),
            "printf '%s\\n' \"$1\"; cat".into(),
            "summary".into(),
            "$(touch injected)".into(),
        ];
        let body = "# Description\n`code` $(touch injected)\n日本語";
        assert_eq!(
            run_summary_command(&command, body, root.path())
                .await
                .unwrap(),
            format!("$(touch injected)\n{body}")
        );
        assert!(!root.path().join("injected").exists());
    }

    #[tokio::test]
    async fn description_summary_rejects_failed_or_empty_output() {
        for script in ["echo failure >&2; echo partial; exit 1", "printf '  '"] {
            let command = vec!["sh".into(), "-c".into(), script.into()];
            assert!(
                run_summary_command(&command, "body", std::path::Path::new("/tmp"))
                    .await
                    .is_err()
            );
        }
    }

    #[tokio::test]
    async fn description_summary_reads_output_while_sending_large_input() {
        let command = vec![
            "sh".into(),
            "-c".into(),
            "head -c 131072 /dev/zero; cat".into(),
        ];
        let body = "description".repeat(20000);
        let output = run_summary_command(&command, &body, std::path::Path::new("/tmp"))
            .await
            .unwrap();
        assert!(output.ends_with(&body));
    }

    #[tokio::test]
    async fn description_summary_times_out() {
        let command = vec!["sleep".into(), "10".into()];
        let error = run_summary_command_with_timeout(
            &command,
            "",
            std::path::Path::new("/tmp"),
            std::time::Duration::from_millis(10),
        )
        .await
        .unwrap_err();
        assert!(error.to_string().contains("timed out"));
    }

    #[tokio::test]
    async fn description_summary_completion_does_not_open_another_pr_or_show_stale_body() {
        let mut app = app();
        app.request_description_summary();
        app.pull_requests
            .push(PullRequest::for_test("owner", "repo", 2));
        app.screen = Screen::Review(1);
        app.pr_panel_view = PrPanelView::Activity;
        let mut tasks = super::super::run_tasks::BgTasks::default();
        let task = tokio::spawn(async { Ok("Summary output".to_string()) });
        while !task.is_finished() {
            tokio::task::yield_now().await;
        }
        tasks.description_summary = Some(task);
        app.poll_description_summary(&mut tasks).await;
        assert_eq!(app.pr_panel_view, PrPanelView::Activity);
        assert!(
            app.description_summary_output(&app.pull_requests[1])
                .is_none()
        );
        assert!(
            app.description_summary_output(&app.pull_requests[0])
                .is_some()
        );
        app.pull_requests[0].body.push_str(" updated");
        assert!(
            app.description_summary_output(&app.pull_requests[0])
                .is_none()
        );
    }

    #[test]
    fn description_summary_folds_original_body_and_reopens_with_fold_keys() {
        use ratatui::{Terminal, backend::TestBackend};
        let mut app = app();
        app.loading = false;
        app.pull_requests[0].body = "Original body content".into();
        app.request_description_summary();
        app.description_summary.as_mut().unwrap().output = Some(Ok("Summary output".into()));
        let mut terminal = Terminal::new(TestBackend::new(120, 40)).unwrap();
        terminal.draw(|frame| app.draw(frame)).unwrap();
        let text = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect::<String>();
        assert!(text.contains("Summary output"), "{text}");
        assert!(!text.contains("Original body content"), "{text}");
        for (key, visible) in [('x', true), ('X', false)] {
            app.pending_prefix = Some(PendingPrefix::Fold);
            assert!(
                app.handle_review_pending_z_key(crossterm::event::KeyEvent::new(
                    crossterm::event::KeyCode::Char(key),
                    crossterm::event::KeyModifiers::NONE,
                ))
            );
            terminal.draw(|frame| app.draw(frame)).unwrap();
            let text = terminal
                .backend()
                .buffer()
                .content()
                .iter()
                .map(|cell| cell.symbol())
                .collect::<String>();
            assert_eq!(text.contains("Original body content"), visible, "{text}");
            assert!(text.contains("Summary output"), "{text}");
        }
        assert_eq!(app.pull_requests[0].body, "Original body content");
    }

    #[test]
    fn description_source_shortcut_expands_the_summarized_body() {
        let mut app = app();
        app.request_description_summary();
        app.description_summary.as_mut().unwrap().output = Some(Ok("Summary".into()));
        assert!(!app.description_body_visible(&app.pull_requests[0]));

        app.pending_prefix = Some(PendingPrefix::View);
        app.handle_review_pending_v_key(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Char('m'),
            crossterm::event::KeyModifiers::NONE,
        ));

        assert!(app.description_body_visible(&app.pull_requests[0]));
        assert!(matches!(
            app.description_summary_output(&app.pull_requests[0]),
            Some(Some(Ok(_)))
        ));
    }

    #[test]
    fn description_source_stays_visible_when_summary_finishes() {
        for summary_started in [false, true] {
            let mut app = app();
            app.pr_panel_view = PrPanelView::Conversation;
            if summary_started {
                app.request_description_summary();
            }
            app.pending_prefix = Some(PendingPrefix::View);
            app.handle_review_pending_v_key(crossterm::event::KeyEvent::new(
                crossterm::event::KeyCode::Char('m'),
                crossterm::event::KeyModifiers::NONE,
            ));
            if !summary_started {
                app.request_description_summary();
            }
            app.description_summary.as_mut().unwrap().output = Some(Ok("Summary".into()));

            assert!(app.description_body_visible(&app.pull_requests[0]));
        }
    }

    #[test]
    fn description_summary_keeps_pending_failed_and_updated_body_visible() {
        let mut app = app();
        assert!(app.description_body_visible(&app.pull_requests[0]));
        app.request_description_summary();
        assert!(app.description_body_visible(&app.pull_requests[0]));
        app.description_summary.as_mut().unwrap().output = Some(Err("Command failed".into()));
        assert!(app.description_body_visible(&app.pull_requests[0]));
        app.description_summary.as_mut().unwrap().output = Some(Ok("Summary".into()));
        assert!(!app.description_body_visible(&app.pull_requests[0]));
        app.pull_requests[0].body.push_str(" updated");
        assert!(app.description_body_visible(&app.pull_requests[0]));
        assert!(!app.set_description_body_expanded(false));
    }

    #[test]
    fn description_summary_rejects_missing_command_empty_body_and_local_mode() {
        for case in 0..3 {
            let mut app = app();
            match case {
                0 => app.config.review.description_summary_command.clear(),
                1 => app.pull_requests[0].body.clear(),
                _ => app.local_mode = true,
            }
            app.request_description_summary();
            assert!(app.description_summary.is_none());
            assert!(app.flash_message.is_some());
        }
    }
}
