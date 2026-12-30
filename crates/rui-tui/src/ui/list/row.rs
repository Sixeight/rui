use super::*;

/// Compact rows spend one column on mark/selection/connector, one on the
/// action mark, plus one gap.
pub(super) const COMPACT_MARKER_WIDTH: usize = 3;

pub(super) fn compact_prefix_width(repo: usize) -> usize {
    COMPACT_MARKER_WIDTH + if repo > 0 { repo + 1 } else { 0 }
}

/// The one thing the row asks of the viewer, if any: a reply or a fix on their
/// own PR, a merge, a review they can unblock, or a review someone requested
/// from them.
pub(super) fn compact_action_mark(pr: &crate::types::PullRequest, is_muted: bool) -> Span<'static> {
    use crate::types::{PrAttention, ReviewerTurn};

    let red = Style::default()
        .fg(crate::ui::theme::red())
        .add_modifier(Modifier::BOLD);
    match pr.primary_attention() {
        _ if is_muted => Span::raw(" "),
        Some(PrAttention::Respond) => Span::styled("!", red),
        Some(PrAttention::Fix) => Span::styled("✗", red),
        Some(PrAttention::Ready) => {
            Span::styled("✓", Style::default().fg(crate::ui::theme::green()))
        }
        _ if pr.reviewer_turn() == Some(ReviewerTurn::Unblock) => Span::styled(
            ">",
            Style::default()
                .fg(crate::ui::theme::green())
                .add_modifier(Modifier::BOLD),
        ),
        _ if pr.reviewer_turn() == Some(ReviewerTurn::Blocked) => {
            Span::styled("×", Style::default().fg(crate::ui::theme::dark_gray()))
        }
        _ if pr.directly_requested && !pr.draft => Span::styled(
            "@",
            Style::default()
                .fg(crate::ui::theme::yellow())
                .add_modifier(Modifier::BOLD),
        ),
        _ => Span::raw(" "),
    }
}

/// Scope and subject cut to `width` columns with an ellipsis and right-padded
/// to it, so the suffix columns line up across rows.
pub(super) fn compact_title_spans(
    title: &str,
    width: usize,
    selected: bool,
    draft: bool,
) -> Vec<Span<'static>> {
    let subject_style = pr_title_style(selected, draft);
    let pieces = match parse_conventional_title(title) {
        Some(parsed) => {
            let mut pieces = Vec::new();
            if let Some(scope) = parsed.scope {
                pieces.push((format!("{scope} "), Style::default().fg(scope_color())));
            }
            pieces.push((parsed.subject.to_string(), subject_style));
            pieces
        }
        None => vec![(title.to_string(), subject_style)],
    };
    let mut remaining = width;
    let mut spans = Vec::new();
    for (text, style) in pieces {
        let fitted = truncate_to_width(&text, remaining);
        remaining = remaining.saturating_sub(fitted.width());
        let cut = fitted != text;
        spans.push(Span::styled(fitted, style));
        if cut || remaining == 0 {
            break;
        }
    }
    spans.push(Span::raw(" ".repeat(remaining)));
    spans
}

