use super::*;

pub(super) fn annotations_for_check<'a>(
    ci_map: &'a crate::pipeline::ci::CiAnnotationMap,
    check_name: &str,
) -> Vec<&'a crate::pipeline::ci::CiAnnotation> {
    use crate::pipeline::ci::AnnotationLevel;
    let mut result: Vec<_> = ci_map
        .values()
        .flat_map(|v| v.iter())
        .filter(|a| a.check_name == check_name)
        .collect();
    result.sort_by(|a, b| {
        let severity = |level: &AnnotationLevel| match level {
            AnnotationLevel::Failure => 0,
            AnnotationLevel::Warning => 1,
            AnnotationLevel::Notice => 2,
        };
        severity(&a.level)
            .cmp(&severity(&b.level))
            .then_with(|| a.path.cmp(&b.path))
            .then_with(|| a.start_line.cmp(&b.start_line))
    });
    result
}

pub(super) fn ci_completion_duration(check_runs: &[crate::types::CheckRun]) -> Option<String> {
    use crate::types::ChecksState;

    if check_runs.is_empty()
        || check_runs.iter().any(|run| {
            run.state == ChecksState::Pending
                || run.started_at.is_none()
                || run.completed_at.is_none()
        })
    {
        return None;
    }

    let first_started = check_runs
        .iter()
        .filter_map(|run| run.started_at.as_deref())
        .min()?;
    let last_completed = check_runs
        .iter()
        .filter_map(|run| run.completed_at.as_deref())
        .max()?;
    let duration = super::helpers::format_duration(first_started, last_completed);
    (!duration.is_empty()).then_some(duration)
}

pub(super) fn ci_popup_title(check_runs: &[crate::types::CheckRun]) -> String {
    if check_runs.is_empty() {
        return " CI Checks ".to_string();
    }

    let passed = check_runs
        .iter()
        .filter(|run| run.state == crate::types::ChecksState::Success)
        .count();
    let total = check_runs.len();
    if let Some(duration) = ci_completion_duration(check_runs) {
        format!(" CI Checks ({passed}/{total} passed · {duration}) ")
    } else {
        format!(" CI Checks ({passed}/{total} passed) ")
    }
}

pub(super) fn ci_run_duration(run: &crate::types::CheckRun, now: i64) -> String {
    match (&run.started_at, &run.completed_at) {
        (Some(start), Some(completed)) => super::helpers::format_duration(start, completed),
        (Some(start), None) if run.is_running() => {
            let elapsed = super::helpers::format_duration_until(start, now);
            if elapsed.is_empty() {
                "-".to_string()
            } else {
                format!("{elapsed} (running)")
            }
        }
        _ => "-".to_string(),
    }
}

pub(super) fn ci_run_summary_line(run: &crate::types::CheckRun, selected: bool) -> Line<'static> {
    let (icon, color) = run.status_icon();
    let duration = ci_run_duration(run, time::OffsetDateTime::now_utc().unix_timestamp());
    let text_style = if selected {
        normal_style().bg(cursor_bg()).add_modifier(Modifier::BOLD)
    } else {
        normal_style()
    };
    let spans = vec![
        Span::styled(selection_marker(selected), text_style),
        Span::styled(format!("{icon} "), Style::default().fg(color)),
        Span::styled(run.name.clone(), text_style),
        Span::styled(format!("  {duration}"), dim_style()),
    ];
    Line::from(spans)
}

pub(super) fn append_ci_markdown(
    lines: &mut Vec<Line<'static>>,
    body: &str,
    width: usize,
    prefix: &Span<'static>,
    app: &App,
) {
    let content_width = width.saturating_sub(prefix.width()).max(1);
    for markdown_line in cached_markdown_to_lines(
        body,
        fg_markdown_body(),
        None,
        app.comments_version(),
        Some((app.syntax_set(), app.theme())),
    ) {
        let wrapped_lines = if is_rendered_table_line(&markdown_line) {
            vec![markdown_line]
        } else {
            wrap_line(markdown_line, content_width)
        };
        for wrapped in wrapped_lines {
            let mut spans = vec![prefix.clone()];
            spans.extend(wrapped.spans);
            lines.push(Line::from(spans));
        }
    }
}

