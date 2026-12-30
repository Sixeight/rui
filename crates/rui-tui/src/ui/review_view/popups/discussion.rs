use super::*;

pub(in super::super) fn draw_comment_list_popup(frame: &mut Frame, app: &App) {
    let items = app.comment_list_items();
    let total_for_filter = app.total_comment_list_count_for_filter();
    let filter = app.comment_list_filter();
    let comments_loading = app.is_comments_loading();
    let show_loading = comments_loading && total_for_filter == 0;
    let area = app.content_area(frame.area());
    let (popup_w, popup_h) = large_popup_size(area);
    let resolved_hidden = app.hide_resolved_comments() && items.len() < total_for_filter;
    let filter_suffix = match filter {
        crate::app::CommentListFilter::All => "",
        crate::app::CommentListFilter::Inline => " · Inline",
        crate::app::CommentListFilter::Pr => " · PR",
        crate::app::CommentListFilter::Reviews => " · Reviews",
    };
    let sort_suffix = format!(
        " · {}{}",
        app.comment_list_sort_key().label(),
        app.comment_list_sort_dir().icon()
    );
    let title = if show_loading {
        format!(
            " Comments{filter_suffix} ({} loading){sort_suffix} ",
            app.spinner_frame()
        )
    } else if resolved_hidden {
        format!(
            " Comments{filter_suffix} ({}/{}){sort_suffix} ",
            items.len(),
            total_for_filter
        )
    } else {
        format!(" Comments{filter_suffix} ({}){sort_suffix} ", items.len())
    };
    let selected = app.comment_list_index().min(items.len().saturating_sub(1));
    let selected_is_thread = matches!(
        items.get(selected),
        Some(crate::app::CommentListItem::Thread(_))
    );
    let help = comment_list_popup_help_line_for_width(popup_w, resolved_hidden, selected_is_thread);
    let inner = render_popup_shell(
        frame,
        area,
        popup_w,
        popup_h,
        title,
        &help,
        PopupAccent::Info,
    );
    let panes = discussion_panes(inner);
    let detail_focused = app.discussion_detail_focused() || panes.list.is_none();

    if let Some(area) = panes.list {
        let list_title = match filter {
            crate::app::CommentListFilter::All => " Comments ",
            crate::app::CommentListFilter::Inline => " Threads ",
            crate::app::CommentListFilter::Pr => " PR Comments ",
            crate::app::CommentListFilter::Reviews => " Reviews ",
        };
        let lines = if show_loading {
            vec![Line::from(Span::styled(
                format!("  {} Loading comments…", app.spinner_frame()),
                Style::default().fg(crate::ui::theme::yellow()),
            ))]
        } else {
            items
                .iter()
                .enumerate()
                .map(|(i, item)| comment_list_summary_line(*item, i == selected))
                .collect::<Vec<_>>()
        };
        render_discussion_list(
            frame,
            app,
            area,
            list_title,
            &lines,
            selected,
            !detail_focused,
        );
    }

    app.clear_markdown_details_popup_rows();
    let detail_inner = discussion_panel_inner(panes.detail);
    let mut image_positions = Vec::new();
    let lines = items.get(selected).map_or_else(
        || {
            if show_loading {
                vec![Line::from(Span::styled(
                    format!("{} Loading comments…", app.spinner_frame()),
                    Style::default().fg(crate::ui::theme::yellow()),
                ))]
            } else {
                vec![Line::from(Span::styled("No comments", dim_style()))]
            }
        },
        |item| match item {
            crate::app::CommentListItem::Thread(thread) => comment_thread_detail_lines_with_images(
                thread,
                detail_inner.width as usize,
                app,
                &mut image_positions,
                0,
            ),
            crate::app::CommentListItem::PrComment(comment) => pr_comment_detail_lines_with_images(
                comment,
                detail_inner.width as usize,
                app,
                &mut image_positions,
            ),
        },
    );
    app.set_comment_detail_max_scroll(
        selected,
        discussion_detail_end(
            lines.len(),
            detail_inner.height as usize,
            app.markdown_details_popup_has_rows(),
        ),
    );
    render_discussion_detail_with_images(
        frame,
        panes.detail,
        " Discussion ",
        &lines,
        app.comment_list_scroll(),
        detail_focused,
        DetailImageRender {
            app,
            image_positions: &image_positions,
        },
    );
}