/// Compact 1-line detail bar pinned at the bottom of the PR list so full titles,
pub(super) fn pr_detail_status_label(pr: &PullRequest) -> Option<(String, Color)> {
    use crate::types::{PullRequestReadiness, ReadinessItemKind};

    let summary = PullRequestReadiness::from_pull_request(pr).overview_summary();
    let find_kind = |pred: &dyn Fn(ReadinessItemKind) -> bool| {
        summary.items.iter().find(|item| pred(item.kind))
    };

    if find_kind(&|k| k == ReadinessItemKind::Closed).is_some() {
        return Some(("closed".to_string(), super::theme::red()));
    }
    if find_kind(&|k| k == ReadinessItemKind::Merged).is_some() {
        return Some(("merged".to_string(), super::theme::magenta()));
    }
    if find_kind(&|k| k == ReadinessItemKind::AutoMerge).is_some() {
        return Some(("auto-merge".to_string(), super::theme::magenta()));
    }
    if find_kind(&|k| k == ReadinessItemKind::Ready).is_some() {
        return Some(("ready to merge".to_string(), super::theme::green()));
    }
    if find_kind(&|k| k == ReadinessItemKind::Conflicts).is_some() {
        return Some(("conflicts".to_string(), super::theme::red()));
    }
    if find_kind(&|k| k == ReadinessItemKind::ChecksFailed).is_some() {
        return Some(("CI failed".to_string(), super::theme::red()));
    }
    if find_kind(&|k| k == ReadinessItemKind::ChangesRequested).is_some() {
        return Some(("changes requested".to_string(), super::theme::red()));
    }
    if find_kind(&|k| k == ReadinessItemKind::Draft).is_some() {
        return Some(("draft".to_string(), super::theme::dark_gray()));
    }
    if pr.directly_requested && !pr.draft {
        return Some(("review requested".to_string(), super::theme::yellow()));
    }
    if find_kind(&|k| k == ReadinessItemKind::ChecksPending).is_some() {
        if pr.has_only_pending_checks() {
            return Some(("CI pending".to_string(), super::theme::blue()));
        }
        return Some(("CI running".to_string(), super::theme::yellow()));
    }
    if let Some(item) = find_kind(&|k| matches!(k, ReadinessItemKind::Unresolved(_))) {
        return Some((item.label.clone(), super::theme::yellow()));
    }
    if find_kind(&|k| k == ReadinessItemKind::Behind).is_some() {
        return Some(("behind base".to_string(), super::theme::yellow()));
    }
    if let Some(item) = find_kind(&|k| k == ReadinessItemKind::ReviewNeeded) {
        return Some((item.label.clone(), super::theme::yellow()));
    }
    None
}

/// branch directions, and human reviewers remain readable even when wide table
/// rows truncate them.
pub(super) fn pr_detail_footer_line(pr: &PullRequest, max_width: usize) -> Line<'static> {
    if max_width < 8 {
        return Line::default();
    }
    let mut spans: Vec<Span<'static>> = vec![
        Span::raw(" "),
        Span::styled(
            format!("#{}", pr.number),
            Style::default()
                .fg(super::theme::cyan())
                .add_modifier(Modifier::BOLD),
        ),
        Span::raw("  "),
    ];
    let mut used = spans_width(&spans);

    // Build optional trailing context (status + branch + human reviewers) first so we know
    // how much room stays for the full title.
    let mut tail: Vec<Span<'static>> = Vec::new();
    if let Some((status_label, status_color)) = pr_detail_status_label(pr) {
        tail.push(Span::styled(
            super::theme::VERTICAL_SEPARATOR,
            super::theme::separator(),
        ));
        tail.push(Span::styled(
            status_label,
            Style::default().fg(status_color),
        ));
    }
    if !pr.head_ref_name.is_empty() {
        let branch = if pr.base_ref_name.is_empty() {
            pr.head_ref_name.clone()
        } else {
            format!("{} ← {}", pr.base_ref_name, pr.head_ref_name)
        };
        tail.push(Span::styled(
            super::theme::VERTICAL_SEPARATOR,
            super::theme::separator(),
        ));
        tail.push(Span::styled(
            branch,
            Style::default().fg(super::theme::blue()),
        ));
    }
    let human_reviewers: Vec<_> = pr.reviewers.iter().filter(|r| !r.is_bot).cloned().collect();
    if !human_reviewers.is_empty() {
        tail.push(Span::styled(
            super::theme::VERTICAL_SEPARATOR,
            super::theme::separator(),
        ));
        tail.extend(super::reviewer_spans(&human_reviewers, None));
    }

    let tail_w = spans_width(&tail);
    let title_budget = if used + tail_w + 16 <= max_width {
        max_width.saturating_sub(used + tail_w + 1)
    } else {
        tail.clear();
        max_width.saturating_sub(used + 1)
    };
    let fitted_title = truncate_to_width(&pr.title, title_budget);
    used += fitted_title.width();
    spans.push(Span::styled(
        fitted_title,
        Style::default().fg(super::theme::white()),
    ));
    if !tail.is_empty() && used + spans_width(&tail) <= max_width {
        spans.extend(tail);
    }
    Line::from(spans)
}

