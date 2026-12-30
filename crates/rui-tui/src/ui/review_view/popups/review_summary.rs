use super::*;

pub(super) fn review_summary_help_line(local_mode: bool) -> String {
    if local_mode {
        popup_help(&[
            ("Enter", "copy"),
            ("e", "edit"),
            ("l", "jump"),
            ("d", "delete"),
            ("j/k", "nav"),
            ("Esc", "cancel"),
        ])
    } else {
        popup_help(&[
            ("Enter", "submit"),
            ("e", "edit"),
            ("l", "jump"),
            ("d", "delete"),
            ("j/k", "nav"),
            ("Esc", "cancel"),
        ])
    }
}

pub(in super::super) fn draw_review_summary(frame: &mut Frame, app: &App) {
    let pending = app.pending_review_comments();
    let count = pending.len();
    let selected = app.review_summary_selected();

    let area = app.content_area(frame.area());
    let (popup_w, popup_h) = tall_popup_size(area);

    let local_mode = app.local_mode();

    // Detect blockers
    let has_blocker = !local_mode
        && pending.iter().any(|c| {
            let body = c.body.trim_start().to_lowercase();
            body.starts_with("[blocker]") || body.starts_with("[must]")
        });

    let title = format!(" Review Summary ({count} comments) ");
    let help = review_summary_help_line(local_mode);
    let accent = if has_blocker {
        PopupAccent::Error
    } else {
        PopupAccent::Action
    };
    let inner = render_popup_shell(frame, area, popup_w, popup_h, title, &help, accent);

    if count == 0 {
        let empty = Paragraph::new("No pending comments.")
            .style(dim_style())
            .alignment(ratatui::layout::Alignment::Center);
        frame.render_widget(empty, inner);
        return;
    }

    // Reserve last line for blocker warning if needed
    let warning_height: u16 = if has_blocker { 2 } else { 0 };
    let list_height = inner.height.saturating_sub(warning_height) as usize;
    app.set_popup_list_rows(list_height);

    let max_w = inner.width.saturating_sub(2) as usize;
    let dimmed = dim_style();
    let path_style = Style::default().fg(crate::ui::theme::palette().path_accent_fg);
    let comment_style = Style::default().fg(crate::ui::theme::white());
    let blocker_style = Style::default()
        .fg(crate::ui::theme::red())
        .add_modifier(Modifier::BOLD);
    let nit_style = Style::default().fg(crate::ui::theme::palette().nit_accent_fg);
    let suggestion_style = Style::default().fg(crate::ui::theme::cyan());

    let mut items: Vec<ListItem> = Vec::new();
    let mut item_line_counts: Vec<usize> = Vec::new();

    for (i, c) in pending.iter().enumerate() {
        let is_sel = i == selected;
        let marker = selection_marker(is_sel);

        // Build location string
        let basename = c.path.rsplit('/').next().unwrap_or(&c.path);
        let range = match (c.start_line, c.line) {
            (Some(sl), Some(l)) => format!(":{sl}-{l}"),
            (None, Some(l)) => format!(":{l}"),
            _ => String::new(),
        };
        let location = format!("{marker}{basename}{range}");

        // Detect prefix
        let body_trimmed = c.body.trim_start();
        let (prefix_style, prefix_label) = if body_trimmed.to_lowercase().starts_with("[blocker]") {
            (blocker_style, Some("[blocker]"))
        } else if body_trimmed.to_lowercase().starts_with("[must]") {
            (blocker_style, Some("[must]"))
        } else if body_trimmed.to_lowercase().starts_with("[nit]") {
            (nit_style, Some("[nit]"))
        } else if body_trimmed.to_lowercase().starts_with("[suggestion]") {
            (suggestion_style, Some("[suggestion]"))
        } else {
            (comment_style, None)
        };

        let sel_style = if is_sel {
            selected_style(PopupAccent::Action)
        } else {
            path_style
        };

        let mut lines: Vec<Line> = Vec::new();

        if is_sel {
            // Expanded view: location header + prefix + full body
            lines.push(Line::from(Span::styled(
                truncate_str(&location, max_w),
                sel_style,
            )));
            if let Some(label) = prefix_label {
                lines.push(Line::from(Span::styled(
                    format!("    {label}"),
                    prefix_style,
                )));
            }
            let indent = Span::raw("    ");
            let body_w = max_w.saturating_sub(indent.width()).max(1);
            for md_line in cached_markdown_to_lines(
                &c.body,
                fg_markdown_body(),
                None,
                app.comments_version(),
                Some((app.syntax_set(), app.theme())),
            ) {
                let wrapped_lines = if is_rendered_table_line(&md_line) {
                    vec![md_line]
                } else {
                    wrap_line(md_line, body_w)
                };
                for wrapped in wrapped_lines {
                    let mut spans = vec![indent.clone()];
                    spans.extend(wrapped.spans);
                    lines.push(Line::from(spans));
                }
            }
            if c.body.is_empty() {
                lines.push(Line::from(Span::styled("    (empty)", dimmed)));
            }
            // Blank separator
            lines.push(Line::raw(""));
        } else {
            // Collapsed: single line with location + prefix + first line of body
            let first_line = c.body.lines().next().unwrap_or("");
            let mut spans: Vec<Span> = Vec::new();
            spans.push(Span::styled(format!("{location}  "), path_style));
            if let Some(label) = prefix_label {
                spans.push(Span::styled(format!("{label} "), prefix_style));
            }
            let remaining_w = max_w
                .saturating_sub(super::helpers::display_width(&location) + 2)
                .saturating_sub(
                    prefix_label
                        .map(|l| super::helpers::display_width(l) + 1)
                        .unwrap_or(0),
                );
            spans.push(Span::styled(
                truncate_str(first_line, remaining_w).to_string(),
                dimmed,
            ));
            lines.push(Line::from(spans));
        }

        item_line_counts.push(lines.len());
        items.push(ListItem::new(lines));
    }

    // Compute scroll so selected item is visible
    let mut cumulative: Vec<usize> = Vec::new();
    let mut total_lines: usize = 0;
    for &lc in &item_line_counts {
        cumulative.push(total_lines);
        total_lines += lc;
    }

    let sel_start = cumulative.get(selected).copied().unwrap_or(0);
    let sel_end = sel_start + item_line_counts.get(selected).copied().unwrap_or(0);
    let max_scroll = total_lines.saturating_sub(list_height);
    let mut scroll = app.review_summary_scroll().min(max_scroll);
    if sel_start < scroll {
        scroll = sel_start;
    } else if sel_end > scroll.saturating_add(list_height) {
        scroll = sel_end.saturating_sub(list_height).min(max_scroll);
    }
    app.set_review_summary_scroll(scroll);

    // Render items, skipping lines above scroll
    let list_area = if has_blocker {
        Rect::new(
            inner.x,
            inner.y,
            inner.width,
            inner.height.saturating_sub(warning_height),
        )
    } else {
        inner
    };

    let mut skip_lines = scroll;
    let mut visible_items: Vec<ListItem> = Vec::new();
    let mut rendered_lines: usize = 0;
    for (i, item) in items.into_iter().enumerate() {
        let h = item_line_counts[i];
        if skip_lines >= h {
            skip_lines -= h;
            continue;
        }
        if rendered_lines >= list_height {
            break;
        }
        rendered_lines += h;
        visible_items.push(item);
    }
    let list = List::new(visible_items);
    frame.render_widget(list, list_area);

    // Blocker warning
    if has_blocker {
        let warning_area = Rect::new(
            inner.x,
            inner.y + inner.height.saturating_sub(warning_height),
            inner.width,
            warning_height,
        );
        let warning = Paragraph::new(Line::from(vec![Span::styled(
            " Warning: blocker comments detected - will default to Request Changes ",
            Style::default()
                .fg(crate::ui::theme::red())
                .add_modifier(Modifier::BOLD),
        )]));
        frame.render_widget(warning, warning_area);
    }
}
