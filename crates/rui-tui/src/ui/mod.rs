use crate::types::ReviewerStatePresentation as _;
use ratatui::{
    Frame,
    layout::{Alignment, Constraint, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Clear, Padding, Paragraph, Wrap},
};

use crate::app::{ActiveOperation, App};
use crate::types::{ReviewerInfo, ReviewerState, Screen};
use popup::{PopupAccent, popup_help, render_popup_shell};
use review_view::render_text_input;

pub(crate) mod agent_messages;
pub(crate) mod fetch_remote;
pub mod help;
pub(crate) mod icons;
pub(crate) mod labels;
pub mod list;
pub mod popup;
pub mod review_view;
pub(crate) mod scrollbar;
mod sections;
pub(crate) mod task_log;
pub(crate) mod theme;
pub(crate) mod which_key;

pub use help::draw_help;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TopView {
    PullRequests,
    Agents,
}

/// Renders a kura-style 1-line top header bar with brand wordmark, view switcher
/// (`PRs` / `Agents`), repo label, and right-aligned compact telemetry.
pub(crate) fn draw_top_header(
    frame: &mut Frame,
    app: &App,
    area: Rect,
    active_view: TopView,
    pr_counts: Option<(usize, usize)>,
    repo_label: Option<&str>,
    right_spans: Vec<Span<'static>>,
) {
    if area.width == 0 || area.height == 0 {
        return;
    }

    let mut left: Vec<Span<'static>> = vec![
        Span::styled(
            " rui",
            Style::default()
                .fg(theme::cyan())
                .add_modifier(Modifier::BOLD),
        ),
        Span::raw("   "),
    ];

    let active_tab_style = Style::default()
        .fg(theme::cyan())
        .add_modifier(Modifier::BOLD | Modifier::UNDERLINED);
    let inactive_tab_style = theme::muted();

    let prs_label = match pr_counts {
        Some((visible, total)) if visible != total => format!("PRs ({visible}/{total})"),
        Some((_, total)) => format!("PRs ({total})"),
        None => "PRs".to_string(),
    };
    let prs_x: u16 = left.iter().map(Span::width).sum::<usize>() as u16;
    let prs_w: u16 = unicode_width::UnicodeWidthStr::width(prs_label.as_str()) as u16;
    left.push(Span::styled(
        prs_label,
        if active_view == TopView::PullRequests {
            active_tab_style
        } else {
            inactive_tab_style
        },
    ));

    let mut agents_span_bounds: Option<(u16, u16)> = None;
    if !app.local_mode() {
        left.push(Span::raw("   "));
        let agents_x: u16 = left.iter().map(Span::width).sum::<usize>() as u16;
        let (total_agents, working_agents, blocked_agents) = app.agent_summary_counts();
        left.push(Span::styled(
            "Agents",
            if active_view == TopView::Agents {
                active_tab_style
            } else {
                inactive_tab_style
            },
        ));
        if blocked_agents > 0 {
            left.push(Span::styled(
                format!("{}{blocked_agents}", icons::header_agent_prefix(true)),
                Style::default()
                    .fg(theme::red())
                    .add_modifier(Modifier::BOLD),
            ));
        } else if working_agents > 0 {
            left.push(Span::styled(
                format!("{}{working_agents}", icons::header_agent_prefix(false)),
                Style::default().fg(theme::yellow()),
            ));
        } else if total_agents > 0 {
            left.push(Span::styled(format!(" ({total_agents})"), theme::muted()));
        }
        let agents_end: u16 = left.iter().map(Span::width).sum::<usize>() as u16;
        agents_span_bounds = Some((agents_x, agents_end.saturating_sub(agents_x)));
    }

    if let Some(repo) = repo_label
        && !repo.is_empty()
    {
        left.push(Span::styled(theme::VERTICAL_SEPARATOR, theme::separator()));
        left.push(Span::styled(
            repo.to_string(),
            Style::default().fg(theme::text_body()),
        ));
    }

    let right_line = Line::from(right_spans);
    let right_width = (right_line.width() as u16).min(area.width.saturating_sub(8));
    let cols =
        Layout::horizontal([Constraint::Fill(1), Constraint::Length(right_width)]).split(area);

    frame.render_widget(Paragraph::new(Line::from(left)), cols[0]);
    if prs_x < cols[0].width && prs_w > 0 {
        let clamped_w = prs_w.min(cols[0].width.saturating_sub(prs_x));
        app.register_click_region(
            Rect::new(cols[0].x + prs_x, cols[0].y, clamped_w, 1),
            crate::app::screen_links::ClickTarget::TopTabPrs,
        );
    }
    if let Some((agents_x, agents_w)) = agents_span_bounds
        && agents_x < cols[0].width
        && agents_w > 0
    {
        let clamped_w = agents_w.min(cols[0].width.saturating_sub(agents_x));
        app.register_click_region(
            Rect::new(cols[0].x + agents_x, cols[0].y, clamped_w, 1),
            crate::app::screen_links::ClickTarget::TopTabAgents,
        );
    }
    if right_width > 0 {
        frame.render_widget(
            Paragraph::new(right_line).alignment(Alignment::Right),
            cols[1],
        );
    }
}

const BACKGROUND_AGENT_MARKER: &str = "⚙ ";

pub(crate) fn focused_panel_border_style() -> Style {
    theme::panel_border(true)
}

pub(crate) fn title_field(
    label: &str,
    values: impl IntoIterator<Item = (String, Color)>,
) -> Vec<Span<'static>> {
    let dim = theme::muted();
    let mut spans = vec![
        Span::styled(theme::VERTICAL_SEPARATOR, theme::separator()),
        Span::styled(format!("{label}: "), dim),
    ];
    for (index, (value, color)) in values.into_iter().enumerate() {
        if index > 0 {
            spans.push(Span::styled(", ", dim));
        }
        spans.push(Span::styled(value, Style::default().fg(color)));
    }
    spans
}

pub(crate) fn title_filter_chip(label: &str, color: Color) -> Vec<Span<'static>> {
    title_filter_chip_parts([(label.to_string(), color)])
}

pub(crate) fn title_filter_chip_parts(
    parts: impl IntoIterator<Item = (String, Color)>,
) -> Vec<Span<'static>> {
    let parts = parts.into_iter().collect::<Vec<_>>();
    let edge_color = parts
        .first()
        .map_or(theme::text_muted(), |(_, color)| *color);
    let chip_style = Style::default()
        .bg(theme::selected_row_bg())
        .add_modifier(Modifier::BOLD);
    let chip_part_style = |color| chip_style.fg(color);
    let mut spans = vec![
        Span::styled(theme::VERTICAL_SEPARATOR, theme::separator()),
        Span::styled(" ", chip_part_style(edge_color)),
    ];
    spans.extend(
        parts
            .iter()
            .map(|(part, color)| Span::styled(part.clone(), chip_part_style(*color))),
    );
    spans.push(Span::styled(" ", chip_part_style(edge_color)));
    spans
}

fn help_keycap_style(fg: Color) -> Style {
    Style::new()
        .fg(fg)
        .bg(crate::ui::theme::selected_row_bg())
        .add_modifier(Modifier::BOLD)
}
fn help_desc_style() -> Style {
    Style::new().fg(crate::ui::theme::dark_gray())
}