#[cfg(test)]
pub(super) fn build_pr_list_lines(
    pr: &crate::types::PullRequest,
    ctx: ListRowContext,
) -> Vec<Line<'static>> {
    build_pr_list_lines_with_badges(pr, ctx, &[], 0, Span::raw(""), "  ")
}

#[cfg(test)]
pub(super) fn build_pr_list_lines_with_badges(
    pr: &crate::types::PullRequest,
    ctx: ListRowContext,
    badges: &[(String, Color)],
    badge_width: usize,
    agent_marker: Span<'static>,
    stack_connector: &'static str,
) -> Vec<Line<'static>> {
    build_pr_list_lines_with_badges_at(
        pr,
        ctx,
        badges,
        badge_width,
        agent_marker,
        stack_connector,
        false,
        crate::types::SortKey::Updated,
        time::OffsetDateTime::now_utc(),
    )
}

#[allow(clippy::too_many_arguments)]
pub(super) fn build_pr_list_lines_with_badges_at(
    pr: &crate::types::PullRequest,
    ctx: ListRowContext,
    badges: &[(String, Color)],
    badge_width: usize,
    agent_marker: Span<'static>,
    stack_connector: &'static str,
    show_pr_history: bool,
    sort_key: crate::types::SortKey,
    now: time::OffsetDateTime,
) -> Vec<Line<'static>> {
    let selected_style = if ctx.selected {
        crate::ui::theme::selection_cursor_style()
    } else {
        Style::default()
    };

    let (checks_icon, checks_color) = pr.checks_icon();
    let (owner_shape, owner_color) = owner_shape(pr, ctx.is_muted);
    let owner_style = owner_style(owner_color, pr.directly_requested);
    let mut top = if ctx.columns.compact {
        let connector = stack_connector.trim_end();
        let lead = if ctx.marked {
            Span::styled("▎", Style::default().fg(crate::ui::theme::yellow()))
        } else if !connector.is_empty() {
            Span::styled(
                connector.to_string(),
                Style::default().fg(crate::ui::theme::cyan()),
            )
        } else if ctx.selected {
            Span::styled(
                selection_marker(true).trim_end().to_string(),
                selected_style,
            )
        } else {
            Span::raw(" ")
        };
        vec![lead, compact_action_mark(pr, ctx.is_muted), Span::raw(" ")]
    } else {
        vec![
            if ctx.marked {
                Span::styled("▎ ", Style::default().fg(crate::ui::theme::yellow()))
            } else {
                Span::raw("  ")
            },
            Span::styled(selection_marker(ctx.selected), selected_style),
            if pr.state == crate::types::PrState::Open && pr.conflicting {
                Span::styled(
                    super::icons::conflict_marker(),
                    Style::default().fg(crate::ui::theme::red()),
                )
            } else {
                Span::styled(checks_icon, Style::default().fg(checks_color))
            },
            Span::raw(" "),
            Span::styled(owner_shape, owner_style),
        ]
    };
    let mut agent_marker = (!agent_marker.content.is_empty()).then_some(agent_marker);
    if !ctx.columns.compact
        && let Some(marker) = agent_marker.take()
    {
        top.push(Span::raw(" "));
        top.push(marker);
    }
    if ctx.show_repo && (!ctx.columns.compact || ctx.columns.repo > 0) {
        top.push(Span::styled(
            fit_to_width(&pr.full_repo(), ctx.columns.repo),
            Style::default().fg(crate::ui::theme::cyan()),
        ));
        top.push(Span::raw(if ctx.columns.compact { " " } else { "  " }));
    }
    if !ctx.columns.compact {
        top.push(Span::raw("  "));
    } else if let Some(marker) = agent_marker {
        top.push(marker);
        top.push(Span::raw(" "));
    }
    if ctx.columns.compact {
        if ctx.columns.title > 0 {
            top.extend(compact_title_spans(
                &pr.title,
                ctx.columns.title,
                ctx.selected,
                pr.draft,
            ));
        }
    } else {
        top.extend(pr_number_spans(pr, ctx.is_muted, ctx.columns.number));
        let parsed = parse_conventional_title(&pr.title);
        match parsed.as_ref() {
            Some(parsed) => top.push(Span::styled(
                format!(
                    "{} ",
                    fit_to_width(&commit_type_text(parsed), ctx.columns.commit_type)
                ),
                commit_type_style(parsed),
            )),
            None if ctx.columns.commit_type > 0 => {
                top.push(Span::raw(" ".repeat(ctx.columns.commit_type + 1)))
            }
            None => {}
        }
        match parsed.and_then(|parsed| parsed.scope) {
            Some(scope) => top.push(Span::styled(
                format!("{} ", fit_to_width(scope, ctx.columns.scope)),
                Style::default().fg(scope_color()),
            )),
            None if ctx.columns.scope > 0 => top.push(Span::raw(" ".repeat(ctx.columns.scope + 1))),
            None => {}
        }
        top.push(Span::styled(
            fit_to_width(title_subject(&pr.title), ctx.columns.title),
            pr_title_style(ctx.selected, pr.draft),
        ));
    }
    if badge_width > 0 {
        let current_badge_width = badges
            .iter()
            .map(|(badge, _)| badge.width() + 2)
            .sum::<usize>();
        for (badge, color) in badges {
            top.push(Span::raw("  "));
            top.push(Span::styled(badge.clone(), Style::default().fg(*color)));
        }
        top.push(Span::raw(
            " ".repeat(badge_width.saturating_sub(current_badge_width)),
        ));
    }
    if ctx.columns.branch > 0 && ctx.columns.shows(TailColumn::Branch) {
        top.push(Span::raw("  "));
        top.push(Span::styled(
            fit_to_width(&pr.head_ref_name, ctx.columns.branch),
            Style::default().fg(crate::ui::theme::dark_gray()),
        ));
    }
    top.extend(build_pr_list_suffix_spans_with_priority_at(
        pr,
        ctx.author_color,
        ctx.user_colors,
        ctx.columns,
        ctx.local_mode,
        ctx.always_show_labels,
        show_pr_history,
        sort_key,
        now,
    ));

    vec![Line::from(top)]
}

