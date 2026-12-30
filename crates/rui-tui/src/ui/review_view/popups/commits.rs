use super::*;

pub(in super::super) fn draw_commit_selector(frame: &mut Frame, app: &App) {
    let commits = app.pr_commits();
    let has_last_review = app.last_review_sha().is_some();
    let local_extra = usize::from(app.local_mode());
    let extra = if has_last_review { 1 } else { 0 };
    let total_items = commits.len() + 1 + extra + local_extra;
    let area = app.content_area(frame.area());

    let popup_w = (area.width * 80 / 100)
        .max(44)
        .min(area.width.saturating_sub(4));
    let popup_h = (total_items as u16 + 2)
        .min(area.height.saturating_sub(4))
        .max(4);
    let help = popup_help(&[
        ("j/k", "move"),
        ("Enter", "select"),
        ("y", "copy"),
        ("Esc", "close"),
    ]);
    let (popup_area, inner) = render_popup_shell_with_area(
        frame,
        area,
        popup_w,
        popup_h,
        " Commits ",
        &help,
        PopupAccent::Info,
    );

    let selected = app.commit_selector_index();
    let max_w = inner.width.saturating_sub(2) as usize;
    let accent = PopupAccent::Info;

    let mut items: Vec<ListItem> = Vec::new();

    // "All commits" entry
    let is_sel = selected == 0;
    let marker = selection_marker(is_sel);
    let all_name = if app.local_mode() {
        "All changes"
    } else {
        "All commits"
    };
    let all_label = match app.commit_range() {
        CommitRange::All => format!("{marker}{all_name} (current)"),
        _ => format!("{marker}{all_name}"),
    };
    let style = if is_sel {
        selected_style(accent)
    } else {
        Style::default().fg(crate::ui::theme::white())
    };
    items.push(ListItem::new(Line::from(Span::styled(all_label, style))));

    if app.local_mode() {
        let is_sel = selected == 1;
        let marker = selection_marker(is_sel);
        let suffix = if matches!(app.commit_range(), CommitRange::Uncommitted) {
            " (current)"
        } else {
            ""
        };
        let style = if is_sel {
            selected_style(accent)
        } else {
            Style::default().fg(accent.color())
        };
        items.push(ListItem::new(Line::from(Span::styled(
            format!("{marker}Uncommitted changes{suffix}"),
            style,
        ))));
    }

    // "Since my last review" entry
    if has_last_review {
        let row = 1 + local_extra;
        let is_sel = selected == row;
        let marker = selection_marker(is_sel);
        let is_current = matches!(app.commit_range(), CommitRange::SinceLastReview(_));
        let suffix = if is_current { " (current)" } else { "" };
        let label = format!("{marker}Since my last review{suffix}");
        let style = if is_sel {
            selected_style(accent)
        } else {
            Style::default().fg(accent.color())
        };
        items.push(ListItem::new(Line::from(Span::styled(label, style))));
    }

    // Each commit
    for (i, commit) in commits.iter().enumerate() {
        let is_sel = selected == i + 1 + extra + local_extra;
        let marker = selection_marker(is_sel);
        let is_current = matches!(app.commit_range(), CommitRange::Single(ci) if *ci == i);
        let suffix = if is_current { " (current)" } else { "" };
        let style = if is_sel {
            selected_style(accent)
        } else {
            Style::default().fg(crate::ui::theme::white())
        };
        let dim = if is_sel {
            selected_style(accent)
        } else {
            dim_style()
        };
        let reviews = app.reviews_for_commit(&commit.sha);
        items.push(ListItem::new(commit_selector_line(
            commit, marker, suffix, &reviews, max_w, style, dim, is_sel,
        )));
    }

    let total = items.len();
    let visible_height = inner.height as usize;
    let scroll = selection_scroll_offset(app.popup_list_scroll(), selected, total, visible_height);
    app.set_popup_list_scroll(scroll);
    app.set_popup_list_rows(visible_height);
    let visible_items: Vec<ListItem> = items
        .into_iter()
        .enumerate()
        .skip(scroll)
        .take(visible_height)
        .map(|(idx, item)| {
            if idx == selected {
                item.style(Style::default().bg(crate::ui::theme::selected_row_bg()))
            } else {
                item
            }
        })
        .collect();
    let list = List::new(visible_items);
    frame.render_widget(list, inner);
    crate::ui::scrollbar::render_border_scrollbar(
        frame,
        popup_area,
        total,
        visible_height,
        scroll,
        true,
    );
}

pub(super) fn commit_review_badge_style(
    state: crate::types::ReviewerState,
    selected: bool,
) -> Style {
    use crate::types::ReviewerState;
    let base = match state {
        ReviewerState::Approved => Style::default().fg(crate::ui::theme::green()),
        ReviewerState::ChangesRequested => Style::default().fg(crate::ui::theme::red()),
        ReviewerState::Dismissed | ReviewerState::Pending => dim_style(),
        ReviewerState::Commented => Style::default().fg(crate::ui::theme::yellow()),
    };
    if selected && !matches!(state, ReviewerState::Dismissed) {
        base.add_modifier(Modifier::BOLD)
    } else {
        base
    }
}

