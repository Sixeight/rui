use std::io::Write;

use super::*;
use crate::rex_resume::{
    ResumeTarget, ResumeToken, active_token, current_epoch, encode_clear, encode_report,
    unix_timestamp_secs, write_batch,
};

const PROGRAM_NAME: &str = "rui";

impl App {
    pub(super) fn rex_resume_target(&self) -> Option<ResumeTarget> {
        let cwd = self.resume_cwd.as_deref()?;
        if !cwd.is_absolute() {
            return None;
        }
        let cwd = cwd.to_str()?.to_string();
        if cwd.chars().any(char::is_control) {
            return None;
        }

        let mut argv = vec![PROGRAM_NAME.to_string()];
        if self.local_mode {
            argv.push("--local".to_string());
        } else if self.startup_pr_mode
            && let Some(target_arg) = self.rex_startup_pr_arg()
        {
            argv.push(target_arg);
        }

        Some(ResumeTarget {
            argv,
            cwd: Some(cwd),
        })
    }

    fn rex_startup_pr_arg(&self) -> Option<String> {
        let (owner, repo, number) = match self.screen {
            Screen::Review(idx) => self
                .pull_requests
                .get(idx)
                .map(|pr| (pr.owner.as_str(), pr.repo.as_str(), pr.number))
                .or_else(|| {
                    self.startup_pr_target
                        .as_ref()
                        .map(|(o, r, n)| (o.as_str(), r.as_str(), *n))
                }),
            Screen::List => self
                .startup_pr_target
                .as_ref()
                .map(|(o, r, n)| (o.as_str(), r.as_str(), *n)),
        }?;

        if owner == self.local_repo.owner && repo == self.local_repo.repo {
            Some(number.to_string())
        } else {
            Some(format!("https://github.com/{owner}/{repo}/pull/{number}"))
        }
    }

    pub(super) fn emit_rex_resume_if_changed(&mut self, out: &mut impl Write) {
        let Some(token) = active_token() else {
            return;
        };
        let Some(now) = unix_timestamp_secs() else {
            return;
        };
        self.emit_rex_resume_if_changed_with(out, std::process::id(), now, &token);
    }

    pub(super) fn clear_rex_resume(&mut self, out: &mut impl Write) {
        let Some(token) = active_token() else {
            return;
        };
        let Some(now) = unix_timestamp_secs() else {
            return;
        };
        self.clear_rex_resume_with(out, std::process::id(), now, &token);
    }

    fn emit_rex_resume_if_changed_with(
        &mut self,
        out: &mut impl Write,
        pid: u32,
        now: u64,
        token: &ResumeToken,
    ) {
        let epoch = current_epoch();
        let next = self.rex_resume_target();
        if self.rex_sync.resume_epoch == epoch && self.rex_sync.resume_sent == next {
            return;
        }
        let time = now.max(self.rex_sync.resume_last_time);

        if let Some(target) = next
            && let Some(bytes) = encode_report(pid, time, &target, token)
        {
            if write_batch(out, &bytes).is_ok() {
                self.rex_sync.resume_sent = Some(target);
                self.rex_sync.resume_epoch = epoch;
                self.rex_sync.resume_last_time = time;
            }
            return;
        }

        // Spec: if the command becomes unreportable (invalid or over limit),
        // clear the previous record so an outdated command is not resumed.
        if self.rex_sync.resume_sent.is_some()
            && let Some(bytes) = encode_clear(pid, time, token)
            && write_batch(out, &bytes).is_ok()
        {
            self.rex_sync.resume_sent = None;
            self.rex_sync.resume_epoch = epoch;
            self.rex_sync.resume_last_time = time;
        }
    }