pub(super) fn stack_connectors(
    visible: &[usize],
    pull_requests: &[crate::types::PullRequest],
) -> HashMap<usize, &'static str> {
    let parent_by_child = crate::types::stack_parent_indices(visible, pull_requests);
    let parents: HashSet<usize> = parent_by_child.values().copied().collect();
    let mut last_child_by_parent = HashMap::new();
    for &child in visible {
        if let Some(&parent) = parent_by_child.get(&child) {
            last_child_by_parent.insert(parent, child);
        }
    }
    visible
        .iter()
        .map(|&index| {
            let parent = parent_by_child.get(&index).copied();
            let has_child = parents.contains(&index);
            let has_later_sibling = parent
                .is_some_and(|parent| last_child_by_parent.get(&parent).copied() != Some(index));
            let connector = match (parent, has_child) {
                (None, true) => "┌ ",
                (Some(_), true) => "├ ",
                (Some(_), false) if has_later_sibling => "├ ",
                (Some(_), false) => "└ ",
                (None, false)
                    if pull_requests.get(index).is_some_and(|pr| {
                        pr.stack_number.is_some() || !pr.stacked_base_ref_name.is_empty()
                    }) =>
                {
                    "┆ "
                }
                (None, false) => "  ",
            };
            (index, connector)
        })
        .collect()
}