pub(super) fn commit_review_badge_spans(
    reviews: &[crate::app::CommitReviewBadge],
    budget: usize,
    selected: bool,
) -> (Vec<Span<'static>>, usize) {
    if reviews.is_empty() || budget == 0 {
        return (Vec::new(), 0);
    }

    let mut spans = Vec::new();
    let mut used = 0usize;
    for (idx, badge) in reviews.iter().enumerate() {
        let symbol = crate::ui::icons::reviewer_state_symbol(badge.state);
        let author = badge.author.trim_start_matches('@');
        let text = format!("  {symbol} @{author}");
        let width = super::helpers::display_width(&text);
        if used + width <= budget {
            spans.push(Span::styled(
                text,
                commit_review_badge_style(badge.state, selected),
            ));
            used += width;
        } else {
            let remaining = reviews.len() - idx;
            let overflow = if spans.is_empty() {
                format!("  +{remaining}")
            } else {
                format!(" +{remaining}")
            };
            let overflow_w = super::helpers::display_width(&overflow);
            if used + overflow_w <= budget {
                spans.push(Span::styled(overflow, dim_style()));
                used += overflow_w;
            }
            break;
        }
    }
    (spans, used)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn commit_selector_line(
    commit: &crate::types::PrCommit,
    marker: &str,
    suffix: &str,
    reviews: &[crate::app::CommitReviewBadge],
    max_w: usize,
    style: Style,
    dim: Style,
    selected: bool,
) -> Line<'static> {
    let datetime = crate::types::format_datetime(&commit.committed_at);
    let prefix_len = super::helpers::display_width(marker)
        + super::helpers::display_width(&commit.short_sha)
        + 1
        + super::helpers::display_width(&datetime)
        + 2;
    let suffix_len = super::helpers::display_width(suffix);
    let author_budget = max_w.saturating_sub(prefix_len + suffix_len + 2).min(20);
    let author = if author_budget == 0 {
        String::new()
    } else {
        truncate_str(&commit.author, author_budget)
    };
    let author_segment = if author.is_empty() {
        String::new()
    } else {
        format!("{author}  ")
    };
    let author_len = super::helpers::display_width(&author_segment);
    let remaining = max_w.saturating_sub(prefix_len + author_len + suffix_len);
    let msg_full_len = super::helpers::display_width(&commit.message_headline);
    let min_msg_keep = msg_full_len.min(16).min(remaining / 2);
    let badge_budget = remaining.saturating_sub(min_msg_keep);
    let (badge_spans, badges_len) = commit_review_badge_spans(reviews, badge_budget, selected);
    let msg_budget = remaining.saturating_sub(badges_len);
    let msg = if msg_budget == 0 {
        String::new()
    } else {
        truncate_str(&commit.message_headline, msg_budget)
    };
    let mut spans = vec![
        Span::styled(format!("{marker}{} ", commit.short_sha), style),
        Span::styled(format!("{datetime}  "), dim),
        Span::styled(author_segment, dim),
        Span::styled(msg, style),
    ];
    spans.extend(badge_spans);
    if !suffix.is_empty() {
        spans.push(Span::styled(suffix.to_string(), style));
    }
    Line::from(spans)
}

pub(in super::super) fn draw_line_commit_popup(frame: &mut Frame, app: &App) {
    let Some(commit) = app.line_commit() else {
        return;
    };

    let area = app.content_area(frame.area());
    let popup_w = (area.width * 70 / 100)
        .max(48)
        .min(area.width.saturating_sub(4));
    let popup_h = 7u16.min(area.height.saturating_sub(4)).max(5);
    let help = popup_help(&[("Enter", "show diff"), ("y", "copy"), ("Esc", "close")]);
    let inner = render_popup_shell(
        frame,
        area,
        popup_w,
        popup_h,
        " Line Commit ",
        &help,
        PopupAccent::Info,
    );

    let datetime = crate::types::format_datetime(&commit.committed_at);
    let max_w = inner.width.saturating_sub(2) as usize;
    let msg = truncate_str(&commit.message_headline, max_w);
    let author = truncate_str(&commit.author, max_w.saturating_sub(10));

    let lines = vec![
        Line::from(vec![
            Span::styled(
                format!("{}  ", commit.short_sha),
                Style::default()
                    .fg(PopupAccent::Info.color())
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(datetime, dim_style()),
        ]),
        Line::from(Span::styled(
            format!("author  {author}"),
            Style::default().fg(crate::ui::theme::white()),
        )),
        Line::from(""),
        Line::from(Span::styled(
            msg,
            Style::default().fg(crate::ui::theme::white()),
        )),
    ];
    frame.render_widget(Paragraph::new(Text::from(lines)), inner);
}