pub fn help_line(groups: Vec<Vec<Span<'static>>>) -> Line<'static> {
    let mut spans = Vec::new();
    for group in groups {
        spans.extend(group);
    }
    Line::from(spans)
}

pub fn hk(key: &str, desc: &str) -> Vec<Span<'static>> {
    vec![
        Span::styled(
            key.to_string(),
            help_keycap_style(crate::ui::theme::white()),
        ),
        Span::styled(format!(" {desc}  "), help_desc_style()),
    ]
}

fn hint_accent(key: &str, desc: &str) -> Option<Color> {
    match (key, desc) {
        ("R", "review") => Some(theme::yellow()),
        ("a", "actions")
        | ("Enter/l", "open")
        | ("Enter/l", "diff")
        | ("Enter", "open")
        | ("Enter", "start") => Some(theme::cyan()),
        _ => None,
    }
}

pub(crate) fn hint_groups_from_hints(
    hints: &[crate::app::KeyHint],
    group_size: usize,
) -> Vec<Vec<Span<'static>>> {
    hints
        .chunks(group_size.max(1))
        .map(|chunk| {
            chunk
                .iter()
                .flat_map(|hint| {
                    if let Some(color) = hint_accent(hint.keys, hint.desc) {
                        vec![
                            Span::styled(hint.keys.to_string(), help_keycap_style(color)),
                            Span::styled(format!(" {}  ", hint.desc), Style::default().fg(color)),
                        ]
                    } else {
                        hk(hint.keys, hint.desc)
                    }
                })
                .collect::<Vec<_>>()
        })
        .collect()
}

fn background_agent_color(state: Option<&str>) -> Color {
    match state {
        Some("blocked" | "error") => theme::red(),
        Some("done") => theme::green(),
        Some("idle") => theme::dark_gray(),
        _ => theme::yellow(),
    }
}

pub(crate) fn background_agent_marker(state: Option<&str>) -> &'static str {
    icons::agent_marker(state)
}

pub(crate) fn background_agent_style(state: Option<&str>) -> Style {
    let style = Style::default().fg(background_agent_color(state));
    if matches!(state, Some("blocked" | "error")) {
        style.add_modifier(Modifier::BOLD)
    } else {
        style
    }
}

fn background_agent_footer(app: &App) -> Vec<Span<'static>> {
    let index = match app.screen() {
        Screen::List => app.selected_index(),
        Screen::Review(index) => *index,
    };
    if !app
        .pull_requests()
        .get(index)
        .is_some_and(|pr| app.background_agent_available(pr))
    {
        return Vec::new();
    }
    let pr = &app.pull_requests()[index];
    let state = app.background_agent_state(pr);
    let marker = background_agent_marker(state).trim_end();
    let in_window = app.background_agent_in_window(pr);
    let label = match state {
        Some("blocked") if in_window => format!("{marker} input needed · ba: respond · window"),
        Some("blocked") => format!("{marker} input needed · ba: respond"),
        Some(state) if in_window => format!("{marker} {state} · window"),
        Some(state) => format!("{marker} {state}"),
        None if in_window => format!("{marker} · window"),
        None => marker.to_string(),
    };
    vec![Span::styled(label, background_agent_style(state))]
}

pub(crate) fn draw_agent_instruction_popup(frame: &mut Frame, app: &App) {
    let area = app.content_area(frame.area());
    if let Some(send_state) = app.agent_prompt_send_state() {
        draw_send_agent_prompt_popup(frame, app, area, send_state);
        return;
    }
    let popup_w = (area.width.saturating_mul(4) / 5)
        .max(40)
        .min(area.width.saturating_sub(2))
        .max(1);
    let popup_h = area.height.saturating_sub(2).clamp(1, 14);
    let one_shot = app.is_one_shot_repo_agent_prompt();
    let worktree_label = app.worktree_agent_instruction_label();
    let mut hints = vec![
        ("Enter", if one_shot { "run" } else { "start" }),
        ("Ctrl/Shift Enter", "newline"),
        ("Esc", "cancel"),
    ];
    if !one_shot && worktree_label.is_none() {
        hints.insert(0, ("Tab/S-Tab", "templates"));
    }
    let help = popup_help(&hints);
    let title = if one_shot {
        " One-shot Repo Agent "
    } else {
        " Start Background Agent "
    };
    let inner = render_popup_shell(
        frame,
        area,
        popup_w,
        popup_h,
        title,
        &help,
        PopupAccent::Action,
    );
    let chunks = Layout::vertical([Constraint::Length(1), Constraint::Min(0)]).split(inner);
    let label = if one_shot {
        "Instruction for repo Agent:"
    } else {
        worktree_label
            .as_deref()
            .unwrap_or("Optional first instruction for this PR:")
    };
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(label, theme::muted()))),
        chunks[0],
    );
    render_text_input(
        &app.agent_instruction_text(),
        app.agent_instruction_cursor(),
        chunks[1],
        frame,
        true,
    );
}

fn draw_send_agent_prompt_popup(
    frame: &mut Frame,
    app: &App,
    area: Rect,
    state: &crate::app::SendPromptState,
) {
    let popup_w = (area.width.saturating_mul(4) / 5)
        .max(48)
        .min(area.width.saturating_sub(2))
        .max(1);
    let max_preview = area.height.saturating_sub(13).min(4) as usize;
    let preview_count = state.context.preview_lines.len().min(max_preview);
    let desired_h = 12 + preview_count as u16;
    let popup_h = area.height.saturating_sub(2).clamp(1, desired_h);

    let mut hints = vec![
        ("Enter", "send"),
        ("Ctrl/Shift Enter", "newline"),
        ("Esc", "cancel"),
    ];
    if state.targets.len() > 1 {
        hints.insert(0, ("Tab/S-Tab", "agent"));
    }
    let help = popup_help(&hints);
    let inner = render_popup_shell(
        frame,
        area,
        popup_w,
        popup_h,
        " Send Prompt to Agent ",
        &help,
        PopupAccent::Action,
    );
    if inner.width == 0 || inner.height == 0 {
        return;
    }

    let mut constraints = vec![Constraint::Length(1), Constraint::Length(1)];
    if preview_count > 0 {
        constraints.push(Constraint::Length(preview_count as u16));
    }
    constraints.push(Constraint::Length(1));
    constraints.push(Constraint::Min(0));
    let chunks = Layout::vertical(constraints).split(inner);

    let mut next_chunk = 0usize;
    let target_line = if state.loading_targets && state.targets.is_empty() {
        Line::from(vec![
            Span::styled("To: ", theme::muted()),
            Span::styled(
                format!("{} Loading running Agents…", app.spinner_frame()),
                theme::muted(),
            ),
        ])
    } else if let Some(target) = state.targets.get(state.selected) {
        let state_label = match target.state.as_str() {
            "blocked" => "input needed",
            other => other,
        };
        let mut spans = vec![
            Span::styled("To: ", theme::muted()),
            Span::styled(
                target.label.clone(),
                Style::default()
                    .fg(theme::white())
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw("  "),
            Span::styled(
                format!("[{state_label}]"),
                background_agent_style(Some(&target.state)),
            ),
        ];
        if state.targets.len() > 1 {
            spans.push(Span::styled(
                format!("  ({}/{})", state.selected + 1, state.targets.len()),
                theme::muted(),
            ));
        }
        Line::from(spans)
    } else if let Some(error) = &state.target_error {
        Line::from(vec![
            Span::styled("To: ", theme::muted()),
            Span::styled(error.clone(), Style::default().fg(theme::red())),
        ])
    } else {
        Line::from(vec![
            Span::styled("To: ", theme::muted()),
            Span::styled(
                "No running background Agent",
                Style::default().fg(theme::red()),
            ),
        ])
    };
    frame.render_widget(Paragraph::new(target_line), chunks[next_chunk]);
    next_chunk += 1;

    let context_line = Line::from(vec![
        Span::styled(
            "Context: ",
            Style::default()
                .fg(theme::cyan())
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(state.context.summary.clone(), theme::body()),
    ]);
    frame.render_widget(Paragraph::new(context_line), chunks[next_chunk]);
    next_chunk += 1;

    if preview_count > 0 {
        let width = inner.width as usize;
        let preview: Vec<Line<'static>> = state
            .context
            .preview_lines
            .iter()
            .take(preview_count)
            .map(|line| {
                let style = if line.starts_with("+ ") {
                    Style::default().fg(theme::green())
                } else if line.starts_with("- ") {
                    Style::default().fg(theme::red())
                } else {
                    theme::muted()
                };
                let clipped = wrap_to_width(line, width)
                    .into_iter()
                    .next()
                    .unwrap_or_default();
                Line::from(Span::styled(clipped, style))
            })
            .collect();
        frame.render_widget(Paragraph::new(preview), chunks[next_chunk]);
        next_chunk += 1;
    }

    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(
            "─".repeat(inner.width as usize),
            theme::separator(),
        ))),
        chunks[next_chunk],
    );
    next_chunk += 1;

    render_text_input(
        &app.agent_instruction_text(),
        app.agent_instruction_cursor(),
        chunks[next_chunk],
        frame,
        true,
    );
}

