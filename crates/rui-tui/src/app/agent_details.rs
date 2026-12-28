use super::background_agent::{AgentSession, agent_backend_for_spec};
use super::*;
pub(super) use crate::local::worktree::WorktreeSummary;
use crate::local::worktree::worktree_summary;

#[derive(Default)]
pub(super) struct AgentDetails {
    pub(super) worktrees: HashMap<PathBuf, std::result::Result<WorktreeSummary, String>>,
    pub(super) identity: Option<String>,
    pub(super) output: Option<std::result::Result<String, String>>,
}

pub(super) fn elapsed_label(started_at: u64, now_ms: u64) -> String {
    if started_at == 0 {
        return "—".into();
    }
    let minutes = now_ms.saturating_sub(started_at) / 60_000;
    match minutes {
        0 => "<1m".into(),
        1..60 => format!("{minutes}m"),
        60..1440 => format!("{}h {}m", minutes / 60, minutes % 60),
        _ => format!("{}d {}h", minutes / 1440, minutes % 1440 / 60),
    }
}

impl App {
    pub(super) fn agent_session_branch(&self, session: &AgentSession) -> &str {
        self.agent_list
            .worktrees
            .iter()
            .find(|(path, _)| *path == session.cwd)
            .map(|(_, branch)| branch.as_str())
            .unwrap_or("")
    }

    pub(super) fn agent_session_pr(&self, session: &AgentSession) -> Option<&PullRequest> {
        if let Some((owner, repo, number)) =
            rui_core::background_agent::agent_pull_request(&session.identity)
            && let Some(pr) = self
                .pull_requests
                .iter()
                .find(|pr| pr.number == number && pr.owner == owner && pr.repo == repo)
        {
            return Some(pr);
        }
        let branch = self.agent_session_branch(session);
        self.pull_requests.iter().find(|pr| {
            pr.owner == self.local_repo.owner
                && pr.repo == self.local_repo.repo
                && pr.head_ref_name == branch
                && pr.state == crate::types::PrState::Open
        })
    }

    pub(super) async fn poll_agent_details(&mut self) -> bool {
        let mut changed = false;
        if self
            .agent_list
            .details_refresh
            .as_ref()
            .is_some_and(JoinHandle::is_finished)
            && let Some(handle) = self.agent_list.details_refresh.take()
        {
            match handle.await {
                Ok(details) => self.agent_list.details = details,
                Err(error) => {
                    self.agent_list.refresh_error =
                        Some(format!("Could not read Agent details: {error}"))
                }
            }
            self.agent_list.last_details_refresh = Some(std::time::Instant::now());
            changed = true;
        }
        let selected = self.agent_list.sessions.get(self.agent_list.selected);
        if self.agent_list.open
            && self.agent_list.preview_open
            && !self.agent_list.choosing_worktree
            && selected.is_some()
            && self.agent_list.details_refresh.is_none()
            && (selected.map(|session| session.identity.as_str())
                != self.agent_list.details.identity.as_deref()
                || self
                    .agent_list
                    .last_details_refresh
                    .is_none_or(|last| last.elapsed() >= std::time::Duration::from_secs(5)))
        {
            let identity = selected.map(|session| session.identity.clone());
            let paths = self
                .agent_list
                .sessions
                .iter()
                .map(|session| session.cwd.clone())
                .collect::<HashSet<_>>();
            let backend_spec = self.agent_backend_spec();
            self.agent_list.last_details_refresh = Some(std::time::Instant::now());
            self.agent_list.details_refresh = Some(tokio::task::spawn_blocking(move || {
                let worktrees = paths
                    .into_iter()
                    .map(|path| {
                        let summary = worktree_summary(&path).map_err(|error| format!("{error:#}"));
                        (path, summary)
                    })
                    .collect();
                let output = identity.as_deref().map(|identity| {
                    agent_backend_for_spec(&backend_spec)
                        .recent_output(identity)
                        .map(|output| {
                            output
                                .lines()
                                .rev()
                                .take(50)
                                .collect::<Vec<_>>()
                                .into_iter()
                                .rev()
                                .collect::<Vec<_>>()
                                .join("\n")
                        })
                        .map_err(|error| format!("{error:#}"))
                });
                AgentDetails {
                    worktrees,
                    identity,
                    output,
                }
            }));
        }
        changed
    }

