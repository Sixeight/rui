use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::Paragraph,
};

use crate::app::App;
use crate::task_log::{TaskLogKind, TaskLogLine, TaskLogSnapshot, format_line};

use super::popup::{PopupAccent, popup_help, render_popup_shell_with_area};
use super::theme;
use super::wrap_to_width;

pub(crate) fn draw(frame: &mut Frame, app: &App) {
    if !app.task_log_open() {
        return;
    }

    let area = app.content_area(frame.area());
    let (popup_w, popup_h) = log_popup_size(area);
    let snapshot = crate::task_log::global().snapshot();
    let inner_width = popup_w.saturating_sub(4) as usize;
    let header = running_lines(app, &snapshot);
    let rows = visual_rows(&snapshot.lines, inner_width.max(1));
    let inner_height = popup_h.saturating_sub(2) as usize;
    let header_height = header.len().min(inner_height.saturating_sub(2));
    let body_height = inner_height.saturating_sub(header_height).saturating_sub(1);
    let max_scroll = rows.len().saturating_sub(body_height.max(1));
    app.set_task_log_viewport(body_height);
    app.set_task_log_max_scroll(max_scroll);
    let scroll = if app.task_log_follow() {
        max_scroll
    } else {
        app.task_log_scroll().min(max_scroll)
    };

    let title = if app.task_log_follow() {
        " Logs "
    } else {
        " Logs · paused "
    };
    let help = popup_help(&[
        ("j/k", "scroll"),
        ("g/G", "top/end"),
        ("f", "follow"),
        ("q", "close"),
    ]);
    let (popup_area, inner) = render_popup_shell_with_area(
        frame,
        area,
        popup_w,
        popup_h,
        title,
        &help,
        PopupAccent::Info,
    );
    if inner.width == 0 || inner.height < 3 {
        return;
    }

    let chunks = Layout::vertical([
        Constraint::Length(header_height as u16),
        Constraint::Length(1),
        Constraint::Min(1),
    ])
    .split(inner);
    frame.render_widget(Paragraph::new(header), chunks[0]);
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(
            "\u{2500}".repeat(chunks[1].width as usize),
            theme::separator(),
        ))),
        chunks[1],
    );

    let total_rows = rows.len();
    let body = if rows.is_empty() {
        vec![Line::from(Span::styled(
            "Nothing recorded yet",
            theme::muted(),
        ))]
    } else {
        rows.into_iter()
            .skip(scroll)
            .take(chunks[2].height as usize)
            .map(|(kind, text)| {
                Line::from(Span::styled(text, Style::default().fg(kind_color(kind))))
            })
            .collect()
    };
    frame.render_widget(Paragraph::new(body), chunks[2]);
    super::scrollbar::render_border_scrollbar(
        frame,
        popup_area,
        total_rows,
        chunks[2].height as usize,
        scroll,
        true,
    );
}

fn log_popup_size(area: Rect) -> (u16, u16) {
    let width = ((area.width as u32 * 9 / 10) as u16)
        .max(24)
        .min(area.width);
    let height = ((area.height as u32 * 9 / 10) as u16)
        .max(8)
        .min(area.height);
    (width, height)
}

fn running_lines(app: &App, snapshot: &TaskLogSnapshot) -> Vec<Line<'static>> {
    let operation = app
        .blocking_operation()
        .or_else(|| app.background_operation());
    let count = if snapshot.running.is_empty() {
        usize::from(operation.is_some())
    } else {
        snapshot.running.len()
    };
    let mut lines = vec![Line::from(Span::styled(
        if count == 0 {
            "Running".to_string()
        } else {
            format!("Running  {count}")
        },
        Style::default()
            .fg(theme::white())
            .add_modifier(Modifier::BOLD),
    ))];
    if snapshot.running.is_empty() {
        if let Some(operation) = operation {
            lines.push(Line::from(Span::styled(
                format!("  {}", operation.label()),
                Style::default().fg(theme::yellow()),
            )));
        } else {
            lines.push(Line::from(Span::styled(
                "  idle",
                Style::default().fg(theme::dark_gray()),
            )));
        }
    } else {
        for task in &snapshot.running {
            lines.push(Line::from(vec![
                Span::styled(
                    format!("  {:<28}", task.label),
                    Style::default().fg(theme::white()),
                ),
                Span::styled(
                    crate::task_log::format_duration(task.elapsed),
                    Style::default().fg(theme::dark_gray()),
                ),
            ]));
        }
    }
    let progress = app.operation_progress();
    if !progress.is_empty() {
        lines.push(Line::from(Span::styled(
            format!("  {progress}"),
            Style::default().fg(theme::gray()),
        )));
    }
    lines
}

fn visual_rows(lines: &[TaskLogLine], width: usize) -> Vec<(TaskLogKind, String)> {
    let mut rows = Vec::new();
    for line in lines {
        for chunk in wrap_to_width(&format_line(line), width) {
            rows.push((line.kind, chunk));
        }
    }
    rows
}

fn kind_color(kind: TaskLogKind) -> ratatui::style::Color {
    match kind {
        TaskLogKind::Ok => theme::green(),
        TaskLogKind::Err | TaskLogKind::Error => theme::red(),
        TaskLogKind::Warn => theme::yellow(),
        TaskLogKind::Info => theme::gray(),
    }
}
