use super::run_tasks::BgTasks;
use super::*;
use rui_core::remote_control::{
    ConversationEntry, CurrentView, DiffCursor, DiffSide, InstructionDelivery, PendingDraft,
    PrAgent, PrAgentState, PrList, RemoteCommand, RemoteReply, ReviewPanel, ReviewThread,
    ReviewThreads, ReviewView, ReviewedCommits, ThreadComment,
};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt};
use tokio::sync::{mpsc, oneshot};

const MAX_REQUEST_BYTES: u64 = 64 * 1024;

type RemoteRequest = (RemoteCommand, oneshot::Sender<RemoteReply>);

/// Held only by the rui that bound the socket, so dropping it removes the file.
pub(super) struct ControlSocket {
    path: PathBuf,
    requests: mpsc::Receiver<RemoteRequest>,
    accept: tokio::task::JoinHandle<()>,
}

impl ControlSocket {
    pub(super) fn bind(path: PathBuf) -> Option<Self> {
        let parent = path.parent()?;
        std::fs::create_dir_all(parent).ok()?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700));
        }
        if std::os::unix::net::UnixStream::connect(&path).is_ok() {
            return None;
        }
        let _ = std::fs::remove_file(&path);
        let listener = tokio::net::UnixListener::bind(&path)
            .inspect_err(|error| {
                tracing::warn!(
                    error = error as &dyn std::error::Error,
                    "control_socket_unavailable"
                )
            })
            .ok()?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if let Err(error) =
                std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))
            {
                tracing::warn!(
                    error = &error as &dyn std::error::Error,
                    "control_socket_permissions_failed"
                );
                let _ = std::fs::remove_file(&path);
                return None;
            }
        }
        let (sender, requests) = mpsc::channel(16);
        let accept = tokio::spawn(async move {
            loop {
                match listener.accept().await {
                    Ok((stream, _)) => {
                        tokio::spawn(answer(stream, sender.clone()));
                    }
                    Err(_) => tokio::time::sleep(std::time::Duration::from_millis(100)).await,
                }
            }
        });
        Some(Self {
            path,
            requests,
            accept,
        })
    }
}

impl Drop for ControlSocket {
    fn drop(&mut self) {
        self.accept.abort();
        let _ = std::fs::remove_file(&self.path);
    }
}

async fn answer(stream: tokio::net::UnixStream, requests: mpsc::Sender<RemoteRequest>) {
    let (reader, mut writer) = stream.into_split();
    let mut line = String::new();
    if tokio::io::BufReader::new(reader.take(MAX_REQUEST_BYTES))
        .read_line(&mut line)
        .await
        .is_err()
        || line.is_empty()
    {
        return;
    }
    let reply = match serde_json::from_str::<RemoteCommand>(&line) {
        Ok(command) => {
            let (reply, answered) = oneshot::channel();
            if requests.send((command, reply)).await.is_err() {
                return;
            }
            let Ok(reply) = answered.await else {
                return;
            };
            reply
        }
        Err(error) => RemoteReply::Rejected(format!("Malformed command: {error}")),
    };
    let Ok(mut data) = serde_json::to_vec(&reply) else {
        return;
    };
    data.push(b'\n');
    let _ = writer.write_all(&data).await;
}

impl App {
    pub(super) fn drain_remote_commands(&mut self, bg_tasks: &mut BgTasks) -> bool {
        let mut applied = false;
        while let Some((command, reply)) = self
            .control_socket
            .as_mut()
            .and_then(|socket| socket.requests.try_recv().ok())
        {
            let _ = reply.send(self.apply_remote_command(command, bg_tasks));
            applied = true;
        }
        applied
    }

    pub(super) fn apply_remote_command(
        &mut self,
        command: RemoteCommand,
        bg_tasks: &mut BgTasks,
    ) -> RemoteReply {
        let result = match command {
            RemoteCommand::SetMuted { pr, muted } => self.set_muted_remotely(pr, muted),
            RemoteCommand::MoveToSection { prs, section } => {
                self.move_to_section_remotely(&prs, section)
            }
            RemoteCommand::MarkSeen { prs } => self.mark_seen_remotely(&prs),
            RemoteCommand::RenameSection { name, new_name } => {
                self.rename_section_remotely(&name, &new_name)
            }
            RemoteCommand::DeleteSection { name } => self.delete_section_remotely(&name),
            RemoteCommand::MoveSection { name, position } => {
                self.move_section_remotely(&name, position)
            }
            RemoteCommand::Refresh => self.refresh_remotely(bg_tasks.pr_list.is_some()),
            RemoteCommand::OpenPr { pr } => self.open_pr_remotely(pr),
            RemoteCommand::ShowFile { path, line } => self.show_file_remotely(&path, line),
            RemoteCommand::Notify { message } => self.notify_remotely(&message),
            RemoteCommand::DraftComment {
                pr,
                path,
                line,
                start_line,
                body,
            } => self.draft_comment_remotely(pr, &path, line, start_line, body),
            RemoteCommand::UpdateDraft { pr, draft_id, body } => {
                self.update_draft_remotely(pr, draft_id, body)
            }
            RemoteCommand::DeleteDraft { pr, draft_id } => self.delete_draft_remotely(pr, draft_id),
            RemoteCommand::CurrentView => {
                return RemoteReply::View(self.current_view_remotely());
            }
            RemoteCommand::ListSections => {
                return RemoteReply::Sections(self.pr_groups.names().to_vec());
            }
            RemoteCommand::PrFiles { pr } => {
                return self
                    .pr_files_remotely(pr, bg_tasks.moved.is_some())
                    .map_or_else(RemoteReply::Rejected, RemoteReply::Files);
            }
            RemoteCommand::PrAgent { pr, instruction } => {
                return self
                    .pr_agent_remotely(pr, instruction, bg_tasks)
                    .map_or_else(RemoteReply::Rejected, RemoteReply::Agent);
            }
            RemoteCommand::ReviewThreads { pr } => {
                return self
                    .review_threads_remotely(pr)
                    .map_or_else(RemoteReply::Rejected, RemoteReply::Threads);
            }
            RemoteCommand::ListPrs { section } => {
                return self
                    .list_prs_remotely(section)
                    .map_or_else(RemoteReply::Rejected, RemoteReply::PullRequests);
            }
        };
        match result {
            Ok(message) => RemoteReply::Done { message },
            Err(reason) => RemoteReply::Rejected(reason),
        }
    }

    fn current_view_remotely(&self) -> CurrentView {
        let review = match self.screen {
            Screen::Review(index) => self
                .pull_requests
                .get(index)
                .map(|pr| self.review_view_remotely(pr)),
            Screen::List => None,
        };
        review.map_or_else(
            || CurrentView::PrList {
                selected_pr: self.launch_target_pr_key().map(|(_, _, number)| number),
            },
            CurrentView::Review,
        )
    }

    fn review_view_remotely(&self, pr: &PullRequest) -> ReviewView {
        let panel = match (self.pr_panel_view, self.diff_focus) {
            (PrPanelView::Conversation, _) => ReviewPanel::Conversation,
            (PrPanelView::Activity, _) => ReviewPanel::Activity,
            (PrPanelView::None, DiffFocus::FileList) => ReviewPanel::FileList,
            (PrPanelView::None, DiffFocus::DiffContent) => ReviewPanel::Diff,
        };
        let file = self
            .diff_files()
            .get(self.diff_file_index)
            .map(|file| file.path.clone());
        let cursor = if panel == ReviewPanel::Diff && !self.diff_loading {
            self.diff_cursor_remotely(file.as_deref())
        } else {
            None
        };
        ReviewView {
            pr: pr.number,
            url: format!(
                "https://github.com/{}/{}/pull/{}",
                pr.owner, pr.repo, pr.number
            ),
            base_sha: self.base_sha.clone(),
            head_sha: self.review.head_sha.clone(),
            commits: self.reviewed_commits_remotely(),
            diff_loading: self.diff_loading,
            panel,
            file,
            cursor,
        }
    }

    fn reviewed_commits_remotely(&self) -> ReviewedCommits {
        match &self.commit_range {
            CommitRange::Uncommitted => ReviewedCommits::Uncommitted,
            CommitRange::SinceLastReview(sha) => {
                ReviewedCommits::SinceLastReview { sha: sha.clone() }
            }
            CommitRange::Single(index) => {
                self.pr_commits
                    .get(*index)
                    .map_or(ReviewedCommits::All, |commit| ReviewedCommits::Commit {
                        sha: commit.sha.clone(),
                    })
            }
            CommitRange::All => ReviewedCommits::All,
        }
    }

    /// The cursor maps are filled at render time, so a file switched since the last frame
    /// leaves them describing the previous file.
    fn diff_cursor_remotely(&self, file: Option<&str>) -> Option<DiffCursor> {
        let CommentTarget::Line {
            path,
            line,
            side,
            start_line,
            ..
        } = self.resolve_selection_or_cursor_target()?
        else {
            return None;
        };
        (Some(path.as_str()) == file).then(|| DiffCursor {
            line,
            start_line,
            side: wire_side(&side).unwrap_or(DiffSide::New),
        })
    }

    fn remote_target(&self, number: u64) -> Result<usize, String> {
        let index = self
            .pull_requests
            .iter()
            .position(|pr| {
                pr.number == number
                    && pr.owner == self.local_repo.owner
                    && pr.repo == self.local_repo.repo
            })
            .ok_or_else(|| format!("#{number} is not in rui's PR list"))?;
        if self.pull_requests[index].state != crate::types::PrState::Open {
            return Err(format!("#{number} is not open"));
        }
        Ok(index)
    }

    fn remote_targets(&self, numbers: &[u64]) -> Result<Vec<usize>, String> {
        if numbers.is_empty() {
            return Err("Give at least one PR number".into());
        }
        numbers
            .iter()
            .map(|&number| self.remote_target(number))
            .collect()
    }

    fn remote_section(&self, name: &str) -> Result<String, String> {
        self.pr_groups
            .names()
            .iter()
            .find(|existing| existing.to_lowercase() == name.to_lowercase())
            .cloned()
            .ok_or_else(|| format!("No section named {name}"))
    }

    fn list_prs_remotely(&self, section: Option<String>) -> Result<PrList, String> {
        let filter = match section {
            None => None,
            Some(name) if name.eq_ignore_ascii_case("Ungrouped") => Some(None),
            Some(name) => Some(Some(self.remote_section(&name)?)),
        };
        let mut status = rui_core::repo_status::RepoStatus::new(
            &self.local_repo.owner,
            &self.local_repo.repo,
            self.pr_list_scope,
            &self.pull_requests,
            &self.inbox_store,
            &self.muted_prs,
            &self.background_agent_states,
            &self.pr_groups,
        );
        if let Some(section) = filter {
            status.pull_requests.retain(|pr| pr.section == section);
        }
        Ok(PrList {
            fetched_at: (self.pr_list_fetched_at != 0).then_some(self.pr_list_fetched_at),
            refreshing: self.loading || self.bg_refreshing,
            status,
        })
    }

    fn set_muted_remotely(&mut self, number: u64, muted: bool) -> Result<String, String> {
        let index = self.remote_target(number)?;
        let (state, verb) = if muted {
            ("muted", "Muted")
        } else {
            ("unmuted", "Unmuted")
        };
        if !self.set_muted(index, muted) {
            return Ok(format!("#{number} is already {state}"));
        }
        if matches!(self.screen, Screen::List) {
            self.clamp_selection();
        }
        Ok(format!("{verb} #{number}"))
    }