    pub(super) fn draw_agent_preview(
        &self,
        frame: &mut ratatui::Frame,
        area: ratatui::layout::Rect,
    ) {
        use crate::ui::theme;
        use ansi_to_tui::IntoText;
        use ratatui::{
            layout::{Constraint, Layout},
            style::Style,
            text::{Line, Span},
            widgets::{Block, BorderType, Borders, Paragraph},
        };
        let Some(session) = self.agent_list.sessions.get(self.agent_list.selected) else {
            return;
        };
        let block = Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .padding(ratatui::widgets::Padding::horizontal(1))
            .title(Line::from(Span::styled(" Preview ", theme::muted())))
            .border_style(theme::panel_border(false));
        let inner = block.inner(area);
        frame.render_widget(block, area);
        let parts = Layout::vertical([
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Min(0),
        ])
        .split(inner);
        let repo_agent = rui_core::background_agent::is_repo_agent(&session.identity);
        let heading = if repo_agent {
            "Repository agent"
        } else {
            self.agent_session_branch(session)
        };
        frame.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled(
                    format!("{heading}  "),
                    Style::default().fg(if repo_agent {
                        theme::magenta()
                    } else {
                        theme::cyan()
                    }),
                ),
                Span::styled(session.cwd.display().to_string(), theme::muted()),
            ])),
            parts[0],
        );
        let summary = self.agent_list.details.worktrees.get(&session.cwd);
        let progress = match summary {
            Some(Ok(summary)) => format!(
                "{} uncommitted files · +{}/-{} tracked lines · {}",
                summary.files,
                summary.additions,
                summary.deletions,
                summary.unpushed.map_or_else(
                    || "no upstream".into(),
                    |count| format!("↑{count} unpushed")
                )
            ),
            Some(Err(error)) => format!("Worktree unavailable: {error}"),
            None => format!("{} Loading worktree changes…", self.spinner_frame()),
        };
        frame.render_widget(Paragraph::new(progress).style(theme::muted()), parts[1]);
        let review = self
            .agent_session_pr(session)
            .map(|pr| {
                if pr.details_hydrated {
                    format!(
                        "PR #{} · {} · {} approvals · {} unresolved comments",
                        pr.number,
                        pr.state.label(),
                        pr.approved_review_count(),
                        pr.unresolved_review_thread_count
                    )
                } else {
                    format!(
                        "PR #{} · {} · review details not loaded",
                        pr.number,
                        pr.state.label()
                    )
                }
            })
            .unwrap_or_else(|| "No pull request".into());
        let now_ms =
            (time::OffsetDateTime::now_utc().unix_timestamp_nanos() / 1_000_000).max(0) as u64;
        let review = format!(
            "{review} · started {} ago{}",
            elapsed_label(session.started_at, now_ms),
            if session.in_window {
                " · in window (d to detach)"
            } else {
                ""
            }
        );
        frame.render_widget(Paragraph::new(review).style(theme::muted()), parts[2]);
        frame.render_widget(
            Paragraph::new("Recent output").style(theme::body()),
            parts[3],
        );
        let output =
            if self.agent_list.details.identity.as_deref() != Some(session.identity.as_str()) {
                "Loading recent output…"
            } else {
                match self.agent_list.details.output.as_ref() {
                    Some(Ok(output)) if output.is_empty() => "No output yet",
                    Some(Ok(output)) => output,
                    Some(Err(_)) => "Recent output unavailable. Enter opens the conversation.",
                    None => "Loading recent output…",
                }
            };
        let text = output
            .as_bytes()
            .into_text()
            .unwrap_or_else(|_| ratatui::text::Text::raw(output));
        let scroll = text
            .lines
            .len()
            .saturating_sub(parts[4].height as usize)
            .min(u16::MAX as usize) as u16;
        frame.render_widget(
            Paragraph::new(text)
                .style(theme::body())
                .scroll((scroll, 0)),
            parts[4],
        );
    }
}