pub(super) fn comment_list_summary_line(
    item: crate::app::CommentListItem<'_>,
    selected: bool,
) -> Line<'static> {
    match item {
        crate::app::CommentListItem::Thread(thread) => {
            comment_thread_summary_line(thread, selected)
        }
        crate::app::CommentListItem::PrComment(comment) => {
            pr_comment_summary_line(comment, selected)
        }
    }
}

pub(super) fn pr_comment_type_meta(
    comment_type: &crate::types::PrCommentType,
) -> (&'static str, Color, &'static str, &'static str) {
    use crate::types::ReviewerState;
    use crate::ui::icons;

    match comment_type {
        crate::types::PrCommentType::IssueComment => (
            icons::comment_symbol(),
            crate::ui::theme::cyan(),
            "PR",
            "PR comment",
        ),
        crate::types::PrCommentType::ReviewSummary(state) => match state.as_str() {
            "APPROVED" => (
                icons::reviewer_state_symbol(ReviewerState::Approved),
                crate::ui::theme::green(),
                "Approved",
                "Review · approved",
            ),
            "CHANGES_REQUESTED" => (
                icons::reviewer_state_symbol(ReviewerState::ChangesRequested),
                crate::ui::theme::red(),
                "Changes",
                "Review · changes requested",
            ),
            "DISMISSED" => (
                icons::reviewer_state_symbol(ReviewerState::Dismissed),
                crate::ui::theme::dark_gray(),
                "Dismissed",
                "Review · dismissed",
            ),
            _ => (
                icons::reviewer_state_symbol(ReviewerState::Commented),
                crate::ui::theme::yellow(),
                "Review",
                "Review",
            ),
        },
    }
}

pub(super) fn short_commit_sha(sha: &str) -> &str {
    let end = sha.char_indices().nth(7).map_or(sha.len(), |(idx, _)| idx);
    &sha[..end]
}

pub(super) fn pr_comment_summary_line(
    comment: &crate::types::PrComment,
    selected: bool,
) -> Line<'static> {
    let marker = selection_marker(selected);
    let (icon, icon_color, kind_label, _) = pr_comment_type_meta(&comment.comment_type);
    let state = if comment.is_minimized {
        format!(" {}", crate::ui::icons::outdated_symbol())
    } else {
        String::new()
    };
    let author = author_mention(&comment.author);
    let preview = replace_emoji_shortcodes(
        comment
            .body
            .lines()
            .find(|line| !line.trim().is_empty())
            .unwrap_or("")
            .trim(),
    );
    let style = comment_thread_summary_style(selected, comment.is_minimized);
    let mut spans = vec![
        Span::raw(marker),
        Span::styled(format!("{icon} "), Style::default().fg(icon_color)),
        Span::styled(
            kind_label.to_string(),
            Style::default().add_modifier(Modifier::BOLD),
        ),
        Span::styled(state, dim_style()),
        Span::styled(" │ ", dim_style()),
        Span::styled(author, dim_style()),
    ];
    if !preview.is_empty() {
        spans.push(Span::styled(" │ ", dim_style()));
        spans.push(Span::raw(preview.into_owned()));
    } else if let Some(commit_id) = comment.commit_id.as_deref() {
        spans.push(Span::styled(" │ ", dim_style()));
        spans.push(Span::styled(
            format!("at {}", short_commit_sha(commit_id)),
            dim_style(),
        ));
    }
    Line::from(spans).style(style)
}

pub(super) fn comment_thread_icon_meta(
    thread: &crate::types::CommentThread,
) -> (&'static str, Color) {
    if thread.is_resolved || thread.is_outdated {
        (
            crate::ui::icons::comment_symbol(),
            crate::ui::theme::dark_gray(),
        )
    } else {
        (
            crate::ui::icons::unresolved_comment_symbol(),
            fg_comment_header(),
        )
    }
}