pub fn footer_hint_line(app: &App) -> Line<'static> {
    let mut groups = if let Some(prefix) = app.visible_pending_prefix() {
        let mut groups = vec![vec![
            Span::styled(
                format!("{}- ", crate::app::prefix_key(prefix)),
                Style::default()
                    .fg(theme::cyan())
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!("{}  ", crate::app::prefix_label(prefix)),
                Style::default().fg(theme::cyan()),
            ),
        ]];
        groups.extend(hint_groups_from_hints(
            &app.available_prefix_hints(prefix),
            4,
        ));
        groups
    } else {
        hint_groups_from_hints(&app.available_root_hints(), 4)
    };

    if groups.is_empty() {
        groups.push(hk("?", "help"));
    }
    let agent = background_agent_footer(app);
    if !agent.is_empty() {
        let mut agent_group = agent;
        agent_group.push(Span::raw("  "));
        groups.insert(0, agent_group);
    }

    help_line(groups)
}

pub(crate) fn hint_click_key(keys: &str) -> Option<crossterm::event::KeyCode> {
    use crossterm::event::KeyCode;
    match keys {
        "j/k" | "J/K" | "h/l" | "←/→" | "↑/↓" => None,
        "Enter" | "Enter/l" => Some(KeyCode::Enter),
        "Tab" => Some(KeyCode::Tab),
        "Esc" => Some(KeyCode::Esc),
        "Space" => Some(KeyCode::Char(' ')),
        other => {
            let head = other.split('/').next()?;
            let mut chars = head.chars();
            let ch = chars.next()?;
            if chars.next().is_none() && ch.is_ascii_graphic() {
                Some(KeyCode::Char(ch))
            } else {
                None
            }
        }
    }
}

fn footer_hint_clickable_spans(app: &App) -> Vec<(usize, usize, crossterm::event::KeyCode)> {
    use unicode_width::UnicodeWidthStr;

    let mut x = 0usize;
    let agent = background_agent_footer(app);
    if !agent.is_empty() {
        x += agent.iter().map(Span::width).sum::<usize>() + 2;
    }

    let hints: Vec<crate::app::KeyHint> = if let Some(prefix) = app.visible_pending_prefix() {
        let prefix_len = format!(
            "{}- {}  ",
            crate::app::prefix_key(prefix),
            crate::app::prefix_label(prefix)
        )
        .width();
        x += prefix_len;
        app.available_prefix_hints(prefix)
    } else if app.pending_prefix().is_some() {
        return Vec::new();
    } else {
        let root = app.available_root_hints();
        if root.is_empty() {
            vec![crate::app::KeyHint {
                keys: "?",
                desc: "help",
            }]
        } else {
            root
        }
    };

    let mut targets = Vec::new();
    for hint in hints {
        let item_w = hint.keys.width() + 1 + hint.desc.width();
        if let Some(code) = hint_click_key(hint.keys) {
            targets.push((x, item_w, code));
        }
        x += item_w + 2;
    }
    targets
}

/// Renders a kura-style 1-line footer with an explicit hint list and optional
/// right-aligned status indicator, registering clickable keycap targets.
pub(crate) fn draw_footer_bar_with_hints(
    frame: &mut Frame,
    app: &App,
    area: Rect,
    hints: &[crate::app::KeyHint],
    status: Option<(String, Style)>,
    right_extra: Option<String>,
) {
    use unicode_width::UnicodeWidthStr;

    if area.width == 0 || area.height == 0 {
        return;
    }
    let left_line = if hints.is_empty() {
        help_line(vec![hk("?", "help")])
    } else {
        help_line(hint_groups_from_hints(hints, 4))
    };
    let mut right_spans: Vec<Span<'static>> = Vec::new();
    if let Some((status_text, status_style)) = status {
        right_spans.push(Span::styled(status_text, status_style));
    }
    if let Some(extra) = right_extra {
        if !right_spans.is_empty() {
            right_spans.push(Span::styled(theme::VERTICAL_SEPARATOR, theme::separator()));
        }
        right_spans.push(Span::styled(extra, theme::muted()));
    }
    if !right_spans.is_empty() {
        right_spans.push(Span::raw(" "));
    }

    let right_line = Line::from(right_spans);
    let right_width = (right_line.width() as u16).min(area.width);
    let cols =
        Layout::horizontal([Constraint::Fill(1), Constraint::Length(right_width)]).split(area);
    frame.render_widget(Paragraph::new(left_line), cols[0]);
    let mut x = 0usize;
    for hint in hints {
        let item_w = hint.keys.width() + 1 + hint.desc.width();
        let offset_x = x as u16;
        if offset_x >= cols[0].width {
            break;
        }
        let clamped_w = (item_w as u16).min(cols[0].width.saturating_sub(offset_x));
        if clamped_w > 0
            && let Some(code) = hint_click_key(hint.keys)
        {
            app.register_click_region(
                Rect::new(cols[0].x + offset_x, cols[0].y, clamped_w, 1),
                crate::app::screen_links::ClickTarget::Key(code),
            );
        }
        x += item_w + 2;
    }
    if right_width > 0 {
        frame.render_widget(
            Paragraph::new(right_line).alignment(Alignment::Right),
            cols[1],
        );
    }
}

