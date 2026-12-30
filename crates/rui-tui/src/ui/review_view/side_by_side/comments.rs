use super::*;

pub(super) fn comment_side_rows(
    thread: &CommentThread,
    comments_version: usize,
    syntax_ctx: Option<(&SyntaxSet, &Theme)>,
    wrap_width: usize,
) -> Vec<SideBySideRow> {
    let mut rows = Vec::new();
    let card_bg = bg_comment_card();
    let border_style = Style::default().fg(fg_comment_border()).bg(card_bg);
    let bar_style = Style::default().fg(fg_comment_bar()).bg(card_bg);
    let on_right = thread.side == "RIGHT";

    let make_row = |content: SideCell, empty: SideCell| -> SideBySideRow {
        if on_right {
            SideBySideRow {
                left: empty,
                right: content,
                left_line_no: None,
                right_line_no: None,
                left_diff_idx: None,
                right_diff_idx: None,
                left_importance: LineImportance::High,
                right_importance: LineImportance::High,
                left_reformat_significant: false,
                right_reformat_significant: false,
                wrap_offset: 0,
            }
        } else {
            SideBySideRow {
                left: content,
                right: empty,
                left_line_no: None,
                right_line_no: None,
                left_diff_idx: None,
                right_diff_idx: None,
                left_importance: LineImportance::High,
                right_importance: LineImportance::High,
                left_reformat_significant: false,
                right_reformat_significant: false,
                wrap_offset: 0,
            }
        }
    };

    let empty_cell = || SideCell::CommentLine(Line::default(), None);
    let card_cell = |line: Line<'static>| SideCell::CommentLine(line, Some(card_bg));
    let styled_cell = |text: String, style: Style| card_cell(Line::from(Span::styled(text, style)));

    // Top border
    rows.push(make_row(
        styled_cell("╭───".to_string(), border_style),
        empty_cell(),
    ));

    for (ci, comment) in thread.comments.iter().enumerate() {
        if ci > 0 {
            rows.push(make_row(
                styled_cell("│ ".to_string(), bar_style),
                empty_cell(),
            ));
        }
        let indent = if ci > 0 { "  " } else { "" };
        let header = Line::from(vec![
            Span::styled("│ ", bar_style),
            Span::styled(
                format!("{indent}@{}", comment.author),
                Style::default()
                    .fg(fg_comment_header())
                    .bg(card_bg)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!("  {}", format_datetime(&comment.created_at)),
                Style::default()
                    .fg(crate::ui::theme::dark_gray())
                    .bg(card_bg),
            ),
        ]);
        rows.push(make_row(card_cell(header), empty_cell()));
        let bar_prefix = if ci > 0 { "│   " } else { "│ " };
        let bar_width = if ci > 0 { 4 } else { 2 };
        let body_width = wrap_width.saturating_sub(bar_width);
        for md_line in cached_markdown_to_lines(
            &comment.body,
            fg_comment_body(),
            Some(card_bg),
            comments_version,
            syntax_ctx,
        ) {
            for wrapped in wrap_line(md_line, body_width) {
                let mut spans = vec![Span::styled(bar_prefix, bar_style)];
                spans.extend(wrapped.spans);
                rows.push(make_row(card_cell(Line::from(spans)), empty_cell()));
            }
        }
        if let Some(reactions) = reaction_summary_spans(&comment.reactions) {
            rows.push(make_row(
                styled_cell(format!("{bar_prefix} "), bar_style),
                empty_cell(),
            ));
            rows.push(make_row(card_cell(Line::from(reactions)), empty_cell()));
        }
    }

    // Bottom border
    rows.push(make_row(
        styled_cell("╰───".to_string(), border_style),
        empty_cell(),
    ));

    rows
}

pub(super) fn comment_side_thread_targets(
    thread: &CommentThread,
    comments_version: usize,
    syntax_ctx: Option<(&SyntaxSet, &Theme)>,
    wrap_width: usize,
) -> (
    Vec<CommentTarget>,
    Vec<Option<crate::types::ReactionTarget>>,
) {
    super::diff_shared::comment_thread_targets(
        thread,
        comments_version,
        syntax_ctx,
        wrap_width,
        Some(bg_comment_card()),
    )
}

