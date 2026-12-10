use super::*;
use crate::ui::{popup, theme};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::{
    layout::{Constraint, Layout},
    style::Style,
    text::{Line, Span},
    widgets::{List, ListItem, Paragraph},
};

#[derive(Default)]
pub(super) struct AgentSwitcher {
    pub(super) open: bool,
    selected: Option<String>,
    previous: Option<String>,
    query: String,
    searching: bool,
    pending: bool,
    error: Option<String>,
}

impl App {
    pub(super) fn open_agent_switcher(&mut self) -> bool {
        if !self.agent_terminal_open() {
            return false;
        }
        self.refresh_agent_worktrees();
        let current = self
            .agent_terminal
            .borrow()
            .as_ref()
            .map(|agent| agent.title.clone());
        let previous = self.agent_list.switcher.previous.clone();
        let selected = previous
            .filter(|identity| {
                self.agent_list
                    .sessions
                    .iter()
                    .any(|session| &session.identity == identity)
            })
            .or(current);
        let switcher = &mut self.agent_list.switcher;
        switcher.open = true;
        switcher.selected = selected;
        switcher.query.clear();
        switcher.searching = false;
        switcher.error = None;
        self.request_agent_list_refresh();
        true
    }

    pub(super) fn handle_agent_switcher_key(&mut self, key: KeyEvent) -> bool {
        let toggle = matches!(key.code, KeyCode::Char('a' | 'A'))
            && key.modifiers.intersects(KeyModifiers::ALT)
            && !key.modifiers.contains(KeyModifiers::CONTROL);
        if !self.agent_list.switcher.open {
            if !toggle {
                return false;
            }
            return self.open_agent_switcher();
        }
        if toggle || key.code == KeyCode::Esc {
            self.agent_list.switcher.open = false;
            if self.pending_prefix == Some(PendingPrefix::Jump) {
                self.clear_pending_prefix();
            }
            return true;
        }
        let identities = self.agent_switcher_identities();
        let selected = self.agent_switcher_selected(&identities);
        if (!self.agent_list.switcher.searching || matches!(key.code, KeyCode::Down | KeyCode::Up))
            && let Some(target) = self.popup_list_target(key, selected, identities.len())
        {
            self.agent_list.switcher.selected = identities.get(target).cloned();
            return true;
        }
        match key.code {
            KeyCode::Enter => {
                if let Some(identity) = identities.get(selected) {
                    self.attach_background_agent = Some(identity.clone());
                    self.background_agent_window_requested = false;
                    self.agent_list.switcher.open = false;
                    self.agent_list.switcher.pending = true;
                }
            }
            KeyCode::Char('/') if !self.agent_list.switcher.searching => {
                self.agent_list.switcher.searching = true;
            }
            KeyCode::Backspace if self.agent_list.switcher.searching => {
                self.agent_list.switcher.query.pop();
                self.agent_list.switcher.selected = None;
            }
            KeyCode::Char(c)
                if self.agent_list.switcher.searching
                    && !key
                        .modifiers
                        .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
            {
                self.agent_list.switcher.query.push(c);
                self.agent_list.switcher.selected = None;
            }
            _ => {}
        }
        true
    }

    pub(super) fn agent_switcher_identities(&self) -> Vec<String> {
        let query = self.agent_list.switcher.query.to_lowercase();
        self.agent_list
            .sessions
            .iter()
            .filter(|session| {
                let pr = self
                    .agent_session_pr(session)
                    .map(|pr| format!("#{} {}", pr.number, pr.title))
                    .unwrap_or_default();
                format!(
                    "{} {} {pr}",
                    session.identity,
                    self.agent_session_branch(session)
                )
                .to_lowercase()
                .contains(&query)
            })
            .map(|session| session.identity.clone())
            .collect()
    }

    pub(super) fn agent_switcher_selected(&self, identities: &[String]) -> usize {
        self.agent_list
            .switcher
            .selected
            .as_ref()
            .and_then(|selected| identities.iter().position(|identity| identity == selected))
            .unwrap_or(0)
    }

    pub(super) fn paste_agent_switcher(&mut self, text: &str) -> bool {
        if !self.agent_list.switcher.open {
            return false;
        }
        if self.agent_list.switcher.searching {
            self.agent_list
                .switcher
                .query
                .extend(text.chars().filter(|c| !c.is_control()));
            self.agent_list.switcher.selected = None;
        }
        true
    }

    pub(super) fn install_agent_terminal(
        &mut self,
        mut agent: super::agent_terminal::AgentTerminal,
    ) {
        let mut terminal = self.agent_terminal.borrow_mut();
        if let Some(current) = terminal.as_ref() {
            agent.inherit_display(current);
            self.agent_list.switcher.previous = Some(current.title.clone());
        }
        *terminal = Some(agent);
    }