pub(super) fn comment_thread_summary_line(
    thread: &crate::types::CommentThread,
    selected: bool,
) -> Line<'static> {
    let marker = selection_marker(selected);
    let (icon, icon_color) = comment_thread_icon_meta(thread);
    let basename = thread.path.rsplit('/').next().unwrap_or(&thread.path);
    let line = thread
        .line
        .or(thread.original_line)
        .map(|line| format!(":{line}"))
        .unwrap_or_default();
    let author = thread
        .comments
        .first()
        .map(|comment| comment.author.as_str())
        .unwrap_or("?");
    let preview = thread
        .comments
        .first()
        .and_then(|comment| comment.body.lines().next())
        .unwrap_or("");
    let state = if thread.is_resolved {
        format!(
            " {}",
            crate::ui::icons::ci_symbol(crate::ui::icons::CiIconKind::Success)
        )
    } else if thread.is_outdated {
        format!(" {}", crate::ui::icons::outdated_symbol())
    } else {
        String::new()
    };
    let replies = thread.comments.len().saturating_sub(1);
    let suffix = if replies > 0 {
        format!(" +{replies}")
    } else {
        String::new()
    };
    let author = author_mention(author);
    let style = comment_thread_summary_style(selected, thread.is_resolved || thread.is_outdated);
    let mut spans = vec![
        Span::raw(marker),
        Span::styled(format!("{icon} "), Style::default().fg(icon_color)),
    ];
    spans.extend([
        Span::styled(
            format!("{basename}{line}"),
            Style::default().add_modifier(Modifier::BOLD),
        ),
        Span::styled(state, dim_style()),
        Span::styled(" │ ", dim_style()),
        Span::styled(format!("{author}{suffix}"), dim_style()),
        Span::styled(" │ ", dim_style()),
        Span::raw(preview.to_string()),
    ]);
    Line::from(spans).style(style)
}

pub(super) fn comment_thread_summary_style(selected: bool, inactive: bool) -> Style {
    if selected {
        normal_style().bg(cursor_bg()).add_modifier(Modifier::BOLD)
    } else if inactive {
        dim_style()
    } else {
        normal_style()
    }
}