pub(super) fn append_ci_plain_text(
    lines: &mut Vec<Line<'static>>,
    body: &str,
    width: usize,
    prefix: &Span<'static>,
    fold: &CiLogFoldState,
    details_url: &str,
    app: &App,
) -> crate::ui::review_view::ci_log::CiLogRender {
    let render = app.get_or_render_ci_log(details_url, body, width, prefix, fold);
    lines.extend(render.lines.iter().cloned());
    crate::ui::review_view::ci_log::CiLogRender {
        lines: Vec::new(),
        meta: render.meta.clone(),
        all_group_ids: render.all_group_ids.clone(),
        smart_expanded: render.smart_expanded.clone(),
        issue_line_indexes: render.issue_line_indexes.clone(),
    }
}

pub(super) fn ci_detail_lines(
    run: &crate::types::CheckRun,
    annotations: &[&crate::pipeline::ci::CiAnnotation],
    width: usize,
    app: &App,
) -> Vec<Line<'static>> {
    use crate::types::format_datetime;

    let (icon, icon_color) = run.status_icon();
    let duration = ci_run_duration(run, time::OffsetDateTime::now_utc().unix_timestamp());
    let conclusion = if !run.conclusion.is_empty() {
        run.conclusion.to_lowercase().replace('_', " ")
    } else if !run.status.is_empty() {
        run.status.to_lowercase().replace('_', " ")
    } else {
        format!("{:?}", run.state).to_lowercase()
    };
    let mut lines = vec![Line::from(vec![
        Span::styled(format!("{icon} "), Style::default().fg(icon_color)),
        Span::styled(
            run.name.clone(),
            Style::default()
                .fg(crate::ui::theme::white())
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(format!("  {conclusion}  ·  {duration}"), dim_style()),
    ])];
    if let Some(started) = &run.started_at {
        let finished = run
            .completed_at
            .as_deref()
            .map(format_datetime)
            .unwrap_or_else(|| {
                if run.is_running() {
                    "running".to_string()
                } else {
                    conclusion.clone()
                }
            });
        lines.push(Line::from(Span::styled(
            format!("{} → {finished}", format_datetime(started)),
            dim_style(),
        )));
    }

    let bar = Span::styled("│ ", Style::default().fg(fg_comment_bar()));
    if !run.output_summary.trim().is_empty() {
        lines.push(Line::from(""));
        lines.push(Line::from(Span::styled(
            "Summary",
            Style::default()
                .fg(crate::ui::theme::white())
                .add_modifier(Modifier::BOLD),
        )));
        append_ci_markdown(&mut lines, &run.output_summary, width, &bar, app);
    }

    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled(
        format!("Annotations ({})", annotations.len()),
        Style::default()
            .fg(crate::ui::theme::white())
            .add_modifier(Modifier::BOLD),
    )));
    if annotations.is_empty() {
        lines.push(Line::from(Span::styled("No annotations", dim_style())));
    }

    for annotation in annotations {
        let icon = crate::ui::icons::ci_annotation_symbol(&annotation.level);
        let color = match annotation.level {
            crate::pipeline::ci::AnnotationLevel::Failure => crate::ui::theme::red(),
            crate::pipeline::ci::AnnotationLevel::Warning => crate::ui::theme::yellow(),
            crate::pipeline::ci::AnnotationLevel::Notice => crate::ui::theme::blue(),
        };
        let location = if annotation.start_line == annotation.end_line {
            format!("{}:{}", annotation.path, annotation.start_line)
        } else {
            format!(
                "{}:{}-{}",
                annotation.path, annotation.start_line, annotation.end_line
            )
        };
        lines.push(Line::from(""));
        lines.push(Line::from(vec![
            Span::styled(format!("{icon} "), Style::default().fg(color)),
            Span::styled(
                location,
                Style::default().fg(crate::ui::theme::palette().path_accent_fg),
            ),
        ]));
        if !annotation.title.trim().is_empty() {
            lines.push(Line::from(vec![
                bar.clone(),
                Span::styled(
                    annotation.title.clone(),
                    Style::default()
                        .fg(crate::ui::theme::white())
                        .add_modifier(Modifier::BOLD),
                ),
            ]));
        }
        if !annotation.message.trim().is_empty() {
            append_ci_markdown(&mut lines, &annotation.message, width, &bar, app);
        }
    }

    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled(
        "Logs",
        Style::default()
            .fg(crate::ui::theme::white())
            .add_modifier(Modifier::BOLD),
    )));
    let log_start = lines.len();
    let mut log_meta = Vec::new();
    let mut smart_expanded = std::collections::HashSet::new();
    let mut all_group_ids = std::collections::HashSet::new();
    match app.ci_log_state(&run.details_url) {
        None => lines.push(Line::from(Span::styled(
            "Press L to fetch logs",
            dim_style(),
        ))),
        Some(crate::app::CiLogState::Loading) => {
            lines.push(Line::from(Span::styled(
                format!("{} Loading logs…", app.spinner_frame()),
                dim_style(),
            )));
        }
        Some(crate::app::CiLogState::Loaded(log)) if log.is_empty() => {
            lines.push(Line::from(Span::styled("No log output", dim_style())));
        }
        Some(crate::app::CiLogState::Loaded(log)) => {
            let fold = app.ci_log_fold_state(&run.details_url);
            let rendered =
                append_ci_plain_text(&mut lines, &log, width, &bar, &fold, &run.details_url, app);
            if app.take_ci_log_autoscroll_pending(&run.details_url)
                && let Some(&issue_idx) = rendered.issue_line_indexes.first()
            {
                let abs = log_start + issue_idx;
                app.set_ci_detail_cursor(abs);
                app.request_ci_detail_scroll(abs);
            }
            log_meta = rendered.meta;
            smart_expanded = rendered.smart_expanded;
            all_group_ids = rendered.all_group_ids;
        }
        Some(crate::app::CiLogState::Failed(error)) => {
            lines.push(Line::from(Span::styled(
                format!("Failed: {error} (press L to retry)"),
                Style::default().fg(crate::ui::theme::red()),
            )));
        }
    }

    let mut meta = vec![crate::ui::review_view::ci_log::CiLogLineMeta::default(); log_start];
    meta.extend(log_meta);
    if meta.len() < lines.len() {
        meta.resize(
            lines.len(),
            crate::ui::review_view::ci_log::CiLogLineMeta::default(),
        );
    }
    if let Some(group_id) = app.take_ci_detail_pending_focus_group()
        && let Some(idx) = crate::ui::review_view::ci_log::header_line_for_group(&meta, group_id)
    {
        app.set_ci_detail_cursor(idx);
        app.request_ci_detail_scroll(idx);
    }
    if !lines.is_empty() {
        app.set_ci_detail_cursor(app.ci_detail_cursor().min(lines.len() - 1));
    } else {
        app.set_ci_detail_cursor(0);
    }
    app.set_ci_log_render_meta(meta, smart_expanded, all_group_ids);

    lines
}

