use super::*;

pub(super) struct WorktreeForm {
    pub(super) branch: TextArea<'static>,
}

impl App {
    pub(super) fn open_agent_worktree_form(&mut self) {
        self.agent_list.error = None;
        self.agent_list.worktree_form = Some(WorktreeForm {
            branch: TextArea::default(),
        });
    }

    pub(super) fn handle_agent_worktree_key(&mut self, key: crossterm::event::KeyEvent) -> bool {
        use crossterm::event::KeyCode;
        match key.code {
            KeyCode::Esc => self.agent_list.worktree_form = None,
            KeyCode::Enter => {
                let Some(form) = self.agent_list.worktree_form.as_ref() else {
                    return false;
                };
                let branch = textarea_text(&form.branch).trim().to_string();
                if branch.is_empty() {
                    return true;
                }
                self.worktree_agent_launch_target = None;
                self.agent_instruction_launch_target = None;
                self.repo_agent_one_shot_prompt = false;
                self.agent_prompt_send_state = None;
                self.agent_instruction = TextArea::default();
                self.agent_instruction_popup = true;
            }
            _ if is_newline_key(key) => {}
            _ => {
                if let Some(form) = self.agent_list.worktree_form.as_mut() {
                    form.branch.input(key);
                }
            }
        }
        true
    }

    pub(super) fn create_agent_worktree(&mut self, branch: String, instruction: String) {
        let repo = self.local_repo.clone();
        self.agent_list.create_worktree = Some(crate::telemetry::spawn_blocking_result(
            "create_agent_worktree",
            move || {
                let path = local::create_worktree(&repo, &branch)?;
                let branch = local::current_branch(&path)?;
                Ok((
                    super::agent_list::WorktreeAgentTarget { path, branch },
                    instruction,
                ))
            },
        ));
    }

    pub(super) fn paste_agent_worktree_branch(&mut self, text: &str) {
        if let Some(form) = self.agent_list.worktree_form.as_mut() {
            form.branch.insert_str(text);
        }
    }