    fn move_to_section_remotely(
        &mut self,
        numbers: &[u64],
        section: Option<String>,
    ) -> Result<String, String> {
        self.remote_targets(numbers)?;
        let section = section
            .filter(|name| !name.eq_ignore_ascii_case("Ungrouped"))
            .map(|name| self.remote_section(&name).unwrap_or(name));
        if let Some(name) = &section
            && !self.pr_groups.names().contains(name)
        {
            self.pr_groups
                .create(name)
                .map_err(|error| error.to_string())?;
        }
        self.assign_prs_to_section(numbers, section.as_deref())
            .map_err(|error| error.to_string())?;
        self.save_sections();
        Ok(format!(
            "Moved {} to {}",
            pr_list_text(numbers),
            section.as_deref().unwrap_or("Ungrouped")
        ))
    }

    fn mark_seen_remotely(&mut self, numbers: &[u64]) -> Result<String, String> {
        let prs: Vec<PullRequest> = self
            .remote_targets(numbers)?
            .into_iter()
            .map(|index| self.pull_requests[index].clone())
            .collect();
        for pr in &prs {
            self.inbox_store.acknowledge(pr);
        }
        self.inbox_store.save();
        self.versions.bump_prs();
        self.flash_message = Some(("Marked as seen".to_string(), self.tick_count + 25));
        Ok(format!("Marked {} as seen", pr_list_text(numbers)))
    }

    fn rename_section_remotely(&mut self, name: &str, new_name: &str) -> Result<String, String> {
        let name = match self.remote_section(name) {
            Ok(name) => name,
            Err(reason) => {
                return match self.remote_section(new_name) {
                    Ok(renamed) => Ok(format!("Section {name} is already named {renamed}")),
                    Err(_) => Err(reason),
                };
            }
        };
        self.rename_section(&name, new_name)
            .map_err(|error| error.to_string())?;
        self.save_sections();
        Ok(format!("Renamed section {name} to {new_name}"))
    }

    fn delete_section_remotely(&mut self, name: &str) -> Result<String, String> {
        let Ok(name) = self.remote_section(name) else {
            return Ok(format!("No section named {name}; nothing to delete"));
        };
        self.pr_groups
            .remove(&name)
            .map_err(|error| error.to_string())?;
        self.save_sections();
        Ok(format!("Deleted section {name}; its PRs are now Ungrouped"))
    }

    fn move_section_remotely(&mut self, name: &str, position: usize) -> Result<String, String> {
        let name = self.remote_section(name)?;
        let names = self.pr_groups.names();
        if position >= names.len() {
            return Err(format!(
                "Position {position} is out of range; use 0 to {}",
                names.len() - 1
            ));
        }
        let current = names
            .iter()
            .position(|existing| *existing == name)
            .unwrap_or(position);
        self.move_section_by(&name, position as isize - current as isize);
        Ok(format!("Moved section {name} to position {position}"))
    }

    fn refresh_remotely(&mut self, fetching: bool) -> Result<String, String> {
        let running = fetching
            || self.pr_list_refresh_pending
            || matches!(self.pending_action, Some(PendingAction::RefreshPrList));
        self.prepare_pr_list_refresh()?;
        // Deferred so it can neither replace nor be replaced by an action the user queued.
        self.pr_list_refresh_pending = true;
        Ok(if running {
            "A PR list refresh is already running; rui refreshes again after it"
        } else {
            "Started a PR list refresh; list_prs shows a newer fetched_at when it lands"
        }
        .to_string())
    }
}

fn agent_launch_state(
    key: &super::run_tasks::PullRequestKey,
    bg_tasks: &BgTasks,
) -> Option<PrAgentState> {
    if bg_tasks
        .background_agent
        .as_ref()
        .is_some_and(|(_, target)| target.key == *key)
    {
        Some(PrAgentState::Starting)
    } else if bg_tasks
        .queued_background_agents
        .iter()
        .any(|target| target.key == *key)
    {
        Some(PrAgentState::Queued)
    } else {
        None
    }
}

fn delegated_task_prompt(owner: &str, repo: &str, task: &str, is_claude: bool) -> String {
    let repo_agent = rui_core::background_agent::repo_agent_identity(owner, repo);
    if is_claude {
        format!(
            "{repo_agent} (rui's repo Agent) sends this task on the user's behalf. \
             When you finish it or are blocked, reply to {repo_agent} with SendMessage.\n\n{task}"
        )
    } else {
        format!("{repo_agent} (rui's repo Agent) sends this task on the user's behalf.\n\n{task}")
    }
}

fn draft_place(comment: &crate::types::PendingReviewComment) -> String {
    let path = &comment.path;
    match (comment.start_line, comment.line) {
        (Some(start), Some(end)) => format!("{path}:{start}-{end}"),
        (None, Some(line)) => format!("{path}:{line}"),
        _ => path.clone(),
    }
}

fn wire_side(side: &str) -> Option<DiffSide> {
    match side {
        "LEFT" => Some(DiffSide::Old),
        "RIGHT" => Some(DiffSide::New),
        _ => None,
    }
}

const NOTIFY_MAX_CHARS: usize = 200;
const NOTIFY_TICKS: usize = 100;

impl App {
    fn remote_navigation_allowed(&self) -> Result<(), String> {
        if self.active_overlay().is_some() {
            return Err("The user has a popup open in rui; try again later".into());
        }
        if self.search.editing {
            return Err("The user is typing a search in rui; try again later".into());
        }
        if self.pending_action.is_some() {
            return Err("rui is busy with another action; try again in a moment".into());
        }
        if self.commit_diff_files.is_some() {
            return Err("The user is viewing a single commit in rui; try again later".into());
        }
        Ok(())
    }

    fn open_pr_remotely(&mut self, number: u64) -> Result<String, String> {
        let index = self.remote_target(number)?;
        if matches!(self.screen, Screen::Review(current) if current == index) {
            return Ok(format!("#{number} is already open"));
        }
        self.remote_navigation_allowed()?;
        if let Screen::Review(current) = self.screen {
            let open = self.pull_requests[current].number;
            if self.review.reviewing {
                return Err(format!(
                    "The user has a review in progress on #{open}; ask them before switching"
                ));
            }
            if self.startup_pr_mode {
                return Err(format!("rui was started for #{open} only"));
            }
            self.leave_review_screen();
        }
        let index = self.remote_target(number)?;
        self.open_review_pr(index);
        Ok(format!("Opened #{number}"))
    }

    fn show_file_remotely(&mut self, path: &str, line: Option<u64>) -> Result<String, String> {
        if !matches!(self.screen, Screen::Review(_)) {
            return Err("No PR is open in rui; call open_pr first".into());
        }
        if self.diff_loading {
            return Err("The PR's diff is still loading; try again in a few seconds".into());
        }
        self.remote_navigation_allowed()?;
        let file_index = self.remote_diff_file(path)?;
        let diff_idx = line.and_then(|line| self.new_side_diff_idx(file_index, line));
        self.diff_focus = DiffFocus::DiffContent;
        self.pr_panel_view = PrPanelView::None;
        self.focused_dir = None;
        match diff_idx {
            Some(diff_idx) => {
                self.jump_to_diff_target(MovedJumpTarget {
                    file_index,
                    diff_idx,
                });
            }
            None if file_index != self.diff_file_index => {
                self.push_jump_mark();
                self.diff_file_index = file_index;
                self.diff_h_scroll = 0;
                self.reset_diff_scroll();
                self.request_bg_annotation(file_index);
            }
            None => {}
        }
        Ok(match (line, diff_idx) {
            (None, _) => format!("Showing {path}"),
            (Some(line), Some(_)) => format!("Showing {path}:{line}"),
            (Some(line), None) => format!("Showing {path}; line {line} is not in the diff"),
        })
    }

    fn remote_diff_file(&self, path: &str) -> Result<usize, String> {
        self.diff_files
            .iter()
            .position(|file| file.path == path)
            .ok_or_else(|| format!("{path} is not in this PR's diff"))
    }

    fn new_side_diff_idx(&self, file_index: usize, line: u64) -> Option<usize> {
        let (annotated, _) = self.get_or_compute_cached_annotation_bundle(file_index)?;
        annotated
            .lines
            .iter()
            .find(|aline| {
                aline.new_line == Some(line)
                    && matches!(
                        aline.kind,
                        crate::pipeline::types::AnnotatedLineKind::Added
                            | crate::pipeline::types::AnnotatedLineKind::Context
                    )
            })
            .map(|aline| aline.diff_idx)
    }

    fn remote_open_review(&self, number: u64) -> Result<(), String> {
        self.remote_target(number)?;
        let open = match self.screen {
            Screen::Review(index) => Some(self.pull_requests[index].number),
            Screen::List => None,
        };
        if open != Some(number) {
            return Err(format!("#{number} is not open in rui; call open_pr first"));
        }
        if self.diff_loading {
            return Err("The PR's diff is still loading; try again in a few seconds".into());
        }
        if self.commit_diff_files.is_some() {
            return Err("The user is viewing a single commit in rui; try again later".into());
        }
        Ok(())
    }

    fn pr_files_remotely(
        &self,
        number: u64,
        detecting_moves: bool,
    ) -> Result<rui_core::remote_control::PrFiles, String> {
        use rui_core::remote_control::{MovedBlockSummary, MovedCodeStatus, PrFile, PrFiles};
        self.remote_open_review(number)?;
        let pr = self
            .pull_requests
            .iter()
            .find(|pr| pr.number == number)
            .ok_or_else(|| format!("#{number} is not in rui's PR list"))?;
        let moved_code = if detecting_moves {
            MovedCodeStatus::Running
        } else if self.moved_code.is_empty()
            && super::run_support::should_defer_pr_moved_detection(&self.config, pr)
        {
            MovedCodeStatus::SkippedForLargePr
        } else {
            MovedCodeStatus::Detected
        };
        let categories = self.review_file_categories();
        let pr_substitutions =
            crate::pipeline::substitution::detect_pr_substitutions(&self.diff_files, false);
        let files = self
            .diff_files
            .iter()
            .enumerate()
            .map(|(index, file)| {
                let signal = crate::pipeline::density::file_signal(
                    file,
                    index,
                    &self.moved_code,
                    &pr_substitutions,
                    false,
                );
                PrFile {
                    path: file.path.clone(),
                    previous_path: file.previous_path.clone(),
                    status: file.status.clone(),
                    added: file.added,
                    removed: file.removed,
                    truncated: file.truncated,
                    viewed: file.viewed,
                    generated: file.generated,
                    category: match categories[index] {
                        crate::types::ReviewFileCategory::Implementation => "implementation",
                        crate::types::ReviewFileCategory::Tests => "tests",
                        crate::types::ReviewFileCategory::GitHub => "github",
                        crate::types::ReviewFileCategory::Other => "other",
                    }
                    .into(),
                    moved_lines: self.moved_code.moved_line_count(index),
                    signal_lines: (!file.truncated).then_some(signal.signal + signal.short),
                    renamed_lines: signal.substitution,
                    moved_blocks: self
                        .moved_code
                        .blocks_in_file(index)
                        .into_iter()
                        .map(|block| MovedBlockSummary {
                            partner_path: self
                                .diff_files
                                .get(block.partner_file_index)
                                .map(|partner| partner.path.clone())
                                .unwrap_or_default(),
                            partner_start_line: block.partner_start_line,
                            partner_end_line: block.partner_end_line,
                            lines: block.line_count,
                            similarity_percent: block.similarity_percent,
                        })
                        .collect(),
                    lockfile: file.lock_file_summary.as_ref().map(Into::into),
                }
            })
            .collect();
        Ok(PrFiles {
            pr: number,
            moved_code,
            files,
        })
    }

