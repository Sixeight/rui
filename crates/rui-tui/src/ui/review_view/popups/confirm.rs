use super::*;

pub(crate) fn draw_confirmation_popup(
    frame: &mut Frame,
    area: Rect,
    title: &str,
    message: &str,
    detail: Option<Span<'static>>,
    help: &str,
    width_hint: u16,
) {
    use unicode_width::UnicodeWidthStr;

    let detail_width = detail
        .as_ref()
        .map(|span| span.content.width())
        .unwrap_or(0);
    let content_width = message.width().max(detail_width);
    let required_width = title
        .width()
        .saturating_add(2)
        .max(help.trim().width().saturating_add(2))
        .max(content_width.saturating_add(4))
        .min(u16::MAX as usize) as u16;
    let popup_width = width_hint
        .max(required_width)
        .min(area.width.saturating_sub(4));
    let height = if detail.is_some() { 6 } else { 5 };
    let inner = render_popup_shell(
        frame,
        area,
        popup_width,
        height,
        title,
        help,
        PopupAccent::Action,
    );

    let mut lines = vec![Line::from(Span::styled(
        message,
        Style::default()
            .fg(crate::ui::theme::white())
            .add_modifier(Modifier::BOLD),
    ))];
    if let Some(detail) = detail {
        lines.push(Line::from(detail));
    }
    let content_height = (lines.len() as u16).min(inner.height);
    if content_height == 0 || inner.width == 0 {
        return;
    }
    let content_area = Rect::new(
        inner.x,
        inner.y + inner.height.saturating_sub(content_height) / 2,
        inner.width,
        content_height,
    );
    frame.render_widget(
        Paragraph::new(Text::from(lines)).alignment(ratatui::layout::Alignment::Center),
        content_area,
    );
}

pub(crate) fn draw_leave_review_confirm(frame: &mut Frame, app: &App) {
    let count = app.pending_review_comments().len();
    let message = if count > 0 {
        format!("Discard {count} pending comments?")
    } else {
        "Leave review mode?".to_string()
    };

    let (title, action) = if app.leave_review_confirm() == Some(LeaveReview::App) {
        (" Quit ", "quit")
    } else {
        (" Leave review ", "leave")
    };
    let help = popup_help(&[("Enter/y", action), ("Esc/n", "stay")]);
    draw_confirmation_popup(
        frame,
        app.content_area(frame.area()),
        title,
        &message,
        None,
        &help,
        32,
    );
}

pub(crate) fn draw_rerequest_confirm(frame: &mut Frame, app: &App) {
    let Screen::Review(idx) = *app.screen() else {
        return;
    };
    let Some(pr) = app.pull_requests().get(idx) else {
        return;
    };
    let (reviewers, team_reviewers) = pr.rerequest_targets();
    let names = reviewers
        .into_iter()
        .chain(team_reviewers)
        .collect::<Vec<_>>()
        .join(", ");

    let help = popup_help(&[("Enter/y", "send"), ("Esc/n", "cancel")]);
    draw_confirmation_popup(
        frame,
        app.content_area(frame.area()),
        " Re-request review ",
        "Ask for review again?",
        Some(Span::styled(
            names,
            Style::default().fg(crate::ui::theme::yellow()),
        )),
        &help,
        32,
    );
}

pub(super) fn draft_confirm_prompt(targets: &[u64], make_draft: bool) -> (String, Option<String>) {
    let action = if targets.len() > 1 {
        if make_draft {
            format!("Convert {} PRs to draft?", targets.len())
        } else {
            format!("Mark {} PRs as ready?", targets.len())
        }
    } else if make_draft {
        "Convert to draft?".to_string()
    } else {
        "Mark as ready?".to_string()
    };
    let detail = if targets.len() > 1 {
        let shown: Vec<String> = targets
            .iter()
            .take(4)
            .map(|number| format!("#{number}"))
            .collect();
        let summary = if targets.len() > 4 {
            format!("{}, +{} more", shown.join(", "), targets.len() - 4)
        } else {
            shown.join(", ")
        };
        Some(summary)
    } else {
        None
    };
    (action, detail)
}

pub(super) fn draft_confirm_accent(has_other_author: bool) -> PopupAccent {
    if has_other_author {
        PopupAccent::Error
    } else {
        PopupAccent::Action
    }
}