/// Renders a kura-style 1-line footer: left-aligned key hints and right-aligned
/// compact status indicator (loading spinner, active prefix badge, or screen metadata).
pub(crate) fn draw_footer_bar(
    frame: &mut Frame,
    app: &App,
    area: Rect,
    right_extra: Option<String>,
) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    let left_line = footer_hint_line(app);
    let mut right_spans: Vec<Span<'static>> = Vec::new();
    if let Some((status_text, status_style)) = footer_loading_status(app) {
        right_spans.push(Span::styled(status_text, status_style));
    }
    if let Some(prefix) = app.pending_prefix() {
        if !right_spans.is_empty() {
            right_spans.push(Span::styled(theme::VERTICAL_SEPARATOR, theme::separator()));
        }
        right_spans.push(Span::styled(
            format!("{}-", crate::app::prefix_key(prefix)),
            Style::default()
                .fg(theme::cyan())
                .add_modifier(Modifier::BOLD),
        ));
    }
    if let Some(extra) = right_extra {
        if !right_spans.is_empty() {
            right_spans.push(Span::styled(theme::VERTICAL_SEPARATOR, theme::separator()));
        }
        right_spans.push(Span::styled(extra, theme::muted()));
    }
    if !right_spans.is_empty() {
        right_spans.push(Span::raw(" "));
    }

    let right_line = Line::from(right_spans);
    let right_width = (right_line.width() as u16).min(area.width);
    let cols =
        Layout::horizontal([Constraint::Fill(1), Constraint::Length(right_width)]).split(area);
    frame.render_widget(Paragraph::new(left_line), cols[0]);
    for (offset_x, width, code) in footer_hint_clickable_spans(app) {
        let offset_x = offset_x as u16;
        if offset_x >= cols[0].width {
            break;
        }
        let clamped_w = (width as u16).min(cols[0].width.saturating_sub(offset_x));
        if clamped_w > 0 {
            app.register_click_region(
                Rect::new(cols[0].x + offset_x, cols[0].y, clamped_w, 1),
                crate::app::screen_links::ClickTarget::Key(code),
            );
        }
    }
    if right_width > 0 {
        frame.render_widget(
            Paragraph::new(right_line).alignment(Alignment::Right),
            cols[1],
        );
    }
}

pub(crate) fn background_loading_label(
    loading_review_requests: bool,
    loading_dots: &str,
    loading_diff: bool,
    loading_line_commit: bool,
    loading_raw_diff: bool,
    loading_ci_checks: bool,
    loading_annotations: bool,
) -> Option<String> {
    if loading_review_requests {
        Some(format!("Loading review requests{loading_dots}"))
    } else if loading_diff {
        Some("Loading diff".to_string())
    } else if loading_line_commit {
        Some("Finding commit".to_string())
    } else if loading_raw_diff {
        Some("Loading full diff".to_string())
    } else if loading_ci_checks {
        Some("Loading CI checks".to_string())
    } else if loading_annotations {
        Some(format!("Computing annotations{loading_dots}"))
    } else {
        None
    }
}

pub(crate) fn draw_blocking_loading(
    frame: &mut Frame,
    area: Rect,
    operation: Option<ActiveOperation>,
    progress: &str,
    spinner: &str,
) {
    let Some(operation) = operation else {
        return;
    };

    let popup_width = 56.min(area.width.saturating_sub(2));
    let popup_height = 7.min(area.height);
    if popup_width < 4 || popup_height < 3 {
        return;
    }

    // Keep the current screen visible and put the loading state on top of it.
    let help = popup_help(&[("Q", "quit")]);
    let inner = render_popup_shell(
        frame,
        area,
        popup_width,
        popup_height,
        " Please Wait ",
        &help,
        PopupAccent::Action,
    );

    let mut lines = vec![Line::from(Span::styled(
        format!("{spinner} {}", operation.label()),
        Style::default()
            .fg(crate::ui::theme::yellow())
            .add_modifier(Modifier::BOLD),
    ))];
    if !progress.is_empty() {
        lines.push(Line::from(Span::styled(
            progress.to_string(),
            Style::default().fg(crate::ui::theme::gray()),
        )));
    }
    frame.render_widget(
        Paragraph::new(lines)
            .alignment(Alignment::Center)
            .wrap(Wrap { trim: true }),
        inner,
    );
}

pub(crate) fn footer_loading_status(app: &App) -> Option<(String, Style)> {
    if app.shows_startup_splash() {
        return None;
    }
    let loading_label = if app.comment_list_open() && app.is_comments_loading() {
        Some("Loading comments".to_string())
    } else {
        background_loading_label(
            app.is_loading(),
            app.loading_dots(),
            app.is_diff_loading(),
            app.is_line_commit_loading(),
            app.is_raw_diff_loading(),
            app.is_ci_checks_loading(),
            app.is_annotation_computing_any(),
        )
        .or_else(|| {
            app.is_content_loading()
                .then(|| "Loading content".to_string())
        })
        .or_else(|| {
            app.one_shot_repo_agent_running()
                .then(|| "Running repo Agent".to_string())
        })
    };
    crate::ui::review_view::footer_status_text(
        app.bg_refreshing(),
        app.background_operation()
            .map(|operation| operation.label()),
        loading_label.as_deref(),
        app.spinner_frame(),
    )
}

// Mascot mood variants
pub enum MascotMood {
    Happy,
}

type ArtGrid = &'static [&'static [u8]];

pub(crate) fn render_half_block_rows(
    rows: ArtGrid,
    palette: &[Option<Color>],
) -> Vec<Line<'static>> {
    let mut lines = Vec::with_capacity(rows.len().div_ceil(2));
    for pair in rows.chunks(2) {
        let top_row = pair[0];
        let bot_row = pair.get(1).copied().unwrap_or(&[]);
        let spans = top_row
            .iter()
            .enumerate()
            .map(|(col, &top_idx)| {
                let bot_idx = bot_row.get(col).copied().unwrap_or(0);
                let top = palette.get(top_idx as usize).copied().flatten();
                let bot = palette.get(bot_idx as usize).copied().flatten();
                match (top, bot) {
                    (Some(t), Some(b)) if t == b => Span::styled("█", Style::default().fg(t)),
                    (Some(t), Some(b)) => Span::styled("▀", Style::default().fg(t).bg(b)),
                    (Some(t), None) => Span::styled("▀", Style::default().fg(t)),
                    (None, Some(b)) => Span::styled("▄", Style::default().fg(b)),
                    (None, None) => Span::raw(" "),
                }
            })
            .collect::<Vec<_>>();
        lines.push(Line::from(spans));
    }
    lines
}

fn mascot_frame_index(tick: usize, mood: MascotMood) -> u8 {
    match mood {
        MascotMood::Happy => match (tick / 3) % 12 {
            6 => 1,
            9 | 10 => 2,
            _ => 0,
        },
    }
}

pub(crate) fn mascot_frame_changed(previous_tick: usize, current_tick: usize) -> bool {
    mascot_frame_index(previous_tick, MascotMood::Happy)
        != mascot_frame_index(current_tick, MascotMood::Happy)
}