#[cfg(test)]
pub(super) fn ci_popup_help_line(has_checks: bool, can_rerun: bool) -> String {
    ci_popup_help_line_for_width(u16::MAX, has_checks, can_rerun)
}

pub(super) fn ci_popup_help_line_for_width(
    popup_w: u16,
    has_checks: bool,
    can_rerun: bool,
) -> String {
    if !has_checks {
        return fit_popup_help(popup_w, &[&[("Esc", "close")]]);
    }
    if can_rerun {
        fit_popup_help(
            popup_w,
            &[
                &[
                    ("/", "filter"),
                    ("j/k", "move"),
                    ("Tab", "pane"),
                    ("a/O/c", "fold"),
                    ("{/}", "group"),
                    ("[/]", "issue"),
                    ("o", "open"),
                    ("r", "rerun"),
                    ("Esc", "close"),
                ],
                &[
                    ("/", "filter"),
                    ("j/k", "move"),
                    ("Tab", "pane"),
                    ("[/]", "issue"),
                    ("o", "open"),
                    ("r", "rerun"),
                    ("Esc", "close"),
                ],
                &[
                    ("j/k", "move"),
                    ("Tab", "pane"),
                    ("o", "open"),
                    ("r", "rerun"),
                    ("Esc", "close"),
                ],
                &[("j/k", "move"), ("Esc", "close")],
            ],
        )
    } else {
        fit_popup_help(
            popup_w,
            &[
                &[
                    ("/", "filter"),
                    ("j/k", "move"),
                    ("Tab", "pane"),
                    ("a/O/c", "fold"),
                    ("{/}", "group"),
                    ("[/]", "issue"),
                    ("o", "open"),
                    ("Esc", "close"),
                ],
                &[
                    ("/", "filter"),
                    ("j/k", "move"),
                    ("Tab", "pane"),
                    ("[/]", "issue"),
                    ("o", "open"),
                    ("Esc", "close"),
                ],
                &[
                    ("j/k", "move"),
                    ("Tab", "pane"),
                    ("o", "open"),
                    ("Esc", "close"),
                ],
                &[("j/k", "move"), ("Esc", "close")],
            ],
        )
    }
}