/// The part of `area/api` the row shows. The prefix repeats across a repo's
/// labels and the row has no width to spend on it; a name without a separator —
/// or with nothing after it — is shown whole.
pub(super) fn label_row_text(name: &str) -> &str {
    match name.split_once('/') {
        Some((prefix, rest)) if !prefix.is_empty() && !rest.is_empty() => rest,
        _ => name,
    }
}

/// Labels are open-ended in a way the other columns are not, so the shortest
/// ones fill the capped column and the rest is reported as a count. The preview
/// pane has them all.
#[cfg(test)]
pub(super) fn build_pr_label_spans(pr: &crate::types::PullRequest) -> Vec<Span<'static>> {
    build_pr_label_spans_with_priority(pr, &[])
}

pub(super) fn build_pr_label_spans_with_priority(
    pr: &crate::types::PullRequest,
    always_show_labels: &[String],
) -> Vec<Span<'static>> {
    use unicode_width::UnicodeWidthStr;

    let mut cells: Vec<(bool, String, Color)> = pr
        .labels
        .iter()
        .map(|label| {
            (
                always_show_labels.iter().any(|name| name == &label.name),
                format!(" [{}]", label_row_text(&label.name)),
                super::label_color(
                    label
                        .color
                        .map_or(crate::ui::theme::dark_gray(), |(r, g, b)| {
                            ratatui::style::Color::Rgb(r, g, b)
                        }),
                ),
            )
        })
        .collect();
    cells.sort_by_key(|(priority, text, _)| (!priority, text.width()));

    let mut shown = 0;
    let mut used = 0;
    for (priority, text, _) in &cells {
        let next = used + text.width();
        if !priority && next > LABELS_COLUMN_MAX {
            break;
        }
        used = next;
        shown += 1;
    }
    // The overflow marker has to fit inside the same cap, so it pushes labels
    // back out rather than widening the column.
    let priority_count = cells
        .iter()
        .take_while(|(priority, _, _)| *priority)
        .count();
    while shown < cells.len()
        && shown > priority_count
        && used + overflow_marker_width(cells.len() - shown + 1) > LABELS_COLUMN_MAX
    {
        shown -= 1;
        used -= cells[shown].1.width();
    }

    let mut spans: Vec<Span<'static>> = cells
        .into_iter()
        .take(shown)
        .map(|(_, text, color)| Span::styled(text, Style::default().fg(color)))
        .collect();
    let hidden = pr.labels.len() - shown;
    if hidden > 0 {
        spans.push(Span::styled(
            format!(" +{hidden}"),
            Style::default().fg(crate::ui::theme::dark_gray()),
        ));
    }

    spans
}

pub(super) fn overflow_marker_width(hidden: usize) -> usize {
    2 + hidden.to_string().len()
}

pub(super) fn comments_group(pr: &crate::types::PullRequest) -> Vec<Span<'static>> {
    if pr.state == crate::types::PrState::Open
        && pr.is_author
        && pr.unresolved_review_thread_count > 0
    {
        vec![Span::styled(
            format!(
                "  {}comments {}",
                super::icons::inline_unresolved_comment_prefix(),
                pr.unresolved_review_thread_count
            ),
            Style::default()
                .fg(crate::ui::theme::red())
                .add_modifier(Modifier::BOLD),
        )]
    } else {
        Vec::new()
    }
}

pub(super) fn assignee_group(
    pr: &crate::types::PullRequest,
    user_colors: Option<&HashMap<String, Color>>,
) -> Vec<Span<'static>> {
    let non_author_assignees: Vec<_> = pr
        .assignees
        .iter()
        .filter(|assignee| *assignee != &pr.author)
        .cloned()
        .collect();
    if non_author_assignees.is_empty() {
        return Vec::new();
    }
    let mut spans = vec![Span::raw(" ")];
    spans.extend(super::assignee_spans(&non_author_assignees, user_colors));
    spans
}

pub(super) fn reviewer_count(
    pr: &crate::types::PullRequest,
    state: crate::types::ReviewerState,
) -> usize {
    pr.reviewers
        .iter()
        .filter(|reviewer| !reviewer.is_bot && reviewer.state == state)
        .count()
}