#[cfg(test)]
pub(super) fn comment_side_reaction_targets(
    thread: &CommentThread,
    comments_version: usize,
    syntax_ctx: Option<(&SyntaxSet, &Theme)>,
    wrap_width: usize,
) -> Vec<Option<crate::types::ReactionTarget>> {
    comment_side_thread_targets(thread, comments_version, syntax_ctx, wrap_width).1
}

#[cfg(test)]
pub(super) fn comment_side_reply_targets(
    thread: &CommentThread,
    comments_version: usize,
    syntax_ctx: Option<(&SyntaxSet, &Theme)>,
    wrap_width: usize,
) -> Vec<CommentTarget> {
    comment_side_thread_targets(thread, comments_version, syntax_ctx, wrap_width).0
}

pub(super) fn pending_comment_side_rows(
    comment: &PendingReviewComment,
    comments_version: usize,
    syntax_ctx: Option<(&SyntaxSet, &Theme)>,
    wrap_width: usize,
) -> Vec<SideBySideRow> {
    let mut rows = Vec::new();
    let pending_bg = bg_pending();
    let border_style = Style::default().fg(fg_pending_border()).bg(pending_bg);
    let bar_style = Style::default().fg(fg_pending_bar()).bg(pending_bg);
    let on_right = comment.side == "RIGHT";

    let make_row = |content: SideCell, empty: SideCell| -> SideBySideRow {
        if on_right {
            SideBySideRow {
                left: empty,
                right: content,
                left_line_no: None,
                right_line_no: None,
                left_diff_idx: None,
                right_diff_idx: None,
                left_importance: LineImportance::High,
                right_importance: LineImportance::High,
                left_reformat_significant: false,
                right_reformat_significant: false,
                wrap_offset: 0,
            }
        } else {
            SideBySideRow {
                left: content,
                right: empty,
                left_line_no: None,
                right_line_no: None,
                left_diff_idx: None,
                right_diff_idx: None,
                left_importance: LineImportance::High,
                right_importance: LineImportance::High,
                left_reformat_significant: false,
                right_reformat_significant: false,
                wrap_offset: 0,
            }
        }
    };

    let empty_cell = || SideCell::CommentLine(Line::default(), None);
    let pending_cell = |line: Line<'static>| SideCell::CommentLine(line, Some(pending_bg));
    let styled_cell =
        |text: String, style: Style| pending_cell(Line::from(Span::styled(text, style)));

    rows.push(make_row(
        styled_cell("╭── pending".to_string(), border_style),
        empty_cell(),
    ));

    let header = Line::from(vec![
        Span::styled("│ ", bar_style),
        Span::styled(
            format!(
                "{} You (pending)",
                crate::ui::icons::pending_comment_symbol()
            ),
            Style::default()
                .fg(fg_pending_header())
                .bg(pending_bg)
                .add_modifier(Modifier::BOLD),
        ),
    ]);
    rows.push(make_row(pending_cell(header), empty_cell()));

    let body_width = wrap_width.saturating_sub(2);
    for md_line in cached_markdown_to_lines(
        &comment.body,
        fg_pending_body(),
        Some(pending_bg),
        comments_version,
        syntax_ctx,
    ) {
        for wrapped in wrap_line(md_line, body_width) {
            let mut spans = vec![Span::styled("│ ", bar_style)];
            spans.extend(wrapped.spans);
            rows.push(make_row(pending_cell(Line::from(spans)), empty_cell()));
        }
    }

    rows.push(make_row(
        styled_cell("╰─────".to_string(), border_style),
        empty_cell(),
    ));

    rows
}

pub(super) fn side_comment_row_count(
    thread: &CommentThread,
    comments_version: usize,
    wrap_width: usize,
) -> usize {
    comment_side_rows(thread, comments_version, None, wrap_width).len()
}

pub(super) fn side_pending_row_count(
    comment: &PendingReviewComment,
    comments_version: usize,
    wrap_width: usize,
) -> usize {
    pending_comment_side_rows(comment, comments_version, None, wrap_width).len()
}