pub(crate) fn draw_draft_confirm(frame: &mut Frame, app: &App) {
    let (action, detail) = if let Some(target) = app.draft_confirm_target() {
        let numbers: Vec<u64> = target
            .targets
            .iter()
            .map(|(_, _, number)| *number)
            .collect();
        draft_confirm_prompt(&numbers, target.make_draft)
    } else {
        let pr = match app.pull_requests().get(app.selected_index()) {
            Some(pr) => pr,
            None => return,
        };
        draft_confirm_prompt(&[pr.number], !pr.draft)
    };

    let help = popup_help(&[("Enter/y", "confirm"), ("Esc/n", "cancel")]);
    let other_author_warnings = app.draft_other_author_warnings();
    if other_author_warnings.is_empty() {
        let detail =
            detail.map(|text| Span::styled(text, Style::default().fg(crate::ui::theme::yellow())));
        draw_confirmation_popup(
            frame,
            app.content_area(frame.area()),
            " PR status ",
            &action,
            detail,
            &help,
            32,
        );
        return;
    }

    use unicode_width::UnicodeWidthStr;

    let area = app.content_area(frame.area());
    let title = app.draft_confirm_title();
    let max_popup_w = area.width.saturating_sub(4);
    let content_width = other_author_warnings
        .iter()
        .map(|line| line.width())
        .max()
        .unwrap_or(0)
        .max(action.width())
        .max(detail.as_ref().map_or(0, |text| text.width()));
    let required_w = title
        .width()
        .saturating_add(2)
        .max(help.trim().width().saturating_add(2))
        .max(content_width.saturating_add(4))
        .min(u16::MAX as usize) as u16;
    let popup_w = required_w.clamp(50, 88).min(max_popup_w);
    let inner_w = popup_w.saturating_sub(4) as usize;

    let total = other_author_warnings.len();
    let wrapped_warnings: Vec<Line<'static>> = other_author_warnings
        .into_iter()
        .enumerate()
        .flat_map(|(idx, line)| {
            let style = if idx == 0 {
                Style::default()
                    .fg(crate::ui::theme::red())
                    .add_modifier(Modifier::BOLD)
            } else if idx + 1 == total {
                Style::default().fg(crate::ui::theme::yellow())
            } else {
                normal_style().add_modifier(Modifier::BOLD)
            };
            wrap_line(Line::from(Span::styled(line, style)), inner_w)
        })
        .collect();

    let prompt_rows = if detail.is_some() { 2u16 } else { 1u16 };
    let popup_h =
        (wrapped_warnings.len() as u16 + 1 + prompt_rows + 2).min(area.height.saturating_sub(4));
    let inner = render_popup_shell(
        frame,
        area,
        popup_w,
        popup_h,
        title,
        &help,
        draft_confirm_accent(true),
    );
    if inner.width == 0 || inner.height == 0 {
        return;
    }

    let chunks = Layout::vertical([
        Constraint::Length(wrapped_warnings.len() as u16),
        Constraint::Length(1),
        Constraint::Min(prompt_rows),
    ])
    .split(inner);

    frame.render_widget(Paragraph::new(wrapped_warnings), chunks[0]);

    let mut prompt_lines = vec![Line::from(Span::styled(
        action,
        Style::default()
            .fg(crate::ui::theme::white())
            .add_modifier(Modifier::BOLD),
    ))];
    if let Some(detail) = detail {
        prompt_lines.push(Line::from(Span::styled(
            detail,
            Style::default().fg(crate::ui::theme::yellow()),
        )));
    }
    frame.render_widget(
        Paragraph::new(Text::from(prompt_lines)).alignment(ratatui::layout::Alignment::Center),
        chunks[2],
    );
}

pub(super) const CLOSE_CONFIRM_MIN_WIDTH: u16 = 32;
pub(super) const CLOSE_CONFIRM_MAX_WIDTH: u16 = 60;

/// Branch names can be long, so the popup grows to fit and then clips. Naming
/// the branch is the point: the deletion is what cannot be undone.
pub(super) fn close_confirm_layout(head_ref_name: &str) -> (u16, u16, Option<String>) {
    if head_ref_name.is_empty() {
        return (CLOSE_CONFIRM_MIN_WIDTH, 5, None);
    }
    // Terminal columns, not characters: a CJK branch name is twice as wide as
    // it is long, and sizing by `chars()` would clip the very name the popup
    // exists to show.
    use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

    let budget = usize::from(CLOSE_CONFIRM_MAX_WIDTH - 4);
    let branch = if head_ref_name.width() > budget {
        let mut kept = String::new();
        let mut used = 0;
        for ch in head_ref_name.chars() {
            let w = ch.width().unwrap_or(0);
            // "…" costs one column, so stop while it still fits.
            if used + w > budget - 1 {
                break;
            }
            kept.push(ch);
            used += w;
        }
        kept.push('…');
        kept
    } else {
        head_ref_name.to_string()
    };
    let width = u16::try_from(branch.width() + 4)
        .unwrap_or(CLOSE_CONFIRM_MAX_WIDTH)
        .clamp(CLOSE_CONFIRM_MIN_WIDTH, CLOSE_CONFIRM_MAX_WIDTH);
    (width, 6, Some(branch))
}

pub(crate) fn draw_close_confirm(frame: &mut Frame, app: &App) {
    let head_ref_name = app
        .close_confirm_pr()
        .map(|pr| pr.head_ref_name.as_str())
        .unwrap_or("");
    let (width, _height, branch) = close_confirm_layout(head_ref_name);

    let help = popup_help(&[("Enter/y", "confirm"), ("Esc/n", "cancel")]);
    let detail =
        branch.map(|branch| Span::styled(branch, Style::default().fg(crate::ui::theme::yellow())));
    draw_confirmation_popup(
        frame,
        app.content_area(frame.area()),
        " Close pull request ",
        if detail.is_some() {
            "Close PR and delete branch?"
        } else {
            "Close PR?"
        },
        detail,
        &help,
        width,
    );
}

pub(crate) fn draw_background_agent_stop_confirm(frame: &mut Frame, app: &App) {
    let Some(number) = app.background_agent_stop_confirm() else {
        return;
    };
    let help = popup_help(&[("Enter/y", "stop"), ("Esc/n", "cancel")]);
    draw_confirmation_popup(
        frame,
        app.content_area(frame.area()),
        " Background agent ",
        &format!("Stop agent for PR #{number}?"),
        Some(Span::styled("Worktree changes will be kept.", dim_style())),
        &help,
        32,
    );
}