/// Every review fact as one badge: the state that decides whether the PR can
/// merge, plus CODEOWNERS as a suffix.
///
/// Approvals, change requests, pending reviewers and CODEOWNERS each used to
/// own a column. Most rows carry one of the four, so the other three showed up
/// as padding and the tail read as ragged. Reviewer names stay out: they grow
/// without bound, a badge does not.
///
/// `reviewDecision` outranks the counts, because the counts cannot see which
/// approvals came from a code owner: a PR whose two approvals both come from
/// non-owners meets `2/2` and still cannot merge. Counts only fill in what the
/// decision leaves unsaid — how far along an unmet requirement is — and stand
/// alone on repos with no branch protection, where the decision is absent.
pub(super) fn review_group(pr: &crate::types::PullRequest, local_mode: bool) -> Vec<Span<'static>> {
    if local_mode {
        return Vec::new();
    }

    let changes_requested = reviewer_count(pr, crate::types::ReviewerState::ChangesRequested);
    let pending = reviewer_count(pr, crate::types::ReviewerState::Pending);
    let approved = pr.approved_review_count();
    let required = pr.required_approving_review_count;
    let decision = pr.review_decision.as_deref();

    let red = Style::default()
        .fg(crate::ui::theme::red())
        .add_modifier(Modifier::BOLD);
    let green = Style::default().fg(crate::ui::theme::green());
    let yellow = Style::default().fg(crate::ui::theme::yellow());
    let dim = Style::default().fg(crate::ui::theme::dark_gray());

    // Whether the CODEOWNERS requirement is still worth flagging as a suffix:
    // the badge itself already says so when owners are what the PR waits on,
    // and a merged-in decision means the requirement is met.
    let mut show_codeowners = pr.requires_code_owner_reviews;

    let pass_prefix = super::icons::inline_ci_prefix(super::icons::CiIconKind::Success);
    let fail_prefix = super::icons::inline_ci_prefix(super::icons::CiIconKind::Failure);
    let pending_prefix = super::icons::inline_ci_prefix(super::icons::CiIconKind::Running);

    let (text, style) = match decision {
        Some("APPROVED") => {
            show_codeowners = false;
            (format!("{pass_prefix}approved"), green)
        }
        Some("CHANGES_REQUESTED") if changes_requested > 0 => {
            (format!("{fail_prefix}changes {changes_requested}"), red)
        }
        Some("CHANGES_REQUESTED") => (format!("{fail_prefix}changes"), red),
        Some("REVIEW_REQUIRED") => {
            // Approvals already satisfy the count, so what is left is the code
            // owner sign-off.
            if pr.requires_code_owner_reviews && approved >= required {
                show_codeowners = false;
                (format!("{pending_prefix}needs CO"), yellow)
            } else if required > 0 {
                (format!("{pending_prefix}{approved}/{required}"), yellow)
            } else {
                (format!("{pending_prefix}required"), yellow)
            }
        }
        // No decision reported: fall back to what the reviewers say. A standing
        // change request still comes first — it is what blocks the PR.
        _ if changes_requested > 0 => (format!("{fail_prefix}changes {changes_requested}"), red),
        _ if approved > 0 && approved >= required => (format!("{pass_prefix}approved"), green),
        _ if required > 0 => (format!("{pending_prefix}{approved}/{required}"), yellow),
        _ if pending > 0 => (format!("{pending_prefix}pending {pending}"), dim),
        _ => ("—".to_string(), dim),
    };

    let mut spans = vec![Span::raw("  "), Span::styled(text, style)];
    if show_codeowners {
        spans.push(Span::styled(" +CO", yellow));
    }
    spans
}

pub(super) fn has_diffstat(pr: &crate::types::PullRequest) -> bool {
    pr.additions > 0 || pr.deletions > 0
}