pub fn mascot_lines_mood(tick: usize, mood: MascotMood) -> Vec<Line<'static>> {
    // 0=transparent, 1=body, 2=face disc, 3=eye, 4=beak/feet, 5=chest, 6=wing/tuft
    const ART_IDLE: ArtGrid = &[
        &[0, 6, 1, 0, 0, 0, 0, 0, 1, 6, 0],
        &[0, 0, 1, 1, 1, 1, 1, 1, 1, 0, 0],
        &[0, 1, 2, 3, 2, 1, 2, 3, 2, 1, 0],
        &[0, 1, 2, 2, 2, 4, 2, 2, 2, 1, 0],
        &[0, 6, 1, 1, 5, 5, 5, 1, 1, 6, 0],
        &[0, 6, 1, 5, 5, 5, 5, 5, 1, 6, 0],
        &[0, 0, 1, 1, 1, 1, 1, 1, 1, 0, 0],
        &[0, 0, 0, 4, 0, 0, 0, 4, 0, 0, 0],
    ];

    const ART_BLINK: ArtGrid = &[
        &[0, 6, 1, 0, 0, 0, 0, 0, 1, 6, 0],
        &[0, 0, 1, 1, 1, 1, 1, 1, 1, 0, 0],
        &[0, 1, 2, 2, 2, 1, 2, 2, 2, 1, 0],
        &[0, 1, 2, 1, 2, 4, 2, 1, 2, 1, 0],
        &[0, 6, 1, 1, 5, 5, 5, 1, 1, 6, 0],
        &[0, 6, 1, 5, 5, 5, 5, 5, 1, 6, 0],
        &[0, 0, 1, 1, 1, 1, 1, 1, 1, 0, 0],
        &[0, 0, 0, 4, 0, 0, 0, 4, 0, 0, 0],
    ];

    const ART_WING_LIFT: ArtGrid = &[
        &[0, 6, 1, 0, 0, 0, 0, 0, 1, 6, 0],
        &[0, 0, 1, 1, 1, 1, 1, 1, 1, 0, 0],
        &[0, 1, 2, 3, 2, 1, 2, 3, 2, 1, 0],
        &[6, 1, 2, 2, 2, 4, 2, 2, 2, 1, 6],
        &[6, 1, 1, 1, 5, 5, 5, 1, 1, 1, 6],
        &[0, 0, 1, 5, 5, 5, 5, 5, 1, 0, 0],
        &[0, 0, 1, 1, 1, 1, 1, 1, 1, 0, 0],
        &[0, 0, 0, 4, 0, 0, 0, 4, 0, 0, 0],
    ];

    let art = match mascot_frame_index(tick, mood) {
        1 => ART_BLINK,
        2 => ART_WING_LIFT,
        _ => ART_IDLE,
    };

    let palette = [
        None,
        Some(theme::mascot_body()),
        Some(theme::mascot_face()),
        Some(theme::mascot_eye()),
        Some(theme::mascot_beak()),
        Some(theme::mascot_chest()),
        Some(theme::mascot_wing()),
    ];

    render_half_block_rows(art, &palette)
}

pub fn reviewer_spans(
    reviewers: &[ReviewerInfo],
    dim_override: Option<Color>,
) -> Vec<Span<'static>> {
    reviewers
        .iter()
        .map(|r| {
            let color = match dim_override {
                Some(c) if matches!(r.state, ReviewerState::Dismissed | ReviewerState::Pending) => {
                    c
                }
                _ => r.state.color(),
            };
            Span::styled(
                format!("{} {} ", icons::reviewer_state_symbol(r.state), r.login),
                Style::default().fg(color),
            )
        })
        .collect()
}

pub fn assignee_spans(
    assignees: &[String],
    user_colors: Option<&std::collections::HashMap<String, Color>>,
) -> Vec<Span<'static>> {
    let fallback_color = theme::blue();
    assignees
        .iter()
        .map(|name| {
            let color = user_colors
                .and_then(|colors| colors.get(name))
                .copied()
                .unwrap_or(fallback_color);
            Span::styled(format!("@{name} "), Style::default().fg(color))
        })
        .collect()
}

/// Normalizes GitHub label colors into a readable band for the active theme
/// while preserving each label's hue across the list and review screens.
pub fn label_color(raw: Color) -> Color {
    let (saturation, lightness, neutral) = if theme::is_light() {
        (0.62, 0.38, Color::Rgb(100, 105, 115))
    } else {
        (0.50, 0.65, Color::Rgb(155, 160, 170))
    };
    /// Below this the hue is noise, not a color the author chose.
    const MIN_CHROMA: f32 = 0.04;

    let Color::Rgb(r, g, b) = raw else {
        return raw;
    };
    let (r, g, b) = (r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0);
    let max = r.max(g).max(b);
    let chroma = max - r.min(g).min(b);
    if chroma < MIN_CHROMA {
        return neutral;
    }

    let hue = 60.0
        * if max == r {
            ((g - b) / chroma).rem_euclid(6.0)
        } else if max == g {
            (b - r) / chroma + 2.0
        } else {
            (r - g) / chroma + 4.0
        };

    hsl_to_rgb(hue, saturation, lightness)
}

pub fn hsl_to_rgb(hue: f32, saturation: f32, lightness: f32) -> Color {
    let chroma = (1.0 - (2.0 * lightness - 1.0).abs()) * saturation;
    let segment = hue.rem_euclid(360.0) / 60.0;
    let x = chroma * (1.0 - ((segment % 2.0) - 1.0).abs());
    let (r1, g1, b1) = match segment as u8 {
        0 => (chroma, x, 0.0),
        1 => (x, chroma, 0.0),
        2 => (0.0, chroma, x),
        3 => (0.0, x, chroma),
        4 => (x, 0.0, chroma),
        _ => (chroma, 0.0, x),
    };
    let offset = lightness - chroma / 2.0;
    let to_u8 = |value: f32| ((value + offset) * 255.0).round().clamp(0.0, 255.0) as u8;

    Color::Rgb(to_u8(r1), to_u8(g1), to_u8(b1))
}

pub fn hk_plain(text: &str) -> Vec<Span<'static>> {
    vec![Span::styled(text.to_string(), help_desc_style())]
}

pub fn search_input_spans(app: &App) -> Vec<Span<'static>> {
    let mut spans = vec![popup::search_prompt_span()];
    spans.extend(popup::input_spans(
        app.search_query(),
        Some(app.search_cursor()),
    ));
    spans
}

fn flash_message_rect(area: Rect, popup_w: u16, popup_h: u16) -> Rect {
    // Bottom-right anchored rounded toast inside the main panel, one row above
    // its bottom border (area.bottom() - 2) and the footer line (area.bottom() - 1)
    // so the two bottom borders do not overlap.
    let x = area
        .x
        .saturating_add(area.width.saturating_sub(popup_w + 1));
    let y = area
        .y
        .saturating_add(area.height.saturating_sub(popup_h + 2));
    // A short terminal leaves no room below the message; clamp so the widget
    // never writes outside the buffer.
    Rect::new(x, y, popup_w, popup_h).intersection(area)
}