    fn review_threads_remotely(&self, number: u64) -> Result<ReviewThreads, String> {
        self.remote_open_review(number)?;
        let mut threads: Vec<ReviewThread> = self
            .diff_comments
            .values()
            .flatten()
            .filter_map(|thread| {
                let comments: Vec<ThreadComment> = thread
                    .comments
                    .iter()
                    .filter(|comment| !comment.is_minimized)
                    .map(|comment| ThreadComment {
                        id: comment.id,
                        author: comment.author.clone(),
                        body: comment.body.clone(),
                        created_at: comment.created_at.clone(),
                    })
                    .collect();
                (!comments.is_empty()).then(|| ReviewThread {
                    path: thread.path.clone(),
                    line: thread.line,
                    original_line: thread.original_line,
                    side: wire_side(&thread.side),
                    resolved: thread.is_resolved,
                    outdated: thread.is_outdated,
                    comments,
                })
            })
            .collect();
        threads.sort_by(|a, b| (&a.path, a.line).cmp(&(&b.path, b.line)));
        let conversation = self
            .pr_comments
            .iter()
            .filter(|comment| !comment.is_minimized)
            .map(|comment| {
                let (author, body, created_at) = (
                    comment.author.clone(),
                    comment.body.clone(),
                    comment.created_at.clone(),
                );
                match &comment.comment_type {
                    PrCommentType::IssueComment => ConversationEntry::Comment {
                        author,
                        body,
                        created_at,
                    },
                    PrCommentType::ReviewSummary(state) => ConversationEntry::Review {
                        state: state.clone(),
                        author,
                        body,
                        created_at,
                    },
                }
            })
            .collect();
        let pending_review = self
            .review
            .pending_comments
            .iter()
            .map(|comment| PendingDraft {
                draft_id: comment.id,
                path: comment.path.clone(),
                line: comment.line,
                start_line: comment.start_line,
                side: wire_side(&comment.side),
                in_reply_to: comment.in_reply_to,
                body: comment.body.clone(),
                agent_drafted: self.agent_draft_ids.contains(&comment.id),
            })
            .collect();
        Ok(ReviewThreads {
            pr: number,
            threads,
            conversation,
            pending_review,
        })
    }

    fn draft_comment_remotely(
        &mut self,
        number: u64,
        path: &str,
        line: Option<u64>,
        start_line: Option<u64>,
        body: String,
    ) -> Result<String, String> {
        self.remote_open_review(number)?;
        self.remote_navigation_allowed()?;
        if body.trim().is_empty() {
            return Err("The comment body is empty".into());
        }
        let file_index = self.remote_diff_file(path)?;
        let in_diff = |line: u64| {
            self.new_side_diff_idx(file_index, line)
                .map(|_| ())
                .ok_or_else(|| {
                    format!("Line {line} of {path} is not an added or unchanged line in the diff")
                })
        };
        let comment = match (start_line, line) {
            (Some(_), None) => return Err("start_line needs line".into()),
            (None, None) => crate::types::PendingReviewComment {
                id: 0,
                path: path.into(),
                line: None,
                side: String::new(),
                body,
                start_line: None,
                start_side: None,
                in_reply_to: None,
            },
            (start_line, Some(line)) => {
                in_diff(line)?;
                if let Some(start_line) = start_line {
                    in_diff(start_line)?;
                    if start_line >= line {
                        return Err(format!(
                            "start_line {start_line} must come before line {line}"
                        ));
                    }
                }
                crate::types::PendingReviewComment {
                    id: 0,
                    path: path.into(),
                    line: Some(line),
                    side: "RIGHT".into(),
                    body,
                    start_line,
                    start_side: start_line.map(|_| "RIGHT".into()),
                    in_reply_to: None,
                }
            }
        };
        let place = draft_place(&comment);
        self.review.start();
        let id = self.review.add_pending_comment(comment);
        self.agent_draft_ids.insert(id);
        self.versions.bump_comments();
        self.flash_message = Some((
            format!("Agent drafted a comment on {place}"),
            self.tick_count + NOTIFY_TICKS,
        ));
        Ok(format!(
            "Drafted a comment on {place} as draft {id}; the user submits it from rui's review"
        ))
    }

    fn update_draft_remotely(
        &mut self,
        number: u64,
        draft_id: u64,
        body: String,
    ) -> Result<String, String> {
        self.remote_open_review(number)?;
        self.remote_navigation_allowed()?;
        if body.trim().is_empty() {
            return Err("The comment body is empty".into());
        }
        let comment = self.review.pending_comment_mut(draft_id).ok_or_else(|| {
            format!("No pending draft {draft_id}; call review_threads for the current draft_ids")
        })?;
        comment.body = body;
        let place = draft_place(comment);
        self.versions.bump_comments();
        self.flash_message = Some((
            format!("Agent updated a draft comment on {place}"),
            self.tick_count + NOTIFY_TICKS,
        ));
        Ok(format!(
            "Updated draft {draft_id} on {place}; the user submits it from rui's review"
        ))
    }

    fn delete_draft_remotely(&mut self, number: u64, draft_id: u64) -> Result<String, String> {
        self.remote_open_review(number)?;
        self.remote_navigation_allowed()?;
        let Some(comment) = self.review.remove_pending_comment(draft_id) else {
            return Ok(format!("No pending draft {draft_id}; nothing to delete"));
        };
        self.agent_draft_ids.remove(&draft_id);
        let place = draft_place(&comment);
        self.versions.bump_comments();
        self.flash_message = Some((
            format!("Agent deleted a draft comment on {place}"),
            self.tick_count + NOTIFY_TICKS,
        ));
        Ok(format!("Deleted draft {draft_id} on {place}"))
    }

    fn pr_agent_remotely(
        &mut self,
        number: u64,
        instruction: Option<String>,
        bg_tasks: &mut BgTasks,
    ) -> Result<PrAgent, String> {
        if self.local_mode {
            return Err("rui is reviewing local changes; PR agents need a pull request".into());
        }
        let pr = &self.pull_requests[self.remote_target(number)?];
        let key = (pr.owner.clone(), pr.repo.clone(), pr.number);
        let branch = pr.head_ref_name.clone();
        let existing = self.background_agent_identity_for_pr(pr);
        let instruction = instruction.filter(|text| !text.trim().is_empty());
        let (session, state, delivered) = match existing {
            Some(identity) => {
                let state = match self
                    .background_agent_states
                    .get(&identity)
                    .map(String::as_str)
                {
                    Some("working") => PrAgentState::Working,
                    Some("blocked") => PrAgentState::Blocked,
                    Some("done" | "idle" | "error") => PrAgentState::Done,
                    _ => PrAgentState::Starting,
                };
                (identity, state, false)
            }
            None => {
                let session = super::background_agent::agent_identity(&key.0, &key.1, key.2);
                let awaiting = self.agent_instruction_popup
                    && self
                        .agent_instruction_launch_target
                        .as_ref()
                        .is_some_and(|target| target.key == key);
                match agent_launch_state(&key, bg_tasks) {
                    Some(state) => (session, state, false),
                    None if awaiting => (session, PrAgentState::AwaitingConfirmation, false),
                    None => {
                        // The agent runs in the PR's checkout, so the user approves each launch.
                        self.remote_navigation_allowed()?;
                        let is_claude = self.agent_backend_spec().cli.is_claude();
                        let prompt = instruction
                            .as_deref()
                            .map(|text| delegated_task_prompt(&key.0, &key.1, text, is_claude))
                            .unwrap_or_default();
                        self.clear_agent_instruction_targets();
                        self.agent_instruction_launch_target =
                            Some(super::run_agent::AgentTarget {
                                key: key.clone(),
                                branch,
                                initial_prompt: None,
                                fetch_remote: None,
                            });
                        self.agent_instruction =
                            TextArea::new(prompt.lines().map(str::to_string).collect());
                        self.agent_instruction_popup = true;
                        let message = format!(
                            "Repo Agent asks to start an agent for #{number}: Enter to start, Esc to cancel"
                        );
                        self.flash_message =
                            Some((message.clone(), self.tick_count + NOTIFY_TICKS));
                        self.pending_terminal_alerts.push(message);
                        (session, PrAgentState::AwaitingConfirmation, true)
                    }
                }
            }
        };
        Ok(PrAgent {
            pr: number,
            session,
            state,
            instruction: match (&instruction, delivered) {
                (None, _) => InstructionDelivery::None,
                (Some(_), true) => InstructionDelivery::FirstPrompt,
                (Some(_), false) => InstructionDelivery::NotSent,
            },
        })
    }

    fn notify_remotely(&mut self, message: &str) -> Result<String, String> {
        let text: String = message
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .chars()
            .filter(|c| !c.is_control())
            .take(NOTIFY_MAX_CHARS)
            .collect();
        if text.is_empty() {
            return Err("Give a message to show".into());
        }
        self.flash_message = Some((format!("Agent: {text}"), self.tick_count + NOTIFY_TICKS));
        self.record_agent_message(text.clone());
        self.pending_terminal_alerts.push(text);
        Ok("Shown in rui".into())
    }

    pub(super) fn take_terminal_alerts(&mut self, in_tmux: bool) -> Vec<u8> {
        let title = self.terminal_alert_title();
        self.pending_terminal_alerts
            .drain(..)
            .flat_map(|text| terminal_alert(&title, &text, in_tmux))
            .collect()
    }

    fn terminal_alert_title(&self) -> String {
        format!("rui {}/{}", self.local_repo.owner, self.local_repo.repo)
    }
}

/// BEL marks the tmux window; OSC 777 asks the outer terminal for a desktop
/// notification, with a title that sets it apart from other programs'.
fn terminal_alert(title: &str, text: &str, in_tmux: bool) -> Vec<u8> {
    let notification = format!("\x1b]777;notify;{title};{text}\x07");
    let notification = if in_tmux {
        format!(
            "\x1bPtmux;{}\x1b\\",
            notification.replace('\x1b', "\x1b\x1b")
        )
    } else {
        notification
    };
    let mut bytes = vec![0x07];
    bytes.extend_from_slice(notification.as_bytes());
    bytes
}