pub(super) fn ci_search_line(app: &App) -> Line<'static> {
    let editing = app.is_ci_search_editing();
    let mut spans = vec![crate::ui::popup::search_prompt_span()];
    spans.extend(crate::ui::popup::input_spans(
        app.ci_search_query(),
        editing.then(|| app.ci_search_cursor()),
    ));
    if !editing {
        spans.push(Span::styled("  (Esc: clear)", dim_style()));
    }
    Line::from(spans)
}

pub(in super::super) fn draw_ci_popup(frame: &mut Frame, app: &App) {
    let crate::types::Screen::Review(idx) = app.screen() else {
        return;
    };
    let Some(pr) = app.pull_requests().get(*idx) else {
        return;
    };
    let area = app.content_area(frame.area());
    let (w, h) = large_popup_size(area);

    let total = pr.check_runs.len();
    let visible = app.visible_ci_check_indices();
    let title = ci_popup_title(&pr.check_runs);
    let selected = app.ci_popup_index().min(total.saturating_sub(1));
    let selected_run = pr.check_runs.get(selected);
    let can_rerun = selected_run.is_some_and(|run| {
        run.state == crate::types::ChecksState::Failure
            && run.details_url.contains("/actions/runs/")
    });
    let help = ci_popup_help_line_for_width(w, total > 0, can_rerun);
    let accent = PopupAccent::Info;
    let inner = render_popup_shell(frame, area, w, h, title, &help, accent);
    if total == 0 {
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled("No CI checks", dim_style()))),
            inner,
        );
        return;
    }

    let panes = discussion_panes(inner);
    let detail_focused = app.discussion_detail_focused() || panes.list.is_none();
    if let Some(area) = panes.list {
        let search_active = app.is_ci_search_editing() || !app.ci_search_query().is_empty();
        let areas = Layout::vertical([
            Constraint::Length(u16::from(search_active)),
            Constraint::Min(0),
        ])
        .split(area);
        if search_active {
            frame.render_widget(Paragraph::new(ci_search_line(app)), areas[0]);
        }
        let lines = visible
            .iter()
            .map(|&index| {
                let run = &pr.check_runs[index];
                ci_run_summary_line(run, index == selected)
            })
            .collect::<Vec<_>>();
        render_discussion_list(
            frame,
            app,
            areas[1],
            " Checks ",
            &lines,
            visible
                .iter()
                .position(|&index| index == selected)
                .unwrap_or(0),
            !detail_focused,
        );
    }

    if visible.is_empty() {
        render_discussion_detail(
            frame,
            panes.detail,
            " Detail ",
            &[Line::from(Span::styled("No matching checks", dim_style()))],
            0,
            detail_focused,
        );
        return;
    }
    let run = &pr.check_runs[selected];
    let annotations = annotations_for_check(app.ci_annotation_map(), &run.name);
    let detail_inner = discussion_panel_inner(panes.detail);
    let mut lines = ci_detail_lines(run, &annotations, detail_inner.width as usize, app);
    let cursor = app.ci_detail_cursor();
    if cursor < lines.len() {
        let line = std::mem::replace(&mut lines[cursor], Line::from(""));
        lines[cursor] = super::helpers::cursor_highlight_line(line);
    }
    app.set_ci_detail_max_scroll(
        selected,
        lines.len().saturating_sub(detail_inner.height as usize),
    );
    render_discussion_detail(
        frame,
        panes.detail,
        " Detail ",
        &lines,
        app.ci_annotation_scroll(),
        detail_focused,
    );
}