pub(super) fn additions_group(pr: &crate::types::PullRequest) -> Vec<Span<'static>> {
    if !has_diffstat(pr) {
        return Vec::new();
    }
    vec![
        Span::raw("  "),
        Span::styled(
            format!("+{}", pr.additions),
            Style::default().fg(crate::ui::theme::green()),
        ),
    ]
}

pub(super) fn deletions_group(pr: &crate::types::PullRequest) -> Vec<Span<'static>> {
    if !has_diffstat(pr) {
        return Vec::new();
    }
    vec![
        Span::raw(" "),
        Span::styled(
            format!("-{}", pr.deletions),
            Style::default().fg(crate::ui::theme::red()),
        ),
    ]
}

/// Appends a tail group and pads it out to its shared column width so the next
/// element starts at the same place on every row.
pub(super) fn push_column(
    target: &mut Vec<Span<'static>>,
    group: Vec<Span<'static>>,
    width: usize,
) {
    let group_width = spans_width(&group);
    target.extend(group);
    let pad = width.saturating_sub(group_width);
    if pad > 0 {
        target.push(Span::raw(" ".repeat(pad)));
    }
}

pub(super) fn creation_age_label_and_color(
    iso: &str,
    now: time::OffsetDateTime,
) -> (String, Color) {
    let Ok(created) =
        time::OffsetDateTime::parse(iso, &time::format_description::well_known::Rfc3339)
    else {
        return (iso.to_string(), crate::ui::theme::dark_gray());
    };
    let delta = now - created;
    let seconds = delta.whole_seconds().max(0);
    let label = match seconds {
        0..60 => "just now".to_string(),
        60..3600 => format!("{}m ago", seconds / 60),
        3600..86400 => format!("{}h ago", seconds / 3600),
        _ => format!("{}d ago", seconds / 86400),
    };
    let color = match delta.whole_days() {
        ..3 => crate::ui::theme::dark_gray(),
        3..7 => crate::ui::theme::yellow(),
        7..14 => crate::ui::theme::orange(),
        _ => crate::ui::theme::red(),
    };
    (label, color)
}

pub(super) fn row_age_label_and_color(
    pr: &crate::types::PullRequest,
    show_pr_history: bool,
    sort_key: crate::types::SortKey,
    now: time::OffsetDateTime,
) -> (String, Color) {
    if !show_pr_history {
        return creation_age_label_and_color(&pr.created_at, now);
    }
    let timestamp = match sort_key {
        crate::types::SortKey::Created => pr.created_at.as_str(),
        _ => {
            let effective = pr.effective_updated_at();
            if effective.is_empty() {
                pr.created_at.as_str()
            } else {
                effective
            }
        }
    };
    let (label, color) = creation_age_label_and_color(timestamp, now);
    let color = if pr.state == crate::types::PrState::Open {
        color
    } else {
        crate::ui::theme::dark_gray()
    };
    (label, color)
}

#[cfg(test)]
pub(super) fn format_creation_age(iso: &str, now: time::OffsetDateTime) -> String {
    creation_age_label_and_color(iso, now).0
}

#[cfg(test)]
pub(super) fn creation_age_color(iso: &str, now: time::OffsetDateTime) -> Color {
    creation_age_label_and_color(iso, now).1
}

#[cfg(test)]
pub(super) fn build_pr_list_suffix_spans(
    pr: &crate::types::PullRequest,
    author_color: Color,
    user_colors: Option<&HashMap<String, Color>>,
    columns: PrListColumns,
    local_mode: bool,
) -> Vec<Span<'static>> {
    build_pr_list_suffix_spans_with_priority_at(
        pr,
        author_color,
        user_colors,
        columns,
        local_mode,
        &[],
        false,
        crate::types::SortKey::Updated,
        time::OffsetDateTime::now_utc(),
    )
}