    fn clear_rex_resume_with(
        &mut self,
        out: &mut impl Write,
        pid: u32,
        now: u64,
        token: &ResumeToken,
    ) {
        let time = now.max(self.rex_sync.resume_last_time);
        if let Some(bytes) = encode_clear(pid, time, token)
            && write_batch(out, &bytes).is_ok()
        {
            self.rex_sync.resume_sent = None;
            self.rex_sync.resume_last_time = time;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rex_resume::{EPOCH_TEST_LOCK, notify_terminal_left};

    fn local_repo() -> LocalRepo {
        LocalRepo {
            root: std::path::PathBuf::from("/tmp/rui-test"),
            owner: "Sixeight".to_string(),
            repo: "rui".to_string(),
        }
    }

    fn token() -> ResumeToken {
        ResumeToken::new("dummy-token-replace-me".to_string()).unwrap()
    }

    struct BrokenWrite;

    impl Write for BrokenWrite {
        fn write(&mut self, _buf: &[u8]) -> std::io::Result<usize> {
            Err(std::io::Error::new(
                std::io::ErrorKind::BrokenPipe,
                "closed",
            ))
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn list_mode_reports_rui_with_cwd_and_stays_rui_in_review() {
        let mut app = App::new_test(local_repo());
        assert_eq!(
            app.rex_resume_target(),
            Some(ResumeTarget {
                argv: vec!["rui".to_string()],
                cwd: Some("/tmp/rui-test".to_string()),
            })
        );

        app.pull_requests = vec![PullRequest::for_test("Sixeight", "rui", 42)];
        app.screen = Screen::Review(0);
        assert_eq!(
            app.rex_resume_target(),
            Some(ResumeTarget {
                argv: vec!["rui".to_string()],
                cwd: Some("/tmp/rui-test".to_string()),
            })
        );
    }

    #[test]
    fn local_mode_reports_rui_with_local_flag() {
        let mut app = App::new_test(local_repo());
        app.local_mode = true;
        assert_eq!(
            app.rex_resume_target(),
            Some(ResumeTarget {
                argv: vec!["rui".to_string(), "--local".to_string()],
                cwd: Some("/tmp/rui-test".to_string()),
            })
        );
    }

    #[test]
    fn startup_pr_mode_reports_number_for_same_repo_and_url_for_other_repo() {
        let mut same_repo = App::new_test(local_repo());
        same_repo.set_startup_pr_target("#42").unwrap();
        assert_eq!(
            same_repo.rex_resume_target(),
            Some(ResumeTarget {
                argv: vec!["rui".to_string(), "42".to_string()],
                cwd: Some("/tmp/rui-test".to_string()),
            })
        );

        let mut same_repo_url = App::new_test(local_repo());
        same_repo_url
            .set_startup_pr_target("https://github.com/Sixeight/rui/pull/42")
            .unwrap();
        assert_eq!(
            same_repo_url.rex_resume_target(),
            Some(ResumeTarget {
                argv: vec!["rui".to_string(), "42".to_string()],
                cwd: Some("/tmp/rui-test".to_string()),
            })
        );

        let mut other_repo = App::new_test(local_repo());
        other_repo
            .set_startup_pr_target("https://github.com/octocat/hello/pull/99")
            .unwrap();
        assert_eq!(
            other_repo.rex_resume_target(),
            Some(ResumeTarget {
                argv: vec![
                    "rui".to_string(),
                    "https://github.com/octocat/hello/pull/99".to_string(),
                ],
                cwd: Some("/tmp/rui-test".to_string()),
            })
        );
    }

    #[test]
    fn emit_writes_once_reemits_after_terminal_leave_and_retries_after_error() {
        let _guard = EPOCH_TEST_LOCK
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let mut app = App::new_test(local_repo());
        let tok = token();

        let mut broken = BrokenWrite;
        app.emit_rex_resume_if_changed_with(&mut broken, 74877, 1795543200, &tok);
        assert!(app.rex_sync.resume_sent.is_none());

        let mut buf = Vec::new();
        app.emit_rex_resume_if_changed_with(&mut buf, 74877, 1795543200, &tok);
        let expected_first = encode_report(
            74877,
            1795543200,
            &ResumeTarget {
                argv: vec!["rui".to_string()],
                cwd: Some("/tmp/rui-test".to_string()),
            },
            &tok,
        )
        .unwrap();
        assert_eq!(buf, expected_first);

        // Unchanged state emits nothing.
        buf.clear();
        app.emit_rex_resume_if_changed_with(&mut buf, 74877, 1795543205, &tok);
        assert!(buf.is_empty());

        // Leaving and re-entering the terminal forces a fresh report with the new timestamp.
        notify_terminal_left();
        app.emit_rex_resume_if_changed_with(&mut buf, 74877, 1795543210, &tok);
        let expected_second = encode_report(
            74877,
            1795543210,
            &ResumeTarget {
                argv: vec!["rui".to_string()],
                cwd: Some("/tmp/rui-test".to_string()),
            },
            &tok,
        )
        .unwrap();
        assert_eq!(buf, expected_second);
    }

    #[test]
    fn clear_emits_clear_report_with_non_decreasing_timestamp() {
        let _guard = EPOCH_TEST_LOCK
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let mut app = App::new_test(local_repo());
        let tok = token();

        let mut buf = Vec::new();
        app.emit_rex_resume_if_changed_with(&mut buf, 74877, 1795543200, &tok);
        buf.clear();

        // Even if clock stepped backwards slightly, clear keeps time >= last sent.
        app.clear_rex_resume_with(&mut buf, 74877, 1795543195, &tok);
        assert_eq!(buf, encode_clear(74877, 1795543200, &tok).unwrap());
        assert!(app.rex_sync.resume_sent.is_none());
    }

    #[test]
    fn overlong_target_clears_previous_report() {
        let _guard = EPOCH_TEST_LOCK
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let mut app = App::new_test(local_repo());
        let tok = token();

        let mut buf = Vec::new();
        app.emit_rex_resume_if_changed_with(&mut buf, 74877, 1795543200, &tok);
        assert!(app.rex_sync.resume_sent.is_some());
        buf.clear();

        app.resume_cwd = Some(std::path::PathBuf::from(format!("/{}", "x".repeat(2000))));
        app.emit_rex_resume_if_changed_with(&mut buf, 74877, 1795543205, &tok);
        assert_eq!(buf, encode_clear(74877, 1795543205, &tok).unwrap());
        assert!(app.rex_sync.resume_sent.is_none());
    }
}