pub(super) fn append_markdown_content_blocks(
    output: &mut Vec<Line<'static>>,
    image_positions: &mut Vec<ImagePlacement>,
    body: &str,
    width: usize,
    bar: &Span<'static>,
    app: &App,
    row_offset: usize,
) {
    let body_width = width.saturating_sub(bar.width()).max(1);
    for section in app.markdown_sections(body) {
        if section.text.trim().is_empty() {
            continue;
        }
        let start = output.len();
        for block in cached_markdown_to_content_blocks(
            &section.text,
            fg_markdown_body(),
            None,
            app.comments_version(),
            Some((app.syntax_set(), app.theme())),
        ) {
            match block {
                ContentBlock::Text(line) => {
                    let wrapped_lines = if is_rendered_table_line(&line) {
                        vec![line]
                    } else {
                        wrap_line(line, body_width)
                    };
                    for wrapped in wrapped_lines {
                        let mut spans = vec![bar.clone()];
                        spans.extend(wrapped.spans);
                        output.push(Line::from(spans));
                    }
                }
                ContentBlock::Table(table) => {
                    let layout = super::table_images::layout_table(&table, body_width, app);
                    let start = output.len();
                    for line in layout.lines {
                        let mut spans = vec![bar.clone()];
                        spans.extend(line.spans);
                        output.push(Line::from(spans));
                    }
                    image_positions.extend(layout.images.into_iter().map(|mut image| {
                        image.row += start;
                        image.column += bar.width();
                        image
                    }));
                }
                ContentBlock::Image { url, alt } => {
                    app.request_image_fetch(&url);
                    let picker = app.image_picker_ref();
                    let mut cache = app.image_cache().borrow_mut();
                    let (is_loaded, is_video, slot_rows, placeholder) = match cache.get_mut(&url) {
                        Some(state) if matches!(&*state, ImageState::Loaded(_)) => {
                            app.protect_image_for_frame(&url);
                            let slot_rows = image_slot_rows_for_state(
                                Some(state),
                                u16::try_from(width).unwrap_or(u16::MAX),
                                picker,
                            );
                            (true, false, slot_rows, String::new())
                        }
                        Some(state) => {
                            let is_video = matches!(&*state, ImageState::Video);
                            let slot_rows = image_slot_rows(Some(&*state));
                            let placeholder = match &*state {
                                ImageState::Loading { .. } => {
                                    format!(
                                        "{}{}",
                                        crate::ui::icons::image_marker(),
                                        if alt.is_empty() { "image" } else { &alt }
                                    )
                                }
                                ImageState::Loaded(_) => String::new(),
                                ImageState::Video => {
                                    let label = if alt.is_empty() { "video" } else { &alt };
                                    format!("{}{label}", crate::ui::icons::video_marker())
                                }
                                ImageState::Failed { .. } => {
                                    format!(
                                        "{}[{}]",
                                        crate::ui::icons::image_marker(),
                                        if alt.is_empty() { "image" } else { &alt }
                                    )
                                }
                            };
                            (false, is_video, slot_rows, placeholder)
                        }
                        None => (
                            false,
                            false,
                            1,
                            format!("{}{alt}", crate::ui::icons::image_marker()),
                        ),
                    };
                    drop(cache);
                    if is_video {
                        append_popup_media_lines(output, bar, &url, &placeholder, VIDEO_HEIGHT);
                    } else {
                        let start = output.len();
                        for row in 0..slot_rows {
                            output.push(if row == 0 && !is_loaded {
                                Line::from(Span::styled(
                                    placeholder.clone(),
                                    Style::default().fg(crate::ui::theme::dark_gray()),
                                ))
                            } else {
                                Line::from("")
                            });
                        }
                        if is_loaded {
                            image_positions.push(ImagePlacement {
                                row: start,
                                column: 0,
                                width,
                                height: slot_rows,
                                url,
                            });
                        }
                    }
                }
                ContentBlock::Video { url, alt } => {
                    let label = if alt.is_empty() { "video" } else { &alt };
                    append_popup_media_lines(
                        output,
                        bar,
                        &url,
                        &format!("{}{label}", crate::ui::icons::video_marker()),
                        VIDEO_HEIGHT,
                    );
                }
                ContentBlock::CodeSnippet {
                    url,
                    path,
                    start_line,
                    end_line,
                } => {
                    app.request_snippet_fetch(&url);
                    let line_label = end_line.map_or_else(
                        || format!("L{start_line}"),
                        |end| format!("L{start_line}-L{end}"),
                    );
                    let border_style =
                        Style::default().fg(crate::ui::theme::code_block_border_fg());
                    output.push(Line::from(vec![
                        bar.clone(),
                        Span::styled(format!("╭─ {path}#{line_label}"), border_style),
                    ]));
                    let cache = app.snippet_cache().borrow();
                    match cache.peek(&url) {
                        Some(crate::app::SnippetState::Loading) => output.push(Line::from(vec![
                            bar.clone(),
                            Span::styled("│", border_style),
                        ])),
                        Some(crate::app::SnippetState::Loaded(snippet_lines)) => {
                            for line in highlight_code_snippet_lines(
                                &path,
                                snippet_lines,
                                start_line,
                                end_line,
                                app.syntax_set(),
                                app.theme(),
                            ) {
                                for wrapped in wrap_line(line, body_width) {
                                    let mut spans = vec![bar.clone()];
                                    spans.extend(wrapped.spans);
                                    output.push(Line::from(spans));
                                }
                            }
                        }
                        Some(crate::app::SnippetState::Failed) => output.push(Line::from(vec![
                            bar.clone(),
                            Span::styled(
                                "│ (failed to load)",
                                Style::default().fg(crate::ui::theme::dark_gray()),
                            ),
                        ])),
                        None => output.push(Line::from(vec![
                            bar.clone(),
                            Span::styled("│ …", border_style),
                        ])),
                    }
                    drop(cache);
                    output.push(Line::from(vec![
                        bar.clone(),
                        Span::styled("╰───", border_style),
                    ]));
                }
                ContentBlock::Suggestion { lines } => {
                    let suggestion_bg = bg_added();
                    output.push(Line::from(vec![
                        bar.clone(),
                        Span::styled(
                            format!("  {}", crate::ui::icons::suggestion_marker()),
                            Style::default().fg(crate::ui::theme::green()),
                        ),
                        Span::styled(
                            "Suggestion",
                            Style::default()
                                .fg(crate::ui::theme::green())
                                .add_modifier(Modifier::BOLD),
                        ),
                    ]));
                    if lines.is_empty() {
                        output.push(Line::from(vec![
                            bar.clone(),
                            Span::styled(
                                "  ▎",
                                Style::default()
                                    .fg(crate::ui::theme::green())
                                    .bg(suggestion_bg),
                            ),
                        ]));
                    } else {
                        for line in lines {
                            output.push(Line::from(vec![
                                bar.clone(),
                                Span::styled(
                                    "  ▎",
                                    Style::default()
                                        .fg(crate::ui::theme::green())
                                        .bg(suggestion_bg),
                                ),
                                Span::styled(
                                    format!("+ {line}"),
                                    Style::default()
                                        .fg(crate::ui::theme::palette().suggestion_fg)
                                        .bg(suggestion_bg),
                                ),
                            ]));
                        }
                    }
                }
            }
        }
        if let Some(key) = section.toggle {
            app.register_markdown_details_popup_rows(
                row_offset + start..row_offset + output.len(),
                key,
            );
        }
    }
}