    pub(super) fn finish_agent_switch(&mut self, error: Option<String>) {
        let has_terminal = self.agent_terminal.borrow().is_some();
        let switcher = &mut self.agent_list.switcher;
        if std::mem::take(&mut switcher.pending) {
            switcher.open = error.is_some() && has_terminal;
            switcher.error = error;
        }
    }

    pub(super) fn draw_agent_switcher(&self, frame: &mut ratatui::Frame) {
        if !self.agent_list.switcher.open {
            return;
        }
        let identities = self.agent_switcher_identities();
        let selected = self.agent_switcher_selected(&identities);
        let current = self
            .agent_terminal
            .borrow()
            .as_ref()
            .map(|agent| agent.title.clone());
        let area = self.content_area(frame.area());
        let help = popup::popup_help(&[
            ("j/k", "move"),
            ("/", "search"),
            ("Enter", "switch"),
            ("Esc", "cancel"),
        ]);
        let popup_w = 78u16
            .max(unicode_width::UnicodeWidthStr::width(help.as_str()) as u16 + 2)
            .min(area.width.saturating_sub(4).max(1));
        let popup_h =
            (identities.len().clamp(1, 12) as u16 + 6).min(area.height.saturating_sub(2).max(5));
        let (popup_area, inner) = popup::render_popup_shell_with_area(
            frame,
            area,
            popup_w,
            popup_h,
            " Switch Agent ",
            &help,
            popup::PopupAccent::Info,
        );
        let parts = Layout::vertical([
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Min(0),
            Constraint::Length(1),
        ])
        .split(inner);
        let query = &self.agent_list.switcher.query;
        let search_line = if self.agent_list.switcher.searching {
            let mut spans = vec![popup::search_prompt_span()];
            spans.extend(popup::input_spans(query, Some(query.chars().count())));
            Line::from(spans)
        } else if !query.is_empty() {
            let mut spans = vec![popup::search_prompt_span()];
            spans.extend(popup::input_spans(query, None));
            Line::from(spans)
        } else {
            Line::from(vec![
                popup::search_prompt_span(),
                Span::styled("type / to filter", theme::muted()),
            ])
        };
        frame.render_widget(Paragraph::new(search_line), parts[0]);
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                "─".repeat(parts[1].width as usize),
                theme::separator(),
            ))),
            parts[1],
        );
        let visible_height = parts[2].height as usize;
        let offset = popup::selection_scroll_offset(
            self.popup_list_scroll(),
            selected,
            identities.len(),
            visible_height,
        );
        self.set_popup_list_scroll(offset);
        self.set_popup_list_rows(visible_height);
        let items = identities
            .iter()
            .enumerate()
            .skip(offset)
            .take(visible_height)
            .filter_map(|(idx, identity)| {
                self.agent_list
                    .sessions
                    .iter()
                    .find(|session| &session.identity == identity)
                    .map(|session| (idx, session))
            })
            .map(|(idx, session)| {
                let is_selected = idx == selected;
                let is_current = current.as_deref() == Some(session.identity.as_str());
                let sel_marker = popup::selection_marker(is_selected);
                let sel_style = if is_selected {
                    Style::default()
                        .fg(theme::cyan())
                        .add_modifier(ratatui::style::Modifier::BOLD)
                } else {
                    Style::default()
                };
                let cur_span = if is_current {
                    Span::styled(
                        "● ",
                        Style::default()
                            .fg(theme::cyan())
                            .add_modifier(ratatui::style::Modifier::BOLD),
                    )
                } else {
                    Span::raw("  ")
                };
                let branch = self.agent_session_branch(session);
                let label = if rui_core::background_agent::is_repo_agent(&session.identity) {
                    "Repository"
                } else if branch.is_empty() {
                    session.identity.as_str()
                } else {
                    branch
                };
                let pr = self
                    .agent_session_pr(session)
                    .map(|pr| format!(" #{}", pr.number))
                    .unwrap_or_default();
                let state = match session.state.as_str() {
                    "blocked" => "input needed",
                    "working" => "working",
                    "done" => "done",
                    state => state,
                };
                let label_style = if is_selected {
                    Style::default()
                        .fg(theme::white())
                        .add_modifier(ratatui::style::Modifier::BOLD)
                } else {
                    theme::body()
                };
                let item = ListItem::new(Line::from(vec![
                    Span::styled(sel_marker, sel_style),
                    cur_span,
                    Span::styled(format!("{label}{pr} "), label_style),
                    Span::styled(
                        state,
                        crate::ui::background_agent_style(Some(&session.state)),
                    ),
                ]));
                if is_selected {
                    item.style(ratatui::style::Style::default().bg(theme::selected_row_bg()))
                } else {
                    item
                }
            })
            .collect::<Vec<_>>();
        frame.render_widget(List::new(items), parts[2]);
        crate::ui::scrollbar::render_border_scrollbar(
            frame,
            popup_area,
            identities.len(),
            visible_height,
            offset,
            true,
        );
        let status_line = if let Some(error) = self
            .agent_list
            .switcher
            .error
            .as_ref()
            .or(self.agent_list.refresh_error.as_ref())
        {
            Line::from(Span::styled(
                error.as_str(),
                Style::default().fg(theme::red()),
            ))
        } else if self.agent_list.refresh.is_some() {
            Line::from(Span::styled(
                format!("{} Loading agents…", self.spinner_frame()),
                theme::muted(),
            ))
        } else if identities.is_empty() {
            Line::from(Span::styled("No matching agents", theme::muted()))
        } else {
            Line::from(vec![
                Span::styled("● ", Style::default().fg(theme::cyan())),
                Span::styled("current agent", theme::muted()),
            ])
        };
        frame.render_widget(Paragraph::new(status_line), parts[3]);
    }

    pub(super) fn reuse_agent_terminal(&mut self, identity: &str) -> bool {
        if self.background_agent_window_requested {
            return false;
        }
        let mut terminal = self.agent_terminal.borrow_mut();
        if let Some(agent) = terminal.as_mut()
            && agent.title == identity
        {
            agent.show_and_focus();
            return true;
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::super::background_agent::AgentSession;
    use super::*;

    fn app() -> App {
        let mut app = App::new_test(LocalRepo {
            root: "/missing/repo".into(),
            owner: "owner".into(),
            repo: "repo".into(),
        });
        app.agent_list.sessions = ["auth", "billing"]
            .into_iter()
            .map(|identity| AgentSession {
                identity: identity.into(),
                cwd: format!("/tmp/{identity}").into(),
                state: "working".into(),
                started_at: 0,
                in_window: false,
            })
            .collect();
        app.agent_list.worktrees = vec![
            ("/tmp/auth".into(), "fix-auth".into()),
            ("/tmp/billing".into(), "billing".into()),
        ];
        app.agent_list.switcher.open = true;
        app
    }

    #[test]
    fn agent_switcher_selection_tracks_identity_after_refresh_reorders_sessions() {
        let mut app = app();
        app.handle_key(KeyEvent::new(KeyCode::Char('j'), KeyModifiers::NONE));
        app.agent_list.sessions.reverse();
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(app.attach_background_agent.as_deref(), Some("billing"));
    }

    #[test]
    fn agent_switcher_searches_branch_and_pr_and_consumes_paste() {
        let mut app = app();
        let mut pr = PullRequest::for_test("owner", "repo", 42);
        pr.head_ref_name = "fix-auth".into();
        pr.title = "Repair login".into();
        app.pull_requests.push(pr);
        for query in ["FIX-AUTH", "#42", "LOGIN"] {
            app.agent_list.switcher.query = query.into();
            assert_eq!(app.agent_switcher_identities(), ["auth"]);
        }
        app.agent_list.switcher.query.clear();
        app.handle_paste("ignored");
        assert!(app.agent_list.switcher.query.is_empty());
        app.handle_key(KeyEvent::new(KeyCode::Char('/'), KeyModifiers::NONE));
        app.handle_paste("bill\ning");
        assert_eq!(app.agent_switcher_identities(), ["billing"]);
        app.handle_paste("missing");
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(app.agent_list.switcher.open);
        assert!(app.attach_background_agent.is_none());
    }

    #[test]
    fn finish_agent_switch_does_not_reopen_switcher_without_terminal() {
        let mut app = app();
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(!app.agent_list.switcher.open);

        app.finish_agent_switch(Some("attach failed".into()));

        assert!(
            !app.agent_list.switcher.open,
            "switcher must not reopen on error when no agent terminal exists"
        );
    }

    #[test]
    fn agent_switcher_popup_footer_uses_standard_popup_help_styling() {
        let app = app();
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(90, 20)).unwrap();
        terminal
            .draw(|frame| app.draw_agent_switcher(frame))
            .unwrap();
        let buf = terminal.backend().buffer();
        let mut footer_row = None;
        for y in 0..20u16 {
            let line: String = (0..90).map(|x| buf[(x, y)].symbol()).collect();
            if line.contains("Enter switch") {
                footer_row = Some((y, line));
                break;
            }
        }
        let (y, line) = footer_row.expect("agent switcher footer row");
        assert!(
            line.contains("│"),
            "expected popup_help pipe separators in {line:?}"
        );
        assert!(
            !line.contains('·'),
            "expected no middle-dot separators in {line:?}"
        );
        let enter_x = line[..line.find("Enter").unwrap()].chars().count() as u16;
        assert_eq!(buf[(enter_x, y)].fg, crate::ui::theme::white());
        assert!(
            buf[(enter_x, y)]
                .modifier
                .contains(ratatui::style::Modifier::BOLD)
        );
    }
}