    pub(super) async fn poll_agent_worktree_creation(&mut self) -> bool {
        if !self
            .agent_list
            .create_worktree
            .as_ref()
            .is_some_and(tokio::task::JoinHandle::is_finished)
        {
            return false;
        }
        let Some(handle) = self.agent_list.create_worktree.take() else {
            return false;
        };
        match handle.await {
            Ok(Ok((target, instruction))) => {
                self.refresh_agent_worktrees();
                self.set_flash_message(format!("Worktree available: {}", target.path.display()));
                self.start_worktree_agent(target, instruction);
            }
            Ok(Err(error)) => self.agent_list.error = Some(format!("Worktree error: {error:#}")),
            Err(error) => {
                self.agent_list.error = Some(format!("Could not create worktree: {error}"))
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    #[test]
    fn agent_worktree_form_opens_from_the_agent_list_without_a_pull_request() {
        let dir = tempfile::tempdir().unwrap();
        for args in [
            vec!["init", "-b", "main"],
            vec![
                "-c",
                "commit.gpgsign=false",
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.com",
                "commit",
                "--allow-empty",
                "-m",
                "base",
            ],
        ] {
            assert!(
                std::process::Command::new("git")
                    .args(args)
                    .current_dir(dir.path())
                    .output()
                    .unwrap()
                    .status
                    .success()
            );
        }
        let mut app = App::new_test(LocalRepo {
            root: dir.path().into(),
            owner: "owner".into(),
            repo: "repo".into(),
        });
        app.agent_list.open = true;
        app.handle_key(KeyEvent::new(KeyCode::Char('N'), KeyModifiers::NONE));
        assert!(app.agent_list.worktree_form.is_some());
        assert_eq!(
            textarea_text(&app.agent_list.worktree_form.as_ref().unwrap().branch),
            ""
        );
        assert!(app.pull_requests.is_empty());
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(app.agent_list.create_worktree.is_none());
        app.handle_paste("topic-");
        app.handle_key(KeyEvent::new(KeyCode::Char('Q'), KeyModifiers::NONE));
        assert!(app.running);
        assert_eq!(
            textarea_text(&app.agent_list.worktree_form.as_ref().unwrap().branch),
            "topic-Q"
        );
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert!(app.agent_list.worktree_form.is_none());
        assert!(app.agent_list.create_worktree.is_none());
    }

    fn creation_app() -> (tempfile::TempDir, App) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("repo");
        std::fs::create_dir(&root).unwrap();
        let destination = dir.path().join("worktrees");
        for args in [
            vec!["init", "-b", "main"],
            vec![
                "-c",
                "commit.gpgsign=false",
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.com",
                "commit",
                "--allow-empty",
                "-m",
                "base",
            ],
            vec![
                "config",
                "waku.worktrees.path",
                destination.to_str().unwrap(),
            ],
            vec!["config", "waku.create.fetch", "false"],
            vec!["config", "waku.create.from-default-branch", "false"],
        ] {
            let output = std::process::Command::new("git")
                .args(args)
                .current_dir(&root)
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
        let mut app = App::new_test(LocalRepo {
            root,
            owner: "owner".into(),
            repo: "repo".into(),
        });
        app.agent_list.open = true;
        (dir, app)
    }

    async fn finish_creation(app: &mut App) {
        while !app
            .agent_list
            .create_worktree
            .as_ref()
            .unwrap()
            .is_finished()
        {
            tokio::task::yield_now().await;
        }
        assert!(app.poll_agent_worktree_creation().await);
    }

    #[tokio::test]
    async fn agent_worktree_prompt_opens_before_creation_and_cancel_keeps_repo_unchanged() {
        let (dir, mut app) = creation_app();
        app.handle_key(KeyEvent::new(KeyCode::Char('N'), KeyModifiers::NONE));
        app.handle_paste("topic/task");
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(app.agent_instruction_popup);
        assert!(app.agent_list.create_worktree.is_none());
        assert!(!dir.path().join("worktrees/topic-task").exists());
        assert_eq!(
            app.worktree_agent_instruction_label().as_deref(),
            Some("Optional first instruction for topic/task:")
        );
        app.handle_paste("Implement the task");
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert!(app.agent_list.worktree_form.is_none());
        assert!(app.agent_list.create_worktree.is_none());
        assert!(app.agent_list.launch.is_none());
        assert!(!dir.path().join("worktrees/topic-task").exists());
    }

    #[tokio::test]
    async fn agent_worktree_form_creates_with_waku_after_instructions_are_submitted() {
        let (dir, mut app) = creation_app();
        std::fs::write(app.local_repo.root.join("uncommitted.txt"), "keep").unwrap();
        app.handle_key(KeyEvent::new(KeyCode::Char('N'), KeyModifiers::NONE));
        app.handle_paste("topic/task");
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(app.agent_instruction_popup);
        assert!(app.agent_list.create_worktree.is_none());
        app.handle_paste("Implement the task\nwith tests");
        app.handle_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE));
        assert_eq!(
            textarea_text(&app.agent_instruction),
            "Implement the task\nwith tests"
        );
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(!app.agent_instruction_popup);
        let (target, instruction) = app
            .agent_list
            .create_worktree
            .take()
            .unwrap()
            .await
            .unwrap()
            .unwrap();
        assert_eq!(instruction, "Implement the task\nwith tests");
        assert_eq!(target.branch, "topic/task");
        assert_eq!(target.path, dir.path().join("worktrees/topic-task"));
        assert_eq!(local::current_branch(&target.path).unwrap(), "topic/task");
        assert_eq!(local::current_branch(&app.local_repo.root).unwrap(), "main");
        assert_eq!(
            std::fs::read_to_string(app.local_repo.root.join("uncommitted.txt")).unwrap(),
            "keep"
        );
        assert!(app.agent_instruction_launch_target.is_none());
        assert!(app.agent_list.worktree_form.is_none());
        assert!(app.agent_list.launch.is_none());
    }

    #[tokio::test]
    async fn agent_worktree_creation_keeps_submitted_instructions_after_the_list_is_closed() {
        let (_dir, mut app) = creation_app();
        app.open_agent_worktree_form();
        app.handle_paste("topic");
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        app.handle_paste("Continue the task");
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        app.agent_list.open = false;
        let (target, instruction) = app
            .agent_list
            .create_worktree
            .take()
            .unwrap()
            .await
            .unwrap()
            .unwrap();
        assert_eq!(instruction, "Continue the task");
        app.agent_list.create_worktree =
            Some(tokio::spawn(async move { Ok((target, instruction)) }));
        app.agent_list.launch = Some(tokio::spawn(std::future::pending()));
        finish_creation(&mut app).await;
        assert!(!app.agent_instruction_popup);
        assert!(app.worktree_agent_launch_target.is_none());
        assert!(
            app.agent_list
                .worktrees
                .iter()
                .any(|(_, branch)| branch == "topic")
        );
    }

    #[tokio::test]
    async fn agent_worktree_creation_shows_waku_errors_without_starting_an_agent() {
        let (_dir, mut app) = creation_app();
        app.open_agent_worktree_form();
        app.handle_paste("invalid branch");
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        finish_creation(&mut app).await;
        assert!(
            app.agent_list
                .error
                .as_deref()
                .unwrap()
                .contains("Worktree error:")
        );
        assert!(!app.agent_instruction_popup);
        assert!(app.agent_list.launch.is_none());
    }

    #[test]
    fn agent_worktree_form_renders_an_empty_input_in_a_small_terminal() {
        let (_dir, mut app) = creation_app();
        app.open_agent_worktree_form();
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
                assert!(text.contains("Create Worktree"), "{text}");
                assert!(text.contains("Branch name"), "{text}");
                assert!(!text.contains("sixeight/"), "{text}");
                let border = &terminal.backend().buffer()[(12, 16)];
                assert_eq!(border.fg, crate::ui::theme::yellow());
                assert_eq!(terminal.backend().buffer()[(12, 16)].symbol(), "╭");
            }
        }
    }
}