fn pr_list_text(numbers: &[u64]) -> String {
    let numbers: Vec<_> = numbers.iter().map(|number| format!("#{number}")).collect();
    numbers.join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fixture {
        app: App,
        repo: String,
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            if let Some(dir) = rui_core::remote_control::control_socket_path("owner", &self.repo)
                .and_then(|path| path.parent().map(std::path::Path::to_path_buf))
            {
                let _ = std::fs::remove_dir_all(dir);
            }
        }
    }

    fn fixture(name: &str) -> Fixture {
        let repo = format!("rui-remote-control-test-{name}-{}", std::process::id());
        let mut app = App::new_test(LocalRepo {
            root: "/tmp/repo".into(),
            owner: "owner".into(),
            repo: repo.clone(),
        });
        app.pull_requests = (1..=3)
            .map(|number| PullRequest::for_test("owner", &repo, number))
            .collect();
        app.pull_requests[2].state = crate::types::PrState::Closed;
        app.loading = false;
        Fixture { app, repo }
    }

    fn apply(app: &mut App, command: RemoteCommand) -> RemoteReply {
        app.apply_remote_command(command, &mut BgTasks::default())
    }

    fn done(message: &str) -> RemoteReply {
        RemoteReply::Done {
            message: message.into(),
        }
    }

    fn rejected(reply: RemoteReply) -> String {
        match reply {
            RemoteReply::Rejected(reason) => reason,
            other => panic!("expected a rejection, got {other:?}"),
        }
    }

    #[test]
    fn set_muted_converges_and_persists_like_the_e_key() {
        let mut fixture = fixture("mute");
        let app = &mut fixture.app;
        let version = app.versions.prs();
        let mute = |pr, muted| RemoteCommand::SetMuted { pr, muted };

        assert_eq!(apply(app, mute(2, true)), done("Muted #2"));
        assert!(app.muted_prs.contains(&2));
        assert_eq!(app.flash_message.as_ref().unwrap().0, "Muted");
        assert_ne!(app.versions.prs(), version);
        assert_eq!(
            github::client::load_muted_prs("owner", &fixture.repo),
            HashSet::from([2])
        );

        let app = &mut fixture.app;
        assert_eq!(apply(app, mute(2, true)), done("#2 is already muted"));
        assert_eq!(apply(app, mute(2, false)), done("Unmuted #2"));
        assert_eq!(app.flash_message.as_ref().unwrap().0, "Unmuted");
        assert!(github::client::load_muted_prs("owner", &fixture.repo).is_empty());
    }

    #[test]
    fn set_muted_rejects_prs_rui_cannot_mute() {
        let mut fixture = fixture("mute-reject");
        let app = &mut fixture.app;
        let reason = rejected(apply(app, RemoteCommand::SetMuted { pr: 9, muted: true }));
        assert!(reason.contains("#9"), "{reason}");
        let reason = rejected(apply(app, RemoteCommand::SetMuted { pr: 3, muted: true }));
        assert!(reason.contains("not open"), "{reason}");
        assert!(app.muted_prs.is_empty());
    }

    #[test]
    fn move_to_section_creates_the_section_and_keeps_the_users_marks() {
        let mut fixture = fixture("move");
        let app = &mut fixture.app;
        app.marked_prs = HashSet::from([0]);
        let version = app.versions.prs();

        assert_eq!(
            apply(
                app,
                RemoteCommand::MoveToSection {
                    prs: vec![1, 2],
                    section: Some("Devices".into()),
                }
            ),
            done("Moved #1, #2 to Devices")
        );
        assert_eq!(app.pr_groups.group_of(1), Some("Devices"));
        assert_eq!(app.pr_groups.group_of(2), Some("Devices"));
        assert_eq!(app.flash_message.as_ref().unwrap().0, "Moved to Devices");
        assert_eq!(app.marked_prs, HashSet::from([0]));
        assert_ne!(app.versions.prs(), version);
        assert_eq!(
            github::client::load_pr_groups("owner", &fixture.repo).group_of(2),
            Some("Devices")
        );

        let app = &mut fixture.app;
        assert_eq!(
            apply(
                app,
                RemoteCommand::MoveToSection {
                    prs: vec![2],
                    section: Some("devices".into()),
                }
            ),
            done("Moved #2 to Devices")
        );
        assert_eq!(app.pr_groups.names(), ["Devices"]);
        for section in [None, Some("ungrouped".to_string())] {
            app.pr_groups.assign(1, Some("Devices")).unwrap();
            assert_eq!(
                apply(
                    app,
                    RemoteCommand::MoveToSection {
                        prs: vec![1],
                        section,
                    }
                ),
                done("Moved #1 to Ungrouped")
            );
            assert_eq!(app.pr_groups.group_of(1), None);
        }
        assert_eq!(
            apply(app, RemoteCommand::ListSections),
            RemoteReply::Sections(vec!["Devices".into()])
        );
    }

    #[test]
    fn move_to_section_rejects_the_whole_request_when_any_part_is_invalid() {
        let mut fixture = fixture("move-reject");
        let app = &mut fixture.app;
        let mut reject = |prs: Vec<u64>, section: &str| {
            rejected(apply(
                app,
                RemoteCommand::MoveToSection {
                    prs,
                    section: Some(section.into()),
                },
            ))
        };

        assert!(reject(vec![1, 9], "Devices").contains("#9"));
        assert!(reject(vec![1, 3], "Devices").contains("not open"));
        assert!(!reject(vec![], "Devices").is_empty());
        assert!(!reject(vec![1], " padded ").is_empty());
        assert!(fixture.app.pr_groups.names().is_empty());
        assert_eq!(fixture.app.pr_groups.group_of(1), None);
    }

    #[test]
    fn commands_leave_the_reviewed_pr_in_place() {
        let mut fixture = fixture("review");
        let app = &mut fixture.app;
        app.hide_muted = true;
        app.screen = Screen::Review(1);
        app.focused_dir = Some("src".into());
        apply(app, RemoteCommand::SetMuted { pr: 2, muted: true });
        apply(
            app,
            RemoteCommand::MoveToSection {
                prs: vec![2],
                section: Some("Later".into()),
            },
        );
        assert!(matches!(app.screen, Screen::Review(1)));
        assert_eq!(app.pull_requests[1].number, 2);
        assert_eq!(app.focused_dir.as_deref(), Some("src"));
    }

    #[test]
    fn leaving_review_moves_the_list_cursor_off_prs_hidden_remotely() {
        let mut fixture = fixture("leave-review");
        let app = &mut fixture.app;
        app.pull_requests[2].state = crate::types::PrState::Open;
        app.hide_muted = true;
        app.selected_index = 1;
        app.screen = Screen::Review(0);
        apply(app, RemoteCommand::SetMuted { pr: 2, muted: true });
        app.leave_review_screen();
        assert!(app.visible_prs().contains(&app.selected_index));

        app.pr_groups.assign(1, Some("Later")).unwrap();
        app.pr_groups.toggle_collapsed("Later");
        app.selected_index = 2;
        app.screen = Screen::Review(0);
        apply(
            app,
            RemoteCommand::MoveToSection {
                prs: vec![3],
                section: Some("Later".into()),
            },
        );
        app.leave_review_screen();
        assert!(
            app.pr_list_rows()
                .iter()
                .any(|row| app.pr_list_row_selected(row))
        );
    }

    fn listed(reply: RemoteReply) -> rui_core::remote_control::PrList {
        match reply {
            RemoteReply::PullRequests(list) => list,
            other => panic!("expected a PR list, got {other:?}"),
        }
    }

    fn numbers(list: &rui_core::remote_control::PrList) -> Vec<u64> {
        list.status
            .pull_requests
            .iter()
            .map(|pr| pr.number)
            .collect()
    }

    #[test]
    fn list_prs_answers_from_the_state_rui_shows_now() {
        let mut fixture = fixture("list");
        let app = &mut fixture.app;
        let list_prs = |section: Option<&str>| RemoteCommand::ListPrs {
            section: section.map(str::to_string),
        };

        let list = listed(apply(app, list_prs(None)));
        assert_eq!(list.fetched_at, None);
        assert!(!list.refreshing);
        app.bg_refreshing = true;
        assert!(listed(apply(app, list_prs(None))).refreshing);
        app.bg_refreshing = false;

        app.pr_list_fetched_at = 1_700_000_000;
        app.pull_requests[0].title = "Fix login".into();
        apply(app, RemoteCommand::SetMuted { pr: 1, muted: true });
        apply(
            app,
            RemoteCommand::MoveToSection {
                prs: vec![2],
                section: Some("Devices".into()),
            },
        );
        let list = listed(apply(app, list_prs(None)));
        assert_eq!(list.fetched_at, Some(1_700_000_000));
        assert_eq!(list.status.repository, format!("owner/{}", fixture.repo));
        assert_eq!(numbers(&list), [1, 2, 3]);
        let [first, second, _] = &list.status.pull_requests[..] else {
            panic!("expected three PRs");
        };
        assert_eq!(first.title, "Fix login");
        assert!(first.muted);
        assert_eq!(first.section, None);
        assert_eq!(second.section.as_deref(), Some("Devices"));

        let app = &mut fixture.app;
        assert_eq!(numbers(&listed(apply(app, list_prs(Some("devices"))))), [2]);
        assert_eq!(
            numbers(&listed(apply(app, list_prs(Some("Ungrouped"))))),
            [1, 3]
        );
        let reason = rejected(apply(app, list_prs(Some("Nope"))));
        assert!(reason.contains("Nope"), "{reason}");
    }

    #[test]
    fn mark_seen_acknowledges_every_named_pr() {
        let mut fixture = fixture("seen");
        let app = &mut fixture.app;
        for pr in &mut app.pull_requests {
            app.inbox_store.observe(pr);
            pr.comment_count += 1;
        }
        let version = app.versions.prs();
        let mark_seen = |prs: Vec<u64>| RemoteCommand::MarkSeen { prs };

        for _ in 0..2 {
            assert_eq!(
                apply(app, mark_seen(vec![1, 2])),
                done("Marked #1, #2 as seen")
            );
        }
        assert!(app.inbox_store.changes(&app.pull_requests[0]).is_empty());
        assert!(app.inbox_store.changes(&app.pull_requests[1]).is_empty());
        assert_eq!(app.flash_message.as_ref().unwrap().0, "Marked as seen");
        assert_ne!(app.versions.prs(), version);
        assert!(!app.inbox_store.changes(&app.pull_requests[2]).is_empty());
        let list = listed(apply(app, RemoteCommand::ListPrs { section: None }));
        assert!(list.status.pull_requests[0].unseen_changes.is_empty());
    }

    #[test]
    fn mark_seen_rejects_the_whole_request_when_any_pr_is_invalid() {
        let mut fixture = fixture("seen-reject");
        let app = &mut fixture.app;
        for pr in &mut app.pull_requests {
            app.inbox_store.observe(pr);
            pr.comment_count += 1;
        }
        let mut reject = |prs: Vec<u64>| rejected(apply(app, RemoteCommand::MarkSeen { prs }));
        assert!(reject(vec![1, 9]).contains("#9"));
        assert!(reject(vec![1, 3]).contains("not open"));
        assert!(!reject(vec![]).is_empty());
        assert!(
            !fixture
                .app
                .inbox_store
                .changes(&fixture.app.pull_requests[0])
                .is_empty()
        );
    }

    fn row_selected(app: &App) -> bool {
        app.pr_list_rows()
            .iter()
            .any(|row| app.pr_list_row_selected(row))
    }

    #[test]
    fn rename_section_matches_the_name_loosely_and_keeps_members_and_focus() {
        let mut fixture = fixture("rename");
        let app = &mut fixture.app;
        app.pr_groups.assign(1, Some("Devices")).unwrap();
        app.focused_pr_group = Some("Devices".into());
        let version = app.versions.prs();

        assert_eq!(
            apply(
                app,
                RemoteCommand::RenameSection {
                    name: "devices".into(),
                    new_name: "Device management".into(),
                }
            ),
            done("Renamed section Devices to Device management")
        );
        assert_eq!(app.pr_groups.group_of(1), Some("Device management"));
        assert_eq!(app.focused_pr_group.as_deref(), Some("Device management"));
        assert!(row_selected(app));
        assert_ne!(app.versions.prs(), version);
        assert_eq!(
            github::client::load_pr_groups("owner", &fixture.repo).group_of(1),
            Some("Device management")
        );
    }

    #[test]
    fn rename_section_rejects_unknown_names_collisions_and_later() {
        let mut fixture = fixture("rename-reject");
        let app = &mut fixture.app;
        app.pr_groups.create("Devices").unwrap();
        app.pr_groups.create("Notifications").unwrap();
        let before = app.pr_groups.clone();
        let mut reject = |name: &str, new_name: &str| {
            rejected(apply(
                app,
                RemoteCommand::RenameSection {
                    name: name.into(),
                    new_name: new_name.into(),
                },
            ))
        };

        assert!(reject("Nope", "Other").contains("Nope"));
        assert!(!reject("Devices", "notifications").is_empty());
        assert!(!reject("Devices", " padded ").is_empty());
        assert!(reject("later", "Waiting").contains("later"));
        assert_eq!(fixture.app.pr_groups, before);
    }

    #[test]
    fn repeating_a_rename_that_already_happened_succeeds() {
        let mut fixture = fixture("rename-repeat");
        let app = &mut fixture.app;
        app.pr_groups.create("Devices").unwrap();
        let rename = RemoteCommand::RenameSection {
            name: "Devices".into(),
            new_name: "Device management".into(),
        };

        apply(app, rename.clone());
        assert_eq!(
            apply(app, rename),
            done("Section Devices is already named Device management")
        );
        assert_eq!(app.pr_groups.names(), ["Device management"]);
    }

    #[test]
    fn delete_section_returns_its_prs_to_ungrouped_like_the_section_manager() {
        let mut fixture = fixture("delete");
        let app = &mut fixture.app;
        app.pr_groups.assign(1, Some("Devices")).unwrap();
        app.pr_groups.assign(2, Some("Devices")).unwrap();
        app.focused_pr_group = Some("Devices".into());

        assert_eq!(
            apply(
                app,
                RemoteCommand::DeleteSection {
                    name: "DEVICES".into()
                }
            ),
            done("Deleted section Devices; its PRs are now Ungrouped")
        );
        assert!(app.pr_groups.names().is_empty());
        assert_eq!(app.pr_groups.group_of(1), None);
        assert_eq!(app.pr_groups.group_of(2), None);
        assert!(row_selected(app));
        let saved = github::client::load_pr_groups("owner", &fixture.repo);
        assert!(saved.names().is_empty());
        assert_eq!(saved.group_of(2), None);
    }

    #[test]
    fn delete_section_during_review_leaves_a_selectable_list_row() {
        let mut fixture = fixture("delete-review");
        let app = &mut fixture.app;
        app.pr_groups.assign(2, Some("Devices")).unwrap();
        app.pr_groups.toggle_collapsed("Devices");
        app.focused_pr_group = Some("Devices".into());
        app.screen = Screen::Review(0);

        apply(
            app,
            RemoteCommand::DeleteSection {
                name: "Devices".into(),
            },
        );
        assert!(matches!(app.screen, Screen::Review(0)));
        app.leave_review_screen();
        assert!(row_selected(app));
    }

    #[test]
    fn delete_section_succeeds_when_the_section_is_already_gone_but_rejects_later() {
        let mut fixture = fixture("delete-reject");
        let app = &mut fixture.app;
        assert_eq!(
            apply(
                app,
                RemoteCommand::DeleteSection {
                    name: "later".into(),
                },
            ),
            done("No section named later; nothing to delete")
        );
        assert_eq!(
            github::client::load_pr_groups("owner", &fixture.repo),
            crate::types::PrGroups::default()
        );

        let app = &mut fixture.app;
        app.pr_groups
            .assign(1, Some(crate::types::LATER_GROUP))
            .unwrap();
        let reason = rejected(apply(
            app,
            RemoteCommand::DeleteSection {
                name: "later".into(),
            },
        ));
        assert!(reason.contains("cannot be deleted"), "{reason}");
        assert_eq!(app.pr_groups.group_of(1), Some(crate::types::LATER_GROUP));
    }

    #[test]
    fn move_section_puts_the_section_at_a_display_position() {
        let mut fixture = fixture("move-section");
        let app = &mut fixture.app;
        for name in ["A", "B", "C"] {
            app.pr_groups.create(name).unwrap();
        }
        let mut move_section = |name: &str, position| {
            apply(
                app,
                RemoteCommand::MoveSection {
                    name: name.into(),
                    position,
                },
            )
        };

        assert_eq!(move_section("c", 0), done("Moved section C to position 0"));
        assert_eq!(move_section("C", 0), done("Moved section C to position 0"));
        assert_eq!(move_section("A", 2), done("Moved section A to position 2"));
        let reason = rejected(move_section("A", 3));
        assert!(reason.contains("0 to 2"), "{reason}");
        assert!(rejected(move_section("Nope", 0)).contains("Nope"));

        assert_eq!(fixture.app.pr_groups.names(), ["C", "B", "A"]);
        assert_eq!(
            fixture.app.flash_message.as_ref().unwrap().0,
            "Moved section A"
        );
        assert_eq!(
            github::client::load_pr_groups("owner", &fixture.repo).names(),
            ["C", "B", "A"]
        );
    }

    #[test]
    fn refresh_starts_the_same_refresh_as_the_r_key() {
        let mut fixture = fixture("refresh");
        let app = &mut fixture.app;
        app.tick_count = 123;
        app.error_message = Some("old error".into());

        assert_eq!(
            apply(app, RemoteCommand::Refresh),
            done("Started a PR list refresh; list_prs shows a newer fetched_at when it lands")
        );
        assert!(app.pr_list_refresh_pending);
        assert!(app.pending_action.is_none());
        assert!(app.pr_list_full_refresh_requested);
        assert!(app.bg_refreshing);
        assert_eq!(app.last_pr_list_refresh, 123);
        assert!(app.error_message.is_none());

        assert_eq!(
            apply(app, RemoteCommand::Refresh),
            done("A PR list refresh is already running; rui refreshes again after it")
        );
    }

    #[tokio::test]
    async fn refresh_says_so_when_a_fetch_is_in_flight() {
        let mut fixture = fixture("refresh-running");
        let app = &mut fixture.app;
        let mut bg_tasks = BgTasks {
            pr_list: Some((tokio::spawn(std::future::pending()), 0)),
            ..BgTasks::default()
        };

        assert_eq!(
            app.apply_remote_command(RemoteCommand::Refresh, &mut bg_tasks),
            done("A PR list refresh is already running; rui refreshes again after it")
        );
        assert!(app.pr_list_refresh_pending);
        bg_tasks.pr_list.take().unwrap().0.abort();
    }

    #[test]
    fn refresh_keeps_an_action_the_user_already_queued() {
        let mut fixture = fixture("refresh-queued");
        let app = &mut fixture.app;
        app.pending_action = Some(PendingAction::FetchDiff(0));

        apply(app, RemoteCommand::Refresh);

        assert!(matches!(
            app.pending_action,
            Some(PendingAction::FetchDiff(0))
        ));
        assert!(app.pr_list_refresh_pending);
    }

    #[test]
    fn refresh_is_rejected_during_the_api_budget_cooldown() {
        let mut fixture = fixture("refresh-cooldown");
        let app = &mut fixture.app;
        app.tick_count = 100;
        app.pr_list_refresh_after = 200;

        let reason = rejected(apply(app, RemoteCommand::Refresh));
        assert!(reason.contains("API budget cooldown"), "{reason}");
        assert!(app.pending_action.is_none());
    }

    #[test]
    fn open_pr_opens_the_review_screen_like_enter() {
        let mut fixture = fixture("open");
        let app = &mut fixture.app;

        assert_eq!(
            apply(app, RemoteCommand::OpenPr { pr: 2 }),
            done("Opened #2")
        );
        assert!(matches!(app.screen, Screen::Review(1)));
        assert!(matches!(
            app.pending_action,
            Some(PendingAction::FetchDiff(1))
        ));

        app.pending_action = None;
        assert_eq!(
            apply(app, RemoteCommand::OpenPr { pr: 2 }),
            done("#2 is already open")
        );
        assert!(rejected(apply(app, RemoteCommand::OpenPr { pr: 9 })).contains("#9"));
        assert!(rejected(apply(app, RemoteCommand::OpenPr { pr: 3 })).contains("not open"));
    }

    #[test]
    fn open_pr_leaves_a_review_only_when_nothing_is_in_progress() {
        let mut fixture = fixture("open-switch");
        let app = &mut fixture.app;
        app.screen = Screen::Review(0);
        app.review.reviewing = true;

        let reason = rejected(apply(app, RemoteCommand::OpenPr { pr: 2 }));
        assert!(reason.contains("review in progress on #1"), "{reason}");
        assert!(matches!(app.screen, Screen::Review(0)));

        app.review.reviewing = false;
        assert_eq!(
            apply(app, RemoteCommand::OpenPr { pr: 2 }),
            done("Opened #2")
        );
        assert!(matches!(app.screen, Screen::Review(1)));
    }

    #[test]
    fn navigation_waits_while_the_user_is_in_a_popup_typing_or_has_an_action_queued() {
        let mut fixture = fixture("open-busy");
        let app = &mut fixture.app;
        let blocked = |app: &mut App| {
            let reason = rejected(apply(app, RemoteCommand::OpenPr { pr: 2 }));
            assert!(matches!(app.screen, Screen::List), "{reason}");
            reason
        };

        app.help.open = true;
        assert!(blocked(app).contains("popup"));
        app.help.open = false;
        app.search.editing = true;
        assert!(blocked(app).contains("typing"));
        app.search.editing = false;
        app.pending_action = Some(PendingAction::RefreshPrList);
        assert!(blocked(app).contains("busy"));
        app.pending_action = None;
        app.commit_diff_files = Some(Vec::new());
        assert!(blocked(app).contains("commit"));
    }

    #[test]
    fn show_file_on_the_selected_file_leaves_the_conversation_panel() {
        let mut fixture = fixture("show-same-file");
        let app = &mut fixture.app;
        reviewing_files(app);
        for line in [None, Some(1)] {
            app.pr_panel_view = PrPanelView::Conversation;
            apply(
                app,
                RemoteCommand::ShowFile {
                    path: "src/a.rs".into(),
                    line,
                },
            );
            assert_eq!(app.pr_panel_view, PrPanelView::None, "{line:?}");
            assert_eq!(app.diff_file_index, 0);
        }
    }

    fn reviewing_files(app: &mut App) {
        app.screen = Screen::Review(0);
        app.diff_loading = false;
        app.diff_files = vec![
            DiffFile::from_patch("src/a.rs", "@@ -1,1 +1,1 @@\n-a\n+b\n", "modified"),
            DiffFile::from_patch(
                "src/b.rs",
                "@@ -10,2 +10,3 @@\n one\n+two\n three\n",
                "modified",
            ),
        ];
    }

    #[test]
    fn show_file_moves_the_review_to_a_file_and_line() {
        let mut fixture = fixture("show-file");
        let app = &mut fixture.app;
        reviewing_files(app);

        assert_eq!(
            apply(
                app,
                RemoteCommand::ShowFile {
                    path: "src/b.rs".into(),
                    line: Some(11),
                }
            ),
            done("Showing src/b.rs:11")
        );
        assert_eq!(app.diff_file_index, 1);
        assert_eq!(app.diff_focus, DiffFocus::DiffContent);
        assert!(
            app.pending_diff_jump
                .is_some_and(|(target, _)| target.file_index == 1)
        );

        assert_eq!(
            apply(
                app,
                RemoteCommand::ShowFile {
                    path: "src/a.rs".into(),
                    line: None,
                }
            ),
            done("Showing src/a.rs")
        );
        assert_eq!(app.diff_file_index, 0);

        assert_eq!(
            apply(
                app,
                RemoteCommand::ShowFile {
                    path: "src/b.rs".into(),
                    line: Some(99),
                }
            ),
            done("Showing src/b.rs; line 99 is not in the diff")
        );
        assert_eq!(app.diff_file_index, 1);
    }

    #[test]
    fn show_file_needs_a_loaded_review_and_a_file_in_it() {
        let mut fixture = fixture("show-file-reject");
        let app = &mut fixture.app;
        let show = |path: &str| RemoteCommand::ShowFile {
            path: path.into(),
            line: None,
        };

        assert!(rejected(apply(app, show("src/a.rs"))).contains("open_pr"));
        reviewing_files(app);
        assert!(rejected(apply(app, show("src/zzz.rs"))).contains("src/zzz.rs"));
        app.diff_loading = true;
        assert!(rejected(apply(app, show("src/a.rs"))).contains("loading"));
    }

    fn draft(path: &str, line: Option<u64>, start_line: Option<u64>) -> RemoteCommand {
        RemoteCommand::DraftComment {
            pr: 1,
            path: path.into(),
            line,
            start_line,
            body: "Consider a test here".into(),
        }
    }

    #[test]
    fn draft_comment_queues_a_pending_comment_for_the_user_to_submit() {
        let mut fixture = fixture("draft");
        let app = &mut fixture.app;
        reviewing_files(app);
        let version = app.versions.comments();

        assert_eq!(
            apply(app, draft("src/b.rs", Some(12), Some(10))),
            done(
                "Drafted a comment on src/b.rs:10-12 as draft 1; the user submits it from rui's review"
            )
        );
        assert!(app.review.reviewing);
        assert_ne!(app.versions.comments(), version);
        assert_eq!(
            app.review.pending_comments,
            [crate::types::PendingReviewComment {
                id: 1,
                path: "src/b.rs".into(),
                line: Some(12),
                side: "RIGHT".into(),
                body: "Consider a test here".into(),
                start_line: Some(10),
                start_side: Some("RIGHT".into()),
                in_reply_to: None,
            }]
        );
        assert!(app.flash_message.as_ref().unwrap().0.contains("src/b.rs"));

        assert_eq!(
            apply(app, draft("src/a.rs", None, None)),
            done("Drafted a comment on src/a.rs as draft 2; the user submits it from rui's review")
        );
        assert_eq!(app.review.pending_comments[1].line, None);
    }

    #[test]
    fn draft_comment_rejects_targets_github_would_refuse() {
        let mut fixture = fixture("draft-reject");
        let app = &mut fixture.app;

        assert!(rejected(apply(app, draft("src/b.rs", Some(11), None))).contains("open_pr"));
        reviewing_files(app);
        for (command, expected) in [
            (draft("src/zzz.rs", None, None), "src/zzz.rs"),
            (draft("src/b.rs", Some(99), None), "99"),
            (draft("src/b.rs", Some(11), Some(99)), "99"),
            (draft("src/b.rs", Some(11), Some(12)), "before"),
            (draft("src/b.rs", None, Some(11)), "line"),
            (
                RemoteCommand::DraftComment {
                    pr: 2,
                    path: "src/a.rs".into(),
                    line: None,
                    start_line: None,
                    body: "x".into(),
                },
                "#2",
            ),
            (
                RemoteCommand::DraftComment {
                    pr: 1,
                    path: "src/a.rs".into(),
                    line: None,
                    start_line: None,
                    body: "  ".into(),
                },
                "empty",
            ),
        ] {
            let reason = rejected(apply(app, command));
            assert!(reason.contains(expected), "{reason}");
        }
        assert!(app.review.pending_comments.is_empty());
        assert!(!app.review.reviewing);
    }

    fn review_comment(id: u64, author: &str, body: &str) -> crate::types::ReviewComment {
        crate::types::ReviewComment {
            is_minimized: false,
            id,
            node_id: String::new(),
            html_url: String::new(),
            review_id: None,
            author: author.into(),
            body: body.into(),
            created_at: format!("2026-01-0{id}T00:00:00Z"),
            updated_at: String::new(),
            path: String::new(),
            line: None,
            original_line: None,
            side: String::new(),
            reactions: HashMap::new(),
        }
    }

    fn comment_thread(
        path: &str,
        line: Option<u64>,
        side: &str,
        comments: Vec<crate::types::ReviewComment>,
    ) -> crate::types::CommentThread {
        crate::types::CommentThread {
            node_id: String::new(),
            path: path.into(),
            line,
            original_line: line,
            side: side.into(),
            comments,
            is_resolved: false,
            is_outdated: false,
        }
    }

    fn pr_comment(
        author: &str,
        body: &str,
        comment_type: PrCommentType,
        is_minimized: bool,
    ) -> PrComment {
        PrComment {
            is_minimized,
            id: Some(1),
            node_id: String::new(),
            html_url: String::new(),
            author: author.into(),
            body: body.into(),
            created_at: "2026-02-01T00:00:00Z".into(),
            updated_at: String::new(),
            comment_type,
            review_id: None,
            commit_id: None,
            reactions: HashMap::new(),
        }
    }

    fn threads(reply: RemoteReply) -> ReviewThreads {
        match reply {
            RemoteReply::Threads(threads) => threads,
            other => panic!("expected review threads, got {other:?}"),
        }
    }

    #[test]
    fn review_threads_lists_github_threads_the_conversation_and_pending_drafts() {
        let mut fixture = fixture("threads");
        let app = &mut fixture.app;
        reviewing_files(app);
        let mut resolved = comment_thread(
            "src/b.rs",
            Some(11),
            "RIGHT",
            vec![
                review_comment(1, "octo", "Why?"),
                review_comment(2, "me", "Because"),
            ],
        );
        resolved.is_resolved = true;
        let mut hidden = review_comment(3, "spam", "buy now");
        hidden.is_minimized = true;
        let mut outdated = comment_thread(
            "src/a.rs",
            Some(1),
            "LEFT",
            vec![review_comment(4, "octo", "Old line"), hidden],
        );
        outdated.line = None;
        outdated.is_outdated = true;
        let file_level = comment_thread("src/b.rs", None, "", vec![review_comment(5, "a", "File")]);
        app.diff_comments = Arc::new(HashMap::from([
            ("src/b.rs".to_string(), vec![resolved, file_level]),
            ("src/a.rs".to_string(), vec![outdated]),
        ]));
        app.pr_comments = Arc::new(vec![
            pr_comment("octo", "LGTM", PrCommentType::IssueComment, false),
            pr_comment("spam", "hidden", PrCommentType::IssueComment, true),
            pr_comment(
                "rev",
                "Please fix",
                PrCommentType::ReviewSummary("CHANGES_REQUESTED".into()),
                false,
            ),
        ]);
        app.review.start();
        let user_draft = app
            .review
            .add_comment(
                CommentTarget::Line {
                    path: "src/a.rs".into(),
                    line: 1,
                    side: "LEFT".into(),
                    start_line: None,
                    start_side: None,
                },
                "User note".into(),
            )
            .unwrap();
        apply(app, draft("src/b.rs", Some(12), Some(10)));

        let thread_comment = |id: u64, author: &str, body: &str| ThreadComment {
            id,
            author: author.into(),
            body: body.into(),
            created_at: format!("2026-01-0{id}T00:00:00Z"),
        };
        assert_eq!(
            threads(apply(app, RemoteCommand::ReviewThreads { pr: 1 })),
            ReviewThreads {
                pr: 1,
                threads: vec![
                    ReviewThread {
                        path: "src/a.rs".into(),
                        line: None,
                        original_line: Some(1),
                        side: Some(DiffSide::Old),
                        resolved: false,
                        outdated: true,
                        comments: vec![thread_comment(4, "octo", "Old line")],
                    },
                    ReviewThread {
                        path: "src/b.rs".into(),
                        line: None,
                        original_line: None,
                        side: None,
                        resolved: false,
                        outdated: false,
                        comments: vec![thread_comment(5, "a", "File")],
                    },
                    ReviewThread {
                        path: "src/b.rs".into(),
                        line: Some(11),
                        original_line: Some(11),
                        side: Some(DiffSide::New),
                        resolved: true,
                        outdated: false,
                        comments: vec![
                            thread_comment(1, "octo", "Why?"),
                            thread_comment(2, "me", "Because"),
                        ],
                    },
                ],
                conversation: vec![
                    ConversationEntry::Comment {
                        author: "octo".into(),
                        body: "LGTM".into(),
                        created_at: "2026-02-01T00:00:00Z".into(),
                    },
                    ConversationEntry::Review {
                        state: "CHANGES_REQUESTED".into(),
                        author: "rev".into(),
                        body: "Please fix".into(),
                        created_at: "2026-02-01T00:00:00Z".into(),
                    },
                ],
                pending_review: vec![
                    PendingDraft {
                        draft_id: user_draft,
                        path: "src/a.rs".into(),
                        line: Some(1),
                        start_line: None,
                        side: Some(DiffSide::Old),
                        in_reply_to: None,
                        body: "User note".into(),
                        agent_drafted: false,
                    },
                    PendingDraft {
                        draft_id: user_draft + 1,
                        path: "src/b.rs".into(),
                        line: Some(12),
                        start_line: Some(10),
                        side: Some(DiffSide::New),
                        in_reply_to: None,
                        body: "Consider a test here".into(),
                        agent_drafted: true,
                    },
                ],
            }
        );
    }

    fn update(draft_id: u64, body: &str) -> RemoteCommand {
        RemoteCommand::UpdateDraft {
            pr: 1,
            draft_id,
            body: body.into(),
        }
    }

    fn delete(draft_id: u64) -> RemoteCommand {
        RemoteCommand::DeleteDraft { pr: 1, draft_id }
    }

    fn pending_bodies(app: &App) -> Vec<(u64, String)> {
        app.review
            .pending_comments
            .iter()
            .map(|comment| (comment.id, comment.body.clone()))
            .collect()
    }

    #[test]
    fn update_and_delete_draft_change_one_pending_draft_by_id() {
        let mut fixture = fixture("drafts-edit");
        let app = &mut fixture.app;
        reviewing_files(app);
        apply(app, draft("src/b.rs", Some(11), None));
        apply(app, draft("src/a.rs", None, None));
        apply(app, draft("src/b.rs", Some(12), None));

        let version = app.versions.comments();
        assert_eq!(
            apply(app, delete(1)),
            done("Deleted draft 1 on src/b.rs:11")
        );
        assert_ne!(app.versions.comments(), version);
        assert!(
            app.flash_message
                .as_ref()
                .unwrap()
                .0
                .contains("src/b.rs:11")
        );

        let version = app.versions.comments();
        assert_eq!(
            apply(app, update(3, "Rewritten")),
            done("Updated draft 3 on src/b.rs:12; the user submits it from rui's review")
        );
        assert_ne!(app.versions.comments(), version);
        assert_eq!(
            pending_bodies(app),
            [
                (2, "Consider a test here".to_string()),
                (3, "Rewritten".to_string())
            ]
        );
        assert!(
            threads(apply(app, RemoteCommand::ReviewThreads { pr: 1 })).pending_review[1]
                .agent_drafted
        );
    }

    #[test]
    fn delete_draft_of_an_unknown_id_succeeds_without_changes_but_update_is_rejected() {
        let mut fixture = fixture("drafts-unknown");
        let app = &mut fixture.app;
        reviewing_files(app);
        apply(app, draft("src/a.rs", None, None));
        apply(app, delete(1));
        let version = app.versions.comments();
        app.flash_message = None;

        assert_eq!(
            apply(app, delete(1)),
            done("No pending draft 1; nothing to delete")
        );
        assert_eq!(app.versions.comments(), version);
        assert!(app.flash_message.is_none());
        assert!(rejected(apply(app, update(1, "x"))).contains("review_threads"));
        apply(app, draft("src/a.rs", None, None));
        assert!(rejected(apply(app, update(2, "  "))).contains("empty"));
        assert_eq!(
            pending_bodies(app),
            [(2, "Consider a test here".to_string())]
        );
    }

    #[test]
    fn draft_edits_wait_for_the_open_pr_and_an_idle_screen() {
        let mut fixture = fixture("drafts-guard");
        let app = &mut fixture.app;
        assert!(rejected(apply(app, delete(1))).contains("open_pr"));
        reviewing_files(app);
        apply(app, draft("src/a.rs", None, None));
        app.review_summary_open = true;
        assert!(rejected(apply(app, delete(1))).contains("popup"));
        assert!(rejected(apply(app, update(1, "x"))).contains("popup"));
        app.review_summary_open = false;
        assert!(
            rejected(apply(
                app,
                RemoteCommand::DeleteDraft { pr: 2, draft_id: 1 }
            ))
            .contains("#2")
        );
        assert_eq!(pending_bodies(app).len(), 1);
    }

    #[test]
    fn review_threads_answers_only_for_the_loaded_open_pr() {
        let mut fixture = fixture("threads-guard");
        let app = &mut fixture.app;
        let list = RemoteCommand::ReviewThreads { pr: 1 };
        assert!(rejected(apply(app, list.clone())).contains("open_pr"));
        reviewing_files(app);
        app.diff_loading = true;
        assert!(rejected(apply(app, list.clone())).contains("loading"));
        app.diff_loading = false;
        assert!(rejected(apply(app, RemoteCommand::ReviewThreads { pr: 2 })).contains("#2"));
        assert_eq!(threads(apply(app, list)).pending_review, []);
    }

    fn pr_agent(reply: RemoteReply) -> PrAgent {
        match reply {
            RemoteReply::Agent(agent) => agent,
            other => panic!("expected a PR agent, got {other:?}"),
        }
    }

    fn ask_pr_agent(pr: u64, instruction: Option<&str>) -> RemoteCommand {
        RemoteCommand::PrAgent {
            pr,
            instruction: instruction.map(Into::into),
        }
    }

    #[test]
    fn pr_agent_asks_the_user_to_confirm_the_launch_like_ga() {
        let mut fixture = fixture("pr-agent-start");
        let repo = fixture.repo.clone();
        let app = &mut fixture.app;
        app.local_mode = false;
        let mut bg_tasks = BgTasks::default();
        let session = super::super::background_agent::agent_identity("owner", &repo, 2);

        assert_eq!(
            pr_agent(app.apply_remote_command(ask_pr_agent(2, Some("Fix CI")), &mut bg_tasks)),
            PrAgent {
                pr: 2,
                session: session.clone(),
                state: PrAgentState::AwaitingConfirmation,
                instruction: InstructionDelivery::FirstPrompt,
            }
        );
        assert!(bg_tasks.queued_background_agents.is_empty());
        assert!(app.pending_action.is_none());
        assert_eq!(app.active_overlay(), Some(OverlayState::AgentInstruction));

        assert_eq!(
            pr_agent(app.apply_remote_command(ask_pr_agent(2, Some("Also lint")), &mut bg_tasks)),
            PrAgent {
                pr: 2,
                session: session.clone(),
                state: PrAgentState::AwaitingConfirmation,
                instruction: InstructionDelivery::NotSent,
            }
        );
        assert!(rejected(apply(app, ask_pr_agent(1, None))).contains("popup"));

        app.handle_key(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Enter,
            crossterm::event::KeyModifiers::NONE,
        ));
        let Some(PendingAction::LaunchBackgroundAgent(target)) = app.pending_action.take() else {
            panic!("Enter should launch the agent the user confirmed");
        };
        assert_eq!(target.key, ("owner".into(), repo.clone(), 2));
        let prompt = target.initial_prompt.as_deref().unwrap();
        assert!(prompt.ends_with("Fix CI"), "{prompt}");
        assert!(
            prompt.contains(&rui_core::background_agent::repo_agent_identity(
                "owner", &repo
            )),
            "{prompt}"
        );
        assert!(prompt.contains("SendMessage"), "{prompt}");
    }

    #[test]
    fn pr_agent_omits_send_message_prompt_for_non_claude_agent() {
        let mut codex_fixture = fixture("pr-agent-codex");
        let codex_app = &mut codex_fixture.app;
        codex_app.local_mode = false;
        codex_app.config.agent.command = vec!["codex".into()];
        let mut codex_bg = BgTasks::default();
        codex_app.apply_remote_command(ask_pr_agent(2, Some("Fix CI")), &mut codex_bg);
        let codex_prompt = textarea_text(&codex_app.agent_instruction);
        assert!(codex_prompt.ends_with("Fix CI"), "{codex_prompt}");
        assert!(!codex_prompt.contains("SendMessage"), "{codex_prompt}");
    }

    #[test]
    fn pr_agent_launch_the_user_cancels_starts_nothing() {
        let mut fixture = fixture("pr-agent-cancel");
        let app = &mut fixture.app;
        app.local_mode = false;
        let mut bg_tasks = BgTasks::default();
        assert_eq!(
            pr_agent(app.apply_remote_command(ask_pr_agent(2, None), &mut bg_tasks)).instruction,
            InstructionDelivery::None
        );
        app.handle_key(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Esc,
            crossterm::event::KeyModifiers::NONE,
        ));
        assert!(app.pending_action.is_none());
        assert_eq!(app.active_overlay(), None);
    }

    #[tokio::test]
    async fn pr_agent_reports_a_launch_already_in_flight_without_starting_another() {
        let mut fixture = fixture("pr-agent-flight");
        let repo = fixture.repo.clone();
        let app = &mut fixture.app;
        app.local_mode = false;
        let key = ("owner".to_string(), repo.clone(), 1);
        let mut bg_tasks = BgTasks {
            background_agent: Some((
                tokio::spawn(std::future::pending()),
                super::super::run_agent::AgentTarget {
                    key,
                    branch: "feature".into(),
                    initial_prompt: None,
                    fetch_remote: None,
                },
            )),
            ..BgTasks::default()
        };

        let agent =
            pr_agent(app.apply_remote_command(ask_pr_agent(1, Some("Fix CI")), &mut bg_tasks));

        assert_eq!(
            (agent.state, agent.instruction),
            (PrAgentState::Starting, InstructionDelivery::NotSent)
        );
        assert!(bg_tasks.queued_background_agents.is_empty());
        bg_tasks.background_agent.take().unwrap().0.abort();
    }

    #[test]
    fn pr_agent_names_an_existing_session_and_its_state_without_launching() {
        let mut fixture = fixture("pr-agent-exists");
        let repo = fixture.repo.clone();
        let app = &mut fixture.app;
        app.local_mode = false;
        let session = super::super::background_agent::agent_identity("owner", &repo, 1);
        app.available_background_agents.insert(session.clone());
        app.background_agent_states
            .insert(session.clone(), "blocked".into());
        let mut bg_tasks = BgTasks::default();

        assert_eq!(
            pr_agent(app.apply_remote_command(ask_pr_agent(1, Some("Fix CI")), &mut bg_tasks)),
            PrAgent {
                pr: 1,
                session: session.clone(),
                state: PrAgentState::Blocked,
                instruction: InstructionDelivery::NotSent,
            }
        );
        app.background_agent_states.remove(&session);
        assert_eq!(
            pr_agent(app.apply_remote_command(ask_pr_agent(1, None), &mut bg_tasks)).state,
            PrAgentState::Starting
        );
        assert!(bg_tasks.queued_background_agents.is_empty());
        assert!(bg_tasks.background_agent.is_none());
    }

    #[test]
    fn pr_agent_rejects_prs_rui_cannot_start_an_agent_for() {
        let mut fixture = fixture("pr-agent-reject");
        let app = &mut fixture.app;
        app.local_mode = false;
        assert!(rejected(apply(app, ask_pr_agent(9, None))).contains("#9"));
        assert!(rejected(apply(app, ask_pr_agent(3, None))).contains("not open"));
        app.local_mode = true;
        assert!(rejected(apply(app, ask_pr_agent(1, None))).contains("local"));
    }

    fn files(reply: RemoteReply) -> rui_core::remote_control::PrFiles {
        match reply {
            RemoteReply::Files(files) => files,
            other => panic!("expected PR files, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn pr_files_reports_rui_analysis_for_the_open_pr() {
        use rui_core::remote_control::MovedCodeStatus;
        let mut fixture = fixture("pr-files");
        let app = &mut fixture.app;
        app.screen = Screen::Review(0);
        app.diff_loading = false;
        app.diff_files = vec![
            DiffFile::from_patch(
                "src/old.rs",
                "@@ -1,3 +1,0 @@\n-let first = item.first;\n-let second = item.second;\n-let third = item.third;\n",
                "modified",
            ),
            DiffFile::from_patch(
                "src/new.rs",
                "@@ -1,0 +1,3 @@\n+let first = item.first;\n+let second = item.second;\n+let third = item.third;\n",
                "added",
            ),
            DiffFile::from_patch(
                "Cargo.lock",
                "@@ -1,3 +1,3 @@\n [[package]]\n name = \"serde\"\n-version = \"1.0.0\"\n+version = \"2.0.0\"\n",
                "modified",
            ),
        ];
        app.moved_code = crate::moved::detect_moved_code(&app.diff_files, 3);

        let listed = files(apply(app, RemoteCommand::PrFiles { pr: 1 }));
        assert_eq!(listed.pr, 1);
        assert_eq!(listed.moved_code, MovedCodeStatus::Detected);
        let [old, new, lock] = &listed.files[..] else {
            panic!("expected three files");
        };
        assert_eq!(old.path, "src/old.rs");
        assert_eq!((old.added, old.removed), (0, 3));
        assert_eq!(old.moved_lines, 3);
        assert_eq!((old.signal_lines, new.signal_lines), (Some(0), Some(0)));
        assert_eq!(lock.signal_lines, Some(2));
        app.diff_files[2].truncated = true;
        let listed = files(apply(app, RemoteCommand::PrFiles { pr: 1 }));
        assert_eq!(
            listed.files[2].signal_lines, None,
            "unknown without the patch"
        );
        assert_eq!(new.moved_blocks[0].partner_path, "src/old.rs");
        assert_eq!(new.moved_blocks[0].lines, 3);
        assert_eq!(new.category, "implementation");
        assert!(old.lockfile.is_none());
        let lockfile = lock.lockfile.as_ref().unwrap();
        assert_eq!(lockfile.updated[0].name, "serde");
        assert_eq!(lockfile.updated[0].to.as_deref(), Some("2.0.0"));

        let mut bg_tasks = BgTasks {
            moved: Some((
                tokio::task::spawn_blocking(crate::moved::MovedCodeMap::empty),
                ("owner".into(), fixture.repo.clone(), 1),
            )),
            ..BgTasks::default()
        };
        let listed = files(
            fixture
                .app
                .apply_remote_command(RemoteCommand::PrFiles { pr: 1 }, &mut bg_tasks),
        );
        assert_eq!(listed.moved_code, MovedCodeStatus::Running);
    }

    #[test]
    fn pr_files_needs_the_pr_open_and_loaded() {
        let mut fixture = fixture("pr-files-reject");
        let app = &mut fixture.app;
        assert!(rejected(apply(app, RemoteCommand::PrFiles { pr: 1 })).contains("open_pr"));
        reviewing_files(app);
        app.commit_diff_files = Some(Vec::new());
        assert!(rejected(apply(app, RemoteCommand::PrFiles { pr: 1 })).contains("commit"));
        app.commit_diff_files = None;
        app.diff_loading = true;
        assert!(rejected(apply(app, RemoteCommand::PrFiles { pr: 1 })).contains("loading"));
    }

    #[test]
    fn notify_shows_one_line_from_the_agent() {
        let mut fixture = fixture("notify");
        let app = &mut fixture.app;

        assert_eq!(
            apply(
                app,
                RemoteCommand::Notify {
                    message: "Look at\n#2\u{1b}[31m".into(),
                }
            ),
            done("Shown in rui")
        );
        assert_eq!(
            app.flash_message.as_ref().unwrap().0,
            "Agent: Look at #2[31m"
        );
        assert_eq!(
            app.take_terminal_alerts(false),
            terminal_alert(&app.terminal_alert_title(), "Look at #2[31m", false)
        );
        assert_eq!(app.agent_messages().len(), 1);
        assert_eq!(app.agent_messages()[0].text, "Look at #2[31m");
        assert!(
            !rejected(apply(
                app,
                RemoteCommand::Notify {
                    message: " ".into()
                }
            ))
            .is_empty()
        );
        assert!(app.take_terminal_alerts(false).is_empty());
        assert_eq!(app.agent_messages().len(), 1);
    }

    #[test]
    fn every_notify_between_ticks_reaches_the_terminal() {
        let mut fixture = fixture("notify-burst");
        let app = &mut fixture.app;
        for message in ["first", "second"] {
            apply(
                app,
                RemoteCommand::Notify {
                    message: message.into(),
                },
            );
        }

        let title = app.terminal_alert_title();
        let mut expected = terminal_alert(&title, "first", false);
        expected.extend(terminal_alert(&title, "second", false));
        assert_eq!(app.take_terminal_alerts(false), expected);
        assert!(app.take_terminal_alerts(false).is_empty());
    }

    #[test]
    fn terminal_alert_rings_the_bell_and_sends_a_desktop_notification() {
        assert_eq!(
            terminal_alert("rui owner/repo", "Look at #2; then #3", false),
            b"\x07\x1b]777;notify;rui owner/repo;Look at #2; then #3\x07".to_vec()
        );
    }

    #[test]
    fn terminal_alert_title_names_rui_and_the_repository() {
        let fixture = fixture("alert-title");
        let app = &fixture.app;
        assert_eq!(
            app.terminal_alert_title(),
            format!("rui owner/{}", app.local_repo.repo)
        );
    }

    #[test]
    fn terminal_alert_wraps_the_notification_for_tmux_passthrough() {
        assert_eq!(
            terminal_alert("rui owner/repo", "Look at #2", true),
            b"\x07\x1bPtmux;\x1b\x1b]777;notify;rui owner/repo;Look at #2\x07\x1b\\".to_vec()
        );
    }

    fn viewed(reply: RemoteReply) -> CurrentView {
        match reply {
            RemoteReply::View(view) => view,
            other => panic!("expected a view, got {other:?}"),
        }
    }

    fn review_view(app: &mut App) -> ReviewView {
        match viewed(apply(app, RemoteCommand::CurrentView)) {
            CurrentView::Review(view) => view,
            other => panic!("expected the review screen, got {other:?}"),
        }
    }

    fn line_target(path: &str, line: u64, side: &str) -> CommentTarget {
        CommentTarget::Line {
            path: path.into(),
            line,
            side: side.into(),
            start_line: None,
            start_side: None,
        }
    }

    fn viewing_diff(app: &mut App) {
        reviewing_files(app);
        app.diff_focus = DiffFocus::DiffContent;
    }

    fn commit(sha: &str) -> PrCommit {
        PrCommit {
            sha: sha.into(),
            short_sha: sha[..2].into(),
            message_headline: "m".into(),
            author: "a".into(),
            committed_at: "2026-03-10T12:34:56Z".into(),
        }
    }

    #[test]
    fn current_view_on_the_list_names_the_selected_pr() {
        let mut fixture = fixture("view-list");
        let app = &mut fixture.app;
        app.selected_index = 1;
        assert_eq!(
            viewed(apply(app, RemoteCommand::CurrentView)),
            CurrentView::PrList {
                selected_pr: Some(2)
            }
        );
        app.focused_pr_group = Some("Later".into());
        assert_eq!(
            viewed(apply(app, RemoteCommand::CurrentView)),
            CurrentView::PrList { selected_pr: None }
        );
        app.focused_pr_group = None;
        app.pull_requests.clear();
        assert_eq!(
            viewed(apply(app, RemoteCommand::CurrentView)),
            CurrentView::PrList { selected_pr: None }
        );
    }

    #[test]
    fn current_view_reports_the_line_under_the_cursor() {
        let mut fixture = fixture("view-line");
        let repo = fixture.repo.clone();
        let app = &mut fixture.app;
        viewing_diff(app);
        app.base_sha = Some("base".into());
        app.review.head_sha = Some("head".into());
        app.diff_cursor = 1;
        app.set_cursor_comment_targets(vec![
            CommentTarget::None,
            line_target("src/a.rs", 5, "RIGHT"),
        ]);

        assert_eq!(
            review_view(app),
            ReviewView {
                pr: 1,
                url: format!("https://github.com/owner/{repo}/pull/1"),
                base_sha: Some("base".into()),
                head_sha: Some("head".into()),
                commits: ReviewedCommits::All,
                diff_loading: false,
                panel: ReviewPanel::Diff,
                file: Some("src/a.rs".into()),
                cursor: Some(DiffCursor {
                    line: 5,
                    start_line: None,
                    side: DiffSide::New,
                }),
            }
        );
    }

    #[test]
    fn current_view_reports_a_visual_selection_as_a_range() {
        let mut fixture = fixture("view-range");
        let app = &mut fixture.app;
        viewing_diff(app);
        app.set_cursor_comment_targets(vec![
            line_target("src/a.rs", 8, "RIGHT"),
            line_target("src/a.rs", 5, "RIGHT"),
        ]);
        app.comment_selection_anchor = Some(0);
        app.diff_cursor = 1;

        assert_eq!(
            review_view(app).cursor,
            Some(DiffCursor {
                line: 8,
                start_line: Some(5),
                side: DiffSide::New,
            })
        );
    }

    #[test]
    fn current_view_maps_a_left_line_to_the_old_side() {
        let mut fixture = fixture("view-left");
        let app = &mut fixture.app;
        viewing_diff(app);
        app.set_cursor_comment_targets(vec![line_target("src/a.rs", 3, "LEFT")]);

        assert_eq!(
            review_view(app).cursor,
            Some(DiffCursor {
                line: 3,
                start_line: None,
                side: DiffSide::Old,
            })
        );
    }

    #[test]
    fn current_view_drops_a_cursor_resolved_for_another_file() {
        let mut fixture = fixture("view-stale");
        let app = &mut fixture.app;
        viewing_diff(app);
        app.set_cursor_comment_targets(vec![line_target("src/b.rs", 11, "RIGHT")]);

        let view = review_view(app);
        assert_eq!(view.file.as_deref(), Some("src/a.rs"));
        assert_eq!(view.cursor, None);
    }

    #[test]
    fn current_view_has_no_cursor_off_a_line_or_outside_the_diff() {
        let mut fixture = fixture("view-no-cursor");
        let app = &mut fixture.app;
        viewing_diff(app);
        app.set_cursor_comment_targets(vec![CommentTarget::File {
            path: "src/a.rs".into(),
        }]);
        assert_eq!(review_view(app).cursor, None);

        app.set_cursor_comment_targets(vec![line_target("src/a.rs", 5, "RIGHT")]);
        assert!(review_view(app).cursor.is_some());
        app.diff_focus = DiffFocus::FileList;
        let view = review_view(app);
        assert_eq!((view.panel, view.cursor), (ReviewPanel::FileList, None));
        app.diff_focus = DiffFocus::DiffContent;
        for (panel_view, panel) in [
            (PrPanelView::Conversation, ReviewPanel::Conversation),
            (PrPanelView::Activity, ReviewPanel::Activity),
        ] {
            app.pr_panel_view = panel_view;
            let view = review_view(app);
            assert_eq!((view.panel, view.cursor), (panel, None));
        }
    }

    #[test]
    fn current_view_answers_while_the_diff_loads() {
        let mut fixture = fixture("view-loading");
        let app = &mut fixture.app;
        app.screen = Screen::Review(0);
        app.diff_loading = true;
        app.diff_focus = DiffFocus::DiffContent;
        app.set_cursor_comment_targets(vec![line_target("src/a.rs", 5, "RIGHT")]);

        let view = review_view(app);
        assert!(view.diff_loading);
        assert_eq!((view.file, view.cursor), (None, None));
    }

    #[test]
    fn current_view_answers_in_a_popup_or_a_search_without_changing_anything() {
        let mut fixture = fixture("view-busy");
        let app = &mut fixture.app;
        viewing_diff(app);
        app.help.open = true;
        app.search.editing = true;
        app.pending_action = Some(PendingAction::RefreshPrList);

        assert_eq!(review_view(app).pr, 1);
        assert!(app.help.open && app.search.editing);
        assert!(matches!(app.screen, Screen::Review(0)));
        assert!(matches!(
            app.pending_action,
            Some(PendingAction::RefreshPrList)
        ));
    }

    #[test]
    fn current_view_names_the_range_of_the_pr_the_diff_shows() {
        let mut fixture = fixture("view-commits");
        let app = &mut fixture.app;
        viewing_diff(app);
        app.pr_commits = vec![commit("aaaa"), commit("bbbb")];
        app.commit_diff_files = Some(vec![DiffFile::from_patch(
            "src/c.rs",
            "@@ -1,1 +1,1 @@\n-a\n+b\n",
            "modified",
        )]);
        app.commit_range = CommitRange::Single(1);
        app.set_cursor_comment_targets(vec![line_target("src/c.rs", 1, "RIGHT")]);

        let view = review_view(app);
        assert_eq!(view.commits, ReviewedCommits::Commit { sha: "bbbb".into() });
        assert_eq!(view.file.as_deref(), Some("src/c.rs"));
        assert_eq!(view.cursor.map(|cursor| cursor.line), Some(1));

        app.commit_diff_files = None;
        app.commit_range = CommitRange::Uncommitted;
        assert_eq!(review_view(app).commits, ReviewedCommits::Uncommitted);
        app.commit_range = CommitRange::SinceLastReview("cccc".into());
        assert_eq!(
            review_view(app).commits,
            ReviewedCommits::SinceLastReview { sha: "cccc".into() }
        );
    }

    fn request(path: &std::path::Path, line: &str) -> std::thread::JoinHandle<String> {
        use std::io::{BufRead, Write};
        let path = path.to_path_buf();
        let line = line.to_string();
        std::thread::spawn(move || {
            let mut stream = std::os::unix::net::UnixStream::connect(path).unwrap();
            stream.write_all(line.as_bytes()).unwrap();
            let mut reply = String::new();
            std::io::BufReader::new(stream)
                .read_line(&mut reply)
                .unwrap();
            reply
        })
    }

    async fn drain_until_answered(app: &mut App, client: &std::thread::JoinHandle<String>) {
        for _ in 0..500 {
            app.drain_remote_commands(&mut BgTasks::default());
            if client.is_finished() {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        panic!("the client never got a reply");
    }

    #[tokio::test]
    async fn control_socket_skips_a_live_owner_and_replaces_a_stale_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("cache/control.sock");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "stale").unwrap();

        let owner = ControlSocket::bind(path.clone()).expect("a stale file is replaced");
        assert!(ControlSocket::bind(path.clone()).is_none());
        assert!(path.exists());
        drop(owner);
        assert!(!path.exists());

        let fresh = dir.path().join("missing/control.sock");
        assert!(ControlSocket::bind(fresh).is_some());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn control_socket_restricts_parent_dir_and_socket_permissions() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let parent = dir.path().join("owner_repo");
        let path = parent.join("control.sock");

        let _owner = ControlSocket::bind(path.clone()).expect("control socket should bind");

        let dir_mode = std::fs::metadata(&parent).unwrap().permissions().mode() & 0o777;
        let sock_mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(dir_mode, 0o700, "socket directory should be owner-only");
        assert_eq!(sock_mode, 0o600, "control socket should be owner-only");
    }

    #[tokio::test]
    async fn the_run_loop_answers_commands_sent_over_the_socket() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("control.sock");
        let mut fixture = fixture("socket");
        let app = &mut fixture.app;
        app.control_socket = ControlSocket::bind(path.clone());

        drop(std::os::unix::net::UnixStream::connect(&path).unwrap());
        let client = request(&path, "{\"set_muted\":{\"pr\":1,\"muted\":true}}\n");
        drain_until_answered(app, &client).await;
        let reply: RemoteReply = serde_json::from_str(&client.join().unwrap()).unwrap();
        assert_eq!(reply, done("Muted #1"));
        assert!(app.muted_prs.contains(&1));

        app.pr_list_fetched_at = 1_700_000_000;
        let client = request(&path, "{\"list_prs\":{}}\n");
        drain_until_answered(app, &client).await;
        let reply: RemoteReply = serde_json::from_str(&client.join().unwrap()).unwrap();
        let list = listed(reply);
        assert_eq!(list.fetched_at, Some(1_700_000_000));
        assert!(list.status.pull_requests[0].muted);

        let client = request(&path, "mute everything\n");
        drain_until_answered(app, &client).await;
        let reply: RemoteReply = serde_json::from_str(&client.join().unwrap()).unwrap();
        assert!(rejected(reply).contains("Malformed"));
    }
}