pub fn draw_flash_message(frame: &mut Frame, app: &App) {
    let Some(msg) = app.flash_message() else {
        return;
    };
    let area = app.content_area(frame.area());
    let msg_len = {
        use unicode_width::UnicodeWidthStr;
        UnicodeWidthStr::width(msg) as u16 + 8
    };
    let popup_w = msg_len.min(area.width.saturating_sub(2)).max(1);
    let popup_h: u16 = 3;
    let popup_area = flash_message_rect(area, popup_w, popup_h);
    if popup_area.is_empty() {
        return;
    }
    frame.render_widget(Clear, popup_area);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(theme::green()))
        .padding(Padding::horizontal(1));
    let inner = block.inner(popup_area);
    frame.render_widget(block, popup_area);
    if inner.is_empty() {
        return;
    }
    let text = Paragraph::new(Line::from(vec![
        Span::styled(
            crate::ui::icons::check_marker(),
            Style::default()
                .fg(theme::green())
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(msg.to_string(), Style::default().fg(theme::white())),
    ]));
    frame.render_widget(text, inner);
}

/// Break `line` into chunks no wider than `width` display columns.
///
/// Every chunk consumes at least one character, so a width too small for the
/// next character still makes progress instead of looping forever.
pub(crate) fn wrap_to_width(line: &str, width: usize) -> Vec<String> {
    use unicode_width::UnicodeWidthChar;

    let mut chunks = Vec::new();
    let mut remaining = line;
    while !remaining.is_empty() {
        let mut consumed = 0;
        let mut split = remaining.len();
        for (i, c) in remaining.char_indices() {
            let char_width = UnicodeWidthChar::width(c).unwrap_or(0);
            if i > 0 && consumed + char_width > width {
                split = i;
                break;
            }
            consumed += char_width;
        }
        chunks.push(remaining[..split].to_string());
        remaining = &remaining[split..];
    }
    chunks
}

pub fn draw_error_popup(frame: &mut Frame, app: &App) {
    let Some(msg) = app.error_message() else {
        return;
    };

    let area = app.content_area(frame.area());
    // Widen via u32: width * 60 overflows u16 past 1092 columns.
    let max_w = ((area.width as u32 * 60 / 100) as u16)
        .max(40)
        .min(area.width.saturating_sub(4));
    let wrapped: Vec<&str> = msg.lines().collect();
    let mut display_lines = Vec::new();
    for line in &wrapped {
        use unicode_width::UnicodeWidthStr;
        let line_w = UnicodeWidthStr::width(*line) as u16;
        if line_w <= max_w.saturating_sub(4) {
            display_lines.push(line.to_string());
        } else {
            display_lines.extend(wrap_to_width(line, max_w.saturating_sub(4) as usize));
        }
    }

    let content_h = display_lines.len() as u16;
    let popup_h = (content_h + 2).min(area.height.saturating_sub(2));
    let popup_w = max_w;
    let inner_h = popup_h.saturating_sub(2) as usize;
    let max_scroll = display_lines.len().saturating_sub(inner_h);
    let scroll = app.error_scroll().min(max_scroll);
    let help = if max_scroll > 0 {
        let position = format!("scroll {}/{}", scroll + 1, max_scroll + 1);
        popup_help(&[("j/k", &position), ("Esc/Enter", "dismiss")])
    } else {
        popup_help(&[("Esc/Enter", "dismiss")])
    };

    let title = if app.error_log_open() {
        " Error Log "
    } else {
        " Error "
    };
    let inner = render_popup_shell(
        frame,
        area,
        popup_w,
        popup_h,
        title,
        &help,
        PopupAccent::Error,
    );

    let text: Vec<Line> = display_lines
        .into_iter()
        .map(|l| {
            Line::from(Span::styled(
                l,
                Style::default().fg(crate::ui::theme::white()),
            ))
        })
        .collect();
    let paragraph = Paragraph::new(text)
        .alignment(ratatui::layout::Alignment::Left)
        .scroll((scroll as u16, 0))
        .wrap(ratatui::widgets::Wrap { trim: false });
    frame.render_widget(paragraph, inner);
}

#[cfg(test)]
mod tests {
    #[test]
    fn background_agent_markers_are_static_and_distinct_from_ci() {
        for (state, expected) in [
            (Some("working"), "⚙ "),
            (Some("blocked"), "? "),
            (Some("done"), "⚙ "),
            (None, "⚙ "),
        ] {
            let marker = super::background_agent_marker(state);
            assert_eq!(marker, expected);
            assert!(!["✓", "✗", "○"].contains(&marker.trim()));
            assert_eq!(unicode_width::UnicodeWidthStr::width(marker), 2);
        }
    }

    use super::{
        Color, background_loading_label, draw_blocking_loading, footer_hint_line, label_color,
        title_filter_chip, title_filter_chip_parts, wrap_to_width,
    };
    use crate::app::App;
    use crate::app::PendingPrefix;
    use crate::local::LocalRepo;

    /// Real GitHub defaults, including the two that are unreadable as-is on a
    /// dark terminal: `0e8a16` is dark green and `000000` is a valid choice.
    const GITHUB_LABEL_COLORS: [(&str, u8, u8, u8); 6] = [
        ("d73a4a", 0xd7, 0x3a, 0x4a),
        ("0075ca", 0x00, 0x75, 0xca),
        ("0e8a16", 0x0e, 0x8a, 0x16),
        ("a2eeef", 0xa2, 0xee, 0xef),
        ("000000", 0x00, 0x00, 0x00),
        ("ededed", 0xed, 0xed, 0xed),
    ];

    #[test]
    fn label_color_lands_in_a_readable_band() {
        for (name, r, g, b) in GITHUB_LABEL_COLORS {
            let Color::Rgb(r, g, b) = label_color(Color::Rgb(r, g, b)) else {
                panic!("{name} should render as rgb");
            };

            assert!(r.min(g).min(b) >= 96, "{name} too dark: {r},{g},{b}");
            assert!(r.max(g).max(b) <= 232, "{name} too bright: {r},{g},{b}");
        }
    }

    #[test]
    fn label_color_keeps_colors_apart_and_folds_the_colorless_together() {
        let distinct: std::collections::HashSet<_> = GITHUB_LABEL_COLORS[..4]
            .iter()
            .map(|&(_, r, g, b)| label_color(Color::Rgb(r, g, b)))
            .collect();
        assert_eq!(distinct.len(), 4, "hues should survive normalization");

        // Black and near-white carry no hue, so inventing one would be a lie.
        assert_eq!(
            label_color(Color::Rgb(0, 0, 0)),
            label_color(Color::Rgb(0xed, 0xed, 0xed))
        );
    }

    #[test]
    fn label_color_leaves_non_rgb_colors_alone() {
        assert_eq!(label_color(Color::Reset), Color::Reset);
    }

    #[test]
    fn label_color_uses_darker_band_in_light_mode() {
        super::theme::with_mode(super::theme::ThemeMode::Light, || {
            for (name, r, g, b) in GITHUB_LABEL_COLORS {
                let Color::Rgb(r, g, b) = label_color(Color::Rgb(r, g, b)) else {
                    panic!("{name} should render as rgb");
                };
                let luma = r as f32 * 0.299 + g as f32 * 0.587 + b as f32 * 0.114;
                assert!(
                    luma <= 145.0,
                    "{name} too bright for light mode: {r},{g},{b} (luma={luma})"
                );
            }
        });
    }