pub(super) fn append_popup_media_lines(
    output: &mut Vec<Line<'static>>,
    bar: &Span<'static>,
    url: &str,
    label: &str,
    height: u16,
) {
    let media_lines = [
        label.to_string(),
        format!("   {url}"),
        "   Enter: open".to_string(),
        String::new(),
    ];
    for (index, text) in media_lines.into_iter().enumerate() {
        let mut spans = vec![bar.clone()];
        if !text.is_empty() {
            spans.push(Span::styled(
                text,
                Style::default().fg(crate::ui::theme::palette().media_link_fg),
            ));
        }
        output.push(Line::from(spans));
        if index + 1 >= height as usize {
            break;
        }
    }
}

#[cfg(test)]
pub(super) fn comment_thread_detail_lines(
    thread: &crate::types::CommentThread,
    width: usize,
    app: &App,
) -> Vec<Line<'static>> {
    let mut image_positions = Vec::new();
    comment_thread_detail_lines_with_images(thread, width, app, &mut image_positions, 0)
}

pub(super) fn comment_thread_detail_lines_with_images(
    thread: &crate::types::CommentThread,
    width: usize,
    app: &App,
    image_positions: &mut Vec<ImagePlacement>,
    row_offset: usize,
) -> Vec<Line<'static>> {
    use crate::types::{DiffLine as DL, format_datetime};

    let line = thread
        .line
        .or(thread.original_line)
        .map(|line| format!(":{line}"))
        .unwrap_or_default();
    let state = if thread.is_resolved {
        "  [resolved]"
    } else if thread.is_outdated {
        "  [outdated]"
    } else {
        ""
    };
    let (icon, icon_color) = comment_thread_icon_meta(thread);
    let icon_span = Span::styled(format!("{icon} "), Style::default().fg(icon_color));
    let path_width = width
        .saturating_sub(icon_span.width())
        .saturating_sub(state.len());
    let mut lines = vec![Line::from(vec![
        icon_span,
        Span::styled(
            truncate_str(&format!("{}{line}", thread.path), path_width),
            Style::default()
                .fg(crate::ui::theme::cyan())
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(state, dim_style()),
    ])];

    let snippet = extract_code_context(thread, app.diff_files(), 1);
    if !snippet.is_empty() {
        let syntax = find_syntax(&thread.path, app.syntax_set());
        let quote_bar = Span::styled("▎", Style::default().fg(fg_code_quote_bar()));
        for (diff_line, line_label) in snippet {
            let mut spans = vec![quote_bar.clone()];
            match diff_line {
                DL::Context(content) => {
                    spans.push(Span::styled(
                        format!("{line_label}  "),
                        Style::default().fg(fg_line_number()).bg(bg_context()),
                    ));
                    spans.extend(highlight_context(&content, syntax, app));
                }
                DL::Added(content) => {
                    spans.push(Span::styled(
                        format!("{line_label} +"),
                        Style::default()
                            .fg(crate::ui::theme::green())
                            .bg(bg_added()),
                    ));
                    spans.extend(highlight_content(&content, syntax, app, Some(bg_added())));
                }
                DL::Removed(content) => {
                    spans.push(Span::styled(
                        format!("{line_label} -"),
                        Style::default()
                            .fg(crate::ui::theme::red())
                            .bg(bg_removed()),
                    ));
                    spans.extend(highlight_content(&content, syntax, app, Some(bg_removed())));
                }
                DL::Header(content) => spans.push(Span::styled(content, dim_style())),
            }
            lines.push(Line::from(spans));
        }
        lines.push(Line::from(""));
    }

    let bar = Span::styled("│ ", Style::default().fg(fg_comment_bar()));
    for (index, comment) in thread.comments.iter().enumerate() {
        if index > 0 {
            lines.push(Line::from(""));
        }
        lines.push(card_header(
            comment.author.trim_start_matches('@'),
            &format_datetime(&comment.created_at),
            width,
        ));
        if comment.body.trim().is_empty() {
            lines.push(Line::from(vec![
                bar.clone(),
                Span::styled("(empty)", dim_style()),
            ]));
        } else {
            append_markdown_content_blocks(
                &mut lines,
                image_positions,
                &comment.body,
                width,
                &bar,
                app,
                row_offset,
            );
        }
        if let Some(reactions) = format_reactions(&comment.reactions) {
            lines.push(reactions);
        }
    }
    lines
}

