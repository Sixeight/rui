use super::*;

/// Count how many display lines a set of CI annotations will occupy.
/// Each annotation takes 1 line.
#[cfg(test)]
pub(super) fn ci_annotation_item_count(annotations: &[crate::pipeline::ci::CiAnnotation]) -> usize {
    annotations.len()
}

/// Render a single CI annotation item as a ListItem.
pub(super) fn ci_annotation_item(ann: &crate::pipeline::ci::CiAnnotation) -> ListItem<'static> {
    let prefix = crate::ui::icons::ci_annotation_symbol(&ann.level);
    let color = match ann.level {
        AnnotationLevel::Failure => crate::ui::theme::red(),
        AnnotationLevel::Warning => crate::ui::theme::yellow(),
        AnnotationLevel::Notice => crate::ui::theme::blue(),
    };
    let display_msg = if ann.title.is_empty() {
        ann.message.clone()
    } else {
        ann.title.clone()
    };
    let line = Line::from(vec![
        Span::styled("  \u{2502} ", Style::default().fg(color)),
        Span::styled(format!("{prefix} "), Style::default().fg(color)),
        Span::styled(
            format!("[{}] ", ann.check_name),
            Style::default().fg(color).add_modifier(Modifier::BOLD),
        ),
        Span::styled(display_msg, Style::default().fg(color)),
    ]);
    ListItem::new(line)
}

pub(in super::super) fn comment_items(
    thread: &CommentThread,
    comments_version: usize,
    syntax_ctx: Option<(&SyntaxSet, &Theme)>,
    wrap_width: usize,
) -> Vec<ListItem<'static>> {
    let card_bg = Style::default().bg(bg_comment_card());
    let bar = Span::styled("│ ", Style::default().fg(fg_comment_bar()));
    let mut items = Vec::new();

    // Top border
    items.push(
        ListItem::new(Line::from(Span::styled(
            "╭───",
            Style::default().fg(fg_comment_border()),
        )))
        .style(card_bg),
    );

    for (ci, comment) in thread.comments.iter().enumerate() {
        if ci > 0 {
            // Blank separator between comments
            items.push(ListItem::new(Line::from(bar.clone())).style(card_bg));
        }
        let indent = if ci > 0 { "  " } else { "" };
        let header = Line::from(vec![
            bar.clone(),
            Span::styled(
                format!("{indent}@{}", comment.author),
                Style::default()
                    .fg(fg_comment_header())
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!("  {}", format_datetime(&comment.created_at)),
                Style::default().fg(crate::ui::theme::dark_gray()),
            ),
        ]);
        items.push(ListItem::new(header).style(card_bg));
        let body_bar = if ci > 0 {
            Span::styled("│   ", Style::default().fg(fg_comment_bar()))
        } else {
            bar.clone()
        };
        let bar_width = if ci > 0 { 4 } else { 2 };
        let body_width = wrap_width.saturating_sub(bar_width);
        for md_line in cached_markdown_to_lines(
            &comment.body,
            fg_comment_body(),
            Some(bg_comment_card()),
            comments_version,
            syntax_ctx,
        ) {
            for wrapped in wrap_line(md_line, body_width) {
                let mut spans = vec![body_bar.clone()];
                spans.extend(wrapped.spans);
                items.push(ListItem::new(Line::from(spans)).style(card_bg));
            }
        }
        if let Some(reactions) = reaction_summary_spans(&comment.reactions) {
            items.push(
                ListItem::new(Line::from(vec![body_bar.clone(), Span::raw(" ")])).style(card_bg),
            );
            items.push(ListItem::new(Line::from(reactions)).style(card_bg));
        }
    }

    // Bottom border
    items.push(
        ListItem::new(Line::from(Span::styled(
            "╰───",
            Style::default().fg(fg_comment_border()),
        )))
        .style(card_bg),
    );

    items
}

pub(super) fn comment_thread_targets(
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
        None,
    )
}

#[cfg(test)]
pub(super) fn comment_reaction_targets(
    thread: &CommentThread,
    comments_version: usize,
    syntax_ctx: Option<(&SyntaxSet, &Theme)>,
    wrap_width: usize,
) -> Vec<Option<crate::types::ReactionTarget>> {
    comment_thread_targets(thread, comments_version, syntax_ctx, wrap_width).1
}

#[cfg(test)]
pub(super) fn comment_reply_targets(
    thread: &CommentThread,
    comments_version: usize,
    syntax_ctx: Option<(&SyntaxSet, &Theme)>,
    wrap_width: usize,
) -> Vec<CommentTarget> {
    comment_thread_targets(thread, comments_version, syntax_ctx, wrap_width).0
}

pub(super) fn pending_comment_row_count(
    comment: &PendingReviewComment,
    comments_version: usize,
    syntax_ctx: Option<(&SyntaxSet, &Theme)>,
    wrap_width: usize,
) -> usize {
    let body_width = wrap_width.saturating_sub(2);
    let body_lines: usize = cached_markdown_to_lines(
        &comment.body,
        fg_pending_body(),
        Some(bg_pending()),
        comments_version,
        syntax_ctx,
    )
    .into_iter()
    .map(|md_line| wrap_line(md_line, body_width).len())
    .sum();
    3 + body_lines
}

pub(in super::super) fn pending_comment_items(
    comment: &PendingReviewComment,
    comments_version: usize,
    syntax_ctx: Option<(&SyntaxSet, &Theme)>,
    wrap_width: usize,
) -> Vec<ListItem<'static>> {
    let item_style = Style::default().bg(bg_pending());
    let mut items = Vec::new();

    items.push(
        ListItem::new(Line::from(Span::styled(
            "╭── pending",
            Style::default().fg(fg_pending_border()),
        )))
        .style(item_style),
    );

    let header = Line::from(vec![
        Span::styled("│ ", Style::default().fg(fg_pending_bar())),
        Span::styled(
            format!(
                "{} You (pending)",
                crate::ui::icons::pending_comment_symbol()
            ),
            Style::default()
                .fg(fg_pending_header())
                .add_modifier(Modifier::BOLD),
        ),
    ]);
    items.push(ListItem::new(header).style(item_style));

    let bar = Span::styled("│ ", Style::default().fg(fg_pending_bar()));
    let body_width = wrap_width.saturating_sub(2);
    for md_line in cached_markdown_to_lines(
        &comment.body,
        fg_pending_body(),
        Some(bg_pending()),
        comments_version,
        syntax_ctx,
    ) {
        for wrapped in wrap_line(md_line, body_width) {
            let mut spans = vec![bar.clone()];
            spans.extend(wrapped.spans);
            items.push(ListItem::new(Line::from(spans)).style(item_style));
        }
    }

    items.push(
        ListItem::new(Line::from(Span::styled(
            "╰─────",
            Style::default().fg(fg_pending_border()),
        )))
        .style(item_style),
    );

    items
}
