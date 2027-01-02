use super::*;
use crate::ui::{popup, theme};
use ratatui::{
    layout::{Alignment, Constraint, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Span, Text},
    widgets::{
        Block, BorderType, Borders, Cell, Clear, List, ListItem, Paragraph, Row, Table, TableState,
    },
};
use unicode_width::UnicodeWidthStr;

impl App {
    pub(super) fn draw_agent_list(&self, frame: &mut ratatui::Frame) {
        let list = &self.agent_list;
        if !list.open {
            return;
        }
        let area = self.content_area(frame.area());
        frame.render_widget(Clear, area);
        let chunks = Layout::vertical([
            Constraint::Length(1),
            Constraint::Min(0),
            Constraint::Length(1),
        ])
        .split(area);
        let visible = self.visible_agent_sessions();
        let count = if list.choosing_worktree {
            list.worktrees.len()
        } else {
            visible.len()
        };
        let label = if list.choosing_worktree {
            "Worktrees"
        } else {
            "Agents"
        };
        let mut right_spans = Vec::new();
        if !list.choosing_worktree {
            for (idx, (state_label, color)) in [
                ("working", theme::yellow()),
                ("input needed", theme::red()),
                ("done", theme::green()),
            ]
            .into_iter()
            .enumerate()
            {
                if idx > 0 {
                    right_spans.push(Span::styled(theme::VERTICAL_SEPARATOR, theme::separator()));
                }
                let state = if state_label == "input needed" {
                    "blocked"
                } else {
                    state_label
                };
                let state_count = list
                    .sessions
                    .iter()
                    .filter(|session| session.state == state)
                    .count();
                right_spans.push(Span::styled(
                    format!("{state_label} {state_count}"),
                    Style::default().fg(if state_count == 0 {
                        theme::dark_gray()
                    } else {
                        color
                    }),
                ));
            }
            right_spans.push(Span::raw(" "));
        }
        let repo_label = format!("{}/{}", self.local_repo.owner, self.local_repo.repo);
        crate::ui::draw_top_header(
            frame,
            self,
            chunks[0],
            crate::ui::TopView::Agents,
            Some((self.visible_prs().len(), self.pull_requests().len())),
            Some(&repo_label),
            right_spans,
        );

        let title = vec![
            Span::styled(
                format!(" {label} "),
                Style::default()
                    .fg(theme::white())
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(format!("[{count}] "), theme::muted()),
        ];
        let block = Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .title(Line::from(title))
            .border_style(crate::ui::theme::panel_border(
                !self.agent_terminal_focused(),
            ));
        let inner = block.inner(chunks[1]);
        frame.render_widget(block, chunks[1]);
        let inner = if !list.choosing_worktree
            && (list.search.editing || !list.search.query().is_empty())
        {
            let search = Layout::vertical([
                Constraint::Length(1),
                Constraint::Length(1),
                Constraint::Min(0),
            ])
            .split(inner);
            let mut spans = vec![popup::search_prompt_span()];
            spans.extend(popup::input_spans(
                list.search.query(),
                list.search.editing.then(|| list.search.cursor_col()),
            ));
            frame.render_widget(Paragraph::new(Line::from(spans)), search[0]);
            frame.render_widget(
                Paragraph::new(crate::ui::list::build_list_separator_line(search[1].width)),
                search[1],
            );
            search[2]
        } else {
            inner
        };
        let show_preview =
            list.preview_open && !list.choosing_worktree && count > 0 && inner.height >= 16;
        let (status, status_style) =
            if let Some(error) = list.error.as_ref().or(list.refresh_error.as_ref()) {
                (error.clone(), theme::emphasis(theme::red()))
            } else if show_preview {
                (String::new(), theme::muted())
            } else {
                let path = if list.choosing_worktree {
                    list.worktrees.get(list.selected).map(|(path, _)| path)
                } else {
                    list.sessions.get(list.selected).map(|session| &session.cwd)
                };
                (
                    path.map(|path| format!(" {}", path.display()))
                        .unwrap_or_default(),
                    theme::muted(),
                )
            };
        let show_status_row = !status.is_empty() && inner.height >= 4;
        let show_status_sep = show_status_row && !show_preview && inner.height >= 5;
        let content = Layout::vertical([
            Constraint::Min(0),
            Constraint::Length(u16::from(show_status_sep)),
            Constraint::Length(u16::from(show_status_row)),
        ])
        .split(inner);
        let panels = Layout::vertical([
            Constraint::Min(0),
            Constraint::Length(if show_preview { 10 } else { 0 }),
        ])
        .split(content[0]);
        let table_area = panels[0];
        let table_header = if list.choosing_worktree { 2 } else { 0 };
        list.viewport_rows
            .set(table_area.height.saturating_sub(table_header) as usize);
        let selected_style = theme::selection_cursor_style();
        if count == 0 {
            let lines = empty_agent_list_lines(
                self.tick_count(),
                list.choosing_worktree,
                list.search.query(),
                list.sessions.len(),
                self.agent_list_initial_loading(),
                table_area,
            );
            draw_centered_empty_lines(frame, table_area, lines);
        } else if list.choosing_worktree {
            let rows = list
                .worktrees
                .iter()
                .enumerate()
                .map(|(index, (path, branch))| {
                    Row::new(vec![
                        Cell::from(popup::selection_marker(index == list.selected))
                            .style(selected_style),
                        Cell::from(branch.clone()).style(if index == list.selected {
                            Style::default().fg(theme::yellow())
                        } else {
                            theme::body()
                        }),
                        Cell::from(path.display().to_string()).style(theme::muted()),
                    ])
                });
            let table = Table::new(
                rows,
                [
                    Constraint::Length(2),
                    Constraint::Percentage(35),
                    Constraint::Min(0),
                ],
            )
            .header(
                Row::new(["", "Branch", "Worktree"])
                    .style(theme::muted())
                    .bottom_margin(1),
            )
            .row_highlight_style(Style::default().bg(theme::selected_row_bg()));
            frame.render_stateful_widget(
                table,
                table_area,
                &mut TableState::default().with_selected((count > 0).then_some(list.selected)),
            );
        } else {
            let width = table_area.width as usize;
            let folders = list
                .sessions
                .iter()
                .map(|session| {
                    session
                        .cwd
                        .file_name()
                        .unwrap_or_else(|| session.cwd.as_os_str())
                        .to_string_lossy()
                        .into_owned()
                })
                .collect::<Vec<_>>();
            let now_ms =
                (time::OffsetDateTime::now_utc().unix_timestamp_nanos() / 1_000_000) as u64;
            let ages = list
                .sessions
                .iter()
                .map(|session| {
                    if session.started_at == 0 {
                        String::new()
                    } else {
                        format!(
                            "{} ago",
                            super::agent_details::elapsed_label(session.started_at, now_ms)
                        )
                    }
                })
                .collect::<Vec<_>>();
            let age_width = if width >= 96 {
                ages.iter().map(|age| age.width()).max().unwrap_or(0)
            } else {
                0
            };
            let session_prs: Vec<Option<&PullRequest>> = list
                .sessions
                .iter()
                .map(|session| self.agent_session_pr(session))
                .collect();
            let session_branches: Vec<&str> = list
                .sessions
                .iter()
                .map(|session| self.agent_session_branch(session))
                .collect();
            let state_width = 6;
            let show_title = width >= 72;
            let number_width = if show_title {
                list.sessions
                    .iter()
                    .enumerate()
                    .map(|(idx, session)| {
                        if rui_core::background_agent::is_repo_agent(&session.identity) {
                            "repo".len()
                        } else {
                            session_prs[idx]
                                .map(|pr| pr.number.to_string().len() + 1)
                                .unwrap_or(0)
                        }
                    })
                    .max()
                    .unwrap_or(0)
            } else {
                0
            };
            let gaps = 3 + if show_title { 3 } else { 0 } + if number_width > 0 { 3 } else { 0 };
            let window_badge_width = if list.sessions.iter().any(|session| session.in_window) {
                "[window]".len() + 3
            } else {
                0
            };
            let available = width.saturating_sub(
                4 + state_width
                    + number_width
                    + gaps
                    + if age_width > 0 { age_width + 3 } else { 0 }
                    + window_badge_width,
            );
            let folder_width = folders
                .iter()
                .map(|folder| folder.width())
                .max()
                .unwrap_or(0)
                .min(24)
                .min(available / if show_title { 3 } else { 2 });
            let branch_width = list
                .sessions
                .iter()
                .enumerate()
                .filter(|(_, session)| {
                    !rui_core::background_agent::is_repo_agent(&session.identity)
                })
                .map(|(idx, _)| session_branches[idx].width().max(1))
                .max()
                .unwrap_or(0)
                .min(32)
                .min(if show_title {
                    available / 3
                } else {
                    available.saturating_sub(folder_width)
                });
            let title_budget = if show_title {
                available.saturating_sub(folder_width + branch_width)
            } else {
                0
            };
            let commit_type_width = if show_title {
                session_prs
                    .iter()
                    .filter_map(|pr| {
                        pr.and_then(|pr| crate::ui::list::parse_conventional_title(&pr.title))
                    })
                    .map(|parsed| crate::ui::list::commit_type_text(&parsed).width())
                    .max()
                    .unwrap_or(0)
                    .min(crate::ui::list::COMMIT_TYPE_COLUMN_MAX)
                    .min(title_budget / 3)
            } else {
                0
            };
            let scope_width = if show_title {
                session_prs
                    .iter()
                    .filter_map(|pr| {
                        pr.and_then(|pr| crate::ui::list::parse_conventional_title(&pr.title))
                            .and_then(|parsed| parsed.scope)
                    })
                    .map(|scope| scope.width())
                    .max()
                    .unwrap_or(0)
                    .min(title_budget / 3)
            } else {
                0
            };
            let prefix_width = if commit_type_width > 0 {
                commit_type_width + 1
            } else {
                0
            } + if scope_width > 0 { scope_width + 1 } else { 0 };
            let subject_width = if show_title {
                list.sessions
                    .iter()
                    .enumerate()
                    .map(|(idx, session)| {
                        let pr = session_prs[idx];
                        if rui_core::background_agent::is_repo_agent(&session.identity)
                            && pr.is_none_or(|pr| pr.title.is_empty())
                        {
                            "Repository agent".width()
                        } else {
                            pr.filter(|pr| !pr.title.is_empty())
                                .map_or(1, |pr| crate::ui::list::title_subject(&pr.title).width())
                        }
                    })
                    .max()
                    .unwrap_or(0)
                    .min(title_budget.saturating_sub(prefix_width))
            } else {
                0
            };
            let title_width = if show_title {
                prefix_width + subject_width
            } else {
                0
            };
            let fit = crate::ui::list::fit_to_width;
            let selected_pos = visible.iter().position(|&index| index == list.selected);
            let visible_height = table_area.height as usize;
            let scroll = selected_pos.map_or(0, |pos| {
                popup::selection_scroll_offset(0, pos, visible.len(), visible_height)
            });
            let items = visible
                .iter()
                .skip(scroll)
                .take(visible_height)
                .enumerate()
                .map(|(row_offset, &index)| {
                    self.register_click_region(
                        ratatui::layout::Rect::new(
                            table_area.x,
                            table_area.y + row_offset as u16,
                            table_area.width,
                            1,
                        ),
                        crate::app::screen_links::ClickTarget::AgentListSession(index),
                    );
                    let session = &list.sessions[index];
                    let pr = session_prs[index];
                    let repo_agent = rui_core::background_agent::is_repo_agent(&session.identity);
                    let task = pr.filter(|pr| !pr.title.is_empty()).map_or(
                        if repo_agent {
                            "Repository agent"
                        } else {
                            "—"
                        },
                        |pr| pr.title.as_str(),
                    );
                    let branch = if repo_agent {
                        ""
                    } else {
                        session_branches[index]
                    };
                    let mut spans = vec![
                        Span::raw("  "),
                        Span::styled(
                            popup::selection_marker(index == list.selected),
                            selected_style,
                        ),
                        Span::raw("  "),
                        Span::styled(
                            crate::ui::background_agent_marker(Some(&session.state)),
                            crate::ui::background_agent_style(Some(&session.state)),
                        ),
                        Span::raw("  "),
                    ];
                    if age_width > 0 {
                        spans.push(Span::styled(fit(&ages[index], age_width), theme::muted()));
                        spans.push(Span::raw("   "));
                    }
                    if folder_width > 0 {
                        spans.push(Span::styled(
                            fit(&folders[index], folder_width),
                            Style::default().fg(theme::cyan()),
                        ));
                        spans.push(Span::raw("   "));
                    }
                    if number_width > 0 {
                        spans.push(Span::styled(
                            fit(
                                &if repo_agent {
                                    "repo".to_string()
                                } else {
                                    pr.map_or_else(String::new, |pr| format!("#{}", pr.number))
                                },
                                number_width,
                            ),
                            if repo_agent {
                                Style::default().fg(theme::magenta())
                            } else {
                                Style::default()
                            },
                        ));
                        spans.push(Span::raw("   "));
                    }
                    if title_width > 0 {
                        let parsed = crate::ui::list::parse_conventional_title(task);
                        if commit_type_width > 0 {
                            spans.push(match parsed.as_ref() {
                                Some(parsed) => Span::styled(
                                    format!(
                                        "{} ",
                                        fit(
                                            &crate::ui::list::commit_type_text(parsed),
                                            commit_type_width
                                        )
                                    ),
                                    crate::ui::list::commit_type_style(parsed),
                                ),
                                None => Span::raw(" ".repeat(commit_type_width + 1)),
                            });
                        }
                        if scope_width > 0 {
                            spans.push(Span::styled(
                                fit(
                                    parsed.and_then(|parsed| parsed.scope).unwrap_or(""),
                                    scope_width,
                                ),
                                Style::default().fg(crate::ui::list::scope_color()),
                            ));
                            spans.push(Span::raw(" "));
                        }
                        if subject_width > 0 {
                            spans.push(Span::styled(
                                fit(crate::ui::list::title_subject(task), subject_width),
                                if repo_agent && pr.is_none_or(|pr| pr.title.is_empty()) {
                                    Style::default().fg(theme::magenta())
                                } else {
                                    crate::ui::list::title_style(index == list.selected)
                                },
                            ));
                        }
                        spans.push(Span::raw("   "));
                    }
                    if branch_width > 0 {
                        spans.push(Span::styled(
                            fit(if branch.is_empty() { "—" } else { branch }, branch_width),
                            theme::muted(),
                        ));
                    }
                    if session.in_window {
                        spans.push(Span::raw("   "));
                        spans.push(Span::styled("[window]", Style::default().fg(theme::cyan())));
                    }
                    let line = Line::from(spans).style(if index == list.selected {
                        Style::default().bg(theme::selected_row_bg())
                    } else {
                        Style::default()
                    });
                    ListItem::new(line)
                });
            frame.render_widget(List::new(items.collect::<Vec<_>>()), table_area);
            crate::ui::scrollbar::render_border_scrollbar(
                frame,
                chunks[1],
                visible.len(),
                visible_height,
                scroll,
                !self.agent_terminal_focused(),
            );
        }
        if show_preview {
            self.draw_agent_preview(frame, panels[1]);
        }
        if show_status_sep {
            frame.render_widget(
                Paragraph::new(crate::ui::list::build_list_separator_line(content[1].width)),
                content[1],
            );
        }
        if show_status_row {
            frame.render_widget(Paragraph::new(status).style(status_style), content[2]);
        }
        let hints: Vec<super::KeyHint> = if list.choosing_worktree {
            super::keymap::ROOT_AGENT_WORKTREES.to_vec()
        } else {
            let mut hints = super::keymap::ROOT_AGENT_LIST.to_vec();
            if list
                .sessions
                .get(list.selected)
                .is_some_and(|session| session.in_window)
            {
                hints.insert(
                    2,
                    super::KeyHint {
                        keys: "d",
                        desc: "detach",
                    },
                );
            }
            hints
        };
        let loading_label = if list.create_worktree.is_some() {
            Some("Creating worktree")
        } else if list.launch.is_some() {
            Some("Starting Agent")
        } else if self.agent_list_refresh_indicator_visible() {
            Some("Loading agents")
        } else if list.details_refresh.is_some() {
            Some("Loading agent details")
        } else {
            None
        };
        let loading_status = crate::ui::review_view::footer_status_text(
            false,
            None,
            loading_label,
            self.spinner_frame(),
        );
        crate::ui::draw_footer_bar_with_hints(frame, self, chunks[2], &hints, loading_status, None);
        if self.active_overlay() == Some(OverlayState::AgentList)
            && let Some(form) = &list.worktree_form
        {
            let (width, _) = popup::large_popup_size(area);
            let inner = popup::render_popup_shell(
                frame,
                area,
                width,
                8.min(area.height.saturating_sub(4)),
                " Create Worktree ",
                &popup::popup_help(&[("Enter", "next"), ("Esc", "cancel")]),
                popup::PopupAccent::Action,
            );
            let input = Layout::vertical([
                Constraint::Length(1),
                Constraint::Length(2),
                Constraint::Min(0),
            ])
            .split(inner);
            frame.render_widget(
                Paragraph::new("Branch name:").style(theme::muted()),
                input[0],
            );
            let cursor = form.branch.cursor();
            crate::ui::review_view::render_text_input(
                &textarea_text(&form.branch),
                (cursor.0, cursor.1),
                input[1],
                frame,
                true,
            );
            frame.render_widget(
                Paragraph::new("Branch name is required.").style(theme::muted()),
                input[2],
            );
        } else if self.active_overlay() == Some(OverlayState::AgentList)
            && let Some(identity) = &list.stop_target
        {
            let session = list
                .sessions
                .iter()
                .find(|session| &session.identity == identity);
            let branch = session
                .and_then(|session| {
                    list.worktrees
                        .iter()
                        .find(|(path, _)| *path == session.cwd)
                        .map(|(_, branch)| branch.as_str())
                })
                .filter(|branch| !branch.is_empty());
            let target = branch
                .map(|branch| format!(" for {branch}"))
                .unwrap_or_default();
            let completed = session.is_some_and(|session| session.state == "done");
            let message = if completed {
                format!("Remove agent{target} from list?")
            } else {
                format!("Stop agent{target}?")
            };
            let help = popup::popup_help(&[
                ("Enter/y", if completed { "remove" } else { "stop" }),
                ("Esc/n", "cancel"),
            ]);
            crate::ui::review_view::draw_confirmation_popup(
                frame,
                self.content_area(frame.area()),
                " Background agent ",
                &message,
                Some(Span::styled(
                    "Conversation and worktree will be kept.",
                    theme::muted(),
                )),
                &help,
                32,
            );
        }
    }
}

fn empty_hint_line(hints: &[(&'static str, &'static str)]) -> Line<'static> {
    let mut spans = Vec::new();
    for (idx, (key, label)) in hints.iter().enumerate() {
        if idx > 0 {
            spans.push(Span::raw("   "));
        }
        spans.push(Span::styled(
            format!("{key} "),
            Style::default()
                .fg(theme::cyan())
                .add_modifier(Modifier::BOLD),
        ));
        spans.push(Span::styled(*label, theme::muted()));
    }
    Line::from(spans)
}