#[cfg(test)]
pub(super) fn pr_comment_detail_lines(
    comment: &crate::types::PrComment,
    width: usize,
    app: &App,
) -> Vec<Line<'static>> {
    let mut image_positions = Vec::new();
    pr_comment_detail_lines_with_images(comment, width, app, &mut image_positions)
}

pub(super) fn pr_comment_detail_lines_with_images(
    comment: &crate::types::PrComment,
    width: usize,
    app: &App,
    image_positions: &mut Vec<ImagePlacement>,
) -> Vec<Line<'static>> {
    use crate::types::format_datetime;

    let (icon, icon_color, _, detail_label) = pr_comment_type_meta(&comment.comment_type);
    let state = if comment.is_minimized {
        "  [minimized]"
    } else {
        ""
    };
    let mut header_spans = vec![
        Span::styled(format!("{icon} "), Style::default().fg(icon_color)),
        Span::styled(
            detail_label.to_string(),
            Style::default().fg(icon_color).add_modifier(Modifier::BOLD),
        ),
    ];
    if let Some(commit_id) = comment.commit_id.as_deref() {
        header_spans.push(Span::styled(
            format!("  at {}", short_commit_sha(commit_id)),
            dim_style(),
        ));
    }
    if !state.is_empty() {
        header_spans.push(Span::styled(state, dim_style()));
    }
    let mut lines = vec![
        Line::from(header_spans),
        card_header(
            comment.author.trim_start_matches('@'),
            &format_datetime(&comment.created_at),
            width,
        ),
    ];

    let bar = Span::styled("│ ", Style::default().fg(fg_comment_bar()));
    if comment.body.trim().is_empty() {
        lines.push(Line::from(vec![
            bar.clone(),
            Span::styled("(no body)", dim_style()),
        ]));
    } else {
        append_markdown_content_blocks(
            &mut lines,
            image_positions,
            &comment.body,
            width,
            &bar,
            app,
            0,
        );
    }

    if let Some(reactions) = format_reactions(&comment.reactions) {
        lines.push(reactions);
    }

    if matches!(
        comment.comment_type,
        crate::types::PrCommentType::ReviewSummary(_)
    ) && let Some(review_id) = comment.review_id
    {
        let thread_count = app.inline_thread_count_for_review(review_id);
        if thread_count > 0 {
            lines.push(Line::from(""));
            lines.push(Line::from(vec![
                bar,
                Span::styled(
                    format!(
                        "{thread_count} inline thread{}",
                        if thread_count == 1 { "" } else { "s" }
                    ),
                    dim_style(),
                ),
            ]));
        }
    }

    lines
}

#[cfg(test)]
pub(super) fn comment_list_popup_help_line(resolved_hidden: bool) -> String {
    comment_list_popup_help_line_for_width(u16::MAX, resolved_hidden, true)
}

pub(super) fn comment_list_popup_help_line_for_width(
    popup_w: u16,
    resolved_hidden: bool,
    selected_is_thread: bool,
) -> String {
    let mut full = vec![
        ("j/k", "move"),
        ("Tab", "pane"),
        ("f", "filter"),
        ("s/S", "sort"),
    ];
    if selected_is_thread {
        full.push(("Enter", "jump"));
    }
    full.push(("y", "copy"));
    if resolved_hidden {
        full.push(("z", "show resolved"));
    }
    full.push(("Esc", "close"));

    let mut compact = vec![
        ("j/k", "move"),
        ("Tab", "pane"),
        ("f", "filter"),
        ("s/S", "sort"),
    ];
    if selected_is_thread {
        compact.push(("Enter", "jump"));
    }
    compact.push(("Esc", "close"));

    fit_popup_help(
        popup_w,
        &[
            &full,
            &compact,
            &[
                ("j/k", "move"),
                ("f", "filter"),
                ("s/S", "sort"),
                ("Esc", "close"),
            ],
            &[("j/k", "move"), ("Esc", "close")],
        ],
    )
}