#[allow(clippy::too_many_arguments)]
pub(super) fn build_pr_list_suffix_spans_with_priority_at(
    pr: &crate::types::PullRequest,
    author_color: Color,
    user_colors: Option<&HashMap<String, Color>>,
    columns: PrListColumns,
    local_mode: bool,
    always_show_labels: &[String],
    show_pr_history: bool,
    sort_key: crate::types::SortKey,
    now: time::OffsetDateTime,
) -> Vec<Span<'static>> {
    let (age_label, age_color) = row_age_label_and_color(pr, show_pr_history, sort_key, now);
    let mut suffix = vec![Span::styled(
        format!("  {}", fit_to_width(&age_label, DATE_WIDTH)),
        Style::default().fg(age_color),
    )];
    suffix.push(Span::styled(
        format!("  @{}", fit_to_width(&pr.author, columns.author)),
        Style::default().fg(author_color),
    ));

    if columns.shows(TailColumn::Assignees) {
        push_column(
            &mut suffix,
            assignee_group(pr, user_colors),
            columns.assignees,
        );
    }
    push_column(&mut suffix, review_group(pr, local_mode), columns.review);
    if columns.shows(TailColumn::Additions) {
        push_column(&mut suffix, additions_group(pr), columns.additions);
    }
    if columns.shows(TailColumn::Deletions) {
        push_column(&mut suffix, deletions_group(pr), columns.deletions);
    }
    if columns.shows(TailColumn::Comments) {
        push_column(&mut suffix, comments_group(pr), columns.comments);
    }
    if columns.shows(TailColumn::Labels) {
        suffix.extend(build_pr_label_spans_with_priority(pr, always_show_labels));
    }

    suffix
}

pub(super) fn pr_number_spans(
    pr: &crate::types::PullRequest,
    is_muted: bool,
    number_col: usize,
) -> [Span<'static>; 2] {
    let digits = pr.number.to_string();
    let pad = number_col.max(5).saturating_sub(digits.len()) + 1;
    let color = if pr.is_author && !is_muted {
        crate::ui::theme::cyan()
    } else {
        crate::ui::theme::dark_gray()
    };
    [
        Span::styled(format!("#{digits}"), Style::default().fg(color)),
        Span::raw(" ".repeat(pad)),
    ]
}

pub(super) fn owner_shape(pr: &crate::types::PullRequest, is_muted: bool) -> (&'static str, Color) {
    if is_muted {
        return (super::icons::muted_marker(), crate::ui::theme::dark_gray());
    }

    match pr.state {
        crate::types::PrState::Merged => (super::icons::pr_merged_marker(), pr.state.color()),
        crate::types::PrState::Closed => (super::icons::pr_closed_marker(), pr.state.color()),
        crate::types::PrState::Open => (
            super::icons::pr_state_marker(pr.draft, pr.auto_merge_enabled),
            owner_color(pr),
        ),
    }
}

pub(super) fn owner_color(pr: &crate::types::PullRequest) -> Color {
    if pr.auto_merge_enabled {
        crate::ui::theme::magenta()
    } else if ready_to_merge(pr) {
        crate::ui::theme::green()
    } else if pr.draft {
        crate::ui::theme::dark_gray()
    } else {
        crate::ui::theme::yellow()
    }
}

pub(super) fn ready_to_merge(pr: &crate::types::PullRequest) -> bool {
    pr.is_ready_to_merge()
}

pub(super) fn owner_style(color: Color, directly_requested: bool) -> Style {
    let style = Style::default().fg(color);
    if directly_requested {
        style.add_modifier(Modifier::BOLD)
    } else {
        style
    }
}

pub(crate) fn title_style(selected: bool) -> Style {
    if selected {
        Style::default()
            .fg(crate::ui::theme::white())
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(crate::ui::theme::white())
    }
}

pub(super) fn pr_title_style(selected: bool, draft: bool) -> Style {
    if selected {
        title_style(true)
    } else if draft {
        Style::default().fg(crate::ui::theme::dark_gray())
    } else {
        title_style(false)
    }
}

pub(super) fn row_pr_badges(pr: &PullRequest) -> Vec<(String, Color)> {
    if pr.state != crate::types::PrState::Open {
        return vec![(pr.state.label().to_string(), pr.state.color())];
    }
    Vec::new()
}