    #[test]
    fn title_filter_chip_uses_a_highlighted_background() {
        let spans = title_filter_chip("Unviewed", Color::Yellow);

        assert_eq!(
            spans
                .iter()
                .map(|span| span.content.as_ref())
                .collect::<String>(),
            " │  Unviewed "
        );
        assert!(
            spans[1..]
                .iter()
                .all(|span| { span.style.bg == Some(crate::ui::theme::selected_row_bg()) })
        );
    }

    #[test]
    fn title_filter_chip_parts_preserve_each_foreground_color() {
        let spans = title_filter_chip_parts([
            ("CI ".to_string(), crate::ui::theme::text_muted()),
            ("✓".to_string(), crate::ui::theme::green()),
            (", ".to_string(), crate::ui::theme::text_muted()),
            ("✗".to_string(), crate::ui::theme::red()),
            (", ".to_string(), crate::ui::theme::text_muted()),
            ("◌".to_string(), crate::ui::theme::yellow()),
        ]);

        let color_for = |content: &str| {
            spans
                .iter()
                .find(|span| span.content == content)
                .unwrap()
                .style
                .fg
        };
        assert_eq!(color_for("CI "), Some(crate::ui::theme::text_muted()));
        assert_eq!(color_for("✓"), Some(crate::ui::theme::green()));
        assert_eq!(color_for("✗"), Some(crate::ui::theme::red()));
        assert_eq!(color_for("◌"), Some(crate::ui::theme::yellow()));
        assert_eq!(
            spans
                .iter()
                .map(|span| span.content.as_ref())
                .collect::<String>(),
            " │  CI ✓, ✗, ◌ "
        );
        assert!(
            spans[1..]
                .iter()
                .all(|span| span.style.bg == Some(crate::ui::theme::selected_row_bg()))
        );
    }