fn draw_centered_empty_lines(frame: &mut ratatui::Frame, area: Rect, lines: Vec<Line<'static>>) {
    if area.width == 0 || area.height == 0 || lines.is_empty() {
        return;
    }
    let text_height = lines.len() as u16;
    let pad = area.height.saturating_sub(text_height) / 2;
    let centered = Rect::new(
        area.x,
        area.y + pad,
        area.width,
        area.height.saturating_sub(pad),
    );
    frame.render_widget(
        Paragraph::new(Text::from(lines)).alignment(Alignment::Center),
        centered,
    );
}

fn empty_agent_list_lines(
    tick: usize,
    choosing_worktree: bool,
    search_query: &str,
    total_sessions: usize,
    refreshing: bool,
    area: Rect,
) -> Vec<Line<'static>> {
    if !choosing_worktree && !search_query.is_empty() {
        let mut lines = vec![Line::from(vec![
            Span::styled(
                "! ",
                Style::default()
                    .fg(theme::yellow())
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!("No agents matching \"{search_query}\""),
                Style::default()
                    .fg(theme::white())
                    .add_modifier(Modifier::BOLD),
            ),
        ])];
        if total_sessions > 0 {
            lines.push(Line::from(Span::styled(
                format!("{total_sessions} agent(s) hidden by search"),
                theme::muted(),
            )));
        }
        lines.push(Line::raw(""));
        lines.push(empty_hint_line(&[("Esc", "clear search")]));
        return lines;
    }
    if !choosing_worktree && refreshing {
        return Vec::new();
    }

    let (heading, hints): (&str, &[(&str, &str)]) = if choosing_worktree {
        ("No worktrees.", &[("N", "new worktree"), ("Esc", "back")])
    } else {
        (
            "No agents.",
            &[
                ("n", "start agent"),
                ("N", "new worktree"),
                ("R", "repo Agent"),
            ],
        )
    };

    let mut lines = Vec::new();
    let mascot = crate::ui::mascot_lines_mood(tick, crate::ui::MascotMood::Happy);
    if area.height >= (mascot.len() + 4) as u16 && area.width >= 11 {
        lines.extend(mascot);
        lines.push(Line::raw(""));
    }
    lines.push(Line::from(Span::styled(
        heading,
        Style::default().fg(theme::green()),
    )));
    lines.push(Line::raw(""));
    lines.push(empty_hint_line(hints));
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn agent_list_shows_loading_operations_in_the_bottom_right_footer() {
        for operation in [
            "Starting Agent",
            "Creating worktree",
            "Loading agents",
            "Loading agent details",
        ] {
            let mut app = App::new_test(LocalRepo {
                root: "/missing/repo".into(),
                owner: "owner".into(),
                repo: "repo".into(),
            });
            app.agent_list.open = true;
            match operation {
                "Starting Agent" => {
                    app.agent_list.launch = Some(tokio::spawn(std::future::pending()))
                }
                "Creating worktree" => {
                    app.agent_list.create_worktree = Some(tokio::spawn(std::future::pending()))
                }
                "Loading agents" => {
                    app.agent_list.refresh = Some(tokio::spawn(std::future::pending()))
                }
                _ => app.agent_list.details_refresh = Some(tokio::spawn(std::future::pending())),
            }
            let mut terminal =
                ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 30)).unwrap();
            terminal.draw(|frame| app.draw(frame)).unwrap();
            let buffer = terminal.backend().buffer();
            let rows = buffer
                .content()
                .chunks(120)
                .map(|row| row.iter().map(|cell| cell.symbol()).collect::<String>())
                .collect::<Vec<_>>();
            assert!(rows[29].trim_end().ends_with(operation), "{}", rows[29]);
            assert!(!rows[..29].join("\n").contains(operation));
            assert_eq!(buffer[(118, 29)].fg, theme::yellow());
        }
    }

    #[test]
    fn agent_list_footer_is_clickable_and_opens_dedicated_agents_help() {
        let mut app = App::new_test(LocalRepo {
            root: "/missing/repo".into(),
            owner: "owner".into(),
            repo: "repo".into(),
        });
        app.agent_list.open = true;
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(100, 24)).unwrap();
        terminal.draw(|frame| app.draw(frame)).unwrap();

        let footer: String = (0..100)
            .map(|x| terminal.backend().buffer().cell((x, 23)).unwrap().symbol())
            .collect();
        assert!(footer.contains("? help"), "{footer}");
        let help_col = footer.find("? help").expect("help hint in footer") as u16;
        assert_eq!(
            app.click_target_at(help_col, 23),
            Some(super::screen_links::ClickTarget::Key(
                crossterm::event::KeyCode::Char('?')
            ))
        );

        app.handle_key(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Char('?'),
            crossterm::event::KeyModifiers::NONE,
        ));
        assert!(app.help_open());
        terminal.draw(|frame| app.draw(frame)).unwrap();
        let rendered: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(rendered.contains("Help: Agents"), "{rendered}");
        assert!(!rendered.contains("Help: PR List"), "{rendered}");
    }

    #[test]
    fn agent_list_toggles_details_like_the_pr_list() {
        let mut app = App::new_test(LocalRepo {
            root: "/missing/repo".into(),
            owner: "owner".into(),
            repo: "repo".into(),
        });
        app.agent_list.open = true;
        app.agent_list.worktrees = vec![("/tmp/feature-worktree".into(), "feature".into())];
        app.agent_list.sessions = vec![super::super::background_agent::AgentSession {
            identity: "rui-agent-owner/repo-1".into(),
            cwd: "/tmp/feature-worktree".into(),
            state: "working".into(),
            started_at: (time::OffsetDateTime::now_utc().unix_timestamp_nanos() / 1_000_000) as u64
                - 7_200_000,
            in_window: false,
        }];
        app.agent_list.details.worktrees.insert(
            "/tmp/feature-worktree".into(),
            Ok(super::super::agent_details::WorktreeSummary {
                files: 2,
                additions: 3,
                deletions: 1,
                unpushed: Some(1),
            }),
        );
        app.agent_list.details.identity = Some("rui-agent-owner/repo-1".into());
        app.agent_list.details.output = Some(Ok("Checking auth tests…".into()));
        let mut pr = PullRequest::for_test("owner", "repo", 1);
        pr.head_ref_name = "feature".into();
        pr.title = "Fix auth flow".into();
        pr.checks_state = crate::types::ChecksState::Success;
        app.pull_requests.push(pr);
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 40)).unwrap();
        terminal.draw(|frame| app.draw(frame)).unwrap();
        let text = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect::<String>();
        for label in ["Fix auth flow", "working", "#1"] {
            assert!(text.contains(label), "Missing {label}: {text}");
        }
        for label in [
            "Elapsed",
            "Changes",
            "Recent output",
            "Checking auth tests…",
        ] {
            assert!(!text.contains(label), "Unexpected {label}: {text}");
        }
        let buffer = terminal.backend().buffer();
        let marker = buffer
            .content()
            .iter()
            .find(|cell| cell.symbol() == "▶")
            .unwrap();
        assert_eq!(marker.fg, theme::selection_cursor_fg());
        let rows = buffer
            .content()
            .chunks(120)
            .map(|row| row.iter().map(|cell| cell.symbol()).collect::<String>())
            .collect::<Vec<_>>();
        assert!(
            rows[0].contains("working 1")
                && rows[0].contains("input needed 0")
                && rows[0].contains("done 0"),
            "{}",
            rows[0]
        );
        assert!(
            rows[1].contains("╭") && rows[1].contains("Agents"),
            "{}",
            rows[1]
        );
        assert!(rows[2].contains("Fix auth flow"), "{}", rows[2]);
        assert!(
            rows[2].contains("feature-worktree") && rows[2].contains("feature"),
            "{}",
            rows[2]
        );
        assert!(!rows[2].contains("/tmp/"), "{}", rows[2]);
        assert!(
            rows[2].contains("⚙   2h 0m ago   feature-worktree"),
            "{}",
            rows[2]
        );
        assert_eq!(buffer[(11, 2)].fg, theme::dark_gray());
        app.handle_key(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Char('v'),
            crossterm::event::KeyModifiers::NONE,
        ));
        terminal.draw(|frame| app.draw(frame)).unwrap();
        let text = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect::<String>();
        for label in [
            "↑1 unpushed",
            "Checking auth tests…",
            "Recent output",
            "/tmp/feature-worktree",
        ] {
            assert!(text.contains(label), "Missing {label}: {text}");
        }
        app.agent_list.details.identity = Some("another-agent".into());
        terminal.draw(|frame| app.draw(frame)).unwrap();
        let text = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect::<String>();
        assert!(!text.contains("Checking auth tests…"));
        app.handle_key(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Char('v'),
            crossterm::event::KeyModifiers::NONE,
        ));
        terminal.draw(|frame| app.draw(frame)).unwrap();
        let text = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect::<String>();
        assert!(!text.contains("Recent output"));
    }

    #[test]
    fn agent_rows_label_a_repository_agent() {
        let mut app = App::new_test(LocalRepo {
            root: "/missing/repo".into(),
            owner: "owner".into(),
            repo: "repo".into(),
        });
        app.agent_list.open = true;
        app.agent_list.worktrees = vec![("/tmp/checkout".into(), "main".into())];
        app.agent_list.sessions = vec![
            super::super::background_agent::AgentSession {
                identity: rui_core::background_agent::repo_agent_identity("owner", "repo"),
                cwd: "/tmp/checkout".into(),
                state: "working".into(),
                started_at: 0,
                in_window: false,
            },
            super::super::background_agent::AgentSession {
                identity: "rui-agent-owner/repo-1".into(),
                cwd: "/tmp/auth".into(),
                state: "done".into(),
                started_at: 0,
                in_window: false,
            },
        ];
        app.agent_list
            .worktrees
            .push(("/tmp/auth".into(), "feat/auth".into()));
        let mut pr = PullRequest::for_test("owner", "repo", 1);
        pr.head_ref_name = "feat/auth".into();
        pr.title = "Fix auth flow".into();
        app.pull_requests.push(pr);
        let width = 160;
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(width, 12)).unwrap();
        terminal.draw(|frame| app.draw(frame)).unwrap();
        let buffer = terminal.backend().buffer();
        let row = |y: usize| {
            buffer.content()[y * width as usize..(y + 1) * width as usize]
                .iter()
                .map(|cell| cell.symbol())
                .collect::<String>()
        };
        let repo = row(2);
        assert!(repo.contains("repo"), "{repo}");
        assert!(repo.contains("Repository agent"), "{repo}");
        assert!(!repo.contains("main"), "{repo}");
        let x = repo[..repo.find("repo").unwrap()].width() as u16;
        assert_eq!(buffer[(x, 2)].fg, theme::magenta());
        let pr_row = row(3);
        assert!(pr_row.contains("#1"), "{pr_row}");
        assert!(pr_row.contains("Fix auth"), "{pr_row}");
    }

    #[test]
    fn agent_rows_use_pr_list_title_and_metadata_colors() {
        let mut app = App::new_test(LocalRepo {
            root: "/missing/repo".into(),
            owner: "owner".into(),
            repo: "repo".into(),
        });
        app.agent_list.open = true;
        for number in 1..=2 {
            let branch = format!("feat/auth-{number}");
            let cwd = PathBuf::from(format!("/tmp/auth-{number}"));
            app.agent_list.worktrees.push((cwd.clone(), branch.clone()));
            app.agent_list
                .sessions
                .push(super::super::background_agent::AgentSession {
                    identity: format!("rui-agent-owner/repo-{number}"),
                    cwd,
                    state: "done".into(),
                    started_at: 0,
                    in_window: false,
                });
            let mut pr = PullRequest::for_test("owner", "repo", number);
            pr.head_ref_name = branch;
            let kind = if number == 1 { "fix" } else { "feat" };
            pr.title = format!("{kind}(login): Fix auth flow {number}");
            app.pull_requests.push(pr);
        }
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 24)).unwrap();
        terminal.draw(|frame| app.draw(frame)).unwrap();
        let buffer = terminal.backend().buffer();
        let row = |y: usize| {
            buffer.content()[y * 120..(y + 1) * 120]
                .iter()
                .map(|cell| cell.symbol())
                .collect::<String>()
        };
        assert!(row(2).contains("Fix auth flow 1"));
        assert!(row(3).contains("Fix auth flow 2"));
        let first = row(2);
        for (label, color) in [
            ("auth-1", theme::cyan()),
            ("#1", ratatui::style::Color::Reset),
            ("fix", theme::red()),
            ("login", crate::ui::list::scope_color()),
            ("feat/auth-1", theme::dark_gray()),
        ] {
            let x = first[..first.find(label).unwrap()].width() as u16;
            assert_eq!(buffer[(x, 2)].fg, color, "{label}");
        }
        let x = first[..first.find("Fix auth").unwrap()].width() as u16;
        assert_eq!(buffer[(x, 2)].fg, theme::white());
        assert!(
            buffer[(x, 2)]
                .modifier
                .contains(ratatui::style::Modifier::BOLD)
        );
        let second = row(3);
        let x = second[..second.find("Fix auth").unwrap()].width() as u16;
        assert_eq!(buffer[(x, 3)].fg, theme::white());
        let x = second[..second.find("feat ").unwrap()].width() as u16;
        assert_eq!(buffer[(x, 3)].fg, theme::green());
        assert_eq!(
            first[..first.find("login").unwrap()].width(),
            second[..second.find("login").unwrap()].width(),
            "scope column should align vertically across fix and feat:\n{first}\n{second}"
        );
        assert_eq!(
            first[..first.find("Fix auth").unwrap()].width(),
            second[..second.find("Fix auth").unwrap()].width(),
            "subject column should align vertically across fix and feat:\n{first}\n{second}"
        );
    }

    #[test]
    fn agent_rows_align_columns_and_keep_long_names_from_displacing_the_title() {
        let mut app = App::new_test(LocalRepo {
            root: "/missing/repo".into(),
            owner: "owner".into(),
            repo: "repo".into(),
        });
        app.agent_list.open = true;
        for (number, folder, branch, title) in [
            (1, "auth", "feat/auth", "Fix auth flow".to_string()),
            (
                120,
                "billing-worktree-with-a-long-name",
                "fix/payments-with-a-very-long-branch-name",
                "Fix billing flow ".repeat(8),
            ),
        ] {
            let cwd = PathBuf::from("/tmp").join(folder);
            app.agent_list.worktrees.push((cwd.clone(), branch.into()));
            app.agent_list
                .sessions
                .push(super::super::background_agent::AgentSession {
                    identity: format!("rui-agent-owner/repo-{number}"),
                    cwd,
                    state: if number == 1 { "working" } else { "blocked" }.into(),
                    started_at: 0,
                    in_window: false,
                });
            let mut pr = PullRequest::for_test("owner", "repo", number);
            pr.head_ref_name = branch.into();
            pr.title = title;
            app.pull_requests.push(pr);
        }
        for width in [80, 120, 160] {
            let mut terminal =
                ratatui::Terminal::new(ratatui::backend::TestBackend::new(width, 12)).unwrap();
            terminal.draw(|frame| app.draw(frame)).unwrap();
            let buffer = terminal.backend().buffer();
            let rows = buffer
                .content()
                .chunks(width as usize)
                .map(|row| row.iter().map(|cell| cell.symbol()).collect::<String>())
                .collect::<Vec<_>>();
            let first = &rows[2];
            let second = &rows[3];
            let column = |row: &str, label: &str| row.find(label).map(|index| row[..index].width());
            let title_x = column(first, "Fix auth").unwrap();
            assert_eq!(
                Some(title_x),
                column(second, "Fix billing"),
                "{first}\n{second}"
            );
            assert!(
                column(first, "auth").unwrap() < column(first, "#1").unwrap(),
                "{first}"
            );
            assert!(title_x < column(first, "feat/auth").unwrap(), "{first}");
            assert!(column(first, "#1").unwrap() < title_x, "{first}");
            assert_eq!(
                column(first, "auth"),
                column(second, "billing-work"),
                "{first}\n{second}"
            );
            assert_eq!(
                column(first, "feat/auth"),
                column(second, "fix/payments"),
                "{first}\n{second}"
            );
            assert!(
                !second.contains("billing-worktree-with-a-long-name"),
                "{second}"
            );
            assert!(
                !second.contains("fix/payments-with-a-very-long-branch-name"),
                "{second}"
            );
            assert!(second.contains('…'), "{second}");
            assert_eq!(buffer[(title_x as u16, 2)].fg, theme::white());
            assert_eq!(
                buffer[(column(first, "auth").unwrap() as u16, 2)].fg,
                theme::cyan()
            );
            assert_eq!(
                buffer[(column(first, "feat/auth").unwrap() as u16, 2)].fg,
                theme::dark_gray()
            );
        }
    }

    #[test]
    fn agent_branch_column_follows_titles_without_stretching_to_the_terminal_edge() {
        let mut app = App::new_test(LocalRepo {
            root: "/missing/repo".into(),
            owner: "owner".into(),
            repo: "repo".into(),
        });
        app.agent_list.open = true;
        app.agent_list.worktrees = vec![("/tmp/auth".into(), "feat/auth".into())];
        app.agent_list.sessions = vec![super::super::background_agent::AgentSession {
            identity: "rui-agent-owner/repo-1".into(),
            cwd: "/tmp/auth".into(),
            state: "working".into(),
            started_at: 0,
            in_window: false,
        }];
        let mut pr = PullRequest::for_test("owner", "repo", 1);
        pr.head_ref_name = "feat/auth".into();
        pr.title = "Fix auth flow".into();
        app.pull_requests.push(pr);
        let mut branch_positions = Vec::new();
        for width in [80, 120, 160] {
            let mut terminal =
                ratatui::Terminal::new(ratatui::backend::TestBackend::new(width, 12)).unwrap();
            terminal.draw(|frame| app.draw(frame)).unwrap();
            let row = terminal.backend().buffer().content()[width as usize * 2..width as usize * 3]
                .iter()
                .map(|cell| cell.symbol())
                .collect::<String>();
            assert!(row.contains("Fix auth flow   feat/auth"), "{row}");
            branch_positions.push(row.find("feat/auth").unwrap());
        }
        assert!(
            branch_positions
                .windows(2)
                .all(|positions| positions[0] == positions[1])
        );
    }

    #[test]
    fn agent_state_matches_pr_list_marker_at_every_terminal_width() {
        for (state, symbol, color) in [
            ("working", "⚙", theme::yellow()),
            ("blocked", "?", theme::red()),
            ("done", "⚙", theme::green()),
        ] {
            let mut app = App::new_test(LocalRepo {
                root: "/missing/repo".into(),
                owner: "owner".into(),
                repo: "repo".into(),
            });
            app.agent_list.open = true;
            app.agent_list.worktrees = vec![("/tmp/auth".into(), "feat/auth".into())];
            app.agent_list.sessions = vec![super::super::background_agent::AgentSession {
                identity: "rui-agent-owner/repo-1".into(),
                cwd: "/tmp/auth".into(),
                state: state.into(),
                started_at: 0,
                in_window: false,
            }];
            for width in [20, 80, 120] {
                let mut terminal =
                    ratatui::Terminal::new(ratatui::backend::TestBackend::new(width, 12)).unwrap();
                terminal.draw(|frame| app.draw(frame)).unwrap();
                let buffer = terminal.backend().buffer();
                for x in [5, 6, 8, 9, 10] {
                    assert_eq!(buffer[(x, 2)].symbol(), " ");
                }
                assert_eq!(buffer[(7, 2)].symbol(), symbol);
                assert_eq!(buffer[(7, 2)].fg, color);
                assert_eq!(
                    buffer[(7, 2)]
                        .modifier
                        .contains(ratatui::style::Modifier::BOLD),
                    state == "blocked"
                );
                if width >= 80 {
                    assert_eq!(buffer[(11, 2)].symbol(), "a");
                }
                app.tick_count = 2;
                terminal.draw(|frame| app.draw(frame)).unwrap();
                assert_eq!(terminal.backend().buffer()[(7, 2)].symbol(), symbol);
                app.tick_count = 0;
            }
        }
    }

    #[test]
    fn agent_stop_confirmation_uses_a_centered_action_popup_and_cancels_with_escape() {
        for state in ["working", "done"] {
            let mut app = App::new_test(LocalRepo {
                root: "/missing/repo".into(),
                owner: "owner".into(),
                repo: "repo".into(),
            });
            app.agent_list.open = true;
            app.agent_list.worktrees = vec![("/tmp/feature".into(), "feature".into())];
            app.agent_list.sessions = vec![super::super::background_agent::AgentSession {
                identity: "rui-agent-owner/repo-1".into(),
                cwd: "/tmp/feature".into(),
                state: state.into(),
                started_at: 0,
                in_window: false,
            }];
            app.handle_key(crossterm::event::KeyEvent::new(
                crossterm::event::KeyCode::Char('x'),
                crossterm::event::KeyModifiers::NONE,
            ));
            for (width, height) in [(120, 40), (20, 8), (1, 1)] {
                let mut terminal =
                    ratatui::Terminal::new(ratatui::backend::TestBackend::new(width, height))
                        .unwrap();
                terminal.draw(|frame| app.draw(frame)).unwrap();
                if width == 120 {
                    let buffer = terminal.backend().buffer();
                    let rows: Vec<_> = buffer
                        .content()
                        .chunks(width as usize)
                        .map(|row| row.iter().map(|cell| cell.symbol()).collect::<String>())
                        .collect();
                    let title_row = rows
                        .iter()
                        .position(|row| row.contains("Background agent"))
                        .unwrap();
                    assert!((16..=19).contains(&title_row));
                    let border = buffer
                        .content()
                        .iter()
                        .find(|cell| cell.symbol() == "╭" && cell.fg == theme::yellow());
                    assert!(border.is_some());
                    let text = rows.join("\n");
                    let prompt = if state == "done" {
                        "Remove agent for feature from list?"
                    } else {
                        "Stop agent for feature?"
                    };
                    assert!(text.contains(prompt), "{text}");
                    assert!(
                        text.contains("Conversation and worktree will be kept."),
                        "{text}"
                    );
                    assert!(text.contains("Esc/n cancel"), "{text}");
                    assert!(rows[39].contains("Tab PRs"));
                }
            }
            app.handle_key(crossterm::event::KeyEvent::new(
                crossterm::event::KeyCode::Esc,
                crossterm::event::KeyModifiers::NONE,
            ));
            assert!(app.agent_list.stop_target.is_none());
            assert!(app.agent_list.open);
        }
    }

    #[test]
    fn agent_instruction_popup_is_drawn_over_the_agent_screen() {
        let mut app = App::new_test(LocalRepo {
            root: "/missing/repo".into(),
            owner: "owner".into(),
            repo: "repo".into(),
        });
        app.agent_list.open = true;
        app.agent_list.choosing_worktree = true;
        app.agent_list.worktrees = vec![("/tmp/feature".into(), "feature".into())];
        app.handle_key(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Enter,
            crossterm::event::KeyModifiers::NONE,
        ));
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 40)).unwrap();
        terminal.draw(|frame| app.draw(frame)).unwrap();
        let text = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect::<String>();
        assert!(text.contains("Start Background Agent"), "{text}");
        assert!(
            text.contains("Optional first instruction for feature:"),
            "{text}"
        );
        assert!(text.contains("Worktrees [1]"), "{text}");
        assert!(!text.contains("fetching pull requests"), "{text}");
    }

    #[test]
    fn agent_list_marks_window_attached_sessions_and_shows_detach_hint() {
        let mut app = App::new_test(LocalRepo {
            root: "/missing/repo".into(),
            owner: "owner".into(),
            repo: "repo".into(),
        });
        app.agent_list.open = true;
        app.agent_list.worktrees = vec![("/tmp/feature".into(), "feature".into())];
        app.agent_list.sessions = vec![super::super::background_agent::AgentSession {
            identity: "rui-agent-owner/repo-1".into(),
            cwd: "/tmp/feature".into(),
            state: "working".into(),
            started_at: 0,
            in_window: true,
        }];
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 20)).unwrap();
        terminal.draw(|frame| app.draw(frame)).unwrap();
        let rows: Vec<String> = terminal
            .backend()
            .buffer()
            .content()
            .chunks(120)
            .map(|row| row.iter().map(|cell| cell.symbol()).collect::<String>())
            .collect();
        assert!(rows[2].contains("[window]"), "{}", rows[2]);
        assert!(rows[19].contains("d detach"), "{}", rows[19]);
    }

    #[test]
    fn agent_list_empty_state_centers_mascot_heading_and_key_hints() {
        let mut app = App::new_test(LocalRepo {
            root: "/missing/repo".into(),
            owner: "owner".into(),
            repo: "repo".into(),
        });
        app.agent_list.open = true;

        let width = 120u16;
        let height = 30u16;
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(width, height)).unwrap();
        terminal.draw(|frame| app.draw(frame)).unwrap();
        let buffer = terminal.backend().buffer();
        let rows: Vec<String> = buffer
            .content()
            .chunks(width as usize)
            .map(|row| row.iter().map(|cell| cell.symbol()).collect::<String>())
            .collect();

        let heading_row = rows
            .iter()
            .position(|row| row.contains("No agents."))
            .expect("empty heading should be rendered");
        assert!(
            (10..=20).contains(&heading_row),
            "heading should be vertically centered, got row {heading_row}:\n{}",
            rows.join("\n")
        );
        let heading_x =
            rows[heading_row][..rows[heading_row].find("No agents.").unwrap()].width() as u16;
        assert!(
            heading_x > 40,
            "heading should be horizontally centered, got col {heading_x}"
        );
        assert_eq!(buffer[(heading_x, heading_row as u16)].fg, theme::green());

        let has_mascot = buffer
            .content()
            .iter()
            .any(|cell| cell.fg == theme::mascot_body());
        assert!(has_mascot, "empty agent list should render mascot");

        let hints_row = rows
            .iter()
            .position(|row| row.contains("n start agent"))
            .expect("empty key hints should be rendered");
        assert!(
            rows[hints_row].contains("N new worktree") && rows[hints_row].contains("R repo Agent"),
            "{}",
            rows[hints_row]
        );
        for key in ["n start agent", "N new worktree", "R repo Agent"] {
            let x = rows[hints_row][..rows[hints_row].find(key).unwrap()].width() as u16;
            assert_eq!(buffer[(x, hints_row as u16)].fg, theme::cyan());
            assert!(
                buffer[(x, hints_row as u16)]
                    .modifier
                    .contains(Modifier::BOLD)
            );
        }

        // Short terminal omits mascot so heading and hints remain visible.
        let mut short = ratatui::Terminal::new(ratatui::backend::TestBackend::new(80, 7)).unwrap();
        short.draw(|frame| app.draw(frame)).unwrap();
        let short_text: String = short
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(short_text.contains("No agents."), "{short_text}");
        assert!(short_text.contains("n start agent"), "{short_text}");
    }

    #[test]
    fn agent_list_empty_worktrees_centers_mascot_and_hides_table_header() {
        let mut app = App::new_test(LocalRepo {
            root: "/missing/repo".into(),
            owner: "owner".into(),
            repo: "repo".into(),
        });
        app.agent_list.open = true;
        app.agent_list.choosing_worktree = true;

        let width = 100u16;
        let height = 26u16;
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(width, height)).unwrap();
        terminal.draw(|frame| app.draw(frame)).unwrap();
        let buffer = terminal.backend().buffer();
        let rows: Vec<String> = buffer
            .content()
            .chunks(width as usize)
            .map(|row| row.iter().map(|cell| cell.symbol()).collect::<String>())
            .collect();
        let full_text = rows.join("\n");

        assert!(!full_text.contains("Branch"), "{full_text}");
        let heading_row = rows
            .iter()
            .position(|row| row.contains("No worktrees."))
            .expect("empty worktrees heading should be rendered");
        let heading_x =
            rows[heading_row][..rows[heading_row].find("No worktrees.").unwrap()].width() as u16;
        assert!(heading_x > 30, "expected centered heading, got {heading_x}");
        assert_eq!(buffer[(heading_x, heading_row as u16)].fg, theme::green());
        assert!(
            buffer
                .content()
                .iter()
                .any(|cell| cell.fg == theme::mascot_body()),
            "empty worktrees should render mascot"
        );
        let hints_row = rows
            .iter()
            .position(|row| row.contains("N new worktree"))
            .expect("empty worktrees hints should be rendered");
        assert!(rows[hints_row].contains("Esc back"), "{}", rows[hints_row]);
    }

    #[test]
    fn agent_list_empty_search_matches_filtered_pr_list_style() {
        let mut app = App::new_test(LocalRepo {
            root: "/missing/repo".into(),
            owner: "owner".into(),
            repo: "repo".into(),
        });
        app.agent_list.open = true;
        app.agent_list.sessions = vec![super::super::background_agent::AgentSession {
            identity: "rui-agent-owner/repo-1".into(),
            cwd: "/tmp/feature".into(),
            state: "done".into(),
            started_at: 0,
            in_window: false,
        }];
        app.agent_list.search.text.insert_str("missing");

        let width = 100u16;
        let height = 24u16;
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(width, height)).unwrap();
        terminal.draw(|frame| app.draw(frame)).unwrap();
        let buffer = terminal.backend().buffer();
        let rows: Vec<String> = buffer
            .content()
            .chunks(width as usize)
            .map(|row| row.iter().map(|cell| cell.symbol()).collect::<String>())
            .collect();

        let heading_row = rows
            .iter()
            .position(|row| row.contains("No agents matching \"missing\""))
            .expect("filtered empty heading should be rendered");
        let bang_x =
            rows[heading_row][..rows[heading_row].find("! No agents").unwrap()].width() as u16;
        assert!(bang_x > 20, "heading should be centered, got col {bang_x}");
        assert_eq!(buffer[(bang_x, heading_row as u16)].fg, theme::yellow());
        assert!(
            buffer[(bang_x, heading_row as u16)]
                .modifier
                .contains(Modifier::BOLD)
        );
        let text_x = bang_x + 2;
        assert_eq!(buffer[(text_x, heading_row as u16)].fg, theme::white());
        assert!(
            buffer[(text_x, heading_row as u16)]
                .modifier
                .contains(Modifier::BOLD)
        );

        let full_text = rows.join("\n");
        assert!(
            full_text.contains("1 agent(s) hidden by search"),
            "{full_text}"
        );
        let hints_row = rows
            .iter()
            .position(|row| row.contains("Esc clear search"))
            .expect("clear search hint should be rendered");
        let esc_x =
            rows[hints_row][..rows[hints_row].find("Esc clear search").unwrap()].width() as u16;
        assert_eq!(buffer[(esc_x, hints_row as u16)].fg, theme::cyan());

        // When no sessions exist at all, omit the "0 agent(s) hidden" subtitle.
        app.agent_list.sessions.clear();
        terminal.draw(|frame| app.draw(frame)).unwrap();
        let text_without_sessions: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(
            text_without_sessions.contains("No agents matching \"missing\""),
            "{text_without_sessions}"
        );
        assert!(
            !text_without_sessions.contains("0 agent(s) hidden"),
            "{text_without_sessions}"
        );
    }

    #[tokio::test]
    async fn agent_list_periodic_background_refresh_does_not_blank_empty_state_or_flash_footer() {
        let mut app = App::new_test(LocalRepo {
            root: "/missing/repo".into(),
            owner: "owner".into(),
            repo: "repo".into(),
        });
        app.agent_list.open = true;
        app.agent_list.last_refresh = Some(std::time::Instant::now());
        app.agent_list.refresh = Some(tokio::spawn(async { Ok(Vec::new()) }));
        while !app.agent_list.refresh.as_ref().unwrap().is_finished() {
            tokio::task::yield_now().await;
        }
        assert!(app.poll_agent_list().await);

        // Next periodic 2s background refresh starts while list is already loaded.
        app.agent_list.refresh = Some(tokio::spawn(std::future::pending()));
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 30)).unwrap();
        terminal.draw(|frame| app.draw(frame)).unwrap();
        let buffer = terminal.backend().buffer();
        let text: String = buffer.content().iter().map(|cell| cell.symbol()).collect();
        assert!(
            text.contains("No agents."),
            "periodic background refresh should not blank empty state: {text}"
        );
        assert!(
            buffer
                .content()
                .iter()
                .any(|cell| cell.fg == theme::mascot_body()),
            "periodic background refresh should keep mascot visible"
        );
        assert!(
            !text.contains("Loading agents"),
            "periodic background refresh should not flash footer loading indicator: {text}"
        );

        // Manual refresh via `r` shows the footer indicator without blanking the empty state.
        app.handle_key(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Char('r'),
            crossterm::event::KeyModifiers::NONE,
        ));
        terminal.draw(|frame| app.draw(frame)).unwrap();
        let manual_text: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(manual_text.contains("No agents."), "{manual_text}");
        assert!(manual_text.contains("Loading agents"), "{manual_text}");
    }
}
