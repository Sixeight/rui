use super::*;

pub(super) fn submit_popup_help_line(popup_w: u16) -> String {
    fit_popup_help(
        popup_w,
        &[
            &[
                ("Tab/S-Tab", "switch"),
                ("Enter", "submit"),
                ("S-Ent/C-J", "newline"),
                ("A-E", "editor"),
                ("Esc", "back"),
            ],
            &[
                ("Tab", "switch"),
                ("Enter", "submit"),
                ("C-J", "newline"),
                ("A-E", "edit"),
                ("Esc", "back"),
            ],
            &[
                ("Tab", "switch"),
                ("Enter", "submit"),
                ("C-J", "nl"),
                ("Esc", "back"),
            ],
            &[("Enter", "submit"), ("C-J", "nl"), ("Esc", "back")],
        ],
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum CommentDeliveryMode {
    PostImmediately,
    AddToPendingReview,
    CopyPrompt,
}

pub(super) fn comment_delivery_mode(
    local_mode: bool,
    reviewing: bool,
    target: &CommentTarget,
) -> CommentDeliveryMode {
    let supports_pending = matches!(
        target,
        CommentTarget::Line { .. } | CommentTarget::File { .. } | CommentTarget::Reply { .. }
    );
    if reviewing && supports_pending {
        CommentDeliveryMode::AddToPendingReview
    } else if local_mode {
        CommentDeliveryMode::CopyPrompt
    } else {
        CommentDeliveryMode::PostImmediately
    }
}

pub(super) fn comment_popup_title(mode: CommentDeliveryMode, target_hint: &str) -> String {
    let prefix = match mode {
        CommentDeliveryMode::PostImmediately => "Comment (posts now)",
        CommentDeliveryMode::AddToPendingReview => "Pending Review",
        CommentDeliveryMode::CopyPrompt => "Copy Prompt",
    };
    if target_hint.is_empty() {
        format!(" {prefix} ")
    } else {
        format!(" {prefix} · {target_hint} ")
    }
}

pub(super) fn comment_popup_help_line(
    preview: bool,
    popup_w: u16,
    mode: CommentDeliveryMode,
) -> String {
    if preview {
        return popup_help(&[("A-P", "edit"), ("Esc", "cancel")]);
    }
    let submit_label = match mode {
        CommentDeliveryMode::PostImmediately => "post",
        CommentDeliveryMode::AddToPendingReview => "add",
        CommentDeliveryMode::CopyPrompt => "copy",
    };
    fit_popup_help(
        popup_w,
        &[
            &[
                ("Enter", submit_label),
                ("S-Ent/C-J", "newline"),
                ("A-E", "editor"),
                ("A-P", "preview"),
                ("Esc", "cancel"),
            ],
            &[
                ("Enter", submit_label),
                ("C-J", "nl"),
                ("A-E", "editor"),
                ("A-P", "preview"),
                ("Esc", "cancel"),
            ],
            &[
                ("Enter", submit_label),
                ("C-J", "nl"),
                ("A-P", "preview"),
                ("Esc", "cancel"),
            ],
            &[("Enter", submit_label), ("C-J", "nl"), ("Esc", "cancel")],
        ],
    )
}

pub(crate) fn render_text_input(
    text: &str,
    cursor: (usize, usize),
    area: Rect,
    frame: &mut Frame,
    show_cursor: bool,
) {
    let text_style = crate::ui::theme::input_text();
    let cursor_style = crate::ui::theme::input_caret();
    let w = area.width as usize;
    let h = area.height as usize;

    if w == 0 || h == 0 {
        return;
    }

    let lines: Vec<&str> = text.split('\n').collect();
    let rows = text_input::wrap_layout(&lines, w);
    let (cursor_row, cursor_col) = text_input::to_visual(&rows, &lines, cursor);

    // Scroll so the caret's row is on screen.
    let scroll = cursor_row.saturating_sub(h.saturating_sub(1));

    let visible: Vec<Line> = rows
        .iter()
        .enumerate()
        .skip(scroll)
        .take(h)
        .map(|(idx, row)| {
            let chars: Vec<char> = lines[row.logical]
                .chars()
                .skip(row.start)
                .take(row.end - row.start)
                .collect();
            let caret = (show_cursor && idx == cursor_row).then_some(cursor_col);

            let mut spans: Vec<Span<'static>> = Vec::new();
            let mut col = 0usize;
            for ch in chars {
                let style = if caret == Some(col) {
                    cursor_style
                } else {
                    text_style
                };
                // ratatui 0.30 strips control chars (including '\t') in
                // Buffer::set_stringn; render them as a single space to match
                // `text_input::char_width`.
                let display = if ch.is_control() {
                    " ".to_string()
                } else {
                    ch.to_string()
                };
                spans.push(Span::styled(display, style));
                col += unicode_width::UnicodeWidthChar::width(ch).unwrap_or(1);
            }
            // A caret past the last char has no cell of its own to invert.
            if caret.is_some_and(|c| c >= col) {
                spans.push(Span::styled(" ", cursor_style));
            }
            Line::from(spans)
        })
        .collect();
    frame.render_widget(Paragraph::new(visible), area);

    if show_cursor {
        frame.set_cursor_position((
            area.x + cursor_col.min(w.saturating_sub(1)) as u16,
            area.y + (cursor_row - scroll) as u16,
        ));
    }
}

pub(in super::super) fn draw_submit_popup(frame: &mut Frame, app: &App) {
    let pending = app.pending_review_comments();
    let count = pending.len();
    let area = app.content_area(frame.area());
    let (popup_w, _) = large_popup_size(area);
    let submit_body = app.submit_body();
    // Wrapped rows, not newlines: one long paragraph needs the same room as the
    // same text split across lines.
    let body_h = text_input::body_height(&submit_body, large_popup_inner_width(area), 3, 8);
    let base_h = body_h + 2 + 1; // body + blank + event selector
    let comment_h = if count > 0 {
        1 + count.min(5) as u16
    } else {
        0
    }; // separator + list
    let popup_h = (base_h + comment_h + 2).min(area.height.saturating_sub(4)); // +2 for borders
    let title = format!(" Submit Review ({count} comments) ");
    let help = submit_popup_help_line(popup_w);
    let inner = render_popup_shell(
        frame,
        area,
        popup_w,
        popup_h,
        title,
        &help,
        PopupAccent::Action,
    );

    let mut constraints = vec![
        Constraint::Length(body_h), // Body input (multi-line)
        Constraint::Length(1),      // blank
        Constraint::Length(1),      // Event selector
    ];
    if count > 0 {
        constraints.push(Constraint::Length(1)); // separator
        constraints.push(Constraint::Min(1)); // comment list
    }

    let chunks = Layout::vertical(constraints).split(inner);

    // Body input
    let show_body_cursor = app.submit_focus() == SubmitFocus::Body;
    render_text_input(
        &submit_body,
        app.submit_body_cursor(),
        chunks[0],
        frame,
        show_body_cursor,
    );

    // Event selector
    let all_events = [
        (ReviewEvent::Comment, SubmitFocus::EventComment),
        (ReviewEvent::Approve, SubmitFocus::EventApprove),
        (
            ReviewEvent::RequestChanges,
            SubmitFocus::EventRequestChanges,
        ),
    ];
    let is_mine = app.is_current_pr_mine();
    let events: Vec<_> = all_events
        .iter()
        .filter(|(ev, _)| !is_mine || *ev != ReviewEvent::Approve)
        .collect();
    let mut event_spans: Vec<Span> = Vec::new();
    for (i, (ev, focus)) in events.iter().enumerate() {
        if i > 0 {
            event_spans.push(Span::raw("   "));
        }
        let is_focused = app.submit_focus() == *focus;
        let is_selected = *ev == app.submit_event();
        let style = if is_focused {
            focused_chip_style(PopupAccent::Action)
        } else if is_selected {
            selected_style(PopupAccent::Action)
        } else {
            dim_style()
        };
        let prefix = selection_marker(is_selected);
        event_spans.push(Span::styled(format!("{prefix}{}", ev.display()), style));
    }
    frame.render_widget(Paragraph::new(Line::from(event_spans)), chunks[2]);

    // Pending comments list
    if count > 0 {
        let max_w = chunks[4].width as usize;
        let sep = "─".repeat(max_w);
        frame.render_widget(Paragraph::new(Span::styled(sep, dim_style())), chunks[3]);

        let comment_style = normal_style();
        let path_style = Style::default().fg(crate::ui::theme::palette().path_accent_fg);
        let reply_style = Style::default().fg(crate::ui::theme::palette().reply_accent_fg);
        let visible = chunks[4].height as usize;
        let items: Vec<ListItem> = pending
            .iter()
            .take(visible)
            .map(|c| {
                if c.in_reply_to.is_some() {
                    let prefix = format!("{} reply", crate::ui::icons::reply_symbol());
                    let body_preview = c.body.lines().next().unwrap_or("");
                    let body_preview = truncate_str(
                        body_preview,
                        max_w.saturating_sub(super::helpers::display_width(&prefix) + 3),
                    );
                    ListItem::new(Line::from(vec![
                        Span::styled(prefix, reply_style),
                        Span::raw("  "),
                        Span::styled(body_preview, comment_style),
                    ]))
                } else {
                    let basename = c.path.rsplit('/').next().unwrap_or(&c.path);
                    let range = match (c.start_line, c.line) {
                        (Some(sl), Some(l)) => format!(":{sl}-{l}"),
                        (None, Some(l)) => format!(":{l}"),
                        _ => String::new(),
                    };
                    let body_preview = c.body.lines().next().unwrap_or("");
                    let body_preview = truncate_str(
                        body_preview,
                        max_w.saturating_sub(
                            super::helpers::display_width(basename)
                                + super::helpers::display_width(&range)
                                + 3,
                        ),
                    );
                    ListItem::new(Line::from(vec![
                        Span::styled(format!("{basename}{range}"), path_style),
                        Span::raw("  "),
                        Span::styled(body_preview, comment_style),
                    ]))
                }
            })
            .collect();
        let list = List::new(items);
        frame.render_widget(list, chunks[4]);
    }
}

/// Rows the comment input gets when the popup is at its smallest.
pub(super) const COMMENT_INPUT_MIN_H: u16 = 10;
/// Rows the quoted original takes above the input when replying.
pub(super) const REPLY_SOURCE_H: u16 = 7;
/// Tallest the mention dropdown gets: five candidates plus its border.
pub(super) const MENTION_POPUP_MAX_H: u16 = 7;

/// How tall the comment popup may grow.
///
/// The mention dropdown is drawn *below* the popup and is silently skipped when
/// it would not fit on screen, so while it is open the popup holds room back.
/// The popup is vertically centred, so a row of growth costs half a row at the
/// bottom — hence twice the dropdown's height. On a short terminal the room is
/// not there to give: the input keeps its floor and the dropdown is the one that
/// degrades, because it degrades visibly and recoverably.
pub(super) fn comment_popup_max_h(area: Rect, mention_active: bool, floor: u16) -> u16 {
    let available = area.height.saturating_sub(4).max(1);
    if mention_active {
        available
            .min(area.height.saturating_sub(2 * MENTION_POPUP_MAX_H))
            .max(floor.min(available))
    } else {
        available
    }
}

/// Popup height for an input that needs `input_rows` rows, never smaller than
/// the fixed size it used to have.
pub(super) fn comment_popup_height(
    area: Rect,
    input_rows: u16,
    has_reply: bool,
    mention_active: bool,
) -> u16 {
    let reply_h = if has_reply { REPLY_SOURCE_H } else { 0 };
    let floor = if has_reply { 16 } else { 12 };
    let max = comment_popup_max_h(area, mention_active, floor);
    input_rows
        .saturating_add(2)
        .saturating_add(reply_h)
        .clamp(floor.min(max), max)
}

pub(in super::super) fn draw_comment_popup(frame: &mut Frame, app: &App) {
    let target_hint = match app.comment_target() {
        CommentTarget::PrLevel => "PR comment".to_string(),
        CommentTarget::Line {
            path,
            line,
            side,
            start_line,
            ..
        } => {
            let basename = path.rsplit('/').next().unwrap_or(path);
            let s = if side == "LEFT" { "L" } else { "R" };
            if let Some(sl) = start_line {
                format!("{basename}:{sl}-{line}({s})")
            } else {
                format!("{basename}:{line}({s})")
            }
        }
        CommentTarget::File { path } => {
            let basename = path.rsplit('/').next().unwrap_or(path);
            format!("{basename} (file)")
        }
        CommentTarget::Reply { .. } => "Reply".to_string(),
        CommentTarget::None => String::new(),
    };

    let area = app.content_area(frame.area());
    let (popup_w, _) = large_popup_size(area);
    let reply_source = app.reply_source_comment();
    // Capped at what the screen could ever show, so a huge draft does not get
    // wrapped past the point where the answer stops changing.
    let input_rows = text_input::body_height(
        &app.comment_text(),
        large_popup_inner_width(area),
        COMMENT_INPUT_MIN_H,
        area.height,
    );
    let popup_h = comment_popup_height(
        area,
        input_rows,
        reply_source.is_some(),
        app.mention_active(),
    );

    let mode = comment_delivery_mode(app.local_mode(), app.review_mode(), app.comment_target());
    let title = comment_popup_title(mode, &target_hint);
    let preview = app.comment_preview();
    let help = comment_popup_help_line(preview, popup_w, mode);
    let accent = if preview {
        PopupAccent::Info
    } else {
        PopupAccent::Action
    };
    let (popup_area, inner) =
        render_popup_shell_with_area(frame, area, popup_w, popup_h, title, &help, accent);

    let mut input_area = inner;
    if let Some((author, created_at, body)) = reply_source {
        let min_input_h = 4u16;
        if inner.height > min_input_h + 2 {
            let source_h = inner
                .height
                .saturating_sub(min_input_h)
                .clamp(3, REPLY_SOURCE_H);
            let chunks =
                Layout::vertical([Constraint::Length(source_h), Constraint::Min(min_input_h)])
                    .split(inner);

            let source_block = Block::default()
                .borders(Borders::ALL)
                .border_type(BorderType::Rounded)
                .title(" Original ")
                .border_style(crate::ui::theme::panel_border(false));
            let source_inner = source_block.inner(chunks[0]);
            frame.render_widget(source_block, chunks[0]);

            let source_lines = format_reply_source_lines(
                author,
                created_at,
                body,
                source_inner.width as usize,
                source_inner.height as usize,
            );
            frame.render_widget(Paragraph::new(source_lines), source_inner);
            input_area = chunks[1];
        }
    }

    let comment_body = app.comment_text();
    if preview {
        let max_w = input_area.width as usize;
        let lines = markdown_to_lines(
            &comment_body,
            fg_markdown_body(),
            None,
            Some((app.syntax_set(), app.theme())),
        );
        let visible: Vec<Line> = lines
            .into_iter()
            .flat_map(|l| wrap_line(l, max_w))
            .take(input_area.height as usize)
            .collect();
        frame.render_widget(Paragraph::new(visible), input_area);
    } else {
        render_text_input(&comment_body, app.comment_cursor(), input_area, frame, true);
    }

    if !app.comment_preview() && app.mention_active() && !app.mention_candidates().is_empty() {
        let candidates = app.mention_candidates();
        let max_visible = 5.min(candidates.len()) as u16;
        let max_w = candidates
            .iter()
            .map(|c| super::helpers::display_width(c) as u16 + 5)
            .max()
            .unwrap_or(20)
            .max(20)
            .min(popup_w);
        let mention_h = max_visible + 2;
        let mention_y = popup_area.y + popup_area.height;
        if mention_y + mention_h <= area.height {
            let mention_area = Rect::new(popup_area.x + 2, mention_y, max_w, mention_h);
            frame.render_widget(Clear, mention_area);

            let block = Block::default()
                .borders(Borders::ALL)
                .border_type(BorderType::Rounded)
                .border_style(Style::default().fg(PopupAccent::Info.color()));
            let inner_m = block.inner(mention_area);
            frame.render_widget(block, mention_area);

            let selected = app.mention_index();
            let scroll = selection_scroll_offset(
                app.popup_list_scroll(),
                selected,
                candidates.len(),
                max_visible as usize,
            );
            app.set_popup_list_scroll(scroll);
            let items: Vec<ListItem> = candidates
                .iter()
                .enumerate()
                .skip(scroll)
                .take(max_visible as usize)
                .map(|(i, name)| {
                    let style = if i == selected {
                        focused_chip_style(PopupAccent::Info)
                    } else {
                        Style::default().fg(crate::ui::theme::white())
                    };
                    ListItem::new(Line::from(Span::styled(format!(" @{name} "), style)))
                })
                .collect();
            frame.render_widget(List::new(items), inner_m);
        }
    }
}

pub(super) fn format_reply_source_lines(
    author: &str,
    created_at: &str,
    body: &str,
    max_width: usize,
    max_lines: usize,
) -> Vec<Line<'static>> {
    if max_width == 0 || max_lines == 0 {
        return Vec::new();
    }

    let header_style = Style::default()
        .fg(fg_comment_header())
        .add_modifier(Modifier::BOLD);
    let body_style = normal_style();

    let header = truncate_str(
        &format!(
            "Original {} {}",
            author_mention(author),
            crate::types::format_datetime(created_at)
        ),
        max_width,
    );

    let mut lines: Vec<Line<'static>> = vec![Line::from(Span::styled(header, header_style))];
    if max_lines == 1 {
        return lines;
    }

    let mut body_lines: Vec<Line<'static>> = if body.is_empty() {
        vec![Line::from(Span::styled(
            "(empty)".to_string(),
            Style::default().fg(crate::ui::theme::dark_gray()),
        ))]
    } else {
        let mut collected = Vec::new();
        for src_line in body.lines() {
            let wrapped = wrap_line(
                Line::from(Span::styled(src_line.to_string(), body_style)),
                max_width,
            );
            if wrapped.is_empty() {
                collected.push(Line::from(Span::styled(String::new(), body_style)));
            } else {
                collected.extend(wrapped);
            }
        }
        collected
    };

    let allowed = max_lines.saturating_sub(1);
    let truncated = body_lines.len() > allowed;
    body_lines.truncate(allowed);
    if truncated
        && !body_lines.is_empty()
        && let Some(last) = body_lines.last_mut()
    {
        let last_text = last
            .spans
            .iter()
            .map(|s| s.content.to_string())
            .collect::<Vec<_>>()
            .join("");
        let truncated_text = truncate_str(&last_text, max_width.saturating_sub(1));
        *last = Line::from(Span::styled(format!("{truncated_text}…"), body_style));
    }

    lines.extend(body_lines);
    lines
}