    fn test_app() -> App {
        App::new_test(LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        })
    }

    /// A pane too narrow for the popup border leaves zero columns of content.
    /// The wrap must still advance, or the draw never returns and the terminal
    /// stays in raw mode.
    #[test]
    fn wrap_to_width_always_consumes_a_character() {
        for width in [0, 1, 2] {
            let chunks = wrap_to_width("error: something went wrong", width);
            assert!(
                chunks.iter().all(|chunk| !chunk.is_empty()),
                "width {width} produced an empty chunk, so the wrap cannot terminate"
            );
            assert_eq!(chunks.concat(), "error: something went wrong");
        }
    }

    #[test]
    fn wrap_to_width_splits_on_display_columns() {
        assert_eq!(wrap_to_width("abcdef", 2), vec!["ab", "cd", "ef"]);
        // Full-width characters take two columns each.
        assert_eq!(wrap_to_width("あいう", 2), vec!["あ", "い", "う"]);
    }

    #[test]
    fn error_popup_draws_in_a_pane_too_narrow_for_its_border() {
        use ratatui::{Terminal, backend::TestBackend};

        let mut app = test_app();
        app.set_error_message_for_test("a very long error message that has to wrap".to_string());
        let mut terminal = Terminal::new(TestBackend::new(8, 24)).unwrap();

        terminal
            .draw(|frame| super::draw_error_popup(frame, &app))
            .unwrap();
    }

    #[test]
    fn flash_message_draws_in_a_pane_too_short_for_its_popup() {
        use ratatui::{Terminal, backend::TestBackend};

        let mut app = test_app();
        app.set_flash_message_for_test("saved".to_string());

        for height in [1, 2, 3] {
            let mut terminal = Terminal::new(TestBackend::new(80, height)).unwrap();
            terminal
                .draw(|frame| super::draw_flash_message(frame, &app))
                .unwrap();
        }
    }

    #[test]
    fn background_loading_label_describes_nonblocking_operations() {
        assert_eq!(
            background_loading_label(false, "...", true, false, false, false, false),
            Some("Loading diff".to_string())
        );
        assert_eq!(
            background_loading_label(false, "...", false, true, false, false, false),
            Some("Finding commit".to_string())
        );
        assert_eq!(
            background_loading_label(false, "...", false, false, true, false, false),
            Some("Loading full diff".to_string())
        );
        assert_eq!(
            background_loading_label(true, "...", false, false, false, false, false),
            Some("Loading review requests...".to_string())
        );
        assert_eq!(
            background_loading_label(false, "...", false, false, false, true, false),
            Some("Loading CI checks".to_string())
        );
        assert_eq!(
            background_loading_label(false, "...", false, false, false, false, true),
            Some("Computing annotations...".to_string())
        );
        assert_eq!(
            background_loading_label(false, "...", false, false, false, false, false),
            None
        );
    }

    #[test]
    fn blocking_loading_view_overlays_loading_status() {
        use crate::app::ActiveOperation;
        use ratatui::{Terminal, backend::TestBackend, widgets::Paragraph};

        let mut terminal = Terminal::new(TestBackend::new(80, 12)).unwrap();
        terminal
            .draw(|frame| {
                frame.render_widget(Paragraph::new("underlying screen"), frame.area());
                draw_blocking_loading(
                    frame,
                    frame.area(),
                    Some(ActiveOperation::PreparingWorktree),
                    "Reading repository...",
                    "◦",
                )
            })
            .unwrap();

        let rendered = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect::<String>();
        assert!(rendered.contains("Preparing worktree"));
        assert!(rendered.contains("Reading repository..."));
        assert!(rendered.contains("underlying screen"));
        assert!(!rendered.contains("Input disabled"));
    }

    #[test]
    fn footer_shows_active_prefix_metadata() {
        let mut app = App::new_test(LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        app.start_prefix(PendingPrefix::Filter);
        app.reveal_pending_prefix_now();

        let footer = footer_hint_line(&app)
            .spans
            .iter()
            .map(|span| span.content.as_ref())
            .collect::<String>();

        assert!(footer.contains("draft"));
        assert!(footer.contains("owner"));
    }

    #[test]
    fn footer_keeps_pending_badge_while_hiding_candidates_until_delay_elapses() {
        use ratatui::{Terminal, backend::TestBackend};

        let mut app = test_app();
        app.start_prefix(PendingPrefix::Filter);

        let mut terminal = Terminal::new(TestBackend::new(100, 1)).unwrap();
        terminal
            .draw(|frame| {
                super::draw_footer_bar(frame, &app, frame.area(), None);
            })
            .unwrap();

        let rendered: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(rendered.contains("f-"));
        assert!(!rendered.contains("draft"));
        assert!(super::footer_hint_clickable_spans(&app).is_empty());

        app.reveal_pending_prefix_now();
        terminal
            .draw(|frame| {
                super::draw_footer_bar(frame, &app, frame.area(), None);
            })
            .unwrap();
        let revealed: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(revealed.contains("draft"));
        assert!(!super::footer_hint_clickable_spans(&app).is_empty());
    }

    #[test]
    fn list_footer_omits_top_end_hint() {
        let app = App::new_test(LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });

        let footer = footer_hint_line(&app)
            .spans
            .iter()
            .map(|span| span.content.as_ref())
            .collect::<String>();

        assert!(!footer.contains("gg/G"));
        assert!(!footer.contains("top/end"));
    }

    #[test]
    fn top_header_shows_view_switcher_and_repo_label() {
        use ratatui::{Terminal, backend::TestBackend};

        let app = test_app();
        let mut terminal = Terminal::new(TestBackend::new(100, 1)).unwrap();
        terminal
            .draw(|frame| {
                super::draw_top_header(
                    frame,
                    &app,
                    frame.area(),
                    super::TopView::PullRequests,
                    Some((3, 10)),
                    Some("owner/repo"),
                    vec![ratatui::text::Span::raw("sort updated↓ ")],
                );
            })
            .unwrap();

        let rendered: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(rendered.contains("rui"));
        assert!(rendered.contains("PRs (3/10)"));
        assert!(rendered.contains("Agents"));
        assert!(rendered.contains("owner/repo"));
        assert!(rendered.contains("sort updated↓"));

        // Switching tabs must keep the repo label at the exact same x column.
        let pr_repo_pos = rendered.find("owner/repo").unwrap();
        let mut terminal_agents = Terminal::new(TestBackend::new(100, 1)).unwrap();
        terminal_agents
            .draw(|frame| {
                super::draw_top_header(
                    frame,
                    &app,
                    frame.area(),
                    super::TopView::Agents,
                    Some((3, 10)),
                    Some("owner/repo"),
                    vec![],
                );
            })
            .unwrap();
        let rendered_agents: String = terminal_agents
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert_eq!(rendered_agents.find("owner/repo"), Some(pr_repo_pos));
    }

    #[test]
    fn flash_message_renders_as_bottom_right_rounded_toast() {
        use ratatui::{Terminal, backend::TestBackend};

        let mut app = test_app();
        app.set_flash_message_for_test("Copied URL".to_string());
        let mut terminal = Terminal::new(TestBackend::new(80, 12)).unwrap();
        terminal
            .draw(|frame| super::draw_flash_message(frame, &app))
            .unwrap();

        let rendered: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(rendered.contains("╭"));
        assert!(rendered.contains("✓ Copied URL"));

        super::icons::with_mode(super::icons::IconMode::Nerd, || {
            let mut nerd_term = Terminal::new(TestBackend::new(80, 12)).unwrap();
            nerd_term
                .draw(|frame| super::draw_flash_message(frame, &app))
                .unwrap();
            let nerd_rendered: String = nerd_term
                .backend()
                .buffer()
                .content()
                .iter()
                .map(|cell| cell.symbol())
                .collect();
            assert!(nerd_rendered.contains("\u{eab2} Copied URL"));
        });
    }

    #[test]
    fn flash_message_sits_above_the_outer_panel_bottom_border() {
        use ratatui::{Terminal, backend::TestBackend};

        let mut app = test_app();
        app.set_flash_message_for_test("Auto-merge enabled".to_string());
        let mut terminal = Terminal::new(TestBackend::new(80, 12)).unwrap();
        terminal
            .draw(|frame| super::draw_flash_message(frame, &app))
            .unwrap();

        let row = |y: u16| -> String {
            (0..80)
                .map(|x| terminal.backend().buffer().cell((x, y)).unwrap().symbol())
                .collect()
        };
        // Row 11 is the footer bar, row 10 is the outer panel bottom border.
        assert!(row(7).contains('╭') && row(7).contains('╮'));
        assert!(row(8).contains("✓ Auto-merge enabled"));
        assert!(row(9).contains('╰') && row(9).contains('╯'));
        assert!(!row(10).contains('╰') && !row(10).contains('╯'));
        assert!(!row(11).contains('╰') && !row(11).contains('╯'));
    }

    #[test]
    fn footer_hints_render_keycap_pills_and_align_click_targets() {
        let app = test_app();
        let line = footer_hint_line(&app);
        let key_span = line
            .spans
            .iter()
            .find(|span| span.content.as_ref() == "?")
            .expect("keycap span for help hint");
        assert_eq!(key_span.style.bg, Some(super::theme::selected_row_bg()));
        assert!(
            key_span
                .style
                .add_modifier
                .contains(ratatui::style::Modifier::BOLD)
        );

        let rendered: String = line.spans.iter().map(|s| s.content.as_ref()).collect();
        let targets = super::footer_hint_clickable_spans(&app);
        let (x, width, _) = targets
            .iter()
            .copied()
            .find(|(_, _, code)| *code == crossterm::event::KeyCode::Char('?'))
            .expect("clickable target for ?");
        assert_eq!(&rendered[x..x + width], "? help");
    }

    #[test]
    fn mascot_uses_compact_half_block_art_with_theme_palette() {
        let dark = super::mascot_lines_mood(0, super::MascotMood::Happy);
        let light = super::theme::with_mode(super::theme::ThemeMode::Light, || {
            super::mascot_lines_mood(0, super::MascotMood::Happy)
        });

        assert_eq!(dark.len(), 4);
        assert!(dark.iter().all(|line| line.width() == 11));
        assert!(
            dark.iter()
                .flat_map(|line| line.spans.iter())
                .any(|span| span.style.fg == Some(super::theme::mascot_wing()))
        );
        let light_wing =
            super::theme::with_mode(super::theme::ThemeMode::Light, super::theme::mascot_wing);
        assert!(
            light
                .iter()
                .flat_map(|line| line.spans.iter())
                .any(|span| span.style.fg == Some(light_wing))
        );
        assert_ne!(dark, light);
    }

    #[test]
    fn mascot_animates_across_idle_blink_and_wing_lift_frames() {
        let idle = super::mascot_lines_mood(0, super::MascotMood::Happy);
        let blink = super::mascot_lines_mood(18, super::MascotMood::Happy);
        let wing_lift = super::mascot_lines_mood(27, super::MascotMood::Happy);

        assert_ne!(idle, blink);
        assert_ne!(idle, wing_lift);
        assert_ne!(blink, wing_lift);
    }

    #[test]
    fn reviewer_spans_use_icons_mode_for_state_glyphs() {
        use crate::types::{ReviewerInfo, ReviewerState};

        let reviewers = vec![
            ReviewerInfo {
                login: "alice".to_string(),
                state: ReviewerState::Approved,
                is_bot: false,
                is_team: false,
            },
            ReviewerInfo {
                login: "bob".to_string(),
                state: ReviewerState::ChangesRequested,
                is_bot: false,
                is_team: false,
            },
            ReviewerInfo {
                login: "carol".to_string(),
                state: ReviewerState::Dismissed,
                is_bot: false,
                is_team: false,
            },
            ReviewerInfo {
                login: "dave".to_string(),
                state: ReviewerState::Pending,
                is_bot: false,
                is_team: false,
            },
        ];

        let unicode_text: String = super::reviewer_spans(&reviewers, None)
            .into_iter()
            .map(|span| span.content.into_owned())
            .collect();
        assert_eq!(unicode_text, "✓ alice ✗ bob − carol ○ dave ");

        let nerd_text: String = super::icons::with_mode(super::icons::IconMode::Nerd, || {
            super::reviewer_spans(&reviewers, None)
                .into_iter()
                .map(|span| span.content.into_owned())
                .collect()
        });
        assert_eq!(
            nerd_text,
            "\u{eab2} alice \u{eb43} bob \u{eacc} carol \u{eb7c} dave "
        );
    }
}
